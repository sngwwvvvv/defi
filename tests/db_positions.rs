#![cfg(feature = "server")]

use defi::error::Error;
use defi::signals::{Action, Mode, NewSignal, SignalStatus, Strategy};
use defi::store::positions::{
    close, fill, insert_nav, latest_nav, list, void, NewPosition, PositionStatus, RatioSource,
};
use defi::store::Db;
use serde_json::json;
use uuid::Uuid;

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

fn new_position(signal_id: Uuid, size_usd: f64, entry_ratio: Option<f64>) -> NewPosition {
    NewPosition {
        signal_id,
        size_usd,
        entry_ratio,
        entry_price_usd: Some(1.0),
        entry_liquidity_usd: Some(300_000.0),
        amount_base: Some(1.0),
        amount_quote: Some(400.0),
        ratio_source: if entry_ratio.is_some() {
            RatioSource::Human
        } else {
            RatioSource::Snapshot
        },
        note: Some("manual fill".to_string()),
    }
}

async fn insert_signal(db: &Db, dedupe_key: &str) -> Uuid {
    defi::store::signals::insert(db, &new_signal(dedupe_key))
        .await
        .unwrap()
        .unwrap()
}

async fn test_db() -> Db {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    sqlx::query(
        "TRUNCATE signals, positions, position_events, portfolio_snapshots \
         RESTART IDENTITY CASCADE",
    )
    .execute(db.pool())
    .await
    .unwrap();
    db
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_marks_signal_filled_and_is_idempotent() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "k-fill").await;
    let input = new_position(signal, 500.0, Some(0.8));
    let first = fill(&db, &input).await.unwrap();
    let second = fill(&db, &input).await.unwrap();
    assert_eq!(first.id, second.id);
    assert_eq!(first.status, PositionStatus::Open);
    assert_eq!(first.mode, Mode::Paper);
    assert_eq!(first.ratio_source, RatioSource::Human);
    let row = defi::store::signals::get(&db, signal).await.unwrap();
    assert_eq!(row.status, SignalStatus::Filled);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM positions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_unknown_signal_is_not_found() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let err = fill(&db, &new_position(Uuid::new_v4(), 500.0, None))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::NotFound { .. }));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_off_signal_is_a_conflict() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let mut signal = new_signal("k-off");
    signal.mode = Mode::Off;
    let signal = defi::store::signals::insert(&db, &signal)
        .await
        .unwrap()
        .unwrap();
    let err = fill(&db, &new_position(signal, 500.0, None))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Conflict(_)));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn close_sets_realized_pnl_from_exit_value() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "k-close").await;
    let p = fill(&db, &new_position(signal, 500.0, Some(0.8)))
        .await
        .unwrap();
    let closed = close(&db, p.id, 480.0).await.unwrap();
    assert_eq!(closed.status, PositionStatus::Closed);
    assert_eq!(closed.pnl_usd, Some(-20.0));
    assert_eq!(closed.exit_value_usd, Some(480.0));
    assert!(closed.closed_at.is_some());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn close_twice_or_after_void_is_a_conflict() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "k-close-twice").await;
    let p = fill(&db, &new_position(signal, 500.0, None)).await.unwrap();
    close(&db, p.id, 480.0).await.unwrap();
    let err = close(&db, p.id, 490.0).await.unwrap_err();
    assert!(matches!(err, Error::Conflict(_)));

    let signal = insert_signal(&db, "k-close-voided").await;
    let p = fill(&db, &new_position(signal, 500.0, None)).await.unwrap();
    void(&db, p.id, None).await.unwrap();
    let err = close(&db, p.id, 490.0).await.unwrap_err();
    assert!(matches!(err, Error::Conflict(_)));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn void_of_closed_position_is_conflict() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "k-void-closed").await;
    let p = fill(&db, &new_position(signal, 500.0, None)).await.unwrap();
    let closed = close(&db, p.id, 480.0).await.unwrap();

    let err = void(&db, p.id, Some("mistake")).await.unwrap_err();
    assert!(matches!(err, Error::Conflict(_)));

    let rows = list(&db, None, None).await.unwrap();
    let after = rows.iter().find(|row| row.id == closed.id).unwrap();
    assert_eq!(after.status, PositionStatus::Closed);
    assert_eq!(after.pnl_usd, closed.pnl_usd);
    assert_eq!(after.exit_value_usd, closed.exit_value_usd);
    assert_eq!(after.closed_at, closed.closed_at);
    let row = defi::store::signals::get(&db, signal).await.unwrap();
    assert_eq!(row.status, SignalStatus::Filled);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn void_resets_signal_so_it_can_be_recorded_again() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let signal = insert_signal(&db, "k-void").await;
    let p = fill(&db, &new_position(signal, 500.0, None)).await.unwrap();
    let voided = void(&db, p.id, Some("typo")).await.unwrap();
    assert_eq!(voided.status, PositionStatus::Voided);
    let row = defi::store::signals::get(&db, signal).await.unwrap();
    assert_eq!(row.status, SignalStatus::Acknowledged);

    let refilled = fill(&db, &new_position(signal, 600.0, Some(0.9)))
        .await
        .unwrap();
    assert_eq!(refilled.id, p.id);
    assert_eq!(refilled.status, PositionStatus::Open);
    assert_eq!(refilled.size_usd, 600.0);
    let row = defi::store::signals::get(&db, signal).await.unwrap();
    assert_eq!(row.status, SignalStatus::Filled);

    void(&db, refilled.id, None).await.unwrap();
    let err = void(&db, p.id, None).await.unwrap_err();
    assert!(matches!(err, Error::Conflict(_)));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn list_filters_and_orders_by_opened_at() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let paper_signal = insert_signal(&db, "k-list-paper").await;
    let paper = fill(&db, &new_position(paper_signal, 500.0, None))
        .await
        .unwrap();
    let mut live_signal = new_signal("k-list-live");
    live_signal.mode = Mode::Live;
    let live_signal = defi::store::signals::insert(&db, &live_signal)
        .await
        .unwrap()
        .unwrap();
    let live = fill(&db, &new_position(live_signal, 700.0, None))
        .await
        .unwrap();
    close(&db, live.id, 650.0).await.unwrap();
    sqlx::query("UPDATE positions SET opened_at = now() - interval '1 minute' WHERE id = $1")
        .bind(paper.id)
        .execute(db.pool())
        .await
        .unwrap();

    let all = list(&db, None, None).await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].id, live.id);
    let paper_only = list(&db, Some(Mode::Paper), None).await.unwrap();
    assert_eq!(paper_only.len(), 1);
    assert_eq!(paper_only[0].id, paper.id);
    let open_only = list(&db, None, Some(PositionStatus::Open)).await.unwrap();
    assert_eq!(open_only.len(), 1);
    assert_eq!(open_only[0].id, paper.id);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn nav_round_trips_and_latest_wins() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    assert!(latest_nav(&db).await.unwrap().is_none());
    let first = insert_nav(&db, 10_000.0, 4_000.0, None).await.unwrap();
    assert_eq!(first.total_usd, 10_000.0);
    assert_eq!(first.cash_usd, 4_000.0);
    insert_nav(&db, 11_000.0, 4_500.0, Some("month end"))
        .await
        .unwrap();
    let nav = latest_nav(&db).await.unwrap().unwrap();
    assert_eq!(nav.total_usd, 11_000.0);
    assert_eq!(nav.cash_usd, 4_500.0);
    assert_eq!(nav.note.as_deref(), Some("month end"));
}
