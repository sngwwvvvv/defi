//! Domain types shared by every provider.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::error::Error;

/// A validated 20-byte EVM address. Displays as lowercase `0x…`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Address([u8; 20]);

impl Address {
    pub fn parse(input: &str) -> Result<Self, Error> {
        let s = input.trim();
        let hex = s
            .strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s);
        if hex.len() != 40 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::InvalidAddress(input.to_string()));
        }
        let mut out = [0u8; 20];
        for (i, chunk) in hex.as_bytes().chunks(2).enumerate() {
            let pair = std::str::from_utf8(chunk)
                .map_err(|_| Error::InvalidAddress(input.to_string()))?;
            out[i] = u8::from_str_radix(pair, 16)
                .map_err(|_| Error::InvalidAddress(input.to_string()))?;
        }
        Ok(Self(out))
    }

    pub fn zero() -> Self {
        Self([0u8; 20])
    }

    pub fn from_bytes(bytes: [u8; 20]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 20] {
        &self.0
    }

    pub fn is_zero(&self) -> bool {
        self.0.iter().all(|b| *b == 0)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("0x")?;
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl FromStr for Address {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for Address {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Address {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Address::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// A price ratio where `0.5` means 50%.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Ratio(f64);

impl Ratio {
    pub fn new(value: f64) -> Result<Self, Error> {
        if value.is_finite() {
            Ok(Self(value))
        } else {
            Err(Error::Config(format!(
                "ratio must be a finite number, got {value}"
            )))
        }
    }

    pub fn get(&self) -> f64 {
        self.0
    }
}

/// A percentage where `75.0` means 75%. Displays as `"75.00%"`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Pct(f64);

impl Pct {
    pub fn from_percent(value: f64) -> Self {
        Self(value)
    }

    pub fn from_ratio(ratio: Ratio) -> Self {
        Self(ratio.get() * 100.0)
    }

    pub fn get(&self) -> f64 {
        self.0
    }
}

impl fmt::Display for Pct {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.2}%", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub ts: DateTime<Utc>,
    pub value: f64,
}

/// A dense time series ordered by timestamp.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimeSeries(Vec<Point>);

impl TimeSeries {
    pub fn new(points: Vec<Point>) -> Self {
        Self(points)
    }

    pub fn points(&self) -> &[Point] {
        &self.0
    }

    pub fn first(&self) -> Option<&Point> {
        self.0.first()
    }

    pub fn last(&self) -> Option<&Point> {
        self.0.last()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Divides every point by the first value. Returns a copy when the series is
    /// empty or its first value is zero/non-finite.
    pub fn normalize_to_first(&self) -> Self {
        match self.0.first() {
            Some(first) if first.value != 0.0 && first.value.is_finite() => Self(
                self.0
                    .iter()
                    .map(|p| Point {
                        ts: p.ts,
                        value: p.value / first.value,
                    })
                    .collect(),
            ),
            _ => self.clone(),
        }
    }

    /// Merges two series by UTC day; the later series wins on duplicate days.
    pub fn merge_dedup(&self, other: &TimeSeries) -> Self {
        let mut by_day: BTreeMap<NaiveDate, Point> = BTreeMap::new();
        for point in self.0.iter().chain(other.0.iter()) {
            by_day.insert(point.ts.date_naive(), *point);
        }
        Self(by_day.into_values().collect())
    }
}

/// A blockchain name as reported by the vendor (e.g. `"bsc"`, `"Ethereum"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Chain(String);

impl Chain {
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    pub fn bsc() -> Self {
        Self("bsc".to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Chain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A CoinGecko coin id, e.g. `"bitcoin"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CoinId(String);

impl CoinId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CoinId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for CoinId {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self::new(s))
    }
}

/// A quote currency, e.g. `"usd"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Currency(String);

impl Currency {
    pub fn new(code: impl Into<String>) -> Self {
        Self(code.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A token identified by chain and contract address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenRef {
    pub chain: Chain,
    pub address: Address,
    pub symbol: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::PoolKind;
    use chrono::TimeZone;

    fn point(day: i64, value: f64) -> Point {
        Point {
            ts: Utc.timestamp_opt(day * 86_400, 0).unwrap(),
            value,
        }
    }

    #[test]
    fn address_parses_and_displays_lowercase() {
        let a = Address::parse("0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82").unwrap();
        assert_eq!(
            a.to_string(),
            "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"
        );
    }

    #[test]
    fn address_accepts_missing_prefix() {
        let a = Address::parse("0e09fabb73bd3ade0a17ecc321fd13a19e81ce82").unwrap();
        assert_eq!(a.as_bytes()[0], 0x0e);
    }

    #[test]
    fn address_rejects_short_hex() {
        assert!(matches!(
            Address::parse("0x1234"),
            Err(Error::InvalidAddress(_))
        ));
    }

    #[test]
    fn address_zero_is_all_zero_bytes() {
        assert_eq!(Address::zero().as_bytes(), &[0u8; 20]);
        assert!(Address::zero().is_zero());
    }

    #[test]
    fn pct_displays_two_decimals() {
        assert_eq!(Pct::from_percent(75.0).to_string(), "75.00%");
        assert_eq!(Pct::from_percent(-0.619).to_string(), "-0.62%");
    }

    #[test]
    fn pct_from_ratio_multiplies_by_100() {
        assert_eq!(Pct::from_ratio(Ratio::new(0.5).unwrap()).get(), 50.0);
    }

    #[test]
    fn ratio_rejects_nan() {
        assert!(matches!(Ratio::new(f64::NAN), Err(Error::Config(_))));
        assert!(matches!(Ratio::new(f64::INFINITY), Err(Error::Config(_))));
    }

    #[test]
    fn timeseries_normalizes_to_first_point() {
        let ts = TimeSeries::new(vec![point(0, 2.0), point(1, 4.0)]);
        let n = ts.normalize_to_first();
        assert_eq!(n.points()[0].value, 1.0);
        assert_eq!(n.points()[1].value, 2.0);
    }

    #[test]
    fn merge_dedup_keeps_later_value_for_same_day() {
        let a = TimeSeries::new(vec![point(0, 1.0), point(1, 2.0)]);
        let b = TimeSeries::new(vec![point(1, 9.0), point(2, 3.0)]);
        let m = a.merge_dedup(&b);
        assert_eq!(m.len(), 3);
        assert_eq!(m.points()[1].value, 9.0);
        assert_eq!(m.points()[2].value, 3.0);
    }

    #[test]
    fn timeseries_first_last_len() {
        let ts = TimeSeries::new(vec![point(0, 1.0), point(1, 2.0)]);
        assert_eq!(ts.len(), 2);
        assert!(!ts.is_empty());
        assert_eq!(ts.last().unwrap().value, 2.0);
        assert_eq!(TimeSeries::new(vec![]).first(), None);
    }

    #[test]
    fn identifiers_display_and_hash() {
        let id = CoinId::new("bitcoin");
        assert_eq!(id.to_string(), "bitcoin");
        let mut map = std::collections::HashMap::new();
        map.insert(id.clone(), 1);
        assert_eq!(map.get(&id), Some(&1));
        assert_eq!(Currency::new("usd").to_string(), "usd");
    }

    #[test]
    fn chain_bsc_constant() {
        assert_eq!(Chain::bsc().as_str(), "bsc");
        assert_eq!(Chain::new("Ethereum").to_string(), "Ethereum");
    }

    #[test]
    fn pool_kind_equality() {
        assert_eq!(PoolKind::V2, PoolKind::V2);
    }
}
