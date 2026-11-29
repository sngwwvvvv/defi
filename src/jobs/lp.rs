//! LP candidate discovery from DexPaprika and exact PancakeSwap V2 snapshots.

use std::collections::HashSet;

use chrono::{DateTime, Utc};

use crate::api::Defi;
use crate::error::Error;
use crate::providers::bsc_rpc;
use crate::providers::dexpaprika::{DexPool, PoolFilter};
use crate::signals::lp::{fee_apr_pct, LpThresholds};
use crate::store::pools::PoolSnapshot;
use crate::types::Address;

const PANCAKE_V2: &str = "pancakeswap_v2";
const MAX_CANDIDATES: usize = 10;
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
