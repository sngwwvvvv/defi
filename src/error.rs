//! Typed errors and CLI exit-code mapping.

use std::time::Duration;

use crate::types::{Address, TokenRef};

/// The AMM family a pool belongs to. Only V2 is supported by this crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PoolKind {
    V2,
    V3,
    Stable,
    Unknown,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{provider}: HTTP {status} for {url}")]
    Http {
        provider: &'static str,
        status: u16,
        url: String,
        body: String,
    },

    #[error("{provider}: rate limited (retry after {retry_after:?})")]
    RateLimited {
        provider: &'static str,
        retry_after: Option<Duration>,
    },

    #[error("{provider}: {message}")]
    Api {
        provider: &'static str,
        message: String,
    },

    #[error("{provider}: invalid response: {source} (near: {snippet})")]
    Decode {
        provider: &'static str,
        #[source]
        source: serde_json::Error,
        snippet: String,
    },

    #[error("not found: {kind} {query}")]
    NotFound { kind: &'static str, query: String },

    #[error("ambiguous symbol {symbol}: {}", candidates_display(candidates))]
    AmbiguousSymbol {
        symbol: String,
        candidates: Vec<TokenRef>,
    },

    #[error("{provider} requires an API key; set {env_var} (get one: {signup_url})")]
    MissingApiKey {
        provider: &'static str,
        env_var: &'static str,
        signup_url: &'static str,
    },

    #[error("unsupported pool kind {kind:?} for pair lookup (pool: {pool_address:?})")]
    UnsupportedPool {
        kind: PoolKind,
        pool_address: Option<Address>,
    },

    #[error("{provider} does not support {requested}; {suggestion}")]
    UnsupportedCurrency {
        provider: &'static str,
        requested: String,
        suggestion: &'static str,
    },

    #[error("invalid address: {0}")]
    InvalidAddress(String),

    #[error("{provider}: network error: {message}")]
    Network {
        provider: &'static str,
        message: String,
    },

    #[error("{provider}: invalid data: {message}")]
    Data {
        provider: &'static str,
        message: String,
    },

    #[error("{provider}: quota exhausted: {message}")]
    QuotaExceeded {
        provider: &'static str,
        message: String,
    },

    #[error("configuration: {0}")]
    Config(String),

    #[error("database: {0}")]
    Database(String),

    #[error("conflict: {0}")]
    Conflict(String),

    #[error("usage: {0}")]
    Usage(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn candidates_display(candidates: &[TokenRef]) -> String {
    candidates
        .iter()
        .map(|candidate| {
            if candidate.address.is_zero() {
                format!("{} ({})", candidate.symbol, candidate.name)
            } else {
                candidate.address.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl Error {
    /// Process exit code: 3 missing key, 4 rate limited, 1 everything else.
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::MissingApiKey { .. } => 3,
            Error::RateLimited { .. } => 4,
            Error::Usage(_) => 2,
            _ => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_api_key_exits_three() {
        let e = Error::MissingApiKey {
            provider: "alchemy",
            env_var: "ALCHEMY_API_KEY",
            signup_url: "https://dashboard.alchemy.com/signup",
        };
        assert_eq!(e.exit_code(), 3);
        assert!(e.to_string().contains("ALCHEMY_API_KEY"));
    }

    #[test]
    fn rate_limited_exits_four() {
        let e = Error::RateLimited {
            provider: "dexpaprika",
            retry_after: Some(Duration::from_secs(49)),
        };
        assert_eq!(e.exit_code(), 4);
    }

    #[test]
    fn not_found_exits_one() {
        let e = Error::NotFound {
            kind: "token",
            query: "0xabc".to_string(),
        };
        assert_eq!(e.exit_code(), 1);
    }

    #[test]
    fn http_display_includes_status_and_provider() {
        let e = Error::Http {
            provider: "llama",
            status: 502,
            url: "https://api.llama.fi/protocols".to_string(),
            body: "bad gateway".to_string(),
        };
        let s = e.to_string();
        assert!(s.contains("502"));
        assert!(s.contains("llama"));
    }

    #[test]
    fn ambiguous_symbol_lists_candidates_in_debug() {
        let e = Error::AmbiguousSymbol {
            symbol: "DEXE".to_string(),
            candidates: vec![TokenRef {
                chain: crate::types::Chain::bsc(),
                address: Address::zero(),
                symbol: "DEXE".to_string(),
                name: "Dexe".to_string(),
            }],
        };
        assert_eq!(e.exit_code(), 1);
        assert!(format!("{e:?}").contains("DEXE"));
        assert!(e.to_string().contains("Dexe"));
    }

    #[test]
    fn config_error_exits_one() {
        assert_eq!(Error::Config("bad".into()).exit_code(), 1);
    }
}
