//! Receiver declarations and supervised evaluation of queued Rune steps.

use super::queue::{self, ExecutionOutcome, Queue, QueueConfig, Worker};
use crate::{
    builtins::Context,
    core::{execute_steps_outcome, is_identifier, is_value_name, AppState, StepOutcome},
    native::dispatch::{self, RouteBindings},
    rune_ast::{RuneDocument, Section, Value},
};
use anyhow::{anyhow, bail, ensure, Result};
use std::{collections::BTreeMap, convert::Infallible, sync::Arc};

#[derive(Clone, Debug)]
pub struct Receiver {
    pub name: String,
    parameter: String,
    steps: Arc<[Value]>,
    queue: QueueConfig,
}

impl Receiver {
    pub(super) async fn execute(
        &self,
        state: AppState,
        bindings: Arc<RouteBindings>,
        event: serde_json::Value,
    ) -> ExecutionOutcome {
        let mut ctx = Context::from([(self.parameter.clone(), event)]);
        let (result, receipt, unknown) = dispatch::scope_receiver(
            bindings,
            execute_steps_outcome(state, &self.steps, &mut ctx),
        )
        .await;
        match result {
            _ if unknown => ExecutionOutcome::DeliveryUnknown,
            StepOutcome::Completed | StepOutcome::Responded(200..=299, _) => {
                ExecutionOutcome::Acknowledged(receipt.unwrap_or_default())
            }
            // A later failed step can leave an earlier acknowledged effect in place.
            _ if receipt.is_some() => ExecutionOutcome::DeliveryUnknown,
            _ => ExecutionOutcome::Failed,
        }
    }
}

fn bounded(section: &Section, key: &str, default: usize, max: usize) -> Result<usize> {
    match section.kv.get(key) {
        None => Ok(default),
        Some(Value::Number(n))
            if n.is_finite() && *n >= 1.0 && *n <= max as f64 && n.fract() == 0.0 =>
        {
            Ok(*n as usize)
        }
        _ => bail!(
            "@BackgroundJob/{}: {key} must be an integer from 1 to {max}",
            section.path[1]
        ),
    }
}

pub fn compile(doc: &RuneDocument) -> Result<Vec<Receiver>> {
    let mut receivers = Vec::new();
    for section in doc.sections.iter().filter(|section| {
        section
            .path
            .first()
            .is_some_and(|name| name == "BackgroundJob")
            && section.kv.get("mode").and_then(Value::as_str) == Some("receiver")
    }) {
        ensure!(
            section.path.len() == 2 && is_identifier(&section.path[1]),
            "@BackgroundJob receiver requires exactly one identifier as its name"
        );
        let name = &section.path[1];
        ensure!(
            section.kv.keys().all(|key| matches!(
                key.as_str(),
                "mode" | "capacity" | "completed_retention" | "max_input_bytes"
            )) && section.records.is_empty(),
            "@BackgroundJob/{name}: unsupported receiver setting"
        );
        ensure!(
            section.series.len() == 1,
            "@BackgroundJob/{name}: receiver requires exactly one onreceive block"
        );
        let (key, steps) = section.series.iter().next().expect("checked series length");
        let parameter = key
            .strip_prefix("onreceive(")
            .and_then(|key| key.strip_suffix(')'))
            .filter(|value| is_identifier(value) && !is_value_name(doc, value))
            .ok_or_else(|| {
                anyhow!("@BackgroundJob/{name}: expected onreceive with a writable parameter")
            })?;
        ensure!(
            !steps.is_empty(),
            "@BackgroundJob/{name}: onreceive requires at least one step"
        );
        receivers.push(Receiver {
            name: name.clone(),
            parameter: parameter.to_owned(),
            steps: steps.clone().into(),
            queue: QueueConfig {
                capacity: bounded(section, "capacity", 1000, 10_000)?,
                completed_retention: bounded(section, "completed_retention", 1000, 10_000)?,
                max_input_bytes: bounded(section, "max_input_bytes", 1024 * 1024, 8 * 1024 * 1024)?,
                max_result_bytes: 4096,
            },
        });
    }
    Ok(receivers)
}

pub struct StartedReceivers {
    pub queues: BTreeMap<String, Queue>,
    workers: Vec<Worker>,
}

impl StartedReceivers {
    pub async fn shutdown(self) -> Result<()> {
        for queue in self.queues.values() {
            queue.close();
        }
        let results =
            futures::future::join_all(self.workers.into_iter().map(Worker::drain_and_join)).await;
        ensure!(
            results.iter().all(Result::is_ok),
            "receiver worker stopped before cleanup completed"
        );
        Ok(())
    }
}

pub async fn start(
    receivers: Vec<Receiver>,
    state: AppState,
    bindings: &Arc<RouteBindings>,
) -> Result<StartedReceivers> {
    let mut started = StartedReceivers {
        queues: BTreeMap::new(),
        workers: Vec::new(),
    };
    for receiver in receivers {
        let bindings = Arc::clone(bindings);
        let state = state.clone();
        let name = receiver.name.clone();
        let queue = queue::start(receiver.queue, move |event| {
            let bindings = Arc::clone(&bindings);
            let state = state.clone();
            let receiver = receiver.clone();
            async move { Ok::<_, Infallible>(receiver.execute(state, bindings, event).await) }
        });
        match queue {
            Ok((queue, worker)) => {
                started.queues.insert(name, queue);
                started.workers.push(worker);
            }
            Err(error) => {
                let error = anyhow!("Cannot start receiver `{name}`: {error:?}");
                return Err(crate::native::runtime::cleanup_failure(
                    error,
                    started.shutdown().await,
                ));
            }
        }
    }
    Ok(started)
}
