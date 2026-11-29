//! Pure math: impermanent loss and strategy comparison. No network, no I/O.

use serde::Serialize;

use crate::types::{Pct, Ratio};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Strategy {
    BuyHold,
    Stake,
    Farm,
}

#[derive(Debug, Clone, Copy)]
pub struct CompareInput {
    pub days: u32,
    pub var_a: Pct,
    pub var_b: Pct,
    pub rw_pool_a: Pct,
    pub rw_pool_b: Pct,
    pub rw_pool_ab: Pct,
    pub fees_ab: Pct,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct CompareResult {
    pub buy_hold: Pct,
    pub stake: Pct,
    pub farm: Pct,
    pub best: Strategy,
}

/// IL as a fraction. Non-positive or non-finite ratios mean total loss (-1).
fn il_factor(price_ratio: f64) -> f64 {
    if !price_ratio.is_finite() || price_ratio <= 0.0 {
        return -1.0;
    }
    2.0 * price_ratio.sqrt() / (1.0 + price_ratio) - 1.0
}

pub fn impermanent_loss(ratio: Ratio) -> Pct {
    Pct::from_percent(il_factor(ratio.get()) * 100.0)
}

/// Compares buy & hold, separate staking, and LP farming.
///
/// Rewards are modeled as simple daily interest (`days * daily_pct`), not
/// compounded; the IL factor multiplies the pooled principal.
pub fn compare(input: &CompareInput) -> CompareResult {
    let var_a = input.var_a.get() / 100.0;
    let var_b = input.var_b.get() / 100.0;
    let buy_hold = 0.5 * var_a + 0.5 * var_b;

    let price_ratio = (1.0 + var_a) / (1.0 + var_b);
    let il = il_factor(price_ratio);

    let days = f64::from(input.days);
    let stake = buy_hold
        + 0.5 * days * (input.rw_pool_a.get() / 100.0 + input.rw_pool_b.get() / 100.0);
    let farm = buy_hold * (1.0 + il)
        + days * (input.rw_pool_ab.get() / 100.0 + input.fees_ab.get() / 100.0);

    let best = if farm > stake {
        Strategy::Farm
    } else {
        Strategy::Stake
    };

    CompareResult {
        buy_hold: Pct::from_percent(buy_hold * 100.0),
        stake: Pct::from_percent(stake * 100.0),
        farm: Pct::from_percent(farm * 100.0),
        best,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ratio(v: f64) -> Ratio {
        Ratio::new(v).unwrap()
    }

    #[test]
    fn iloss_matches_readme_example() {
        assert_eq!(impermanent_loss(ratio(0.8)).to_string(), "-0.62%");
    }

    #[test]
    fn iloss_is_zero_at_parity() {
        assert!(impermanent_loss(ratio(1.0)).get().abs() < 1e-12);
    }

    #[test]
    fn iloss_is_symmetric_and_never_positive() {
        for r in [0.01, 0.3, 0.8, 2.0, 10.0] {
            let a = impermanent_loss(ratio(r)).get();
            let b = impermanent_loss(ratio(1.0 / r)).get();
            assert!((a - b).abs() < 1e-9);
            assert!(a <= 1e-12);
        }
    }

    #[test]
    fn compare_matches_readme_example() {
        let result = compare(&CompareInput {
            days: 20,
            var_a: Pct::from_percent(0.0),
            var_b: Pct::from_percent(150.0),
            rw_pool_a: Pct::from_percent(0.01),
            rw_pool_b: Pct::from_percent(0.05),
            rw_pool_ab: Pct::from_percent(0.2),
            fees_ab: Pct::from_percent(0.01),
        });
        assert_eq!(result.buy_hold.to_string(), "75.00%");
        assert_eq!(result.stake.to_string(), "75.60%");
        assert_eq!(result.farm.to_string(), "71.96%");
        assert_eq!(result.best, Strategy::Stake);
    }

    #[test]
    fn compare_prefers_farming_when_rewards_dominate() {
        let result = compare(&CompareInput {
            days: 20,
            var_a: Pct::from_percent(0.0),
            var_b: Pct::from_percent(0.0),
            rw_pool_a: Pct::from_percent(0.0),
            rw_pool_b: Pct::from_percent(0.0),
            rw_pool_ab: Pct::from_percent(5.0),
            fees_ab: Pct::from_percent(0.0),
        });
        assert_eq!(result.farm.to_string(), "100.00%");
        assert_eq!(result.best, Strategy::Farm);
    }
}
