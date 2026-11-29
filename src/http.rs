//! The single HTTP path every provider goes through: timeouts, retries,
//! rate limiting, caching, and vendor error classification.

use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};

use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::cache::Cache;
use crate::error::Error;
use crate::ratelimit::{Provider, RateLimiter};

#[derive(Debug, Clone)]
pub struct HttpConfig {
    pub connect_timeout: Duration,
    pub total_timeout: Duration,
    pub max_retries: u32,
    pub user_agent: String,
    pub backoff_base: Duration,
    pub max_total_wait: Duration,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            total_timeout: Duration::from_secs(30),
            max_retries: 3,
            user_agent: "defi-rs/2.0".to_string(),
            backoff_base: Duration::from_millis(500),
            max_total_wait: Duration::from_secs(30),
        }
    }
}

pub struct HttpClient {
    client: reqwest::Client,
    config: HttpConfig,
    limiter: RateLimiter,
    cache: Option<Arc<Cache>>,
}

impl HttpClient {
    pub fn new(
        config: HttpConfig,
        limiter: RateLimiter,
        cache: Option<Arc<Cache>>,
    ) -> Result<Self, Error> {
        let client = reqwest::Client::builder()
            .connect_timeout(config.connect_timeout)
            .timeout(config.total_timeout)
            .user_agent(config.user_agent.clone())
            .build()
            .map_err(|e| Error::Config(format!("http client: {e}")))?;
        Ok(Self {
            client,
            config,
            limiter,
            cache,
        })
    }

    pub async fn get_json<T: DeserializeOwned>(
        &self,
        provider: Provider,
        url: &str,
        query: &[(&str, String)],
    ) -> Result<T, Error> {
        let bytes = self
            .execute(provider, Method::GET, url, query, &[], None)
            .await?;
        parse_json(provider, &bytes)
    }

    pub async fn get_json_cached<T: DeserializeOwned>(
        &self,
        provider: Provider,
        url: &str,
        query: &[(&str, String)],
        ttl: Duration,
    ) -> Result<T, Error> {
        let key = cache_key(provider, "GET", url, query, None);
        if let Some(bytes) = self.cached(&key) {
            return parse_json(provider, &bytes);
        }
        let bytes = self
            .execute(provider, Method::GET, url, query, &[], None)
            .await?;
        let parsed = parse_json(provider, &bytes)?;
        self.store(&key, &bytes, ttl);
        Ok(parsed)
    }

    pub async fn get_bytes(&self, provider: Provider, url: &str) -> Result<Vec<u8>, Error> {
        self.execute(provider, Method::GET, url, &[], &[], None)
            .await
    }

    /// POST raw bytes with no JSON classification. JSON-RPC callers inspect
    /// protocol-level `error` objects themselves.
    pub async fn post_bytes(
        &self,
        provider: Provider,
        url: &str,
        body: &[u8],
    ) -> Result<Vec<u8>, Error> {
        self.execute(provider, Method::POST, url, &[], &[], Some(body.to_vec()))
            .await
    }

    /// GET with extra headers and an optional cache TTL. Used by DexPaprika,
    /// whose free key travels in a bare `Authorization` header.
    pub async fn get_json_with<T: DeserializeOwned>(
        &self,
        provider: Provider,
        url: &str,
        query: &[(&str, String)],
        headers: &[(&str, String)],
        ttl: Option<Duration>,
    ) -> Result<T, Error> {
        let key = cache_key_with_headers(provider, "GET", url, query, headers);
        if let Some(ttl) = ttl {
            if let Some(bytes) = self.cached(&key) {
                return parse_json(provider, &bytes);
            }
            let bytes = self
                .execute(provider, Method::GET, url, query, headers, None)
                .await?;
            let parsed = parse_json(provider, &bytes)?;
            self.store(&key, &bytes, ttl);
            return Ok(parsed);
        }
        let bytes = self
            .execute(provider, Method::GET, url, query, headers, None)
            .await?;
        parse_json(provider, &bytes)
    }

    pub async fn post_json<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        provider: Provider,
        url: &str,
        body: &B,
    ) -> Result<T, Error> {
        let bytes =
            serde_json::to_vec(body).map_err(|e| Error::Config(format!("request body: {e}")))?;
        let raw = self
            .execute(provider, Method::POST, url, &[], &[], Some(bytes))
            .await?;
        parse_json(provider, &raw)
    }

    pub async fn post_json_cached<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        provider: Provider,
        url: &str,
        body: &B,
        ttl: Duration,
    ) -> Result<T, Error> {
        let bytes =
            serde_json::to_vec(body).map_err(|e| Error::Config(format!("request body: {e}")))?;
        let key = cache_key(provider, "POST", url, &[], Some(&bytes));
        if let Some(cached) = self.cached(&key) {
            return parse_json(provider, &cached);
        }
        let raw = self
            .execute(provider, Method::POST, url, &[], &[], Some(bytes))
            .await?;
        let parsed = parse_json(provider, &raw)?;
        self.store(&key, &raw, ttl);
        Ok(parsed)
    }

    pub async fn post_json_raw<T: DeserializeOwned>(
        &self,
        provider: Provider,
        url: &str,
        body: &[u8],
    ) -> Result<T, Error> {
        let raw = self
            .execute(provider, Method::POST, url, &[], &[], Some(body.to_vec()))
            .await?;
        parse_json(provider, &raw)
    }

    fn cached(&self, key: &str) -> Option<Vec<u8>> {
        self.cache.as_ref().and_then(|c| c.get(key))
    }

    fn store(&self, key: &str, bytes: &[u8], ttl: Duration) {
        if let Some(cache) = self.cache.as_ref() {
            cache.put(key, bytes, ttl);
        }
    }

    async fn execute(
        &self,
        provider: Provider,
        method: Method,
        url: &str,
        query: &[(&str, String)],
        headers: &[(&str, String)],
        body: Option<Vec<u8>>,
    ) -> Result<Vec<u8>, Error> {
        let mut attempt = 0u32;
        let mut waited = Duration::ZERO;
        loop {
            self.limiter.acquire(provider).await;

            let mut request = self.client.request(method.clone(), url);
            if !query.is_empty() {
                request = request.query(query);
            }
            for (name, value) in headers {
                request = request.header(*name, value);
            }
            if let Some(raw) = body.as_ref() {
                request = request
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(raw.clone());
            }

            let response = match request.send().await {
                Ok(response) => response,
                Err(err) if is_retryable_transport(&err) && attempt < self.config.max_retries => {
                    let delay = self.backoff(attempt);
                    if waited.saturating_add(delay) > self.config.max_total_wait {
                        return Err(Error::Network {
                            provider: provider.as_str(),
                            message: err.to_string(),
                        });
                    }
                    tokio::time::sleep(delay).await;
                    waited = waited.saturating_add(delay);
                    attempt += 1;
                    continue;
                }
                Err(err) => {
                    return Err(Error::Network {
                        provider: provider.as_str(),
                        message: err.to_string(),
                    })
                }
            };

            let status = response.status().as_u16();
            let header_retry = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| parse_retry_after(v, Utc::now()));
            let bytes = match response.bytes().await {
                Ok(bytes) => bytes.to_vec(),
                Err(err) => {
                    return Err(Error::Network {
                        provider: provider.as_str(),
                        message: err.to_string(),
                    })
                }
            };

            if status == 429 || is_transient(status) {
                let retry_after = header_retry.or_else(|| retry_after_from_body(&bytes));
                if attempt < self.config.max_retries {
                    let delay = retry_after
                        .filter(|d| !d.is_zero())
                        .unwrap_or_else(|| self.backoff(attempt));
                    if waited.saturating_add(delay) > self.config.max_total_wait {
                        return Err(if status == 429 {
                            Error::RateLimited {
                                provider: provider.as_str(),
                                retry_after: Some(delay),
                            }
                        } else {
                            Error::Http {
                                provider: provider.as_str(),
                                status,
                                url: url.to_string(),
                                body: snippet(&bytes),
                            }
                        });
                    }
                    tokio::time::sleep(delay).await;
                    waited = waited.saturating_add(delay);
                    attempt += 1;
                    continue;
                }
                return Err(if status == 429 {
                    Error::RateLimited {
                        provider: provider.as_str(),
                        retry_after,
                    }
                } else {
                    Error::Http {
                        provider: provider.as_str(),
                        status,
                        url: url.to_string(),
                        body: snippet(&bytes),
                    }
                });
            }

            if StatusCode::from_u16(status)
                .map(|s| s.is_success())
                .unwrap_or(false)
            {
                return Ok(bytes);
            }
            if status == 402 {
                return Err(Error::QuotaExceeded {
                    provider: provider.as_str(),
                    message: envelope_message(&bytes).unwrap_or_else(|| snippet(&bytes)),
                });
            }
            if status == 404 {
                return Err(Error::NotFound {
                    kind: "http",
                    query: url.to_string(),
                });
            }
            return Err(Error::Http {
                provider: provider.as_str(),
                status,
                url: url.to_string(),
                body: snippet(&bytes),
            });
        }
    }

    fn backoff(&self, attempt: u32) -> Duration {
        let factor = 2u32.saturating_pow(attempt.min(6));
        let base = self.config.backoff_base.saturating_mul(factor);
        // 吏?0% jitter from the sub-second clock; good enough to spread retries.
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let jitter = 0.8 + (nanos % 400) as f64 / 1000.0;
        base.mul_f64(jitter)
    }
}

fn is_transient(status: u16) -> bool {
    matches!(status, 408 | 500 | 502 | 503 | 504)
}

fn is_retryable_transport(err: &reqwest::Error) -> bool {
    err.is_timeout() || err.is_connect() || err.is_request()
}

fn cache_key(
    provider: Provider,
    method: &str,
    url: &str,
    query: &[(&str, String)],
    body: Option<&[u8]>,
) -> String {
    let mut key = format!("{}|{}|{}", provider.as_str(), method, url);
    for (k, v) in query {
        key.push('|');
        key.push_str(k);
        key.push('=');
        key.push_str(v);
    }
    if let Some(raw) = body {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        raw.hash(&mut hasher);
        key.push_str(&format!("|body={:016x}", hasher.finish()));
    }
    key
}

fn cache_key_with_headers(
    provider: Provider,
    method: &str,
    url: &str,
    query: &[(&str, String)],
    headers: &[(&str, String)],
) -> String {
    let mut key = cache_key(provider, method, url, query, None);
    if !headers.is_empty() {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for (name, value) in headers {
            name.hash(&mut hasher);
            value.hash(&mut hasher);
        }
        key.push_str(&format!("|h={:016x}", hasher.finish()));
    }
    key
}

/// `Retry-After` is either delta-seconds or an HTTP-date (RFC 7231).
fn parse_retry_after(value: &str, now: DateTime<Utc>) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let when = DateTime::parse_from_rfc2822(value)
        .ok()?
        .with_timezone(&Utc);
    Some(
        when.signed_duration_since(now)
            .to_std()
            .unwrap_or(Duration::ZERO),
    )
}

fn retry_after_from_body(bytes: &[u8]) -> Option<Duration> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    value
        .get("retry_after")
        .and_then(|v| v.as_u64())
        .map(Duration::from_secs)
}

fn parse_json<T: DeserializeOwned>(provider: Provider, bytes: &[u8]) -> Result<T, Error> {
    if let Some(message) = top_level_error(bytes) {
        return Err(Error::Api {
            provider: provider.as_str(),
            message,
        });
    }
    serde_json::from_slice::<T>(bytes).map_err(|source| Error::Decode {
        provider: provider.as_str(),
        source,
        snippet: snippet(bytes),
    })
}

/// Vendors that answer 200 with an error envelope. Scanning the first 4 KiB
/// keeps 10-70 MB payloads from being parsed twice.
fn top_level_error(bytes: &[u8]) -> Option<String> {
    let head = &bytes[..bytes.len().min(4096)];
    let marker = head.windows(7).any(|window| window == b"\"error\"")
        || head.windows(8).any(|window| window == b"\"errors\"")
        || head.windows(8).any(|window| window == b"\"status\"");
    if !marker {
        return None;
    }
    envelope_message(bytes)
}

/// Vendors that answer HTTP 200 with an error envelope.
fn envelope_message(bytes: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if let Some(error) = value.get("error") {
        if let Some(message) = value.get("message").and_then(|m| m.as_str()) {
            return Some(message.to_string());
        }
        if let Some(message) = error.as_str() {
            return Some(message.to_string());
        }
        if let Some(message) = error.get("message").and_then(|m| m.as_str()) {
            return Some(message.to_string());
        }
    }
    if let Some(message) = value
        .get("errors")
        .and_then(|e| e.as_array())
        .and_then(|e| e.first())
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        return Some(message.to_string());
    }
    value
        .pointer("/status/error_message")
        .and_then(|m| m.as_str())
        .map(|m| m.to_string())
}

fn snippet(bytes: &[u8]) -> String {
    let end = bytes.len().min(200);
    String::from_utf8_lossy(&bytes[..end]).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_http_date_accepts_the_gmt_form() {
        let now = DateTime::parse_from_rfc2822("Sun, 29 Nov 2026 11:59:00 +0000")
            .unwrap()
            .with_timezone(&Utc);
        let delay = parse_retry_after("Sun, 29 Nov 2026 12:00:00 GMT", now).unwrap();
        assert_eq!(delay, Duration::from_secs(60));
    }
}
