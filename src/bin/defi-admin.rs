//! Admin CLI: record human fills, closes, voids, skips, and NAV through the API.

use clap::{Parser, Subcommand};
use defi::config::load_env;
use defi::error::Error;
use serde_json::{json, Value};

#[derive(Parser, Debug)]
#[command(
    name = "defi-admin",
    version,
    about = "Record human fills through the defi advisory API",
    allow_negative_numbers = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Record a fill for a signal; the entry ratio defaults to the latest snapshot
    Fill {
        signal_id: String,
        size_usd: String,
        entry_ratio: Option<String>,
    },
    /// Close an open position with its realised exit value
    Close {
        position_id: String,
        exit_value_usd: String,
    },
    /// Mark a signal as ignored
    Skip { signal_id: String },
    /// Void an open position so its signal can be filled again
    Undo { position_id: String },
    /// Record a portfolio snapshot
    Nav { total_usd: String, cash_usd: String },
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    load_env();
    if let Err(error) = run(cli).await {
        eprintln!("{error}");
        std::process::exit(error.exit_code());
    }
}

async fn run(cli: Cli) -> Result<(), Error> {
    match cli.command {
        Command::Fill {
            signal_id,
            size_usd,
            entry_ratio,
        } => {
            let size_usd = number("size_usd", &size_usd)?;
            let mut body = json!({ "signal_id": signal_id, "size_usd": size_usd });
            if let Some(raw) = entry_ratio {
                body["entry_ratio"] = json!(number("entry_ratio", &raw)?);
            }
            record("/v1/positions", body).await
        }
        Command::Close {
            position_id,
            exit_value_usd,
        } => {
            let exit_value_usd = number("exit_value_usd", &exit_value_usd)?;
            record(
                &format!("/v1/positions/{position_id}/close"),
                json!({ "exit_value_usd": exit_value_usd }),
            )
            .await
        }
        Command::Skip { signal_id } => {
            record(&format!("/v1/signals/{signal_id}/skip"), json!({})).await
        }
        Command::Undo { position_id } => {
            record(&format!("/v1/positions/{position_id}/void"), json!({})).await
        }
        Command::Nav {
            total_usd,
            cash_usd,
        } => {
            let total_usd = number("total_usd", &total_usd)?;
            let cash_usd = number("cash_usd", &cash_usd)?;
            record(
                "/v1/nav",
                json!({ "total_usd": total_usd, "cash_usd": cash_usd }),
            )
            .await
        }
    }
}

/// POST one JSON body and print the response body exactly as the API returned it.
async fn record(path: &str, body: Value) -> Result<(), Error> {
    let base = required("DEFI_API_URL")?;
    let token = required("DEFI_API_TOKEN")?;
    let client = reqwest::Client::new();
    let url = format!("{}{path}", base.trim_end_matches('/'));

    let response = client
        .post(&url)
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .map_err(|error| Error::Network {
            provider: "defi-api",
            message: format!("POST {url}: {error}"),
        })?;
    let status = response.status();
    let text = response.text().await.map_err(|error| Error::Network {
        provider: "defi-api",
        message: format!("reading POST {url}: {error}"),
    })?;
    if !status.is_success() {
        return Err(Error::Api {
            provider: "defi-api",
            message: format!("{status} from POST {url}: {text}"),
        });
    }
    println!("{text}");
    Ok(())
}

fn number(name: &str, raw: &str) -> Result<f64, Error> {
    let value = raw
        .parse::<f64>()
        .map_err(|_| Error::Usage(format!("{name} must be a number, got {raw:?}")))?;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::Usage(format!(
            "{name} must be a finite number, got {raw:?}"
        )))
    }
}

fn required(key: &str) -> Result<String, Error> {
    std::env::var(key)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| Error::Config(format!("{key} is required")))
}
