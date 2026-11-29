//! DefiLlama provider: protocol TVL, chain TVL, and token prices.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::http::HttpClient;
use crate::ratelimit::Provider;
use crate::types::{Point, TimeSeries};

pub const BASE: &str = "https://api.llama.fi";
pub const COINS_BASE: &str = "https://coins.llama.fi";

const TTL_TVL: Duration = Duration::from_secs(300);
const TTL_PRICE: Duration = Duration::from_secs(60);
const PROVIDER: &str = "llama";
/// `/chart` rejects requests above this many keys x span data points.
const MAX_CHART_POINTS: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Protocol {
    pub name: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub chain: Option<String>,
    #[serde(default)]
    pub chains: Vec<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(rename = "gecko_id", default)]
    pub gecko_id: Option<String>,
    #[serde(default)]
    pub audits: Option<String>,
    #[serde(default)]
    pub tvl: Option<f64>,
    #[serde(default)]
    pub mcap: Option<f64>,
    #[serde(rename = "change_1d", default)]
    pub change_1d: Option<f64>,
    #[serde(rename = "change_7d", default)]
    pub change_7d: Option<f64>,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(rename = "parentProtocol", default)]
    pub parent_protocol: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProtocolMeta {
    pub name: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub symbol: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub chains: Vec<String>,
    #[serde(rename = "gecko_id", default)]
    pub gecko_id: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub audits: Option<String>,
    #[serde(default)]
    pub mcap: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProtocolDetail {
    pub meta: ProtocolMeta,
    pub tvl: TimeSeries,
    /// Per-chain TVL keyed by DefiLlama chain name (includes `-borrowed`/`-staking` keys).
    pub chain_tvls: HashMap<String, TimeSeries>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PricePoint {
    pub price: f64,
    #[serde(default)]
    pub decimals: Option<u32>,
    #[serde(default)]
    pub symbol: Option<String>,
    pub timestamp: i64,
    #[serde(default)]
    pub confidence: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum StringOrInt {
    Int(i64),
    Str(String),
}

impl StringOrInt {
    fn into_i64(self) -> Result<i64, Error> {
        match self {
            StringOrInt::Int(value) => Ok(value),
            StringOrInt::Str(raw) => raw.parse::<i64>().map_err(|_| Error::Data {
                provider: PROVIDER,
                message: format!("invalid timestamp {raw:?}"),
            }),
        }
    }
}

#[derive(Debug, Deserialize)]
struct RawPoint {
    date: StringOrInt,
    #[serde(rename = "totalLiquidityUSD")]
    value: f64,
}

#[derive(Debug, Deserialize)]
struct RawChainTvlPoint {
    date: StringOrInt,
    tvl: f64,
}

#[derive(Debug, Deserialize)]
struct RawChainSeries {
    #[serde(default)]
    tvl: Vec<RawPoint>,
}

#[derive(Debug, Deserialize)]
struct RawProtocolDetail {
    #[serde(flatten)]
    meta: ProtocolMeta,
    #[serde(default)]
    tvl: Vec<RawPoint>,
    #[serde(rename = "chainTvls", default)]
    chain_tvls: HashMap<String, RawChainSeries>,
}

#[derive(Debug, Deserialize)]
struct RawPrices {
    coins: HashMap<String, PricePoint>,
}

#[derive(Debug, Deserialize)]
struct RawChart {
    coins: HashMap<String, RawChartSeries>,
}

#[derive(Debug, Deserialize)]
struct RawChartSeries {
    prices: Vec<RawChartPoint>,
}

#[derive(Debug, Deserialize)]
struct RawChartPoint {
    timestamp: i64,
    price: f64,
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

fn seconds_to_point(secs: i64, value: f64) -> Result<Point, Error> {
    let ts = Utc
        .timestamp_opt(secs, 0)
        .single()
        .ok_or_else(|| Error::Data {
            provider: PROVIDER,
            message: format!("timestamp out of range {secs}"),
        })?;
    Ok(Point { ts, value })
}

pub fn parse_protocols(bytes: &[u8]) -> Result<Vec<Protocol>, Error> {
    decode(bytes)
}

pub fn parse_protocol(bytes: &[u8]) -> Result<ProtocolDetail, Error> {
    decode::<RawProtocolDetail>(bytes)?.into_detail()
}

pub fn parse_charts(bytes: &[u8]) -> Result<TimeSeries, Error> {
    let raw: Vec<RawPoint> = decode(bytes)?;
    points_from_raw(raw).map(TimeSeries::new)
}

pub fn parse_chain_tvl(bytes: &[u8]) -> Result<TimeSeries, Error> {
    let raw: Vec<RawChainTvlPoint> = decode(bytes)?;
    let mut points = Vec::with_capacity(raw.len());
    for point in raw {
        points.push(seconds_to_point(point.date.into_i64()?, point.tvl)?);
    }
    Ok(TimeSeries::new(points))
}

pub fn parse_prices(bytes: &[u8]) -> Result<HashMap<String, PricePoint>, Error> {
    Ok(decode::<RawPrices>(bytes)?.coins)
}

impl RawProtocolDetail {
    fn into_detail(self) -> Result<ProtocolDetail, Error> {
        let mut chain_tvls = HashMap::with_capacity(self.chain_tvls.len());
        for (chain, raw) in self.chain_tvls {
            chain_tvls.insert(chain, TimeSeries::new(points_from_raw(raw.tvl)?));
        }
        Ok(ProtocolDetail {
            meta: self.meta,
            tvl: TimeSeries::new(points_from_raw(self.tvl)?),
            chain_tvls,
        })
    }
}

/// Adds the configured chains point by point (case-insensitive names). `None` when no
/// configured chain has data. Borrowed/staking keys are never matched.
pub fn sum_chain_tvl(detail: &ProtocolDetail, chains: &[String]) -> Option<TimeSeries> {
    let mut sums: BTreeMap<DateTime<Utc>, f64> = BTreeMap::new();
    for wanted in chains {
        for (name, series) in &detail.chain_tvls {
            if name.eq_ignore_ascii_case(wanted) {
                for point in series.points() {
                    *sums.entry(point.ts).or_default() += point.value;
                }
            }
        }
    }
    if sums.is_empty() {
        return None;
    }
    Some(TimeSeries::new(
        sums.into_iter()
            .map(|(ts, value)| Point { ts, value })
            .collect(),
    ))
}

fn points_from_raw(raw: Vec<RawPoint>) -> Result<Vec<Point>, Error> {
    let mut points = Vec::with_capacity(raw.len());
    for point in raw {
        points.push(seconds_to_point(point.date.into_i64()?, point.value)?);
    }
    Ok(points)
}

pub async fn protocols(client: &HttpClient, base: &str) -> Result<Vec<Protocol>, Error> {
    client
        .get_json_cached(Provider::Llama, &format!("{base}/protocols"), &[], TTL_TVL)
        .await
}

pub async fn protocol(
    client: &HttpClient,
    base: &str,
    slug: &str,
) -> Result<ProtocolDetail, Error> {
    let raw: RawProtocolDetail = client
        .get_json_cached(
            Provider::Llama,
            &format!("{base}/protocol/{slug}"),
            &[],
            TTL_TVL,
        )
        .await?;
    raw.into_detail()
}

pub async fn chain_tvl(
    client: &HttpClient,
    base: &str,
    chain: Option<&str>,
) -> Result<TimeSeries, Error> {
    let raw: Vec<RawChainTvlPoint> = match chain {
        Some(chain) => {
            client
                .get_json_cached(
                    Provider::Llama,
                    &format!("{base}/v2/historicalChainTvl/{chain}"),
                    &[],
                    TTL_TVL,
                )
                .await?
        }
        None => {
            client
                .get_json_cached(
                    Provider::Llama,
                    &format!("{base}/v2/historicalChainTvl"),
                    &[],
                    TTL_TVL,
                )
                .await?
        }
    };
    let mut points = Vec::with_capacity(raw.len());
    for point in raw {
        points.push(seconds_to_point(point.date.into_i64()?, point.tvl)?);
    }
    Ok(TimeSeries::new(points))
}

pub async fn legacy_charts(client: &HttpClient, base: &str) -> Result<TimeSeries, Error> {
    let raw: Vec<RawPoint> = client
        .get_json_cached(Provider::Llama, &format!("{base}/charts"), &[], TTL_TVL)
        .await?;
    Ok(TimeSeries::new(points_from_raw(raw)?))
}

pub async fn prices(
    client: &HttpClient,
    base: &str,
    keys: &[String],
) -> Result<HashMap<String, PricePoint>, Error> {
    if keys.is_empty() {
        return Err(Error::Config(
            "llama: prices needs at least one key".to_string(),
        ));
    }
    let joined = keys.join(",");
    let raw: RawPrices = client
        .get_json_cached(
            Provider::Llama,
            &format!("{base}/prices/current/{joined}"),
            &[],
            TTL_PRICE,
        )
        .await?;
    Ok(raw.coins)
}

/// Daily price history per coin key (`coingecko:{id}`); keys the vendor lacks are absent.
/// Keys are requested in chunks that stay under the vendor's data-point limit.
pub async fn price_chart(
    client: &HttpClient,
    base: &str,
    keys: &[String],
    start_secs: i64,
    span_days: u32,
) -> Result<HashMap<String, TimeSeries>, Error> {
    if keys.is_empty() {
        return Err(Error::Config(
            "llama: price_chart needs at least one key".to_string(),
        ));
    }
    let mut out = HashMap::with_capacity(keys.len());
    for chunk in keys.chunks((MAX_CHART_POINTS / (span_days as usize).max(1)).max(1)) {
        let joined = chunk.join(",");
        let raw: RawChart = client
            .get_json_cached(
                Provider::Llama,
                &format!("{base}/chart/{joined}?start={start_secs}&span={span_days}&period=1d"),
                &[],
                TTL_TVL,
            )
            .await?;
        for (key, series) in raw.coins {
            let mut points = Vec::with_capacity(series.prices.len());
            for point in series.prices {
                points.push(seconds_to_point(point.timestamp, point.price)?);
            }
            out.insert(key, TimeSeries::new(points));
        }
    }
    Ok(out)
}
