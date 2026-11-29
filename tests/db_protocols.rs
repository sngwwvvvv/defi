#![cfg(feature = "server")]

use chrono::{Duration, Utc};
use defi::store::protocols::{self, ProtocolRecord, ProtocolSnapshot};
use defi::store::Db;

// Tests share one database; serialize them so truncation cannot race.
static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn record(slug: &str, name: Option<&str>) -> ProtocolRecord {
    ProtocolRecord {
        slug: slug.to_string(),
        name: name.map(str::to_string),
        gecko_id: Some("aave".to_string()),
        category: Some("Lending".to_string()),
        chains: vec!["Ethereum".to_string(), "Base".to_string()],
    }
}

fn snapshot(slug: &str, minutes_ago: i64, price_usd: f64) -> ProtocolSnapshot {
    ProtocolSnapshot {
        slug: slug.to_string(),
        taken_at: Utc::now() - Duration::minutes(minutes_ago),
        tvl_usd: 1_000_000.0,
        mcap_usd: Some(500_000.0),
        price_usd,
        tvl7_pct: 1.5,
        tvl30_pct: -2.0,
        price7_pct: 3.0,
        price30_pct: 4.5,
        regime: "RISK_ON".to_string(),
    }
}

async fn test_db() -> Db {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    sqlx::query("TRUNCATE protocols, protocol_snapshots RESTART IDENTITY CASCADE")
        .execute(db.pool())
        .await
        .unwrap();
    db
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn upsert_refreshes_metadata_and_latest_snapshot_wins() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let mut record = record("aave", Some("aave"));
    protocols::upsert(&db, &record).await.unwrap();
    record.name = Some("Aave v3".to_string());
    protocols::upsert(&db, &record).await.unwrap();
    let stored = protocols::get(&db, "aave").await.unwrap().unwrap();
    assert_eq!(stored.name.as_deref(), Some("Aave v3"));
    assert_eq!(stored.chains, vec!["Ethereum", "Base"]);
    assert!(protocols::get(&db, "missing").await.unwrap().is_none());

    protocols::insert_snapshot(&db, &snapshot("aave", 10, 10.0))
        .await
        .unwrap();
    protocols::insert_snapshot(&db, &snapshot("aave", 0, 11.0))
        .await
        .unwrap();
    let latest = protocols::latest_snapshot(&db, "aave")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.price_usd, 11.0);
    assert_eq!(latest.regime, "RISK_ON");
    assert!(protocols::latest_snapshot(&db, "missing")
        .await
        .unwrap()
        .is_none());
}
