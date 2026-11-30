//! Experimental Rust-only action routing for trusted native extensions.

use crate::{builtins::is_builtin, native::worker::NativeExtensionWorker};
use anyhow::{anyhow, bail, ensure, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Caller-supplied contributions. These are not package authorization.
pub struct ActionDeclaration {
    pub owner: String,
    pub actions: Vec<String>,
}

/// Prevalidated action ownership. Construct this before loading extensions.
pub struct ActionPlan {
    actions: BTreeMap<String, String>,
    owners: BTreeSet<String>,
}

pub(crate) fn component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
}

impl ActionPlan {
    /// Validate the complete contribution list without loading any library.
    /// `reserved` contains other action names already owned by the host.
    pub fn compile(declarations: &[ActionDeclaration], reserved: &[String]) -> Result<Self> {
        Self::compile_inner(declarations, reserved, false)
    }

    pub(crate) fn compile_with_sources(declarations: &[ActionDeclaration]) -> Result<Self> {
        Self::compile_inner(declarations, &[], true)
    }

    fn compile_inner(
        declarations: &[ActionDeclaration],
        reserved: &[String],
        allow_source_only: bool,
    ) -> Result<Self> {
        let mut actions = BTreeMap::new();
        let mut owners = BTreeSet::new();
        let reserved: BTreeSet<&str> = reserved.iter().map(String::as_str).collect();
        for declaration in declarations {
            ensure!(component(&declaration.owner), "invalid extension owner");
            ensure!(
                owners.insert(declaration.owner.clone()),
                "duplicate extension owner `{}`",
                declaration.owner
            );
            ensure!(
                allow_source_only || !declaration.actions.is_empty(),
                "extension has no actions"
            );
            for name in &declaration.actions {
                let Some((namespace, action)) = name.split_once('.') else {
                    bail!("invalid native action name `{name}`");
                };
                ensure!(
                    component(namespace) && component(action),
                    "invalid native action name `{name}`"
                );
                ensure!(
                    namespace != "extension" && namespace != "background",
                    "native action `{name}` uses a reserved host namespace"
                );
                ensure!(
                    !is_builtin(name) && !reserved.contains(name.as_str()),
                    "native action `{name}` conflicts with a host action"
                );
                ensure!(
                    !actions.contains_key(name),
                    "duplicate native action `{name}`"
                );
                actions.insert(name.clone(), declaration.owner.clone());
            }
        }
        Ok(Self { actions, owners })
    }

    pub fn into_registry(self) -> ActionRegistry {
        ActionRegistry {
            plan: self,
            workers: BTreeMap::new(),
            shutting_down: false,
        }
    }
}

/// Serializes calls through the owner worker. No package discovery or trust
/// checks are performed here; the caller must authorize each worker separately.
pub struct ActionRegistry {
    plan: ActionPlan,
    workers: BTreeMap<String, NativeExtensionWorker>,
    shutting_down: bool,
}

impl ActionRegistry {
    pub fn declares_action(&self, name: &str) -> bool {
        self.plan.actions.contains_key(name)
    }

    /// Check that an action is declared and all workers are attached.
    pub fn validate_action(&self, name: &str) -> Result<()> {
        ensure!(
            !self.shutting_down,
            "native action registry is shutting down"
        );
        let owner = self
            .plan
            .actions
            .get(name)
            .ok_or_else(|| anyhow!("unknown native action `{name}`"))?;
        ensure!(
            self.workers.len() == self.plan.owners.len(),
            "not all native extension workers are attached"
        );
        ensure!(
            self.workers.contains_key(owner),
            "native action `{name}` has no attached worker"
        );
        Ok(())
    }

    /// On failure, returns the worker to its caller for explicit cleanup.
    pub fn attach(
        &mut self,
        owner: &str,
        worker: NativeExtensionWorker,
    ) -> std::result::Result<(), (anyhow::Error, NativeExtensionWorker)> {
        let error = if self.shutting_down {
            Some(anyhow!("native action registry is shutting down"))
        } else if !self.plan.owners.contains(owner) {
            Some(anyhow!("unknown extension owner `{owner}`"))
        } else if self.workers.contains_key(owner) {
            Some(anyhow!("extension owner `{owner}` is already attached"))
        } else {
            None
        };
        if let Some(error) = error {
            return Err((error, worker));
        }
        self.workers.insert(owner.to_owned(), worker);
        Ok(())
    }

    /// Calls to different owners can run concurrently; one owner remains serialized.
    /// Returns only successful response bodies. Extension errors propagate.
    pub async fn invoke(&self, name: &str, input: Value) -> Result<Value> {
        self.validate_action(name)?;
        let owner = self
            .plan
            .actions
            .get(name)
            .ok_or_else(|| anyhow!("unknown native action `{name}`"))?;
        let worker = self
            .workers
            .get(owner)
            .ok_or_else(|| anyhow!("native action `{name}` has no attached worker"))?;
        let response = worker
            .invoke(json!({"version": 1, "action": name, "input": input}))
            .await?;
        Ok(response.body)
    }

    /// Ask the owning extension to execute a declared action and report its
    /// delivery outcome. A transport or protocol error may follow side effects.
    pub async fn invoke_outcome(&self, name: &str, input: Value) -> Result<Value> {
        self.validate_action(name)?;
        let owner = &self.plan.actions[name];
        let worker = &self.workers[owner];
        let response = worker
            .invoke(
                json!({"version": 1, "action": "extension.execute", "input": {
                    "action": name, "input": input
                }}),
            )
            .await?;
        Ok(response.body)
    }

    pub(super) async fn source_request(&self, action: &str) -> Result<Value> {
        ensure!(
            !self.shutting_down && self.workers.len() == 1,
            "Native source worker unavailable"
        );
        let worker = self.workers.values().next().expect("one source worker");
        Ok(worker
            .invoke(json!({"version": 1, "action": action, "input": null}))
            .await?
            .body)
    }

    /// Closes all workers concurrently and reports cleanup failures.
    /// Cancelling this future does not reopen admission; it may be retried.
    pub async fn shutdown(&mut self) -> Result<()> {
        self.shutting_down = true;
        let results = futures::future::join_all(
            self.workers
                .iter_mut()
                .map(|(owner, worker)| async move { (owner, worker.shutdown().await) }),
        )
        .await;
        let errors: Vec<String> = results
            .into_iter()
            .filter_map(|(owner, result)| result.err().map(|error| format!("{owner}: {error:#}")))
            .collect();
        if !errors.is_empty() {
            bail!("native action cleanup failed: {}", errors.join("; "));
        }
        Ok(())
    }
}
