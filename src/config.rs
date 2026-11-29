//! Runtime configuration: endpoints, keys, limits, cache, and timeouts.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use crate::cache::CacheConfig;
use crate::error::Error;
use crate::http::HttpConfig;
use crate::providers::{alchemy, bsc_rpc, coingecko, dexpaprika, llama, pancakeswap};
use crate::ratelimit::Limits;
use crate::signals::Mode;

/// Loads `.env` from the working directory into the process environment.
///
/// Variables already set in the environment win, and a missing file is not an error —
/// deployed services configure themselves through real environment variables.
pub fn load_env() {
    let path = ".env";
    if !std::path::Path::new(path).is_file() {
        return;
    }
    if let Err(error) = dotenvy::from_path(path) {
        tracing::warn!(path, %error, "could not load the env file");
    }
}

/// Server configuration read from the environment.
#[derive(Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub database_url: String,
    pub api_token: String,
    pub mode: Mode,
    pub port: u16,
    pub discord_webhook_url: Option<String>,
    pub defi_api_url: String,
    pub thresholds_path: PathBuf,
}

impl std::fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppConfig")
            .field("database_url", &self.database_url)
            .field("api_token", &"***")
            .field("mode", &self.mode)
            .field("port", &self.port)
            .field("discord_webhook_url", &self.discord_webhook_url)
            .field("defi_api_url", &self.defi_api_url)
            .field("thresholds_path", &self.thresholds_path)
            .finish()
    }
}

impl AppConfig {
    pub fn from_env() -> Result<Self, Error> {
        let vars: HashMap<String, String> = std::env::vars().collect();
        Self::from_map(&vars)
    }

    pub fn from_map(map: &HashMap<String, String>) -> Result<Self, Error> {
        let database_url = required(map, "DATABASE_URL")?;
        let api_token = required(map, "DEFI_API_TOKEN")?;

        let mode = match map.get("DEFI_MODE") {
            Some(raw) => raw.parse()?,
            None => Mode::Paper,
        };

        let port = match map.get("PORT") {
            Some(raw) => raw
                .parse()
                .map_err(|_| Error::Config(format!("PORT must be a valid u16, got {raw:?}")))?,
            None => 3000,
        };

        let defi_api_url = map
            .get("DEFI_API_URL")
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| "http://127.0.0.1:3000".to_string());
        let thresholds_path = map
            .get("DEFI_THRESHOLDS_PATH")
            .filter(|value| !value.trim().is_empty())
            .cloned()
            .map_or_else(|| PathBuf::from("config/signals.toml"), PathBuf::from);

        Ok(Self {
            database_url,
            api_token,
            mode,
            port,
            discord_webhook_url: map
                .get("DISCORD_WEBHOOK_URL")
                .filter(|value| !value.trim().is_empty())
                .cloned(),
            defi_api_url,
            thresholds_path,
        })
    }
}

fn required(map: &HashMap<String, String>, key: &str) -> Result<String, Error> {
    map.get(key)
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .ok_or_else(|| Error::Config(format!("{key} is required")))
}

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
            bsc_rpcs: bsc_rpc::DEFAULT_RPCS
                .iter()
                .map(|s| s.to_string())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Config {
    pub http: HttpConfig,
    pub cache: CacheConfig,
    pub keys: Keys,
    pub limits: Limits,
    pub base: BaseUrls,
    pub refresh: bool,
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
