//! Type-safe DeFi analytics: TVL, prices, impermanent loss, and BSC DEX data.

pub mod error;
pub mod types;

#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds() {
        assert_eq!(2 + 2, 4);
    }
}
