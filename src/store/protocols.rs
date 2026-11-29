//! Protocol metadata and TVL/price snapshots for the rotation strategy.

use chrono::{DateTime, Utc};
use sqlx::FromRow;

use crate::error::Error;
use crate::store::Db;

const SNAPSHOT_COLUMNS: &str = "slug, taken_at, tvl_usd, mcap_usd, price_usd, tvl7_pct, \
     tvl30_pct, price7_pct, price30_pct, regime";

/// Static metadata for a protocol, keyed by its DeFiLlama slug.
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct ProtocolRecord {
    pub slug: String,
    pub name: Option<String>,
    pub gecko_id: Option<String>,
    pub category: Option<String>,
    pub chains: Vec<String>,
}

/// One TVL and price reading for a protocol.
#[derive(Debug, Clone, PartialEq, FromRow)]
pub struct ProtocolSnapshot {
    pub slug: String,
    pub taken_at: DateTime<Utc>,
    pub tvl_usd: f64,
    pub mcap_usd: Option<f64>,
    pub price_usd: f64,
    pub tvl7_pct: f64,
    pub tvl30_pct: f64,
    pub price7_pct: f64,
    pub price30_pct: f64,
    pub regime: String,
}

fn db_error(error: sqlx::Error) -> Error {
    Error::Database(error.to_string())
}

/// Insert a protocol or refresh its metadata.
pub async fn upsert(db: &Db, record: &ProtocolRecord) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO protocols (slug, name, gecko_id, category, chains, updated_at) \
         VALUES ($1, $2, $3, $4, $5, now()) \
         ON CONFLICT (slug) DO UPDATE SET name = $2, gecko_id = $3, category = $4, \
         chains = $5, updated_at = now()",
    )
    .bind(&record.slug)
    .bind(&record.name)
    .bind(&record.gecko_id)
    .bind(&record.category)
    .bind(&record.chains)
    .execute(db.pool())
    .await
    .map_err(db_error)?;
    Ok(())
}

/// Record one protocol reading; `inputs_hash` is left unset.
pub async fn insert_snapshot(db: &Db, snapshot: &ProtocolSnapshot) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO protocol_snapshots (slug, taken_at, tvl_usd, mcap_usd, price_usd, \
         tvl7_pct, tvl30_pct, price7_pct, price30_pct, regime) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(&snapshot.slug)
    .bind(snapshot.taken_at)
    .bind(snapshot.tvl_usd)
    .bind(snapshot.mcap_usd)
    .bind(snapshot.price_usd)
    .bind(snapshot.tvl7_pct)
    .bind(snapshot.tvl30_pct)
    .bind(snapshot.price7_pct)
    .bind(snapshot.price30_pct)
    .bind(&snapshot.regime)
    .execute(db.pool())
    .await
    .map_err(db_error)?;
    Ok(())
}

/// Newest snapshot for a protocol, if any.
pub async fn latest_snapshot(db: &Db, slug: &str) -> Result<Option<ProtocolSnapshot>, Error> {
    sqlx::query_as::<_, ProtocolSnapshot>(&format!(
        "SELECT {SNAPSHOT_COLUMNS} FROM protocol_snapshots WHERE slug = $1 \
         ORDER BY taken_at DESC, id DESC LIMIT 1"
    ))
    .bind(slug)
    .fetch_optional(db.pool())
    .await
    .map_err(db_error)
}

/// Metadata for a protocol, if it has been upserted.
pub async fn get(db: &Db, slug: &str) -> Result<Option<ProtocolRecord>, Error> {
    sqlx::query_as::<_, ProtocolRecord>(
        "SELECT slug, name, gecko_id, category, chains FROM protocols WHERE slug = $1",
    )
    .bind(slug)
    .fetch_optional(db.pool())
    .await
    .map_err(db_error)
}
