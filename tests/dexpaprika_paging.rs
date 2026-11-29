use std::time::Duration;

use defi::error::Error;
use defi::http::{HttpClient, HttpConfig};
use defi::providers::dexpaprika::{self, DexFilter, PoolFilter};
use defi::ratelimit::{Limits, Provider, RateLimiter};
use defi::types::Address;
use serde_json::json;
use wiremock::matchers::{header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config() -> HttpConfig {
    HttpConfig {
        connect_timeout: Duration::from_secs(2),
        total_timeout: Duration::from_secs(3),
        max_retries: 0,
        user_agent: "defi-test".to_string(),
        backoff_base: Duration::from_millis(10),
        max_total_wait: Duration::from_secs(5),
    }
}

fn client() -> HttpClient {
    HttpClient::new(
        config(),
        RateLimiter::new(Limits::custom(
            Provider::DexPaprika,
            10_000,
            Duration::from_secs(1),
        )),
        None,
    )
    .unwrap()
}

fn filter() -> DexFilter {
    DexFilter {
        dex: None,
        limit: 100,
    }
}

#[tokio::test]
async fn all_false_makes_one_request() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/tokens/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "chain": "bsc",
                "address": "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82",
                "price_usd": 1.5,
                "liquidity_usd": 2.0,
                "volume_usd_24h": 3.0
            }],
            "has_next_page": true,
            "next_cursor": "abc"
        })))
        .mount(&server)
        .await;

    let rows = dexpaprika::tokens(&client(), &server.uri(), &filter(), false, None)
        .await
        .unwrap();

    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].price_usd, Some(1.5));
    assert_eq!(rows[0].symbol, None);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn all_true_requires_key() {
    let err = dexpaprika::tokens(&client(), "http://127.0.0.1:1", &filter(), true, None)
        .await
        .unwrap_err();
    assert!(matches!(err, Error::MissingApiKey { .. }));
    assert_eq!(err.exit_code(), 3);
}

#[tokio::test]
async fn all_true_follows_cursor_with_key_header() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/tokens/search"))
        .and(query_param("cursor", "abc"))
        .and(header("authorization", "api_testkey"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "chain": "bsc",
                "address": "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
                "price_usd": 550.0
            }],
            "has_next_page": false
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/tokens/search"))
        .and(query_param_is_missing("cursor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "chain": "bsc",
                "address": "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82",
                "price_usd": 1.5
            }],
            "has_next_page": true,
            "next_cursor": "abc"
        })))
        .mount(&server)
        .await;

    let rows = dexpaprika::tokens(
        &client(),
        &server.uri(),
        &filter(),
        true,
        Some("api_testkey"),
    )
    .await
    .unwrap();

    assert_eq!(rows.len(), 2);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn unknown_token_is_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/networks/bsc/tokens/0x9999999999999999999999999999999999999999",
        ))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"error": "not found"})))
        .mount(&server)
        .await;

    let address = Address::parse("0x9999999999999999999999999999999999999999").unwrap();
    let err = dexpaprika::token(&client(), &server.uri(), &address)
        .await
        .unwrap_err();

    assert!(matches!(err, Error::NotFound { .. }));
}

#[tokio::test]
async fn missing_price_is_none_not_zero() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/tokens/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{ "chain": "bsc", "address": "0x1111111111111111111111111111111111111111" }],
            "has_next_page": false
        })))
        .mount(&server)
        .await;

    let rows = dexpaprika::tokens(&client(), &server.uri(), &filter(), false, None)
        .await
        .unwrap();
    assert_eq!(rows[0].price_usd, None);
}

#[tokio::test]
async fn pools_parse_token_addresses_and_liquidity() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "0x598ed341dec2aab7051353fa83b92c5123e0feeb",
                "dex_id": "pancakeswap_v2",
                "dex_name": "PancakeSwap V2",
                "price_usd": 1015.8,
                "liquidity_usd": 1234.0,
                "volume_usd_24h": 42.0,
                "tokens": [
                    { "id": "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c", "chain": "bsc" },
                    { "id": "0x55d398326f99059ff775485246999027b3197955", "chain": "bsc" }
                ]
            }],
            "has_next_page": false
        })))
        .mount(&server)
        .await;

    let pools = dexpaprika::pools(
        &client(),
        &server.uri(),
        &PoolFilter {
            dex: Some("pancakeswap_v2".to_string()),
            limit: 100,
        },
        false,
        None,
    )
    .await
    .unwrap();

    assert_eq!(pools.len(), 1);
    assert_eq!(
        pools[0].base.to_string(),
        "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c"
    );
    assert_eq!(pools[0].liquidity_usd, Some(1234.0));
}

#[tokio::test]
async fn pools_without_usd_value_are_dropped() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                {
                    "id": "0x1111111111111111111111111111111111111111",
                    "dex_id": "pancakeswap_v2",
                    "price_usd": 1.0,
                    "liquidity_usd": 10.0,
                    "tokens": [
                        { "id": "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c", "chain": "bsc" },
                        { "id": "0x55d398326f99059ff775485246999027b3197955", "chain": "bsc" }
                    ]
                },
                {
                    "id": "0x2222222222222222222222222222222222222222",
                    "dex_id": "pancakeswap_v2",
                    "tokens": [
                        { "id": "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c", "chain": "bsc" },
                        { "id": "0x55d398326f99059ff775485246999027b3197955", "chain": "bsc" }
                    ]
                }
            ],
            "has_next_page": false
        })))
        .mount(&server)
        .await;

    let pools = dexpaprika::pools(
        &client(),
        &server.uri(),
        &PoolFilter {
            dex: None,
            limit: 100,
        },
        false,
        None,
    )
    .await
    .unwrap();
    assert_eq!(pools.len(), 1);
}

#[tokio::test]
async fn pools_by_token_keeps_unpriced_pools_for_detection() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "0xafb2da14056725e3ba3a30dd846b6bbbd7886c56",
                "dex_id": "pancakeswap_v3",
                "tokens": [
                    { "id": "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82", "chain": "bsc" },
                    { "id": "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c", "chain": "bsc" }
                ]
            }],
            "has_next_page": false
        })))
        .mount(&server)
        .await;

    let address = Address::parse("0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82").unwrap();
    let pools = dexpaprika::pools_by_token(&client(), &server.uri(), &address, "pancakeswap_v3")
        .await
        .unwrap();
    assert_eq!(pools.len(), 1);
}
