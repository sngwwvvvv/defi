//! Pool snapshot persistence; the API and the LP collector share it.

use chrono::{DateTime, Utc};
use sqlx::FromRow;

use crate::error::Error;
use crate::store::Db;

const COLUMNS: &str = "pool_address, base_token, quote_token, taken_at, block_number, reserve0, \
     reserve1, decimals0, decimals1, price_ratio, liquidity_usd, volume_usd_24h, \
     fee_apr_proxy AS fee_apr_pct";

/// One on-chain reading of a pool.
#[derive(Debug, Clone, PartialEq, FromRow, serde::Serialize, serde::Deserialize)]
pub struct PoolSnapshot {
    pub pool_address: String,
    /// Base token address, lowercase display form.
    pub base_token: Option<String>,
    /// Quote token address, lowercase display form.
    pub quote_token: Option<String>,
    pub taken_at: DateTime<Utc>,
    pub block_number: Option<i64>,
    /// Base reserve, aligned to base/quote rather than the factory's token0.
    pub reserve0: String,
    /// Quote reserve.
    pub reserve1: String,
    /// Base token decimals.
    pub decimals0: i32,
    /// Quote token decimals.
    pub decimals1: i32,
    pub price_ratio: f64,
    pub liquidity_usd: f64,
    pub volume_usd_24h: f64,
    pub fee_apr_pct: f64,
}

fn db_error(error: sqlx::Error) -> Error {
    Error::Database(error.to_string())
}

/// Record one pool reading.
pub async fn insert(db: &Db, snapshot: &PoolSnapshot) -> Result<(), Error> {
    sqlx::query(
        "INSERT INTO pool_snapshots (pool_address, base_token, quote_token, taken_at, \
         block_number, reserve0, reserve1, decimals0, decimals1, price_ratio, liquidity_usd, \
         volume_usd_24h, fee_apr_proxy) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
    )
    .bind(&snapshot.pool_address)
    .bind(&snapshot.base_token)
    .bind(&snapshot.quote_token)
    .bind(snapshot.taken_at)
    .bind(snapshot.block_number)
    .bind(&snapshot.reserve0)
    .bind(&snapshot.reserve1)
    .bind(snapshot.decimals0)
    .bind(snapshot.decimals1)
    .bind(snapshot.price_ratio)
    .bind(snapshot.liquidity_usd)
    .bind(snapshot.volume_usd_24h)
    .bind(snapshot.fee_apr_pct)
    .execute(db.pool())
    .await
    .map_err(db_error)?;
    Ok(())
}

/// Newest snapshot for a pool, if any.
pub async fn latest(db: &Db, pool_address: &str) -> Result<Option<PoolSnapshot>, Error> {
    sqlx::query_as::<_, PoolSnapshot>(&format!(
        "SELECT {COLUMNS} FROM pool_snapshots WHERE pool_address = $1 \
         ORDER BY taken_at DESC, id DESC LIMIT 1"
    ))
    .bind(pool_address)
    .fetch_optional(db.pool())
    .await
    .map_err(db_error)
}

/// Newest `limit` snapshots for a pool, newest first.
pub async fn recent(db: &Db, pool_address: &str, limit: i64) -> Result<Vec<PoolSnapshot>, Error> {
    sqlx::query_as::<_, PoolSnapshot>(&format!(
        "SELECT {COLUMNS} FROM pool_snapshots WHERE pool_address = $1 \
         ORDER BY taken_at DESC, id DESC LIMIT $2"
    ))
    .bind(pool_address)
    .bind(limit)
    .fetch_all(db.pool())
    .await
    .map_err(db_error)
}
