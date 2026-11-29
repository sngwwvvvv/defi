//! Deterministic LP entry and exit rules. Pure: every input arrives as an argument.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use crate::math::impermanent_loss;
use crate::types::Ratio;

pub use super::Action as LpAction;

#[cfg(feature = "server")]
use crate::error::Error;

/// LP admission and exit limits. Defaults mirror `config/signals.toml`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct LpThresholds {
    pub min_liquidity_usd: f64,
    pub min_daily_turnover: f64,
    pub min_fee_apr_pct: f64,
    pub exit_fee_apr_pct: f64,
    pub stress_move_pct: f64,
    pub max_stress_il_pct: f64,
    pub max_ratio_deviation_pct: f64,
    pub max_data_age_secs: i64,
    pub max_liquidity_drop_pct: f64,
    pub review_after_days: i64,
    pub max_stable_depeg_pct: f64,
}

impl Default for LpThresholds {
    fn default() -> Self {
        Self {
            min_liquidity_usd: 250_000.0,
            min_daily_turnover: 0.05,
            min_fee_apr_pct: 20.0,
            exit_fee_apr_pct: 10.0,
            stress_move_pct: 25.0,
            max_stress_il_pct: 5.0,
            max_ratio_deviation_pct: 20.0,
            max_data_age_secs: 7_200,
            max_liquidity_drop_pct: 50.0,
            review_after_days: 30,
            max_stable_depeg_pct: 1.0,
        }
    }
}

/// Stablecoins on BSC (lowercase addresses): USDT, USDC, BUSD, FDUSD.
pub const STABLECOINS: [&str; 4] = [
    "0x55d398326f99059ff775485246999027b3197955",
    "0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d",
    "0xe9e7cea3dedca5984780bafc599bd69add087d56",
    "0xc5f0f7b66764f6ec8c8dff7ba683102295e16409",
];

/// The first stablecoin in `pool_tokens` that is off its peg or has no price.
/// `stable_prices` is keyed by lowercase address; a missing price fails closed.
pub fn depegged_stable(
    pool_tokens: &[&str],
    stable_prices: &HashMap<String, f64>,
    max_depeg_pct: f64,
) -> Option<String> {
    pool_tokens.iter().find_map(|token| {
        let token = token.to_ascii_lowercase();
        if !STABLECOINS.contains(&token.as_str()) {
            return None;
        }
        let off_peg = match stable_prices.get(&token) {
            // The epsilon absorbs f64 error: 0.99 deviates by 1.0000000000000009%.
            Some(price) => !price.is_finite() || (price - 1.0).abs() * 100.0 - max_depeg_pct > 1e-9,
            None => true,
        };
        off_peg.then_some(token)
    })
}

impl LpThresholds {
    /// Version tag stored on every signal produced with these limits.
    pub fn version(&self) -> String {
        format!("lp-v1@{}", env!("DEFI_GIT_SHA"))
    }

    #[cfg(feature = "server")]
    pub fn from_toml(text: &str) -> Result<Self, Error> {
        #[derive(serde::Deserialize)]
        struct SignalsFile {
            lp: LpThresholds,
        }

        let file: SignalsFile = toml::from_str(text)
            .map_err(|error| Error::Config(format!("signals.toml: {error}")))?;
        Ok(file.lp)
    }
}

/// One observed state of a PancakeSwap V2 pool.
#[derive(Debug, Clone, PartialEq)]
pub struct LpMarket {
    pub pool_address: String,
    pub price_ratio: f64,
    pub liquidity_usd: f64,
    pub volume_usd_24h: f64,
    pub observed_at: DateTime<Utc>,
}

/// The entry snapshot of an open LP position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LpPositionState {
    pub entry_ratio: f64,
    pub entry_liquidity_usd: Option<f64>,
    pub opened_at: DateTime<Utc>,
    pub low_fee_streak: u32,
}

/// Outcome of an LP rule evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct LpDecision {
    pub action: LpAction,
    pub reasons: Vec<String>,
    pub fee_apr_pct: Option<f64>,
    pub il_pct: Option<f64>,
    pub ratio_dev_pct: Option<f64>,
    pub stress_il_pct: Option<f64>,
}

/// Annualized fee yield in percent: 25 bps of daily volume over liquidity.
pub fn fee_apr_pct(volume_usd_24h: f64, liquidity_usd: f64) -> Option<f64> {
    if !volume_usd_24h.is_finite() || !liquidity_usd.is_finite() || liquidity_usd <= 0.0 {
        return None;
    }
    let apr = volume_usd_24h * 0.0025 / liquidity_usd * 365.0 * 100.0;
    apr.is_finite().then_some(apr)
}

/// Worse impermanent loss for a ±`move_pct` move from `ratio`, in percent.
pub fn stress_il_pct(ratio: f64, move_pct: f64) -> Option<f64> {
    if !ratio.is_finite()
        || ratio <= 0.0
        || !move_pct.is_finite()
        || !(0.0..100.0).contains(&move_pct)
    {
        return None;
    }
    let up = Ratio::new(ratio * (1.0 + move_pct / 100.0)).ok()?;
    let down = Ratio::new(ratio * (1.0 - move_pct / 100.0)).ok()?;
    Some(impermanent_loss(up).get().min(impermanent_loss(down).get()))
}

/// Entry rules. Stale data beats risk-off; risk-off beats every pool check.
pub fn evaluate_entry(
    market: &LpMarket,
    regime_risk_on: bool,
    thresholds: &LpThresholds,
    now: DateTime<Utc>,
) -> LpDecision {
    let fee_apr = fee_apr_pct(market.volume_usd_24h, market.liquidity_usd);
    let stress_il = stress_il_pct(market.price_ratio, thresholds.stress_move_pct);
    let decision = |action: LpAction, reasons: Vec<String>| LpDecision {
        action,
        reasons,
        fee_apr_pct: fee_apr,
        il_pct: None,
        ratio_dev_pct: None,
        stress_il_pct: stress_il,
    };

    let age_secs = (now - market.observed_at).num_seconds();
    if age_secs > thresholds.max_data_age_secs {
        return decision(
            LpAction::NoData,
            vec![format!(
                "data is {age_secs}s old (limit {}s)",
                thresholds.max_data_age_secs
            )],
        );
    }

    if !regime_risk_on {
        return decision(LpAction::RiskOff, vec!["regime is risk-off".to_string()]);
    }

    if market.liquidity_usd < thresholds.min_liquidity_usd {
        return decision(
            LpAction::Hold,
            vec![format!(
                "liquidity {:.0} USD (min {:.0} USD)",
                market.liquidity_usd, thresholds.min_liquidity_usd
            )],
        );
    }

    let turnover = market.volume_usd_24h / market.liquidity_usd;
    if !turnover.is_finite() {
        return decision(
            LpAction::Hold,
            vec!["daily turnover is not finite".to_string()],
        );
    }
    if turnover < thresholds.min_daily_turnover {
        return decision(
            LpAction::Hold,
            vec![format!(
                "daily turnover {turnover:.2} (min {:.2})",
                thresholds.min_daily_turnover
            )],
        );
    }

    let Some(fee) = fee_apr else {
        return decision(LpAction::Hold, vec!["fee APR unavailable".to_string()]);
    };
    if fee < thresholds.min_fee_apr_pct {
        return decision(
            LpAction::Hold,
            vec![format!(
                "fee APR {fee:.2}% (min {:.2}%)",
                thresholds.min_fee_apr_pct
            )],
        );
    }

    match stress_il {
        Some(il) if il > -thresholds.max_stress_il_pct => {}
        Some(il) => {
            return decision(
                LpAction::Hold,
                vec![format!(
                    "stress IL {il:.2}% (limit -{:.2}%)",
                    thresholds.max_stress_il_pct
                )],
            );
        }
        None => {
            return decision(LpAction::Hold, vec!["stress IL unavailable".to_string()]);
        }
    }

    decision(LpAction::Enter, Vec::new())
}

/// Position rules. Stale data beats exits; exits beat the review reminder.
pub fn evaluate_position(
    state: &LpPositionState,
    market: &LpMarket,
    thresholds: &LpThresholds,
    now: DateTime<Utc>,
) -> LpDecision {
    let fee_apr = fee_apr_pct(market.volume_usd_24h, market.liquidity_usd);
    let decision = |action: LpAction,
                    reasons: Vec<String>,
                    il_pct: Option<f64>,
                    ratio_dev_pct: Option<f64>| {
        LpDecision {
            action,
            reasons,
            fee_apr_pct: fee_apr,
            il_pct,
            ratio_dev_pct,
            stress_il_pct: None,
        }
    };

    let age_secs = (now - market.observed_at).num_seconds();
    if age_secs > thresholds.max_data_age_secs {
        return decision(
            LpAction::NoData,
            vec![format!(
                "data is {age_secs}s old (limit {}s)",
                thresholds.max_data_age_secs
            )],
            None,
            None,
        );
    }

    if !state.entry_ratio.is_finite()
        || state.entry_ratio <= 0.0
        || !market.price_ratio.is_finite()
        || market.price_ratio <= 0.0
    {
        return decision(
            LpAction::NoData,
            vec![format!(
                "price ratio {} against entry {} is not usable",
                market.price_ratio, state.entry_ratio
            )],
            None,
            None,
        );
    }
    let ratio = match Ratio::new(market.price_ratio / state.entry_ratio) {
        Ok(ratio) => ratio,
        Err(_) => {
            return decision(
                LpAction::NoData,
                vec!["price ratio is not finite".to_string()],
                None,
                None,
            );
        }
    };
    let il_pct = impermanent_loss(ratio).get();
    let ratio_dev_pct = (ratio.get() - 1.0) * 100.0;
    if !ratio_dev_pct.is_finite() {
        return decision(
            LpAction::NoData,
            vec!["ratio deviation is not finite".to_string()],
            Some(il_pct),
            None,
        );
    }

    if ratio_dev_pct.abs() >= thresholds.max_ratio_deviation_pct {
        return decision(
            LpAction::Exit,
            vec![format!(
                "ratio moved {ratio_dev_pct:.1}% (limit +/-{:.1}%)",
                thresholds.max_ratio_deviation_pct
            )],
            Some(il_pct),
            Some(ratio_dev_pct),
        );
    }

    if let Some(fee) = fee_apr {
        if state.low_fee_streak >= 2 && fee < thresholds.exit_fee_apr_pct {
            return decision(
                LpAction::Exit,
                vec![format!(
                    "fee APR {fee:.2}% below {:.2}% for {} snapshots",
                    thresholds.exit_fee_apr_pct, state.low_fee_streak
                )],
                Some(il_pct),
                Some(ratio_dev_pct),
            );
        }
    }

    if let Some(entry_liquidity) = state.entry_liquidity_usd {
        if entry_liquidity.is_finite() && entry_liquidity > 0.0 {
            let floor = entry_liquidity * (1.0 - thresholds.max_liquidity_drop_pct / 100.0);
            if market.liquidity_usd.is_finite() && market.liquidity_usd <= floor {
                return decision(
                    LpAction::Exit,
                    vec![format!(
                        "liquidity {:.0} USD (entry {entry_liquidity:.0} USD, max drop {:.0}%)",
                        market.liquidity_usd, thresholds.max_liquidity_drop_pct
                    )],
                    Some(il_pct),
                    Some(ratio_dev_pct),
                );
            }
        }
    }

    let age_days = (now - state.opened_at).num_days();
    if age_days >= thresholds.review_after_days {
        return decision(
            LpAction::Review,
            vec![format!(
                "position open {age_days} days (review after {} days)",
                thresholds.review_after_days
            )],
            Some(il_pct),
            Some(ratio_dev_pct),
        );
    }

    decision(
        LpAction::Hold,
        Vec::new(),
        Some(il_pct),
        Some(ratio_dev_pct),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, TimeZone, Utc};

    fn now() -> DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000, 0).unwrap()
    }

    fn healthy_market(now: DateTime<Utc>) -> LpMarket {
        LpMarket {
            pool_address: "0xpool".to_string(),
            price_ratio: 1.0,
            liquidity_usd: 1_000_000.0,
            volume_usd_24h: 300_000.0,
            observed_at: now - chrono::TimeDelta::seconds(60),
        }
    }

    fn position(
        now: DateTime<Utc>,
        entry_ratio: f64,
        entry_liquidity_usd: Option<f64>,
        low_fee_streak: u32,
        days_open: i64,
    ) -> LpPositionState {
        LpPositionState {
            entry_ratio,
            entry_liquidity_usd,
            opened_at: now - chrono::TimeDelta::days(days_open),
            low_fee_streak,
        }
    }

    fn evaluate(market: &LpMarket, thresholds: &LpThresholds) -> LpDecision {
        evaluate_entry(market, true, thresholds, now())
    }

    #[cfg(feature = "server")]
    #[test]
    fn thresholds_load_from_toml_and_defaults_match_spec() {
        let text = include_str!("../../config/signals.toml");
        let t = LpThresholds::from_toml(text).unwrap();
        assert_eq!(t.min_liquidity_usd, 250_000.0);
        assert_eq!(t.min_fee_apr_pct, 20.0);
        assert_eq!(t.max_data_age_secs, 7_200);
        assert_eq!(t.review_after_days, 30);
        assert_eq!(t.max_stable_depeg_pct, 1.0);
        assert_eq!(t, LpThresholds::default());
    }

    #[test]
    fn stable_within_one_percent_passes() {
        let mut prices = HashMap::new();
        prices.insert(STABLECOINS[0].to_string(), 0.995);
        assert_eq!(
            depegged_stable(&[STABLECOINS[0], "0xtoken"], &prices, 1.0),
            None
        );
    }

    #[test]
    fn stable_beyond_one_percent_is_excluded() {
        let mut prices = HashMap::new();
        prices.insert(STABLECOINS[0].to_string(), 0.98);
        assert_eq!(
            depegged_stable(&[STABLECOINS[0], "0xtoken"], &prices, 1.0).as_deref(),
            Some(STABLECOINS[0])
        );
    }

    #[test]
    fn stable_at_exactly_one_percent_passes() {
        for price in [0.99, 1.01] {
            let mut prices = HashMap::new();
            prices.insert(STABLECOINS[0].to_string(), price);
            assert_eq!(
                depegged_stable(&[STABLECOINS[0]], &prices, 1.0),
                None,
                "price {price}"
            );
        }
    }

    #[test]
    fn stable_just_beyond_one_percent_is_excluded() {
        let mut prices = HashMap::new();
        prices.insert(STABLECOINS[0].to_string(), 0.989);
        assert_eq!(
            depegged_stable(&[STABLECOINS[0]], &prices, 1.0).as_deref(),
            Some(STABLECOINS[0])
        );
    }

    #[test]
    fn missing_stable_price_is_treated_as_depegged() {
        let prices = HashMap::new();
        assert_eq!(
            depegged_stable(&[STABLECOINS[0]], &prices, 1.0).as_deref(),
            Some(STABLECOINS[0])
        );
    }

    #[test]
    fn non_stable_pair_is_never_flagged() {
        let prices = HashMap::new();
        assert_eq!(depegged_stable(&["0xaaa", "0xbbb"], &prices, 1.0), None);
    }

    #[test]
    fn thresholds_version_tags_the_schema_and_sha() {
        assert!(LpThresholds::default().version().starts_with("lp-v1@"));
    }

    #[test]
    fn fee_apr_is_annualized_at_25_bps() {
        // 100k volume, 1M liquidity => 100_000*0.0025/1_000_000*365*100 = 9.125%
        assert!((fee_apr_pct(100_000.0, 1_000_000.0).unwrap() - 9.125).abs() < 1e-9);
    }

    #[test]
    fn stress_il_uses_the_worse_side() {
        // ±25% -> ratio 0.75 or 1.25; the worse IL is at 0.75 (~ -3.18%?).
        let il = stress_il_pct(1.0, 25.0).unwrap();
        assert!(il < 0.0);
        assert!(il <= impermanent_loss(Ratio::new(1.25).unwrap()).get());
    }

    #[test]
    fn helpers_return_none_for_degenerate_input() {
        assert!(fee_apr_pct(100_000.0, 0.0).is_none());
        assert!(fee_apr_pct(100_000.0, -1.0).is_none());
        assert!(fee_apr_pct(f64::NAN, 1_000_000.0).is_none());
        assert!(fee_apr_pct(100_000.0, f64::INFINITY).is_none());
        assert!(stress_il_pct(1.0, 100.0).is_none());
        assert!(stress_il_pct(1.0, -1.0).is_none());
        assert!(stress_il_pct(0.0, 25.0).is_none());
        assert!(stress_il_pct(f64::NAN, 25.0).is_none());
    }

    #[test]
    fn entry_accepts_a_healthy_pool() {
        let decision = evaluate(&healthy_market(now()), &LpThresholds::default());
        assert_eq!(decision.action, LpAction::Enter);
        assert!(decision.fee_apr_pct.unwrap() > 20.0);
        assert!(decision.stress_il_pct.unwrap() > -5.0);
    }

    #[test]
    fn entry_rejects_low_fee_apr() {
        let mut market = healthy_market(now());
        market.volume_usd_24h = 60_000.0; // 5.475% APR, turnover 0.06 passes
        let decision = evaluate(&market, &LpThresholds::default());
        assert_eq!(decision.action, LpAction::Hold);
        assert!(decision.reasons[0].contains("fee"));
    }

    #[test]
    fn entry_rejects_low_daily_turnover() {
        let mut market = healthy_market(now());
        market.volume_usd_24h = 10_000.0; // turnover 0.01
        let decision = evaluate(&market, &LpThresholds::default());
        assert_eq!(decision.action, LpAction::Hold);
        assert!(decision.reasons[0].contains("turnover"));
    }

    #[test]
    fn entry_rejects_low_liquidity() {
        let mut market = healthy_market(now());
        market.liquidity_usd = 100_000.0;
        market.volume_usd_24h = 30_000.0; // turnover 0.3 and fee 27.375% would pass
        let decision = evaluate(&market, &LpThresholds::default());
        assert_eq!(decision.action, LpAction::Hold);
        assert!(decision.reasons[0].contains("liquidity"));
    }

    #[test]
    fn entry_checks_fee_before_stress() {
        let mut market = healthy_market(now());
        market.price_ratio = 2.0; // stress would fail too
        market.volume_usd_24h = 60_000.0; // fee 5.475% fails first
        let decision = evaluate(&market, &LpThresholds::default());
        assert_eq!(decision.action, LpAction::Hold);
        assert!(decision.reasons[0].contains("fee"));
    }

    #[test]
    fn entry_rejects_high_stress_il() {
        let mut market = healthy_market(now());
        market.price_ratio = 2.0; // stress IL at ±25% is ~ -9.6%
        let decision = evaluate(&market, &LpThresholds::default());
        assert_eq!(decision.action, LpAction::Hold);
        assert!(decision.reasons[0].contains("stress"));
    }

    #[test]
    fn entry_rejects_stale_data() {
        let mut market = healthy_market(now());
        market.observed_at = now() - chrono::TimeDelta::hours(3);
        // Stale must beat risk-off and every other reason.
        let decision = evaluate_entry(&market, false, &LpThresholds::default(), now());
        assert_eq!(decision.action, LpAction::NoData);
    }

    #[test]
    fn entry_rejects_risk_off() {
        let decision = evaluate_entry(
            &healthy_market(now()),
            false,
            &LpThresholds::default(),
            now(),
        );
        assert_eq!(decision.action, LpAction::RiskOff);
    }

    #[test]
    fn exit_on_ratio_break() {
        let mut market = healthy_market(now());
        market.price_ratio = 0.79;
        market.volume_usd_24h = 60_000.0; // low fee and streak below: ratio must win
        market.liquidity_usd = 400_000.0;
        // 40 days open so a Review-first bug would show up here.
        let state = position(now(), 1.0, Some(1_000_000.0), 2, 40);
        let decision = evaluate_position(&state, &market, &LpThresholds::default(), now());
        assert_eq!(decision.action, LpAction::Exit);
        assert!(decision.reasons[0].contains("ratio"));
    }

    #[test]
    fn exit_on_two_low_fee_snapshots() {
        let mut market = healthy_market(now());
        market.volume_usd_24h = 30_000.0; // 6.84% APR at 400k liquidity
        market.liquidity_usd = 400_000.0; // collapsed too: fee rule must win
        let state = position(now(), 1.0, Some(1_000_000.0), 2, 5);
        let decision = evaluate_position(&state, &market, &LpThresholds::default(), now());
        assert_eq!(decision.action, LpAction::Exit);
        assert!(decision.reasons[0].contains("fee"));
    }

    #[test]
    fn exit_on_liquidity_collapse() {
        let mut market = healthy_market(now());
        market.liquidity_usd = 400_000.0;
        let state = position(now(), 1.0, Some(1_000_000.0), 0, 5);
        let decision = evaluate_position(&state, &market, &LpThresholds::default(), now());
        assert_eq!(decision.action, LpAction::Exit);
        assert!(decision.reasons[0].contains("liquidity"));
    }

    #[test]
    fn position_no_data_when_stale() {
        let mut market = healthy_market(now());
        market.price_ratio = 0.5; // broken ratio and collapsed liquidity too
        market.liquidity_usd = 1_000.0;
        market.observed_at = now() - chrono::TimeDelta::hours(3);
        let state = position(now(), 1.0, Some(1_000_000.0), 2, 40);
        let decision = evaluate_position(&state, &market, &LpThresholds::default(), now());
        assert_eq!(decision.action, LpAction::NoData);
    }

    #[test]
    fn position_review_after_30_days() {
        let state = position(now(), 1.0, Some(1_000_000.0), 0, 30);
        let decision = evaluate_position(
            &state,
            &healthy_market(now()),
            &LpThresholds::default(),
            now(),
        );
        assert_eq!(decision.action, LpAction::Review);
    }

    #[test]
    fn position_holds_when_healthy() {
        let state = position(now(), 1.0, Some(1_000_000.0), 0, 5);
        let decision = evaluate_position(
            &state,
            &healthy_market(now()),
            &LpThresholds::default(),
            now(),
        );
        assert_eq!(decision.action, LpAction::Hold);
        assert!((decision.ratio_dev_pct.unwrap()).abs() < 1e-9);
        assert!(decision.il_pct.unwrap().abs() < 1e-9);
    }
}
