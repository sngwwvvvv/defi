//! Per-provider rolling-window rate limiting.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    Llama,
    CoinGecko,
    Alchemy,
    DexPaprika,
    PancakeStatic,
    BscRpc,
}

impl Provider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Provider::Llama => "llama",
            Provider::CoinGecko => "coingecko",
            Provider::Alchemy => "alchemy",
            Provider::DexPaprika => "dexpaprika",
            Provider::PancakeStatic => "pancakeswap_static",
            Provider::BscRpc => "bsc_rpc",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limit {
    pub max: u32,
    pub window: Duration,
}

/// Per-provider request budgets. Values come from the design doc's §8.3 table.
#[derive(Debug, Clone)]
pub struct Limits(HashMap<Provider, Limit>);

impl Default for Limits {
    fn default() -> Self {
        let minute = Duration::from_secs(60);
        let rows = [
            (Provider::Llama, 300),
            (Provider::CoinGecko, 5),
            (Provider::Alchemy, 900),
            (Provider::DexPaprika, 15),
            (Provider::PancakeStatic, 30),
            (Provider::BscRpc, 300),
        ];
        Self(
            rows.into_iter()
                .map(|(p, max)| {
                    (
                        p,
                        Limit {
                            max,
                            window: minute,
                        },
                    )
                })
                .collect(),
        )
    }
}

impl Limits {
    /// A limiter table containing only one provider (tests, one-shot CLIs).
    pub fn custom(provider: Provider, max: u32, window: Duration) -> Self {
        Self(HashMap::from([(provider, Limit { max, window })]))
    }

    pub fn get(&self, provider: Provider) -> Limit {
        self.0.get(&provider).copied().unwrap_or(Limit {
            max: 60,
            window: Duration::from_secs(60),
        })
    }

    pub fn set(&mut self, provider: Provider, max: u32, window: Duration) {
        self.0.insert(provider, Limit { max, window });
    }
}

pub struct RateLimiter {
    limits: Limits,
    state: Mutex<HashMap<Provider, VecDeque<Instant>>>,
}

impl RateLimiter {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            state: Mutex::new(HashMap::new()),
        }
    }

    /// Waits until one request fits inside the provider's rolling window.
    pub async fn acquire(&self, provider: Provider) {
        let limit = self.limits.get(provider);
        loop {
            let wait = {
                let mut state = self.state.lock().await;
                let queue = state.entry(provider).or_default();
                let now = Instant::now();
                while let Some(front) = queue.front() {
                    if now.saturating_duration_since(*front) >= limit.window {
                        queue.pop_front();
                    } else {
                        break;
                    }
                }
                if queue.len() < limit.max as usize {
                    queue.push_back(now);
                    None
                } else {
                    queue
                        .front()
                        .map(|front| (*front + limit.window).saturating_duration_since(now))
                }
            };
            match wait {
                None => return,
                Some(delay) if delay.is_zero() => continue,
                Some(delay) => tokio::time::sleep(delay).await,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn default_limits_match_spec() {
        let limits = Limits::default();
        assert_eq!(limits.get(Provider::CoinGecko).max, 5);
        assert_eq!(
            limits.get(Provider::CoinGecko).window,
            Duration::from_secs(60)
        );
        assert_eq!(limits.get(Provider::Alchemy).max, 900);
    }

    #[tokio::test(start_paused = true)]
    async fn limiter_waits_after_budget_is_spent() {
        let l = RateLimiter::new(Limits::custom(
            Provider::CoinGecko,
            2,
            Duration::from_secs(60),
        ));
        l.acquire(Provider::CoinGecko).await;
        l.acquire(Provider::CoinGecko).await;
        let start = tokio::time::Instant::now();
        l.acquire(Provider::CoinGecko).await;
        assert!(start.elapsed() >= Duration::from_secs(60));
    }

    #[tokio::test(start_paused = true)]
    async fn providers_have_independent_budgets() {
        let l = RateLimiter::new(Limits::custom(
            Provider::CoinGecko,
            1,
            Duration::from_secs(60),
        ));
        l.acquire(Provider::CoinGecko).await;
        let start = tokio::time::Instant::now();
        l.acquire(Provider::Llama).await;
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn provider_names_are_stable() {
        assert_eq!(Provider::CoinGecko.as_str(), "coingecko");
        assert_eq!(Provider::BscRpc.as_str(), "bsc_rpc");
    }
}
