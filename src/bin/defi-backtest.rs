//! Backtest the weekly rotation rules on DefiLlama history. Needs no database.

use chrono::Utc;

use defi::api::Defi;
use defi::backtest;
use defi::config::{load_env, Config};
use defi::error::Error;
use defi::signals::rotation::RotationThresholds;

#[tokio::main]
async fn main() {
    load_env();
    if let Err(error) = run().await {
        eprintln!("{error}");
        std::process::exit(error.exit_code());
    }
}

async fn run() -> Result<(), Error> {
    let text = std::fs::read_to_string("config/signals.toml")?;
    let thresholds = RotationThresholds::from_toml(&text)?;
    let defi = Defi::new(Config::from_env())?;
    println!("{}", backtest::run(&defi, &thresholds, Utc::now()).await?);
    Ok(())
}
