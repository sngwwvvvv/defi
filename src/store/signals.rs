//! Signal persistence: dedupe on insert, status and delivery state, run bookkeeping.

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{FromRow, QueryBuilder};
use uuid::Uuid;

use crate::error::Error;
use crate::signals::{NewSignal, Signal, SignalStatus, Strategy};
use crate::store::Db;

const COLUMNS: &str = "id, strategy, subject_type, subject_id, action, score, facts, \
     invalidation, thresholds_version, code_version, mode, created_at, expires_at, status, \
     delivered_at, delivery, dedupe_key";

/// Raw `signals` row; enums arrive as text and are parsed into [`Signal`].
#[derive(Debug, FromRow)]
struct SignalRow {
    id: Uuid,
    strategy: String,
    subject_type: String,
    subject_id: String,
    action: String,
    score: Option<f64>,
    facts: Value,
    invalidation: Value,
    thresholds_version: String,
    code_version: String,
    mode: String,
    created_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
    status: String,
    delivered_at: Option<DateTime<Utc>>,
    delivery: Option<String>,
    dedupe_key: String,
}

impl SignalRow {
    fn into_signal(self) -> Result<Signal, Error> {
        Ok(Signal {
            id: self.id,
            strategy: self.strategy.parse()?,
            subject_type: self.subject_type,
            subject_id: self.subject_id,
            action: self.action.parse()?,
            score: self.score,
            facts: self.facts,
            invalidation: self.invalidation,
            thresholds_version: self.thresholds_version,
            code_version: self.code_version,
            mode: self.mode.parse()?,
            created_at: self.created_at,
            expires_at: self.expires_at,
            status: self.status.parse()?,
            delivered_at: self.delivered_at,
            delivery: self.delivery,
            dedupe_key: self.dedupe_key,
        })
    }
}

fn db_error(error: sqlx::Error) -> Error {
    Error::Database(error.to_string())
}

fn signal_not_found(id: Uuid) -> Error {
    Error::NotFound {
        kind: "signal",
        query: id.to_string(),
    }
}

/// Insert a signal, or return `None` when its `dedupe_key` was already stored.
pub async fn insert(db: &Db, signal: &NewSignal) -> Result<Option<Uuid>, Error> {
    let id = Uuid::new_v4();
    sqlx::query_scalar::<_, Uuid>(
        "INSERT INTO signals (id, strategy, subject_type, subject_id, action, score, facts, \
         invalidation, thresholds_version, code_version, mode, created_at, expires_at, status, \
         dedupe_key) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now(), $12, \
         'proposed', $13) ON CONFLICT (dedupe_key) DO NOTHING RETURNING id",
    )
    .bind(id)
    .bind(signal.strategy.as_str())
    .bind(&signal.subject_type)
    .bind(&signal.subject_id)
    .bind(signal.action.as_str())
    .bind(signal.score)
    .bind(signal.facts.clone())
    .bind(signal.invalidation.clone())
    .bind(&signal.thresholds_version)
    .bind(&signal.code_version)
    .bind(signal.mode.as_str())
    .bind(signal.expires_at)
    .bind(&signal.dedupe_key)
    .fetch_optional(db.pool())
    .await
    .map_err(db_error)
}

/// Fetch one signal by id.
pub async fn get(db: &Db, id: Uuid) -> Result<Signal, Error> {
    let row =
        sqlx::query_as::<_, SignalRow>(&format!("SELECT {COLUMNS} FROM signals WHERE id = $1"))
            .bind(id)
            .fetch_optional(db.pool())
            .await
            .map_err(db_error)?
            .ok_or_else(|| signal_not_found(id))?;
    row.into_signal()
}

/// List signals newest first, filtering only on the filters that are set.
pub async fn list(
    db: &Db,
    strategy: Option<Strategy>,
    status: Option<SignalStatus>,
    limit: i64,
) -> Result<Vec<Signal>, Error> {
    let mut query = QueryBuilder::new(format!("SELECT {COLUMNS} FROM signals"));
    let mut separator = " WHERE ";
    if let Some(strategy) = strategy {
        query
            .push(separator)
            .push("strategy = ")
            .push_bind(strategy.as_str());
        separator = " AND ";
    }
    if let Some(status) = status {
        query
            .push(separator)
            .push("status = ")
            .push_bind(status.as_str());
    }
    query
        .push(" ORDER BY created_at DESC LIMIT ")
        .push_bind(limit);
    let rows: Vec<SignalRow> = query
        .build_query_as()
        .fetch_all(db.pool())
        .await
        .map_err(db_error)?;
    rows.into_iter().map(SignalRow::into_signal).collect()
}

/// Update a signal's lifecycle status.
pub async fn set_status(db: &Db, id: Uuid, status: SignalStatus) -> Result<(), Error> {
    let result = sqlx::query("UPDATE signals SET status = $2 WHERE id = $1")
        .bind(id)
        .bind(status.as_str())
        .execute(db.pool())
        .await
        .map_err(db_error)?;
    if result.rows_affected() == 0 {
        return Err(signal_not_found(id));
    }
    Ok(())
}

/// Record that a signal was delivered through `hermes` or `fallback`.
pub async fn mark_delivered(db: &Db, id: Uuid, delivery: &str) -> Result<(), Error> {
    let result =
        sqlx::query("UPDATE signals SET delivered_at = now(), delivery = $2 WHERE id = $1")
            .bind(id)
            .bind(delivery)
            .execute(db.pool())
            .await
            .map_err(db_error)?;
    if result.rows_affected() == 0 {
        return Err(signal_not_found(id));
    }
    Ok(())
}

/// Start a job run and return its id.
pub async fn record_run_start(db: &Db, job: &str) -> Result<i64, Error> {
    sqlx::query_scalar::<_, i64>(
        "INSERT INTO runs (job, started_at, status) VALUES ($1, now(), 'running') RETURNING id",
    )
    .bind(job)
    .fetch_one(db.pool())
    .await
    .map_err(db_error)
}

/// Close a job run with its outcome and stats.
pub async fn record_run_finish(
    db: &Db,
    id: i64,
    status: &str,
    error: Option<&str>,
    stats: Value,
) -> Result<(), Error> {
    let result = sqlx::query(
        "UPDATE runs SET finished_at = now(), status = $2, error = $3, stats = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(status)
    .bind(error)
    .bind(stats)
    .execute(db.pool())
    .await
    .map_err(db_error)?;
    if result.rows_affected() == 0 {
        return Err(Error::NotFound {
            kind: "run",
            query: id.to_string(),
        });
    }
    Ok(())
}
