//! DefiLlama provider: protocol TVL, chain TVL, and token prices.

use std::collections::HashMap;
use std::time::Duration;

use chrono::{TimeZone, Utc};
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
struct RawProtocolDetail {
    #[serde(flatten)]
    meta: ProtocolMeta,
    #[serde(default)]
    tvl: Vec<RawPoint>,
}

#[derive(Debug, Deserialize)]
struct RawPrices {
    coins: HashMap<String, PricePoint>,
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
        Ok(ProtocolDetail {
            meta: self.meta,
            tvl: TimeSeries::new(points_from_raw(self.tvl)?),
        })
    }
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
