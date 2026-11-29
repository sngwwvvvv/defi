//! Alchemy Prices provider for history beyond CoinGecko's 365-day cap.

use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use serde::Deserialize;

use crate::error::Error;
use crate::http::HttpClient;
use crate::ratelimit::Provider;
use crate::types::{Address, Point, TimeSeries};

pub const BASE: &str = "https://api.g.alchemy.com/prices/v1";
const PROVIDER: &str = "alchemy";
const WINDOW_DAYS: i64 = 366;
const MAX_DAYS: i64 = 20_000;
const TTL_HISTORY: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone)]
pub enum AlchemyTarget {
    Symbol(String),
    Contract { network: String, address: Address },
}

#[derive(Debug, Deserialize)]
struct RawSeries {
    #[serde(default)]
    data: Vec<RawPoint>,
}

#[derive(Debug, Deserialize)]
struct RawPoint {
    value: String,
    timestamp: DateTime<Utc>,
}

/// Maps a CoinGecko platform slug to an Alchemy network id.
pub fn network_for_platform(platform: &str) -> Option<&'static str> {
    match platform {
        "ethereum" => Some("eth-mainnet"),
        "binance-smart-chain" => Some("bnb-mainnet"),
        "base" => Some("base-mainnet"),
        _ => None,
    }
}

/// Splits a range into <=366-day windows. Adjacent windows touch at the
/// boundary instant; `TimeSeries::merge_dedup` collapses duplicate days.
pub type Window = (DateTime<Utc>, DateTime<Utc>);

pub fn windows(start: DateTime<Utc>, end: DateTime<Utc>) -> Result<Vec<Window>, Error> {
    if start >= end {
        return Err(Error::Config(
            "alchemy: start must be before end".to_string(),
        ));
    }
    if (end - start).num_days() > MAX_DAYS {
        return Err(Error::Config(format!(
            "alchemy: range longer than {MAX_DAYS} days"
        )));
    }
    let mut out = Vec::new();
    let mut cursor = start;
    while cursor < end {
        let candidate = cursor + ChronoDuration::days(WINDOW_DAYS);
        let window_end = if candidate < end { candidate } else { end };
        out.push((cursor, window_end));
        cursor = window_end;
    }
    Ok(out)
}

pub fn body_for(
    target: &AlchemyTarget,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> serde_json::Value {
    let start_time = start.to_rfc3339();
    let end_time = end.to_rfc3339();
    match target {
        AlchemyTarget::Symbol(symbol) => serde_json::json!({
            "symbol": symbol,
            "startTime": start_time,
            "endTime": end_time,
            "interval": "1d",
            "withMarketData": true
        }),
        AlchemyTarget::Contract { network, address } => serde_json::json!({
            "network": network,
            "address": address.to_string(),
            "startTime": start_time,
            "endTime": end_time,
            "interval": "1d"
        }),
    }
}

pub fn parse_historical(bytes: &[u8]) -> Result<TimeSeries, Error> {
    let raw: RawSeries = serde_json::from_slice(bytes).map_err(|source| Error::Decode {
        provider: PROVIDER,
        source,
        snippet: snippet(bytes),
    })?;
    let mut points = Vec::with_capacity(raw.data.len());
    for point in raw.data {
        let value = point.value.parse::<f64>().map_err(|_| Error::Data {
            provider: PROVIDER,
            message: format!("invalid price value {:?}", point.value),
        })?;
        points.push(Point {
            ts: point.timestamp,
            value,
        });
    }
    Ok(TimeSeries::new(points))
}

fn snippet(bytes: &[u8]) -> String {
    let end = bytes.len().min(200);
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

pub async fn historical_range(
    client: &HttpClient,
    base: &str,
    key: &str,
    target: &AlchemyTarget,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Result<TimeSeries, Error> {
    if key.is_empty() {
        return Err(Error::MissingApiKey {
            provider: PROVIDER,
            env_var: "ALCHEMY_API_KEY",
            signup_url: "https://dashboard.alchemy.com/signup",
        });
    }
    let url = format!("{base}/{key}/tokens/historical");
    let mut series = TimeSeries::new(Vec::new());
    for (window_start, window_end) in windows(start, end)? {
        let body = body_for(target, window_start, window_end);
        let raw: RawSeries = client
            .post_json_cached(Provider::Alchemy, &url, &body, TTL_HISTORY)
            .await?;
        let mut points = Vec::with_capacity(raw.data.len());
        for point in raw.data {
            let value = point.value.parse::<f64>().map_err(|_| Error::Data {
                provider: PROVIDER,
                message: format!("invalid price value {:?}", point.value),
            })?;
            points.push(Point {
                ts: point.timestamp,
                value,
            });
        }
        series = series.merge_dedup(&TimeSeries::new(points));
    }
    Ok(series)
}
