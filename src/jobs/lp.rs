//! LP candidate discovery from DexPaprika and exact PancakeSwap V2 snapshots.

use std::collections::HashSet;

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;

use crate::api::Defi;
use crate::error::Error;
use crate::providers::bsc_rpc;
use crate::providers::dexpaprika::{DexPool, PoolFilter};
use crate::signals::lp::{
    evaluate_entry, evaluate_position, fee_apr_pct, LpDecision, LpMarket, LpPositionState,
    LpThresholds,
};
use crate::signals::{Action as LpAction, Mode, NewSignal, Strategy};
use crate::store::pools::{self, PoolSnapshot};
use crate::store::positions::{self, Position, PositionStatus};
use crate::store::signals;
use crate::store::Db;
use crate::types::Address;

const PANCAKE_V2: &str = "pancakeswap_v2";
const MAX_CANDIDATES: usize = 10;
/// Briefing shows at most the top pools, matching the 3 concurrent LP limit.
const MAX_DAILY_ENTRIES: usize = 3;
/// Regime compares the latest whole-chain TVL with this many days earlier.
const REGIME_DAYS: i64 = 30;
/// Above this, `10^decimals` stops being a believable token scale.
const MAX_DECIMALS: u8 = 30;

/// Curated PancakeSwap V2 pools above the liquidity floor, best fee APR first.
pub async fn candidates(defi: &Defi, thresholds: &LpThresholds) -> Result<Vec<DexPool>, Error> {
    let curated: HashSet<Address> = defi
        .curated_tokens()
        .await?
        .into_iter()
        .map(|token| token.address)
        .collect();
    let pools = defi
        .dex_pools(
            &PoolFilter {
                dex: Some(PANCAKE_V2.to_string()),
                limit: 100,
            },
            false,
        )
        .await?;

    let mut ranked: Vec<(f64, DexPool)> = pools
        .into_iter()
        .filter(|pool| pool.dex == PANCAKE_V2)
        .filter(|pool| curated.contains(&pool.base) && curated.contains(&pool.quote))
        .filter(|pool| {
            pool.liquidity_usd
                .is_some_and(|liquidity| liquidity >= thresholds.min_liquidity_usd)
        })
        .filter_map(|pool| {
            let fee_apr = fee_apr_pct(pool.volume_usd_24h?, pool.liquidity_usd?)?;
            Some((fee_apr, pool))
        })
        .collect();
    ranked.sort_by(|left, right| right.0.total_cmp(&left.0));
    ranked.truncate(MAX_CANDIDATES);
    Ok(ranked.into_iter().map(|(_, pool)| pool).collect())
}

/// Read one pool on-chain. `None` means "not a usable V2 pair", never a guess.
///
/// Snapshot fields 0/1 are the pool's base/quote order, not the factory's
/// token0/token1 order; addresses are compared to align the reserves.
pub async fn snapshot_pool(
    defi: &Defi,
    pool: &DexPool,
    now: DateTime<Utc>,
) -> Result<Option<PoolSnapshot>, Error> {
    let (http, rpcs) = defi.bsc_rpc();
    let factory = Address::parse(bsc_rpc::PANCAKE_V2_FACTORY)?;
    let pair = bsc_rpc::get_pair(http, rpcs, &factory, &pool.base, &pool.quote).await?;
    // The reserves below belong to `pair`; storing them under a different
    // caller-supplied address would attach them to someone else's pool.
    if pair.is_zero() || pair != pool.pool_address {
        return Ok(None);
    }

    let (reserve0, reserve1) = bsc_rpc::get_reserves(http, rpcs, &pair).await?;
    let base_decimals = bsc_rpc::get_decimals(http, rpcs, &pool.base).await?;
    let quote_decimals = bsc_rpc::get_decimals(http, rpcs, &pool.quote).await?;
    if base_decimals > MAX_DECIMALS || quote_decimals > MAX_DECIMALS {
        return Ok(None);
    }

    let (reserve_base, reserve_quote) = if pool.base.as_bytes() < pool.quote.as_bytes() {
        (reserve0, reserve1)
    } else {
        (reserve1, reserve0)
    };
    if reserve_base == 0 || reserve_quote == 0 {
        return Ok(None);
    }
    let base_amount = reserve_base as f64 / 10f64.powi(i32::from(base_decimals));
    let quote_amount = reserve_quote as f64 / 10f64.powi(i32::from(quote_decimals));
    let price_ratio = quote_amount / base_amount;
    if !price_ratio.is_finite() || price_ratio <= 0.0 {
        return Ok(None);
    }

    let (Some(liquidity_usd), Some(volume_usd_24h)) = (pool.liquidity_usd, pool.volume_usd_24h)
    else {
        return Ok(None);
    };
    let Some(fee_apr) = fee_apr_pct(volume_usd_24h, liquidity_usd) else {
        return Ok(None);
    };

    Ok(Some(PoolSnapshot {
        pool_address: pool.pool_address.to_string(),
        taken_at: now,
        block_number: None,
        reserve0: reserve_base.to_string(),
        reserve1: reserve_quote.to_string(),
        decimals0: i32::from(base_decimals),
        decimals1: i32::from(quote_decimals),
        price_ratio,
        liquidity_usd,
        volume_usd_24h,
        fee_apr_pct: fee_apr,
    }))
}

/// One LP job run's counts; stored in `runs.stats` and printed by the cron CLI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunStats {
    pub candidates: usize,
    pub snapshots: usize,
    pub entered: usize,
    pub exited: usize,
    pub no_data: usize,
}

impl RunStats {
    pub fn to_json(&self) -> serde_json::Value {
        json!({
            "candidates": self.candidates,
            "snapshots": self.snapshots,
            "entered": self.entered,
            "exited": self.exited,
            "no_data": self.no_data,
        })
    }
}

/// Collect snapshots, evaluate entry rules, and emit signals for open positions.
///
/// `OFF` suppresses ENTER only: EXIT, NO_DATA, and REVIEW still run, across every
/// mode's positions, so a kill switch never hides an exit.
pub async fn run(
    defi: &Defi,
    db: &Db,
    thresholds: &LpThresholds,
    mode: Mode,
    now: DateTime<Utc>,
) -> Result<RunStats, Error> {
    let run_id = signals::record_run_start(db, "lp").await?;
    match collect_and_evaluate(defi, db, thresholds, mode, now).await {
        Ok(stats) => {
            signals::record_run_finish(db, run_id, "ok", None, stats.to_json()).await?;
            Ok(stats)
        }
        Err(error) => {
            // Keep the original failure even when the bookkeeping call fails.
            let _ = signals::record_run_finish(
                db,
                run_id,
                "error",
                Some(&error.to_string()),
                json!({}),
            )
            .await;
            Err(error)
        }
    }
}

async fn collect_and_evaluate(
    defi: &Defi,
    db: &Db,
    thresholds: &LpThresholds,
    mode: Mode,
    now: DateTime<Utc>,
) -> Result<RunStats, Error> {
    // Missing or short history is risk-off: never a default of risk-on.
    let risk_on = regime_risk_on(defi).await;

    let candidates = candidates(defi, thresholds).await?;
    let mut stats = RunStats {
        candidates: candidates.len(),
        ..RunStats::default()
    };

    let mut markets = Vec::new();
    for pool in &candidates {
        let Some(snapshot) = snapshot_pool(defi, pool, now).await? else {
            continue;
        };
        pools::insert(db, &snapshot).await?;
        stats.snapshots += 1;
        markets.push(market_from(&snapshot));
    }

    let date = now.format("%Y-%m-%d").to_string();
    if mode != Mode::Off {
        let mut selected = 0usize;
        for market in &markets {
            let decision = evaluate_entry(market, risk_on, thresholds, now);
            if decision.action != LpAction::Enter || selected == MAX_DAILY_ENTRIES {
                continue;
            }
            selected += 1;
            let signal = entry_signal(market, &decision, risk_on, thresholds, mode, &date, now);
            if let Some(id) = signals::insert(db, &signal).await? {
                tracing::info!(
                    signal = %id,
                    pool = market.pool_address,
                    action = decision.action.as_str(),
                    "signal created"
                );
                stats.entered += 1;
            }
        }
    }

    // OFF has no mode of its own in positions; watching every open position keeps
    // exits alive while entries are suppressed.
    let mode_filter = if mode == Mode::Off { None } else { Some(mode) };
    let open = positions::list(db, mode_filter, Some(PositionStatus::Open)).await?;
    for position in open
        .iter()
        .filter(|position| position.strategy == Strategy::Lp.as_str())
    {
        let Some(latest) = pools::latest(db, &position.subject_id).await? else {
            // No numbers to evaluate with, and inventing them is forbidden.
            tracing::warn!(
                pool = position.subject_id,
                "open LP position has no pool snapshot"
            );
            continue;
        };
        let state = position_state(db, position, thresholds).await?;
        let market = market_from(&latest);
        let decision = evaluate_position(&state, &market, thresholds, now);
        if !matches!(
            decision.action,
            LpAction::Exit | LpAction::NoData | LpAction::Review
        ) {
            continue;
        }
        let signal = position_signal(
            position, &market, &state, &decision, thresholds, mode, &date, now,
        );
        if let Some(id) = signals::insert(db, &signal).await? {
            tracing::info!(
                signal = %id,
                pool = market.pool_address,
                action = decision.action.as_str(),
                "signal created"
            );
            match decision.action {
                LpAction::Exit => stats.exited += 1,
                LpAction::NoData => stats.no_data += 1,
                _ => {}
            }
        }
    }

    Ok(stats)
}

/// Whole-chain TVL 30 days ago versus now. Any missing data is risk-off.
async fn regime_risk_on(defi: &Defi) -> bool {
    let Ok(series) = defi.chain_tvl(None).await else {
        return false;
    };
    let Some(last) = series.last() else {
        return false;
    };
    let cutoff = last.ts - TimeDelta::days(REGIME_DAYS);
    match series
        .points()
        .iter()
        .rev()
        .find(|point| point.ts <= cutoff)
    {
        Some(base) => last.value.is_finite() && base.value.is_finite() && last.value > base.value,
        None => false,
    }
}

fn market_from(snapshot: &PoolSnapshot) -> LpMarket {
    LpMarket {
        pool_address: snapshot.pool_address.clone(),
        price_ratio: snapshot.price_ratio,
        liquidity_usd: snapshot.liquidity_usd,
        volume_usd_24h: snapshot.volume_usd_24h,
        observed_at: snapshot.taken_at,
    }
}

async fn position_state(
    db: &Db,
    position: &Position,
    thresholds: &LpThresholds,
) -> Result<LpPositionState, Error> {
    let entry_ratio = position.entry_ratio.ok_or_else(|| {
        Error::Conflict(format!(
            "position {} has no entry ratio; undo the fill or record it",
            position.id
        ))
    })?;
    let rows = pools::recent(db, &position.subject_id, 2).await?;
    let low_fee_streak = if rows.len() == 2
        && rows
            .iter()
            .all(|row| row.fee_apr_pct < thresholds.exit_fee_apr_pct)
    {
        2
    } else {
        0
    };
    Ok(LpPositionState {
        entry_ratio,
        entry_liquidity_usd: position.entry_liquidity_usd,
        opened_at: position.opened_at,
        low_fee_streak,
    })
}

fn invalidation(thresholds: &LpThresholds) -> serde_json::Value {
    json!({
        "max_ratio_deviation_pct": thresholds.max_ratio_deviation_pct,
        "exit_fee_apr_pct": thresholds.exit_fee_apr_pct,
        "max_liquidity_drop_pct": thresholds.max_liquidity_drop_pct,
        "max_data_age_secs": thresholds.max_data_age_secs,
        "review_after_days": thresholds.review_after_days,
    })
}

#[allow(clippy::too_many_arguments)]
fn entry_signal(
    market: &LpMarket,
    decision: &LpDecision,
    risk_on: bool,
    thresholds: &LpThresholds,
    mode: Mode,
    date: &str,
    now: DateTime<Utc>,
) -> NewSignal {
    let version = thresholds.version();
    NewSignal {
        strategy: Strategy::Lp,
        subject_type: "pool".to_string(),
        subject_id: market.pool_address.clone(),
        action: decision.action,
        score: decision.fee_apr_pct,
        facts: json!({
            "pool_address": market.pool_address,
            "regime": if risk_on { "RISK_ON" } else { "RISK_OFF" },
            "reasons": decision.reasons,
            "fee_apr_pct": decision.fee_apr_pct,
            "price_ratio": market.price_ratio,
            "stress_il_pct": decision.stress_il_pct,
            "liquidity_usd": market.liquidity_usd,
            "volume_usd_24h": market.volume_usd_24h,
            "data_age_secs": (now - market.observed_at).num_seconds(),
        }),
        invalidation: invalidation(thresholds),
        thresholds_version: version.clone(),
        code_version: env!("DEFI_GIT_SHA").to_string(),
        mode,
        expires_at: None,
        dedupe_key: format!(
            "lp|{}|{}|{}|{}",
            market.pool_address,
            decision.action.as_str(),
            date,
            version
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn position_signal(
    position: &Position,
    market: &LpMarket,
    state: &LpPositionState,
    decision: &LpDecision,
    thresholds: &LpThresholds,
    mode: Mode,
    date: &str,
    now: DateTime<Utc>,
) -> NewSignal {
    NewSignal {
        strategy: Strategy::Lp,
        subject_type: "pool".to_string(),
        subject_id: market.pool_address.clone(),
        action: decision.action,
        score: decision.fee_apr_pct,
        facts: json!({
            "position_id": position.id,
            "pool_address": market.pool_address,
            "reasons": decision.reasons,
            "fee_apr_pct": decision.fee_apr_pct,
            "price_ratio": market.price_ratio,
            "entry_ratio": state.entry_ratio,
            "ratio_dev_pct": decision.ratio_dev_pct,
            "il_pct": decision.il_pct,
            "liquidity_usd": market.liquidity_usd,
            "entry_liquidity_usd": state.entry_liquidity_usd,
            "low_fee_streak": state.low_fee_streak,
            "data_age_secs": (now - market.observed_at).num_seconds(),
            "opened_at": state.opened_at,
        }),
        invalidation: invalidation(thresholds),
        thresholds_version: thresholds.version(),
        code_version: env!("DEFI_GIT_SHA").to_string(),
        mode,
        expires_at: None,
        dedupe_key: format!(
            "lp|{}|{}|{}",
            market.pool_address,
            decision.action.as_str(),
            date
        ),
    }
}
