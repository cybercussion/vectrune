//! Experimental explicitly injected extension and receiver bindings for REST routes.

use crate::{
    background_jobs::queue::{EnqueueError, ExecutionOutcome, JobStatus, Queue},
    builtins::{builtin::function::invoke_func, BuiltinResult, Context, LAST_EXEC_RESULT},
    core::{is_identifier, is_value_name, resolve_path, AppState},
    native::actions::ActionRegistry,
    native::outcomes::classify,
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, future::Future, sync::Arc};
use uuid::Uuid;

tokio::task_local! {
    static BINDINGS: Arc<RouteBindings>;
    static RECEIVER_OUTCOME: RefCell<ReceiverOutcome>;
}

/// Bindings are supplied by the Rust host, not discovered or authorized here.
#[derive(Default)]
pub struct RouteBindings {
    pub instances: BTreeMap<String, Arc<ActionRegistry>>,
    pub receivers: BTreeMap<String, Queue>,
}

async fn scope<F: Future>(bindings: Arc<RouteBindings>, future: F) -> F::Output {
    BINDINGS.scope(bindings, future).await
}

pub(crate) async fn with_bindings<F: Future>(
    bindings: Option<Arc<RouteBindings>>,
    future: F,
) -> F::Output {
    match bindings {
        Some(bindings) => scope(bindings, future).await,
        None => future.await,
    }
}

#[derive(Default)]
struct ReceiverOutcome {
    receipt: Option<Value>,
    unknown: bool,
}

pub(crate) async fn scope_receiver<F: Future>(
    bindings: Arc<RouteBindings>,
    future: F,
) -> (F::Output, Option<Value>, bool) {
    RECEIVER_OUTCOME
        .scope(RefCell::new(ReceiverOutcome::default()), async {
            let result = scope(bindings, future).await;
            let outcome = RECEIVER_OUTCOME.with(|outcome| outcome.take());
            (result, outcome.receipt, outcome.unknown)
        })
        .await
}

pub(crate) fn strict_commands() -> bool {
    RECEIVER_OUTCOME.try_with(|_| ()).is_ok()
}

pub(crate) fn is_bound_command(name: &str) -> bool {
    if !name.contains('.') {
        return false;
    }
    BINDINGS
        .try_with(|bindings| {
            name.strip_prefix("background.")
                .is_some_and(|name| bindings.receivers.contains_key(name))
                || bindings
                    .instances
                    .values()
                    .any(|registry| registry.declares_action(name))
        })
        .unwrap_or(false)
}

fn status_json(status: JobStatus) -> Value {
    match status {
        JobStatus::Queued => json!({"status":"queued"}),
        JobStatus::Running => json!({"status":"running"}),
        JobStatus::Acknowledged { result } => json!({"status":"acknowledged","receipt":result}),
        JobStatus::AcknowledgedResultOmitted => {
            json!({"status":"acknowledged","receipt_omitted":true})
        }
        JobStatus::Failed { .. } => json!({"status":"failed"}),
        JobStatus::DeliveryUnknown { .. } => json!({"status":"delivery_unknown"}),
    }
}

async fn failure(
    code: u16,
    message: &str,
    handler: Option<&str>,
    ctx: &mut Context,
    state: &AppState,
    target: Option<&str>,
) -> BuiltinResult {
    if let Some(handler) = handler {
        let previous = ctx.insert("$1".into(), json!({"status":code,"message":message}));
        let result = invoke_func(state, handler, ctx, &[], target).await;
        if let Some(previous) = previous {
            ctx.insert("$1".into(), previous);
        } else {
            ctx.remove("$1");
        }
        result
    } else {
        BuiltinResult::Respond(code, message.into())
    }
}

/// Handle package and receiver commands using the current app bindings.
pub(crate) async fn dispatch(
    name: &str,
    args: &[String],
    ctx: &mut Context,
    state: &AppState,
    target: Option<&str>,
) -> Option<BuiltinResult> {
    if !name.contains('.') {
        return None;
    }
    let receiver = name.strip_prefix("background.").filter(|receiver| {
        !receiver.is_empty()
            && args
                .first()
                .is_some_and(|op| matches!(op.as_str(), "queue" | "status"))
    });
    let declared = state.doc.declares_package_command(name);
    let bindings = match BINDINGS.try_with(Arc::clone) {
        Ok(bindings) => bindings,
        Err(_) if declared || receiver.is_some() => {
            return Some(BuiltinResult::Error(format!(
                "{name}: no runtime binding is available"
            )));
        }
        Err(_) => return None,
    };
    let action = declared
        || bindings
            .instances
            .values()
            .any(|registry| registry.declares_action(name));
    if !action && receiver.is_none() {
        return None;
    }
    let (arguments, handler) = match args {
        [_, _] => (&args[..], None),
        [_, _, keyword, handler] if keyword == "catch" && is_identifier(handler) => {
            (&args[..2], Some(handler.as_str()))
        }
        _ => {
            return Some(BuiltinResult::Error(format!(
                "{name}: expected two arguments and optional `catch handler`"
            )))
        }
    };
    if handler
        .is_some_and(|name| !matches!(ctx.get(&format!("func:{name}")), Some(Value::Array(_))))
    {
        return Some(BuiltinResult::Error(format!(
            "{name}: catch handler is not defined"
        )));
    }
    let destination = target.unwrap_or(LAST_EXEC_RESULT);
    if !is_identifier(destination) || is_value_name(&state.doc, destination) {
        return Some(BuiltinResult::Error(format!(
            "{name}: target must be a writable simple name"
        )));
    }
    let input = match resolve_path(ctx, &arguments[1], None) {
        Some(value) => value,
        None => {
            return Some(BuiltinResult::Error(format!(
                "{name}: input value is not defined"
            )))
        }
    };
    let result = if action {
        let Some(registry) = bindings.instances.get(&arguments[0]) else {
            return Some(BuiltinResult::Error(format!(
                "{name}: extension instance binding is unavailable"
            )));
        };
        if !registry.declares_action(name) {
            return Some(BuiltinResult::Error(format!(
                "{name}: action is unavailable on this instance"
            )));
        }
        let outcome = classify(registry.invoke_outcome(name, input).await);
        let _ = RECEIVER_OUTCOME.try_with(|summary| {
            let mut summary = summary.borrow_mut();
            match &outcome {
                ExecutionOutcome::Acknowledged(receipt) => summary.receipt = Some(receipt.clone()),
                ExecutionOutcome::DeliveryUnknown => summary.unknown = true,
                ExecutionOutcome::Failed => {}
            }
        });
        match outcome {
            ExecutionOutcome::Acknowledged(result) => Ok(result),
            ExecutionOutcome::Failed => Err((503, "extension action was not accepted")),
            ExecutionOutcome::DeliveryUnknown => {
                Err((502, "extension delivery outcome is unknown"))
            }
        }
    } else {
        let Some(queue) = bindings.receivers.get(receiver.expect("receiver command")) else {
            return Some(BuiltinResult::Error(format!(
                "{name}: receiver binding is unavailable"
            )));
        };
        match arguments[0].as_str() {
            "queue" => match queue.enqueue(input) {
                Ok(id) => Ok(json!(id.to_string())),
                Err(EnqueueError::Full) => Err((503, "background queue is full")),
                Err(EnqueueError::Closed) => Err((503, "background queue is closed")),
                Err(EnqueueError::InputTooLarge) => {
                    Err((413, "background queue input is too large"))
                }
            },
            "status" => {
                let id = input.as_str().and_then(|id| Uuid::parse_str(id).ok());
                match id {
                    None => Err((400, "invalid queue ID")),
                    Some(id) => match queue.status(id) {
                        Ok(status) => Ok(status_json(status)),
                        Err(_) => Err((404, "queue ID is unknown or expired")),
                    },
                }
            }
            _ => unreachable!(),
        }
    };
    Some(match result {
        Ok(value) => {
            ctx.insert(destination.to_owned(), value);
            BuiltinResult::Ok
        }
        Err((code, message)) => failure(code, message, handler, ctx, state, target).await,
    })
}
