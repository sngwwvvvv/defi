#![cfg(feature = "server")]

use std::time::Duration;

use chrono::{DateTime, Datelike, TimeZone, Utc};
use defi::api::Defi;
use defi::cache::CacheConfig;
use defi::config::{BaseUrls, Config, Keys};
use defi::http::HttpConfig;
use defi::jobs::rotation;
use defi::ratelimit::Limits;
use defi::signals::rotation::RotationThresholds;
use defi::signals::{Action, Mode, NewSignal, Signal, Strategy};
use defi::store::{self, Db};
use serde_json::{json, Value};
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

// Tests share one database; serialize them so truncation cannot race.
static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn config(server: &MockServer) -> Config {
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
            llama: server.uri(),
            llama_coins: server.uri(),
            coingecko: server.uri(),
            ..BaseUrls::default()
        },
        refresh: false,
    }
}

async fn test_db() -> Db {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    sqlx::query(
        "TRUNCATE signals, positions, position_events, runs, pool_snapshots, \
         portfolio_snapshots, protocols, protocol_snapshots RESTART IDENTITY CASCADE",
    )
    .execute(db.pool())
    .await
    .unwrap();
    db
}

fn now() -> DateTime<Utc> {
    Utc.timestamp_opt(1_700_000_000, 0).unwrap()
}

fn row(slug: &str, category: &str, chain: &str, tvl: f64, gecko: &str) -> Value {
    json!({
        "name": slug,
        "slug": slug,
        "category": category,
        "chains": [chain],
        "tvl": tvl,
        "gecko_id": gecko,
    })
}

/// Chain TVL growing 30d and 7d, ending at `end`.
fn detail(name: &str, gecko: &str, chain: &str, end: f64) -> Value {
    let at = |days: i64, value: f64| json!({"date": (now() - chrono::Duration::days(days)).timestamp(), "totalLiquidityUSD": value});
    json!({
        "name": name,
        "gecko_id": gecko,
        "symbol": name,
        "mcap": 5.0e9,
        "tvl": [at(0, end)],
        "chainTvls": { chain: {"tvl": [at(30, end * 0.8), at(7, end * 0.9), at(0, end)]} },
    })
}

async fn mount_detail(server: &MockServer, slug: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(format!("/protocol/{slug}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn mount_universe(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/protocols"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            row("aave", "Lending", "Ethereum", 9.0e9, "aave"),
            row("uni", "Dexs", "Ethereum", 7.0e9, "uniswap"),
            row("pendle", "Yield", "Base", 3.0e9, "pendle"),
            row("tether", "Stablecoins", "Ethereum", 99.0e9, "tether"),
            row("bridgey", "Bridge", "Ethereum", 50.0e9, "bridgey"),
        ])))
        .mount(server)
        .await;
    mount_detail(server, "aave", detail("aave", "aave", "Ethereum", 9.0e9)).await;
    mount_detail(server, "uni", detail("uni", "uniswap", "Ethereum", 7.0e9)).await;
    mount_detail(server, "pendle", detail("pendle", "pendle", "Base", 3.0e9)).await;
}

/// `rows` are (gecko id, price 30d ago and 7d ago, price now).
async fn mount_chart(server: &MockServer, rows: &[(&str, f64, f64)]) {
    let coins: serde_json::Map<String, Value> = rows
        .iter()
        .map(|(id, then, last)| {
            let at = |days: i64, price: f64| {
                json!({"timestamp": (now() - chrono::Duration::days(days)).timestamp(), "price": price})
            };
            (
                format!("coingecko:{id}"),
                json!({"prices": [at(30, *then), at(7, *then), at(0, *last)]}),
            )
        })
        .collect();
    Mock::given(method("GET"))
        .and(path_regex("/chart/.*"))
        .and(query_param("period", "1d"))
        .and(query_param("span", "35"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "coins": coins })))
        .mount(server)
        .await;
}

async fn mount_regime(server: &MockServer, start: f64, end: f64) {
    Mock::given(method("GET"))
        .and(path("/v2/historicalChainTvl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"date": (now() - chrono::Duration::days(30)).timestamp(), "tvl": start},
            {"date": now().timestamp(), "tvl": end}
        ])))
        .mount(server)
        .await;
}

const PRICES: [(&str, f64, f64); 3] = [
    ("aave", 100.0, 110.0),
    ("uniswap", 10.0, 11.0),
    ("pendle", 4.0, 4.4),
];

async fn healthy(server: &MockServer) {
    mount_universe(server).await;
    mount_chart(server, &PRICES).await;
    mount_regime(server, 100.0, 120.0).await;
}

async fn rotation_signals(db: &Db) -> Vec<Signal> {
    store::signals::list(db, Some(Strategy::Rotation), None, 100)
        .await
        .unwrap()
        .into_iter()
        .filter(|signal| signal.dedupe_key.starts_with("rotation|"))
        .collect()
}

async fn snapshot_count(db: &Db, slug: Option<&str>) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM protocol_snapshots WHERE $1::text IS NULL OR slug = $1",
    )
    .bind(slug)
    .fetch_one(db.pool())
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn run_stores_snapshots_and_enters_the_top_three() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    healthy(&server).await;
    let db = test_db().await;
    let defi = Defi::new(config(&server)).unwrap();

    let stats = rotation::run(
        &defi,
        &db,
        &RotationThresholds::default(),
        Mode::Paper,
        now(),
    )
    .await
    .unwrap();

    assert_eq!(stats.universe, 3);
    assert_eq!(stats.observed, 3);
    assert_eq!(stats.entered, 3);
    assert!(stats.risk_on);
    assert_eq!(snapshot_count(&db, None).await, 3);
    let regimes: Vec<String> = sqlx::query_scalar("SELECT DISTINCT regime FROM protocol_snapshots")
        .fetch_all(db.pool())
        .await
        .unwrap();
    assert_eq!(regimes, ["RISK_ON"]);

    let signals = rotation_signals(&db).await;
    assert_eq!(signals.len(), 3);
    let week = format!(
        "{}-W{:02}",
        now().iso_week().year(),
        now().iso_week().week()
    );
    for signal in &signals {
        assert_eq!(signal.strategy, Strategy::Rotation);
        assert_eq!(signal.subject_type, "protocol");
        assert_eq!(signal.action, Action::Enter);
        assert_eq!(
            signal.dedupe_key,
            format!("rotation|{}|ENTER|{week}", signal.subject_id)
        );
    }
    assert!(signals.iter().any(|signal| signal.subject_id == "aave"));

    let run: Value = sqlx::query_scalar("SELECT stats FROM runs WHERE job = 'rotation'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(run["regime"], "RISK_ON");
    assert_eq!(run["entered"], 3);
    assert_eq!(run["skipped"], json!([]));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn second_run_in_the_same_week_does_not_duplicate() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    healthy(&server).await;
    let db = test_db().await;
    let defi = Defi::new(config(&server)).unwrap();
    let thresholds = RotationThresholds::default();

    let first = rotation::run(&defi, &db, &thresholds, Mode::Paper, now())
        .await
        .unwrap();
    let second = rotation::run(&defi, &db, &thresholds, Mode::Paper, now())
        .await
        .unwrap();

    assert_eq!(first.entered, 3);
    assert_eq!(second.entered, 0);
    assert_eq!(rotation_signals(&db).await.len(), 3);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn risk_off_writes_snapshots_but_no_enter() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    mount_universe(&server).await;
    mount_chart(&server, &PRICES).await;
    mount_regime(&server, 120.0, 100.0).await;
    let db = test_db().await;
    let defi = Defi::new(config(&server)).unwrap();

    let stats = rotation::run(
        &defi,
        &db,
        &RotationThresholds::default(),
        Mode::Paper,
        now(),
    )
    .await
    .unwrap();

    assert_eq!(stats.entered, 0);
    assert!(!stats.risk_on);
    assert_eq!(snapshot_count(&db, None).await, 3);
    assert!(rotation_signals(&db).await.is_empty());
    let regime: String = sqlx::query_scalar("SELECT DISTINCT regime FROM protocol_snapshots")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(regime, "RISK_OFF");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn off_mode_suppresses_enter() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    healthy(&server).await;
    let db = test_db().await;
    let defi = Defi::new(config(&server)).unwrap();

    let stats = rotation::run(&defi, &db, &RotationThresholds::default(), Mode::Off, now())
        .await
        .unwrap();

    assert_eq!(stats.entered, 0);
    assert!(rotation_signals(&db).await.is_empty());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn held_protocol_outside_the_universe_still_exits() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    mount_universe(&server).await;
    mount_regime(&server, 100.0, 120.0).await;
    mount_detail(&server, "old", detail("old", "oldcoin", "Ethereum", 2.0e9)).await;
    mount_chart(
        &server,
        &[PRICES[0], PRICES[1], PRICES[2], ("oldcoin", 10.0, 10.5)],
    )
    .await;
    let db = test_db().await;
    store::protocols::upsert(
        &db,
        &store::protocols::ProtocolRecord {
            slug: "old".to_string(),
            name: Some("old".to_string()),
            gecko_id: Some("oldcoin".to_string()),
            category: None,
            chains: vec!["Ethereum".to_string()],
        },
    )
    .await
    .unwrap();
    let signal_id = store::signals::insert(
        &db,
        &NewSignal {
            strategy: Strategy::Rotation,
            subject_type: "protocol".to_string(),
            subject_id: "old".to_string(),
            action: Action::Enter,
            score: None,
            facts: json!({}),
            invalidation: json!({}),
            thresholds_version: "seed".to_string(),
            code_version: "seed".to_string(),
            mode: Mode::Paper,
            expires_at: None,
            dedupe_key: "seed|old".to_string(),
        },
    )
    .await
    .unwrap()
    .unwrap();
    sqlx::query(
        "INSERT INTO positions (id, signal_id, strategy, subject_id, mode, opened_at, \
         entry_price_usd, size_usd, ratio_source, status) \
         VALUES ($1, $2, 'rotation', 'old', 'PAPER', $3, 10.0, 1000.0, 'human', 'open')",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(signal_id)
    .bind(now() - chrono::Duration::days(2))
    .execute(db.pool())
    .await
    .unwrap();
    let defi = Defi::new(config(&server)).unwrap();

    let stats = rotation::run(
        &defi,
        &db,
        &RotationThresholds::default(),
        Mode::Paper,
        now(),
    )
    .await
    .unwrap();

    assert_eq!(stats.exited, 1);
    let exits: Vec<Signal> = rotation_signals(&db)
        .await
        .into_iter()
        .filter(|signal| signal.action == Action::Exit)
        .collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].subject_id, "old");
    assert_eq!(exits[0].facts["reasons"], json!(["left universe"]));
    assert_eq!(snapshot_count(&db, Some("old")).await, 1);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn discovery_failure_still_evaluates_held_positions() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/protocols"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    mount_regime(&server, 100.0, 120.0).await;
    mount_detail(&server, "old", detail("old", "oldcoin", "Ethereum", 2.0e9)).await;
    mount_chart(&server, &[("oldcoin", 10.0, 10.5)]).await;
    let db = test_db().await;
    store::protocols::upsert(
        &db,
        &store::protocols::ProtocolRecord {
            slug: "old".to_string(),
            name: Some("old".to_string()),
            gecko_id: Some("oldcoin".to_string()),
            category: None,
            chains: vec!["Ethereum".to_string()],
        },
    )
    .await
    .unwrap();
    let signal_id = store::signals::insert(
        &db,
        &NewSignal {
            strategy: Strategy::Rotation,
            subject_type: "protocol".to_string(),
            subject_id: "old".to_string(),
            action: Action::Enter,
            score: None,
            facts: json!({}),
            invalidation: json!({}),
            thresholds_version: "seed".to_string(),
            code_version: "seed".to_string(),
            mode: Mode::Paper,
            expires_at: None,
            dedupe_key: "seed|old".to_string(),
        },
    )
    .await
    .unwrap()
    .unwrap();
    sqlx::query(
        "INSERT INTO positions (id, signal_id, strategy, subject_id, mode, opened_at, \
         entry_price_usd, size_usd, ratio_source, status) \
         VALUES ($1, $2, 'rotation', 'old', 'PAPER', $3, 10.0, 1000.0, 'human', 'open')",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(signal_id)
    .bind(now() - chrono::Duration::days(2))
    .execute(db.pool())
    .await
    .unwrap();
    let defi = Defi::new(config(&server)).unwrap();

    let stats = rotation::run(
        &defi,
        &db,
        &RotationThresholds::default(),
        Mode::Paper,
        now(),
    )
    .await
    .unwrap();

    assert_eq!(stats.universe, 0);
    let held: Vec<Signal> = rotation_signals(&db)
        .await
        .into_iter()
        .filter(|signal| signal.subject_id == "old" && signal.action != Action::Enter)
        .collect();
    assert_eq!(held.len(), 1);
    assert!(matches!(held[0].action, Action::Exit | Action::NoData));
}
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn protocol_without_price_is_not_a_candidate() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    mount_universe(&server).await;
    mount_chart(&server, &PRICES[..2]).await;
    mount_regime(&server, 100.0, 120.0).await;
    let db = test_db().await;
    let defi = Defi::new(config(&server)).unwrap();

    let stats = rotation::run(
        &defi,
        &db,
        &RotationThresholds::default(),
        Mode::Paper,
        now(),
    )
    .await
    .unwrap();

    assert_eq!(stats.universe, 3);
    assert_eq!(stats.observed, 2);
    assert_eq!(stats.entered, 2);
    assert_eq!(snapshot_count(&db, Some("pendle")).await, 0);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn missing_price_series_is_recorded_as_skipped() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    mount_universe(&server).await;
    mount_chart(&server, &PRICES[..2]).await;
    mount_regime(&server, 100.0, 120.0).await;
    let db = test_db().await;
    let defi = Defi::new(config(&server)).unwrap();

    let stats = rotation::run(
        &defi,
        &db,
        &RotationThresholds::default(),
        Mode::Paper,
        now(),
    )
    .await
    .unwrap();

    assert_eq!(stats.observed, stats.universe - 1);
    let run: Value = sqlx::query_scalar("SELECT stats FROM runs WHERE job = 'rotation'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    let skipped = run["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["slug"], "pendle");
    assert!(skipped[0]["reason"].as_str().unwrap().contains("price"));
}
