//! Type-safe DeFi analytics: TVL, prices, impermanent loss, and BSC DEX data.

pub mod api;
#[cfg(feature = "backtest")]
pub mod backtest;
pub mod cache;
pub mod config;
pub mod error;
pub mod http;
#[cfg(feature = "server")]
pub mod jobs;
pub mod math;
#[cfg(feature = "plot")]
pub mod plot;
pub mod providers;
pub mod ratelimit;
#[cfg(feature = "server")]
pub mod server;
pub mod signals;
#[cfg(feature = "server")]
pub mod store;
pub mod types;
pub mod universe;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds() {
        assert_eq!(2 + 2, 4);
    }
}
