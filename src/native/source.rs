//! Pull-based native source protocol.

use super::actions::ActionRegistry;
use crate::rune_ast::{RuneDocument, Value as RuneValue};
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use std::collections::BTreeSet;

pub(crate) fn validate_receivers<'a>(
    receivers: impl Iterator<Item = &'a str>,
    doc: &RuneDocument,
) -> Result<()> {
    let mut bound = BTreeSet::new();
    for receiver in receivers {
        ensure!(
            bound.insert(receiver),
            "Receiver job `{receiver}` is bound to more than one native source"
        );
        let job = doc
            .sections
            .iter()
            .find(|section| {
                section.path == ["BackgroundJob", receiver]
                    && section.kv.get("mode").and_then(RuneValue::as_str) == Some("receiver")
            })
            .with_context(|| {
                format!("Native source requires an existing receiver job `{receiver}`")
            })?;
        ensure!(
            ["capacity", "completed_retention", "max_input_bytes"]
                .iter()
                .all(|key| !job.kv.contains_key(*key)),
            "Source-bound receiver `{receiver}` cannot set HTTP queue limits"
        );
    }
    Ok(())
}

pub(crate) async fn poll(registry: &ActionRegistry) -> Result<Option<Value>> {
    let result = registry.source_request("extension.poll").await?;
    if result.is_null() {
        return Ok(None);
    }
    let Value::Object(mut response) = result else {
        anyhow::bail!("Invalid native source poll response");
    };
    ensure!(response.len() == 1, "Invalid native source poll response");
    Ok(Some(response.remove("event").ok_or_else(|| {
        anyhow::anyhow!("Invalid native source event")
    })?))
}

pub(crate) async fn acknowledge(registry: &ActionRegistry) -> Result<()> {
    ensure!(
        registry.source_request("extension.ack").await?.is_null(),
        "Invalid native source acknowledgement"
    );
    Ok(())
}
