//! Type-safe DeFi analytics: TVL, prices, impermanent loss, and BSC DEX data.

pub mod cache;
pub mod error;
pub mod http;
pub mod math;
pub mod providers;
pub mod ratelimit;
pub mod types;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds() {
        assert_eq!(2 + 2, 4);
    }
}
