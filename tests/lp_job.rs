#![cfg(feature = "server")]

use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use defi::api::Defi;
use defi::cache::CacheConfig;
use defi::config::{BaseUrls, Config, Keys};
use defi::http::HttpConfig;
use defi::jobs::lp;
use defi::ratelimit::Limits;
use defi::signals::lp::LpThresholds;
use defi::signals::{Action, Mode};
use defi::store::{self, Db};
use serde_json::json;
use wiremock::matchers::{body_string_contains, method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const A: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";
const B: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";
/// The V2 pair address the mocked factory returns for A/B.
const PAIR: &str = "0x2222222222222222222222222222222222222222";
/// A pool with an open position but no candidate listing.
const HELD: &str = "0x3000000000000000000000000000000000000003";
/// A held pool whose fill was recorded without an entry ratio.
const NULL_POOL: &str = "0x4000000000000000000000000000000000000004";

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
            dexpaprika: server.uri(),
            pancakeswap_tokens: format!("{}/tokens.json", server.uri()),
            bsc_rpcs: vec![server.uri()],
            llama_coins: server.uri(),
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
         portfolio_snapshots RESTART IDENTITY CASCADE",
    )
    .execute(db.pool())
    .await
    .unwrap();
    db
}

async fn mount_curated(server: &MockServer) {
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
    mount_stable_prices(server).await;
}

/// Every BSC stablecoin quoted at exactly $1.00, so no pool is depegged.
async fn mount_stable_prices(server: &MockServer) {
    let coins: serde_json::Map<String, serde_json::Value> = defi::signals::lp::STABLECOINS
        .iter()
        .map(|token| {
            (
                format!("bsc:{token}"),
                json!({"price": 1.0, "timestamp": 1_700_000_000}),
            )
        })
        .collect();
    Mock::given(method("GET"))
        .and(path_regex(r"^/prices/current/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "coins": coins })))
        .mount(server)
        .await;
}

/// Whole-chain TVL series; `start` is 30 days before `end`.
async fn mount_regime(server: &MockServer, start: f64, end: f64, now: DateTime<Utc>) {
    Mock::given(method("GET"))
        .and(path("/v2/historicalChainTvl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"date": (now - chrono::Duration::days(30)).timestamp(), "tvl": start},
            {"date": now.timestamp(), "tvl": end}
        ])))
        .mount(server)
        .await;
}

fn pool_row(pool: &str, base: &str, quote: &str, liquidity: f64, volume: f64) -> serde_json::Value {
    json!({
        "id": pool,
        "dex_id": "pancakeswap_v2",
        "price_usd": 1.0,
        "liquidity_usd": liquidity,
        "volume_usd_24h": volume,
        "tokens": [{"id": base}, {"id": quote}]
    })
}

async fn mount_pools(server: &MockServer, rows: Vec<serde_json::Value>) {
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": rows,
            "has_next_page": false
        })))
        .mount(server)
        .await;
}

/// Token-scoped pool search, used to find a held pool outside the candidate list.
async fn mount_pools_by_token(server: &MockServer, token: &str, rows: Vec<serde_json::Value>) {
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .and(query_param("token_address", token))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "results": rows,
            "has_next_page": false
        })))
        .mount(server)
        .await;
}

async fn mount_pools_error(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/networks/bsc/pools/search"))
        .respond_with(ResponseTemplate::new(500).set_body_string("boom"))
        .mount(server)
        .await;
}

/// Reserves that normalize to a price ratio of 1.0 for the A/B pair.
async fn mount_pair(server: &MockServer) {
    Mock::given(method("POST"))
        .and(body_string_contains("0xe6a43905"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0", "id": 1, "result": PAIR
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
                format!("{:064x}", 1_000_000_000_000_000_000u128),
                "0".repeat(64)
            )
        })))
        .mount(server)
        .await;
    for (token, decimals) in [(A, 6), (B, 18)] {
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

async fn mount_healthy_candidate(server: &MockServer) {
    mount_curated(server).await;
    // 300k daily volume over 1M liquidity: fee APR 27.375%, turnover 0.3.
    mount_pools(server, vec![pool_row(PAIR, A, B, 1_000_000.0, 300_000.0)]).await;
    mount_pair(server).await;
}

fn snapshot(pool: &str, taken_at: DateTime<Utc>, price_ratio: f64) -> store::pools::PoolSnapshot {
    store::pools::PoolSnapshot {
        pool_address: pool.to_string(),
        base_token: None,
        quote_token: None,
        taken_at,
        block_number: None,
        reserve0: "1000000".to_string(),
        reserve1: "1000000000000000000".to_string(),
        decimals0: 6,
        decimals1: 18,
        price_ratio,
        liquidity_usd: 1_000_000.0,
        volume_usd_24h: 300_000.0,
        fee_apr_pct: 27.375,
    }
}

/// Seed an open LP position with a stale-fill signal, as a human fill would.
async fn open_position(
    db: &Db,
    pool: &str,
    mode: Mode,
    entry_ratio: Option<f64>,
    entry_liquidity_usd: f64,
    opened_at: DateTime<Utc>,
) {
    let signal_id = store::signals::insert(
        db,
        &defi::signals::NewSignal {
            strategy: defi::signals::Strategy::Lp,
            subject_type: "pool".to_string(),
            subject_id: pool.to_string(),
            action: Action::Enter,
            score: None,
            facts: json!({}),
            invalidation: json!({}),
            thresholds_version: "seed".to_string(),
            code_version: "seed".to_string(),
            mode,
            expires_at: None,
            dedupe_key: format!("seed|{pool}|{}", uuid::Uuid::new_v4()),
        },
    )
    .await
    .unwrap()
    .unwrap();
    sqlx::query(
        "INSERT INTO positions (id, signal_id, strategy, subject_id, mode, opened_at, \
         entry_ratio, entry_liquidity_usd, size_usd, ratio_source, status) \
         VALUES ($1, $2, 'lp', $3, $4, $5, $6, $7, 1000.0, 'human', 'open')",
    )
    .bind(uuid::Uuid::new_v4())
    .bind(signal_id)
    .bind(pool)
    .bind(mode.as_str())
    .bind(opened_at)
    .bind(entry_ratio)
    .bind(entry_liquidity_usd)
    .execute(db.pool())
    .await
    .unwrap();
}

async fn lp_signals(db: &Db) -> Vec<defi::signals::Signal> {
    store::signals::list(db, Some(defi::signals::Strategy::Lp), None, 100)
        .await
        .unwrap()
        .into_iter()
        // Seeded fill signals use a `seed|` key; only job output has `lp|`.
        .filter(|signal| signal.dedupe_key.starts_with("lp|"))
        .collect()
}

/// Record a NAV snapshot at an explicit time so the 7-day gate is testable.
async fn insert_nav_at(db: &Db, taken_at: DateTime<Utc>) {
    sqlx::query(
        "INSERT INTO portfolio_snapshots (taken_at, total_usd, cash_usd) \
         VALUES ($1, 100000.0, 30000.0)",
    )
    .bind(taken_at)
    .execute(db.pool())
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn healthy_pool_creates_one_enter_signal() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_healthy_candidate(&server).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    insert_nav_at(&db, now - chrono::Duration::days(1)).await;
    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.candidates, 1);
    assert_eq!(stats.snapshots, 1);
    assert_eq!(stats.entered, 1);
    assert_eq!(stats.exited, 0);
    assert_eq!(stats.no_data, 0);
    assert!(stats.risk_on);

    let signals = lp_signals(&db).await;
    let enters: Vec<_> = signals
        .iter()
        .filter(|signal| signal.action == Action::Enter)
        .collect();
    assert_eq!(enters.len(), 1);
    let enter = enters[0];
    assert_eq!(enter.subject_id, PAIR);
    assert_eq!(enter.mode, Mode::Paper);
    assert!(enter
        .dedupe_key
        .starts_with(&format!("lp|{PAIR}|ENTER|2023-11-14|")));
    assert_eq!(enter.thresholds_version, LpThresholds::default().version());
    assert_eq!(enter.code_version, env!("DEFI_GIT_SHA"));

    let facts = &enter.facts;
    assert!((facts["fee_apr_pct"].as_f64().unwrap() - 27.375).abs() < 1e-9);
    assert!((facts["price_ratio"].as_f64().unwrap() - 1.0).abs() < 1e-9);
    assert!((facts["liquidity_usd"].as_f64().unwrap() - 1_000_000.0).abs() < 1e-9);
    assert_eq!(facts["data_age_secs"].as_i64(), Some(0));
    assert_eq!(facts["regime"].as_str(), Some("RISK_ON"));

    let (status, stats_json): (String, Option<serde_json::Value>) =
        sqlx::query_as("SELECT status, stats FROM runs WHERE job = 'lp' ORDER BY id DESC LIMIT 1")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(status, "ok");
    let stats_json = stats_json.unwrap();
    assert_eq!(stats_json["entered"], 1);
    assert_eq!(stats_json["regime"].as_str(), Some("RISK_ON"));
    assert_eq!(stats_json["nav_age_secs"].as_i64(), Some(86_400));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn risk_off_creates_no_enter_signal() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_healthy_candidate(&server).await;
    mount_regime(&server, 120.0, 100.0, now).await;

    let db = test_db().await;
    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.candidates, 1);
    assert_eq!(stats.snapshots, 1);
    assert_eq!(stats.entered, 0);
    assert!(!stats.risk_on);
    assert!(lp_signals(&db).await.is_empty());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn short_regime_history_creates_no_enter_signal() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_healthy_candidate(&server).await;
    // One point means less than 30 days of history: conservative risk-off.
    Mock::given(method("GET"))
        .and(path("/v2/historicalChainTvl"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"date": now.timestamp(), "tvl": 120.0}
        ])))
        .mount(&server)
        .await;

    let db = test_db().await;
    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.snapshots, 1);
    assert_eq!(stats.entered, 0);
    assert!(lp_signals(&db).await.is_empty());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn second_run_same_day_is_deduped() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_healthy_candidate(&server).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    insert_nav_at(&db, now - chrono::Duration::days(1)).await;
    let defi = Defi::new(config(&server)).unwrap();
    let thresholds = LpThresholds::default();
    let first = lp::run(&defi, &db, &thresholds, Mode::Paper, now)
        .await
        .unwrap();
    let second = lp::run(&defi, &db, &thresholds, Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(first.entered, 1);
    assert_eq!(second.entered, 0);
    let enters = lp_signals(&db)
        .await
        .into_iter()
        .filter(|signal| signal.action == Action::Enter)
        .count();
    assert_eq!(enters, 1);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn stale_snapshot_creates_no_data_signal_for_open_position() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_curated(&server).await;
    mount_pools(&server, Vec::new()).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    store::pools::insert(&db, &snapshot(HELD, now - chrono::Duration::hours(3), 1.0))
        .await
        .unwrap();
    open_position(
        &db,
        HELD,
        Mode::Paper,
        Some(1.0),
        1_000_000.0,
        now - chrono::Duration::days(5),
    )
    .await;

    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.candidates, 0);
    assert_eq!(stats.no_data, 1);
    assert_eq!(stats.exited, 0);

    let signals = lp_signals(&db).await;
    let no_data: Vec<_> = signals
        .iter()
        .filter(|signal| signal.action == Action::NoData)
        .collect();
    assert_eq!(no_data.len(), 1);
    assert_eq!(no_data[0].subject_id, HELD);
    assert_eq!(
        no_data[0].dedupe_key,
        format!("lp|{HELD}|NO_DATA|2023-11-14")
    );
    assert_eq!(no_data[0].facts["data_age_secs"].as_i64(), Some(10_800));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn off_mode_suppresses_enter_but_keeps_exit() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_healthy_candidate(&server).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    // Entry ratio 1.0 against a fresh 1.3 ratio: +30% breaks the 20% limit.
    store::pools::insert(
        &db,
        &snapshot(HELD, now - chrono::Duration::minutes(1), 1.3),
    )
    .await
    .unwrap();
    open_position(
        &db,
        HELD,
        Mode::Paper,
        Some(1.0),
        1_000_000.0,
        now - chrono::Duration::days(5),
    )
    .await;

    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Off, now)
        .await
        .unwrap();

    assert_eq!(stats.entered, 0);
    assert_eq!(stats.exited, 1);

    let signals = lp_signals(&db).await;
    assert!(!signals.iter().any(|signal| signal.action == Action::Enter));
    let exits: Vec<_> = signals
        .iter()
        .filter(|signal| signal.action == Action::Exit)
        .collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].subject_id, HELD);
    assert_eq!(exits[0].mode, Mode::Off);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn null_entry_ratio_does_not_stop_other_positions() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_curated(&server).await;
    mount_pools(&server, Vec::new()).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    // The NULL-ratio position is newest, so it is evaluated first.
    store::pools::insert(
        &db,
        &snapshot(NULL_POOL, now - chrono::Duration::minutes(1), 1.0),
    )
    .await
    .unwrap();
    store::pools::insert(
        &db,
        &snapshot(HELD, now - chrono::Duration::minutes(1), 1.3),
    )
    .await
    .unwrap();
    open_position(
        &db,
        HELD,
        Mode::Paper,
        Some(1.0),
        1_000_000.0,
        now - chrono::Duration::days(5),
    )
    .await;
    open_position(
        &db,
        NULL_POOL,
        Mode::Paper,
        None,
        1_000_000.0,
        now - chrono::Duration::days(1),
    )
    .await;

    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.exited, 1);
    assert_eq!(stats.no_data, 1);

    let signals = lp_signals(&db).await;
    let exits: Vec<_> = signals
        .iter()
        .filter(|signal| signal.action == Action::Exit)
        .collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].subject_id, HELD);

    let no_data: Vec<_> = signals
        .iter()
        .filter(|signal| signal.action == Action::NoData)
        .collect();
    assert_eq!(no_data.len(), 1);
    assert_eq!(no_data[0].subject_id, NULL_POOL);
    assert_eq!(
        no_data[0].dedupe_key,
        format!("lp|{NULL_POOL}|NO_DATA|2023-11-14")
    );
    assert!(no_data[0].facts["reasons"][0]
        .as_str()
        .unwrap()
        .contains("entry ratio"));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn position_without_snapshot_emits_no_data_signal() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_curated(&server).await;
    mount_pools(&server, Vec::new()).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    open_position(
        &db,
        HELD,
        Mode::Paper,
        Some(1.0),
        1_000_000.0,
        now - chrono::Duration::days(5),
    )
    .await;

    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.no_data, 1);
    let signals = lp_signals(&db).await;
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].action, Action::NoData);
    assert_eq!(signals[0].subject_id, HELD);
    assert_eq!(
        signals[0].dedupe_key,
        format!("lp|{HELD}|NO_DATA|2023-11-14")
    );
    assert!(signals[0].facts["reasons"][0]
        .as_str()
        .unwrap()
        .contains("no pool snapshot"));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn candidate_failure_still_evaluates_positions() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_curated(&server).await;
    mount_pools_error(&server).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    store::pools::insert(
        &db,
        &snapshot(HELD, now - chrono::Duration::minutes(1), 1.3),
    )
    .await
    .unwrap();
    open_position(
        &db,
        HELD,
        Mode::Paper,
        Some(1.0),
        1_000_000.0,
        now - chrono::Duration::days(5),
    )
    .await;

    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.candidates, 0);
    assert_eq!(stats.exited, 1);

    let signals = lp_signals(&db).await;
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].action, Action::Exit);
    assert_eq!(signals[0].subject_id, HELD);

    let (status, stats_json): (String, Option<serde_json::Value>) =
        sqlx::query_as("SELECT status, stats FROM runs WHERE job = 'lp' ORDER BY id DESC LIMIT 1")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(status, "ok");
    let errors = stats_json.unwrap()["errors"].as_array().unwrap().clone();
    assert!(!errors.is_empty());
    assert!(errors[0].as_str().unwrap().contains("candidates"));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn missing_or_stale_nav_suppresses_enter() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_healthy_candidate(&server).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    // No NAV row at all: ENTER must stay off.
    let defi = Defi::new(config(&server)).unwrap();
    let first = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();
    assert_eq!(first.entered, 0);

    insert_nav_at(&db, now - chrono::Duration::days(8)).await;
    let second = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();
    assert_eq!(second.entered, 0);

    let (status, stats_json): (String, Option<serde_json::Value>) =
        sqlx::query_as("SELECT status, stats FROM runs WHERE job = 'lp' ORDER BY id DESC LIMIT 1")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(status, "ok");
    assert_eq!(
        stats_json.unwrap()["nav_age_secs"].as_i64(),
        Some(8 * 86_400)
    );

    assert!(!lp_signals(&db)
        .await
        .iter()
        .any(|signal| signal.action == Action::Enter));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fresh_nav_allows_enter() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_healthy_candidate(&server).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    insert_nav_at(&db, now - chrono::Duration::days(1)).await;

    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.entered, 1);
    let enters = lp_signals(&db)
        .await
        .into_iter()
        .filter(|signal| signal.action == Action::Enter)
        .count();
    assert_eq!(enters, 1);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn held_pool_outside_candidates_still_gets_a_fresh_snapshot_and_exit() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_curated(&server).await;
    // The held pool is findable by token but absent from the candidate list.
    mount_pools_by_token(
        &server,
        A,
        vec![pool_row(PAIR, A, B, 1_000_000.0, 300_000.0)],
    )
    .await;
    mount_pools(&server, Vec::new()).await;
    mount_regime(&server, 100.0, 120.0, now).await;
    mount_pair(&server).await;

    let db = test_db().await;
    let mut stale = snapshot(PAIR, now - chrono::Duration::hours(3), 1.0);
    stale.base_token = Some(A.to_string());
    stale.quote_token = Some(B.to_string());
    store::pools::insert(&db, &stale).await.unwrap();
    // Entry 0.7 against the fresh 1.0 ratio is +42.8%, over the 20% exit limit.
    open_position(
        &db,
        PAIR,
        Mode::Paper,
        Some(0.7),
        1_000_000.0,
        now - chrono::Duration::days(5),
    )
    .await;

    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.candidates, 0);
    assert_eq!(stats.snapshots, 1);
    assert_eq!(stats.exited, 1);
    assert_eq!(stats.no_data, 0);

    let fresh: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pool_snapshots WHERE pool_address = $1 AND taken_at = $2",
    )
    .bind(PAIR)
    .bind(now)
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(fresh, 1);

    let signals = lp_signals(&db).await;
    let exits: Vec<_> = signals
        .iter()
        .filter(|signal| signal.action == Action::Exit)
        .collect();
    assert_eq!(exits.len(), 1);
    assert_eq!(exits[0].subject_id, PAIR);
    assert!(!signals.iter().any(|signal| signal.action == Action::NoData));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn held_pool_missing_from_vendor_list_degrades_to_no_data() {
    let _guard = DB_LOCK.lock().await;
    let server = MockServer::start().await;
    let now = Utc.timestamp_opt(1_700_000_000, 0).unwrap();
    mount_curated(&server).await;
    // The token lookup returns no pool matching the held address.
    mount_pools_by_token(&server, A, Vec::new()).await;
    mount_pools(&server, Vec::new()).await;
    mount_regime(&server, 100.0, 120.0, now).await;

    let db = test_db().await;
    let mut stale = snapshot(HELD, now - chrono::Duration::hours(3), 1.3);
    stale.base_token = Some(A.to_string());
    stale.quote_token = Some(B.to_string());
    store::pools::insert(&db, &stale).await.unwrap();
    open_position(
        &db,
        HELD,
        Mode::Paper,
        Some(1.0),
        1_000_000.0,
        now - chrono::Duration::days(5),
    )
    .await;

    let defi = Defi::new(config(&server)).unwrap();
    let stats = lp::run(&defi, &db, &LpThresholds::default(), Mode::Paper, now)
        .await
        .unwrap();

    assert_eq!(stats.candidates, 0);
    assert_eq!(stats.snapshots, 0);
    assert_eq!(stats.exited, 0);
    assert_eq!(stats.no_data, 1);

    let signals = lp_signals(&db).await;
    assert_eq!(signals.len(), 1);
    assert_eq!(signals[0].action, Action::NoData);
    assert_eq!(signals[0].subject_id, HELD);

    let (status, stats_json): (String, Option<serde_json::Value>) =
        sqlx::query_as("SELECT status, stats FROM runs WHERE job = 'lp' ORDER BY id DESC LIMIT 1")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(status, "ok");
    let errors = stats_json.unwrap()["errors"].as_array().unwrap().clone();
    assert!(errors
        .iter()
        .any(|error| error.as_str() == Some(&format!("pool not listed: {HELD}"))));
}
