#![cfg(not(target_arch = "wasm32"))]

use rune_runtime::{
    background_jobs::queue::JobStatus,
    background_jobs::receivers,
    core::AppState,
    native::actions::{ActionDeclaration, ActionPlan},
    native::dispatch::RouteBindings,
    native::worker::NativeExtensionWorker,
    rune_parser::parse_rune,
};
use serde_json::json;
use std::{collections::BTreeMap, process::Command, sync::Arc};

fn compile(job: &str) -> anyhow::Result<Vec<receivers::Receiver>> {
    receivers::compile(&parse_rune(job).unwrap())
}

#[test]
fn accepts_a_block_with_core_and_package_commands() {
    let jobs = compile("@BackgroundJob/deliver\nmode = receiver\nonreceive(item):\n    event = { message: item }\n    receipt = sample.publish sender event\n    log \"done\"\n").unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].name, "deliver");
}

#[test]
fn rejects_invalid_receiver_declarations() {
    for job in [
        "@BackgroundJob/a\nmode = receiver\nrun:\n    log \"unexpected\"\n",
        "@BackgroundJob/a\nmode = receiver\nonreceive(event):\n    log event\nrun:\n    log \"unexpected\"\n",
        "@BackgroundJob/a\nmode = receiver\nonreceive(event):\n",
        "@BackgroundJob/a\nmode = receiver\ncapacity = 0\nonreceive(event):\n    log event\n",
        "@BackgroundJob/a\nmode = receiver\ncompleted_retention = 10001\nonreceive(event):\n    log event\n",
        "@BackgroundJob/a\nmode = receiver\nmax_input_bytes = 8388609\nonreceive(event):\n    log event\n",
        "@BackgroundJob/a\nmode = receiver\non_failure = continue\nonreceive(event):\n    log event\n",
    ] {
        assert!(compile(job).is_err(), "{job}");
    }
}

#[tokio::test]
async fn validated_receivers_dispatch_to_the_supplied_producer_and_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(format!(
        "{}fixture{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    let output = Command::new("rustc")
        .args(["--crate-type", "cdylib", "--edition", "2021"])
        .arg("tests/fixtures/native_extension.rs")
        .arg("-o")
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut registry = ActionPlan::compile(
        &[ActionDeclaration {
            owner: "kafka".into(),
            actions: vec!["kafka.publish".into(), "sample.publish".into()],
        }],
        &[],
    )
    .unwrap()
    .into_registry();
    let (worker, _) = unsafe {
        NativeExtensionWorker::start_bounded(path, json!({}), 8)
            .await
            .unwrap()
    };
    if let Err((error, mut worker)) = registry.attach("kafka", worker) {
        worker.shutdown().await.unwrap();
        panic!("attach failed: {error}");
    }
    let registry = Arc::new(registry);
    let bindings = Arc::new(RouteBindings {
        instances: BTreeMap::from([("orders".to_owned(), Arc::clone(&registry))]),
        receivers: BTreeMap::new(),
    });
    let source = r#"
@BackgroundJob/orderToKafka
mode = receiver
onreceive(event):
    kafka.publish orders event
@BackgroundJob/other
mode = receiver
onreceive(event):
    packet = { message: event.message }
    receipt = sample.publish orders packet
    log "done"
@BackgroundJob/invalid
mode = receiver
onreceive(event):
    misspelled event
@BackgroundJob/partial
mode = receiver
onreceive(event):
    sample.publish orders event
    misspelled event
"#;
    let state = AppState {
        schemas: Arc::default(),
        data_sources: Arc::default(),
        doc: Arc::new(parse_rune(source).unwrap()),
        path: Default::default(),
    };
    let started = receivers::start(compile(source).unwrap(), state, &bindings)
        .await
        .unwrap();
    let queue = started.queues["orderToKafka"].clone();
    let id = queue
        .enqueue(json!({"topic":"events","payload":"hello"}))
        .unwrap();
    let other_queue = started.queues["other"].clone();
    let other_id = other_queue.enqueue(json!({"message":"hello"})).unwrap();
    let unknown_id = queue
        .enqueue(json!({"topic":"events","payload":"unknown"}))
        .unwrap();
    let invalid_queue = started.queues["invalid"].clone();
    let invalid_id = invalid_queue.enqueue(json!({"message":"ignored"})).unwrap();
    let partial_queue = started.queues["partial"].clone();
    let partial_id = partial_queue.enqueue(json!({"message":"hello"})).unwrap();
    started.shutdown().await.unwrap();
    assert_eq!(
        queue.status(id).unwrap(),
        JobStatus::Acknowledged {
            result: json!({"partition":0,"offset":42})
        }
    );
    assert_eq!(
        other_queue.status(other_id).unwrap(),
        JobStatus::Acknowledged {
            result: json!({"accepted":true})
        }
    );
    assert!(matches!(
        queue.status(unknown_id).unwrap(),
        JobStatus::DeliveryUnknown { .. }
    ));
    assert!(matches!(
        invalid_queue.status(invalid_id).unwrap(),
        JobStatus::Failed { .. }
    ));
    assert!(matches!(
        partial_queue.status(partial_id).unwrap(),
        JobStatus::DeliveryUnknown { .. }
    ));
    drop(bindings);
    let mut registry =
        Arc::try_unwrap(registry).unwrap_or_else(|_| panic!("registry still borrowed"));
    registry.shutdown().await.unwrap();
}
