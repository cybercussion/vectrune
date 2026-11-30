#![cfg(not(target_arch = "wasm32"))]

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

#[tokio::test]
async fn unavailable_kafka_and_queue_commands_cannot_report_success() {
    for step in [
        "receipt = kafka.publish orders event",
        "kafka.publish orders event",
        "receipt = kafka.publish orders event catch failed",
        "queueId = background.orderToKafka queue event",
        "status = background.orderToKafka status queueId",
    ] {
        let source = format!("@App\ntype = REST\n@Route/POST /orders\nrun:\n    {step}\n    respond 201 \"accepted\"\n");
        let doc = parse_rune(&source).unwrap();
        let state = AppState {
            schemas: Arc::new(extract_schemas(&doc)),
            data_sources: Arc::new(extract_data_sources(&doc)),
            doc: Arc::new(doc),
            path: PathBuf::new(),
        };
        let response = build_app_router(state)
            .await
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/orders")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "{step}"
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert!(!String::from_utf8_lossy(&body).contains("accepted"));
    }
}
