//! Runtime configuration: endpoints, keys, limits, cache, and timeouts.

use std::path::PathBuf;
use std::time::Duration;

use crate::cache::CacheConfig;
use crate::http::HttpConfig;
use crate::providers::{alchemy, bsc_rpc, coingecko, dexpaprika, llama, pancakeswap};
use crate::ratelimit::Limits;

#[derive(Debug, Clone, Default)]
pub struct Keys {
    pub dexpaprika: Option<String>,
    pub alchemy: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BaseUrls {
    pub llama: String,
    pub llama_coins: String,
    pub coingecko: String,
    pub alchemy: String,
    pub dexpaprika: String,
    pub pancakeswap_tokens: String,
    pub bsc_rpcs: Vec<String>,
}

impl Default for BaseUrls {
    fn default() -> Self {
        Self {
            llama: llama::BASE.to_string(),
            llama_coins: llama::COINS_BASE.to_string(),
            coingecko: coingecko::BASE.to_string(),
            alchemy: alchemy::BASE.to_string(),
            dexpaprika: dexpaprika::BASE.to_string(),
            pancakeswap_tokens: pancakeswap::TOKENS_URL.to_string(),
            bsc_rpcs: bsc_rpc::DEFAULT_RPCS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub http: HttpConfig,
    pub cache: CacheConfig,
    pub keys: Keys,
    pub limits: Limits,
    pub base: BaseUrls,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            http: HttpConfig::default(),
            cache: CacheConfig::default(),
            keys: Keys::default(),
            limits: Limits::default(),
            base: BaseUrls::default(),
        }
    }
}

impl Config {
    pub fn from_env() -> Self {
        let mut config = Self::default();
        config.keys.dexpaprika = std::env::var("DEXPAPRIKA_API_KEY").ok();
        config.keys.alchemy = std::env::var("ALCHEMY_API_KEY").ok();
        config.cache.dir = std::env::var("DEFI_CACHE_DIR")
            .ok()
            .map(PathBuf::from)
            .or_else(default_cache_dir);
        if let Some(seconds) = std::env::var("DEFI_TIMEOUT_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
        {
            config.http.total_timeout = Duration::from_secs(seconds);
        }
        if let Ok(urls) = std::env::var("DEFI_RPC_URL") {
            let parsed: Vec<String> = urls
                .split(',')
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(str::to_string)
                .collect();
            if !parsed.is_empty() {
                config.base.bsc_rpcs = parsed;
            }
        }
        config
    }
}

fn default_cache_dir() -> Option<PathBuf> {
    std::env::var("LOCALAPPDATA")
        .ok()
        .map(|dir| PathBuf::from(dir).join("defi").join("cache"))
        .or_else(|| {
            std::env::var("XDG_CACHE_HOME")
                .ok()
                .map(|dir| PathBuf::from(dir).join("defi"))
        })
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|dir| PathBuf::from(dir).join(".cache").join("defi"))
        })
}
