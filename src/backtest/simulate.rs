//! Weekly-rebalanced rotation simulation using the live strategy's pure rules.

use chrono::{DateTime, Duration, Utc};

use crate::error::Error;
use crate::signals::rotation::{
    pct_change, plan, regime_risk_on, value_at, RotationHolding, RotationMarket, RotationThresholds,
};
use crate::signals::Action;
use crate::types::{Point, TimeSeries};

use super::{ProtocolSeries, Report, SegmentReport, SimInput, Verdict};

const WARMUP: usize = 30;
const COST_RATE: f64 = 0.003;
/// Worst holdout drawdown, in percent, that still passes.
pub(super) const MAX_HOLDOUT_DRAWDOWN_PCT: f64 = 10.0;

/// `(warmup, train, holdout)` day counts for a supported window length.
pub fn window(days: usize) -> Result<(usize, usize, usize), Error> {
    match days {
        425 => Ok((WARMUP, 300, 95)),
        365 => Ok((WARMUP, 245, 90)),
        _ => Err(Error::Config(format!(
            "backtest window must be 425 or 365 days, got {days}"
        ))),
    }
}

/// Fraction of equity lost to fees for a given one-way turnover fraction.
pub fn rebalance_cost(turnover: f64) -> f64 {
    turnover * COST_RATE
}

struct Position {
    slug: String,
    units: f64,
    entry_price: f64,
    opened_at: DateTime<Utc>,
    last_price: f64,
}

struct Portfolio {
    cash: f64,
    positions: Vec<Position>,
}

impl Portfolio {
    /// Mark every position at day `at`, carrying the last known price over gaps.
    fn mark(&mut self, input: &SimInput, at: DateTime<Utc>) -> f64 {
        let mut total = self.cash;
        for position in &mut self.positions {
            if let Some(price) = price_at(&input.series, &position.slug, at) {
                position.last_price = price;
            }
            total += position.units * position.last_price;
        }
        total
    }
}

fn price_at(series: &[ProtocolSeries], slug: &str, at: DateTime<Utc>) -> Option<f64> {
    let found = series.iter().find(|s| s.slug == slug)?;
    value_at(&found.price, at).filter(|price| price.is_finite() && *price > 0.0)
}

/// Train/holdout lengths; unsupported window lengths fall back to a 3:1 split.
pub(super) fn split(days: usize) -> (usize, usize, usize) {
    window(days).unwrap_or_else(|_| {
        let warmup = WARMUP.min(days);
        let rest = days - warmup;
        (warmup, rest - rest / 4, rest / 4)
    })
}

pub fn simulate(input: &SimInput, thresholds: &RotationThresholds) -> Report {
    let (warmup, train_days, _) = split(input.days);
    let day = |i: usize| input.start + Duration::days(i as i64);

    // Equity before and after each day's trades; the pre-trade mark is a segment's base.
    let mut pre = vec![1.0; input.days];
    let mut post = vec![1.0; input.days];
    let mut portfolio = Portfolio {
        cash: 1.0,
        positions: Vec::new(),
    };
    for d in warmup..input.days {
        pre[d] = portfolio.mark(input, day(d));
        if (d - warmup) % 7 == 0 {
            rebalance(&mut portfolio, input, thresholds, d, pre[d]);
        }
        post[d] = portfolio.mark(input, day(d));
    }

    let split_at = warmup + train_days;
    let mut benchmark_missing = false;
    let mut seg = |label, range| segment(label, input, range, &pre, &post, &mut benchmark_missing);
    let full = seg("full", (warmup, input.days));
    let train = seg("train", (warmup, split_at));
    let holdout = seg("holdout", (split_at, input.days));

    let benchmark_kill = !benchmark_missing && holdout.excess_pct > 0.0;
    let verdict = if benchmark_kill && holdout.max_drawdown_pct >= -MAX_HOLDOUT_DRAWDOWN_PCT {
        Verdict::Pass
    } else {
        Verdict::Fail
    };
    let mut warnings =
        vec!["survivorship bias: only protocols with full history are included".to_string()];
    if input.days < 425 {
        warnings.push(format!("short window: {} days", input.days));
    }
    if benchmark_missing {
        warnings.push("benchmark data missing".to_string());
    }
    Report {
        days: input.days,
        full,
        train,
        holdout,
        benchmark_kill,
        verdict,
        excluded: Vec::new(),
        warnings,
    }
}

fn rebalance(
    portfolio: &mut Portfolio,
    input: &SimInput,
    thresholds: &RotationThresholds,
    d: usize,
    equity: f64,
) {
    let now = input.start + Duration::days(d as i64);
    let markets = markets_at(&input.series, d, input.start);
    let holdings: Vec<RotationHolding> = portfolio
        .positions
        .iter()
        .map(|p| RotationHolding {
            slug: p.slug.clone(),
            entry_price_usd: Some(p.entry_price),
            opened_at: p.opened_at,
        })
        .collect();
    // The live regime check reads the series' last point, so hide the future from it.
    let known = TimeSeries::new(
        input
            .chain_tvl
            .points()
            .iter()
            .filter(|point| point.ts <= now)
            .copied()
            .collect::<Vec<Point>>(),
    );
    let risk_on = regime_risk_on(&known, now);
    let decision = plan(&markets, &holdings, risk_on, thresholds, now);

    let mut sold = 0.0;
    for exit in decision.exits.iter().filter(|e| e.action == Action::Exit) {
        if let Some(index) = portfolio.positions.iter().position(|p| p.slug == exit.slug) {
            let position = portfolio.positions.remove(index);
            sold += position.units * position.last_price;
        }
    }
    portfolio.cash += sold;

    let target = equity / thresholds.top_n.max(1) as f64;
    let mut bought = 0.0;
    for slug in &decision.entries {
        let Some(price) = price_at(&input.series, slug, now) else {
            continue;
        };
        let spend = target.min(portfolio.cash.max(0.0));
        if spend <= 0.0 {
            break;
        }
        portfolio.cash -= spend;
        bought += spend;
        portfolio.positions.push(Position {
            slug: slug.clone(),
            units: spend / price,
            entry_price: price,
            opened_at: now,
            last_price: price,
        });
    }

    if equity > 0.0 {
        // Weight changes over slugs plus cash: sold + bought on the slug side, the net on cash.
        let turnover = 0.5 * (sold + bought + (sold - bought).abs()) / equity;
        portfolio.cash -= rebalance_cost(turnover) * equity;
    }
}

/// One market per protocol with values at `d`, `d-7` and `d-30`; the rest sit this week out.
fn markets_at(series: &[ProtocolSeries], d: usize, start: DateTime<Utc>) -> Vec<RotationMarket> {
    let at = |back: usize| start + Duration::days(d.saturating_sub(back) as i64);
    let now = at(0);
    series
        .iter()
        .filter_map(|s| {
            let tvl = |t| value_at(&s.tvl, t);
            let price = |t| value_at(&s.price, t);
            Some(RotationMarket {
                slug: s.slug.clone(),
                in_universe: true,
                tvl_usd: tvl(now)?,
                tvl7_pct: pct_change(tvl(now)?, tvl(at(7))?)?,
                tvl30_pct: pct_change(tvl(now)?, tvl(at(30))?)?,
                price_usd: price(now)?,
                price7_pct: pct_change(price(now)?, price(at(7))?)?,
                price30_pct: pct_change(price(now)?, price(at(30))?)?,
                observed_at: now,
            })
        })
        .collect()
}

/// Return, drawdown and benchmark over days `[from, to)`, normalized to the first day's open.
fn segment(
    label: &'static str,
    input: &SimInput,
    (from, to): (usize, usize),
    pre: &[f64],
    post: &[f64],
    benchmark_missing: &mut bool,
) -> SegmentReport {
    let empty = SegmentReport {
        label,
        return_pct: 0.0,
        max_drawdown_pct: 0.0,
        benchmark_return_pct: 0.0,
        excess_pct: 0.0,
    };
    let base = pre.get(from).copied().unwrap_or(0.0);
    if from >= to || to > post.len() || !base.is_finite() || base <= 0.0 {
        return empty;
    }

    let mut peak = base;
    let mut max_drawdown_pct: f64 = 0.0;
    for &equity in &post[from..to] {
        peak = peak.max(equity);
        max_drawdown_pct = max_drawdown_pct.min((equity / peak - 1.0) * 100.0);
    }
    let return_pct = (post[to - 1] / base - 1.0) * 100.0;
    let benchmark_return_pct = benchmark_return(input, from, to - 1).unwrap_or_else(|| {
        *benchmark_missing = true;
        0.0
    });
    SegmentReport {
        label,
        return_pct,
        max_drawdown_pct,
        benchmark_return_pct,
        excess_pct: return_pct - benchmark_return_pct,
    }
}

/// 50/50 BTC/ETH bought on day `from` and marked on day `to`, in percent; `None` when a price is missing.
fn benchmark_return(input: &SimInput, from: usize, to: usize) -> Option<f64> {
    let at = |i: usize| input.start + Duration::days(i as i64);
    let mut growth = 0.0;
    for series in &input.benchmark {
        match (value_at(series, at(from)), value_at(series, at(to))) {
            (Some(first), Some(last)) if first > 0.0 => growth += 0.5 * last / first,
            _ => return None,
        }
    }
    growth.is_finite().then_some((growth - 1.0) * 100.0)
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Duration, TimeZone, Utc};

    use super::*;
    use crate::backtest::{ProtocolSeries, Verdict};
    use crate::types::{Point, TimeSeries};

    fn start() -> DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000, 0).unwrap()
    }

    fn linear(start: DateTime<Utc>, days: usize, growth: f64) -> TimeSeries {
        shaped(start, days, |i| 100.0 + growth * i as f64)
    }

    fn shaped(start: DateTime<Utc>, days: usize, f: impl Fn(usize) -> f64) -> TimeSeries {
        TimeSeries::new(
            (0..days)
                .map(|i| Point {
                    ts: start + Duration::days(i as i64),
                    value: f(i),
                })
                .collect(),
        )
    }

    fn series(
        slug: &str,
        tvl_growth: f64,
        price_growth: f64,
        start: DateTime<Utc>,
        days: usize,
    ) -> ProtocolSeries {
        ProtocolSeries {
            slug: slug.to_string(),
            tvl: linear(start, days, tvl_growth),
            price: linear(start, days, price_growth),
        }
    }

    fn chain(start: DateTime<Utc>, days: usize, growth: f64) -> TimeSeries {
        linear(start, days, growth)
    }

    fn input(
        series: Vec<ProtocolSeries>,
        bench_growth: f64,
        chain_growth: f64,
        days: usize,
    ) -> SimInput {
        SimInput {
            series,
            benchmark: [
                linear(start(), days, bench_growth),
                linear(start(), days, bench_growth),
            ],
            chain_tvl: chain(start(), days, chain_growth),
            start: start(),
            days,
        }
    }

    fn three(tvl_growth: f64, price_growth: f64, days: usize) -> Vec<ProtocolSeries> {
        ["a", "b", "c"]
            .iter()
            .map(|slug| series(slug, tvl_growth, price_growth, start(), days))
            .collect()
    }

    /// Positions never age out, so only the rules under test move the portfolio.
    fn patient() -> RotationThresholds {
        RotationThresholds {
            max_hold_days: 10_000,
            ..RotationThresholds::default()
        }
    }

    #[test]
    fn window_matches_the_spec() {
        assert_eq!(window(425).unwrap(), (30, 300, 95));
        assert_eq!(window(365).unwrap(), (30, 245, 90));
        assert!(window(300).is_err());
    }

    #[test]
    fn a_rising_universe_beats_a_flat_cash_portfolio() {
        let report = simulate(
            &input(three(1.0, 0.5, 425), 0.0, 0.2, 425),
            &RotationThresholds::default(),
        );
        assert!(report.full.return_pct > 0.0);
        assert!(report.holdout.excess_pct > 0.0);
        assert!(report.benchmark_kill);
        assert_eq!(report.verdict, Verdict::Pass);
        assert_eq!(report.full.label, "full");
        assert_eq!(report.train.label, "train");
        assert_eq!(report.holdout.label, "holdout");
        assert!(report.excluded.is_empty());
        assert_eq!(report.warnings.len(), 1);
    }

    #[test]
    fn a_falling_universe_loses_to_the_benchmark() {
        let report = simulate(
            &input(three(1.0, -0.1, 425), 0.3, 0.2, 425),
            &RotationThresholds::default(),
        );
        assert!(report.holdout.excess_pct < 0.0);
        assert!(!report.benchmark_kill);
        assert_eq!(report.verdict, Verdict::Fail);
    }

    #[test]
    fn rebalancing_cost_is_three_tenths_percent_of_turnover() {
        assert!((rebalance_cost(1.0) - 0.003).abs() < 1e-12);
        assert!((rebalance_cost(0.5) - 0.0015).abs() < 1e-12);
    }

    #[test]
    fn first_rebalance_pays_its_cost_in_the_report() {
        let report = simulate(&input(three(0.01, 0.0, 425), 0.0, 0.2, 425), &patient());
        assert!((report.full.return_pct + 0.3).abs() < 1e-9);
    }

    #[test]
    fn max_drawdown_uses_daily_marks() {
        // Day 203 sits between the rebalances on days 198 and 205 and recovers the next day.
        let price = |i: usize| {
            let base = 100.0 + 0.1 * i as f64;
            if i == 203 {
                base * 0.8
            } else {
                base
            }
        };
        let series = ["a", "b", "c"]
            .iter()
            .map(|slug| ProtocolSeries {
                slug: slug.to_string(),
                tvl: linear(start(), 425, 1.0),
                price: shaped(start(), 425, price),
            })
            .collect();
        let report = simulate(&input(series, 0.0, 0.2, 425), &patient());
        assert!(report.full.max_drawdown_pct <= -18.0);
    }

    #[test]
    fn missing_price_carries_the_last_value() {
        let mut all = three(1.0, 0.5, 425);
        let points = all[0].price.points();
        let gapped: Vec<Point> = points
            .iter()
            .enumerate()
            .filter(|(i, _)| !(200..205).contains(i))
            .map(|(_, p)| *p)
            .collect();
        all[0].price = TimeSeries::new(gapped);
        let report = simulate(&input(all, 0.0, 0.2, 425), &patient());
        for segment in [&report.full, &report.train, &report.holdout] {
            assert!(segment.return_pct.is_finite());
            assert!(segment.max_drawdown_pct.is_finite());
        }
        assert!(report.full.max_drawdown_pct > -5.0);
    }

    #[test]
    fn a_falling_chain_blocks_every_entry() {
        let report = simulate(&input(three(1.0, 0.5, 425), 0.0, -0.1, 425), &patient());
        assert_eq!(report.full.return_pct, 0.0);
        for segment in [&report.full, &report.train, &report.holdout] {
            assert_eq!(segment.max_drawdown_pct, 0.0);
        }
    }

    #[test]
    fn lookahead_guard_prevents_a_late_collapse_from_suppressing_early_entries() {
        let days = 425;
        let chain_tvl = shaped(start(), days, |i| {
            if i == days - 1 {
                1.0
            } else {
                100.0 + i as f64
            }
        });
        let mut sim = input(three(1.0, 0.5, days), 0.0, 0.2, days);
        sim.chain_tvl = chain_tvl;
        let report = simulate(&sim, &patient());
        assert!(report.full.return_pct > 0.0);
    }

    #[test]
    fn a_missing_benchmark_warns_and_fails() {
        let mut sim = input(three(1.0, 0.5, 425), 0.0, 0.2, 425);
        sim.benchmark[1] = TimeSeries::new(Vec::new());
        let report = simulate(&sim, &patient());
        let count = report
            .warnings
            .iter()
            .filter(|w| *w == "benchmark data missing")
            .count();
        assert_eq!(count, 1);
        assert!(!report.benchmark_kill);
        assert_eq!(report.verdict, Verdict::Fail);
    }
}
