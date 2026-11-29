//! Rotation universe: parent-grouped protocols ranked by TVL, scoped to the configured chains.

use std::collections::HashMap;

use crate::api::Defi;
use crate::error::Error;
use crate::providers::coingecko::CoinListing;
use crate::providers::llama::{sum_chain_tvl, ProtocolDetail};
use crate::signals::rotation::RotationThresholds;

#[derive(Debug, Clone)]
pub struct UniverseEntry {
    pub slug: String,
    pub name: String,
    pub gecko_id: String,
    pub category: Option<String>,
    pub chains: Vec<String>,
    pub tvl_usd: f64,
    pub mcap_usd: Option<f64>,
    pub detail: ProtocolDetail,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Skipped {
    pub slug: String,
    pub reason: String,
}

struct Group {
    slug: String,
    name: String,
    category: Option<String>,
    gecko_id: Option<String>,
    tvl: f64,
}

/// Selects the rotation universe. The cap on `universe_size` applies to aggregate TVL
/// before any `/protocol/{slug}` fetch, so a group failing the chain-scope floor keeps
/// its slot for that run.
pub async fn rotation(
    defi: &Defi,
    thresholds: &RotationThresholds,
) -> Result<(Vec<UniverseEntry>, Vec<Skipped>), Error> {
    let mut groups = group_protocols(defi.protocols().await?);
    groups.retain(|group| {
        !group.category.as_deref().is_some_and(|category| {
            thresholds
                .excluded_categories
                .iter()
                .any(|excluded| excluded.eq_ignore_ascii_case(category))
        }) && group.tvl >= thresholds.min_tvl_usd
    });
    groups.sort_by(|a, b| b.tvl.total_cmp(&a.tvl).then_with(|| a.slug.cmp(&b.slug)));
    groups.truncate(thresholds.universe_size);

    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    let mut coins: Option<Vec<CoinListing>> = None;
    let mut coins_failed = false;
    for group in groups {
        let skip = |reason: String| Skipped {
            slug: group.slug.clone(),
            reason,
        };
        let detail = match defi.protocol(&group.slug).await {
            Ok(detail) => detail,
            Err(error) => {
                skipped.push(skip(format!("detail fetch failed: {error}")));
                continue;
            }
        };
        let Some(chain_tvl) = sum_chain_tvl(&detail, &thresholds.chains) else {
            skipped.push(skip("no configured chain TVL".to_string()));
            continue;
        };
        let tvl_usd = chain_tvl.last().map_or(0.0, |point| point.value);
        if tvl_usd < thresholds.min_tvl_usd {
            skipped.push(skip("below TVL floor".to_string()));
            continue;
        }
        let gecko_id =
            match non_empty(detail.meta.gecko_id.as_deref()).or_else(|| group.gecko_id.clone()) {
                Some(id) => id,
                None => {
                    if coins.is_none() && !coins_failed {
                        match defi.coin_ids().await {
                            Ok(listing) => coins = Some(listing),
                            Err(_) => coins_failed = true,
                        }
                    }
                    let Some(listing) = coins.as_deref() else {
                        skipped.push(skip("coin list unavailable".to_string()));
                        continue;
                    };
                    match match_symbol(listing, detail.meta.symbol.as_deref(), &group.slug) {
                        Some(id) => id,
                        None => {
                            skipped.push(skip("token unresolved".to_string()));
                            continue;
                        }
                    }
                }
            };
        let chains = thresholds
            .chains
            .iter()
            .filter(|wanted| {
                detail
                    .chain_tvls
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case(wanted))
            })
            .cloned()
            .collect();
        entries.push(UniverseEntry {
            name: if detail.meta.name.is_empty() {
                group.name.clone()
            } else {
                detail.meta.name.clone()
            },
            slug: group.slug.clone(),
            gecko_id,
            category: group.category.clone(),
            chains,
            tvl_usd,
            mcap_usd: detail.meta.mcap,
            detail,
        });
    }
    Ok((entries, skipped))
}

fn group_protocols(rows: Vec<crate::providers::llama::Protocol>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let Some(slug) = non_empty(row.slug.as_deref()) else {
            continue;
        };
        let key = match non_empty(row.parent_protocol.as_deref()) {
            Some(parent) => parent
                .strip_prefix("parent#")
                .unwrap_or(&parent)
                .to_string(),
            None => slug,
        };
        let at = *index.entry(key.clone()).or_insert_with(|| {
            groups.push(Group {
                slug: key,
                name: row.name.clone(),
                category: None,
                gecko_id: None,
                tvl: 0.0,
            });
            groups.len() - 1
        });
        let group = &mut groups[at];
        if group.category.is_none() {
            group.category = row.category.clone();
        }
        if group.gecko_id.is_none() {
            group.gecko_id = non_empty(row.gecko_id.as_deref());
        }
        group.tvl += row.tvl.unwrap_or(0.0);
    }
    groups
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value.filter(|v| !v.is_empty()).map(str::to_string)
}

fn match_symbol(coins: &[CoinListing], symbol: Option<&str>, slug: &str) -> Option<String> {
    let symbol = symbol.filter(|s| !s.is_empty())?;
    let candidates: Vec<&str> = coins
        .iter()
        .filter(|coin| coin.symbol.eq_ignore_ascii_case(symbol))
        .map(|coin| coin.id.as_str())
        .collect();
    candidates
        .iter()
        .find(|id| **id == slug)
        .or_else(|| candidates.iter().find(|id| id.starts_with(slug)))
        .or(match candidates.as_slice() {
            [only] => Some(only),
            _ => None,
        })
        .map(|id| (*id).to_string())
}
