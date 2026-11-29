use defi::providers::llama;

#[test]
fn parses_protocol_list_with_null_tvl() {
    let protocols = llama::parse_protocols(include_bytes!("fixtures/llama_protocols.json")).unwrap();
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
