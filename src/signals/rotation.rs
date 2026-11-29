//! Deterministic TVL-momentum rotation rules. Pure: every input arrives as an argument.

use chrono::{DateTime, TimeDelta, Utc};

use crate::signals::Action;
use crate::types::TimeSeries;

#[cfg(any(feature = "server", feature = "backtest"))]
use crate::error::Error;

/// Rotation universe, entry and exit limits. Defaults mirror `config/signals.toml`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct RotationThresholds {
    pub min_tvl_usd: f64,
    pub universe_size: usize,
    pub top_n: usize,
    pub keep_rank: usize,
    pub max_price_7d_pct: f64,
    pub stop_loss_pct: f64,
    pub max_hold_days: i64,
    pub max_data_age_days: i64,
    pub chains: Vec<String>,
    pub excluded_categories: Vec<String>,
}

impl Default for RotationThresholds {
    fn default() -> Self {
        Self {
            min_tvl_usd: 1_000_000.0,
            universe_size: 15,
            top_n: 3,
            keep_rank: 5,
            max_price_7d_pct: 25.0,
            stop_loss_pct: 15.0,
            max_hold_days: 30,
            max_data_age_days: 1,
            chains: vec!["Ethereum".to_string(), "Base".to_string()],
            excluded_categories: ["Stablecoins", "CEX", "Bridge", "Canonical Bridge", "Chain"]
                .map(str::to_string)
                .to_vec(),
        }
    }
}

impl RotationThresholds {
    /// Version tag stored on every signal produced with these limits.
    pub fn version(&self) -> String {
        format!("rotation-v1@{}", env!("DEFI_GIT_SHA"))
    }

    #[cfg(any(feature = "server", feature = "backtest"))]
    pub fn from_toml(text: &str) -> Result<Self, Error> {
        #[derive(serde::Deserialize)]
        struct SignalsFile {
            rotation: RotationThresholds,
        }

        let file: SignalsFile = toml::from_str(text)
            .map_err(|error| Error::Config(format!("signals.toml: {error}")))?;
        Ok(file.rotation)
    }
}

/// One observed state of a protocol in the rotation universe.
#[derive(Debug, Clone, PartialEq)]
pub struct RotationMarket {
    pub slug: String,
    pub in_universe: bool,
    pub tvl_usd: f64,
    pub tvl7_pct: f64,
    pub tvl30_pct: f64,
    pub price_usd: f64,
    pub price7_pct: f64,
    pub price30_pct: f64,
    pub observed_at: DateTime<Utc>,
}

/// A protocol that passed the rules, with its momentum score.
#[derive(Debug, Clone, PartialEq)]
pub struct ScoredMarket {
    pub slug: String,
    pub score: f64,
}

/// Eligible markets ranked by `z(tvl7) + 0.5 * z(tvl30)`, best first.
pub fn score(markets: &[RotationMarket], thresholds: &RotationThresholds) -> Vec<ScoredMarket> {
    let eligible: Vec<&RotationMarket> = markets
        .iter()
        .filter(|market| is_eligible(market, thresholds))
        .collect();
    let z7 = z_scores(eligible.iter().map(|market| market.tvl7_pct));
    let z30 = z_scores(eligible.iter().map(|market| market.tvl30_pct));

    let mut ranked: Vec<(&RotationMarket, f64)> = eligible
        .into_iter()
        .zip(z7.into_iter().zip(z30))
        .map(|(market, (a, b))| (market, a + 0.5 * b))
        .filter(|(_, score)| score.is_finite())
        .collect();
    ranked.sort_by(|(a, score_a), (b, score_b)| {
        score_b
            .total_cmp(score_a)
            .then_with(|| b.tvl_usd.total_cmp(&a.tvl_usd))
            .then_with(|| a.slug.cmp(&b.slug))
    });
    ranked
        .into_iter()
        .map(|(market, score)| ScoredMarket {
            slug: market.slug.clone(),
            score,
        })
        .collect()
}

fn is_eligible(market: &RotationMarket, thresholds: &RotationThresholds) -> bool {
    market.in_universe
        && market.tvl_usd.is_finite()
        && market.tvl_usd > 0.0
        && market.price_usd.is_finite()
        && market.price_usd > 0.0
        && market.tvl7_pct.is_finite()
        && market.tvl30_pct.is_finite()
        && market.price7_pct.is_finite()
        && market.tvl7_pct > 0.0
        && market.tvl30_pct > 0.0
        && market.price7_pct < thresholds.max_price_7d_pct
}

/// Population z-scores; a constant or single-element column scores 0 everywhere.
fn z_scores(values: impl Iterator<Item = f64>) -> Vec<f64> {
    let values: Vec<f64> = values.collect();
    let n = values.len();
    if n < 2 {
        return vec![0.0; n];
    }
    let mean = values.iter().sum::<f64>() / n as f64;
    let sd = (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
    if sd == 0.0 {
        return vec![0.0; n];
    }
    values.iter().map(|v| (v - mean) / sd).collect()
}

/// An open rotation position as recorded by the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct RotationHolding {
    pub slug: String,
    pub entry_price_usd: Option<f64>,
    pub opened_at: DateTime<Utc>,
}

/// A holding the plan wants closed, or cannot judge, with the rule that decided it.
#[derive(Debug, Clone, PartialEq)]
pub struct RotationExit {
    pub slug: String,
    pub action: Action,
    pub reasons: Vec<String>,
}

/// Ranked candidates plus the entry, hold and exit decisions for one rotation run.
#[derive(Debug, Clone, PartialEq)]
pub struct RotationPlan {
    pub ranked: Vec<ScoredMarket>,
    pub entries: Vec<String>,
    pub holds: Vec<String>,
    pub exits: Vec<RotationExit>,
}

/// Entries and exits for the current holdings. Exit rules are checked in order; the first hit wins.
pub fn plan(
    markets: &[RotationMarket],
    holdings: &[RotationHolding],
    risk_on: bool,
    thresholds: &RotationThresholds,
    now: DateTime<Utc>,
) -> RotationPlan {
    let fresh: Vec<RotationMarket> = markets
        .iter()
        .filter(|market| is_fresh(market, thresholds, now))
        .cloned()
        .collect();
    let ranked = score(&fresh, thresholds);

    let mut holds = Vec::new();
    let mut exits = Vec::new();
    for holding in holdings {
        match judge(holding, markets, &ranked, thresholds, now) {
            Some(exit) => exits.push(exit),
            None => holds.push(holding.slug.clone()),
        }
    }

    let slots = thresholds.top_n.saturating_sub(holds.len());
    let entries = if risk_on {
        ranked
            .iter()
            .map(|scored| scored.slug.as_str())
            .filter(|slug| !holdings.iter().any(|holding| holding.slug == *slug))
            .take(slots)
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };

    RotationPlan {
        ranked,
        entries,
        holds,
        exits,
    }
}

fn is_fresh(market: &RotationMarket, thresholds: &RotationThresholds, now: DateTime<Utc>) -> bool {
    (now - market.observed_at).num_days() <= thresholds.max_data_age_days
}

fn judge(
    holding: &RotationHolding,
    markets: &[RotationMarket],
    ranked: &[ScoredMarket],
    thresholds: &RotationThresholds,
    now: DateTime<Utc>,
) -> Option<RotationExit> {
    let exit = |action: Action, reason: String| {
        Some(RotationExit {
            slug: holding.slug.clone(),
            action,
            reasons: vec![reason],
        })
    };

    let Some(market) = markets.iter().find(|market| market.slug == holding.slug) else {
        return exit(Action::NoData, "no market data".to_string());
    };
    if !is_fresh(market, thresholds, now) {
        let age = (now - market.observed_at).num_days();
        return exit(Action::NoData, format!("data is {age} days old"));
    }
    if market.tvl7_pct < 0.0 {
        return exit(
            Action::Exit,
            format!("tvl7 turned negative ({:.1}%)", market.tvl7_pct),
        );
    }
    let Some(entry) = holding
        .entry_price_usd
        .filter(|price| price.is_finite() && *price > 0.0)
    else {
        return exit(Action::NoData, "no entry price recorded".to_string());
    };
    if market.price_usd <= entry * (1.0 - thresholds.stop_loss_pct / 100.0) {
        let drop = (1.0 - market.price_usd / entry) * 100.0;
        return exit(
            Action::Exit,
            format!(
                "stop loss: price {:.2} vs entry {:.2} (-{:.1}%)",
                market.price_usd, entry, drop
            ),
        );
    }
    let held_days = (now - holding.opened_at).num_days();
    if held_days >= thresholds.max_hold_days {
        return exit(
            Action::Exit,
            format!("held {held_days} days (max {})", thresholds.max_hold_days),
        );
    }
    if !market.in_universe {
        return exit(Action::Exit, "left universe".to_string());
    }
    match ranked.iter().position(|scored| scored.slug == holding.slug) {
        Some(index) if index < thresholds.keep_rank => None,
        Some(index) => exit(
            Action::Exit,
            format!("rank {} outside top {}", index + 1, thresholds.keep_rank),
        ),
        None => exit(
            Action::Exit,
            format!("not ranked, outside top {}", thresholds.keep_rank),
        ),
    }
}

/// Last point at or before `at`.
pub fn value_at(series: &TimeSeries, at: DateTime<Utc>) -> Option<f64> {
    series
        .points()
        .iter()
        .rev()
        .find(|point| point.ts <= at)
        .map(|point| point.value)
}

/// Percent change from `before` to `now`; `None` for non-finite input or a non-positive base.
pub fn pct_change(now: f64, before: f64) -> Option<f64> {
    if !now.is_finite() || !before.is_finite() || before <= 0.0 {
        return None;
    }
    let pct = (now - before) / before * 100.0;
    pct.is_finite().then_some(pct)
}

/// Risk-on when the latest whole-chain TVL beats its value 30 days before `at`.
/// Missing or short history is risk-off.
pub fn regime_risk_on(chain_tvl: &TimeSeries, at: DateTime<Utc>) -> bool {
    let (Some(last), Some(base)) = (
        chain_tvl.last(),
        value_at(chain_tvl, at - TimeDelta::days(30)),
    ) else {
        return false;
    };
    last.value.is_finite() && base.is_finite() && last.value > base
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Point;
    use chrono::{DateTime, TimeZone, Utc};

    fn now() -> DateTime<Utc> {
        Utc.timestamp_opt(1_700_000_000, 0).unwrap()
    }

    fn market(slug: &str, tvl7: f64, tvl30: f64, price7: f64) -> RotationMarket {
        RotationMarket {
            slug: slug.to_string(),
            in_universe: true,
            tvl_usd: 100e6,
            tvl7_pct: tvl7,
            tvl30_pct: tvl30,
            price_usd: 10.0,
            price7_pct: price7,
            price30_pct: 0.0,
            observed_at: now(),
        }
    }

    #[cfg(any(feature = "server", feature = "backtest"))]
    #[test]
    fn thresholds_load_from_toml_and_defaults_match_spec() {
        let t = RotationThresholds::from_toml(include_str!("../../config/signals.toml")).unwrap();
        assert_eq!(t.min_tvl_usd, 1_000_000.0);
        assert_eq!(t.universe_size, 15);
        assert_eq!(t.top_n, 3);
        assert_eq!(t.keep_rank, 5);
        assert_eq!(t.max_price_7d_pct, 25.0);
        assert_eq!(t.stop_loss_pct, 15.0);
        assert_eq!(t.max_hold_days, 30);
        assert_eq!(t.max_data_age_days, 1);
        assert_eq!(t.chains, ["Ethereum", "Base"]);
        assert_eq!(
            t.excluded_categories,
            ["Stablecoins", "CEX", "Bridge", "Canonical Bridge", "Chain"]
        );
        assert_eq!(t, RotationThresholds::default());
    }

    #[test]
    fn candidates_require_positive_tvl_growth_and_a_cool_price() {
        let markets = vec![
            market("a", 10.0, 20.0, 0.0),
            market("b", -1.0, 20.0, 0.0),
            market("c", 10.0, -1.0, 0.0),
            market("d", 10.0, 20.0, 25.0),
        ];
        let ranked = score(&markets, &RotationThresholds::default());
        assert_eq!(
            ranked.iter().map(|s| s.slug.as_str()).collect::<Vec<_>>(),
            ["a"]
        );
    }

    #[test]
    fn score_is_z7_plus_half_z30() {
        let markets = vec![market("a", 10.0, 10.0, 0.0), market("b", 20.0, 30.0, 0.0)];
        let ranked = score(&markets, &RotationThresholds::default());
        assert_eq!(ranked[0].slug, "b");
        assert!((ranked[0].score - 1.5).abs() < 1e-9);
        assert!((ranked[1].score + 1.5).abs() < 1e-9);
    }

    #[test]
    fn equal_scores_rank_by_tvl_then_slug() {
        // Same growth => z of both columns is 0; the larger TVL wins, then the slug.
        let mut a = market("a", 10.0, 10.0, 0.0);
        a.tvl_usd = 200e6;
        let mut b = market("b", 10.0, 10.0, 0.0);
        b.tvl_usd = 100e6;
        let ranked = score(&[b.clone(), a.clone()], &RotationThresholds::default());
        assert_eq!(ranked[0].slug, "a");
        assert_eq!(ranked[1].slug, "b");
    }

    #[test]
    fn non_finite_inputs_never_enter_the_ranking() {
        let mut broken = market("broken", 10.0, 10.0, 0.0);
        broken.price_usd = f64::NAN;
        let ranked = score(
            &[broken, market("ok", 10.0, 10.0, 0.0)],
            &RotationThresholds::default(),
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].slug, "ok");
    }

    #[test]
    fn value_at_uses_the_last_point_at_or_before() {
        let series = TimeSeries::new(vec![
            Point {
                ts: now() - chrono::Duration::days(10),
                value: 1.0,
            },
            Point {
                ts: now() - chrono::Duration::days(3),
                value: 2.0,
            },
            Point {
                ts: now(),
                value: 3.0,
            },
        ]);
        assert_eq!(
            value_at(&series, now() - chrono::Duration::days(5)),
            Some(1.0)
        );
        assert_eq!(
            value_at(&series, now() - chrono::Duration::days(3)),
            Some(2.0)
        );
        assert_eq!(value_at(&series, now() - chrono::Duration::days(11)), None);
    }

    #[test]
    fn pct_change_is_hundred_based() {
        assert_eq!(pct_change(110.0, 100.0), Some(10.0));
        assert_eq!(pct_change(90.0, 100.0), Some(-10.0));
        assert_eq!(pct_change(1.0, 0.0), None);
        assert_eq!(pct_change(f64::NAN, 1.0), None);
    }

    #[test]
    fn regime_is_the_last_value_against_thirty_days_earlier() {
        let points = |a: f64, b: f64, c: f64| {
            TimeSeries::new(vec![
                Point {
                    ts: now() - chrono::Duration::days(40),
                    value: a,
                },
                Point {
                    ts: now() - chrono::Duration::days(30),
                    value: b,
                },
                Point {
                    ts: now(),
                    value: c,
                },
            ])
        };
        assert!(regime_risk_on(&points(100.0, 80.0, 90.0), now()));
        assert!(!regime_risk_on(&points(100.0, 95.0, 90.0), now()));
        assert!(!regime_risk_on(&TimeSeries::new(Vec::new()), now()));
        assert!(!regime_risk_on(
            &TimeSeries::new(vec![Point {
                ts: now(),
                value: 90.0
            }]),
            now()
        ));
    }

    fn holding(slug: &str, entry: f64, days_open: i64) -> RotationHolding {
        RotationHolding {
            slug: slug.to_string(),
            entry_price_usd: Some(entry),
            opened_at: now() - chrono::Duration::days(days_open),
        }
    }

    fn ranks() -> Vec<RotationMarket> {
        [
            ("a", 60.0),
            ("b", 50.0),
            ("c", 40.0),
            ("d", 30.0),
            ("e", 20.0),
            ("f", 10.0),
        ]
        .iter()
        .map(|(slug, tvl7)| market(slug, *tvl7, 10.0, 0.0))
        .collect()
    }

    #[test]
    fn entries_are_the_top_three_not_already_held() {
        let report = plan(
            &ranks(),
            &[holding("a", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.entries, ["b", "c"]);
        assert!(report.exits.is_empty());
    }

    #[test]
    fn a_held_candidate_inside_the_top_five_is_kept() {
        let report = plan(
            &ranks(),
            &[holding("d", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.holds, ["d"]);
        assert!(report.exits.is_empty());
        assert_eq!(report.entries, ["a", "b"]);
    }

    #[test]
    fn three_holds_leave_no_entry_slots() {
        let holdings = [
            holding("a", 10.0, 1),
            holding("b", 10.0, 1),
            holding("c", 10.0, 1),
        ];
        let report = plan(
            &ranks(),
            &holdings,
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.holds, ["a", "b", "c"]);
        assert!(report.entries.is_empty());
    }

    #[test]
    fn tvl7_beats_stop_loss_when_both_fire() {
        let mut markets = ranks();
        markets[0].price_usd = 8.0;
        markets[0].tvl7_pct = -1.0;
        let report = plan(
            &markets,
            &[holding("a", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::Exit);
        assert!(report.exits[0].reasons[0].contains("tvl7"));
    }

    #[test]
    fn stop_loss_beats_max_hold() {
        let mut markets = ranks();
        markets[0].price_usd = 8.0;
        let report = plan(
            &markets,
            &[holding("a", 10.0, 30)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::Exit);
        assert!(report.exits[0].reasons[0].contains("stop"));
    }

    #[test]
    fn tvl7_beats_a_missing_entry_price() {
        let mut markets = ranks();
        markets[0].tvl7_pct = -1.0;
        let holdings = [RotationHolding {
            slug: "a".into(),
            entry_price_usd: None,
            opened_at: now(),
        }];
        let report = plan(
            &markets,
            &holdings,
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::Exit);
        assert!(report.exits[0].reasons[0].contains("tvl7"));
    }

    #[test]
    fn a_held_candidate_outside_the_top_five_exits() {
        let report = plan(
            &ranks(),
            &[holding("f", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits.len(), 1);
        assert_eq!(report.exits[0].action, Action::Exit);
        assert!(report.exits[0].reasons[0].contains("rank"));
    }

    #[test]
    fn a_holding_that_left_the_universe_exits() {
        let mut markets = ranks();
        markets[5].in_universe = false; // "f" fell below the TVL floor
        let report = plan(
            &markets,
            &[holding("f", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::Exit);
        assert!(report.exits[0].reasons[0].contains("universe"));
    }

    #[test]
    fn risk_off_suppresses_entries_but_keeps_exits() {
        let report = plan(
            &ranks(),
            &[holding("f", 10.0, 1)],
            false,
            &RotationThresholds::default(),
            now(),
        );
        assert!(report.entries.is_empty());
        assert_eq!(report.exits.len(), 1);
    }

    #[test]
    fn tvl_turn_negative_exits_before_the_rank_rule() {
        let mut markets = ranks();
        markets[0].tvl7_pct = -1.0; // "a" is held and would otherwise rank first
        let report = plan(
            &markets,
            &[holding("a", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::Exit);
        assert!(report.exits[0].reasons[0].contains("tvl7"));
    }

    #[test]
    fn stop_loss_triggers_at_minus_fifteen_percent() {
        let mut markets = ranks();
        markets[0].price_usd = 8.5; // entry 10.0
        let report = plan(
            &markets,
            &[holding("a", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::Exit);
        assert!(report.exits[0].reasons[0].contains("stop"));

        markets[0].price_usd = 8.6;
        let report = plan(
            &markets,
            &[holding("a", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert!(report.exits.is_empty());
        assert_eq!(report.holds, ["a"]);
    }

    #[test]
    fn max_holding_period_exits() {
        let report = plan(
            &ranks(),
            &[holding("a", 10.0, 30)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::Exit);
        assert!(report.exits[0].reasons[0].contains("held"));
    }

    #[test]
    fn stale_market_is_no_data_not_an_entry() {
        let mut markets = ranks();
        for market in &mut markets {
            market.observed_at = now() - chrono::Duration::days(2);
        }
        let report = plan(&markets, &[], true, &RotationThresholds::default(), now());
        assert!(report.entries.is_empty());
        assert!(report.ranked.is_empty());

        let report = plan(
            &markets,
            &[holding("a", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::NoData);
        assert!(report.exits[0].reasons[0].contains("old"));
    }

    #[test]
    fn holding_without_market_data_is_no_data() {
        let report = plan(
            &ranks(),
            &[holding("gone", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].slug, "gone");
        assert_eq!(report.exits[0].action, Action::NoData);
    }

    #[test]
    fn holding_without_entry_price_is_no_data() {
        let report = plan(
            &ranks(),
            &[holding("a", 10.0, 1)],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert!(report.exits.is_empty());

        let report = plan(
            &ranks(),
            &[RotationHolding {
                slug: "a".into(),
                entry_price_usd: None,
                opened_at: now(),
            }],
            true,
            &RotationThresholds::default(),
            now(),
        );
        assert_eq!(report.exits[0].action, Action::NoData);
        assert!(report.exits[0].reasons[0].contains("entry price"));
    }
}
