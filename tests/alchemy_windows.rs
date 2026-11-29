use chrono::{TimeZone, Utc};
use defi::error::Error;
use defi::providers::alchemy::{self, AlchemyTarget};
use defi::types::Address;

fn at(year: i32, month: u32, day: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(year, month, day, 0, 0, 0).unwrap()
}

#[test]
fn long_range_is_split_into_366_day_windows() {
    let windows = alchemy::windows(at(2024, 1, 1), at(2026, 6, 1)).unwrap();
    assert_eq!(windows.len(), 3);
    assert_eq!(windows[0].0, at(2024, 1, 1));
    assert_eq!(windows.last().unwrap().1, at(2026, 6, 1));
    for pair in windows.windows(2) {
        assert_eq!(pair[0].1, pair[1].0);
    }
}

#[test]
fn short_range_is_one_window() {
    let windows = alchemy::windows(at(2024, 1, 1), at(2024, 2, 1)).unwrap();
    assert_eq!(windows.len(), 1);
}

#[test]
fn zero_or_negative_range_is_config_error() {
    assert!(matches!(
        alchemy::windows(at(2024, 1, 1), at(2024, 1, 1)),
        Err(Error::Config(_))
    ));
    assert!(matches!(
        alchemy::windows(at(2024, 2, 1), at(2024, 1, 1)),
        Err(Error::Config(_))
    ));
}

#[test]
fn range_over_twenty_thousand_days_is_config_error() {
    assert!(matches!(
        alchemy::windows(at(1970, 1, 1), at(2030, 1, 1)),
        Err(Error::Config(_))
    ));
}

#[test]
fn symbol_and_contract_targets_produce_expected_bodies() {
    let start = at(2024, 1, 1);
    let end = at(2024, 1, 31);

    let symbol = alchemy::body_for(&AlchemyTarget::Symbol("BTC".to_string()), start, end);
    assert_eq!(symbol["symbol"], "BTC");
    assert_eq!(symbol["interval"], "1d");
    assert_eq!(symbol["withMarketData"], true);
    assert_eq!(symbol["startTime"], "2024-01-01T00:00:00+00:00");

    let address = Address::parse("0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82").unwrap();
    let contract = alchemy::body_for(
        &AlchemyTarget::Contract {
            network: "bnb-mainnet".to_string(),
            address,
        },
        start,
        end,
    );
    assert_eq!(contract["network"], "bnb-mainnet");
    assert_eq!(
        contract["address"],
        "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"
    );
    assert!(contract.get("symbol").is_none());
}

#[test]
fn parses_historical_series_with_string_values() {
    let series =
        alchemy::parse_historical(include_bytes!("fixtures/alchemy_historical.json")).unwrap();
    assert_eq!(series.len(), 2);
    assert!((series.first().unwrap().value - 61921.3618201279).abs() < 1e-9);
    assert_eq!(
        series.last().unwrap().ts.to_rfc3339(),
        "2026-11-21T00:00:00+00:00"
    );
}

#[test]
fn platform_network_mapping() {
    assert_eq!(
        alchemy::network_for_platform("ethereum"),
        Some("eth-mainnet")
    );
    assert_eq!(
        alchemy::network_for_platform("binance-smart-chain"),
        Some("bnb-mainnet")
    );
    assert_eq!(alchemy::network_for_platform("base"), Some("base-mainnet"));
    assert_eq!(alchemy::network_for_platform("solana"), None);
}
