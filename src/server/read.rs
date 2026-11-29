//! Read-only advisory endpoints. Handlers never call vendors; they only read the store.

use std::str::FromStr;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

use crate::error::Error;
use crate::server::{ApiError, AppState};
use crate::signals::{Mode, Signal, SignalStatus, Strategy};
use crate::store::pools::{self, PoolSnapshot};
use crate::store::positions::{self, Nav, Position, PositionStatus};
use crate::store::signals;

const DEFAULT_LIMIT: i64 = 50;
const MAX_LIMIT: i64 = 200;

const NAV_STALE: Duration = Duration::days(7);
const NAV_STALE_ALERT: &str = "nav older than 7 days";

#[derive(Deserialize)]
pub struct SignalsQuery {
    strategy: Option<String>,
    status: Option<String>,
    limit: Option<String>,
}

#[derive(Deserialize)]
pub struct PositionsQuery {
    mode: Option<String>,
    status: Option<String>,
}

fn parse_enum<T>(value: Option<String>) -> Result<Option<T>, ApiError>
where
    T: FromStr<Err = Error>,
{
    value
        .map(|raw| raw.parse::<T>().map_err(ApiError::from))
        .transpose()
}

fn parse_limit(value: Option<String>) -> Result<i64, ApiError> {
    match value {
        None => Ok(DEFAULT_LIMIT),
        Some(raw) => {
            let limit = raw.parse::<i64>().map_err(|_| {
                ApiError(Error::Usage(format!(
                    "limit must be an integer, got {raw:?}"
                )))
            })?;
            Ok(limit.clamp(1, MAX_LIMIT))
        }
    }
}

pub async fn list_signals(
    State(state): State<AppState>,
    Query(query): Query<SignalsQuery>,
) -> Result<Json<Vec<Signal>>, ApiError> {
    let strategy: Option<Strategy> = parse_enum(query.strategy)?;
    let status: Option<SignalStatus> = parse_enum(query.status)?;
    let limit = parse_limit(query.limit)?;
    let rows = signals::list(&state.db, strategy, status, limit).await?;
    Ok(Json(rows))
}

pub async fn signal_detail(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Signal>, ApiError> {
    let id =
        Uuid::parse_str(&id).map_err(|_| Error::Usage(format!("invalid signal id: {id:?}")))?;
    Ok(Json(signals::get(&state.db, id).await?))
}

pub async fn list_positions(
    State(state): State<AppState>,
    Query(query): Query<PositionsQuery>,
) -> Result<Json<Vec<Position>>, ApiError> {
    let mode: Option<Mode> = parse_enum(query.mode)?;
    let status: Option<PositionStatus> = parse_enum(query.status)?;
    let rows = positions::list(&state.db, mode, status).await?;
    Ok(Json(rows))
}

pub async fn nav(State(state): State<AppState>) -> Result<Json<Nav>, ApiError> {
    let nav = positions::latest_nav(&state.db)
        .await?
        .ok_or_else(|| Error::NotFound {
            kind: "nav",
            query: "latest".to_string(),
        })?;
    Ok(Json(nav))
}

pub async fn pool_snapshot(
    State(state): State<AppState>,
    Path(address): Path<String>,
) -> Result<Json<PoolSnapshot>, ApiError> {
    let snapshot = pools::latest(&state.db, &address)
        .await?
        .ok_or(Error::NotFound {
            kind: "pool snapshot",
            query: address,
        })?;
    Ok(Json(snapshot))
}

#[derive(serde::Serialize)]
pub struct Brief {
    generated_at: DateTime<Utc>,
    mode: &'static str,
    nav_age_secs: Option<i64>,
    regime: Option<Value>,
    rotation: Option<Value>,
    lp: LpBrief,
    alerts: Vec<String>,
}

#[derive(serde::Serialize)]
pub struct LpBrief {
    action: &'static str,
    positions: Vec<Position>,
}

pub async fn brief(State(state): State<AppState>) -> Result<Json<Brief>, ApiError> {
    let now = Utc::now();
    let nav_age_secs = positions::latest_nav(&state.db)
        .await?
        .map(|nav| (now - nav.taken_at).num_seconds());

    let mut alerts = Vec::new();
    if nav_age_secs.is_none_or(|age| age > NAV_STALE.num_seconds()) {
        alerts.push(NAV_STALE_ALERT.to_string());
    }

    let positions = positions::list(&state.db, None, Some(PositionStatus::Open)).await?;
    Ok(Json(Brief {
        generated_at: now,
        mode: state.mode.as_str(),
        nav_age_secs,
        regime: None,
        rotation: None,
        lp: LpBrief {
            action: "HOLD",
            positions,
        },
        alerts,
    }))
}
