#![cfg(feature = "server")]

#[tokio::test]
#[ignore = "needs DATABASE_URL; run docker compose -f docker-compose.test.yml up -d"]
async fn migrations_create_the_advisory_tables() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = defi::store::Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    for table in [
        "protocols",
        "protocol_snapshots",
        "pool_snapshots",
        "signals",
        "positions",
        "position_events",
        "portfolio_snapshots",
        "runs",
    ] {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM information_schema.tables \
             WHERE table_schema='public' AND table_name=$1)",
        )
        .bind(table)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert!(exists, "missing table {table}");
    }
}
