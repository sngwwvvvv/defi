//! PancakeSwap curated token list and safe symbol resolution.

use std::time::Duration;

use serde::Deserialize;

use crate::error::Error;
use crate::http::HttpClient;
use crate::ratelimit::Provider;
use crate::types::{Address, Chain, TokenRef};

pub const TOKENS_URL: &str = "https://tokens.pancakeswap.finance/pancakeswap-extended.json";
const PROVIDER: &str = "pancakeswap_static";
const BSC_CHAIN_ID: u32 = 56;
const TTL_LIST: Duration = Duration::from_secs(24 * 3600);

#[derive(Debug, Clone)]
pub struct TokenQuery {
    pub input: String,
}

#[derive(Debug, Deserialize)]
struct RawList {
    #[serde(default)]
    tokens: Vec<RawToken>,
}

#[derive(Debug, Deserialize)]
struct RawToken {
    name: String,
    symbol: String,
    address: String,
    #[serde(rename = "chainId")]
    chain_id: u32,
}

fn from_raw(raw: RawList) -> Vec<TokenRef> {
    let mut tokens = Vec::new();
    for token in raw.tokens {
        if token.chain_id != BSC_CHAIN_ID {
            continue;
        }
        let Ok(address) = Address::parse(&token.address) else {
            tracing::warn!(
                provider = PROVIDER,
                address = %token.address,
                "skipping malformed curated token address"
            );
            continue;
        };
        tokens.push(TokenRef {
            chain: Chain::bsc(),
            address,
            symbol: token.symbol,
            name: token.name,
        });
    }
    tokens
}

pub fn parse_curated(text: &str) -> Result<Vec<TokenRef>, Error> {
    let raw: RawList = serde_json::from_str(text).map_err(|source| Error::Decode {
        provider: PROVIDER,
        source,
        snippet: text.chars().take(200).collect(),
    })?;
    Ok(from_raw(raw))
}

/// Resolves an address directly, or a symbol against the curated list only.
/// Duplicate symbols never pick a winner.
pub fn resolve(list: &[TokenRef], query: &TokenQuery) -> Result<TokenRef, Error> {
    if let Ok(address) = Address::parse(&query.input) {
        return Ok(list
            .iter()
            .find(|token| token.address == address)
            .cloned()
            .unwrap_or_else(|| TokenRef {
                chain: Chain::bsc(),
                address,
                symbol: String::new(),
                name: String::new(),
            }));
    }

    let input = query.input.trim();
    let symbol = if input.eq_ignore_ascii_case("BNB") {
        "WBNB"
    } else {
        input
    };
    let mut matches: Vec<TokenRef> = list
        .iter()
        .filter(|token| token.symbol.eq_ignore_ascii_case(symbol))
        .cloned()
        .collect();

    let mut rest = matches.drain(..);
    match (rest.next(), rest.next()) {
        (Some(only), None) => Ok(only),
        (None, _) => Err(Error::NotFound {
            kind: "token",
            query: query.input.clone(),
        }),
        (Some(first), Some(second)) => {
            let mut candidates = vec![first, second];
            candidates.extend(rest);
            Err(Error::AmbiguousSymbol {
                symbol: symbol.to_string(),
                candidates,
            })
        }
    }
}

pub async fn curated_tokens(client: &HttpClient, url: &str) -> Result<Vec<TokenRef>, Error> {
    let raw: RawList = client
        .get_json_cached(Provider::PancakeStatic, url, &[], TTL_LIST)
        .await?;
    Ok(from_raw(raw))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;

    fn tokens() -> Vec<TokenRef> {
        parse_curated(include_str!("../../tests/fixtures/pancake_tokens.json")).unwrap()
    }

    #[test]
    fn drops_tokens_from_other_chains() {
        let t = tokens();
        assert_eq!(t.len(), 4);
        assert!(!t
            .iter()
            .any(|x| x.address.to_string().starts_with("0x3333")));
    }

    #[test]
    fn address_input_bypasses_symbol_lookup() {
        let t = tokens();
        let found = resolve(
            &t,
            &TokenQuery {
                input: "0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82".to_string(),
            },
        )
        .unwrap();
        assert_eq!(found.symbol, "CAKE");
    }

    #[test]
    fn unknown_address_returns_a_bsc_token_without_metadata() {
        let t = tokens();
        let found = resolve(
            &t,
            &TokenQuery {
                input: "0x9999999999999999999999999999999999999999".to_string(),
            },
        )
        .unwrap();
        assert_eq!(found.symbol, "");
        assert_eq!(found.chain, Chain::bsc());
    }

    #[test]
    fn unique_symbol_resolves_case_insensitively() {
        let t = tokens();
        let found = resolve(
            &t,
            &TokenQuery {
                input: "cake".to_string(),
            },
        )
        .unwrap();
        assert_eq!(found.symbol, "CAKE");
    }

    #[test]
    fn duplicate_symbol_is_ambiguous_with_candidates() {
        let t = tokens();
        let err = resolve(
            &t,
            &TokenQuery {
                input: "dexe".to_string(),
            },
        )
        .unwrap_err();
        match err {
            Error::AmbiguousSymbol { candidates, .. } => assert_eq!(candidates.len(), 2),
            other => panic!("expected AmbiguousSymbol, got {other:?}"),
        }
    }

    #[test]
    fn unknown_symbol_is_not_found() {
        let t = tokens();
        assert!(matches!(
            resolve(
                &t,
                &TokenQuery {
                    input: "NOPE".to_string()
                }
            ),
            Err(Error::NotFound { .. })
        ));
    }

    #[test]
    fn bnb_aliases_to_wbnb() {
        let t = tokens();
        let found = resolve(
            &t,
            &TokenQuery {
                input: "BNB".to_string(),
            },
        )
        .unwrap();
        assert_eq!(found.symbol, "WBNB");
    }
}

#[cfg(test)]
mod malformed_tests {
    use super::*;

    #[test]
    fn malformed_curated_addresses_are_skipped_not_fatal() {
        let json = r#"{
            "tokens": [
                {"name": "Good", "symbol": "GOOD", "address": "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82", "chainId": 56},
                {"name": "Bad", "symbol": "BAD", "address": "not-an-address", "chainId": 56}
            ]
        }"#;
        let tokens = parse_curated(json).unwrap();
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].symbol, "GOOD");
    }
}
