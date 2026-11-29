use defi::providers::{coingecko, llama};

#[test]
fn parses_protocol_list_with_null_tvl() {
    let protocols =
        llama::parse_protocols(include_bytes!("fixtures/llama_protocols.json")).unwrap();
    assert_eq!(protocols.len(), 2);
    assert_eq!(protocols[0].name, "Uniswap");
    assert_eq!(protocols[0].tvl, Some(34643.5));
    assert_eq!(protocols[0].audits.as_deref(), Some("2"));
    assert_eq!(protocols[0].gecko_id.as_deref(), Some("uniswap"));
    assert_eq!(protocols[1].tvl, None);
    assert_eq!(protocols[1].audits.as_deref(), Some("0"));
    assert_eq!(protocols[1].chains, vec!["BSC".to_string()]);
}

#[test]
fn parses_protocol_detail_with_integer_dates() {
    let detail = llama::parse_protocol(include_bytes!("fixtures/llama_protocol.json")).unwrap();
    assert_eq!(detail.meta.name, "Uniswap");
    assert_eq!(detail.tvl.len(), 3);
    assert_eq!(
        detail.tvl.first().unwrap().ts.to_rfc3339(),
        "2018-11-03T00:00:00+00:00"
    );
    assert_eq!(detail.tvl.last().unwrap().value, 42000.0);
    assert_eq!(detail.chain_tvls["Ethereum"].len(), 1);
    assert_eq!(detail.chain_tvls["Ethereum"].last().unwrap().value, 34643.0);
}

#[test]
fn parses_legacy_charts_with_string_dates() {
    let series = llama::parse_charts(include_bytes!("fixtures/llama_charts.json")).unwrap();
    assert_eq!(series.len(), 3);
    assert_eq!(series.last().unwrap().value, 12.5);
    assert_eq!(
        series.first().unwrap().ts.to_rfc3339(),
        "2017-09-27T00:00:00+00:00"
    );
}

#[test]
fn parses_v2_chain_tvl_with_numeric_dates() {
    let series = llama::parse_chain_tvl(include_bytes!("fixtures/llama_chain_tvl.json")).unwrap();
    assert_eq!(series.len(), 3);
    assert_eq!(series.last().unwrap().value, 12.5);
}

#[test]
fn parses_prices_map() {
    let prices = llama::parse_prices(include_bytes!("fixtures/llama_prices.json")).unwrap();
    assert_eq!(prices.len(), 2);
    let cake = prices
        .get("bsc:0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82")
        .unwrap();
    assert!((cake.price - 1.54267988).abs() < 1e-12);
    assert_eq!(cake.symbol.as_deref(), Some("CAKE"));
    assert_eq!(cake.confidence, Some(0.999));
}

#[test]
fn price_maps_each_coin_and_currency() {
    let quotes = coingecko::parse_price(include_bytes!("fixtures/gecko_price.json")).unwrap();
    assert_eq!(quotes.len(), 4);
    let btc_usd = quotes
        .iter()
        .find(|q| q.coin.as_str() == "bitcoin" && q.currency.as_str() == "usd")
        .unwrap();
    assert_eq!(btc_usd.price, 59300.0);
    assert_eq!(btc_usd.provider, "coingecko");
}

#[test]
fn coin_list_includes_platforms() {
    let list = coingecko::parse_coin_list(include_bytes!("fixtures/gecko_list.json")).unwrap();
    assert_eq!(list.len(), 2);
    let link = list.iter().find(|c| c.id.as_str() == "chainlink").unwrap();
    assert_eq!(
        link.platforms.get("ethereum").map(String::as_str),
        Some("0x514910771af9ca656af840dff83e8264ecf986ca")
    );
}

#[test]
fn coin_markets_parse_optional_fields() {
    let markets =
        coingecko::parse_coin_markets(include_bytes!("fixtures/gecko_markets.json")).unwrap();
    assert_eq!(markets.len(), 1);
    assert_eq!(markets[0].current_price, Some(59268.0));
    assert_eq!(markets[0].market_cap_rank, Some(1));
    assert!(markets[0].last_updated.is_some());
}

#[test]
fn tickers_missing_spread_is_none() {
    let rows = coingecko::parse_tickers(include_bytes!("fixtures/gecko_tickers.json")).unwrap();
    assert_eq!(
        rows.len(),
        1,
        "markets without a USD conversion are dropped"
    );
    assert_eq!(rows[0].exchange, "Binance");
    assert_eq!(rows[0].spread, None);
    assert_eq!(rows[0].volume_usd, 73123456.0);
    assert_eq!(rows[0].price_usd, 59250.0);
    assert_eq!(rows[0].trust_score.as_deref(), Some("green"));
}

#[test]
fn market_chart_ms_becomes_datetime() {
    let series =
        coingecko::parse_chart(include_bytes!("fixtures/gecko_market_chart.json")).unwrap();
    assert_eq!(series.len(), 3);
    assert_eq!(series.last().unwrap().value, 60441.2);
    assert_eq!(
        series.first().unwrap().ts.to_rfc3339(),
        "2026-11-24T05:00:00+00:00"
    );
}
