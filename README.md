# defi

Type-safe DeFi analytics in Rust: protocol TVL, token prices and history,
impermanent-loss math, and PancakeSwap (BSC) token/pair data.

This is a port of the original Python `defi` library. The Python code is archived
under `legacy/python/` and is no longer maintained. See
[`docs/MIGRATION.md`](docs/MIGRATION.md) for the breaking changes.

## Build

Requires the pinned toolchain (Rust 1.100.1, installed automatically by rustup):

```sh
cargo build --release
cargo test
```

Optional PNG charts:

```sh
cargo build --release --features plot
```

## Environment

Every binary loads `.env` from the working directory on startup (real environment variables win, a
missing file is fine). Copy `.env.example` to `.env` — it lists required and optional variables per
process. Deployments set the same variables directly in the platform.

| Variable | Purpose |
|---|---|
| `ALCHEMY_API_KEY` | Required for price history longer than 365 days (free key, no card) |
| `DEXPAPRIKA_API_KEY` | Raises DexPaprika limits and enables `--all` paging (free key) |
| `DEFI_CACHE_DIR` | Cache directory (default: `%LOCALAPPDATA%\defi\cache`, `$XDG_CACHE_HOME/defi`, or `~/.cache/defi`) |
| `DEFI_RPC_URL` | Comma-separated BSC RPC endpoints (default: `bsc-rpc.publicnode.com`) |
| `DEFI_TIMEOUT_SECS` | Per-request timeout in seconds (default: 30) |
| `DATABASE_URL` | PostgreSQL connection string for `defi-api`, `defi-cron`, and integration tests |
| `DEFI_API_TOKEN` | Bearer token the API requires and `defi-admin` sends |
| `DEFI_API_URL` | Advisory API base URL for `defi-admin` (required) |
| `DEFI_MODE` | Execution mode: `OFF`, `PAPER` (default), or `LIVE` |

Alchemy keys are **per app, not per chain**: one app (and one key) can cover
Ethereum, BSC, and Base at once.

## Advisory server and admin CLI

```sh
cargo run --features server --bin defi-api
cargo run --features server --bin defi-cron -- lp
cargo run --features server --bin defi-cron -- rotation
cargo run --features cli --bin defi-admin -- nav 10000 4000
cargo run --features backtest --bin defi-backtest
```

`defi-backtest` needs no environment variables or database. It fetches about 425 days of history from
DefiLlama, prints the train/holdout table for the rotation rules, and its verdict is informational until
Plan 4's paper-trading gate. Set `DEFI_TIMEOUT_SECS=120` for the large `/protocol/{slug}` responses.

`defi-admin` records what you actually did and is the only write path into the
advisory database. It needs `DEFI_API_URL` and `DEFI_API_TOKEN` and prints the
API response verbatim. Subcommands: `fill <signal_id> <size_usd> [entry_ratio]`,
`close <position_id> <exit_value_usd>`, `skip <signal_id>`,
`undo <position_id>`, `nav <total_usd> <cash_usd>`. Exit codes match `defi`.

`defi-cron rotation` runs weekly (Monday 00:00 UTC on Railway), needs the same environment as `lp` (`DATABASE_URL`, `DEFI_API_TOKEN`) and no job-specific variables, and writes `protocol_snapshots` + `signals`. It needs a longer timeout
than the API: set `DEFI_TIMEOUT_SECS=120`. One `/protocol/{slug}` response can
exceed 30 MB (Curve ~32 MB), and the default 30 s timeout would abort the run.

## CLI

```sh
defi iloss --ratio 0.8
defi compare --days 20 --var-a 0 --var-b 150 \
             --rw-a 0.01 --rw-b 0.05 --rw-ab 0.2 --fees-ab 0.01

defi protocols --chain Ethereum --top 20
defi protocol uniswap
defi chain-tvl --chain Ethereum            # documented /v2 series
defi chain-tvl --legacy-charts             # legacy /charts (double counts)

defi price bitcoin,ethereum --vs usd,eur
defi coin-markets --page 1 --per-page 250
defi markets --coin-id ethereum
defi history bitcoin --days 365
defi history bitcoin --days 1000           # needs ALCHEMY_API_KEY

defi dex-tokens --limit 100
defi dex-pools --dex pancakeswap_v2 --limit 100
defi dex-token cake
defi dex-pair cake bnb                     # exact V2 reserves, on-chain

defi iloss-surface --base cake --quote bnb --value 1000 \
                   --base-pct 50 --quote-pct -25 --grid surface.csv
```

Common flags: `--format text|json|csv`, `--no-cache`, `--cache-dir <path>`,
`--cache-max-mb 256`, `--refresh`, `--timeout 30`, `--verbose`,
`--rate-limit coingecko=10`.

Exit codes: `0` success, `1` runtime error, `2` usage error, `3` missing API
key, `4` rate limited after retries.

### Notes on behaviour

- `history --days > 365` uses Alchemy, which is USD-only. Non-USD long history
  returns `UnsupportedCurrency`.
- `dex-pair` supports PancakeSwap **V2 only**. A V3 or stable pool returns
  `UnsupportedPool` with the pool address; V3 needs tick traversal, which is a
  separate project.
- Token symbols are resolved only against PancakeSwap's curated token list.
  Duplicate symbols (for example `DEXE`) return the candidate addresses instead
  of picking one. `dex-pair` echoes the resolved symbol/name; address inputs keep
  those fields empty.
- `dex-tokens` and `dex-token` derive `price_bnb` as `price_usd / BNB price`.
  If the BNB price is unavailable, that field stays `null` and the token data is
  still returned.
- Exchange markets and DEX pools without a USD valuation are excluded from list
  results, so every returned row can be compared and ranked in USD.
- `--format csv` is available for time series and list commands; single-object
  commands and the calculators use `--format json` or `text`.

## Data sources and terms

The crate calls public APIs at runtime and bundles no data.

| Source | Used for |
|---|---|
| DefiLlama | protocol list, historical TVL, token prices |
| CoinGecko | spot prices, coin list, exchange markets, history up to 365 days |
| Alchemy Prices | history longer than 365 days |
| DexPaprika | BSC token and pool search |
| PancakeSwap token list | symbol resolution |
| BSC public JSON-RPC | exact V2 pair reserves |

- DefiLlama data is licensed for personal, non-commercial use; commercial use
  needs a DefiLlama plan or written permission.
- CoinGecko requires attribution ("Data provided by CoinGecko").
- DexPaprika's API is documented as beta; confirm terms before commercial use.
- Historical test fixtures under `tests/fixtures/` are small response-shape
  samples, not datasets.

Check the linked vendor terms before shipping anything commercial.

## Reproducibility

Direct dependencies are pinned with exact `=` versions, `Cargo.lock` is
committed, and `rust-toolchain.toml` fixes Rust 1.100.1. This favours
reproducible builds over semver deduplication for downstream library users.
