use std::sync::Arc;
use std::time::{Duration, Instant};

use defi::cache::{Cache, CacheConfig};
use defi::error::Error;
use defi::http::{HttpClient, HttpConfig};
use defi::ratelimit::{Limits, Provider, RateLimiter};
use serde::Deserialize;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Debug, Deserialize)]
struct OkBody {
    ok: bool,
}

fn config(max_retries: u32) -> HttpConfig {
    HttpConfig {
        connect_timeout: Duration::from_secs(2),
        total_timeout: Duration::from_secs(3),
        max_retries,
        user_agent: "defi-test".to_string(),
        backoff_base: Duration::from_millis(10),
        max_total_wait: Duration::from_secs(5),
    }
}

fn fast_limiter() -> RateLimiter {
    RateLimiter::new(Limits::custom(
        Provider::Llama,
        10_000,
        Duration::from_secs(1),
    ))
}

fn client(max_retries: u32) -> HttpClient {
    HttpClient::new(config(max_retries), fast_limiter(), None).unwrap()
}

fn client_with_cache(max_retries: u32) -> HttpClient {
    let cache = Arc::new(Cache::open(CacheConfig {
        dir: None,
        enabled: true,
        max_mb: 64,
    }));
    HttpClient::new(config(max_retries), fast_limiter(), Some(cache)).unwrap()
}

#[tokio::test]
async fn retries_429_then_succeeds() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(&server)
        .await;

    let body: OkBody = client(2)
        .get_json(Provider::Llama, &format!("{}/x", server.uri()), &[])
        .await
        .unwrap();

    assert!(body.ok);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn exhausted_retries_return_rate_limited() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .mount(&server)
        .await;

    let err = client(2)
        .get_json::<OkBody>(Provider::Llama, &format!("{}/x", server.uri()), &[])
        .await
        .unwrap_err();

    assert!(matches!(err, Error::RateLimited { .. }));
    assert_eq!(err.exit_code(), 4);
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
}

#[tokio::test]
async fn error_body_in_200_becomes_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"error": {"message": "Token not found"}})),
        )
        .mount(&server)
        .await;

    let err = client(0)
        .get_json::<OkBody>(Provider::Llama, &format!("{}/x", server.uri()), &[])
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Api { .. }));
    assert!(err.to_string().contains("Token not found"));
}

#[tokio::test]
async fn truncated_json_becomes_decode_with_snippet() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{\"ok\":"))
        .mount(&server)
        .await;

    let err = client(0)
        .get_json::<OkBody>(Provider::Llama, &format!("{}/x", server.uri()), &[])
        .await
        .unwrap_err();

    match err {
        Error::Decode { snippet, .. } => assert!(!snippet.is_empty()),
        other => panic!("expected Decode, got {other:?}"),
    }
}

#[tokio::test]
async fn not_found_is_not_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/missing"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let err = client(3)
        .get_json::<OkBody>(Provider::Llama, &format!("{}/missing", server.uri()), &[])
        .await
        .unwrap_err();

    assert!(matches!(err, Error::NotFound { .. }));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn server_error_then_success() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(500))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(&server)
        .await;

    let body: OkBody = client(2)
        .get_json(Provider::Llama, &format!("{}/x", server.uri()), &[])
        .await
        .unwrap();

    assert!(body.ok);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn second_identical_get_is_served_from_cache() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(&server)
        .await;

    let c = client_with_cache(0);
    let url = format!("{}/x", server.uri());
    let a: OkBody = c
        .get_json_cached(Provider::Llama, &url, &[], Duration::from_secs(60))
        .await
        .unwrap();
    let b: OkBody = c
        .get_json_cached(Provider::Llama, &url, &[], Duration::from_secs(60))
        .await
        .unwrap();

    assert!(a.ok && b.ok);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn retry_after_seconds_is_honored() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(&server)
        .await;

    let start = Instant::now();
    let body: OkBody = client(2)
        .get_json(Provider::Llama, &format!("{}/x", server.uri()), &[])
        .await
        .unwrap();

    assert!(body.ok);
    assert!(start.elapsed() >= Duration::from_secs(1));
}

#[tokio::test]
async fn coingecko_error_envelope_becomes_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/status"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "status": { "error_code": 429, "error_message": "You have exceeded the Rate Limit" }
        })))
        .mount(&server)
        .await;

    let limits = RateLimiter::new(Limits::custom(
        Provider::CoinGecko,
        1000,
        Duration::from_secs(1),
    ));
    let c = HttpClient::new(config(0), limits, None).unwrap();
    let err = c
        .get_json::<OkBody>(
            Provider::CoinGecko,
            &format!("{}/status", server.uri()),
            &[],
        )
        .await
        .unwrap_err();

    assert!(matches!(err, Error::Api { .. }));
    assert!(err.to_string().contains("Rate Limit"));
}

#[derive(Debug, Deserialize)]
struct PermissiveBody {
    #[serde(default)]
    #[allow(dead_code)]
    data: Vec<String>,
}

#[tokio::test]
async fn error_envelope_is_api_error_before_permissive_decode() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"error": {"message": "Token not found"}})),
        )
        .mount(&server)
        .await;

    let c = client(0);
    let url = format!("{}/x", server.uri());
    let err = c
        .get_json_cached::<PermissiveBody>(Provider::Alchemy, &url, &[], Duration::from_secs(60))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Api { .. }));

    let err = c
        .get_json_cached::<PermissiveBody>(Provider::Alchemy, &url, &[], Duration::from_secs(60))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Api { .. }));
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn server_error_over_wait_budget_is_http_not_rate_limited() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;

    let mut cfg = config(2);
    cfg.backoff_base = Duration::from_secs(10);
    cfg.max_total_wait = Duration::from_secs(1);
    let c = HttpClient::new(cfg, fast_limiter(), None).unwrap();
    let err = c
        .get_json::<OkBody>(Provider::Llama, &format!("{}/x", server.uri()), &[])
        .await
        .unwrap_err();

    assert!(
        matches!(err, Error::Http { status: 500, .. }),
        "got {err:?}"
    );
    assert_eq!(err.exit_code(), 1);
}

#[tokio::test]
async fn retry_after_http_date_is_honored() {
    let server = MockServer::start().await;
    let when = (chrono::Utc::now() + chrono::Duration::seconds(2)).to_rfc2822();
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", when.as_str()))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/x"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .mount(&server)
        .await;

    let mut cfg = config(2);
    cfg.max_total_wait = Duration::from_secs(10);
    let c = HttpClient::new(cfg, fast_limiter(), None).unwrap();
    let start = Instant::now();
    let body: OkBody = c
        .get_json(Provider::Llama, &format!("{}/x", server.uri()), &[])
        .await
        .unwrap();

    assert!(body.ok);
    assert!(
        start.elapsed() >= Duration::from_secs(1),
        "waited only {:?}",
        start.elapsed()
    );
}
