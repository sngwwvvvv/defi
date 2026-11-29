//! Type-safe DeFi analytics: TVL, prices, impermanent loss, and BSC DEX data.

pub mod api;
pub mod cache;
pub mod config;
pub mod error;
pub mod http;
pub mod math;
#[cfg(feature = "plot")]
pub mod plot;
pub mod providers;
pub mod ratelimit;
pub mod signals;
pub mod types;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds() {
        assert_eq!(2 + 2, 4);
    }
}
