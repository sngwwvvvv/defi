//! DexPaprika provider: BSC token and pool search with cursor paging.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::http::HttpClient;
use crate::ratelimit::Provider;
use crate::types::Address;

pub const BASE: &str = "https://api.dexpaprika.com";
const PROVIDER: &str = "dexpaprika";
const TTL_BULK: Duration = Duration::from_secs(600);
const TTL_TOKEN: Duration = Duration::from_secs(300);
const SIGNUP: &str = "https://console.dexpaprika.com";
const ENV_VAR: &str = "DEXPAPRIKA_API_KEY";
const MAX_LIMIT: u32 = 100;
const MAX_PAGES: u32 = 500;

#[derive(Debug, Clone)]
pub struct DexFilter {
    pub dex: Option<String>,
    pub limit: u32,
}

#[derive(Debug, Clone)]
pub struct PoolFilter {
    pub dex: Option<String>,
    pub limit: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct DexToken {
    pub address: Address,
    pub name: Option<String>,
    pub symbol: Option<String>,
    pub price_usd: Option<f64>,
    pub liquidity_usd: Option<f64>,
    pub volume_usd_24h: Option<f64>,
    pub pools: Option<u32>,
    pub price_bnb: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DexTokenDetail {
    pub token: DexToken,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DexPool {
    pub pool_address: Address,
    pub dex: String,
    pub base: Address,
    pub quote: Address,
    pub price_usd: Option<f64>,
    pub liquidity_usd: Option<f64>,
    pub volume_usd_24h: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(bound = "T: serde::de::DeserializeOwned")]
struct RawPage<T> {
    results: Vec<T>,
    #[serde(default)]
    has_next_page: bool,
    #[serde(default)]
    next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawTokenRow {
    address: String,
    #[serde(default)]
    price_usd: Option<f64>,
    #[serde(default)]
    volume_usd_24h: Option<f64>,
    #[serde(default)]
    liquidity_usd: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct RawPoolRow {
    id: String,
    #[serde(default)]
    dex_id: String,
    #[serde(default)]
    price_usd: Option<f64>,
    #[serde(default)]
    liquidity_usd: Option<f64>,
    #[serde(default)]
    volume_usd_24h: Option<f64>,
    #[serde(default)]
    tokens: Vec<RawPoolToken>,
}

#[derive(Debug, Deserialize)]
struct RawPoolToken {
    id: String,
}

#[derive(Debug, Deserialize)]
struct RawTokenDetail {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    symbol: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    summary: Option<RawSummary>,
}

#[derive(Debug, Deserialize)]
struct RawSummary {
    #[serde(default)]
    price_usd: Option<f64>,
    #[serde(default)]
    liquidity_usd: Option<f64>,
    #[serde(default)]
    pools: Option<u32>,
    #[serde(default, rename = "24h")]
    day: Option<RawDay>,
}

#[derive(Debug, Deserialize)]
struct RawDay {
    #[serde(default)]
    volume_usd: Option<f64>,
}

fn address(raw: &str) -> Result<Address, Error> {
    Address::parse(raw).map_err(|_| Error::Data {
        provider: PROVIDER,
        message: format!("invalid token address {raw:?}"),
    })
}

fn auth_headers(key: Option<&str>) -> Vec<(&'static str, String)> {
    match key {
        Some(value) if !value.is_empty() => vec![("authorization", value.to_string())],
        _ => Vec::new(),
    }
}

fn limit_of(limit: u32) -> String {
    limit.clamp(1, MAX_LIMIT).to_string()
}

fn token_from_row(row: RawTokenRow) -> Result<DexToken, Error> {
    Ok(DexToken {
        address: address(&row.address)?,
        name: None,
        symbol: None,
        price_usd: row.price_usd,
        liquidity_usd: row.liquidity_usd,
        volume_usd_24h: row.volume_usd_24h,
        pools: None,
        price_bnb: None,
    })
}

fn pool_from_row(row: RawPoolRow) -> Result<Option<DexPool>, Error> {
    let mut tokens = row.tokens.into_iter();
    let (Some(base), Some(quote)) = (tokens.next(), tokens.next()) else {
        return Ok(None);
    };
    Ok(Some(DexPool {
        pool_address: address(&row.id)?,
        dex: row.dex_id,
        base: address(&base.id)?,
        quote: address(&quote.id)?,
        price_usd: row.price_usd,
        liquidity_usd: row.liquidity_usd,
        volume_usd_24h: row.volume_usd_24h,
    }))
}

pub async fn tokens(
    client: &HttpClient,
    base: &str,
    filter: &DexFilter,
    all: bool,
    key: Option<&str>,
) -> Result<Vec<DexToken>, Error> {
    if all && key.map(str::is_empty).unwrap_or(true) {
        return Err(Error::MissingApiKey {
            provider: PROVIDER,
            env_var: ENV_VAR,
            signup_url: SIGNUP,
        });
    }
    let headers = auth_headers(key);
    let url = format!("{base}/networks/bsc/tokens/search");
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 1u32;
    loop {
        let mut query = vec![
            ("limit", limit_of(filter.limit)),
            ("order_by", "volume_usd_24h".to_string()),
            ("sort", "desc".to_string()),
        ];
        if let Some(dex) = filter.dex.as_ref() {
            query.push(("dex_name", dex.clone()));
        }
        if let Some(cursor) = cursor.as_ref() {
            query.push(("cursor", cursor.clone()));
        }
        let page: RawPage<RawTokenRow> = client
            .get_json_with(Provider::DexPaprika, &url, &query, &headers, Some(TTL_BULK))
            .await?;
        for row in page.results {
            out.push(token_from_row(row)?);
        }
        if !all || !page.has_next_page {
            break;
        }
        if pages >= MAX_PAGES {
            tracing::warn!(
                provider = PROVIDER,
                "cursor paging stopped at {MAX_PAGES} pages"
            );
            break;
        }
        pages += 1;
        match page.next_cursor.filter(|c| !c.is_empty()) {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(out)
}

pub async fn pools(
    client: &HttpClient,
    base: &str,
    filter: &PoolFilter,
    all: bool,
    key: Option<&str>,
) -> Result<Vec<DexPool>, Error> {
    if all && key.map(str::is_empty).unwrap_or(true) {
        return Err(Error::MissingApiKey {
            provider: PROVIDER,
            env_var: ENV_VAR,
            signup_url: SIGNUP,
        });
    }
    let headers = auth_headers(key);
    let url = format!("{base}/networks/bsc/pools/search");
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 1u32;
    loop {
        let mut query = vec![
            ("limit", limit_of(filter.limit)),
            ("order_by", "volume_usd_24h".to_string()),
            ("sort", "desc".to_string()),
        ];
        if let Some(dex) = filter.dex.as_ref() {
            query.push(("dex_name", dex.clone()));
        }
        if let Some(cursor) = cursor.as_ref() {
            query.push(("cursor", cursor.clone()));
        }
        let page: RawPage<RawPoolRow> = client
            .get_json_with(Provider::DexPaprika, &url, &query, &headers, Some(TTL_BULK))
            .await?;
        for row in page.results {
            if let Some(pool) = pool_from_row(row)? {
                // A pool with no USD price or liquidity cannot be compared or
                // ranked in USD, so it is not part of the public pool list.
                if pool.price_usd.is_none() || pool.liquidity_usd.is_none() {
                    continue;
                }
                out.push(pool);
            }
        }
        if !all || !page.has_next_page {
            break;
        }
        if pages >= MAX_PAGES {
            tracing::warn!(
                provider = PROVIDER,
                "cursor paging stopped at {MAX_PAGES} pages"
            );
            break;
        }
        pages += 1;
        match page.next_cursor.filter(|c| !c.is_empty()) {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(out)
}

pub async fn token(
    client: &HttpClient,
    base: &str,
    addr: &Address,
) -> Result<DexTokenDetail, Error> {
    let raw: RawTokenDetail = client
        .get_json_with(
            Provider::DexPaprika,
            &format!("{base}/networks/bsc/tokens/{addr}"),
            &[],
            &[],
            Some(TTL_TOKEN),
        )
        .await?;
    let summary = raw.summary;
    let token = DexToken {
        address: address(&raw.id)?,
        name: raw.name,
        symbol: raw.symbol,
        price_usd: summary.as_ref().and_then(|s| s.price_usd),
        liquidity_usd: summary.as_ref().and_then(|s| s.liquidity_usd),
        volume_usd_24h: summary
            .as_ref()
            .and_then(|s| s.day.as_ref())
            .and_then(|d| d.volume_usd),
        pools: summary.as_ref().and_then(|s| s.pools),
        price_bnb: None,
    };
    Ok(DexTokenDetail {
        token,
        description: raw.description,
    })
}

pub async fn pools_by_token(
    client: &HttpClient,
    base: &str,
    address: &Address,
    dex: &str,
) -> Result<Vec<DexPool>, Error> {
    let query = vec![
        ("limit", limit_of(MAX_LIMIT)),
        ("token_address", address.to_string()),
        ("dex_name", dex.to_string()),
    ];
    let page: RawPage<RawPoolRow> = client
        .get_json_with(
            Provider::DexPaprika,
            &format!("{base}/networks/bsc/pools/search"),
            &query,
            &[],
            Some(TTL_BULK),
        )
        .await?;
    let mut out = Vec::new();
    for row in page.results {
        if let Some(pool) = pool_from_row(row)? {
            out.push(pool);
        }
    }
    Ok(out)
}
