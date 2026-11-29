//! Cron entry point: run one deterministic advisory job and exit.

use chrono::Utc;
use clap::{Parser, Subcommand};

use defi::api::Defi;
use defi::config::{load_env, AppConfig, Config};
use defi::error::Error;
use defi::jobs::lp;
use defi::signals::lp::LpThresholds;
use defi::store::Db;

#[derive(Parser)]
#[command(name = "defi-cron", about = "Run one advisory job for a scheduler")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Collect LP snapshots and emit ENTER / EXIT / NO_DATA / REVIEW signals.
    Lp,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stdout)
        .with_max_level(tracing::Level::INFO)
        .try_init();
    load_env();
    if let Err(error) = run(cli).await {
        eprintln!("{error}");
        std::process::exit(error.exit_code());
    }
}

async fn run(cli: Cli) -> Result<(), Error> {
    let app = AppConfig::from_env()?;
    let thresholds_text = std::fs::read_to_string(&app.thresholds_path)?;
    let thresholds = LpThresholds::from_toml(&thresholds_text)?;
    let db = Db::connect(&app.database_url).await?;
    db.migrate().await?;
    let defi = Defi::new(Config::from_env())?;

    match cli.command {
        Command::Lp => {
            let stats = lp::run(&defi, &db, &thresholds, app.mode, Utc::now()).await?;
            println!(
                "lp: candidates={} snapshots={} entered={} exited={} no_data={}",
                stats.candidates, stats.snapshots, stats.entered, stats.exited, stats.no_data
            );
        }
    }
    Ok(())
}
