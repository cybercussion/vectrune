#![cfg(not(target_arch = "wasm32"))]

//! Opt-in interoperability tests with a trusted Kafka extension and test broker.

use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use rune_runtime::background_jobs::action_queue;
use rune_runtime::background_jobs::queue::{JobStatus, QueueConfig, UnknownReason};
use rune_runtime::builtins::Context;
use rune_runtime::core::{
    extract_data_sources, extract_schemas,
    strict_steps::{NativeActionDeclaration, StrictSteps},
    AppState,
};
use rune_runtime::native::abi::InvocationError;
use rune_runtime::native::actions::{ActionDeclaration, ActionPlan, ActionRegistry};
use rune_runtime::native::dispatch::RouteBindings;
use rune_runtime::native::worker::NativeExtensionWorker;
use rune_runtime::rune_ast::Value as RuneValue;
use rune_runtime::rune_parser::parse_rune;
use serde_json::{json, Value};
use std::{collections::BTreeMap, env, path::PathBuf, sync::Arc};
use tower::ServiceExt;

async fn registry(bootstrap: &str, timeout: u32) -> ActionRegistry {
    let path = PathBuf::from(
        env::var_os("VECTRUNE_KAFKA_TEST_LIBRARY").expect("trusted test library path required"),
    );
    assert!(path.is_absolute(), "test library path must be absolute");
    let plan = ActionPlan::compile(
        &[ActionDeclaration {
            owner: "kafka".into(),
            actions: ["kafka.info", "kafka.publish", "kafka.poll"]
                .iter()
                .map(|name| (*name).into())
                .collect(),
        }],
        &[],
    )
    .unwrap();
    let mut registry = plan.into_registry();
    let config = json!({"producer": {
        "security": "plaintext",
        "bootstrap_servers": bootstrap,
        "delivery_timeout_ms": timeout
    }});
    let (worker, _) = unsafe {
        NativeExtensionWorker::start_bounded(path, config, 2)
            .await
            .expect("initialize trusted test extension")
    };
    if let Err((error, mut worker)) = registry.attach("kafka", worker) {
        worker.shutdown().await.unwrap();
        panic!("attach failed: {error}");
    }
    registry
}

fn assert_status(error: &anyhow::Error, status: i32, body: Value) {
    let response = &error.downcast_ref::<InvocationError>().unwrap().0;
    assert_eq!(response.status, status);
    assert_eq!(response.body, body);
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "loads a trusted test extension and writes to an isolated plaintext broker"]
async fn strict_rune_action_publishes_to_kafka() {
    let bootstrap = env::var("VECTRUNE_KAFKA_TEST_BOOTSTRAP").expect("test bootstrap required");
    let topic = env::var("VECTRUNE_KAFKA_TEST_TOPIC").expect("test topic required");
    let doc = parse_rune("@App\ntype = REST\n@Schema/Order\nid = number\nname = string\n").unwrap();
    let state = AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::new(),
    };
    let steps = StrictSteps::compile_with_native_actions(
        &[
            RuneValue::String("verify body as Order into order".into()),
            RuneValue::String("key = to-string order.id".into()),
            RuneValue::String("payload = to-string order".into()),
            RuneValue::String("event = { topic: topic, key: key, payload: payload }".into()),
            RuneValue::String("receipt = kafka.publish orders event".into()),
        ],
        &[NativeActionDeclaration {
            instance: "orders".into(),
            action: "kafka.publish".into(),
        }],
    )
    .unwrap();
    let mut registry = registry(&bootstrap, 10_000).await;
    let mut ctx = Context::new();
    ctx.insert("topic".into(), json!(topic));
    ctx.insert("body".into(), json!(r#"{"id":42,"name":"strict"}"#));
    let bindings = BTreeMap::from([("orders".to_string(), &registry)]);
    let mut invalid = ctx.clone();
    invalid.insert("body".into(), json!(r#"{"id":"bad","name":"strict"}"#));
    assert!(steps
        .execute_with_native_actions(&state, &mut invalid, &bindings)
        .await
        .is_err());
    assert!(!invalid.contains_key("receipt"));
    steps
        .execute_with_native_actions(&state, &mut ctx, &bindings)
        .await
        .unwrap();
    assert_eq!(ctx["receipt"]["partition"], 0);
    assert!(ctx["receipt"]["offset"].as_i64().unwrap() >= 0);
    registry.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "loads a trusted test extension and writes to an isolated plaintext broker"]
async fn registry_publishes_to_kafka() {
    let bootstrap = env::var("VECTRUNE_KAFKA_TEST_BOOTSTRAP").expect("test bootstrap required");
    let topic = env::var("VECTRUNE_KAFKA_TEST_TOPIC").expect("test topic required");
    let mut registry = registry(&bootstrap, 10_000).await;
    assert_eq!(
        registry.invoke("kafka.info", json!(null)).await.unwrap(),
        json!({"prototype":true,"producer":true,"consumer":false,"broker_connection":"not_checked"})
    );
    let error = registry
        .invoke(
            "kafka.publish",
            json!({"topic":"bad/topic","payload":"secret"}),
        )
        .await
        .unwrap_err();
    assert_status(&error, 1, json!({"error":"invalid input"}));
    assert!(!format!("{error:?}").contains("secret"));
    let first = registry
        .invoke(
            "kafka.publish",
            json!({"topic":topic,"key":"host-key","payload":"host-message"}),
        )
        .await
        .unwrap();
    let second = registry
        .invoke(
            "kafka.publish",
            json!({"topic":topic,"key":null,"payload":"host-second"}),
        )
        .await
        .unwrap();
    assert_eq!(first["partition"], 0);
    assert_eq!(second["partition"], 0);
    let offset = first["offset"].as_i64().unwrap();
    assert!(offset >= 0);
    assert_eq!(second["offset"], offset + 1);
    let error = registry
        .invoke("kafka.poll", json!(null))
        .await
        .unwrap_err();
    assert_status(
        &error,
        2,
        json!({"error":"Kafka operations are not implemented"}),
    );
    registry.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "loads a trusted test extension and requires a known unavailable address"]
async fn registry_surfaces_unknown_delivery_and_disables_producer() {
    let bootstrap =
        env::var("VECTRUNE_KAFKA_TEST_UNAVAILABLE").expect("unavailable test address required");
    let mut registry = registry(&bootstrap, 1000).await;
    let record = json!({"topic":"events","payload":"secret"});
    let error = registry
        .invoke("kafka.publish", record.clone())
        .await
        .unwrap_err();
    assert_status(&error, 5, json!({"error":"delivery_unknown"}));
    assert!(!format!("{error:?}").contains("secret"));
    let error = registry.invoke("kafka.publish", record).await.unwrap_err();
    assert_status(&error, 6, json!({"error":"producer_unavailable"}));
    registry.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "loads a trusted test extension and requires a known unavailable address"]
async fn strict_rune_action_preserves_unknown_delivery_status() {
    let bootstrap =
        env::var("VECTRUNE_KAFKA_TEST_UNAVAILABLE").expect("unavailable test address required");
    let doc = parse_rune("@App\ntype = REST\n").unwrap();
    let state = AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::new(),
    };
    let steps = StrictSteps::compile_with_native_actions(
        &[RuneValue::String(
            "receipt = kafka.publish orders event".into(),
        )],
        &[NativeActionDeclaration {
            instance: "orders".into(),
            action: "kafka.publish".into(),
        }],
    )
    .unwrap();
    let mut registry = registry(&bootstrap, 1000).await;
    let mut ctx = Context::new();
    ctx.insert(
        "event".into(),
        json!({"topic":"events","payload":"private"}),
    );
    ctx.insert("receipt".into(), json!("preserved"));
    let bindings = BTreeMap::from([("orders".to_string(), &registry)]);
    let error = steps
        .execute_with_native_actions(&state, &mut ctx, &bindings)
        .await
        .unwrap_err();
    assert_status(&error, 5, json!({"error":"delivery_unknown"}));
    assert_eq!(ctx["receipt"], "preserved");
    assert!(!format!("{error:?}").contains("private"));
    let error = steps
        .execute_with_native_actions(&state, &mut ctx, &bindings)
        .await
        .unwrap_err();
    assert_status(&error, 6, json!({"error":"producer_unavailable"}));
    registry.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "loads a trusted test extension and writes to an isolated plaintext broker"]
async fn queued_publish_reports_broker_acknowledgement() {
    let bootstrap = env::var("VECTRUNE_KAFKA_TEST_BOOTSTRAP").expect("test bootstrap required");
    let topic = env::var("VECTRUNE_KAFKA_TEST_TOPIC").expect("test topic required");
    let registry = Arc::new(registry(&bootstrap, 10_000).await);
    let (queue, worker) = action_queue::start(
        QueueConfig {
            capacity: 2,
            completed_retention: 2,
            max_input_bytes: 4096,
            max_result_bytes: 4096,
        },
        Arc::clone(&registry),
        "kafka.publish",
    )
    .unwrap();
    let id = queue
        .enqueue(json!({"topic": topic, "payload": "queued-host-message"}))
        .unwrap();
    worker.drain_and_join().await.unwrap();
    match queue.status(id).unwrap() {
        JobStatus::Acknowledged { result } => {
            assert_eq!(result["partition"], 0);
            assert!(result["offset"].as_i64().unwrap() >= 0);
        }
        other => panic!("expected broker acknowledgement, got {other:?}"),
    }
    let mut registry =
        Arc::try_unwrap(registry).unwrap_or_else(|_| panic!("worker retained registry"));
    registry.shutdown().await.unwrap();
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "loads a trusted test extension and requires a known unavailable address"]
async fn queued_publish_reports_unknown_delivery_without_retry() {
    let bootstrap =
        env::var("VECTRUNE_KAFKA_TEST_UNAVAILABLE").expect("unavailable test address required");
    let registry = Arc::new(registry(&bootstrap, 1000).await);
    let (queue, worker) = action_queue::start(
        QueueConfig {
            capacity: 2,
            completed_retention: 2,
            max_input_bytes: 4096,
            max_result_bytes: 4096,
        },
        Arc::clone(&registry),
        "kafka.publish",
    )
    .unwrap();
    let first = queue
        .enqueue(json!({"topic": "events", "payload": "private"}))
        .unwrap();
    let second = queue
        .enqueue(json!({"topic": "events", "payload": "private"}))
        .unwrap();
    worker.drain_and_join().await.unwrap();
    assert_eq!(
        queue.status(first).unwrap(),
        JobStatus::DeliveryUnknown {
            reason: UnknownReason::HostReported
        }
    );
    assert!(matches!(
        queue.status(second).unwrap(),
        JobStatus::Failed { .. }
    ));
    let mut registry =
        Arc::try_unwrap(registry).unwrap_or_else(|_| panic!("worker retained registry"));
    registry.shutdown().await.unwrap();
}

async fn request(router: &Router, method: &str, path: &str, body: String) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "loads a trusted test extension and writes to an isolated plaintext broker"]
async fn rest_routes_publish_directly_and_through_the_queue() {
    let bootstrap = env::var("VECTRUNE_KAFKA_TEST_BOOTSTRAP").expect("test bootstrap required");
    let topic = env::var("VECTRUNE_KAFKA_TEST_TOPIC").expect("test topic required");
    let doc = parse_rune(
        r#"
@App
type = REST
@Route/POST /direct
run:
    event = parse-json body
    receipt = kafka.publish orders event
    respond 201 receipt
@Route/POST /async
run:
    event = parse-json body
    id = background.orderToKafka queue event
    respond 202 id
@Route/GET /status/{id}
run:
    status = background.orderToKafka status path.params.id
    respond 200 status
"#,
    )
    .unwrap();
    let state = AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::new(),
    };
    let registry = Arc::new(registry(&bootstrap, 10_000).await);
    let (queue, worker) = action_queue::start(
        QueueConfig {
            capacity: 2,
            completed_retention: 2,
            max_input_bytes: 4096,
            max_result_bytes: 4096,
        },
        Arc::clone(&registry),
        "kafka.publish",
    )
    .unwrap();
    let bindings = Arc::new(RouteBindings {
        instances: BTreeMap::from([("orders".into(), Arc::clone(&registry))]),
        receivers: BTreeMap::from([("orderToKafka".into(), queue)]),
    });
    let router = rune_runtime::apps::rest::build_rest_router_with_extension_bindings(
        state,
        Arc::clone(&bindings),
    )
    .await
    .unwrap();
    let direct = json!({"topic": topic, "payload":"vectrune-http-direct-test"});
    let (status, receipt) = request(&router, "POST", "/direct", direct.to_string()).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(receipt["partition"], 0);
    assert!(receipt["offset"].as_i64().unwrap() >= 0);
    let queued = json!({"topic": topic, "payload":"vectrune-http-queued-test"});
    let (status, id) = request(&router, "POST", "/async", queued.to_string()).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    worker.drain_and_join().await.unwrap();
    let (status, result) = request(
        &router,
        "GET",
        &format!("/status/{}", id.as_str().unwrap()),
        String::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["status"], "acknowledged");
    assert_eq!(result["receipt"]["partition"], 0);
    drop(router);
    drop(bindings);
    let mut registry =
        Arc::try_unwrap(registry).unwrap_or_else(|_| panic!("registry still borrowed"));
    registry.shutdown().await.unwrap();
}
