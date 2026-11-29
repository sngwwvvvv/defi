//! Pure math: impermanent loss and strategy comparison. No network, no I/O.

use serde::Serialize;

use crate::error::Error;
use crate::types::{Address, Pct, Ratio};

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
    let stake =
        buy_hold + 0.5 * days * (input.rw_pool_a.get() / 100.0 + input.rw_pool_b.get() / 100.0);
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

#[derive(Debug, Clone, Copy)]
pub struct SurfaceInput {
    pub value_usd: f64,
    pub base: Address,
    pub quote: Address,
    pub base_pct: Pct,
    pub quote_pct: Pct,
    pub steps: usize,
    pub max_pct: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SurfacePoint {
    pub price_base_usd: f64,
    pub price_quote_usd: f64,
    pub ratio: Ratio,
    pub il: Pct,
    pub lp_value_usd: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SurfaceResult {
    pub il: Pct,
    pub value_final_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Surface {
    pub initial: SurfacePoint,
    pub grid: Vec<SurfacePoint>,
    pub point: SurfaceResult,
}

/// Builds the IL/LP-value surface over absolute prices from 1% to `max_pct`
/// of spot, plus a single evaluated point at `base_pct`/`quote_pct`.
pub fn iloss_surface(
    input: &SurfaceInput,
    spot_base_usd: f64,
    spot_quote_usd: f64,
) -> Result<Surface, Error> {
    if input.steps == 0 || input.steps > 1000 || input.max_pct == 0 {
        return Err(Error::Config(
            "surface: steps must be in 1..=1000 and max_pct must be greater than zero".to_string(),
        ));
    }
    if spot_base_usd <= 0.0 || spot_quote_usd <= 0.0 {
        return Err(Error::Config(
            "surface: spot prices must be positive".to_string(),
        ));
    }
    if input.value_usd <= 0.0 {
        return Err(Error::Config(
            "surface: value_usd must be positive".to_string(),
        ));
    }

    let q_base = (input.value_usd / 2.0) / spot_base_usd;
    let q_quote = (input.value_usd / 2.0) / spot_quote_usd;

    let evaluate = |price_base_usd: f64, price_quote_usd: f64| -> Result<SurfacePoint, Error> {
        let ratio =
            Ratio::new((price_base_usd / spot_base_usd) / (price_quote_usd / spot_quote_usd))?;
        let il = impermanent_loss(ratio);
        let hold_value = price_base_usd * q_base + price_quote_usd * q_quote;
        Ok(SurfacePoint {
            price_base_usd,
            price_quote_usd,
            ratio,
            il,
            lp_value_usd: hold_value * (1.0 + il.get() / 100.0),
        })
    };

    let initial = evaluate(spot_base_usd, spot_quote_usd)?;

    let steps = input.steps;
    let capacity = steps
        .checked_mul(steps)
        .ok_or_else(|| Error::Config("surface: steps too large".to_string()))?;
    let max_pct = f64::from(input.max_pct);
    let percent_at = |index: usize| -> f64 {
        if steps == 1 {
            1.0
        } else {
            1.0 + (max_pct - 1.0) * (index - 1) as f64 / (steps - 1) as f64
        }
    };
    let mut grid = Vec::with_capacity(capacity);
    for i in 1..=steps {
        let base_multiplier = percent_at(i) / 100.0;
        for j in 1..=steps {
            let quote_multiplier = percent_at(j) / 100.0;
            grid.push(evaluate(
                spot_base_usd * base_multiplier,
                spot_quote_usd * quote_multiplier,
            )?);
        }
    }

    let point_price_base = spot_base_usd * (1.0 + input.base_pct.get() / 100.0);
    let point_price_quote = spot_quote_usd * (1.0 + input.quote_pct.get() / 100.0);
    let point = evaluate(point_price_base, point_price_quote)?;

    Ok(Surface {
        initial,
        grid,
        point: SurfaceResult {
            il: point.il,
            value_final_usd: point.lp_value_usd,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use crate::types::Address;

    fn ratio(v: f64) -> Ratio {
        Ratio::new(v).unwrap()
    }

    fn input(steps: usize, max_pct: u32) -> SurfaceInput {
        SurfaceInput {
            value_usd: 1000.0,
            base: Address::zero(),
            quote: Address::zero(),
            base_pct: Pct::from_percent(50.0),
            quote_pct: Pct::from_percent(-25.0),
            steps,
            max_pct,
        }
    }

    fn surface(steps: usize, max_pct: u32) -> Result<Surface, Error> {
        iloss_surface(&input(steps, max_pct), 2.0, 1.0)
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

    #[test]
    fn grid_has_steps_squared_points() {
        let s = surface(10, 300).unwrap();
        assert_eq!(s.grid.len(), 100);
    }

    #[test]
    fn point_uses_requested_percentages() {
        let s = surface(10, 300).unwrap();
        assert!((s.point.value_final_usd - 1060.6602).abs() < 0.01);
        assert!((s.point.il.get() - (-5.7191)).abs() < 0.001);
    }

    #[test]
    fn initial_point_is_the_invested_value() {
        let s = surface(10, 300).unwrap();
        assert_eq!(s.initial.price_base_usd, 2.0);
        assert_eq!(s.initial.price_quote_usd, 1.0);
        assert!((s.initial.lp_value_usd - 1000.0).abs() < 1e-9);
        assert_eq!(s.initial.il.to_string(), "0.00%");
    }

    #[test]
    fn grid_starts_at_one_percent_of_spot() {
        let s = surface(10, 300).unwrap();
        assert!((s.grid[0].price_base_usd - 0.02).abs() < 1e-12);
        let coarse = surface(4, 300).unwrap();
        assert!((coarse.grid[0].price_base_usd - 0.02).abs() < 1e-12);
    }

    #[test]
    fn steps_above_cap_is_a_config_error() {
        assert!(matches!(surface(1001, 300), Err(Error::Config(_))));
    }

    #[test]
    fn zero_steps_is_a_config_error() {
        assert!(matches!(surface(0, 300), Err(Error::Config(_))));
        assert!(matches!(surface(10, 0), Err(Error::Config(_))));
    }

    #[test]
    fn non_positive_spots_or_value_are_config_errors() {
        assert!(matches!(
            iloss_surface(&input(10, 300), 0.0, 1.0),
            Err(Error::Config(_))
        ));
        let mut bad = input(10, 300);
        bad.value_usd = 0.0;
        assert!(matches!(
            iloss_surface(&bad, 2.0, 1.0),
            Err(Error::Config(_))
        ));
    }

    #[test]
    fn lp_value_equals_hold_value_times_il_factor() {
        let s = surface(10, 300).unwrap();
        let q_base = 500.0 / 2.0;
        let q_quote = 500.0 / 1.0;
        for p in &s.grid {
            let hold = p.price_base_usd * q_base + p.price_quote_usd * q_quote;
            let expected = hold * (1.0 + p.il.get() / 100.0);
            assert!((p.lp_value_usd - expected).abs() < 1e-6);
        }
    }
}
