#![cfg(not(target_arch = "wasm32"))]

use axum::{http::StatusCode, routing::get, Json, Router};
use rune_runtime::{
    builtins::Context,
    core::{extract_data_sources, extract_schemas, strict_steps::StrictSteps, AppState},
    rune_ast::Value,
    rune_parser::parse_rune,
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{net::TcpListener, task::JoinHandle};

fn state(source: &str) -> AppState {
    let doc = parse_rune(source).unwrap();
    AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::new(),
    }
}

fn plan(lines: &[&str]) -> StrictSteps {
    StrictSteps::compile(
        &lines
            .iter()
            .map(|s| Value::String((*s).into()))
            .collect::<Vec<_>>(),
    )
    .unwrap()
}

async fn server() -> (String, JoinHandle<()>) {
    let routes = Router::new()
        .route("/ok", get(|| async { Json(json!({"value": 42})) }))
        .route(
            "/headers",
            get(|headers: axum::http::HeaderMap| async move {
                Json(json!({"header": headers.get("x-test").unwrap().to_str().unwrap()}))
            }),
        )
        .route(
            "/missing",
            get(|| async { (StatusCode::NOT_FOUND, "private response") }),
        )
        .route("/text", get(|| async { "not json" }))
        .route(
            "/large",
            get(|| async { Json(json!({"large": "x".repeat(1000)})) }),
        )
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                Json(json!({"late": true}))
            }),
        )
        .route(
            "/redirect",
            get(|| async { (StatusCode::FOUND, [("location", "/ok")]) }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
    (base, handle)
}

#[tokio::test]
async fn fetch_json_succeeds_and_matches_regular_execution() {
    let (base, server) = server().await;
    let app = state("@App\ntype = REST\n");
    let steps = vec![Value::String(
        "result = fetch-json endpoint options opts".into(),
    )];
    let plan = StrictSteps::compile(&steps).unwrap();
    let mut ctx = Context::new();
    ctx.insert("endpoint".into(), json!(format!("{base}/headers")));
    ctx.insert(
        "opts".into(),
        json!({"headers": {"X-Test": "ok"}, "timeout_ms": 1000}),
    );
    let mut regular = ctx.clone();
    plan.execute_async(&app, &mut ctx).await.unwrap();
    assert_eq!(ctx["result"], json!({"header": "ok"}));
    assert_eq!(ctx["___last_exec_result___"], ctx["result"]);
    assert_eq!(
        rune_runtime::core::execute_steps_outcome(app, &steps, &mut regular).await,
        rune_runtime::core::StepOutcome::Completed
    );
    assert_eq!(ctx, regular);
    server.abort();
}

#[tokio::test]
async fn failures_are_reported_without_replacing_targets_or_leaking_response() {
    let (base, server) = server().await;
    let app = state("@App\ntype = REST\n");
    let plan = plan(&[
        "earlier = 1",
        "result = fetch-json endpoint options opts",
        "later = 2",
    ]);
    for (url, opts, expected) in [
        (
            format!("{base}/missing?secret=hidden"),
            json!({}),
            "HTTP 404",
        ),
        (format!("{base}/text"), json!({}), "valid JSON"),
        (
            format!("{base}/large"),
            json!({"max_body_bytes": 10}),
            "exceeded",
        ),
        (
            format!("{base}/slow"),
            json!({"timeout_ms": 30}),
            "timed out",
        ),
        (
            format!("{base}/redirect"),
            json!({"redirect": "error"}),
            "redirect blocked",
        ),
        (
            format!("{base}/ok"),
            json!({"unknown": 1}),
            "unknown option",
        ),
        ("file:///tmp/nope".into(), json!({}), "scheme"),
    ] {
        let mut ctx = Context::new();
        ctx.insert("endpoint".into(), json!(url));
        ctx.insert("opts".into(), opts);
        ctx.insert("result".into(), json!("preserved"));
        ctx.insert("___last_exec_result___".into(), json!("preserved"));
        let err = plan.execute_async(&app, &mut ctx).await.unwrap_err();
        assert_eq!(err.step, 2);
        assert!(err.message.contains(expected), "{}", err.message);
        assert!(!err.message.contains("hidden") && !err.message.contains("private response"));
        assert_eq!(ctx["result"], "preserved");
        assert_eq!(ctx["___last_exec_result___"], "preserved");
        assert_eq!(ctx["earlier"], 1);
        assert!(!ctx.contains_key("later"));
    }
    server.abort();
}

#[test]
fn malformed_steps_and_readonly_writes_fail_before_execution() {
    for step in [
        "result = fetch-json",
        "result = fetch-json \"https://example.invalid\"",
        "result = fetch-json null",
        "result = fetch-json endpoint then handler",
        "result = fetch-json endpoint catch handler",
        "result = fetch-json endpoint options",
        "result = fetch-json endpoint options settings extra",
        "fetch-json endpoint",
        "result = fetch endpoint",
    ] {
        assert!(
            StrictSteps::compile(&[Value::String(step.into())]).is_err(),
            "{step}"
        );
    }
    let plan = plan(&["earlier = 1", "result = fetch-json endpoint"]);
    for values in ["result = fixed", "___last_exec_result___ = fixed"] {
        let mut ctx = Context::new();
        let err = plan
            .execute(&state(&format!("@Values\n{values}\n")), &mut ctx)
            .unwrap_err();
        assert_eq!(err.step, 2);
        assert!(ctx.is_empty());
    }
    let mut ctx = Context::new();
    let err = plan
        .execute(&state("@App\ntype = REST\n"), &mut ctx)
        .unwrap_err();
    assert!(err.message.contains("asynchronous"));
    assert!(ctx.is_empty());
}

#[tokio::test]
async fn async_preflight_and_missing_options_leave_context_unchanged() {
    let plan = plan(&["earlier = 1", "result = fetch-json endpoint options opts"]);
    let mut ctx = Context::new();
    let err = plan
        .execute_async(
            &state("@Values\n___last_exec_result___ = fixed\n"),
            &mut ctx,
        )
        .await
        .unwrap_err();
    assert_eq!(err.step, 2);
    assert!(ctx.is_empty());

    ctx.insert("endpoint".into(), json!("https://example.invalid"));
    let err = plan
        .execute_async(&state("@App\ntype = REST\n"), &mut ctx)
        .await
        .unwrap_err();
    assert!(err.message.contains("options binding"));
    assert_eq!(ctx["earlier"], 1);
    assert!(!ctx.contains_key("result"));

    let missing_plan =
        StrictSteps::compile(&[Value::String("result = fetch-json endpoint".into())]).unwrap();
    for value in [None, Some(json!(42)), Some(json!("not a URL"))] {
        let mut ctx = Context::new();
        if let Some(value) = value {
            ctx.insert("endpoint".into(), value);
        }
        ctx.insert("result".into(), json!("preserved"));
        let before = ctx.clone();
        let err = missing_plan
            .execute_async(&state("@App\ntype = REST\n"), &mut ctx)
            .await
            .unwrap_err();
        assert_eq!(err.step, 1);
        assert_eq!(ctx, before);
    }
}
