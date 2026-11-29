//! Position and NAV persistence. `positions` is the only record of holdings.

use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{FromRow, QueryBuilder};
use uuid::Uuid;

use crate::error::Error;
use crate::signals::Mode;
use crate::store::Db;

const COLUMNS: &str = "id, signal_id, strategy, subject_id, mode, opened_at, entry_ratio, \
     entry_price_usd, entry_liquidity_usd, size_usd, amount_base, amount_quote, status, \
     closed_at, exit_ratio, exit_price_usd, exit_value_usd, pnl_usd, fees_est_usd, \
     ratio_source, notes AS note";

/// Where a position's entry ratio came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RatioSource {
    Human,
    Snapshot,
}

impl RatioSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            RatioSource::Human => "human",
            RatioSource::Snapshot => "snapshot",
        }
    }
}

impl FromStr for RatioSource {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "human" => Ok(RatioSource::Human),
            "snapshot" => Ok(RatioSource::Snapshot),
            other => Err(Error::Config(format!(
                "ratio_source must be human or snapshot, got {other:?}"
            ))),
        }
    }
}

/// Lifecycle of a recorded position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PositionStatus {
    Open,
    Closed,
    Voided,
}

impl PositionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            PositionStatus::Open => "open",
            PositionStatus::Closed => "closed",
            PositionStatus::Voided => "voided",
        }
    }
}

impl FromStr for PositionStatus {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "open" => Ok(PositionStatus::Open),
            "closed" => Ok(PositionStatus::Closed),
            "voided" => Ok(PositionStatus::Voided),
            other => Err(Error::Config(format!(
                "position status must be open, closed, or voided, got {other:?}"
            ))),
        }
    }
}

/// Fields needed to record a fill; the signal supplies strategy, subject and mode.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NewPosition {
    pub signal_id: Uuid,
    pub size_usd: f64,
    pub entry_ratio: Option<f64>,
    pub entry_price_usd: Option<f64>,
    pub entry_liquidity_usd: Option<f64>,
    pub amount_base: Option<f64>,
    pub amount_quote: Option<f64>,
    pub ratio_source: RatioSource,
    pub note: Option<String>,
}

/// A recorded holding.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Position {
    pub id: Uuid,
    pub signal_id: Uuid,
    pub strategy: String,
    pub subject_id: String,
    pub mode: Mode,
    pub opened_at: DateTime<Utc>,
    pub entry_ratio: Option<f64>,
    pub entry_price_usd: Option<f64>,
    pub entry_liquidity_usd: Option<f64>,
    pub size_usd: f64,
    pub amount_base: Option<f64>,
    pub amount_quote: Option<f64>,
    pub status: PositionStatus,
    pub closed_at: Option<DateTime<Utc>>,
    pub exit_ratio: Option<f64>,
    pub exit_price_usd: Option<f64>,
    pub exit_value_usd: Option<f64>,
    pub pnl_usd: Option<f64>,
    pub fees_est_usd: Option<f64>,
    pub ratio_source: RatioSource,
    pub note: Option<String>,
}

/// A portfolio valuation snapshot.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Nav {
    pub taken_at: DateTime<Utc>,
    pub total_usd: f64,
    pub cash_usd: f64,
    pub note: Option<String>,
}

/// Raw `positions` row; enums arrive as text and are parsed into [`Position`].
#[derive(Debug, FromRow)]
struct PositionRow {
    id: Uuid,
    signal_id: Uuid,
    strategy: String,
    subject_id: String,
    mode: String,
    opened_at: DateTime<Utc>,
    entry_ratio: Option<f64>,
    entry_price_usd: Option<f64>,
    entry_liquidity_usd: Option<f64>,
    size_usd: f64,
    amount_base: Option<f64>,
    amount_quote: Option<f64>,
    status: String,
    closed_at: Option<DateTime<Utc>>,
    exit_ratio: Option<f64>,
    exit_price_usd: Option<f64>,
    exit_value_usd: Option<f64>,
    pnl_usd: Option<f64>,
    fees_est_usd: Option<f64>,
    ratio_source: String,
    note: Option<String>,
}

impl PositionRow {
    fn into_position(self) -> Result<Position, Error> {
        Ok(Position {
            id: self.id,
            signal_id: self.signal_id,
            strategy: self.strategy,
            subject_id: self.subject_id,
            mode: self.mode.parse()?,
            opened_at: self.opened_at,
            entry_ratio: self.entry_ratio,
            entry_price_usd: self.entry_price_usd,
            entry_liquidity_usd: self.entry_liquidity_usd,
            size_usd: self.size_usd,
            amount_base: self.amount_base,
            amount_quote: self.amount_quote,
            status: self.status.parse()?,
            closed_at: self.closed_at,
            exit_ratio: self.exit_ratio,
            exit_price_usd: self.exit_price_usd,
            exit_value_usd: self.exit_value_usd,
            pnl_usd: self.pnl_usd,
            fees_est_usd: self.fees_est_usd,
            ratio_source: self.ratio_source.parse()?,
            note: self.note,
        })
    }
}

#[derive(Debug, FromRow)]
struct NavRow {
    taken_at: DateTime<Utc>,
    total_usd: f64,
    cash_usd: f64,
    note: Option<String>,
}

impl NavRow {
    fn into_nav(self) -> Nav {
        Nav {
            taken_at: self.taken_at,
            total_usd: self.total_usd,
            cash_usd: self.cash_usd,
            note: self.note,
        }
    }
}

fn db_error(error: sqlx::Error) -> Error {
    match error {
        sqlx::Error::Database(error) if error.is_unique_violation() => {
            Error::Conflict(error.to_string())
        }
        error => Error::Database(error.to_string()),
    }
}

fn position_not_found(id: Uuid) -> Error {
    Error::NotFound {
        kind: "position",
        query: id.to_string(),
    }
}

fn signal_not_found(id: Uuid) -> Error {
    Error::NotFound {
        kind: "signal",
        query: id.to_string(),
    }
}

/// Fetch the position recorded for a signal, if any.
pub async fn get_by_signal(db: &Db, signal_id: Uuid) -> Result<Option<Position>, Error> {
    let row = sqlx::query_as::<_, PositionRow>(&format!(
        "SELECT {COLUMNS} FROM positions WHERE signal_id = $1"
    ))
    .bind(signal_id)
    .fetch_optional(db.pool())
    .await
    .map_err(db_error)?;
    row.map(PositionRow::into_position).transpose()
}

/// Record a fill for a signal, returning the existing row when it was already filled.
///
/// The row lock on the signal serialises concurrent fills, and the insert plus signal
/// status update commit together so a failed update cannot leave an orphan position.
pub async fn fill(db: &Db, input: &NewPosition) -> Result<Position, Error> {
    let mut tx = db.pool().begin().await.map_err(db_error)?;
    let signal = sqlx::query_as::<_, (String, String, String)>(
        "SELECT strategy, subject_id, mode FROM signals WHERE id = $1 FOR UPDATE",
    )
    .bind(input.signal_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?
    .ok_or_else(|| signal_not_found(input.signal_id))?;
    let (strategy, subject_id, mode) = signal;
    if mode != Mode::Paper.as_str() && mode != Mode::Live.as_str() {
        return Err(Error::Conflict(format!(
            "signal {} has mode {mode} and cannot be filled",
            input.signal_id
        )));
    }

    let inserted = sqlx::query_as::<_, PositionRow>(&format!(
        "INSERT INTO positions (id, signal_id, strategy, subject_id, mode, opened_at, \
         entry_ratio, entry_price_usd, entry_liquidity_usd, size_usd, amount_base, \
         amount_quote, ratio_source, status, notes) \
         VALUES ($1, $2, $3, $4, $5, now(), $6, $7, $8, $9, $10, $11, $12, 'open', $13) \
         ON CONFLICT (signal_id) WHERE signal_id IS NOT NULL DO NOTHING RETURNING {COLUMNS}"
    ))
    .bind(Uuid::new_v4())
    .bind(input.signal_id)
    .bind(&strategy)
    .bind(&subject_id)
    .bind(&mode)
    .bind(input.entry_ratio)
    .bind(input.entry_price_usd)
    .bind(input.entry_liquidity_usd)
    .bind(input.size_usd)
    .bind(input.amount_base)
    .bind(input.amount_quote)
    .bind(input.ratio_source.as_str())
    .bind(input.note.as_deref())
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?;

    let (row, recorded) = match inserted {
        Some(row) => (row, true),
        None => {
            let existing = sqlx::query_as::<_, PositionRow>(&format!(
                "SELECT {COLUMNS} FROM positions WHERE signal_id = $1 FOR UPDATE"
            ))
            .bind(input.signal_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?
            .ok_or_else(|| {
                Error::Conflict(format!(
                    "position for signal {} already exists under another id",
                    input.signal_id
                ))
            })?;
            if existing.status == PositionStatus::Voided.as_str() {
                // A void frees the signal for correction; revive the same row so the
                // one-position-per-signal index still holds.
                let revived = sqlx::query_as::<_, PositionRow>(&format!(
                    "UPDATE positions SET strategy = $2, subject_id = $3, mode = $4, \
                     opened_at = now(), entry_ratio = $5, entry_price_usd = $6, \
                     entry_liquidity_usd = $7, size_usd = $8, amount_base = $9, \
                     amount_quote = $10, ratio_source = $11, status = 'open', \
                     closed_at = NULL, exit_ratio = NULL, exit_price_usd = NULL, \
                     exit_value_usd = NULL, pnl_usd = NULL, fees_est_usd = NULL, \
                     notes = $12 WHERE id = $1 RETURNING {COLUMNS}"
                ))
                .bind(existing.id)
                .bind(&strategy)
                .bind(&subject_id)
                .bind(&mode)
                .bind(input.entry_ratio)
                .bind(input.entry_price_usd)
                .bind(input.entry_liquidity_usd)
                .bind(input.size_usd)
                .bind(input.amount_base)
                .bind(input.amount_quote)
                .bind(input.ratio_source.as_str())
                .bind(input.note.as_deref())
                .fetch_one(&mut *tx)
                .await
                .map_err(db_error)?;
                (revived, true)
            } else {
                (existing, false)
            }
        }
    };

    sqlx::query("UPDATE signals SET status = 'filled' WHERE id = $1")
        .bind(input.signal_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    if recorded {
        sqlx::query(
            "INSERT INTO position_events (position_id, at, kind, payload) \
             VALUES ($1, now(), 'filled', $2)",
        )
        .bind(row.id)
        .bind(json!({
            "signal_id": input.signal_id,
            "size_usd": input.size_usd,
            "entry_ratio": input.entry_ratio,
        }))
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    }
    let position = row.into_position()?;
    tx.commit().await.map_err(db_error)?;
    Ok(position)
}

/// Close an open position and realise PnL from the actual exit value.
pub async fn close(db: &Db, id: Uuid, exit_value_usd: f64) -> Result<Position, Error> {
    let mut tx = db.pool().begin().await.map_err(db_error)?;
    let status =
        sqlx::query_scalar::<_, String>("SELECT status FROM positions WHERE id = $1 FOR UPDATE")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error)?
            .ok_or_else(|| position_not_found(id))?;
    if status != PositionStatus::Open.as_str() {
        return Err(Error::Conflict(format!(
            "position {id} is {status} and cannot be closed"
        )));
    }
    let row = sqlx::query_as::<_, PositionRow>(&format!(
        "UPDATE positions SET status = 'closed', exit_value_usd = $2, \
         pnl_usd = $2 - size_usd, closed_at = now() WHERE id = $1 RETURNING {COLUMNS}"
    ))
    .bind(id)
    .bind(exit_value_usd)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_error)?;
    let position = row.into_position()?;
    tx.commit().await.map_err(db_error)?;
    Ok(position)
}

/// Void an open position and release its signal so the fill can be recorded again.
pub async fn void(db: &Db, id: Uuid, reason: Option<&str>) -> Result<Position, Error> {
    let mut tx = db.pool().begin().await.map_err(db_error)?;
    let row = sqlx::query_as::<_, (Option<Uuid>, String)>(
        "SELECT signal_id, status FROM positions WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(db_error)?
    .ok_or_else(|| position_not_found(id))?;
    let (signal_id, status) = row;
    if status != PositionStatus::Open.as_str() {
        return Err(Error::Conflict(format!(
            "position {id} is {status} and cannot be voided; only open positions can be voided"
        )));
    }
    let updated = sqlx::query_as::<_, PositionRow>(&format!(
        "UPDATE positions SET status = 'voided' WHERE id = $1 RETURNING {COLUMNS}"
    ))
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .map_err(db_error)?;
    if let Some(signal_id) = signal_id {
        sqlx::query(
            "UPDATE signals SET status = 'acknowledged' WHERE id = $1 AND status = 'filled'",
        )
        .bind(signal_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error)?;
    }
    sqlx::query(
        "INSERT INTO position_events (position_id, at, kind, payload) \
         VALUES ($1, now(), 'voided', $2)",
    )
    .bind(id)
    .bind(match reason {
        Some(reason) => json!({ "reason": reason }),
        None => json!({}),
    })
    .execute(&mut *tx)
    .await
    .map_err(db_error)?;
    let position = updated.into_position()?;
    tx.commit().await.map_err(db_error)?;
    Ok(position)
}

/// List positions newest first, filtering only on the filters that are set.
pub async fn list(
    db: &Db,
    mode: Option<Mode>,
    status: Option<PositionStatus>,
) -> Result<Vec<Position>, Error> {
    let mut query = QueryBuilder::new(format!("SELECT {COLUMNS} FROM positions"));
    let mut separator = " WHERE ";
    if let Some(mode) = mode {
        query
            .push(separator)
            .push("mode = ")
            .push_bind(mode.as_str());
        separator = " AND ";
    }
    if let Some(status) = status {
        query
            .push(separator)
            .push("status = ")
            .push_bind(status.as_str());
    }
    query.push(" ORDER BY opened_at DESC");
    let rows: Vec<PositionRow> = query
        .build_query_as()
        .fetch_all(db.pool())
        .await
        .map_err(db_error)?;
    rows.into_iter().map(PositionRow::into_position).collect()
}

/// Return the newest portfolio snapshot, or `None` when none has been recorded.
pub async fn latest_nav(db: &Db) -> Result<Option<Nav>, Error> {
    let row = sqlx::query_as::<_, NavRow>(
        "SELECT taken_at, total_usd, cash_usd, note FROM portfolio_snapshots \
         ORDER BY taken_at DESC, id DESC LIMIT 1",
    )
    .fetch_optional(db.pool())
    .await
    .map_err(db_error)?;
    Ok(row.map(NavRow::into_nav))
}

/// Record a portfolio snapshot and return it.
pub async fn insert_nav(
    db: &Db,
    total_usd: f64,
    cash_usd: f64,
    note: Option<&str>,
) -> Result<Nav, Error> {
    let row = sqlx::query_as::<_, NavRow>(
        "INSERT INTO portfolio_snapshots (taken_at, total_usd, cash_usd, note) \
         VALUES (now(), $1, $2, $3) RETURNING taken_at, total_usd, cash_usd, note",
    )
    .bind(total_usd)
    .bind(cash_usd)
    .bind(note)
    .fetch_one(db.pool())
    .await
    .map_err(db_error)?;
    Ok(row.into_nav())
}
