use std::time::Duration;

use defi::api::Defi;
use defi::cache::CacheConfig;
use defi::config::Config;
use defi::types::{CoinId, Currency};

fn live() -> Option<(Defi, tempfile::TempDir)> {
    let dir = tempfile::tempdir().ok()?;
    let mut config = Config::from_env();
    config.cache = CacheConfig {
        dir: Some(dir.path().to_path_buf()),
        enabled: true,
        max_mb: 64,
    };
    config.http.total_timeout = Duration::from_secs(30);
    let defi = Defi::new(config).ok()?;
    Some((defi, dir))
}

#[tokio::test]
#[ignore = "network"]
async fn llama_protocols_are_live() {
    let Some((defi, _dir)) = live() else { return };
    let protocols = defi.protocols().await.unwrap();
    assert!(protocols.len() > 1000);
    assert!(protocols.iter().any(|p| p.name.starts_with("Uniswap")));
}

#[tokio::test]
#[ignore = "network"]
async fn coingecko_price_is_live() {
    let Some((defi, _dir)) = live() else { return };
    let quotes = defi
        .price(&[CoinId::new("bitcoin")], &[Currency::new("usd")])
        .await
        .unwrap();
    assert!(quotes
        .iter()
        .any(|q| q.coin.as_str() == "bitcoin" && q.price > 0.0));
}

#[tokio::test]
#[ignore = "network"]
async fn dexpaprika_token_is_live() {
    let Some((defi, _dir)) = live() else { return };
    let cake = defi::types::Address::parse("0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82").unwrap();
    let detail = defi.dex_token(&cake).await.unwrap();
    assert_eq!(detail.token.symbol.as_deref(), Some("Cake"));
    assert!(detail.token.price_usd.unwrap_or(0.0) > 0.0);
}

#[tokio::test]
#[ignore = "network + ALCHEMY_API_KEY"]
async fn alchemy_long_history_is_live() {
    if std::env::var("ALCHEMY_API_KEY").is_err() {
        return;
    }
    let Some((defi, _dir)) = live() else { return };
    let mut request = defi::api::HistoryRequest::new("bitcoin", "usd", 400);
    request.provider = defi::api::HistoryProvider::Alchemy;
    let series = defi.history(&request).await.unwrap();
    assert!(series.len() > 300);
}
