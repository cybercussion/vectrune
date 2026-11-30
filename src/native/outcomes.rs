//! Conservative host interpretation of extension-provided execution outcomes.

use crate::{background_jobs::queue::ExecutionOutcome, native::worker::NativeWorkerBusy};
use serde_json::Value;

/// Malformed reports and post-admission failures must never imply failure
/// before side effects. Busy is known to have rejected before invocation.
pub fn classify(result: anyhow::Result<Value>) -> ExecutionOutcome {
    match result {
        Ok(Value::Object(mut body)) => match body.remove("outcome") {
            Some(Value::String(outcome)) if outcome == "acknowledged" && body.len() == 1 => {
                match body.remove("result") {
                    Some(result) => ExecutionOutcome::Acknowledged(result),
                    None => ExecutionOutcome::DeliveryUnknown,
                }
            }
            Some(Value::String(outcome)) if outcome == "failed" && body.is_empty() => {
                ExecutionOutcome::Failed
            }
            _ => ExecutionOutcome::DeliveryUnknown,
        },
        Ok(_) => ExecutionOutcome::DeliveryUnknown,
        Err(error) if error.downcast_ref::<NativeWorkerBusy>().is_some() => {
            ExecutionOutcome::Failed
        }
        Err(_) => ExecutionOutcome::DeliveryUnknown,
    }
}
