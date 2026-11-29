#![cfg(feature = "backtest")]

use std::time::Duration;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use defi::api::Defi;
use defi::backtest::{self, Verdict};
use defi::cache::CacheConfig;
use defi::config::{BaseUrls, Config, Keys};
use defi::http::HttpConfig;
use defi::ratelimit::Limits;
use defi::signals::rotation::RotationThresholds;
use serde_json::{json, Value};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn now() -> DateTime<Utc> {
    Utc.timestamp_opt(1_800_000_000, 0).unwrap()
}

fn defi(server: &MockServer) -> Defi {
    Defi::new(Config {
        http: HttpConfig {
            connect_timeout: Duration::from_secs(2),
            total_timeout: Duration::from_secs(10),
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

fn row(slug: &str, parent: Option<&str>, tvl: f64, gecko: &str) -> Value {
    json!({
        "name": slug,
        "slug": slug,
        "parentProtocol": parent,
        "category": "Dexs",
        "tvl": tvl,
        "gecko_id": gecko,
    })
}

/// Daily points ending today: `value(i)` for day `i` of `len`.
fn daily(len: i64, date_key: &str, value_key: &str, value: impl Fn(i64) -> f64) -> Vec<Value> {
    (0..len)
        .map(|i| {
            let ts = now() - TimeDelta::days(len - 1 - i);
            json!({date_key: ts.timestamp(), value_key: value(i)})
        })
        .collect()
}

fn detail(name: &str, days: i64) -> Value {
    json!({
        "name": name,
        "gecko_id": name,
        "symbol": name,
        "mcap": 5.0e9,
        "tvl": [{"date": 0, "totalLiquidityUSD": 1.0}],
        "chainTvls": {
            "Ethereum": {"tvl": daily(days, "date", "totalLiquidityUSD", |i| 2.0e6 + i as f64 * 1.0e4)},
        },
    })
}

async fn get(server: &MockServer, route: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(route))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

#[tokio::test]
async fn run_excludes_short_history_and_reports_the_holdout() {
    let server = MockServer::start().await;
    get(
        &server,
        "/protocols",
        json!([
            row("alpha-v3", Some("parent#alpha"), 3.0e9, "alpha"),
            row("beta", None, 2.0e9, "beta"),
            row("short", None, 1.5e9, "short"),
            row("tiny", None, 10.0, "tiny"),
        ]),
    )
    .await;
    get(&server, "/protocol/alpha", detail("alpha", 430)).await;
    get(&server, "/protocol/beta", detail("beta", 430)).await;
    get(&server, "/protocol/short", detail("short", 100)).await;
    get(&server, "/coins/list", json!([])).await;

    let coins: serde_json::Map<String, Value> = [
        ("bitcoin", 0.0),
        ("ethereum", 0.0),
        ("alpha", 0.5),
        ("beta", 0.0),
        ("short", 0.2),
    ]
    .into_iter()
    .map(|(id, slope)| {
        let prices = daily(430, "timestamp", "price", |i| {
            100.0 * (1.0 + slope * i as f64 / 430.0)
        });
        (format!("coingecko:{id}"), json!({ "prices": prices }))
    })
    .collect();
    Mock::given(method("GET"))
        .and(path_regex("/chart/.*"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "coins": coins })))
        .mount(&server)
        .await;
    get(
        &server,
        "/v2/historicalChainTvl",
        json!(daily(430, "date", "tvl", |i| 1.0e11 + i as f64 * 1.0e8)),
    )
    .await;

    let report = backtest::run(&defi(&server), &RotationThresholds::default(), now())
        .await
        .unwrap();

    assert_eq!(report.excluded, vec!["short".to_string()]);
    assert_eq!(report.holdout.label, "holdout");
    assert_eq!(report.days, 425);
    assert!(report.warnings.iter().any(|w| w.contains("survivorship")));
    assert!(matches!(report.verdict, Verdict::Pass | Verdict::Fail));
    assert!(report.benchmark_kill || report.verdict == Verdict::Fail);
    let table = report.to_string();
    assert!(table.contains("days=425  warmup=30  train=300  holdout=95"));
    assert!(table.contains("bench kill  PASS"));
    assert!(table.contains("live gate   PASS"));
    assert!(table.contains("verdict     PASS  (requires both)"));
    assert!(table.contains("excluded   short"));
}

#[tokio::test]
async fn run_rejects_a_benchmark_shorter_than_a_year() {
    let server = MockServer::start().await;
    get(&server, "/protocols", json!([])).await;
    let coins: serde_json::Map<String, Value> = ["bitcoin", "ethereum"]
        .into_iter()
        .map(|id| {
            let prices = daily(200, "timestamp", "price", |_| 100.0);
            (format!("coingecko:{id}"), json!({ "prices": prices }))
        })
        .collect();
    Mock::given(method("GET"))
        .and(path_regex("/chart/.*"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "coins": coins })))
        .mount(&server)
        .await;
    get(&server, "/v2/historicalChainTvl", json!([])).await;

    let error = backtest::run(&defi(&server), &RotationThresholds::default(), now())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("backtest"), "{error}");
}

#[tokio::test]
async fn run_rejects_a_stale_benchmark() {
    let server = MockServer::start().await;
    get(&server, "/protocols", json!([])).await;
    let coins: serde_json::Map<String, Value> = ["bitcoin", "ethereum"]
        .into_iter()
        .map(|id| {
            let prices: Vec<Value> = (0..430)
                .map(|i| {
                    let ts = now() - TimeDelta::days(30 + 429 - i);
                    json!({"timestamp": ts.timestamp(), "price": 100.0})
                })
                .collect();
            (format!("coingecko:{id}"), json!({ "prices": prices }))
        })
        .collect();
    Mock::given(method("GET"))
        .and(path_regex("/chart/.*"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "coins": coins })))
        .mount(&server)
        .await;
    get(&server, "/v2/historicalChainTvl", json!([])).await;

    let error = backtest::run(&defi(&server), &RotationThresholds::default(), now())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("stale"), "{error}");
}
