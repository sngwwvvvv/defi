use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;

use defi::api::{Defi, HistoryProvider, HistoryRequest};
use defi::config::Config;
use defi::error::Error;
use defi::math::{compare, iloss_surface, impermanent_loss, CompareInput, SurfaceInput};
use defi::providers::dexpaprika::{DexFilter, PoolFilter};
use defi::providers::llama::PricePoint;
use defi::providers::pancakeswap::TokenQuery;
use defi::ratelimit::Provider as RateProvider;
use defi::types::{Address, Pct, Ratio, TimeSeries};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum OutputFormat {
    Text,
    Json,
    Csv,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SortKey {
    Tvl,
    Name,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ProviderArg {
    Auto,
    #[value(name = "coingecko")]
    CoinGecko,
    Alchemy,
}

#[derive(Parser, Debug)]
#[command(name = "defi", version, about = "Type-safe DeFi analytics")]
struct Cli {
    #[arg(long, global = true, value_enum, default_value = "text")]
    format: OutputFormat,

    #[arg(long, global = true)]
    no_cache: bool,

    #[arg(long, global = true)]
    refresh: bool,

    #[arg(long, global = true, default_value_t = 30)]
    timeout: u64,

    #[arg(long, global = true)]
    verbose: bool,

    /// Override a provider budget, e.g. --rate-limit coingecko=10
    #[arg(long, global = true)]
    rate_limit: Vec<String>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Impermanent loss for a price ratio (0.8 = token A fell 20% vs B)
    Iloss {
        #[arg(long)]
        ratio: f64,
    },
    /// Compare buy & hold, staking, and farming
    Compare {
        #[arg(long)]
        days: u32,
        #[arg(long, default_value_t = 0.0)]
        var_a: f64,
        #[arg(long, default_value_t = 0.0)]
        var_b: f64,
        #[arg(long, default_value_t = 0.0)]
        rw_a: f64,
        #[arg(long, default_value_t = 0.0)]
        rw_b: f64,
        #[arg(long, default_value_t = 0.0)]
        rw_ab: f64,
        #[arg(long, default_value_t = 0.0)]
        fees_ab: f64,
    },
    /// List DeFi protocols with current TVL
    Protocols {
        #[arg(long)]
        chain: Option<String>,
        #[arg(long, value_enum, default_value = "tvl")]
        sort: SortKey,
        #[arg(long)]
        top: Option<usize>,
    },
    /// Metadata and historical TVL for one protocol
    Protocol { slug: String },
    /// Aggregate or per-chain DeFi TVL history
    ChainTvl {
        #[arg(long)]
        chain: Option<String>,
        /// Use the legacy /charts series (double-counts liquid staking)
        #[arg(long)]
        legacy_charts: bool,
        /// Write a PNG line chart (needs --features plot)
        #[arg(long)]
        png: Option<PathBuf>,
    },
    /// Spot price for CoinGecko ids in one or more currencies
    Price {
        /// Comma-separated CoinGecko ids, e.g. bitcoin,ethereum
        ids: String,
        #[arg(long, default_value = "usd")]
        vs: String,
    },
    /// Top coins by market cap
    CoinMarkets {
        #[arg(long, default_value_t = 1)]
        page: u32,
        #[arg(long, default_value_t = 250)]
        per_page: u32,
    },
    /// All CoinGecko ids with contract platforms
    CoinIds,
    /// Exchange markets for one coin
    Markets {
        #[arg(long)]
        coin_id: String,
    },
    /// Price history; >365 days needs ALCHEMY_API_KEY
    History {
        coin_id: String,
        #[arg(long, default_value_t = 365)]
        days: u32,
        #[arg(long, value_enum, default_value = "auto")]
        provider: ProviderArg,
        #[arg(long)]
        symbol: Option<String>,
        #[arg(long)]
        network: Option<String>,
        #[arg(long)]
        address: Option<String>,
        /// Write a PNG line chart (needs --features plot)
        #[arg(long)]
        png: Option<PathBuf>,
    },
    /// Bulk BSC tokens (DexPaprika)
    DexTokens {
        #[arg(long)]
        dex: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
        /// Page through every result (needs DEXPAPRIKA_API_KEY)
        #[arg(long)]
        all: bool,
    },
    /// Bulk BSC pools (DexPaprika)
    DexPools {
        #[arg(long)]
        dex: Option<String>,
        #[arg(long, default_value_t = 100)]
        limit: u32,
        #[arg(long)]
        all: bool,
    },
    /// One BSC token by address or curated symbol
    DexToken { input: String },
    /// Exact PancakeSwap V2 pair by address or curated symbol
    DexPair { base: String, quote: String },
    /// IL/LP-value surface for two BSC tokens
    IlossSurface {
        #[arg(long)]
        base: String,
        #[arg(long)]
        quote: String,
        #[arg(long, default_value_t = 100.0)]
        value: f64,
        #[arg(long, default_value_t = 0.0)]
        base_pct: f64,
        #[arg(long, default_value_t = 0.0)]
        quote_pct: f64,
        #[arg(long, default_value_t = 100)]
        steps: usize,
        #[arg(long)]
        grid: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    if cli.verbose {
        let _ = tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_max_level(tracing::Level::INFO)
            .try_init();
    }
    if let Err(err) = run(cli).await {
        eprintln!("{err}");
        std::process::exit(err.exit_code());
    }
}

async fn run(cli: Cli) -> Result<(), Error> {
    match &cli.command {
        Command::Iloss { ratio } => {
            let pct = impermanent_loss(Ratio::new(*ratio)?);
            if cli.format == OutputFormat::Json {
                print_json(&serde_json::json!({ "iloss": pct.get() }))?;
            } else {
                println!("{pct}");
            }
            return Ok(());
        }
        Command::Compare {
            days,
            var_a,
            var_b,
            rw_a,
            rw_b,
            rw_ab,
            fees_ab,
        } => {
            let result = compare(&CompareInput {
                days: *days,
                var_a: Pct::from_percent(*var_a),
                var_b: Pct::from_percent(*var_b),
                rw_pool_a: Pct::from_percent(*rw_a),
                rw_pool_b: Pct::from_percent(*rw_b),
                rw_pool_ab: Pct::from_percent(*rw_ab),
                fees_ab: Pct::from_percent(*fees_ab),
            });
            if cli.format == OutputFormat::Json {
                print_json(&result)?;
            } else {
                println!("buy_hold {}", result.buy_hold);
                println!("stake    {}", result.stake);
                println!("farm     {}", result.farm);
                println!("best     {:?}", result.best);
            }
            return Ok(());
        }
        _ => {}
    }

    let mut config = Config::from_env();
    config.http.total_timeout = Duration::from_secs(cli.timeout);
    if cli.no_cache || cli.refresh {
        config.cache.enabled = false;
    }
    apply_rate_limits(&mut config, &cli.rate_limit)?;
    let defi = Defi::new(config)?;

    match cli.command {
        Command::Protocols { chain, sort, top } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            let mut rows = defi.protocols().await?;
            if let Some(chain) = chain.as_deref() {
                rows.retain(|protocol| {
                    protocol.chain.as_deref() == Some(chain)
                        || protocol.chains.iter().any(|c| c == chain)
                });
            }
            match sort {
                SortKey::Tvl => rows.sort_by(|a, b| {
                    b.tvl
                        .unwrap_or(0.0)
                        .partial_cmp(&a.tvl.unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal)
                }),
                SortKey::Name => rows.sort_by(|a, b| a.name.cmp(&b.name)),
            }
            if let Some(top) = top {
                rows.truncate(top);
            }
            print_json(&rows)
        }
        Command::Protocol { slug } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            print_json(&defi.protocol(&slug).await?)
        }
        Command::ChainTvl {
            chain,
            legacy_charts,
            png,
        } => {
            let series = if legacy_charts {
                defi.legacy_charts().await?
            } else {
                defi.chain_tvl(chain.as_deref()).await?
            };
            match png {
                Some(path) => write_line_png(&series, &path),
                None => print_series(&series, cli.format),
            }
        }
        Command::Price { ids, vs } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            let ids: Vec<_> = ids
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(defi::types::CoinId::new)
                .collect();
            let vs: Vec<_> = vs
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(defi::types::Currency::new)
                .collect();
            print_json(&defi.price(&ids, &vs).await?)
        }
        Command::CoinMarkets { page, per_page } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            print_json(&defi.coin_markets(page, per_page).await?)
        }
        Command::CoinIds => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            print_json(&defi.coin_ids().await?)
        }
        Command::Markets { coin_id } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            print_json(
                &defi
                    .exchange_markets(&defi::types::CoinId::new(coin_id))
                    .await?,
            )
        }
        Command::History {
            coin_id,
            days,
            provider,
            symbol,
            network,
            address,
            png,
        } => {
            let mut request = HistoryRequest::new(coin_id, "usd", days);
            request.provider = match provider {
                ProviderArg::Auto => HistoryProvider::Auto,
                ProviderArg::CoinGecko => HistoryProvider::CoinGecko,
                ProviderArg::Alchemy => HistoryProvider::Alchemy,
            };
            request.override_symbol = symbol;
            match (network, address) {
                (Some(network), Some(address)) => {
                    request.override_contract = Some((network, Address::parse(&address)?));
                }
                (None, None) => {}
                _ => {
                    return Err(Error::Config(
                        "--network and --address must be given together".to_string(),
                    ))
                }
            }
            let series = defi.history(&request).await?;
            match png {
                Some(path) => write_line_png(&series, &path),
                None => print_series(&series, cli.format),
            }
        }
        Command::DexTokens { dex, limit, all } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            print_json(&defi.dex_tokens(&DexFilter { dex, limit }, all).await?)
        }
        Command::DexPools { dex, limit, all } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            print_json(&defi.dex_pools(&PoolFilter { dex, limit }, all).await?)
        }
        Command::DexToken { input } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            let address = resolve_address(&defi, &input).await?;
            print_json(&defi.dex_token(&address).await?)
        }
        Command::DexPair { base, quote } => {
            if cli.format == OutputFormat::Csv {
                return Err(csv_only_for_series());
            }
            let base = resolve_address(&defi, &base).await?;
            let quote = resolve_address(&defi, &quote).await?;
            print_json(&defi.dex_pair(&base, &quote).await?)
        }
        Command::IlossSurface {
            base,
            quote,
            value,
            base_pct,
            quote_pct,
            steps,
            grid,
        } => {
            let base = resolve_address(&defi, &base).await?;
            let quote = resolve_address(&defi, &quote).await?;
            let key_base = format!("bsc:{base}");
            let key_quote = format!("bsc:{quote}");
            let prices = defi.prices(&[key_base.clone(), key_quote.clone()]).await?;
            let spot_base = price_of(&prices, &key_base)?;
            let spot_quote = price_of(&prices, &key_quote)?;
            let surface = iloss_surface(
                &SurfaceInput {
                    value_usd: value,
                    base,
                    quote,
                    base_pct: Pct::from_percent(base_pct),
                    quote_pct: Pct::from_percent(quote_pct),
                    steps,
                    max_pct: 300,
                },
                spot_base,
                spot_quote,
            )?;
            match grid {
                Some(path) => {
                    let mut text =
                        String::from("price_base_usd,price_quote_usd,ratio,il_pct,lp_value_usd\n");
                    for point in &surface.grid {
                        text.push_str(&format!(
                            "{},{},{},{},{}\n",
                            point.price_base_usd,
                            point.price_quote_usd,
                            point.ratio.get(),
                            point.il.get(),
                            point.lp_value_usd
                        ));
                    }
                    std::fs::write(path, text)?;
                    Ok(())
                }
                None => print_json(&surface.point),
            }
        }
        Command::Iloss { .. } | Command::Compare { .. } => Ok(()),
    }
}

fn csv_only_for_series() -> Error {
    Error::Config("--format csv is only available for time series".to_string())
}

fn print_json<T: Serialize>(value: &T) -> Result<(), Error> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|err| Error::Config(format!("json output: {err}")))?;
    println!("{text}");
    Ok(())
}

fn print_series(series: &TimeSeries, format: OutputFormat) -> Result<(), Error> {
    match format {
        OutputFormat::Text | OutputFormat::Json => print_json(series),
        OutputFormat::Csv => {
            println!("date,value");
            for point in series.points() {
                println!("{},{}", point.ts.to_rfc3339(), point.value);
            }
            Ok(())
        }
    }
}

fn price_of(prices: &HashMap<String, PricePoint>, key: &str) -> Result<f64, Error> {
    prices
        .iter()
        .find(|(candidate, _)| candidate.eq_ignore_ascii_case(key))
        .map(|(_, point)| point.price)
        .ok_or_else(|| Error::NotFound {
            kind: "price",
            query: key.to_string(),
        })
}

async fn resolve_address(defi: &Defi, input: &str) -> Result<Address, Error> {
    if let Ok(address) = Address::parse(input) {
        return Ok(address);
    }
    let token = defi
        .resolve_token(&TokenQuery {
            input: input.to_string(),
        })
        .await?;
    Ok(token.address)
}

fn apply_rate_limits(config: &mut Config, entries: &[String]) -> Result<(), Error> {
    for entry in entries {
        let (name, max) = entry.split_once('=').ok_or_else(|| {
            Error::Config(format!("--rate-limit expects provider=N, got {entry:?}"))
        })?;
        let provider = match name {
            "llama" => RateProvider::Llama,
            "coingecko" => RateProvider::CoinGecko,
            "alchemy" => RateProvider::Alchemy,
            "dexpaprika" => RateProvider::DexPaprika,
            "pancakeswap_static" => RateProvider::PancakeStatic,
            "bsc_rpc" => RateProvider::BscRpc,
            other => {
                return Err(Error::Config(format!(
                    "unknown provider in --rate-limit: {other:?}"
                )))
            }
        };
        let max: u32 = max
            .parse()
            .map_err(|_| Error::Config(format!("--rate-limit needs a number, got {max:?}")))?;
        config.limits.set(provider, max, Duration::from_secs(60));
    }
    Ok(())
}

fn write_line_png(series: &TimeSeries, path: &std::path::Path) -> Result<(), Error> {
    #[cfg(feature = "plot")]
    {
        defi::plot::write_line_png(series, path)
    }
    #[cfg(not(feature = "plot"))]
    {
        let _ = (series, path);
        Err(Error::Config(
            "--png needs a build with --features plot".to_string(),
        ))
    }
}
