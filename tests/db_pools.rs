#![cfg(feature = "server")]

use chrono::{Duration, Utc};
use defi::store::pools::{insert, latest, recent, PoolSnapshot};
use defi::store::Db;

// Tests share one database; serialize them so truncation cannot race.
static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const POOL: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";

fn snapshot(taken_at: chrono::DateTime<Utc>, price_ratio: f64) -> PoolSnapshot {
    PoolSnapshot {
        pool_address: POOL.to_string(),
        base_token: None,
        quote_token: None,
        taken_at,
        block_number: Some(42),
        reserve0: "1000000000000000000".to_string(),
        reserve1: "400000000000000000000".to_string(),
        decimals0: 18,
        decimals1: 18,
        price_ratio,
        liquidity_usd: 300_000.0,
        volume_usd_24h: 90_000.0,
        fee_apr_pct: 24.1,
    }
}

async fn test_db() -> Db {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    sqlx::query("TRUNCATE pool_snapshots RESTART IDENTITY CASCADE")
        .execute(db.pool())
        .await
        .unwrap();
    db
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn snapshot_round_trips_and_latest_wins() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let now = Utc::now();
    let first = snapshot(now - Duration::minutes(10), 400.0);
    let second = snapshot(now, 401.0);
    insert(&db, &first).await.unwrap();
    insert(&db, &second).await.unwrap();

    let stored = latest(&db, POOL).await.unwrap().unwrap();
    assert_eq!(stored.pool_address, POOL);
    assert_eq!(stored.block_number, Some(42));
    assert_eq!(stored.reserve0, "1000000000000000000");
    assert_eq!(stored.decimals0, 18);
    assert!((stored.price_ratio - 401.0).abs() < 1e-9);
    assert!((stored.liquidity_usd - 300_000.0).abs() < 1e-9);
    assert!((stored.fee_apr_pct - 24.1).abs() < 1e-9);
    assert!(latest(&db, "0xmissing").await.unwrap().is_none());
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn recent_returns_newest_first() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let now = Utc::now();
    for (minutes, ratio) in [(30, 398.0), (20, 399.0), (10, 400.0)] {
        insert(&db, &snapshot(now - Duration::minutes(minutes), ratio))
            .await
            .unwrap();
    }

    let rows = recent(&db, POOL, 2).await.unwrap();
    assert_eq!(rows.len(), 2);
    assert!((rows[0].price_ratio - 400.0).abs() < 1e-9);
    assert!((rows[1].price_ratio - 399.0).abs() < 1e-9);
}
