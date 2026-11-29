#![cfg(feature = "server")]

use std::time::Duration;

use chrono::{TimeZone, Utc};
use defi::api::Defi;
use defi::cache::CacheConfig;
use defi::config::{BaseUrls, Config, Keys};
use defi::http::HttpConfig;
use defi::jobs::lp;
use defi::providers::dexpaprika::DexPool;
use defi::ratelimit::Limits;
use defi::signals::lp::LpThresholds;
use defi::types::Address;
use serde_json::json;
use wiremock::matchers::{body_string_contains, method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

const A: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";
const B: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";
const C: &str = "0x1111111111111111111111111111111111111111";

const P1: &str = "0x1000000000000000000000000000000000000001";
const P2: &str = "0x1000000000000000000000000000000000000002";
const P3: &str = "0x1000000000000000000000000000000000000003";
const P4: &str = "0x1000000000000000000000000000000000000004";
const P5: &str = "0x1000000000000000000000000000000000000005";
const P6: &str = "0x1000000000000000000000000000000000000006";

/// The V2 pair address the mocked factory returns for A/B.
const PAIR: &str = "0x2222222222222222222222222222222222222222";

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
            // Unmocked providers must fail fast instead of using the network.
            llama_coins: "http://127.0.0.1:1".to_string(),
            ..BaseUrls::default()
        },
        refresh: false,
    }
}

fn addr(value: &str) -> Address {
    Address::parse(value).unwrap()
}

async fn mount_curated_list(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/tokens.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tokens": [
                {"name": "Token A", "symbol": "A", "address": A, "chainId": 56},
                {"name": "Token B", "symbol": "B", "address": B, "chainId": 56}
            ]
        })))
        .mount(server)
        .await;
}

fn pool_row(
    pool: &str,
    dex: &str,
    base: &str,
    quote: &str,
    liquidity: f64,
    volume: f64,
) -> serde_json::Value {
    json!({
        "id": pool,
        "dex_id": dex,
        "price_usd": 1.0,
        "liquidity_usd": liquidity,
        "volume_usd_24h": volume,
        "tokens": [{"id": base}, {"id": quote}]
    })
}

#[tokio::test]
async fn candidates_keep_only_curated_pancakeswap_v2_pools() {
    let tokens = MockServer::start().await;
    mount_curated_list(&tokens).await;
    // Candidate filtering also quotes the stablecoins; none of A/B is one, so the
    // body only has to make the call succeed.
    Mock::given(method("GET"))
        .and(path_regex("^/prices/current/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "coins": {} })))
        .mount(&tokens)
        .await;

    let dexpaprika = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": [
                pool_row(P1, "pancakeswap_v2", A, B, 1_000_000.0, 50_000.0),
                pool_row(P2, "pancakeswap_v2", B, A, 1_000_000.0, 200_000.0),
                // One uncurated token: must never become a candidate.
                pool_row(P3, "pancakeswap_v2", A, C, 1_000_000.0, 900_000.0),
                // Curated but below the liquidity floor.
                pool_row(P4, "pancakeswap_v2", B, A, 100_000.0, 900_000.0),
                pool_row(P5, "pancakeswap_v2", A, B, 2_000_000.0, 300_000.0),
                // Curated but not V2.
                pool_row(P6, "pancakeswap_v3", A, B, 1_000_000.0, 1_000_000.0)
            ],
            "has_next_page": false
        })))
        .mount(&dexpaprika)
        .await;

    let mut cfg = config();
    cfg.base.pancakeswap_tokens = format!("{}/tokens.json", tokens.uri());
    cfg.base.llama_coins = tokens.uri();
    cfg.base.dexpaprika = dexpaprika.uri();
    let defi = Defi::new(cfg).unwrap();

    let candidates = lp::candidates(&defi, &LpThresholds::default())
        .await
        .unwrap();
    let addresses: Vec<Address> = candidates.iter().map(|pool| pool.pool_address).collect();

    // Ordered by fee APR: P2 18.25%, P5 13.69%, P1 4.56%.
    assert_eq!(addresses, vec![addr(P2), addr(P5), addr(P1)]);
    assert!(candidates
        .iter()
        .all(|pool| [addr(A), addr(B)].contains(&pool.base)
            && [addr(A), addr(B)].contains(&pool.quote)));
}

async fn mount_v2_pair(server: &MockServer, base_decimals: u64, quote_decimals: u64) {
    Mock::given(method("POST"))
        .and(body_string_contains("0xe6a43905"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": PAIR
        })))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("0x0902f1ac"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!(
                "0x{}{}{}",
                format!("{:064x}", 1_000_000u128),
                format!("{:064x}", 2_000_000_000_000_000_000u128),
                "0".repeat(64)
            )
        })))
        .mount(server)
        .await;
    for (token, decimals) in [(A, base_decimals), (B, quote_decimals)] {
        Mock::given(method("POST"))
            .and(body_string_contains("0x313ce567"))
            .and(body_string_contains(token))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "jsonrpc": "2.0", "id": 1,
                "result": format!("0x{decimals:064x}")
            })))
            .mount(server)
            .await;
    }
}

fn dex_pool() -> DexPool {
    DexPool {
        pool_address: addr(PAIR),
        dex: "pancakeswap_v2".to_string(),
        base: addr(A),
        quote: addr(B),
        price_usd: Some(2.0),
        liquidity_usd: Some(1_000_000.0),
        volume_usd_24h: Some(100_000.0),
    }
}

#[tokio::test]
async fn snapshot_pool_normalizes_decimals_and_computes_fee_apr() {
    let server = MockServer::start().await;
    mount_v2_pair(&server, 6, 18).await;

    let mut cfg = config();
    cfg.base.bsc_rpcs = vec![server.uri()];
    let defi = Defi::new(cfg).unwrap();
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();

    let snapshot = lp::snapshot_pool(&defi, &dex_pool(), now)
        .await
        .unwrap()
        .expect("curated V2 pair must produce a snapshot");

    assert_eq!(snapshot.pool_address, addr(PAIR).to_string());
    assert_eq!(snapshot.taken_at, now);
    assert_eq!(snapshot.block_number, None);
    assert_eq!(snapshot.reserve0, "1000000");
    assert_eq!(snapshot.reserve1, "2000000000000000000");
    assert_eq!(snapshot.decimals0, 6);
    assert_eq!(snapshot.decimals1, 18);
    assert!((snapshot.price_ratio - 2.0).abs() < 1e-12);
    // 100k daily volume at 25 bps over 1M liquidity annualizes to 9.125%.
    assert!((snapshot.fee_apr_pct - 9.125).abs() < 1e-9);
    assert_eq!(snapshot.liquidity_usd, 1_000_000.0);
    assert_eq!(snapshot.volume_usd_24h, 100_000.0);
}

#[tokio::test]
async fn snapshot_pool_skips_non_v2_pair() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("0xe6a43905"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1,
            "result": format!("0x{}", "0".repeat(64))
        })))
        .mount(&server)
        .await;

    let mut cfg = config();
    cfg.base.bsc_rpcs = vec![server.uri()];
    let defi = Defi::new(cfg).unwrap();
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();

    let snapshot = lp::snapshot_pool(&defi, &dex_pool(), now).await.unwrap();

    assert_eq!(snapshot, None);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn snapshot_pool_rejects_pair_address_mismatch() {
    let server = MockServer::start().await;
    mount_v2_pair(&server, 6, 18).await;

    let mut cfg = config();
    cfg.base.bsc_rpcs = vec![server.uri()];
    let defi = Defi::new(cfg).unwrap();
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();

    // A stale listing: the caller's address is not the pair the factory derives.
    let stale = DexPool {
        pool_address: addr(P2),
        ..dex_pool()
    };
    let snapshot = lp::snapshot_pool(&defi, &stale, now).await.unwrap();

    assert_eq!(snapshot, None);
    // Only getPair ran; mismatched reserves are never read or stored.
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

#[tokio::test]
async fn snapshot_pool_rejects_absurd_token_decimals() {
    let server = MockServer::start().await;
    mount_v2_pair(&server, 31, 18).await;

    let mut cfg = config();
    cfg.base.bsc_rpcs = vec![server.uri()];
    let defi = Defi::new(cfg).unwrap();
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();

    let snapshot = lp::snapshot_pool(&defi, &dex_pool(), now).await.unwrap();

    // A 31-decimal token cannot be trusted to produce a meaningful ratio.
    assert_eq!(snapshot, None);
}
