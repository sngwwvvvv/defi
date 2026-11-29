//! CoinGecko provider: spot prices, coin lists, markets, and <=365d history.

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::http::HttpClient;
use crate::ratelimit::Provider;
use crate::types::{CoinId, Currency, Point, TimeSeries};

pub const BASE: &str = "https://api.coingecko.com/api/v3";

const TTL_PRICE: Duration = Duration::from_secs(60);
const TTL_LIST: Duration = Duration::from_secs(24 * 3600);
const TTL_MARKETS: Duration = Duration::from_secs(300);
const TTL_HISTORY: Duration = Duration::from_secs(24 * 3600);
const PROVIDER: &str = "coingecko";

#[derive(Debug, Clone, Serialize)]
pub struct Quote {
    pub coin: CoinId,
    pub currency: Currency,
    pub price: f64,
    pub provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoinListing {
    pub id: CoinId,
    pub symbol: String,
    pub name: String,
    #[serde(default)]
    pub platforms: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CoinMarket {
    pub id: CoinId,
    pub symbol: String,
    pub name: String,
    #[serde(default)]
    pub current_price: Option<f64>,
    #[serde(default)]
    pub market_cap: Option<f64>,
    #[serde(default)]
    pub market_cap_rank: Option<u32>,
    #[serde(default)]
    pub total_volume: Option<f64>,
    #[serde(default)]
    pub price_change_percentage_24h: Option<f64>,
    #[serde(default)]
    pub last_updated: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MarketRow {
    pub exchange: String,
    pub base: String,
    pub target: String,
    pub last: f64,
    pub volume: f64,
    pub spread: Option<f64>,
    pub volume_usd: f64,
    pub price_usd: f64,
    pub trust_score: Option<String>,
    pub timestamp: DateTime<Utc>,
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(bytes).map_err(|source| Error::Decode {
        provider: PROVIDER,
        source,
        snippet: snippet(bytes),
    })
}

fn snippet(bytes: &[u8]) -> String {
    let end = bytes.len().min(200);
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

#[derive(Debug, Deserialize)]
struct RawTicker {
    base: String,
    target: String,
    last: f64,
    volume: f64,
    #[serde(default)]
    bid_ask_spread_percentage: Option<f64>,
    #[serde(default)]
    converted_last: BTreeMap<String, f64>,
    #[serde(default)]
    converted_volume: BTreeMap<String, f64>,
    timestamp: DateTime<Utc>,
    #[serde(default)]
    trust_score: Option<String>,
    market: RawMarket,
}

#[derive(Debug, Deserialize)]
struct RawMarket {
    name: String,
}

#[derive(Debug, Deserialize)]
struct RawTickers {
    #[serde(default)]
    tickers: Vec<RawTicker>,
}

#[derive(Debug, Deserialize)]
struct RawChart {
    #[serde(default)]
    prices: Vec<(i64, f64)>,
}

pub fn parse_price(bytes: &[u8]) -> Result<Vec<Quote>, Error> {
    let raw: BTreeMap<String, BTreeMap<String, f64>> = decode(bytes)?;
    let mut quotes = Vec::new();
    for (coin, by_currency) in raw {
        for (currency, price) in by_currency {
            quotes.push(Quote {
                coin: CoinId::new(coin.clone()),
                currency: Currency::new(currency),
                price,
                provider: PROVIDER.to_string(),
            });
        }
    }
    Ok(quotes)
}

pub fn parse_coin_list(bytes: &[u8]) -> Result<Vec<CoinListing>, Error> {
    decode(bytes)
}

pub fn parse_coin_markets(bytes: &[u8]) -> Result<Vec<CoinMarket>, Error> {
    decode(bytes)
}

pub fn parse_tickers(bytes: &[u8]) -> Result<Vec<MarketRow>, Error> {
    let raw: RawTickers = decode(bytes)?;
    Ok(raw
        .tickers
        .into_iter()
        .map(|t| MarketRow {
            exchange: t.market.name,
            base: t.base,
            target: t.target,
            last: t.last,
            volume: t.volume,
            spread: t.bid_ask_spread_percentage,
            volume_usd: t.converted_volume.get("usd").copied().unwrap_or(0.0),
            price_usd: t.converted_last.get("usd").copied().unwrap_or(t.last),
            trust_score: t.trust_score,
            timestamp: t.timestamp,
        })
        .collect())
}

pub fn parse_chart(bytes: &[u8]) -> Result<TimeSeries, Error> {
    let raw: RawChart = decode(bytes)?;
    let mut points = Vec::with_capacity(raw.prices.len());
    for (ms, value) in raw.prices {
        let ts = Utc
            .timestamp_millis_opt(ms)
            .single()
            .ok_or_else(|| Error::Config(format!("{PROVIDER}: timestamp out of range {ms}")))?;
        points.push(Point { ts, value });
    }
    Ok(TimeSeries::new(points))
}

pub async fn price(
    client: &HttpClient,
    base: &str,
    ids: &[CoinId],
    vs: &[Currency],
) -> Result<Vec<Quote>, Error> {
    if ids.is_empty() || vs.is_empty() {
        return Err(Error::Config(
            "coingecko: price needs at least one id and one currency".to_string(),
        ));
    }
    let id_list = ids
        .iter()
        .map(CoinId::as_str)
        .collect::<Vec<_>>()
        .join(",");
    let vs_list = vs
        .iter()
        .map(Currency::as_str)
        .collect::<Vec<_>>()
        .join(",");
    let raw: BTreeMap<String, BTreeMap<String, f64>> = client
        .get_json_cached(
            Provider::CoinGecko,
            &format!("{base}/simple/price"),
            &[("ids", id_list), ("vs_currencies", vs_list)],
            TTL_PRICE,
        )
        .await?;
    let mut quotes = Vec::new();
    for (coin, by_currency) in raw {
        for (currency, price) in by_currency {
            quotes.push(Quote {
                coin: CoinId::new(coin.clone()),
                currency: Currency::new(currency),
                price,
                provider: PROVIDER.to_string(),
            });
        }
    }
    Ok(quotes)
}

pub async fn coin_ids(client: &HttpClient, base: &str) -> Result<Vec<CoinListing>, Error> {
    client
        .get_json_cached(
            Provider::CoinGecko,
            &format!("{base}/coins/list"),
            &[("include_platform", "true".to_string())],
            TTL_LIST,
        )
        .await
}

pub async fn coin_markets(
    client: &HttpClient,
    base: &str,
    page: u32,
    per_page: u32,
) -> Result<Vec<CoinMarket>, Error> {
    if page == 0 || per_page == 0 || per_page > 250 {
        return Err(Error::Config(
            "coingecko: page must be >= 1 and per_page in 1..=250".to_string(),
        ));
    }
    client
        .get_json_cached(
            Provider::CoinGecko,
            &format!("{base}/coins/markets"),
            &[
                ("vs_currency", "usd".to_string()),
                ("order", "market_cap_desc".to_string()),
                ("per_page", per_page.to_string()),
                ("page", page.to_string()),
            ],
            TTL_MARKETS,
        )
        .await
}

pub async fn exchange_markets(
    client: &HttpClient,
    base: &str,
    id: &CoinId,
) -> Result<Vec<MarketRow>, Error> {
    let raw: RawTickers = client
        .get_json_cached(
            Provider::CoinGecko,
            &format!("{base}/coins/{}/tickers", id.as_str()),
            &[],
            TTL_MARKETS,
        )
        .await?;
    Ok(raw
        .tickers
        .into_iter()
        .map(|t| MarketRow {
            exchange: t.market.name,
            base: t.base,
            target: t.target,
            last: t.last,
            volume: t.volume,
            spread: t.bid_ask_spread_percentage,
            volume_usd: t.converted_volume.get("usd").copied().unwrap_or(0.0),
            price_usd: t.converted_last.get("usd").copied().unwrap_or(t.last),
            trust_score: t.trust_score,
            timestamp: t.timestamp,
        })
        .collect())
}

pub async fn history(
    client: &HttpClient,
    base: &str,
    id: &CoinId,
    vs: &Currency,
    days: u32,
) -> Result<TimeSeries, Error> {
    if days == 0 || days > 365 {
        return Err(Error::Config(format!(
            "coingecko: days must be in 1..=365, got {days}"
        )));
    }
    let raw: RawChart = client
        .get_json_cached(
            Provider::CoinGecko,
            &format!("{base}/coins/{}/market_chart", id.as_str()),
            &[
                ("vs_currency", vs.as_str().to_string()),
                ("days", days.to_string()),
            ],
            TTL_HISTORY,
        )
        .await?;
    let mut points = Vec::with_capacity(raw.prices.len());
    for (ms, value) in raw.prices {
        let ts = Utc
            .timestamp_millis_opt(ms)
            .single()
            .ok_or_else(|| Error::Config(format!("{PROVIDER}: timestamp out of range {ms}")))?;
        points.push(Point { ts, value });
    }
    Ok(TimeSeries::new(points))
}

