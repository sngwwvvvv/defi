use std::time::Duration;

use defi::api::{alchemy_target, Defi, HistoryProvider, HistoryRequest};
use defi::cache::CacheConfig;
use defi::config::{BaseUrls, Config, Keys};
use defi::error::{Error, PoolKind};
use defi::http::HttpConfig;
use defi::providers::alchemy::AlchemyTarget;
use defi::providers::coingecko::CoinListing;
use defi::providers::dexpaprika::{DexFilter, PoolFilter};
use defi::ratelimit::Limits;
use defi::types::{Address, CoinId};
use serde_json::json;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn config() -> Config {
    Config {
        http: HttpConfig {
            connect_timeout: Duration::from_secs(2),
            total_timeout: Duration::from_secs(3),
            max_retries: 0,
            user_agent: "defi-test".to_string(),
            backoff_base: Duration::from_millis(10),
            max_total_wait: Duration::from_secs(5),
        },
        cache: CacheConfig {
            dir: None,
            enabled: false,
            max_mb: 0,
        },
        keys: Keys::default(),
        limits: Limits::default(),
        base: BaseUrls {
            // Tests that do not mock Llama must fail fast instead of using the network.
            llama_coins: "http://127.0.0.1:1".to_string(),
            ..BaseUrls::default()
        },
        refresh: false,
    }
}

fn addr(value: &str) -> Address {
    Address::parse(value).unwrap()
}

const A: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";
const B: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";

#[tokio::test]
async fn days_365_uses_coingecko() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/coins/bitcoin/market_chart"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "prices": [[1795496400000i64, 60307.9], [1795500000000i64, 60552.0], [1795503600000i64, 60441.2]]
        })))
        .mount(&server)
        .await;

    let mut cfg = config();
    cfg.base.coingecko = server.uri();
    let defi = Defi::new(cfg).unwrap();
    let series = defi
        .history(&HistoryRequest::new("bitcoin", "usd", 365))
        .await
        .unwrap();

    assert_eq!(series.len(), 3);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn days_366_without_key_is_missing_api_key() {
    let mut cfg = config();
    cfg.base.alchemy = "http://127.0.0.1:1".to_string();
    let defi = Defi::new(cfg).unwrap();
    let err = defi
        .history(&HistoryRequest::new("bitcoin", "usd", 366))
        .await
        .unwrap_err();

    assert!(matches!(err, Error::MissingApiKey { .. }));
    assert_eq!(err.exit_code(), 3);
}

#[tokio::test]
async fn long_history_with_eur_is_unsupported_currency() {
    let mut cfg = config();
    cfg.keys.alchemy = Some("api_key".to_string());
    let defi = Defi::new(cfg).unwrap();
    let err = defi
        .history(&HistoryRequest::new("bitcoin", "eur", 400))
        .await
        .unwrap_err();

    assert!(matches!(err, Error::UnsupportedCurrency { .. }));
}

#[tokio::test]
async fn explicit_coingecko_provider_above_365_is_config_error() {
    let defi = Defi::new(config()).unwrap();
    let mut request = HistoryRequest::new("bitcoin", "usd", 400);
    request.provider = HistoryProvider::CoinGecko;
    let err = defi.history(&request).await.unwrap_err();
    assert!(matches!(err, Error::Config(_)));
}

#[test]
fn long_history_prefers_contract_when_platform_exists() {
    let listings = vec![CoinListing {
        id: CoinId::new("pancakeswap-token"),
        symbol: "cake".to_string(),
        name: "PancakeSwap".to_string(),
        platforms: [("binance-smart-chain".to_string(), A.to_string())].into(),
    }];
    let target = alchemy_target(&CoinId::new("pancakeswap-token"), &listings, None, None).unwrap();

    match target {
        AlchemyTarget::Contract { network, address } => {
            assert_eq!(network, "bnb-mainnet");
            assert_eq!(address, addr(A));
        }
        other => panic!("expected contract target, got {other:?}"),
    }
}

#[test]
fn long_history_falls_back_to_symbol() {
    let listings = vec![CoinListing {
        id: CoinId::new("bitcoin"),
        symbol: "btc".to_string(),
        name: "Bitcoin".to_string(),
        platforms: Default::default(),
    }];
    let target = alchemy_target(&CoinId::new("bitcoin"), &listings, None, None).unwrap();
    assert!(matches!(target, AlchemyTarget::Symbol(symbol) if symbol == "BTC"));
}

#[test]
fn ambiguous_long_history_symbol_errors() {
    let listings = vec![
        CoinListing {
            id: CoinId::new("a"),
            symbol: "dup".to_string(),
            name: "A".to_string(),
            platforms: Default::default(),
        },
        CoinListing {
            id: CoinId::new("b"),
            symbol: "dup".to_string(),
            name: "B".to_string(),
            platforms: Default::default(),
        },
    ];
    let err = alchemy_target(&CoinId::new("a"), &listings, None, None).unwrap_err();
    match err {
        Error::AmbiguousSymbol { candidates, .. } => assert_eq!(candidates.len(), 2),
        other => panic!("expected AmbiguousSymbol, got {other:?}"),
    }
}

#[tokio::test]
async fn dex_pair_returns_reserves_and_ratio() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("0xe6a43905"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{}{}", "0".repeat(24), "1111111111111111111111111111111111111111")
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("0x0902f1ac"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{}{}{}", format!("{:064x}", 1000u128), format!("{:064x}", 2000u128), "0".repeat(64))
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("0x313ce567"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{:064x}", 18u64)
        })))
        .mount(&server)
        .await;

    let mut cfg = config();
    cfg.base.bsc_rpcs = vec![server.uri()];
    let defi = Defi::new(cfg).unwrap();
    let pair = defi.dex_pair(&addr(A), &addr(B)).await.unwrap();

    assert_eq!(pair.reserve_base, 1000);
    assert_eq!(pair.reserve_quote, 2000);
    assert!((pair.price_base_in_quote - 2.0).abs() < 1e-12);
}

#[tokio::test]
async fn dex_pair_normalizes_token_decimals() {
    // base: 6 decimals, quote: 18 decimals.
    // reserve_base = 1_000_000 (1.0), reserve_quote = 2e18 (2.0) => price 2.0.
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("0xe6a43905"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{}{}", "0".repeat(24), "1111111111111111111111111111111111111111")
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("0x0902f1ac"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{}{}{}", format!("{:064x}", 1_000_000u128), format!("{:064x}", 2_000_000_000_000_000_000u128), "0".repeat(64))
        })))
        .mount(&server)
        .await;
    for (token, decimals) in [(A, 6u64), (B, 18u64)] {
        Mock::given(method("POST"))
            .and(body_string_contains("0x313ce567"))
            .and(body_string_contains(token))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0", "id": 1,
                "result": format!("0x{decimals:064x}")
            })))
            .mount(&server)
            .await;
    }

    let mut cfg = config();
    cfg.base.bsc_rpcs = vec![server.uri()];
    let defi = Defi::new(cfg).unwrap();
    let pair = defi.dex_pair(&addr(A), &addr(B)).await.unwrap();

    assert!(
        (pair.price_base_in_quote - 2.0).abs() < 1e-12,
        "price {}",
        pair.price_base_in_quote
    );
    assert_eq!(pair.base_decimals, 6);
    assert_eq!(pair.quote_decimals, 18);
}

#[tokio::test]
async fn dex_pair_zero_address_with_v3_pool_is_unsupported_pool() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{}", "0".repeat(64))
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [{
                "id": "0xafb2da14056725e3ba3a30dd846b6bbbd7886c56",
                "dex_id": "pancakeswap_v3",
                "tokens": [
                    { "id": A },
                    { "id": B }
                ]
            }],
            "has_next_page": false
        })))
        .mount(&server)
        .await;

    let mut cfg = config();
    cfg.base.bsc_rpcs = vec![server.uri()];
    cfg.base.dexpaprika = server.uri();
    let defi = Defi::new(cfg).unwrap();
    let err = defi.dex_pair(&addr(A), &addr(B)).await.unwrap_err();

    match err {
        Error::UnsupportedPool { kind, pool_address } => {
            assert_eq!(kind, PoolKind::V3);
            assert!(pool_address.is_some());
        }
        other => panic!("expected UnsupportedPool, got {other:?}"),
    }
}

#[tokio::test]
async fn dex_token_unknown_address_is_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"error": "not found"})))
        .mount(&server)
        .await;

    let mut cfg = config();
    cfg.base.dexpaprika = server.uri();
    let defi = Defi::new(cfg).unwrap();
    let err = defi.dex_token(&addr(A)).await.unwrap_err();
    assert!(matches!(err, Error::NotFound { .. }));
}

#[tokio::test]
async fn dex_filters_reach_the_provider() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [],
            "has_next_page": false
        })))
        .mount(&server)
        .await;

    let mut cfg = config();
    cfg.base.dexpaprika = server.uri();
    let defi = Defi::new(cfg).unwrap();
    let pools = defi
        .dex_pools(
            &PoolFilter {
                dex: Some("pancakeswap_v2".to_string()),
                limit: 10,
            },
            false,
        )
        .await
        .unwrap();
    assert!(pools.is_empty());

    let tokens = defi
        .dex_tokens(
            &DexFilter {
                dex: None,
                limit: 10,
            },
            false,
        )
        .await;
    // The mock only serves pool search, so the token call reports a 404.
    assert!(matches!(tokens, Err(Error::NotFound { .. })));
}

#[tokio::test]
async fn dex_pair_zero_reserves_is_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{}{}", "0".repeat(24), "1111111111111111111111111111111111111111")
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{}", "0".repeat(192))
        })))
        .mount(&server)
        .await;

    let mut cfg = config();
    cfg.base.bsc_rpcs = vec![server.uri()];
    let defi = Defi::new(cfg).unwrap();
    let err = defi.dex_pair(&addr(A), &addr(B)).await.unwrap_err();
    assert!(matches!(err, Error::NotFound { .. }));
}

#[tokio::test]
async fn dex_token_price_bnb_is_derived_from_usd() {
    let dexpaprika = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!("/networks/bsc/tokens/{A}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": A,
            "name": "PancakeSwap",
            "symbol": "CAKE",
            "summary": { "price_usd": 500.0, "liquidity_usd": 1000.0, "pools": 3 }
        })))
        .mount(&dexpaprika)
        .await;
    let llama = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/prices/current/bsc:0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "coins": {
                "bsc:0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c": {
                    "price": 250.0,
                    "timestamp": 1
                }
            }
        })))
        .mount(&llama)
        .await;

    let mut cfg = config();
    cfg.base.dexpaprika = dexpaprika.uri();
    cfg.base.llama_coins = llama.uri();
    let defi = Defi::new(cfg).unwrap();
    let detail = defi.dex_token(&addr(A)).await.unwrap();

    assert_eq!(detail.token.price_bnb, Some(2.0));
}
