//! Rotation strategy backtest: types and the pure simulation.

mod simulate;

use chrono::{DateTime, Utc};

use crate::types::TimeSeries;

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
    pub full: SegmentReport,
    pub train: SegmentReport,
    pub holdout: SegmentReport,
    pub verdict: Verdict,
    pub excluded: Vec<String>,
    pub warnings: Vec<String>,
}
