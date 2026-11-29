#![cfg(feature = "server")]

use defi::error::Error;
use defi::signals::{Action, Mode, NewSignal, SignalStatus, Strategy};
use defi::store::Db;
use serde_json::json;

// Tests share one database; serialize them so truncation cannot race.
static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn new_signal(dedupe_key: &str) -> NewSignal {
    NewSignal {
        strategy: Strategy::Lp,
        subject_type: "pool".to_string(),
        subject_id: "0xpool".to_string(),
        action: Action::Enter,
        score: Some(0.82),
        facts: json!({ "fee_apr_pct": 24.1 }),
        invalidation: json!({ "max_ratio_deviation_pct": 20.0 }),
        thresholds_version: "lp-v1@abc".to_string(),
        code_version: "abc".to_string(),
        mode: Mode::Paper,
        expires_at: None,
        dedupe_key: dedupe_key.to_string(),
    }
}

async fn test_db() -> Db {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    sqlx::query("TRUNCATE signals, positions, position_events, runs RESTART IDENTITY CASCADE")
        .execute(db.pool())
        .await
        .unwrap();
    db
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn duplicate_dedupe_key_is_not_inserted_twice() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let new = new_signal("lp|0xpool|ENTER|2026-11-29|v1");
    let first = defi::store::signals::insert(&db, &new).await.unwrap();
    let second = defi::store::signals::insert(&db, &new).await.unwrap();
    assert!(first.is_some());
    assert!(second.is_none());
    let rows = defi::store::signals::list(&db, None, None, 10)
        .await
        .unwrap();
    assert_eq!(
        rows.iter()
            .filter(|row| row.dedupe_key == new.dedupe_key)
            .count(),
        1
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn signal_status_and_delivery_round_trip() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let id = defi::store::signals::insert(&db, &new_signal("k1"))
        .await
        .unwrap()
        .unwrap();
    defi::store::signals::set_status(&db, id, SignalStatus::Acknowledged)
        .await
        .unwrap();
    defi::store::signals::mark_delivered(&db, id, "hermes")
        .await
        .unwrap();
    let row = defi::store::signals::get(&db, id).await.unwrap();
    assert_eq!(row.status, SignalStatus::Acknowledged);
    assert_eq!(row.delivery.as_deref(), Some("hermes"));
    assert!(row.delivered_at.is_some());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn off_mode_signal_is_stored() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let mut new = new_signal("off|exit|2026-11-29");
    new.mode = Mode::Off;
    new.action = Action::Exit;
    let id = defi::store::signals::insert(&db, &new).await.unwrap();
    let row = defi::store::signals::get(&db, id.unwrap()).await.unwrap();
    assert_eq!(row.mode, Mode::Off);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn list_filters_only_when_asked() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let mut rotation = new_signal("rotation-1");
    rotation.strategy = Strategy::Rotation;
    rotation.action = Action::RiskOff;
    defi::store::signals::insert(&db, &rotation).await.unwrap();
    defi::store::signals::insert(&db, &new_signal("lp-1"))
        .await
        .unwrap();
    let all = defi::store::signals::list(&db, None, None, 10)
        .await
        .unwrap();
    assert_eq!(all.len(), 2);
    let lp = defi::store::signals::list(&db, Some(Strategy::Lp), None, 10)
        .await
        .unwrap();
    assert_eq!(lp.len(), 1);
    assert!(lp.iter().all(|row| row.strategy == Strategy::Lp));
    let proposed = defi::store::signals::list(&db, None, Some(SignalStatus::Proposed), 10)
        .await
        .unwrap();
    assert_eq!(proposed.len(), 2);
    let filled = defi::store::signals::list(&db, None, Some(SignalStatus::Filled), 10)
        .await
        .unwrap();
    assert!(filled.is_empty());
    assert!(
        defi::store::signals::list(&db, None, None, 1)
            .await
            .unwrap()
            .len()
            == 1
    );
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn missing_signal_is_not_found() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let err = defi::store::signals::get(&db, uuid::Uuid::new_v4())
        .await
        .unwrap_err();
    assert!(matches!(err, Error::NotFound { .. }));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn run_lifecycle_records_finish() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let run_id = defi::store::signals::record_run_start(&db, "lp")
        .await
        .unwrap();
    defi::store::signals::record_run_finish(&db, run_id, "ok", None, json!({ "entered": 1 }))
        .await
        .unwrap();
    let (job, status, error, stats): (String, String, Option<String>, serde_json::Value) =
        sqlx::query_as("SELECT job, status, error, stats FROM runs WHERE id = $1")
            .bind(run_id)
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(job, "lp");
    assert_eq!(status, "ok");
    assert!(error.is_none());
    assert_eq!(stats, json!({ "entered": 1 }));
}
