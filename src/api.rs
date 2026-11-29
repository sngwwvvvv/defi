//! Public facade: one `Defi` value wires config, HTTP, and providers together.

use std::sync::Arc;

use chrono::{Datelike, Duration as ChronoDuration, TimeZone, Utc};

use crate::cache::Cache;
use crate::config::{BaseUrls, Config, Keys};
use crate::error::{Error, PoolKind};
use crate::http::HttpClient;
use crate::providers::{
    alchemy::{self, AlchemyTarget},
    bsc_rpc, coingecko,
    coingecko::{CoinListing, CoinMarket, MarketRow, Quote},
    dexpaprika::{self, DexFilter, DexPool, DexToken, DexTokenDetail, PoolFilter},
    llama::{self, PricePoint, Protocol, ProtocolDetail},
    pancakeswap::{self, TokenQuery},
};
use crate::ratelimit::RateLimiter;
use crate::types::{Address, CoinId, Currency, TimeSeries, TokenRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryProvider {
    Auto,
    CoinGecko,
    Alchemy,
}

#[derive(Debug, Clone)]
pub struct HistoryRequest {
    pub coin: CoinId,
    pub vs: Currency,
    pub days: u32,
    pub provider: HistoryProvider,
    pub override_symbol: Option<String>,
    pub override_contract: Option<(String, Address)>,
}

impl HistoryRequest {
    pub fn new(coin: impl Into<String>, vs: impl Into<String>, days: u32) -> Self {
        Self {
            coin: CoinId::new(coin),
            vs: Currency::new(vs),
            days,
            provider: HistoryProvider::Auto,
            override_symbol: None,
            override_contract: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct DexPair {
    pub pair_address: Address,
    pub base: TokenRef,
    pub quote: TokenRef,
    pub reserve_base: u128,
    pub reserve_quote: u128,
    pub base_decimals: u8,
    pub quote_decimals: u8,
    pub price_base_in_quote: f64,
}

pub struct Defi {
    http: HttpClient,
    base: BaseUrls,
    keys: Keys,
}

impl Defi {
    pub fn new(config: Config) -> Result<Self, Error> {
        let cache = Cache::open(config.cache);
        cache.clear_expired();
        cache.set_refresh(config.refresh);
        let http = HttpClient::new(
            config.http,
            RateLimiter::new(config.limits),
            Some(Arc::new(cache)),
        )?;
        Ok(Self {
            http,
            base: config.base,
            keys: config.keys,
        })
    }

    pub async fn protocols(&self) -> Result<Vec<Protocol>, Error> {
        llama::protocols(&self.http, &self.base.llama).await
    }

    pub async fn protocol(&self, slug: &str) -> Result<ProtocolDetail, Error> {
        llama::protocol(&self.http, &self.base.llama, slug).await
    }

    pub async fn chain_tvl(&self, chain: Option<&str>) -> Result<TimeSeries, Error> {
        llama::chain_tvl(&self.http, &self.base.llama, chain).await
    }

    pub async fn legacy_charts(&self) -> Result<TimeSeries, Error> {
        llama::legacy_charts(&self.http, &self.base.llama).await
    }

    pub async fn prices(
        &self,
        keys: &[String],
    ) -> Result<std::collections::HashMap<String, PricePoint>, Error> {
        llama::prices(&self.http, &self.base.llama_coins, keys).await
    }

    pub async fn price_history(
        &self,
        keys: &[String],
        start: chrono::DateTime<Utc>,
        span_days: u32,
    ) -> Result<std::collections::HashMap<String, TimeSeries>, Error> {
        llama::price_chart(
            &self.http,
            &self.base.llama_coins,
            keys,
            start.timestamp(),
            span_days,
        )
        .await
    }

    pub async fn price(&self, ids: &[CoinId], vs: &[Currency]) -> Result<Vec<Quote>, Error> {
        coingecko::price(&self.http, &self.base.coingecko, ids, vs).await
    }

    pub async fn coin_ids(&self) -> Result<Vec<CoinListing>, Error> {
        coingecko::coin_ids(&self.http, &self.base.coingecko).await
    }

    pub async fn coin_markets(&self, page: u32, per_page: u32) -> Result<Vec<CoinMarket>, Error> {
        coingecko::coin_markets(&self.http, &self.base.coingecko, page, per_page).await
    }

    pub async fn exchange_markets(&self, id: &CoinId) -> Result<Vec<MarketRow>, Error> {
        coingecko::exchange_markets(&self.http, &self.base.coingecko, id).await
    }

    pub async fn history(&self, request: &HistoryRequest) -> Result<TimeSeries, Error> {
        let provider = match request.provider {
            HistoryProvider::CoinGecko => HistoryProvider::CoinGecko,
            HistoryProvider::Alchemy => HistoryProvider::Alchemy,
            HistoryProvider::Auto => {
                if request.days <= 365 {
                    HistoryProvider::CoinGecko
                } else {
                    HistoryProvider::Alchemy
                }
            }
        };

        if provider == HistoryProvider::CoinGecko {
            tracing::info!(provider = "coingecko", "history request");
            return coingecko::history(
                &self.http,
                &self.base.coingecko,
                &request.coin,
                &request.vs,
                request.days,
            )
            .await;
        }

        if !request.vs.as_str().eq_ignore_ascii_case("usd") {
            return Err(Error::UnsupportedCurrency {
                provider: "alchemy",
                requested: request.vs.to_string(),
                suggestion: "request 365 days or fewer for non-USD history",
            });
        }
        if request.days == 0 || request.days > 20_000 {
            return Err(Error::Config(format!(
                "history: days must be in 1..=20000, got {}",
                request.days
            )));
        }
        let key = self
            .keys
            .alchemy
            .as_deref()
            .filter(|key| !key.is_empty())
            .ok_or(Error::MissingApiKey {
                provider: "alchemy",
                env_var: "ALCHEMY_API_KEY",
                signup_url: "https://dashboard.alchemy.com/signup",
            })?;

        let listings = if request.override_symbol.is_some() || request.override_contract.is_some() {
            Vec::new()
        } else {
            self.coin_ids().await?
        };
        let target = alchemy_target(
            &request.coin,
            &listings,
            request.override_symbol.as_deref(),
            request
                .override_contract
                .as_ref()
                .map(|(network, address)| (network.as_str(), address)),
        )?;
        // Align to UTC midnight so window bodies are stable and cacheable.
        let now = Utc::now();
        let end = Utc
            .with_ymd_and_hms(now.year(), now.month(), now.day(), 0, 0, 0)
            .single()
            .unwrap_or(now);
        let start = end - ChronoDuration::days(i64::from(request.days));
        tracing::info!(provider = "alchemy", "history request");
        alchemy::historical_range(&self.http, &self.base.alchemy, key, &target, start, end).await
    }

    pub async fn curated_tokens(&self) -> Result<Vec<TokenRef>, Error> {
        pancakeswap::curated_tokens(&self.http, &self.base.pancakeswap_tokens).await
    }

    pub async fn resolve_token(&self, query: &TokenQuery) -> Result<TokenRef, Error> {
        pancakeswap::resolve(&self.curated_tokens().await?, query)
    }

    /// BSC RPC access for server jobs; vendor calls never start here.
    #[cfg(feature = "server")]
    pub(crate) fn bsc_rpc(&self) -> (&HttpClient, &[String]) {
        (&self.http, &self.base.bsc_rpcs)
    }

    pub async fn dex_tokens(&self, filter: &DexFilter, all: bool) -> Result<Vec<DexToken>, Error> {
        let mut rows = dexpaprika::tokens(
            &self.http,
            &self.base.dexpaprika,
            filter,
            all,
            self.keys.dexpaprika.as_deref(),
        )
        .await?;
        if let Some(bnb) = self.bnb_price_usd().await {
            for row in &mut rows {
                row.price_bnb = row.price_usd.map(|price| price / bnb);
            }
        }
        Ok(rows)
    }

    pub async fn dex_pools(&self, filter: &PoolFilter, all: bool) -> Result<Vec<DexPool>, Error> {
        dexpaprika::pools(
            &self.http,
            &self.base.dexpaprika,
            filter,
            all,
            self.keys.dexpaprika.as_deref(),
        )
        .await
    }

    /// Every PancakeSwap V2 pool that holds `token`, for held-pool monitoring.
    pub async fn dex_pools_by_token(&self, token: &Address) -> Result<Vec<DexPool>, Error> {
        dexpaprika::pools_by_token(&self.http, &self.base.dexpaprika, token, "pancakeswap_v2").await
    }

    pub async fn dex_token(&self, address: &Address) -> Result<DexTokenDetail, Error> {
        let mut detail = dexpaprika::token(&self.http, &self.base.dexpaprika, address).await?;
        if let Some(bnb) = self.bnb_price_usd().await {
            detail.token.price_bnb = detail.token.price_usd.map(|price| price / bnb);
        }
        Ok(detail)
    }

    pub async fn dex_pair(&self, base: &Address, quote: &Address) -> Result<DexPair, Error> {
        let factory = Address::parse(bsc_rpc::PANCAKE_V2_FACTORY)?;
        let pair =
            bsc_rpc::get_pair(&self.http, &self.base.bsc_rpcs, &factory, base, quote).await?;

        if pair.is_zero() {
            for (dex, kind) in [
                ("pancakeswap_v3", PoolKind::V3),
                ("pancakeswap_stable", PoolKind::Stable),
            ] {
                let pools =
                    dexpaprika::pools_by_token(&self.http, &self.base.dexpaprika, base, dex)
                        .await?;
                if let Some(pool) = pools
                    .iter()
                    .find(|pool| pool.base == *quote || pool.quote == *quote)
                {
                    return Err(Error::UnsupportedPool {
                        kind,
                        pool_address: Some(pool.pool_address),
                    });
                }
            }
            return Err(Error::NotFound {
                kind: "pair",
                query: format!("{base}/{quote}"),
            });
        }

        let (reserve0, reserve1) =
            bsc_rpc::get_reserves(&self.http, &self.base.bsc_rpcs, &pair).await?;
        // PancakeSwap sorts token0 < token1, so reserves are only in our
        // base/quote order when base < quote.
        let (reserve_base, reserve_quote) = if base.as_bytes() < quote.as_bytes() {
            (reserve0, reserve1)
        } else {
            (reserve1, reserve0)
        };
        if reserve_base == 0 || reserve_quote == 0 {
            return Err(Error::NotFound {
                kind: "pair liquidity",
                query: format!("{base}/{quote}"),
            });
        }
        let base_decimals = bsc_rpc::get_decimals(&self.http, &self.base.bsc_rpcs, base).await?;
        let quote_decimals = bsc_rpc::get_decimals(&self.http, &self.base.bsc_rpcs, quote).await?;
        let price = (reserve_quote as f64 / 10f64.powi(quote_decimals as i32))
            / (reserve_base as f64 / 10f64.powi(base_decimals as i32));
        let token = |address: Address| TokenRef {
            chain: crate::types::Chain::bsc(),
            address,
            symbol: String::new(),
            name: String::new(),
        };
        Ok(DexPair {
            pair_address: pair,
            base: token(*base),
            quote: token(*quote),
            reserve_base,
            reserve_quote,
            base_decimals,
            quote_decimals,
            price_base_in_quote: price,
        })
    }

    /// Wrapped BNB on BSC, priced through DefiLlama. `None` degrades quietly:
    /// a missing BNB price must not hide the token data itself.
    async fn bnb_price_usd(&self) -> Option<f64> {
        let key = "bsc:0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c".to_string();
        let prices = self.prices(std::slice::from_ref(&key)).await.ok()?;
        prices
            .iter()
            .find(|(candidate, _)| candidate.eq_ignore_ascii_case(&key))
            .map(|(_, point)| point.price)
            .filter(|price| price.is_finite() && *price > 0.0)
    }
}

/// Chooses the Alchemy lookup key for a CoinGecko id.
///
/// Order: explicit contract, explicit symbol, platform address, symbol.
/// Duplicate symbols with no platform address are ambiguous, never guessed.
pub fn alchemy_target(
    coin: &CoinId,
    listings: &[CoinListing],
    override_symbol: Option<&str>,
    override_contract: Option<(&str, &Address)>,
) -> Result<AlchemyTarget, Error> {
    if let Some((network, address)) = override_contract {
        return Ok(AlchemyTarget::Contract {
            network: network.to_string(),
            address: *address,
        });
    }
    if let Some(symbol) = override_symbol {
        return Ok(AlchemyTarget::Symbol(symbol.to_uppercase()));
    }

    let listing = listings
        .iter()
        .find(|listing| listing.id == *coin)
        .ok_or_else(|| Error::NotFound {
            kind: "coin",
            query: coin.to_string(),
        })?;

    for platform in ["ethereum", "binance-smart-chain", "base"] {
        if let (Some(network), Some(raw)) = (
            alchemy::network_for_platform(platform),
            listing.platforms.get(platform),
        ) {
            if let Ok(address) = Address::parse(raw) {
                return Ok(AlchemyTarget::Contract {
                    network: network.to_string(),
                    address,
                });
            }
        }
    }

    let same_symbol: Vec<&CoinListing> = listings
        .iter()
        .filter(|other| other.symbol.eq_ignore_ascii_case(&listing.symbol))
        .collect();
    if same_symbol.len() > 1 {
        let candidates = same_symbol
            .iter()
            .map(|other| TokenRef {
                chain: crate::types::Chain::bsc(),
                address: Address::zero(),
                symbol: other.symbol.to_uppercase(),
                name: other.id.to_string(),
            })
            .collect();
        return Err(Error::AmbiguousSymbol {
            symbol: listing.symbol.to_uppercase(),
            candidates,
        });
    }

    Ok(AlchemyTarget::Symbol(listing.symbol.to_uppercase()))
}
