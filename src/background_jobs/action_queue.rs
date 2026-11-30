//! Rust-only bridge from a receiver queue to an explicitly supplied action.

use crate::{
    background_jobs::queue::{self, Queue, QueueConfig, Worker},
    native::actions::ActionRegistry,
    native::outcomes::classify,
};
use anyhow::{anyhow, Result};
use std::{convert::Infallible, sync::Arc};

/// Start a serial action queue using an already authorized registry.
///
/// The caller owns authorization, service lifecycle, and worker shutdown. A
/// successful enqueue is only in-memory admission, not delivery.
#[allow(dead_code)] // Available to Rust embedders.
pub fn start(
    config: QueueConfig,
    registry: Arc<ActionRegistry>,
    action: &str,
) -> Result<(Queue, Worker)> {
    registry.validate_action(action)?;
    let action = action.to_owned();
    queue::start(config, move |event| {
        let registry = Arc::clone(&registry);
        let action = action.clone();
        async move {
            let outcome = classify(registry.invoke_outcome(&action, event).await);
            Ok::<_, Infallible>(outcome)
        }
    })
    .map_err(|error| anyhow!("invalid receiver queue configuration: {error:?}"))
}
