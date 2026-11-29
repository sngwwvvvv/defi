//! Weekly TVL-momentum rotation: snapshot the universe, then emit ENTER/EXIT signals.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, TimeDelta, Utc};
use serde_json::json;

use crate::api::Defi;
use crate::error::Error;
use crate::jobs::regime;
use crate::providers::llama::sum_chain_tvl;
use crate::signals::rotation::{
    pct_change, plan, value_at, RotationHolding, RotationMarket, RotationThresholds,
};
use crate::signals::{Action, Mode, NewSignal, Strategy};
use crate::store::positions::{self, Position, PositionStatus};
use crate::store::protocols::{self, ProtocolRecord, ProtocolSnapshot};
use crate::store::signals;
use crate::store::Db;
use crate::types::TimeSeries;
use crate::universe::{self, Skipped};

/// Price history window: the 30d anchor needs a point at or before `last - 30d`,
/// so five days of slack keep vendor jitter from emptying the universe.
const PRICE_DAYS: u32 = 35;

/// One rotation run's counts; stored in `runs.stats` and printed by the cron CLI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunStats {
    pub universe: usize,
    pub observed: usize,
    pub entered: usize,
    pub exited: usize,
    pub holds: usize,
    pub no_data: usize,
    /// Whole-chain 30-day regime used for this run; false means ENTER was suppressed.
    pub risk_on: bool,
}

struct RunOutcome {
    stats: RunStats,
    errors: Vec<String>,
    skipped: Vec<Skipped>,
}

/// A protocol to observe: a universe entry or a held slug that fell out of it.
struct Source {
    slug: String,
    name: String,
    gecko_id: String,
    mcap_usd: Option<f64>,
    chain_tvl: TimeSeries,
    in_universe: bool,
}

/// Snapshot the universe and emit rotation signals.
///
/// `OFF` suppresses ENTER only: EXIT and NO_DATA still insert, across every
/// mode's positions, so a kill switch never hides an exit.
pub async fn run(
    defi: &Defi,
    db: &Db,
    thresholds: &RotationThresholds,
    mode: Mode,
    now: DateTime<Utc>,
) -> Result<RunStats, Error> {
    let run_id = signals::record_run_start(db, "rotation").await?;
    match collect_and_evaluate(defi, db, thresholds, mode, now).await {
        Ok(outcome) => {
            let stats = outcome.stats;
            signals::record_run_finish(
                db,
                run_id,
                "ok",
                None,
                json!({
                    "universe": stats.universe,
                    "observed": stats.observed,
                    "entered": stats.entered,
                    "exited": stats.exited,
                    "holds": stats.holds,
                    "no_data": stats.no_data,
                    "regime": regime_name(stats.risk_on),
                    "errors": outcome.errors,
                    "skipped": outcome.skipped,
                }),
            )
            .await?;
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

fn regime_name(risk_on: bool) -> &'static str {
    if risk_on {
        "RISK_ON"
    } else {
        "RISK_OFF"
    }
}

async fn collect_and_evaluate(
    defi: &Defi,
    db: &Db,
    thresholds: &RotationThresholds,
    mode: Mode,
    now: DateTime<Utc>,
) -> Result<RunOutcome, Error> {
    // Missing or short history is risk-off: never a default of risk-on.
    let risk_on = regime::risk_on(defi).await;
    let mut errors = Vec::new();
    let (universe, mut skipped) = match universe::rotation(defi, thresholds).await {
        Ok(found) => found,
        Err(error) => {
            errors.push(format!("universe: {error}"));
            (Vec::new(), Vec::new())
        }
    };

    // OFF has no mode of its own in positions; watching every open position keeps
    // exits alive while entries are suppressed.
    let mode_filter = if mode == Mode::Off { None } else { Some(mode) };
    let open = positions::list(db, mode_filter, Some(PositionStatus::Open)).await?;
    let held: Vec<&Position> = open
        .iter()
        .filter(|position| position.strategy == Strategy::Rotation.as_str())
        .collect();
    let holdings: Vec<RotationHolding> = held
        .iter()
        .map(|position| RotationHolding {
            slug: position.subject_id.clone(),
            entry_price_usd: position.entry_price_usd,
            opened_at: position.opened_at,
        })
        .collect();

    let mut sources: Vec<Source> = Vec::new();
    for entry in &universe {
        let record = ProtocolRecord {
            slug: entry.slug.clone(),
            name: Some(entry.name.clone()),
            gecko_id: Some(entry.gecko_id.clone()),
            category: entry.category.clone(),
            chains: entry.chains.clone(),
        };
        if let Err(error) = protocols::upsert(db, &record).await {
            errors.push(format!("store protocol {}: {error}", entry.slug));
        }
        match sum_chain_tvl(&entry.detail, &thresholds.chains) {
            Some(chain_tvl) => sources.push(Source {
                slug: entry.slug.clone(),
                name: entry.name.clone(),
                gecko_id: entry.gecko_id.clone(),
                mcap_usd: entry.mcap_usd,
                chain_tvl,
                in_universe: true,
            }),
            None => skipped.push(Skipped {
                slug: entry.slug.clone(),
                reason: "no configured chain TVL".to_string(),
            }),
        }
    }

    // A held protocol that left the universe still needs a reading for its exit rules.
    let mut seen: HashSet<&str> = universe.iter().map(|entry| entry.slug.as_str()).collect();
    for position in &held {
        if !seen.insert(position.subject_id.as_str()) {
            continue;
        }
        match held_source(defi, db, &position.subject_id, thresholds).await {
            Ok(source) => sources.push(source),
            Err(reason) => skipped.push(Skipped {
                slug: position.subject_id.clone(),
                reason: format!("held: {reason}"),
            }),
        }
    }

    let keys: Vec<String> = sources
        .iter()
        .map(|source| format!("coingecko:{}", source.gecko_id))
        .collect();
    let prices = if keys.is_empty() {
        HashMap::new()
    } else {
        match defi
            .price_history(
                &keys,
                now - TimeDelta::days(i64::from(PRICE_DAYS)),
                PRICE_DAYS,
            )
            .await
        {
            Ok(prices) => prices,
            Err(error) => {
                errors.push(format!("price history: {error}"));
                HashMap::new()
            }
        }
    };

    let regime_label = regime_name(risk_on);
    let mut markets = Vec::new();
    for source in &sources {
        let skip = |reason: &str| Skipped {
            slug: source.slug.clone(),
            reason: reason.to_string(),
        };
        let Some(series) = prices.get(&format!("coingecko:{}", source.gecko_id)) else {
            skipped.push(skip("no price series"));
            continue;
        };
        let Some(market) = build_market(source, series) else {
            skipped.push(skip("incomplete history"));
            continue;
        };
        let snapshot = ProtocolSnapshot {
            slug: market.slug.clone(),
            taken_at: now,
            tvl_usd: market.tvl_usd,
            mcap_usd: source.mcap_usd,
            price_usd: market.price_usd,
            tvl7_pct: market.tvl7_pct,
            tvl30_pct: market.tvl30_pct,
            price7_pct: market.price7_pct,
            price30_pct: market.price30_pct,
            regime: regime_label.to_string(),
        };
        if let Err(error) = protocols::insert_snapshot(db, &snapshot).await {
            errors.push(format!("store snapshot {}: {error}", market.slug));
        }
        markets.push(market);
    }

    let report = plan(&markets, &holdings, risk_on, thresholds, now);
    let mut stats = RunStats {
        universe: universe.len(),
        observed: markets.len(),
        holds: report.holds.len(),
        risk_on,
        ..RunStats::default()
    };

    let week = format!("{}-W{:02}", now.iso_week().year(), now.iso_week().week());
    let names: HashMap<&str, &str> = sources
        .iter()
        .map(|source| (source.slug.as_str(), source.name.as_str()))
        .collect();
    let rank_of = |slug: &str| {
        report
            .ranked
            .iter()
            .position(|scored| scored.slug == slug)
            .map(|index| index + 1)
    };
    let version = thresholds.version();
    let signal = |slug: &str,
                  action: Action,
                  score: Option<f64>,
                  facts: serde_json::Value,
                  invalidation: serde_json::Value| NewSignal {
        strategy: Strategy::Rotation,
        subject_type: "protocol".to_string(),
        subject_id: slug.to_string(),
        action,
        score,
        facts,
        invalidation,
        thresholds_version: version.clone(),
        code_version: env!("DEFI_GIT_SHA").to_string(),
        mode,
        expires_at: None,
        dedupe_key: format!("rotation|{slug}|{}|{week}", action.as_str()),
    };

    if mode != Mode::Off {
        for slug in &report.entries {
            let (Some(market), Some(rank)) = (
                markets.iter().find(|market| &market.slug == slug),
                rank_of(slug),
            ) else {
                continue;
            };
            let score = report.ranked.get(rank - 1).map(|scored| scored.score);
            let facts = json!({
                "protocol": names.get(slug.as_str()),
                "rank": rank,
                "universe_size": stats.universe,
                "regime": regime_label,
                "score": score,
                "tvl_usd": market.tvl_usd,
                "tvl7_pct": market.tvl7_pct,
                "tvl30_pct": market.tvl30_pct,
                "price_usd": market.price_usd,
                "price7_pct": market.price7_pct,
                "price30_pct": market.price30_pct,
                "data_age_days": (now - market.observed_at).num_seconds() as f64 / 86_400.0,
            });
            let invalidation = json!({
                "tvl7_pct_negative": true,
                "stop_loss_pct": thresholds.stop_loss_pct,
                "max_hold_days": thresholds.max_hold_days,
                "keep_rank": thresholds.keep_rank,
            });
            let entry = signal(slug, Action::Enter, score, facts, invalidation);
            if let Some(id) = signals::insert(db, &entry).await? {
                tracing::info!(signal = %id, protocol = slug, "signal created");
                stats.entered += 1;
            }
        }
    }

    for exit in &report.exits {
        let Some(position) = held
            .iter()
            .find(|position| position.subject_id == exit.slug)
        else {
            continue;
        };
        let market = markets.iter().find(|market| market.slug == exit.slug);
        let current = market.map(|market| market.price_usd);
        let pnl_pct = position
            .entry_price_usd
            .zip(current)
            .and_then(|(entry, current)| pct_change(current, entry));
        let facts = json!({
            "position_id": position.id,
            "protocol": names.get(exit.slug.as_str()),
            "reasons": exit.reasons,
            "rank": rank_of(&exit.slug),
            "entry_price_usd": position.entry_price_usd,
            "price_usd": current,
            "pnl_pct": pnl_pct,
            "opened_at": position.opened_at,
        });
        let invalidation = json!({
            "stop_loss_pct": thresholds.stop_loss_pct,
            "max_hold_days": thresholds.max_hold_days,
            "keep_rank": thresholds.keep_rank,
        });
        let notice = signal(&exit.slug, exit.action, None, facts, invalidation);
        match signals::insert(db, &notice).await {
            Ok(Some(id)) => {
                tracing::info!(
                    signal = %id,
                    protocol = exit.slug,
                    action = exit.action.as_str(),
                    "signal created"
                );
                match exit.action {
                    Action::Exit => stats.exited += 1,
                    Action::NoData => stats.no_data += 1,
                    _ => {}
                }
            }
            Ok(None) => {}
            Err(error) => {
                errors.push(format!("store signal {}: {error}", exit.slug));
                // An unrecorded exit must not look like a clean run.
                stats.no_data += 1;
            }
        }
    }

    Ok(RunOutcome {
        stats,
        errors,
        skipped,
    })
}

/// A held slug outside the universe, read fresh; the `Err` text is the audit reason.
async fn held_source(
    defi: &Defi,
    db: &Db,
    slug: &str,
    thresholds: &RotationThresholds,
) -> Result<Source, String> {
    let detail = defi.protocol(slug).await.map_err(|e| e.to_string())?;
    let chain_tvl = sum_chain_tvl(&detail, &thresholds.chains)
        .ok_or_else(|| "no configured chain TVL".to_string())?;
    let record = protocols::get(db, slug)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no stored protocol metadata".to_string())?;
    let gecko_id = record
        .gecko_id
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "no gecko id".to_string())?;
    Ok(Source {
        slug: slug.to_string(),
        name: record.name.unwrap_or_else(|| slug.to_string()),
        gecko_id,
        mcap_usd: detail.meta.mcap,
        chain_tvl,
        in_universe: false,
    })
}

/// `None` when any input is missing, so a gap never becomes a guessed zero.
fn build_market(source: &Source, prices: &TimeSeries) -> Option<RotationMarket> {
    let tvl = source.chain_tvl.last()?;
    let price = prices.last()?;
    let change = |series: &TimeSeries, last: &crate::types::Point, days: i64| {
        pct_change(
            last.value,
            value_at(series, last.ts - TimeDelta::days(days))?,
        )
    };
    Some(RotationMarket {
        slug: source.slug.clone(),
        in_universe: source.in_universe,
        tvl_usd: tvl.value,
        tvl7_pct: change(&source.chain_tvl, tvl, 7)?,
        tvl30_pct: change(&source.chain_tvl, tvl, 30)?,
        price_usd: price.value,
        price7_pct: change(prices, price, 7)?,
        price30_pct: change(prices, price, 30)?,
        observed_at: tvl.ts.min(price.ts),
    })
}
