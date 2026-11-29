#![cfg(feature = "server")]

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use chrono::{Duration, Utc};
use defi::server::{router, AppState};
use defi::signals::{Action, Mode, NewSignal, SignalStatus, Strategy};
use defi::store::positions::{self, NewPosition, RatioSource};
use defi::store::{pools, signals, Db};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

// Tests share one database; serialize them so truncation cannot race.
static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const POOL: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";

fn new_signal(dedupe_key: &str, strategy: Strategy, mode: Mode) -> NewSignal {
    NewSignal {
        strategy,
        subject_type: "pool".to_string(),
        subject_id: POOL.to_string(),
        action: Action::Enter,
        score: Some(0.82),
        facts: json!({ "fee_apr_pct": 24.1 }),
        invalidation: json!({ "max_ratio_deviation_pct": 20.0 }),
        thresholds_version: "lp-v1@abc".to_string(),
        code_version: "abc".to_string(),
        mode,
        expires_at: None,
        dedupe_key: dedupe_key.to_string(),
    }
}

fn new_position(signal_id: Uuid) -> NewPosition {
    NewPosition {
        signal_id,
        size_usd: 500.0,
        entry_ratio: Some(0.8),
        entry_price_usd: Some(400.0),
        entry_liquidity_usd: Some(300_000.0),
        amount_base: Some(1.0),
        amount_quote: Some(400.0),
        ratio_source: RatioSource::Human,
        note: None,
    }
}

async fn test_db() -> Db {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    sqlx::query(
        "TRUNCATE signals, positions, position_events, portfolio_snapshots, pool_snapshots \
         RESTART IDENTITY CASCADE",
    )
    .execute(db.pool())
    .await
    .unwrap();
    db
}

fn app(db: Db) -> Router {
    router(AppState::new(db, "secret", Mode::Paper))
}

async fn get(app: &Router, uri: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .header("authorization", "Bearer secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let json = serde_json::from_slice(&body).unwrap_or(Value::Null);
    (status, json)
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn signals_list_filters_by_strategy_and_status() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let lp_proposed = signals::insert(&db, &new_signal("lp-1", Strategy::Lp, Mode::Paper))
        .await
        .unwrap()
        .unwrap();
    let lp_acknowledged = signals::insert(&db, &new_signal("lp-2", Strategy::Lp, Mode::Paper))
        .await
        .unwrap()
        .unwrap();
    signals::set_status(&db, lp_acknowledged, SignalStatus::Acknowledged)
        .await
        .unwrap();
    signals::insert(
        &db,
        &new_signal("rotation-1", Strategy::Rotation, Mode::Paper),
    )
    .await
    .unwrap();

    let app = app(db);
    let (status, body) = get(&app, "/v1/signals?strategy=lp&status=proposed&limit=50").await;
    assert_eq!(status, StatusCode::OK);
    let rows = body.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["id"], lp_proposed.to_string());
    assert_eq!(rows[0]["strategy"], "lp");
    assert_eq!(rows[0]["status"], "proposed");

    let (status, body) = get(&app, "/v1/signals?limit=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.as_array().unwrap().len(), 2);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn signal_detail_returns_facts() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let id = signals::insert(&db, &new_signal("lp-detail", Strategy::Lp, Mode::Paper))
        .await
        .unwrap()
        .unwrap();

    let (status, body) = get(&app(db), &format!("/v1/signals/{id}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], id.to_string());
    assert_eq!(body["facts"]["fee_apr_pct"], 24.1);
    assert_eq!(body["invalidation"]["max_ratio_deviation_pct"], 20.0);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn missing_signal_is_404() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let (status, body) = get(&app(db), &format!("/v1/signals/{}", Uuid::new_v4())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].is_string());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn nav_without_snapshot_is_404() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let (status, body) = get(&app(db), "/v1/nav").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].is_string());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn nav_returns_the_latest_snapshot() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    positions::insert_nav(&db, 1000.0, 400.0, None)
        .await
        .unwrap();
    positions::insert_nav(&db, 1200.0, 500.0, Some("newer"))
        .await
        .unwrap();

    let (status, body) = get(&app(db), "/v1/nav").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["total_usd"], 1200.0);
    assert_eq!(body["cash_usd"], 500.0);
    assert_eq!(body["note"], "newer");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn positions_filter_by_mode_and_status() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal_id = signals::insert(&db, &new_signal("lp-fill", Strategy::Lp, Mode::Paper))
        .await
        .unwrap()
        .unwrap();
    positions::fill(&db, &new_position(signal_id))
        .await
        .unwrap();

    let app = app(db);
    let (status, body) = get(&app, "/v1/positions?mode=PAPER&status=open").await;
    assert_eq!(status, StatusCode::OK);
    let rows = body.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["signal_id"], signal_id.to_string());
    assert_eq!(rows[0]["mode"], "PAPER");

    let (status, body) = get(&app, "/v1/positions?mode=LIVE").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.as_array().unwrap().is_empty());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn pool_snapshot_returns_the_latest_reading() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let now = Utc::now();
    for (minutes, ratio) in [(10, 400.0), (0, 401.0)] {
        let snapshot = pools::PoolSnapshot {
            pool_address: POOL.to_string(),
            base_token: None,
            quote_token: None,
            taken_at: now - Duration::minutes(minutes),
            block_number: Some(42),
            reserve0: "1000".to_string(),
            reserve1: "400000".to_string(),
            decimals0: 18,
            decimals1: 18,
            price_ratio: ratio,
            liquidity_usd: 300_000.0,
            volume_usd_24h: 90_000.0,
            fee_apr_pct: 24.1,
        };
        pools::insert(&db, &snapshot).await.unwrap();
    }

    let (status, body) = get(&app(db), &format!("/v1/pools/{POOL}/snapshot")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["pool_address"], POOL);
    assert_eq!(body["price_ratio"], 401.0);
    assert_eq!(body["fee_apr_pct"], 24.1);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn missing_pool_snapshot_is_404() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let (status, body) = get(&app(db), "/v1/pools/0xdead/snapshot").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].is_string());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn brief_reports_nav_age_and_mode() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    sqlx::query(
        "INSERT INTO portfolio_snapshots (taken_at, total_usd, cash_usd, note) \
         VALUES (now() - interval '8 days', 1500.0, 600.0, 'stale')",
    )
    .execute(db.pool())
    .await
    .unwrap();

    let (status, body) = get(&app(db), "/v1/brief").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["mode"], "PAPER");
    assert!(body["generated_at"].is_string());
    assert!(body["nav_age_secs"].as_i64().unwrap() > 7 * 86_400);
    assert!(body["regime"].is_null());
    assert!(body["rotation"].is_null());
    assert_eq!(body["lp"]["action"], "HOLD");
    assert!(body["lp"]["positions"].as_array().unwrap().is_empty());
    let alerts = body["alerts"].as_array().unwrap();
    assert!(alerts.iter().any(|alert| alert == "nav older than 7 days"));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn invalid_query_values_are_400() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let app = app(db);
    for uri in [
        "/v1/signals?strategy=nope",
        "/v1/signals?status=nope",
        "/v1/signals?limit=abc",
        "/v1/positions?mode=nope",
        "/v1/positions?status=nope",
        "/v1/signals/not-a-uuid",
    ] {
        let (status, body) = get(&app, uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert!(body["error"].is_string(), "{uri}");
    }
}
