#![cfg(not(target_arch = "wasm32"))]

use axum::{
    body::Body,
    http::{Request, StatusCode},
    Router,
};
use rune_runtime::{
    apps::rest::build_rest_router_with_extension_bindings,
    background_jobs::queue::{self, ExecutionOutcome, QueueConfig},
    core::{extract_data_sources, extract_schemas, AppState},
    native::actions::{ActionDeclaration, ActionPlan},
    native::dispatch::RouteBindings,
    native::worker::NativeExtensionWorker,
    rune_parser::parse_rune,
};
use serde_json::{json, Value};
use std::{path::PathBuf, process::Command, sync::Arc};
use tokio::sync::{mpsc, Semaphore};
use tower::ServiceExt;

async fn request(router: &Router, method: &str, path: &str, body: &str) -> (StatusCode, String) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .body(Body::from(body.to_owned()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 65536)
        .await
        .unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

fn state(source: &str) -> AppState {
    let doc = parse_rune(source).unwrap();
    AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::new(),
    }
}

#[tokio::test]
async fn explicitly_bound_rest_routes_publish_and_handle_uncertain_delivery() {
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
            actions: vec!["kafka.publish".into()],
        }],
        &[],
    )
    .unwrap()
    .into_registry();
    let (worker, _) = unsafe {
        NativeExtensionWorker::start_bounded(path, json!({}), 2)
            .await
            .unwrap()
    };
    if let Err((error, mut worker)) = registry.attach("kafka", worker) {
        worker.shutdown().await.unwrap();
        panic!("attach failed: {error}");
    }
    let registry = Arc::new(registry);
    let bindings = Arc::new(RouteBindings {
        instances: [("orders".into(), Arc::clone(&registry))]
            .into_iter()
            .collect(),
        receivers: Default::default(),
    });
    let app = state(
        r#"
@App
type = REST
@Route/POST /publish
run:
    event = parse-json body
    receipt = kafka.publish orders event
    respond 201 receipt
@Route/POST /catch
run:
    event = parse-json body
    func fallback respond 200 "caught"
    receipt = kafka.publish orders event catch fallback
    respond 200 receipt
@Route/POST /missing-catch
run:
    event = parse-json body
    receipt = kafka.publish orders event catch missing
    respond 200 receipt
"#,
    );
    let router = build_rest_router_with_extension_bindings(app, Arc::clone(&bindings))
        .await
        .unwrap();
    let (status, body) = request(
        &router,
        "POST",
        "/publish",
        r#"{"topic":"events","payload":"hello"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"partition":0,"offset":42})
    );
    let (status, body) = request(
        &router,
        "POST",
        "/publish",
        r#"{"topic":"events","payload":"unknown"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert!(body.contains("unknown"));
    assert!(!body.contains("private"));
    let (status, body) = request(
        &router,
        "POST",
        "/catch",
        r#"{"topic":"events","payload":"unknown"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("caught"));
    let (status, _) = request(
        &router,
        "POST",
        "/missing-catch",
        r#"{"topic":"events","payload":"hello"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    drop(router);
    drop(bindings);
    let mut registry =
        Arc::try_unwrap(registry).unwrap_or_else(|_| panic!("registry still borrowed"));
    registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn routes_can_dispatch_an_unrelated_extension_action() {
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
            owner: "sample".into(),
            actions: vec!["sample.publish".into()],
        }],
        &[],
    )
    .unwrap()
    .into_registry();
    let (worker, _) = unsafe { NativeExtensionWorker::start(path, json!({})).await.unwrap() };
    if let Err((error, mut worker)) = registry.attach("sample", worker) {
        worker.shutdown().await.unwrap();
        panic!("attach failed: {error}");
    }
    let registry = Arc::new(registry);
    let bindings = Arc::new(RouteBindings {
        instances: [("messages".into(), Arc::clone(&registry))]
            .into_iter()
            .collect(),
        receivers: Default::default(),
    });
    let router = build_rest_router_with_extension_bindings(
        state(
            r#"
@App
type = REST
@Route/POST /send
run:
    event = parse-json body
    receipt = sample.publish messages event
    respond 201 receipt
"#,
        ),
        Arc::clone(&bindings),
    )
    .await
    .unwrap();
    let (status, body) = request(&router, "POST", "/send", r#"{"message":"hello"}"#).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap(),
        json!({"accepted":true})
    );
    drop(router);
    drop(bindings);
    let mut registry =
        Arc::try_unwrap(registry).unwrap_or_else(|_| panic!("registry still borrowed"));
    registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn queue_admission_status_and_full_are_scoped_to_bound_router() {
    let gate = Arc::new(Semaphore::new(0));
    let gate_callback = Arc::clone(&gate);
    let (started, mut entered) = mpsc::unbounded_channel();
    let (queue, worker) = queue::start(
        QueueConfig {
            capacity: 1,
            completed_retention: 2,
            max_input_bytes: 4096,
            max_result_bytes: 4096,
        },
        move |_| {
            let gate = Arc::clone(&gate_callback);
            let started = started.clone();
            async move {
                started.send(()).unwrap();
                gate.acquire().await.unwrap().forget();
                Ok::<_, ()>(ExecutionOutcome::Acknowledged(
                    json!({"partition":0,"offset":42}),
                ))
            }
        },
    )
    .unwrap();
    let app = state(
        r#"
@App
type = REST
@Route/POST /queue
run:
    event = parse-json body
    id = background.orderToKafka queue event
    respond 202 id
@Route/GET /status/{id}
run:
    result = background.orderToKafka status path.params.id
    respond 200 result
@Route/POST /catch
run:
    event = parse-json body
    func fallback respond 200 $1
    result = background.orderToKafka queue event catch fallback
    respond 200 result
"#,
    );
    let bindings = Arc::new(RouteBindings {
        instances: Default::default(),
        receivers: [("orderToKafka".into(), queue.clone())]
            .into_iter()
            .collect(),
    });
    let router = build_rest_router_with_extension_bindings(app.clone(), bindings)
        .await
        .unwrap();
    let (status, id) = request(&router, "POST", "/queue", "{}").await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let id: String = serde_json::from_str(&id).unwrap();
    entered.recv().await.unwrap();
    let (status, body) = request(&router, "GET", &format!("/status/{id}"), "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["status"],
        "running"
    );
    assert_eq!(
        request(&router, "POST", "/queue", "{}").await.0,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        request(&router, "POST", "/queue", "{}").await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let (status, body) = request(&router, "POST", "/catch", "{}").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("503"));
    assert!(body.contains("background queue is full"));
    assert_eq!(
        request(&router, "GET", "/status/not-a-uuid", "").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(
            &router,
            "GET",
            &format!("/status/{}", uuid::Uuid::new_v4()),
            ""
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let ordinary = rune_runtime::apps::rest::build_rest_router(app).await;
    assert_eq!(
        request(&ordinary, "POST", "/queue", "{}").await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    gate.add_permits(2);
    worker.drain_and_join().await.unwrap();
    let (_, body) = request(&router, "GET", &format!("/status/{id}"), "").await;
    assert_eq!(
        serde_json::from_str::<Value>(&body).unwrap()["status"],
        "acknowledged"
    );
}
