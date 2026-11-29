# DeFi Advisory Foundation + LP Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `defi` crate 위에 PostgreSQL 기반 API와 LP 신호 cron을 올려, BSC PancakeSwap V2 풀을 결정론적으로 평가하고 사람이 체결을 기록할 수 있는 백엔드를 만든다.

**Architecture:** 순수 신호 함수(`signals/lp.rs`)가 입력 스냅샷을 `LpDecision`으로 바꾸고, `jobs/lp`가 벤더/온체인 데이터를 모아 `pool_snapshots`와 `signals`에 저장한다. `defi-api`는 DB만 읽고, `defi-admin`이 사람의 체결을 API로 기록한다. Discord/Hermes는 다음 계획에서 붙인다.

**Tech Stack:** Rust 1.100.1, tokio, reqwest(rustls), serde, thiserror, chrono, clap, axum, sqlx(PostgreSQL), uuid, toml, wiremock(dev), tower(dev).

**Spec:** `docs/superpowers/specs/2026-11-29-defi-advisory-system-design.md`

## Plan Series

이 설계는 네 개의 독립 계획으로 나눈다. 각 계획은 그 자체로 동작·테스트 가능한 소프트웨어를 만든다.

1. **이 계획 (기반 + LP)** — M0 decimals, M1 DB/API, M2 LP cron + admin CLI.
2. **회전 + 백테스트** — M3. `signals/rotation.rs`, `defi-backtest`, 425일 홀드아웃.
3. **Hermes/Discord** — M4. `hermes/skills/defi/SKILL.md`, `/v1/brief` 완성, 숫자 보존 검사.
4. **배포 + 운영** — M5-M6. Railway 4개 서비스, 백업/복구, 8주 페이퍼 트레이딩.

2~4는 이 계획이 머지된 뒤 인터페이스를 확인하고 작성한다. 지금은 1만 상세히 다룬다.

## Global Constraints

- Rust `1.100.1` 고정(`rust-toolchain.toml`), `Cargo.toml`의 `rust-version = "1.100"`, `Cargo.lock` 커밋.
- 직접 의존성은 정확 버전 `=x.y.z`로 고정한다. 새 의존성도 예외 없음.
- 라이브러리 코드(`src/`, 바이너리 `main` 제외)에서 `unwrap()`, `expect()`, `panic!()` 금지. 테스트는 예외.
- 숫자는 문자열로 반환하지 않는다. `f64`/`Pct`/`Ratio`/DB `double precision`을 쓰고 CLI에서만 포맷한다.
- 실행 모드는 `OFF | PAPER | LIVE` 3-state. 기본값은 **`PAPER`**. `OFF`는 ENTER만 억제하고 EXIT/경고는 유지.
- LP는 **BSC PancakeSwap V2만** 대상. V3/stable은 `UnsupportedPool`.
- API 읽기 경로에서 벤더를 호출하지 않는다. cron만 벤더/온체인에 접근한다.
- 데이터가 오래되면 절대 `ENTER`가 아니라 `NO_DATA`다. LP 임계값은 2시간.
- `positions`가 보유의 유일한 진실이다. 신호를 무시했다고 보유로 간주하지 않는다.
- 코드·주석·에러 메시지·CLI 도움말은 영어, 설계/계획/운영 문서는 한국어.
- CLI 종료 코드: 0 성공, 1 런타임 오류, 2 사용법 오류, 3 API 키 없음, 4 레이트리밋.
- 모든 I/O는 async. `HttpClient`를 통해서만 벤더를 호출한다.
- DB 테이블/컬럼은 snake_case, 시간은 `timestamptz`(UTC), 금액·비율은 `double precision`.
- `server` feature가 필요한 통합 테스트(`tests/*.rs`)는 파일 첫 줄에 `#![cfg(feature = "server")]`를
  둔다. 기본 `cargo test`(default features)가 컴파일되어야 한다.

## Review Focus

아래 입력/실패 모드는 실제 사용자에게 가장 먼저 문제를 일으킬 수 있다. 각 항목의 테스트를 담당 Task에 반드시 넣는다.

1. **6/8 decimals 토큰** — 가격이 `reserve_quote/reserve_base` 원시 비율로 계산되면 100배 틀린다. (Task 1)
2. **스테일/누락 데이터** — 오래된 스냅샷으로 `ENTER`를 내면 안 된다. (Task 8, 10)
3. **체결 미기록 신호** — 무시한 신호가 보유로 둔갑하면 회전/청산이 틀어진다. (Task 10, 11)
4. **중복 `/fill`** — 같은 신호를 두 번 기록해 노출이 두 배로 잡히면 안 된다. (Task 5, 11)
5. **NAV 누락/만료와 `OFF` 모드** — 자산 기준이 없거나 7일 지났으면 ENTER를 막고, `OFF`는 EXIT를 막지 않는다. (Task 7, 10)

---

### Task 1: On-chain decimals + normalized pair price

**Files:**
- Modify: `src/providers/bsc_rpc.rs`
- Modify: `src/api.rs`
- Modify: `tests/bsc_rpc.rs`
- Modify: `tests/api_flows.rs`

**Interfaces:**
- Consumes: 기존 `rpc_call`, `hex_decode`, `Address`.
- Produces:
  - `bsc_rpc::SELECTOR_DECIMALS: [u8; 4]` = `[0x31, 0x3c, 0xe5, 0x67]`
  - `bsc_rpc::get_decimals_calldata() -> Vec<u8>`
  - `bsc_rpc::decode_decimals(word: &str) -> Result<u8, Error>`
  - `bsc_rpc::get_decimals(client: &HttpClient, rpcs: &[String], token: &Address) -> Result<u8, Error>`
  - `api::DexPair`에 `base_decimals: u8`, `quote_decimals: u8` 추가
  - `DexPair.price_base_in_quote`는 decimals 정규화된 값

- [ ] **Step 1: Write failing decimals tests**

`tests/bsc_rpc.rs`에 추가한다.

```rust
#[test]
fn decode_decimals_reads_uint8() {
    let word = format!("0x{:064x}", 18u64);
    assert_eq!(bsc_rpc::decode_decimals(&word).unwrap(), 18);
    let six = format!("0x{:064x}", 6u64);
    assert_eq!(bsc_rpc::decode_decimals(&six).unwrap(), 6);
}

#[test]
fn decode_decimals_rejects_values_above_255() {
    let word = format!("0x{:064x}", 256u64);
    assert!(matches!(
        bsc_rpc::decode_decimals(&word),
        Err(Error::Data { .. })
    ));
}
```

`tests/api_flows.rs`에 추가한다.

```rust
#[tokio::test]
async fn dex_pair_normalizes_token_decimals() {
    // base: 6 decimals, quote: 18 decimals.
    // reserve_base = 1_000_000 (1.0), reserve_quote = 2e18 (2.0) => price 2.0.
    // Mocks: getPair, getReserves, decimals(base)=6, decimals(quote)=18.
    // Assert pair.price_base_in_quote == 2.0,
    //        pair.base_decimals == 6, pair.quote_decimals == 18.
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test bsc_rpc decode_decimals`
Expected: FAIL — `decode_decimals` not found.

Run: `cargo test --test api_flows dex_pair_normalizes_token_decimals`
Expected: FAIL — `base_decimals` field not found / price is 2e12.

- [ ] **Step 3: Implement decimals reads and normalized price**

`src/providers/bsc_rpc.rs`:
- `SELECTOR_DECIMALS`와 `get_decimals_calldata() -> SELECTOR_DECIMALS.to_vec()`.
- `decode_decimals(word)`는 `hex_decode` 후 마지막 32바이트 워드의 마지막 바이트만 유효하고 앞 31바이트가 0이 아니면 `Error::Data`. 32바이트 미만도 `Error::Data`.
- `get_decimals`는 `rpc_call(client, rpcs, token, &get_decimals_calldata())` 후 `decode_decimals`.

`src/api.rs`의 `dex_pair`:
- `get_pair` → `get_reserves` → `get_decimals(base)` → `get_decimals(quote)` 순서.
- `price = (reserve_quote as f64 / 10f64.powi(quote_decimals as i32))
          / (reserve_base as f64 / 10f64.powi(base_decimals as i32));`
- `DexPair`에 `base_decimals`, `quote_decimals`를 채운다.
- 기존 `dex_pair_returns_reserves_and_ratio` 테스트의 mock을 decimals 호출까지 처리하도록 갱신한다. `wiremock::matchers::body_string_contains("0x313ce567")`를 쓰거나 호출 순서별 mock을 둔다.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --test bsc_rpc --test api_flows`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/providers/bsc_rpc.rs src/api.rs tests/bsc_rpc.rs tests/api_flows.rs
git commit -m "fix: normalize on-chain pair price by token decimals"
```

---

### Task 2: Server dependencies, build metadata, app config

**Files:**
- Modify: `Cargo.toml`
- Create: `build.rs`
- Modify: `src/config.rs`
- Modify: `src/lib.rs`
- Create: `src/signals/mod.rs`
- Create: `tests/app_config.rs`
- Create: `.env.example`

**Interfaces:**
- Consumes: 없음.
- Produces:
  - `Mode { Off, Paper, Live }` — `as_str()`, `FromStr`, serde `UPPERCASE`.
  - `AppConfig { database_url: String, api_token: String, mode: Mode, port: u16, discord_webhook_url: Option<String>, defi_api_url: String, thresholds_path: PathBuf }`
  - `AppConfig::from_env() -> Result<AppConfig, Error>`
  - `AppConfig::from_map(&HashMap<String, String>) -> Result<AppConfig, Error>`
  - `DEFI_GIT_SHA: &str` (build.rs가 주입)
  - features: `server = ["dep:axum", "dep:sqlx", "dep:uuid", "dep:toml"]`

- [ ] **Step 1: Write failing config tests**

`tests/app_config.rs`:

```rust
use std::collections::HashMap;
use defi::config::AppConfig;
use defi::signals::Mode;

#[test]
fn app_config_defaults_to_paper_mode() {
    let map = HashMap::from([
        ("DATABASE_URL".to_string(), "postgres://x".to_string()),
        ("DEFI_API_TOKEN".to_string(), "secret".to_string()),
    ]);
    let cfg = AppConfig::from_map(&map).unwrap();
    assert_eq!(cfg.mode, Mode::Paper);
    assert_eq!(cfg.port, 3000);
}

#[test]
fn app_config_requires_database_url_and_token() {
    assert!(AppConfig::from_map(&HashMap::new()).is_err());
    let map = HashMap::from([("DATABASE_URL".to_string(), "postgres://x".to_string())]);
    assert!(AppConfig::from_map(&map).is_err());
}

#[test]
fn mode_parses_three_states_case_insensitively() {
    for (raw, expected) in [
        ("off", Mode::Off),
        ("PAPER", Mode::Paper),
        ("live", Mode::Live),
    ] {
        assert_eq!(raw.parse::<Mode>().unwrap(), expected);
    }
    assert!("trading".parse::<Mode>().is_err());
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test app_config`
Expected: FAIL — module/type missing.

- [ ] **Step 3: Implement dependencies, build.rs, Mode, AppConfig**

`Cargo.toml`:
- `[features]`에 `server = ["dep:axum", "dep:sqlx", "dep:uuid", "dep:toml"]`.
- `axum`, `sqlx`, `uuid`, `toml`을 optional로 추가하고 정확 버전으로 고정한다.
  `sqlx` features: `["runtime-tokio-rustls", "postgres", "uuid", "chrono", "json", "migrate", "macros"]`.
- `[dev-dependencies]`에 `tower = "=0.5..."`, `http-body-util = "=0.1..."` 추가.
- `[[bin]]` 항목은 이 Task에서 추가하지 않는다. 파일이 없으면 cargo가 실패한다.
  `defi-api`(Task 6, `server`), `defi-cron`(Task 10, `server`), `defi-admin`(Task 11, `cli`)는
  각 바이너리를 만드는 Task가 자기 `[[bin]]`과 `required-features`를 추가한다.

`build.rs`:
- `git rev-parse --short HEAD` 성공 시 `cargo:rustc-env=DEFI_GIT_SHA=<sha>`, 실패 시 `unknown`.
- `cargo:rerun-if-changed=.git/HEAD`.

`src/lib.rs`에는 이 Task에서 `pub mod signals;`만 추가한다. `pub mod store;`, `pub mod server;`,
`pub mod jobs;`는 각각 그 디렉터리를 만드는 Task 3, 6, 9가 추가한다(없는 모듈을 먼저 선언하면
`--features server` 빌드가 깨진다). 기존 `pub mod api;`(`Defi` 파사드)는 그대로 둔다.

`src/signals/mod.rs`:
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Mode { Off, Paper, Live }

impl Mode {
    pub fn as_str(&self) -> &'static str { /* OFF | PAPER | LIVE */ }
}
impl std::str::FromStr for Mode { /* case-insensitive, else Error::Config */ }
```

`src/config.rs`:
- `AppConfig::from_map`는 `DATABASE_URL`과 `DEFI_API_TOKEN`이 비어 있으면 `Error::Config`.
- `DEFI_MODE` 기본 `PAPER`, `PORT` 기본 `3000`.
- `DISCORD_WEBHOOK_URL` optional, `DEFI_API_URL` 기본 `http://127.0.0.1:3000`.
- `DEFI_THRESHOLDS_PATH` 기본 `config/signals.toml`.
- `from_env`는 `std::env::vars()`를 모아 `from_map` 호출.

`.env.example`에 필요한 변수와 기본값을 적는다. 실제 토큰/키는 넣지 않는다.

- [ ] **Step 4: Run tests and clippy**

Run: `cargo test --test app_config --features server`
Expected: PASS.

Run: `cargo clippy --all-targets --all-features -- -D warnings`
Expected: 통과.

- [ ] **Step 5: Commit**

```bash
git add Cargo.toml Cargo.lock build.rs src/lib.rs src/config.rs src/signals/mod.rs tests/app_config.rs .env.example
git commit -m "feat: add server config and mode types"
```

---

### Task 3: PostgreSQL schema, migrations, connection

**Files:**
- Create: `migrations/0001_init.sql`
- Create: `src/store/mod.rs`
- Create: `docker-compose.test.yml`
- Create: `tests/db.rs`
- Modify: `src/lib.rs`
- Modify: `src/error.rs`

**Interfaces:**
- Consumes: `AppConfig.database_url`.
- Produces:
  - `store::Db { /* PgPool */ }`
  - `Db::connect(url: &str) -> Result<Db, Error>`
  - `Db::connect_lazy(url: &str) -> Result<Db, Error>` (테스트/서버 기동 전 구성용)
  - `Db::pool(&self) -> &sqlx::PgPool`
  - `Db::migrate(&self) -> Result<(), Error>`
  - `Error::Database(String)`, `Error::Conflict(String)`

- [ ] **Step 1: Write failing migration test**

`tests/db.rs`:

```rust
#[tokio::test]
#[ignore = "needs DATABASE_URL; run docker compose -f docker-compose.test.yml up -d"]
async fn migrations_create_the_advisory_tables() {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let db = defi::store::Db::connect(&url).await.unwrap();
    db.migrate().await.unwrap();
    for table in [
        "protocols", "protocol_snapshots", "pool_snapshots", "signals",
        "positions", "position_events", "portfolio_snapshots", "runs",
    ] {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM information_schema.tables \
             WHERE table_schema='public' AND table_name=$1)",
        )
        .bind(table)
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert!(exists, "missing table {table}");
    }
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `docker compose -f docker-compose.test.yml up -d`
Run (PowerShell): `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"; cargo test --features server --test db -- --ignored`
Expected: FAIL — `defi::store` missing.

- [ ] **Step 3: Write migration and store connection**

`migrations/0001_init.sql`은 설계 §8의 스키마를 그대로 만든다. 추가로:
- `positions.signal_id uuid references signals(id)`
- `positions.entry_liquidity_usd double precision` (청산 시 유동성 붕괴 비교 기준)
- `positions.ratio_source text not null default 'snapshot'` (`human|snapshot`)
- `CREATE UNIQUE INDEX positions_one_per_signal ON positions(signal_id) WHERE signal_id IS NOT NULL;`
- `CHECK` 제약: `mode IN ('PAPER','LIVE')`, signal `status IN (...)`, position `status IN ('open','closed','voided')`.
- 인덱스: `signals(strategy, created_at DESC)`, `signals(status)`,
  `pool_snapshots(pool_address, taken_at DESC)`, `positions(status)`, `positions(mode)`.
- 금액/비율/점수는 `double precision`(Rust `f64`와 1:1), 리저브는 `text`(10진 문자열,
  u112 보존), `decimals int`. `numeric`은 쓰지 않는다(sqlx가 `BigDecimal`을 요구해 변환이 늘어난다).

`src/store/mod.rs`:
```rust
pub struct Db { pool: sqlx::PgPool }
impl Db {
    pub async fn connect(url: &str) -> Result<Self, Error>;
    pub fn pool(&self) -> &sqlx::PgPool;
    pub async fn migrate(&self) -> Result<(), Error>;
}
```
`connect`는 `PgPoolOptions::new().max_connections(5).connect(url)`.
`migrate`는 `sqlx::migrate!("./migrations").run(&self.pool)`.
`src/error.rs`에 `Database(String)`, `Conflict(String)` 추가. `exit_code`는 둘 다 1.
`src/lib.rs`에 `#[cfg(feature = "server")] pub mod store;`를 추가한다.

`docker-compose.test.yml`:
```yaml
services:
  postgres:
    image: postgres:17-alpine
    environment:
      POSTGRES_PASSWORD: test
      POSTGRES_DB: defi_test
    ports:
      - "55432:5432"
    volumes:
      - defi_test_pg:/var/lib/postgresql/data
volumes:
  defi_test_pg:
```

- [ ] **Step 4: Run migration test**

Run: `cargo test --features server --test db -- --ignored`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add migrations src/store/mod.rs src/error.rs src/lib.rs docker-compose.test.yml tests/db.rs
git commit -m "feat: add postgres schema and store connection"
```

---

### Task 4: Signal store

**Files:**
- Create: `src/store/signals.rs`
- Create: `tests/db_signals.rs`
- Modify: `src/store/mod.rs`
- Modify: `src/signals/mod.rs`

**Interfaces:**
- Consumes: `Db`, `Mode`.
- Produces:
  - `Strategy { Rotation, Lp }`, `Action { Enter, Hold, Exit, RiskOff, NoData, Review }`,
    `SignalStatus { Proposed, Acknowledged, Filled, Closed, Ignored, Expired }`
  - `NewSignal { strategy, subject_type, subject_id, action, score: Option<f64>, facts: Value,
    invalidation: Value, thresholds_version, code_version, mode, expires_at, dedupe_key }`
  - `Signal { id: Uuid, ...NewSignal, created_at, status, delivered_at, delivery }`
  - `store::signals::insert(db, &NewSignal) -> Result<Option<Uuid>, Error>` (`None` = dedupe)
  - `store::signals::get(db, Uuid) -> Result<Signal, Error>`
  - `store::signals::list(db, Option<Strategy>, Option<SignalStatus>, i64) -> Result<Vec<Signal>, Error>`
  - `store::signals::set_status(db, Uuid, SignalStatus) -> Result<(), Error>`
  - `store::signals::mark_delivered(db, Uuid, &str) -> Result<(), Error>` (`hermes|fallback`)
  - `store::signals::record_run_start(db, &str) -> Result<i64, Error>`
  - `store::signals::record_run_finish(db, i64, &str, Option<&str>, Value) -> Result<(), Error>`

- [ ] **Step 1: Write failing store tests**

`tests/db_signals.rs`:

```rust
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn duplicate_dedupe_key_is_not_inserted_twice() {
    let db = test_db().await;
    let new = new_signal("lp|0xpool|ENTER|2026-11-29|v1");
    let first = defi::store::signals::insert(&db, &new).await.unwrap();
    let second = defi::store::signals::insert(&db, &new).await.unwrap();
    assert!(first.is_some());
    assert!(second.is_none());
    let rows = defi::store::signals::list(&db, None, None, 10).await.unwrap();
    assert_eq!(rows.iter().filter(|r| r.dedupe_key == new.dedupe_key).count(), 1);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn signal_status_and_delivery_round_trip() {
    let db = test_db().await;
    let id = defi::store::signals::insert(&db, &new_signal("k1")).await.unwrap().unwrap();
    defi::store::signals::set_status(&db, id, defi::signals::SignalStatus::Acknowledged).await.unwrap();
    defi::store::signals::mark_delivered(&db, id, "hermes").await.unwrap();
    let row = defi::store::signals::get(&db, id).await.unwrap();
    assert_eq!(row.status, defi::signals::SignalStatus::Acknowledged);
    assert_eq!(row.delivery.as_deref(), Some("hermes"));
}
```

`test_db()` helper: connect to `DATABASE_URL`, truncate the advisory tables, migrate.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server --test db_signals -- --ignored`
Expected: FAIL — `store::signals` missing.

- [ ] **Step 3: Implement signal types and store**

`src/signals/mod.rs`:
- `Strategy`, `Action`, `SignalStatus`와 `as_str`/`FromStr`.
- serde: `Strategy` lowercase, `Action` SCREAMING_SNAKE_CASE, `SignalStatus` lowercase.

`src/store/signals.rs`:
- DB row struct `#[derive(sqlx::FromRow)]` with `String` columns; `Signal`으로 변환.
- `insert` SQL:
  `INSERT INTO signals (...) VALUES (...) ON CONFLICT (dedupe_key) DO NOTHING RETURNING id`.
- `list`는 `strategy`/`status`가 `Some`일 때만 WHERE를 붙인다. `created_at DESC`.
- `record_run_start`는 `INSERT INTO runs(job, started_at, status) VALUES ($1, now(), 'running') RETURNING id`.
- `record_run_finish`는 `finished_at=now(), status=$2, error=$3, stats=$4`.
- 모든 SQL은 런타임 `sqlx::query`/`query_as`를 쓴다(컴파일타임 DB 불필요).

- [ ] **Step 4: Run tests**

Run: `cargo test --features server --test db_signals -- --ignored`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/signals/mod.rs src/store/signals.rs src/store/mod.rs tests/db_signals.rs
git commit -m "feat: add signal store with dedupe and delivery state"
```

---

### Task 5: Position and NAV store

**Files:**
- Create: `src/store/positions.rs`
- Create: `tests/db_positions.rs`
- Modify: `src/store/mod.rs`

**Interfaces:**
- Consumes: `Db`, `Signal`, `Mode`.
- Produces:
  - `RatioSource { Human, Snapshot }`
  - `PositionStatus { Open, Closed, Voided }`
  - `NewPosition { signal_id: Uuid, size_usd: f64, entry_ratio: Option<f64>,
    entry_price_usd: Option<f64>, entry_liquidity_usd: Option<f64>,
    amount_base: Option<f64>, amount_quote: Option<f64>,
    ratio_source: RatioSource, note: Option<String> }`
  - `Position { id, signal_id, strategy, subject_id, mode, opened_at, entry_ratio,
    entry_price_usd, entry_liquidity_usd, size_usd, amount_base, amount_quote,
    status: PositionStatus, closed_at, exit_ratio, exit_price_usd, exit_value_usd,
    pnl_usd, fees_est_usd, ratio_source, note }`
  - `Nav { taken_at: DateTime<Utc>, total_usd: f64, cash_usd: f64, note: Option<String> }`
  - `store::positions::fill(db, &NewPosition) -> Result<Position, Error>`
  - `store::positions::close(db, Uuid, f64) -> Result<Position, Error>`
  - `store::positions::void(db, Uuid, Option<&str>) -> Result<Position, Error>`
  - `store::positions::list(db, Option<Mode>, Option<PositionStatus>) -> Result<Vec<Position>, Error>`
  - `store::positions::latest_nav(db) -> Result<Option<Nav>, Error>`
  - `store::positions::insert_nav(db, f64, f64, Option<&str>) -> Result<Nav, Error>`

- [ ] **Step 1: Write failing position tests**

`tests/db_positions.rs`:

```rust
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn fill_marks_signal_filled_and_is_idempotent() {
    let db = test_db().await;
    let signal = insert_signal(&db, "k-fill").await;
    let input = new_position(signal, 500.0, Some(0.8));
    let first = defi::store::positions::fill(&db, &input).await.unwrap();
    let second = defi::store::positions::fill(&db, &input).await.unwrap();
    assert_eq!(first.id, second.id);
    let row = defi::store::signals::get(&db, signal).await.unwrap();
    assert_eq!(row.status, defi::signals::SignalStatus::Filled);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn close_sets_realized_pnl_from_exit_value() {
    let db = test_db().await;
    let signal = insert_signal(&db, "k-close").await;
    let p = defi::store::positions::fill(&db, &new_position(signal, 500.0, Some(0.8)))
        .await.unwrap();
    let closed = defi::store::positions::close(&db, p.id, 480.0).await.unwrap();
    assert_eq!(closed.status, defi::store::positions::PositionStatus::Closed);
    assert_eq!(closed.pnl_usd, Some(-20.0));
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn void_resets_signal_so_it_can_be_recorded_again() {
    let db = test_db().await;
    let signal = insert_signal(&db, "k-void").await;
    let p = defi::store::positions::fill(&db, &new_position(signal, 500.0, None))
        .await.unwrap();
    defi::store::positions::void(&db, p.id, Some("typo")).await.unwrap();
    let row = defi::store::signals::get(&db, signal).await.unwrap();
    assert_eq!(row.status, defi::signals::SignalStatus::Acknowledged);
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn nav_round_trips_and_latest_wins() {
    let db = test_db().await;
    defi::store::positions::insert_nav(&db, 10_000.0, 4_000.0, None).await.unwrap();
    defi::store::positions::insert_nav(&db, 11_000.0, 4_500.0, None).await.unwrap();
    let nav = defi::store::positions::latest_nav(&db).await.unwrap().unwrap();
    assert_eq!(nav.total_usd, 11_000.0);
    assert_eq!(nav.cash_usd, 4_500.0);
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server --test db_positions -- --ignored`
Expected: FAIL — `store::positions` missing.

- [ ] **Step 3: Implement position/NAV store**

`fill`는 트랜잭션으로:
1. `signals`를 `FOR UPDATE`로 읽는다. 없으면 `Error::NotFound`.
2. `signal.mode`를 position에 복사한다.
3. `positions` INSERT. `ON CONFLICT (signal_id) DO NOTHING RETURNING ...`; 충돌이면 기존 행을 읽어 반환(idempotent).
4. `signals.status='filled'`로 UPDATE.
5. `position_events(kind='filled', payload=json)` INSERT.

`close`는 `status='open'`만 허용. `pnl_usd = exit_value_usd - size_usd`.
`void`는 `status IN ('open','closed')` → `voided`; `position_events(kind='voided')`;
신호가 `filled`였으면 `acknowledged`로 되돌린다.
`list`는 `mode`/`status` 필터, `opened_at DESC`.
`insert_nav`/`latest_nav`는 `portfolio_snapshots`.

- [ ] **Step 4: Run tests**

Run: `cargo test --features server --test db_positions -- --ignored`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/store/positions.rs src/store/mod.rs tests/db_positions.rs
git commit -m "feat: add position and NAV store with idempotent fills"
```

---

### Task 6: API skeleton, auth, health

`src/api.rs`는 이미 `Defi` 파사드가 차지하고 있으므로(`src/api.rs`와 `src/api/mod.rs`는 공존 불가),
axum 서버는 **`src/server/`** 모듈에 만든다.

**Files:**
- Create: `src/server/mod.rs`
- Create: `src/server/error.rs`
- Create: `src/bin/defi-api.rs`
- Create: `tests/api_auth.rs`
- Modify: `src/lib.rs`
- Modify: `src/config.rs`
- Modify: `Cargo.toml`

**Interfaces:**
- Consumes: `Db`, `AppConfig`, `Mode`.
- Produces:
  - `server::AppState { db: Db, token: String, mode: Mode }`
  - `server::router(state: AppState) -> axum::Router`
  - `GET /health` (public) → 200 `{"status":"ok","db":"ok"}`, DB 실패 시 503
  - `GET /v1/version` (auth) → `{"version":..., "git_sha":..., "mode":"PAPER"}`
  - `server::ApiError`는 `IntoResponse` 구현

- [ ] **Step 1: Write failing auth tests**

`tests/api_auth.rs`:

```rust
use axum::body::Body;
use axum::http::{Request, StatusCode};
use tower::ServiceExt;

#[tokio::test]
async fn version_requires_a_bearer_token() {
    let state = test_state(); // connect_lazy, token "secret", mode Paper
    let app = defi::server::router(state);
    let res = app
        .oneshot(Request::builder().uri("/v1/version").body(Body::empty()).unwrap())
        .await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn version_with_token_reports_mode_and_sha() {
    let app = defi::server::router(test_state());
    let res = app
        .oneshot(
            Request::builder()
                .uri("/v1/version")
                .header("authorization", "Bearer secret")
                .body(Body::empty())
                .unwrap(),
        )
        .await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["mode"], "PAPER");
}

fn test_state() -> defi::server::AppState {
    let db = defi::store::Db::connect_lazy("postgres://placeholder").unwrap();
    defi::server::AppState::new(db, "secret", defi::signals::Mode::Paper)
}
```

`AppState::new`는 `Db`, 토큰, 모드를 받는다. DB 연결은 lazy라서 이 테스트는 DB 없이 돈다.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server --test api_auth`
Expected: FAIL — `defi::server` missing.

- [ ] **Step 3: Implement router, auth middleware, error mapping**

`src/server/error.rs`:
```rust
pub struct ApiError(pub Error);
impl axum::response::IntoResponse for ApiError { /* status mapping */ }
```
매핑: `NotFound` 404, `Conflict` 409, `Config|Usage|InvalidAddress` 400,
`UnsupportedPool|UnsupportedCurrency` 422, `RateLimited` 429, `MissingApiKey` 503,
`Database|Io|Decode` 500, `Api|Http|Network|Data|QuotaExceeded` 502.

`src/server/mod.rs`:
- `AppState::new(db, token, mode)`, `require_token` 미들웨어.
- public router `/health`; private router `/v1/version` + `route_layer(from_fn_with_state(...))`.
- `require_token`은 `Authorization` 헤더가 정확히 `Bearer <token>`일 때만 통과. 그 외 401.
- `health`는 `SELECT 1`; 실패 시 503.

`src/lib.rs`에 `#[cfg(feature = "server")] pub mod server;`를 추가한다.
`Cargo.toml`에 `[[bin]] name = "defi-api", path = "src/bin/defi-api.rs", required-features = ["server"]`를 추가하고,
`tokio` features에 `net`을 추가한다(`axum::serve` + `TcpListener`가 `net`을 요구한다).
`AppConfig`의 derive `Debug`는 토큰을 찍으므로 수동 `impl fmt::Debug`로 바꿔 `api_token`을 `"***"`로
가린다. `tests/app_config.rs`에 `format!("{:?}", cfg)`가 토큰 값을 포함하지 않는지 확인하는 테스트를 더한다.

`src/bin/defi-api.rs`:
- `AppConfig::from_env()`, `Db::connect`, `migrate`, `axum::serve(TcpListener, router)`.
- 로그에 토큰을 남기지 않는다.

- [ ] **Step 4: Run tests and start the server**

Run: `cargo test --features server --test api_auth`
Expected: PASS.

Run: `cargo run --features server --bin defi-api`
Expected: `listening on 0.0.0.0:3000` (DB가 없으면 시작 실패 — 그게 정상).

- [ ] **Step 5: Commit**

```bash
git add src/server src/bin/defi-api.rs src/lib.rs tests/api_auth.rs Cargo.toml Cargo.lock
git commit -m "feat: add authenticated API skeleton and health check"
```

---

### Task 7: API read endpoints

**Files:**
- Create: `src/server/read.rs`
- Create: `src/store/pools.rs`
- Create: `tests/db_pools.rs`
- Modify: `src/server/mod.rs`
- Modify: `src/store/mod.rs`
- Create: `tests/api_read.rs`

**Interfaces:**
- Consumes: `AppState`, `store::signals`, `store::positions`.
- Produces:
  - `store::pools::PoolSnapshot { pool_address: String, taken_at: DateTime<Utc>,
    block_number: Option<i64>, reserve0: String, reserve1: String, decimals0: i32,
    decimals1: i32, price_ratio: f64, liquidity_usd: f64, volume_usd_24h: f64,
    fee_apr_pct: f64 }`
  - `store::pools::insert(db, &PoolSnapshot) -> Result<(), Error>`
  - `store::pools::latest(db, &str) -> Result<Option<PoolSnapshot>, Error>`
  - `store::pools::recent(db, &str, i64) -> Result<Vec<PoolSnapshot>, Error>` (최신순)
  - `GET /v1/signals?strategy=lp&status=proposed&limit=50`
  - `GET /v1/signals/{id}`
  - `GET /v1/positions?mode=PAPER&status=open`
  - `GET /v1/nav`
  - `GET /v1/pools/{address}/snapshot`
  - `GET /v1/brief` — 이 계획에서는 `rotation: null`, `lp` 요약. `draft_ko`는 Plan 3(Hermes)에서 추가

- [ ] **Step 1: Write failing read and pool-store tests**

`tests/api_read.rs` (DB 필요, `#[ignore]`):
- `signals_list_filters_by_strategy_and_status`
- `signal_detail_returns_facts`
- `missing_signal_is_404`
- `nav_without_snapshot_is_404`
- `brief_reports_nav_age_and_mode`

`brief` 테스트는 NAV를 8일 전으로 넣고 `nav_age_secs > 7*86400`, `mode == "PAPER"`를 확인한다.

`tests/db_pools.rs` (DB 필요, `#[ignore]`):
- `snapshot_round_trips_and_latest_wins` — 두 번 insert 후 `latest`가 나중 것.
- `recent_returns_newest_first` — 3개 insert 후 `recent(2)`가 최신 2개.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server --test api_read -- --ignored`
Expected: FAIL — routes missing.

Run: `cargo test --features server --test db_pools -- --ignored`
Expected: FAIL — `store::pools` missing.

- [ ] **Step 3: Implement read handlers and the pool snapshot store**

- 쿼리 파라미터는 `#[derive(Deserialize)]` struct로 받는다. `limit` 기본 50, 최대 200.
- `strategy`/`status`/`mode`는 `FromStr`으로 파싱, 잘못된 값은 400.
- `/v1/brief`:
  ```json
  {
    "generated_at": "...",
    "mode": "PAPER",
    "nav_age_secs": 691200,
    "regime": null,
    "rotation": null,
    "lp": { "action": "HOLD", "positions": [] },
    "alerts": ["nav older than 7 days"]
  }
  ```
  `draft_ko`는 Plan 3에서 추가한다. 이 계획의 brief는 사실 JSON만 반환한다.
- `/v1/pools/{address}/snapshot`은 `store::pools::latest` 최신 1건. 없으면 404.

`src/store/pools.rs`:
- `fee_apr_proxy` 컬럼을 `fee_apr_pct`로 alias한다.
- `insert`는 `INSERT INTO pool_snapshots (...)`.
- `latest`/`recent`는 `ORDER BY taken_at DESC LIMIT $2`.
- `src/store/mod.rs`에 `pub mod pools;`를 추가한다.

- [ ] **Step 4: Run tests**

Run: `cargo test --features server --test api_read -- --ignored`
Expected: PASS.

Run: `cargo test --features server --test db_pools -- --ignored`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/server/read.rs src/server/mod.rs src/store/pools.rs src/store/mod.rs tests/api_read.rs tests/db_pools.rs
git commit -m "feat: add read-only advisory API endpoints and pool snapshot store"
```

---

### Task 8: LP signal logic (pure)

**Files:**
- Create: `src/signals/lp.rs`
- Modify: `src/signals/mod.rs`
- Test: unit tests in `src/signals/lp.rs`

**Interfaces:**
- Consumes: `impermanent_loss`, `Ratio`, `Mode`.
- Produces:
  - `LpThresholds { min_liquidity_usd, min_daily_turnover, min_fee_apr_pct, exit_fee_apr_pct,
    stress_move_pct, max_stress_il_pct, max_ratio_deviation_pct, max_data_age_secs,
    max_liquidity_drop_pct, review_after_days }`
  - `LpThresholds::default()`, `LpThresholds::from_toml(&str) -> Result<Self, Error>`,
    `LpThresholds::version(&self) -> String` (`lp-v1@<DEFI_GIT_SHA>`)
  - `config/signals.toml`의 `[lp]` 섹션
  - `LpMarket { pool_address, price_ratio, liquidity_usd, volume_usd_24h, observed_at }`
  - `LpPositionState { entry_ratio, entry_liquidity_usd: Option<f64>, opened_at,
    low_fee_streak }`
  - `LpAction { Enter, Hold, Exit, RiskOff, NoData, Review }`
  - `LpDecision { action, reasons: Vec<String>, fee_apr_pct: Option<f64>, il_pct: Option<f64>,
    ratio_dev_pct: Option<f64>, stress_il_pct: Option<f64> }`
  - `fee_apr_pct(volume_usd_24h: f64, liquidity_usd: f64) -> Option<f64>`
  - `stress_il_pct(ratio: f64, move_pct: f64) -> Option<f64>`
  - `evaluate_entry(&LpMarket, regime_risk_on: bool, &LpThresholds, now) -> LpDecision`
  - `evaluate_position(&LpPositionState, &LpMarket, &LpThresholds, now) -> LpDecision`

- [ ] **Step 1: Write failing LP tests**

`src/signals/lp.rs`의 `#[cfg(test)] mod tests`에 추가한다.

```rust
#[test]
fn thresholds_load_from_toml_and_defaults_match_spec() {
    let text = include_str!("../../config/signals.toml");
    let t = LpThresholds::from_toml(text).unwrap();
    assert_eq!(t.min_liquidity_usd, 250_000.0);
    assert_eq!(t.min_fee_apr_pct, 20.0);
    assert_eq!(t.max_data_age_secs, 7_200);
    assert_eq!(t.review_after_days, 30);
}

```rust
#[test]
fn fee_apr_is_annualized_at_25_bps() {
    // 100k volume, 1M liquidity => 100_000*0.0025/1_000_000*365*100 = 9.125%
    assert!((fee_apr_pct(100_000.0, 1_000_000.0).unwrap() - 9.125).abs() < 1e-9);
}

#[test]
fn stress_il_uses_the_worse_side() {
    // ±25% -> ratio 0.75 or 1.25; the worse IL is at 0.75 (~ -3.18%?).
    let il = stress_il_pct(1.0, 25.0).unwrap();
    assert!(il < 0.0);
    assert!(il <= impermanent_loss(Ratio::new(1.25).unwrap()).get());
}

#[test]
fn entry_accepts_a_healthy_pool() { /* healthy_market() -> Enter */ }

#[test]
fn entry_rejects_low_fee_apr() { /* fee 5% -> Hold */ }

#[test]
fn entry_rejects_low_daily_turnover() { /* 0.01 -> Hold */ }

#[test]
fn entry_rejects_high_stress_il() { /* volatile -> Hold */ }

#[test]
fn entry_rejects_stale_data() {
    // observed_at = now - 3h, threshold 2h -> NoData
}

#[test]
fn entry_rejects_risk_off() {
    // regime_risk_on=false -> RiskOff
}

#[test]
fn exit_on_ratio_break() {
    // entry 1.0, market 0.79 -> Exit (deviation -21%)
}

#[test]
fn exit_on_two_low_fee_snapshots() {
    // low_fee_streak=2, fee 9% -> Exit
}

#[test]
fn exit_on_liquidity_collapse() {
    // entry 1M, now 400k -> Exit
}

#[test]
fn position_no_data_when_stale() { /* -> NoData */ }

#[test]
fn position_review_after_30_days() { /* -> Review */ }

#[test]
fn position_holds_when_healthy() { /* -> Hold */ }
```

정확한 기대값은 다음 식으로 고정한다.
- `fee_apr_pct(v, l) = v * 0.0025 / l * 365.0 * 100.0`
- `stress_il_pct(r, m) = min(impermanent_loss(Ratio::new(r*(1+m/100)).get(),
  impermanent_loss(Ratio::new(r*(1-m/100)).get())`
- `il_pct` = `impermanent_loss(Ratio::new(market.price_ratio / entry_ratio))`
- `ratio_dev_pct = (market.price_ratio / entry_ratio - 1.0) * 100.0`

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server --lib signals::lp`
Expected: FAIL — module missing.

- [ ] **Step 3: Implement the pure rules**

- `fee_apr_pct`: `liquidity_usd <= 0` 또는 비유한 값이면 `None`.
- `stress_il_pct`: `move_pct`가 0..100 밖이면 `None`.
- `evaluate_entry` 순서:
  1. `now - observed_at > max_data_age` → `NoData`.
  2. `!regime_risk_on` → `RiskOff`.
  3. `liquidity_usd < min_liquidity_usd` → `Hold`.
  4. `turnover = volume/liquidity < min_daily_turnover` → `Hold`.
  5. `fee_apr < min_fee_apr_pct` → `Hold`.
  6. `stress_il > -max_stress_il_pct`가 아니면(= IL이 너무 큼) → `Hold`.
  7. 모두 통과 → `Enter`.
- `evaluate_position` 순서:
  1. stale → `NoData`.
  2. `abs(ratio_dev) >= max_ratio_deviation` → `Exit`.
  3. `fee_apr < exit_fee_apr && low_fee_streak >= 2` → `Exit`.
  4. `liquidity <= entry_liquidity * (1 - max_liquidity_drop/100)` → `Exit`.
  5. `age >= review_after_days` → `Review`.
  6. else `Hold`.
- `reasons`에 트리거된 조건을 영어 한 줄로 담는다(예: `"ratio moved -21.4% (limit -20%)"`).

`config/signals.toml`:
```toml
[lp]
min_liquidity_usd = 250000.0
min_daily_turnover = 0.05
min_fee_apr_pct = 20.0
exit_fee_apr_pct = 10.0
stress_move_pct = 25.0
max_stress_il_pct = 5.0
max_ratio_deviation_pct = 20.0
max_data_age_secs = 7200
max_liquidity_drop_pct = 50.0
review_after_days = 30
```
`LpThresholds`는 `serde::Deserialize`를 derive하고 `#[serde(default)]`로 필드 기본값을 채운다.
`from_toml`은 `toml::from_str` 오류를 `Error::Config`로 바꾼다.

- [ ] **Step 4: Run tests**

Run: `cargo test --features server --lib signals::lp`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/signals/lp.rs src/signals/mod.rs config/signals.toml
git commit -m "feat: add deterministic LP entry and exit rules"
```

---

### Task 9: LP collector (vendors + on-chain)

**Files:**
- Create: `src/jobs/mod.rs`
- Create: `src/jobs/lp.rs`
- Modify: `src/lib.rs`
- Modify: `src/api.rs` (add `Defi::curated_tokens`)
- Create: `tests/lp_collector.rs`

**Interfaces:**
- Consumes: `Defi`, `DexPool`, `bsc_rpc`, `pancakeswap::curated_tokens`, `LpThresholds`,
  `store::pools::{PoolSnapshot, insert}` (Task 7에서 만든 것).
- Produces:
  - `jobs::lp::candidates(defi: &Defi, thresholds: &LpThresholds) -> Result<Vec<DexPool>, Error>`
  - `jobs::lp::snapshot_pool(defi: &Defi, pool: &DexPool, now)
    -> Result<Option<store::pools::PoolSnapshot>, Error>`
  - `Defi::curated_tokens(&self) -> Result<Vec<TokenRef>, Error>`

- [ ] **Step 1: Write failing collector tests**

`tests/lp_collector.rs` (wiremock, DB 불필요):
- `candidates_keep_only_curated_pancakeswap_v2_pools` — DexPaprika 응답에 큐레이티드/비큐레이티드 풀을 섞고, 큐레이티드만 남는지 확인.
- `snapshot_pool_normalizes_decimals_and_computes_fee_apr` — base 6, quote 18, reserves 1e6/2e18 → ratio 2.0, fee_apr 계산 확인.
- `snapshot_pool_skips_non_v2_pair` — `getPair` 결과가 0 → `None`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server --test lp_collector`
Expected: FAIL — `jobs::lp` missing.

- [ ] **Step 3: Implement the collector**

`Defi::curated_tokens`는 기존 `pancakeswap::curated_tokens`를 호출한다.
`candidates`:
- `self.dex_pools(&PoolFilter { dex: Some("pancakeswap_v2".into()), limit: 100 }, false)`.
- `curated` 주소 집합을 만든다.
- 두 토큰이 모두 집합에 있고 `liquidity_usd >= thresholds.min_liquidity_usd`인 것만.
- `fee_apr` 내림차순 정렬 후 상위 10개.

`snapshot_pool`:
- Pancake V2 factory로 `get_pair(base, quote)`; 0이면 `None`.
- `get_reserves`, `get_decimals(base)`, `get_decimals(quote)`.
- 정규화 비율 계산(0 또는 비유한이면 `None`).
- `fee_apr_pct`는 `signals::lp`를 재사용.
- `reserve0`/`reserve1`은 10진 문자열로 저장한다(`u128::to_string`).
- `src/lib.rs`에 `#[cfg(feature = "server")] pub mod jobs;`를 추가한다.

- [ ] **Step 4: Run tests**

Run: `cargo test --features server --test lp_collector`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/jobs/mod.rs src/jobs/lp.rs src/lib.rs src/api.rs tests/lp_collector.rs
git commit -m "feat: collect LP pool snapshots with decimals and fee APR"
```

---

### Task 10: LP cron job

**Files:**
- Create: `src/bin/defi-cron.rs`
- Modify: `src/jobs/lp.rs`
- Modify: `Cargo.toml`
- Create: `tests/lp_job.rs`

**Interfaces:**
- Consumes: Task 4-9.
- Produces:
  - `jobs::lp::run(defi: &Defi, db: &Db, thresholds: &LpThresholds, mode: Mode, now: DateTime<Utc>)
    -> Result<RunStats, Error>`
  - `RunStats { candidates: usize, snapshots: usize, entered: usize, exited: usize, no_data: usize }`
  - `defi-cron lp` 서브커맨드

- [ ] **Step 1: Write failing job tests**

`tests/lp_job.rs` (`#[ignore]`, DB + wiremock):
- `risk_off_creates_no_enter_signal` — regime series 하락, 후보는 건강 → `entered == 0`.
- `healthy_pool_creates_one_enter_signal` — `entered == 1`, signal `action == "ENTER"`.
- `second_run_same_day_is_deduped` — 두 번 실행해도 ENTER 신호 1개.
- `stale_snapshot_creates_no_data_signal_for_open_position` — 열린 포지션 + 오래된 데이터 → `NO_DATA`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server --test lp_job -- --ignored`
Expected: FAIL — `jobs::lp::run` missing.

- [ ] **Step 3: Implement the job**

`run` 순서:
1. `record_run_start(db, "lp")`.
2. `defi.chain_tvl(None)`로 30일 레짐 계산. `TimeSeries` 마지막 값과 30일 전 값 비교. 실패하면 `false`(risk-off)로 보수적 처리.
3. `candidates` → 각각 `snapshot_pool` → `store::pools::insert`.
4. `evaluate_entry`가 `Enter`인 상위 3개만 `insert_signal`. `dedupe_key`는
   `lp|<pool>|ENTER|<YYYY-MM-DD>|<thresholds_version>`.
5. `positions::list(db, Some(mode), Some(PositionStatus::Open))`의 각 LP 포지션에 대해:
   - `store::pools::latest(db, &position.subject_id)`로 최신 스냅샷을 읽는다.
   - `store::pools::recent(db, &position.subject_id, 2)`로 `low_fee_streak`를 계산한다
     (둘 다 `fee_apr_pct < exit_fee_apr_pct`면 2).
   - `LpPositionState { entry_ratio: position.entry_ratio.ok_or(...)?,
     entry_liquidity_usd: position.entry_liquidity_usd, opened_at: position.opened_at,
     low_fee_streak }`를 만든다.
   - 스냅샷을 `LpMarket`으로 바꿔 `evaluate_position`; `Exit|NoData|Review`면
     `insert_signal` (dedupe는 `lp|<pool>|<ACTION>|<date>`).
6. `record_run_finish(db, run_id, "ok", None, stats_json)`.
7. 오류 시 `record_run_finish(..., "error", Some(&err.to_string()), json!({}))` 후 반환.

`defi-cron`:
```rust
#[derive(clap::Parser)]
struct Cli { #[command(subcommand)] command: Command }
enum Command { Lp }
```
`AppConfig::from_env`, `Db::connect`, `migrate`,
`LpThresholds::from_toml(&std::fs::read_to_string(&cfg.thresholds_path)?)?`.
`DEFI_MODE`를 `run`에 전달. 신호 ID와 요약을 stdout에 출력한다(Discord는 Plan 3).
신호의 `thresholds_version`은 `thresholds.version()`, `code_version`은 `env!("DEFI_GIT_SHA")`.

`LpThresholds::default()` 값은 설계 §7:
250_000 / 0.05 / 20.0 / 10.0 / 25.0 / 5.0 / 20.0 / 7200 / 50.0 / 30.

`Cargo.toml`에 `[[bin]] name = "defi-cron", path = "src/bin/defi-cron.rs", required-features = ["server"]`를 추가한다.

- [ ] **Step 4: Run tests**

Run: `cargo test --features server --test lp_job -- --ignored`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/bin/defi-cron.rs src/jobs/lp.rs tests/lp_job.rs Cargo.toml Cargo.lock
git commit -m "feat: run deterministic LP signals from cron"
```

---

### Task 11: API write endpoints + admin CLI

**Files:**
- Create: `src/server/write.rs`
- Create: `src/bin/defi-admin.rs`
- Modify: `src/server/mod.rs`
- Modify: `Cargo.toml`
- Create: `tests/api_write.rs`
- Create: `tests/admin_cli.rs`
- Modify: `README.md`

**Interfaces:**
- Consumes: Task 5-6.
- Produces:
  - `POST /v1/positions` body `{ "signal_id", "size_usd", "entry_ratio"?, "entry_price_usd"?,
    "amount_base"?, "amount_quote"?, "note"? }` → 201 `Position`
  - `POST /v1/positions/{id}/close` body `{ "exit_value_usd" }` → 200 `Position`
  - `POST /v1/positions/{id}/void` body `{ "reason"? }` → 200 `Position`
  - `POST /v1/signals/{id}/skip` → 200 `Signal`
  - `POST /v1/nav` body `{ "total_usd", "cash_usd", "note"? }` → 201 `Nav`
  - `defi-admin fill <signal_id> <size_usd> [entry_ratio]`
  - `defi-admin close <position_id> <exit_value_usd>`
  - `defi-admin skip <signal_id>`
  - `defi-admin undo <position_id>`
  - `defi-admin nav <total_usd> <cash_usd>`

- [ ] **Step 1: Write failing API/CLI tests**

`tests/api_write.rs` (`#[ignore]`, DB):
- `fill_returns_created_position_and_is_idempotent` — 같은 body 두 번 → 같은 id, 201/200.
- `fill_unknown_signal_is_404`.
- `fill_in_wrong_mode_is_409` — PAPER 신호를 LIVE 상태에서 기록 시도.
- `close_computes_pnl`.
- `skip_marks_signal_ignored`.
- `nav_rejects_non_positive_total`.

`tests/admin_cli.rs` (wiremock, DB 불필요):
- `fill_args_are_posted_verbatim` — `defi-admin fill <uuid> 500 0.8`가
  `POST /v1/positions`에 `size_usd: 500.0`, `entry_ratio: 0.8`을 보낸다.
- `fill_without_ratio_omits_the_field`.
- `non_numeric_size_is_a_usage_error` (exit 2).
- `close_posts_exit_value`.
- `nav_posts_total_and_cash`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server --test api_write -- --ignored`
Expected: FAIL — routes missing.

Run: `cargo test --features cli,server --test admin_cli`
Expected: FAIL — binary missing.

- [ ] **Step 3: Implement write endpoints and CLI**

API:
- body structs with `serde(deny_unknown_fields)`.
- `size_usd > 0`, `exit_value_usd >= 0`, `total_usd > 0`, `cash_usd >= 0`,
  `cash_usd <= total_usd`; 위반은 400.
- `signal_id`는 `Uuid::parse_str`; 잘못되면 400.
- `POST /v1/positions`의 모드 검사: 신호의 `mode`가 현재 API `mode`와 다르면 409.
- `entry_ratio`가 없으면 `store::pools::latest`의 `price_ratio`를 쓰고 `ratio_source='snapshot'`;
  있으면 `'human'`. `entry_liquidity_usd`는 본문에서 받지 않고 최신 스냅샷의 `liquidity_usd`로
  채운다(없으면 `None`).
- 응답은 `Position`/`Signal`/`Nav` JSON.

`defi-admin`:
- `clap` derive. 각 서브커맨드의 인자는 `String`/`f64`로 받고, 숫자는 `f64` 파싱 실패 시 `Error::Usage`(exit 2).- `DEFI_API_URL`, `DEFI_API_TOKEN` 필수. 없으면 `Error::Config`.
- `reqwest::Client`로 JSON POST. non-2xx는 응답 body를 포함한 `Error::Api`.
- stdout에 API가 반환한 값을 그대로 출력(숫자 포맷은 `{}`).
- `Cargo.toml`에 `[[bin]] name = "defi-admin", path = "src/bin/defi-admin.rs", required-features = ["cli"]`를 추가한다.

`README.md`에 추가:
```sh
cargo run --features server --bin defi-api
cargo run --features server --bin defi-cron -- lp
cargo run --features cli --bin defi-admin -- nav 10000 4000
```
환경변수 표에 `DATABASE_URL`, `DEFI_API_TOKEN`, `DEFI_API_URL`, `DEFI_MODE`.

- [ ] **Step 4: Run tests and full suite**

Run: `cargo test --features server --test api_write -- --ignored`
Expected: PASS.

Run: `cargo test --features cli,server --test admin_cli`
Expected: PASS.

Run: `cargo fmt --check && cargo clippy --all-targets --all-features -- -D warnings && cargo test --all-features`
Expected: 모두 통과.

- [ ] **Step 5: Commit**

```bash
git add src/server/write.rs src/server/mod.rs src/bin/defi-admin.rs tests/api_write.rs tests/admin_cli.rs README.md Cargo.toml Cargo.lock
git commit -m "feat: record human fills through API and admin CLI"
```

---

## Self-Review

- **Spec coverage (Plan 1):** decimals fix(T1), mode/config(T2), schema(T3), signals(T4), positions/NAV(T5), API/auth/health(T6), read API/brief(T7), LP rules(T8), collector(T9), cron(T10), fill admin(T11). LP 알림/회전/Hermes/배포는 Plan 2-4에 명시.
- **Step scan:** 각 단계는 테스트 작성 → 실패 확인 → 최소 구현 → 통과 확인 → 커밋으로 끝난다. 구현 본문은 시그니처와 규칙만 적고, 알고리즘(IL 정규화, fee APR)은 식으로 고정했다.
- **Type consistency:** `Mode`, `Strategy`, `Action`, `SignalStatus`, `LpDecision`, `Position`, `Nav` 이름을 Task 2-11에서 동일하게 쓴다. `DexPair.base_decimals`/`quote_decimals`는 T1에서만 추가한다.

## Accepted Limits and Deferrals (final review, 2026-11-29)

**Paper trading 규약 (설계 §11.1).** 게이트는 `RISK_ON` 주 8개로 센다. `RISK_OFF`로 ENTER가 억제된
기간은 관측에서 제외하고, 16주가 되면 전환 여부와 무관하게 전략을 재검토한다. 측정 근거는
`runs.stats.regime`(2026-11-29부터 기록)이다. 첫 실행(2026-11-29)은 BSC 체인 TVL 30일 -17.7%로
`RISK_OFF`였고, 그래서 ENTER가 0건이었다 — 버그가 아니라 설계된 동작이다.

Plan 1은 여기서 끝난다. 아래는 의도적으로 남긴 것이며, 다음 계획이 소유한다.

- **모니터링 대상 풀**: 열린 포지션의 풀이 후보(top 10 / 유동성 하한)에서 빠져도 스냅샷을 계속 뜬다
  (`run`이 후보 ∪ 보유 풀을 수집). 벤더 목록에서 풀이 사라진 경우에만 `NO_DATA`로 강등되며, 이때 `NO_DATA`는
  "사람이 직접 확인" 액션이라는 계약을 Plan 3 브리핑이 따른다.
- **24시간 미기록 ENTER → `ignored` + 경고** (설계 §5.2): Plan 3(Discord/브리핑)에 배정. 현재 미구현.
- **신호 만료 sweep** (`expires_at`, `expired`, 설계 §11): Plan 3. 현재 모든 신호는 `expires_at = NULL`.
- **포트폴리오 한도와 `override` 이벤트** (설계 §7.6): Plan 3. "하루 상위 3개"는 "동시 3개" 한도가 아니다.
- **스테이블 디페그 가드** (설계 §7.2, >1%): Plan 2(LP 유니버스 정교화).
- **`GET /v1/signals` 모드 필터**: LIVE 전환 전(Plan 3)에 필요.
- **`Idempotency-Key` 헤더** (설계 §10.5): `positions.signal_id` 부분 unique 인덱스로 대체한다. Hermes를 붙일 때
  이 계약 차이를 명시한다.

- **Review Focus tests:** decimals(T1), stale(T8/T10), unfilled(T10/T11), duplicate fill(T5/T11), NAV/OFF(T7/T10)에 각각 테스트가 있다.
- **Proportion:** 구현 본문 대신 테스트 이름·단언·시그니처를 적었다. Task 8의 규칙 순서와 Task 10의 잡 순서는 구현자가 결정할 수 없으므로 명시했다.

## Execution Notes

- DB 테스트는 `docker compose -f docker-compose.test.yml up -d` 후
  `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"`로 실행한다.
- `sqlx`는 런타임 쿼리만 쓴다(컴파일타임 DB/오프라인 메타데이터 불필요).
- `numeric` 대신 `double precision`을 쓴다. sqlx의 `BigDecimal` 변환을 피하기 위해서다.
- `defi-api`/`defi-cron`은 `--features server`, `defi-admin`은 `--features cli`로 빌드한다.
- `defi-api`와 `defi-cron`은 같은 `DATABASE_URL`과 `DEFI_MODE`를 공유해야 한다.
- API 토큰/DB URL/벤더 키는 로그에 남기지 않는다.
- 실제 자금은 Plan 4의 8주 페이퍼 트레이딩을 통과하기 전까지 `DEFI_MODE=PAPER`를 유지한다.
