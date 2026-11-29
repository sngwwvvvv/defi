#![cfg(feature = "server")]

use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

#[tokio::test]
async fn version_requires_a_bearer_token() {
    let app = defi::server::router(test_state());
    let res = app
        .oneshot(
            Request::builder()
                .uri("/v1/version")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn version_rejects_a_wrong_token() {
    let app = defi::server::router(test_state());
    let res = app
        .oneshot(
            Request::builder()
                .uri("/v1/version")
                .header("authorization", "Bearer wrong")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn version_with_token_reports_mode_and_sha() {
    let app = defi::server::router(test_state());
    let res = app
        .oneshot(
            Request::builder()
                .uri("/v1/version")
                .header("authorization", "Bearer secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["mode"], "PAPER");
    assert!(json["version"].is_string());
    assert!(json["git_sha"].is_string());
}

fn test_state() -> defi::server::AppState {
    let db = defi::store::Db::connect_lazy("postgres://placeholder").unwrap();
    defi::server::AppState::new(db, "secret", defi::signals::Mode::Paper)
}
