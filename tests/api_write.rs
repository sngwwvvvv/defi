#![cfg(feature = "server")]

use axum::body::{to_bytes, Body};
use axum::http::{Request, StatusCode};
use axum::Router;
use chrono::{Duration, Utc};
use defi::server::{router, AppState};
use defi::signals::{Action, Mode, NewSignal, SignalStatus, Strategy};
use defi::store::{pools, protocols, signals, Db};
use serde_json::{json, Value};
use tower::ServiceExt;
use uuid::Uuid;

// Tests share one database; serialize them so truncation cannot race.
static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const POOL: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";

fn new_signal(dedupe_key: &str, mode: Mode) -> NewSignal {
    NewSignal {
        strategy: Strategy::Lp,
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

async fn insert_signal(db: &Db, dedupe_key: &str, mode: Mode) -> Uuid {
    signals::insert(db, &new_signal(dedupe_key, mode))
        .await
        .unwrap()
        .unwrap()
}

async fn insert_action_signal(db: &Db, dedupe_key: &str, mode: Mode, action: Action) -> Uuid {
    let mut signal = new_signal(dedupe_key, mode);
    signal.action = action;
    signals::insert(db, &signal).await.unwrap().unwrap()
}

async fn insert_rotation_signal(db: &Db, slug: &str, mode: Mode) -> Uuid {
    let mut signal = new_signal(&format!("rotation-{slug}"), mode);
    signal.strategy = Strategy::Rotation;
    signal.subject_type = "protocol".to_string();
    signal.subject_id = slug.to_string();
    signals::insert(db, &signal).await.unwrap().unwrap()
}

async fn insert_protocol_snapshot(db: &Db, slug: &str, price: f64) {
    protocols::insert_snapshot(
        db,
        &protocols::ProtocolSnapshot {
            slug: slug.to_string(),
            taken_at: Utc::now(),
            tvl_usd: 1_000_000.0,
            mcap_usd: None,
            price_usd: price,
            tvl7_pct: 0.0,
            tvl30_pct: 0.0,
            price7_pct: 0.0,
            price30_pct: 0.0,
            regime: "risk-on".to_string(),
        },
    )
    .await
    .unwrap();
}

async fn insert_snapshot(db: &Db, age_minutes: i64, price_ratio: f64, liquidity_usd: f64) {
    pools::insert(
        db,
        &pools::PoolSnapshot {
            pool_address: POOL.to_string(),
            base_token: None,
            quote_token: None,
            taken_at: Utc::now() - Duration::minutes(age_minutes),
            block_number: Some(42),
            reserve0: "1000".to_string(),
            reserve1: "400000".to_string(),
            decimals0: 18,
            decimals1: 18,
            price_ratio,
            liquidity_usd,
            volume_usd_24h: 90_000.0,
            fee_apr_pct: 24.1,
        },
    )
    .await
    .unwrap();
}

async fn test_db() -> Db {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    sqlx::query(
        "TRUNCATE signals, positions, position_events, portfolio_snapshots, pool_snapshots, \
         protocols, protocol_snapshots RESTART IDENTITY CASCADE",
    )
    .execute(db.pool())
    .await
    .unwrap();
    db
}

fn app(db: Db, mode: Mode) -> Router {
    router(AppState::new(db, "secret", mode))
}

async fn send(app: &Router, method: &str, uri: &str, body: &str) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", "Bearer secret")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

async fn post(app: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
    send(app, "POST", uri, &body.to_string()).await
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_returns_created_position_and_is_idempotent() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "fill-idempotent", Mode::Paper).await;
    let napp = app(db.clone(), Mode::Paper);
    let body = json!({ "signal_id": signal, "size_usd": 500.0, "entry_ratio": 0.8 });

    let (status, first) = post(&napp, "/v1/positions", body.clone()).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, second) = post(&napp, "/v1/positions", body).await;
    assert_eq!(status, StatusCode::CREATED);

    assert_eq!(first["id"], second["id"]);
    assert_eq!(first["signal_id"], signal.to_string());
    assert_eq!(first["status"], "open");
    assert_eq!(first["ratio_source"], "human");
    assert_eq!(first["size_usd"], 500.0);

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM positions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
    assert_eq!(
        signals::get(&db, signal).await.unwrap().status,
        SignalStatus::Filled
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_unknown_signal_is_404() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let napp = app(db, Mode::Paper);

    let (status, body) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": Uuid::new_v4(), "size_usd": 500.0, "entry_ratio": 0.8 }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].is_string());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_in_wrong_mode_is_409() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    // A PAPER signal must not be recorded while the API runs LIVE.
    let signal = insert_signal(&db, "fill-wrong-mode", Mode::Paper).await;
    let napp = app(db.clone(), Mode::Live);

    let (status, body) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 500.0, "entry_ratio": 0.8 }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"].is_string());

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM positions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_rejects_non_enter_signal() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_action_signal(&db, "fill-exit", Mode::Paper, Action::Exit).await;
    let napp = app(db.clone(), Mode::Paper);

    let (status, body) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 500.0, "entry_ratio": 0.8 }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"].is_string());

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM positions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        signals::get(&db, signal).await.unwrap().status,
        SignalStatus::Proposed
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_rejects_ignored_signal() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "fill-ignored", Mode::Paper).await;
    signals::set_status(&db, signal, SignalStatus::Ignored)
        .await
        .unwrap();
    let napp = app(db.clone(), Mode::Paper);

    let (status, body) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 500.0, "entry_ratio": 0.8 }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"].is_string());

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM positions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        signals::get(&db, signal).await.unwrap().status,
        SignalStatus::Ignored
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn close_computes_pnl() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "close-pnl", Mode::Paper).await;
    let napp = app(db, Mode::Paper);
    let (status, position) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 500.0, "entry_ratio": 0.8 }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = position["id"].as_str().unwrap();

    let (status, closed) = post(
        &napp,
        &format!("/v1/positions/{id}/close"),
        json!({ "exit_value_usd": 480.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(closed["status"], "closed");
    assert_eq!(closed["exit_value_usd"], 480.0);
    assert_eq!(closed["pnl_usd"], -20.0);
    assert!(closed["closed_at"].is_string());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn skip_proposed_signal_marks_ignored() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "skip", Mode::Paper).await;
    let napp = app(db.clone(), Mode::Paper);

    let (status, body) = post(&napp, &format!("/v1/signals/{signal}/skip"), json!({})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], signal.to_string());
    assert_eq!(body["status"], "ignored");
    assert_eq!(
        signals::get(&db, signal).await.unwrap().status,
        SignalStatus::Ignored
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn skip_filled_signal_is_conflict() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "skip-filled", Mode::Paper).await;
    let napp = app(db.clone(), Mode::Paper);

    let (status, _) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 500.0, "entry_ratio": 0.8 }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, body) = post(&napp, &format!("/v1/signals/{signal}/skip"), json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"].is_string());
    assert_eq!(
        signals::get(&db, signal).await.unwrap().status,
        SignalStatus::Filled
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn nav_rejects_non_positive_total() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let napp = app(db, Mode::Paper);

    for body in [
        json!({ "total_usd": 0.0, "cash_usd": 0.0 }),
        json!({ "total_usd": -100.0, "cash_usd": 0.0 }),
        json!({ "total_usd": 100.0, "cash_usd": 150.0 }),
        json!({ "total_usd": 100.0, "cash_usd": -1.0 }),
    ] {
        let (status, error) = post(&napp, "/v1/nav", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(error["error"].is_string());
    }

    let (status, nav) = post(
        &napp,
        "/v1/nav",
        json!({ "total_usd": 10_000.0, "cash_usd": 4_000.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(nav["total_usd"], 10_000.0);
    assert_eq!(nav["cash_usd"], 4_000.0);
    assert!(nav["taken_at"].is_string());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_derives_ratio_and_liquidity_from_the_latest_snapshot() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "fill-snapshot", Mode::Paper).await;
    insert_snapshot(&db, 10, 400.0, 100_000.0).await;
    insert_snapshot(&db, 0, 401.5, 300_000.0).await;
    let napp = app(db, Mode::Paper);

    let (status, position) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 500.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(position["entry_ratio"], 401.5);
    assert_eq!(position["entry_liquidity_usd"], 300_000.0);
    assert_eq!(position["ratio_source"], "snapshot");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn rotation_fill_derives_the_entry_price_from_the_snapshot() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_rotation_signal(&db, "aave", Mode::Paper).await;
    insert_protocol_snapshot(&db, "aave", 90.5).await;
    let napp = app(db, Mode::Paper);

    let (status, position) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 1000.0, "entry_ratio": 1.5 }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(position["entry_price_usd"], 90.5);
    assert!(position["entry_ratio"].is_null());
    assert!(position["entry_liquidity_usd"].is_null());
    assert_eq!(position["ratio_source"], "snapshot");
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn rotation_fill_without_snapshot_is_conflict() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_rotation_signal(&db, "aave", Mode::Paper).await;
    let napp = app(db.clone(), Mode::Paper);

    let (status, body) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 1000.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"]
        .as_str()
        .unwrap()
        .contains("no protocol snapshot"));

    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM positions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn write_requests_reject_invalid_input() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "invalid-input", Mode::Paper).await;
    let napp = app(db.clone(), Mode::Paper);
    let (status, position) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 500.0, "entry_ratio": 0.8 }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = position["id"].as_str().unwrap();

    let (status, _) = post(
        &napp,
        &format!("/v1/positions/{id}/close"),
        json!({ "exit_value_usd": -1.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = post(
        &napp,
        "/v1/positions/not-a-uuid/close",
        json!({ "exit_value_usd": 1.0 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = post(
        &napp,
        "/v1/positions",
        json!({
            "signal_id": signal,
            "size_usd": 500.0,
            "entry_liquidity_usd": 1.0
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = post(
        &napp,
        "/v1/positions",
        json!({ "signal_id": signal, "size_usd": 0.0, "entry_ratio": 0.8 }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = send(&napp, "POST", "/v1/nav", "{not json").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // None of the rejected writes added a second position or a NAV row.
    let positions: i64 = sqlx::query_scalar("SELECT count(*) FROM positions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(positions, 1);
    let navs: i64 = sqlx::query_scalar("SELECT count(*) FROM portfolio_snapshots")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(navs, 0);
}
