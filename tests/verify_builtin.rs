use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use rune_runtime::{
    apps::build_app_router,
    core::{extract_data_sources, extract_schemas, AppState},
    rune_parser::parse_rune,
};
use std::{path::PathBuf, sync::Arc};
use tower::ServiceExt;

const SOURCE: &str = include_str!("../examples/api/verify_order.rune");

async fn request(source: &str, body: &str) -> (StatusCode, String) {
    let doc = parse_rune(source).unwrap();
    let state = AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::from("verify-test.rune"),
    };
    let response = build_app_router(state)
        .await
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/orders")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

#[tokio::test]
async fn verifies_json_and_nested_schema_arrays() {
    let body = r#"{"id":1,"name":"Ada","email":"a@example.test","skus":[{"id":2,"price":4.5,"amount":3}],"extra":true}"#;
    let (status, response) = request(SOURCE, body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&response).unwrap(),
        serde_json::from_str::<serde_json::Value>(body).unwrap()
    );
    for bad in [
        "not JSON",
        "null",
        r#"{"id":1,"name":"Ada","email":"a","skus":{}}"#,
        r#"{"id":1,"name":"Ada","email":"a","skus":[{"id":2,"price":"bad","amount":3}]}"#,
        r#"{"id":1,"name":"Ada","email":"a","skus":[{"id":2}]}"#,
        r#"{"id":"1","name":"Ada","email":"a","skus":[]}"#,
    ] {
        let (status, _) = request(SOURCE, bad).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
    }
}

#[tokio::test]
async fn invalid_schema_and_readonly_target_fail_closed() {
    let body = r#"{"id":1,"name":"Ada","email":"a","skus":[]}"#;
    let unknown = SOURCE.replace("skus = [Sku]", "skus = [Missing]");
    assert_eq!(
        request(&unknown, body).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let invalid = SOURCE.replace(
        "verify body as Order into order",
        "verify body as Order into order extra",
    );
    assert_eq!(
        request(&invalid, body).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    let readonly = SOURCE.replace(
        "@Schema/Order",
        "@Values\norder = \"keep\"\n\n@Schema/Order",
    );
    assert_eq!(
        request(&readonly, body).await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[tokio::test]
async fn verifies_scalar_arrays_and_nested_objects() {
    let source = SOURCE
        .replace(
            "skus = [Sku]",
            "skus = [Sku]\ntags = [string]\nshipping = Address",
        )
        .replace(
            "@Schema/Sku",
            "@Schema/Address\nactive = bool\n\n@Schema/Sku",
        );
    let body = r#"{"id":1,"name":"Ada","email":"a","skus":[],"tags":["x","y"],"shipping":{"active":true}}"#;
    assert_eq!(request(&source, body).await.0, StatusCode::OK);
    assert_eq!(
        request(&source, &body.replace(r#""x","y""#, r#""x",1"#))
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(
            &source,
            &body.replace(r#""active":true"#, r#""active":"true""#)
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[test]
fn developer_diagnostics_recognize_verify_and_its_schema() {
    let doc = parse_rune(SOURCE).unwrap();
    assert!(rune_runtime::cli::developer::check(&doc).is_empty());
    let missing = SOURCE.replace("as Order into", "as Missing into");
    let doc = parse_rune(&missing).unwrap();
    assert!(rune_runtime::cli::developer::check(&doc)
        .iter()
        .any(|diagnostic| diagnostic.code == "schema-reference"));
}

#[test]
fn verify_preserves_context_on_failure_and_preserves_raw_body_on_success() {
    use rune_runtime::builtins::{
        builtin::verify::builtin_verify, BuiltinResult, Context, LAST_EXEC_RESULT,
    };
    use serde_json::json;
    let doc = parse_rune(SOURCE).unwrap();
    let state = AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::from("verify-test.rune"),
    };
    let args: Vec<String> = ["body", "as", "Order", "into", "order"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut ctx = Context::new();
    ctx.insert("body".into(), json!(r#"{"id":1}"#));
    ctx.insert("order".into(), json!("old"));
    ctx.insert(LAST_EXEC_RESULT.into(), json!("previous"));
    let before = ctx.clone();
    assert!(matches!(
        builtin_verify(&args, &mut ctx, &state),
        BuiltinResult::Respond(400, _)
    ));
    assert_eq!(ctx, before);
    ctx.insert(
        "body".into(),
        json!(r#"{"id":1,"name":"Ada","email":"a","skus":[]}"#),
    );
    let raw = ctx["body"].clone();
    assert!(matches!(
        builtin_verify(&args, &mut ctx, &state),
        BuiltinResult::Ok
    ));
    assert_eq!(ctx["body"], raw);
    assert_eq!(ctx["order"]["id"], 1);
    assert_eq!(ctx[LAST_EXEC_RESULT], "previous");
}

#[tokio::test]
async fn swagger_describes_arrays_and_verify_failure() {
    let doc = parse_rune(SOURCE).unwrap();
    let state = AppState {
        schemas: Arc::new(extract_schemas(&doc)),
        data_sources: Arc::new(extract_data_sources(&doc)),
        doc: Arc::new(doc),
        path: PathBuf::from("verify-test.rune"),
    };
    let response = build_app_router(state)
        .await
        .oneshot(
            Request::builder()
                .uri("/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        body["components"]["schemas"]["Order"]["properties"]["skus"],
        serde_json::json!({"type":"array","items":{"$ref":"#/components/schemas/Sku"}})
    );
    assert!(body["paths"]["/orders"]["post"]["responses"]["400"].is_object());
}
