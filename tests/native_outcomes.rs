#![cfg(not(target_arch = "wasm32"))]

use rune_runtime::{
    background_jobs::queue::ExecutionOutcome,
    native::abi::{ExtensionResponse, InvocationError},
    native::outcomes::classify,
    native::worker::NativeWorkerBusy,
};
use serde_json::json;

#[test]
fn generic_outcomes_are_conservative() {
    assert!(matches!(
        classify(Ok(json!({"outcome":"acknowledged","result":{"id":42}}))),
        ExecutionOutcome::Acknowledged(result) if result == json!({"id":42})
    ));
    assert!(matches!(
        classify(Ok(json!({"outcome":"failed"}))),
        ExecutionOutcome::Failed
    ));
    assert!(matches!(
        classify(Err(NativeWorkerBusy.into())),
        ExecutionOutcome::Failed
    ));
    for body in [
        json!({"outcome":"unknown"}),
        json!({"outcome":"acknowledged"}),
        json!({"outcome":"failed", "extra": true}),
        json!({"outcome":"unrecognized"}),
        json!(null),
    ] {
        assert!(matches!(
            classify(Ok(body)),
            ExecutionOutcome::DeliveryUnknown
        ));
    }

    for status in [1, 2, 4, 5, 6, 99] {
        assert!(matches!(
            classify(Err(InvocationError(ExtensionResponse {
                status,
                body: json!({"private":"secret"}),
            })
            .into())),
            ExecutionOutcome::DeliveryUnknown
        ));
    }
}

#[test]
fn host_protocol_names_cannot_be_registered_as_actions() {
    use rune_runtime::native::actions::{ActionDeclaration, ActionPlan};
    for action in [
        "extension.execute",
        "extension.describe",
        "background.queue",
    ] {
        assert!(ActionPlan::compile(
            &[ActionDeclaration {
                owner: "sample".into(),
                actions: vec![action.into()],
            }],
            &[],
        )
        .is_err());
    }
}
