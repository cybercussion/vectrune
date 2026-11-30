#![cfg(not(target_arch = "wasm32"))]

use rune_runtime::{
    background_jobs::action_queue,
    background_jobs::queue::QueueConfig,
    native::actions::{ActionDeclaration, ActionPlan},
};
use std::sync::Arc;

#[test]
fn queue_requires_a_declared_and_attached_publish_worker() {
    let config = QueueConfig {
        capacity: 1,
        completed_retention: 1,
        max_input_bytes: 4096,
        max_result_bytes: 4096,
    };
    let empty = Arc::new(ActionPlan::compile(&[], &[]).unwrap().into_registry());
    let error = match action_queue::start(config, empty, "kafka.publish") {
        Err(error) => error,
        Ok(_) => panic!("missing action accepted"),
    };
    assert!(error.to_string().contains("unknown native action"));
    let unattached = Arc::new(
        ActionPlan::compile(
            &[ActionDeclaration {
                owner: "kafka".into(),
                actions: vec!["kafka.publish".into()],
            }],
            &[],
        )
        .unwrap()
        .into_registry(),
    );
    let error = match action_queue::start(config, unattached, "kafka.publish") {
        Err(error) => error,
        Ok(_) => panic!("unattached worker accepted"),
    };
    assert!(error
        .to_string()
        .contains("not all native extension workers"));
}
