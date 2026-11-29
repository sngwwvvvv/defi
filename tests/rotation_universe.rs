use std::time::Duration;

use defi::api::Defi;
use defi::cache::CacheConfig;
use defi::config::{BaseUrls, Config, Keys};
use defi::http::HttpConfig;
use defi::providers::llama::{self, sum_chain_tvl};
use defi::ratelimit::Limits;
use defi::signals::rotation::RotationThresholds;
use defi::universe;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const DAY: i64 = 86_400;

fn defi(server: &MockServer) -> Defi {
    Defi::new(Config {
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
            llama: server.uri(),
            llama_coins: server.uri(),
            coingecko: server.uri(),
            ..BaseUrls::default()
        },
        refresh: false,
    })
    .unwrap()
}

fn row(slug: &str, parent: Option<&str>, category: &str, tvl: f64, gecko: Option<&str>) -> Value {
    json!({
        "name": slug,
        "slug": slug,
        "parentProtocol": parent,
        "category": category,
        "tvl": tvl,
        "gecko_id": gecko,
    })
}

fn series(values: &[f64]) -> Value {
    let points: Vec<Value> = values
        .iter()
        .enumerate()
        .map(|(i, v)| json!({"date": i as i64 * DAY, "totalLiquidityUSD": v}))
        .collect();
    json!({ "tvl": points })
}

fn detail(name: &str, gecko: Option<&str>, symbol: &str, chains: Value) -> Value {
    json!({
        "name": name,
        "gecko_id": gecko,
        "symbol": symbol,
        "mcap": 5.0e9,
        "tvl": [{"date": 0, "totalLiquidityUSD": 1.0}],
        "chainTvls": chains,
    })
}

async fn mount_protocols(server: &MockServer, rows: Vec<Value>) {
    Mock::given(method("GET"))
        .and(path("/protocols"))
        .respond_with(ResponseTemplate::new(200).set_body_json(rows))
        .mount(server)
        .await;
}

async fn mount_detail(server: &MockServer, slug: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(format!("/protocol/{slug}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn mount_coins(server: &MockServer, coins: Value) {
    Mock::given(method("GET"))
        .and(path("/coins/list"))
        .respond_with(ResponseTemplate::new(200).set_body_json(coins))
        .mount(server)
        .await;
}

fn detail_from(chains: Value) -> llama::ProtocolDetail {
    let body = detail("X", None, "X", chains);
    llama::parse_protocol(body.to_string().as_bytes()).unwrap()
}

#[test]
fn sum_chain_tvl_adds_the_configured_chains_by_timestamp() {
    let detail = detail_from(json!({
        "Ethereum": series(&[10.0, 11.0, 12.0]),
        "Base": {"tvl": [
            {"date": DAY, "totalLiquidityUSD": 1.0},
            {"date": 2 * DAY, "totalLiquidityUSD": 2.0},
        ]},
        "Ethereum-borrowed": series(&[100.0, 100.0, 100.0]),
    }));
    let chains = vec!["ethereum".to_string(), "Base".to_string()];
    let summed = sum_chain_tvl(&detail, &chains).unwrap();
    let values: Vec<f64> = summed.points().iter().map(|p| p.value).collect();
    assert_eq!(values, vec![10.0, 12.0, 14.0]);
    assert!(sum_chain_tvl(&detail, &["Solana".to_string()]).is_none());
}

#[tokio::test]
async fn versions_are_grouped_under_the_parent() {
    let server = MockServer::start().await;
    mount_protocols(
        &server,
        vec![
            row("aave-v3", Some("parent#aave"), "Lending", 9.0e9, None),
            row(
                "aave-v2",
                Some("parent#aave"),
                "Lending",
                1.0e9,
                Some("aave"),
            ),
        ],
    )
    .await;
    mount_detail(
        &server,
        "aave",
        detail(
            "Aave",
            Some("aave"),
            "AAVE",
            json!({"Ethereum": series(&[10.0e9]), "Base": series(&[0.5e9])}),
        ),
    )
    .await;

    let (entries, skipped) = universe::rotation(&defi(&server), &RotationThresholds::default())
        .await
        .unwrap();
    assert!(skipped.is_empty());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].slug, "aave");
    assert_eq!(entries[0].name, "Aave");
    assert_eq!(entries[0].gecko_id, "aave");
    assert_eq!(entries[0].category.as_deref(), Some("Lending"));
    assert_eq!(entries[0].chains, vec!["Ethereum", "Base"]);
    assert_eq!(entries[0].tvl_usd, 10.5e9);
    assert_eq!(entries[0].mcap_usd, Some(5.0e9));
}

#[tokio::test]
async fn excluded_categories_are_dropped() {
    let server = MockServer::start().await;
    mount_protocols(
        &server,
        vec![
            row("big-bridge", None, "Bridge", 9.0e9, Some("bridge")),
            row("lender", None, "Lending", 2.0e9, Some("lender")),
        ],
    )
    .await;
    mount_detail(
        &server,
        "lender",
        detail(
            "Lender",
            Some("lender"),
            "LND",
            json!({"Ethereum": series(&[2.0e9])}),
        ),
    )
    .await;

    let (entries, skipped) = universe::rotation(&defi(&server), &RotationThresholds::default())
        .await
        .unwrap();
    assert!(skipped.is_empty());
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].slug, "lender");
}

#[tokio::test]
async fn token_falls_back_to_the_symbol() {
    let server = MockServer::start().await;
    mount_protocols(&server, vec![row("morpho", None, "Lending", 5.0e9, None)]).await;
    mount_detail(
        &server,
        "morpho",
        detail(
            "Morpho",
            None,
            "MORPHO",
            json!({"Ethereum": series(&[5.0e9])}),
        ),
    )
    .await;
    mount_coins(
        &server,
        json!([
            {"id": "morpho-2", "symbol": "MORPHO", "name": "Other"},
            {"id": "morpho", "symbol": "morpho", "name": "Morpho"},
        ]),
    )
    .await;

    let (entries, skipped) = universe::rotation(&defi(&server), &RotationThresholds::default())
        .await
        .unwrap();
    assert!(skipped.is_empty());
    assert_eq!(entries[0].gecko_id, "morpho");
}

#[tokio::test]
async fn unresolvable_token_is_skipped_and_recorded() {
    let server = MockServer::start().await;
    mount_protocols(&server, vec![row("zzz-fi", None, "Lending", 5.0e9, None)]).await;
    mount_detail(
        &server,
        "zzz-fi",
        detail("ZZZ", None, "ZZZ", json!({"Ethereum": series(&[5.0e9])})),
    )
    .await;
    mount_coins(
        &server,
        json!([{"id": "other", "symbol": "OTH", "name": "Other"}]),
    )
    .await;

    let (entries, skipped) = universe::rotation(&defi(&server), &RotationThresholds::default())
        .await
        .unwrap();
    assert!(entries.is_empty());
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].slug, "zzz-fi");
    assert!(skipped[0].reason.contains("token"));
}

#[tokio::test]
async fn chain_scoped_tvl_applies_the_floor() {
    let server = MockServer::start().await;
    mount_protocols(
        &server,
        vec![
            row("a", None, "Dexs", 9.0e6, Some("a")),
            row("b", None, "Dexs", 8.0e6, Some("b")),
        ],
    )
    .await;
    mount_detail(
        &server,
        "a",
        detail(
            "A",
            Some("a"),
            "A",
            json!({"Ethereum": series(&[0.4e6]), "Base": series(&[0.4e6])}),
        ),
    )
    .await;
    mount_detail(
        &server,
        "b",
        detail("B", Some("b"), "B", json!({"Ethereum": series(&[2.0e6])})),
    )
    .await;

    let (entries, skipped) = universe::rotation(&defi(&server), &RotationThresholds::default())
        .await
        .unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].slug, "b");
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].slug, "a");
}

#[tokio::test]
async fn the_cap_is_applied_before_the_chain_filter() {
    let server = MockServer::start().await;
    mount_protocols(
        &server,
        vec![
            row("small", None, "Dexs", 10.0e6, Some("small")),
            row("big", None, "Dexs", 30.0e6, Some("big")),
            row("mid", None, "Dexs", 20.0e6, Some("mid")),
        ],
    )
    .await;
    for slug in ["big", "mid"] {
        mount_detail(
            &server,
            slug,
            detail(
                slug,
                Some(slug),
                slug,
                json!({"Ethereum": series(&[5.0e6])}),
            ),
        )
        .await;
    }
    Mock::given(method("GET"))
        .and(path("/protocol/small"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let thresholds = RotationThresholds {
        universe_size: 2,
        ..RotationThresholds::default()
    };
    let (entries, _) = universe::rotation(&defi(&server), &thresholds)
        .await
        .unwrap();
    let slugs: Vec<&str> = entries.iter().map(|e| e.slug.as_str()).collect();
    assert_eq!(slugs, vec!["big", "mid"]);
}

struct ChartLimit;

impl wiremock::Respond for ChartLimit {
    fn respond(&self, request: &wiremock::Request) -> ResponseTemplate {
        let keys: Vec<&str> = request
            .url
            .path()
            .trim_start_matches("/chart/")
            .split(',')
            .collect();
        let span: usize = request
            .url
            .query_pairs()
            .find(|(name, _)| name == "span")
            .and_then(|(_, value)| value.parse().ok())
            .unwrap_or(0);
        if keys.len() * span > 500 {
            return ResponseTemplate::new(400).set_body_json(json!({"message": "too many points"}));
        }
        let coins: serde_json::Map<String, Value> = keys
            .iter()
            .map(|key| {
                (
                    (*key).to_string(),
                    json!({"prices": [{"timestamp": DAY, "price": 1.0}]}),
                )
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "coins": coins }))
    }
}

#[tokio::test]
async fn price_history_splits_keys_to_stay_under_the_chart_limit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(wiremock::matchers::path_regex("/chart/.*"))
        .respond_with(ChartLimit)
        .mount(&server)
        .await;
    let keys: Vec<String> = (0..15).map(|i| format!("coingecko:coin{i}")).collect();

    let prices = defi(&server)
        .price_history(&keys, chrono::Utc::now(), 35)
        .await
        .unwrap();

    assert!(keys.iter().all(|key| prices.contains_key(key)));
    assert_eq!(prices.len(), 15);
    assert!(server.received_requests().await.unwrap().len() > 1);
}
