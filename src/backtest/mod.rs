//! Rotation strategy backtest: types and the pure simulation.

mod simulate;

use std::fmt;

use chrono::{DateTime, Duration, Utc};

use crate::api::Defi;
use crate::error::Error;
use crate::providers::llama::sum_chain_tvl;
use crate::signals::rotation::{value_at, RotationThresholds};
use crate::types::TimeSeries;
use crate::universe;

use simulate::MAX_HOLDOUT_DRAWDOWN_PCT;

pub use simulate::{rebalance_cost, simulate, window};

/// Daily TVL and price history of one protocol.
#[derive(Debug, Clone)]
pub struct ProtocolSeries {
    pub slug: String,
    pub tvl: TimeSeries,
    pub price: TimeSeries,
}

/// Everything the simulation reads. Day `i` is `start + i days`.
#[derive(Debug, Clone)]
pub struct SimInput {
    pub series: Vec<ProtocolSeries>,
    /// BTC and ETH prices, bought 50/50 as the benchmark.
    pub benchmark: [TimeSeries; 2],
    pub chain_tvl: TimeSeries,
    pub start: DateTime<Utc>,
    pub days: usize,
}

/// Result over one slice of the window, normalized to the slice's first day.
#[derive(Debug, Clone, PartialEq)]
pub struct SegmentReport {
    pub label: &'static str,
    pub return_pct: f64,
    pub max_drawdown_pct: f64,
    pub benchmark_return_pct: f64,
    pub excess_pct: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// Window length the simulation ran over.
    pub days: usize,
    pub full: SegmentReport,
    pub train: SegmentReport,
    pub holdout: SegmentReport,
    /// §6.5 kill criterion: the holdout beats the benchmark after costs.
    pub benchmark_kill: bool,
    /// Combined gate: enchmark_kill and the §11.1 holdout drawdown limit.
    pub verdict: Verdict,
    pub excluded: Vec<String>,
    pub warnings: Vec<String>,
}

const BENCHMARK_KEYS: [&str; 2] = ["coingecko:bitcoin", "coingecko:ethereum"];
/// Extra days fetched before the window so `value_at(start)` always finds a point.
const SLACK_DAYS: i64 = 3;
const MAX_STALE_DAYS: i64 = 7;

/// Backtest the live rotation rules over the longest supported window ending at `now`.
pub async fn run(
    defi: &Defi,
    thresholds: &RotationThresholds,
    now: DateTime<Utc>,
) -> Result<Report, Error> {
    let (universe, _skipped) = universe::rotation(defi, thresholds).await?;
    let mut keys: Vec<String> = BENCHMARK_KEYS.iter().map(|key| key.to_string()).collect();
    keys.extend(
        universe
            .iter()
            .map(|entry| format!("coingecko:{}", entry.gecko_id)),
    );
    let fetch_days = 425 + SLACK_DAYS;
    let mut prices = defi
        .price_history(&keys, now - Duration::days(fetch_days), fetch_days as u32)
        .await?;
    let chain_tvl = defi.chain_tvl(None).await?;

    let benchmark = BENCHMARK_KEYS.map(|key| {
        prices
            .remove(key)
            .unwrap_or_else(|| TimeSeries::new(Vec::new()))
    });
    let reach = benchmark
        .iter()
        .filter_map(|series| series.first())
        .map(|first| (now - first.ts).num_days())
        .min()
        .unwrap_or(0);
    let stale_before = now - Duration::days(MAX_STALE_DAYS);
    if benchmark
        .iter()
        .any(|series| series.last().is_none_or(|last| last.ts < stale_before))
    {
        return Err(Error::Data {
            provider: "backtest",
            message: "benchmark history is stale".to_string(),
        });
    }
    let days = [425, 365]
        .into_iter()
        .find(|days| reach >= *days)
        .ok_or_else(|| Error::Data {
            provider: "backtest",
            message: format!("benchmark history covers {reach} days, need at least 365"),
        })?;
    window(days as usize)?;
    let start = now - Duration::days(days);

    let mut series = Vec::new();
    let mut excluded = Vec::new();
    for entry in universe {
        let tvl = sum_chain_tvl(&entry.detail, &thresholds.chains);
        let price = prices.get(&format!("coingecko:{}", entry.gecko_id));
        match (tvl, price) {
            (Some(tvl), Some(price)) if usable(&tvl, start, now) && usable(price, start, now) => {
                series.push(ProtocolSeries {
                    slug: entry.slug,
                    tvl,
                    price: price.clone(),
                });
            }
            _ => excluded.push(entry.slug),
        }
    }

    let mut report = simulate(
        &SimInput {
            series,
            benchmark,
            chain_tvl,
            start,
            days: days as usize,
        },
        thresholds,
    );
    report.excluded = excluded;
    Ok(report)
}

/// A positive value at the window start and a point within the last week.
fn usable(series: &TimeSeries, start: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    value_at(series, start).is_some_and(|value| value.is_finite() && value > 0.0)
        && series
            .last()
            .is_some_and(|last| last.ts >= now - Duration::days(MAX_STALE_DAYS))
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (warmup, train, holdout) = simulate::split(self.days);
        writeln!(
            f,
            "window     days={}  warmup={warmup}  train={train}  holdout={holdout}",
            self.days
        )?;
        writeln!(
            f,
            "{:<10} {:>9} {:>9} {:>9} {:>9}",
            "segment", "return%", "mdd%", "bench%", "excess%"
        )?;
        for segment in [&self.full, &self.train, &self.holdout] {
            writeln!(
                f,
                "{:<10} {:>9.2} {:>9.2} {:>9.2} {:>9.2}",
                segment.label,
                segment.return_pct,
                segment.max_drawdown_pct,
                segment.benchmark_return_pct,
                segment.excess_pct
            )?;
        }
        let gate = |passed: bool| if passed { "PASS" } else { "FAIL" };
        let live_gate = self.holdout.max_drawdown_pct >= -MAX_HOLDOUT_DRAWDOWN_PCT;
        writeln!(
            f,
            "bench kill  {}  (after-cost excess > 0)",
            gate(self.benchmark_kill)
        )?;
        writeln!(
            f,
            "live gate   {}  (holdout mdd <= {MAX_HOLDOUT_DRAWDOWN_PCT}%)",
            gate(live_gate)
        )?;
        writeln!(
            f,
            "verdict     {}  (requires both)",
            gate(self.verdict == Verdict::Pass)
        )?;
        writeln!(f, "warnings   {}", join_or_dash(&self.warnings))?;
        write!(f, "excluded   {}", join_or_dash(&self.excluded))
    }
}

fn join_or_dash(items: &[String]) -> String {
    if items.is_empty() {
        "-".to_string()
    } else {
        items.join("; ")
    }
}
