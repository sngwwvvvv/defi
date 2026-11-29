//! Write endpoints: the human records fills, closes, voids, skips, and NAV.
//!
//! Every handler validates before touching the store, so a rejected request
//! never leaves a partial position or snapshot behind.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use uuid::Uuid;

use crate::error::Error;
use crate::server::{ApiError, AppState};
use crate::signals::{Action, Signal, SignalStatus, Strategy};
use crate::store::positions::{self, Nav, NewPosition, Position, RatioSource};
use crate::store::{pools, protocols, signals};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FillRequest {
    signal_id: String,
    size_usd: f64,
    entry_ratio: Option<f64>,
    entry_price_usd: Option<f64>,
    amount_base: Option<f64>,
    amount_quote: Option<f64>,
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloseRequest {
    exit_value_usd: f64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoidRequest {
    reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavRequest {
    total_usd: f64,
    cash_usd: f64,
    note: Option<String>,
}

fn json_rejection(rejection: JsonRejection) -> ApiError {
    Error::Usage(rejection.body_text()).into()
}

fn parse_id(kind: &str, raw: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(raw).map_err(|_| Error::Usage(format!("invalid {kind} id: {raw:?}")).into())
}

fn require_finite(name: &str, value: f64) -> Result<(), ApiError> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(Error::Usage(format!("{name} must be a finite number, got {value}")).into())
    }
}

fn require_positive(name: &str, value: f64) -> Result<(), ApiError> {
    require_finite(name, value)?;
    if value > 0.0 {
        Ok(())
    } else {
        Err(Error::Usage(format!("{name} must be greater than 0, got {value}")).into())
    }
}

fn require_non_negative(name: &str, value: f64) -> Result<(), ApiError> {
    require_finite(name, value)?;
    if value >= 0.0 {
        Ok(())
    } else {
        Err(Error::Usage(format!("{name} must not be negative, got {value}")).into())
    }
}

/// Record a human fill for a signal. A repeated fill returns the same position.
pub async fn fill(
    State(state): State<AppState>,
    payload: Result<Json<FillRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Position>), ApiError> {
    let Json(body) = payload.map_err(json_rejection)?;
    let signal_id = parse_id("signal", &body.signal_id)?;
    require_positive("size_usd", body.size_usd)?;
    for (name, value) in [
        ("entry_ratio", body.entry_ratio),
        ("entry_price_usd", body.entry_price_usd),
        ("amount_base", body.amount_base),
        ("amount_quote", body.amount_quote),
    ] {
        if let Some(value) = value {
            require_finite(name, value)?;
        }
    }

    let signal = signals::get(&state.db, signal_id).await?;
    if signal.mode != state.mode {
        return Err(Error::Conflict(format!(
            "signal {signal_id} is {} but the API is {}",
            signal.mode.as_str(),
            state.mode.as_str()
        ))
        .into());
    }
    // Only an open ENTER can become a position. A repeated fill of an already
    // filled signal stays idempotent and returns the row that exists.
    if signal.action != Action::Enter {
        return Err(Error::Conflict(format!(
            "signal {signal_id} is {} and cannot be filled; only ENTER signals can be filled",
            signal.action.as_str()
        ))
        .into());
    }
    if !matches!(
        signal.status,
        SignalStatus::Proposed | SignalStatus::Acknowledged
    ) {
        if signal.status == SignalStatus::Filled {
            if let Some(position) = positions::get_by_signal(&state.db, signal_id).await? {
                return Ok((StatusCode::CREATED, Json(position)));
            }
        }
        return Err(Error::Conflict(format!(
            "signal {signal_id} is {} and cannot be filled; only proposed or acknowledged signals can be filled",
            signal.status.as_str()
        ))
        .into());
    }

    let (entry_ratio, entry_price_usd, entry_liquidity_usd, ratio_source) = match signal.strategy {
        Strategy::Lp => {
            let snapshot = pools::latest(&state.db, &signal.subject_id).await?;
            let entry_liquidity_usd = snapshot.as_ref().map(|snapshot| snapshot.liquidity_usd);
            let (ratio, source) = match body.entry_ratio {
                Some(ratio) => (Some(ratio), RatioSource::Human),
                None => {
                    let snapshot = snapshot.ok_or_else(|| {
                        Error::Conflict(format!(
                            "no pool snapshot for {} to derive entry_ratio",
                            signal.subject_id
                        ))
                    })?;
                    (Some(snapshot.price_ratio), RatioSource::Snapshot)
                }
            };
            (ratio, body.entry_price_usd, entry_liquidity_usd, source)
        }
        Strategy::Rotation => {
            let snapshot = protocols::latest_snapshot(&state.db, &signal.subject_id)
                .await?
                .ok_or_else(|| {
                    Error::Conflict(format!(
                        "no protocol snapshot for {} to derive entry_price_usd",
                        signal.subject_id
                    ))
                })?;
            (
                body.entry_ratio,
                body.entry_price_usd.or(Some(snapshot.price_usd)),
                None,
                RatioSource::Snapshot,
            )
        }
    };

    let position = positions::fill(
        &state.db,
        &NewPosition {
            signal_id,
            size_usd: body.size_usd,
            entry_ratio,
            entry_price_usd,
            entry_liquidity_usd,
            amount_base: body.amount_base,
            amount_quote: body.amount_quote,
            ratio_source,
            note: body.note,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(position)))
}

/// Close an open position and realise its PnL from the actual exit value.
pub async fn close(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<CloseRequest>, JsonRejection>,
) -> Result<Json<Position>, ApiError> {
    let Json(body) = payload.map_err(json_rejection)?;
    let id = parse_id("position", &id)?;
    require_non_negative("exit_value_usd", body.exit_value_usd)?;
    Ok(Json(
        positions::close(&state.db, id, body.exit_value_usd).await?,
    ))
}

/// Void an open position so its signal can be filled again.
pub async fn void(
    State(state): State<AppState>,
    Path(id): Path<String>,
    payload: Result<Json<VoidRequest>, JsonRejection>,
) -> Result<Json<Position>, ApiError> {
    let Json(body) = payload.map_err(json_rejection)?;
    let id = parse_id("position", &id)?;
    Ok(Json(
        positions::void(&state.db, id, body.reason.as_deref()).await?,
    ))
}

/// Mark a signal as ignored, but never overwrite one that already ran.
pub async fn skip(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Signal>, ApiError> {
    let id = parse_id("signal", &id)?;
    let signal = signals::get(&state.db, id).await?;
    if !matches!(
        signal.status,
        SignalStatus::Proposed | SignalStatus::Acknowledged
    ) {
        return Err(Error::Conflict(format!(
            "signal {id} is {} and cannot be skipped; only proposed or acknowledged signals can be skipped",
            signal.status.as_str()
        ))
        .into());
    }
    signals::set_status(&state.db, id, SignalStatus::Ignored).await?;
    Ok(Json(signals::get(&state.db, id).await?))
}

/// Record a portfolio valuation snapshot.
pub async fn record_nav(
    State(state): State<AppState>,
    payload: Result<Json<NavRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Nav>), ApiError> {
    let Json(body) = payload.map_err(json_rejection)?;
    require_positive("total_usd", body.total_usd)?;
    require_non_negative("cash_usd", body.cash_usd)?;
    if body.cash_usd > body.total_usd {
        return Err(Error::Usage(format!(
            "cash_usd {} must not exceed total_usd {}",
            body.cash_usd, body.total_usd
        ))
        .into());
    }
    let nav = positions::insert_nav(
        &state.db,
        body.total_usd,
        body.cash_usd,
        body.note.as_deref(),
    )
    .await?;
    Ok((StatusCode::CREATED, Json(nav)))
}
