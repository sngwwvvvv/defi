# DeFi tools Rust 포팅 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 2022년에 멈춘 파이썬 `defi` 라이브러리를, 검증된 무료 벤더를 쓰는 타입 안전한 Rust 크레이트 + CLI로 이식한다.

**Architecture:** 모든 HTTP는 단일 `HttpClient`(타임아웃·재시도·레이트리밋·TTL 캐시)를 통과한다. 벤더는 `providers/`의 구체 모듈이고, 서로 대체 가능한 유일한 지점인 장기 히스토리에만 `HistorySource` trait을 둔다. `api.rs`의 `Defi`가 공개 파사드이며 원본 함수와 1:1 대응한다.

**Tech Stack:** Rust 1.100.1, tokio, reqwest(rustls), serde, thiserror, chrono, clap, plotters(feature), wiremock(dev).

**Spec:** `docs/superpowers/specs/2026-11-29-defi-rust-port-design.md`

## Global Constraints

- 툴체인 `1.100.1` 고정(`rust-toolchain.toml`), `Cargo.toml`의 `rust-version = "1.100"`, `Cargo.lock` 커밋.
- 모든 직접 의존성은 정확 버전 `=x.y.z`로 고정한다(spec §12 값 그대로).
- 라이브러리 코드(`src/` 중 `src/bin/` 제외)에 `unwrap()`, `expect()`, `panic!()` 금지. 테스트와 `main`의 최종 처리만 예외.
- 숫자를 문자열로 반환하지 않는다. `f64`/`Pct`/`Ratio` 반환, 포맷은 CLI에서만.
- 한 응답에 두 벤더의 데이터를 섞지 않는다. 반환 struct에 `provider`를 넣는다.
- DEX는 BSC만, 페어 조회는 V2만. V3/stable은 `UnsupportedPool { kind, pool_address }`.
- 데이터셋을 저장소에 넣지 않는다. 테스트 픽스처는 응답 **형태**만 담은 2KB 이하 샘플.
- 코드·주석·에러 메시지·CLI 도움말은 영어, 설계/계획 문서는 한국어.
- CLI 종료 코드: 0 성공, 1 런타임 오류, 2 사용법 오류, 3 API 키 누락, 4 재시도 후 레이트리밋.
- 모든 I/O는 async. `HttpClient`는 요청 전에 반드시 레이트리미터를 통과시킨다.
- 캐시 TTL: 시세 60s, 마켓 5분, 코인목록/ID 24h, 히스토리 24h, TVL 5분, DEX 벌크 10분.

## Review Focus

1. **`days = 0`, 음수, 과대값** — 0/음수는 즉시 `Error::Config`, 20,000 초과는 `Error::Config`. 빈 시리즈나 무한 루프가 나오면 안 된다. (Task 9)
2. **장기 히스토리의 비USD 통화** — `--days 400 --vs eur`는 `UnsupportedCurrency`, 조용한 USD 반환이 아니다. (Task 13)
3. **유동성 없는/모르는 토큰** — `NotFound` 또는 `price_usd: None`. 0이나 낡은 가격을 반환하지 않는다. (Task 11, 13)
4. **중복 심볼(`DEXE`)을 CLI로 조회** — 후보 주소를 나열하고 종료 코드 1. 첫 매치를 조용히 쓰지 않는다. (Task 14)
5. **캐시 디렉터리에 쓸 수 없음** — 메모리 캐시로 폴백하고 계속 동작. 크래시 금지. (Task 3)
6. **Alchemy 366일 윈도우 경계** — 경계 날짜가 두 번 들어오지 않는다(UTC 날짜 기준 dedup). (Task 9)

---

### Task 1: 워크스페이스, 툴체인, 레거시 이동

**Files:**
- Create: `Cargo.toml`, `rust-toolchain.toml`, `src/lib.rs`, `src/bin/defi.rs`
- Modify: `.gitignore`, `README.md`
- Move: `defi/` → `legacy/python/defi/`, `setup.py` → `legacy/python/setup.py`, `setup.cfg` → `legacy/python/setup.cfg`, `pypirc` → `legacy/python/pypirc`

**Interfaces:**
- Consumes: 없음
- Produces: `cargo build`/`cargo test`가 도는 크레이트, `defi` 바이너리 타깃, `legacy/python/` 경로

- [ ] **Step 1: Rust 툴체인 설치**

Run: `winget install --id Rustlang.Rustup -e --silent`
Expected: 성공. 새 셸에서 `rustup --version`이 출력됨. (이미 있으면 건너뜀)

- [ ] **Step 2: 레거시 이동**

Run: `git mv defi legacy/python/defi` (디렉터리 생성 후), `git mv setup.py legacy/python/setup.py`, `git mv setup.cfg legacy/python/setup.cfg`, `git mv pypirc legacy/python/pypirc`
Expected: `git status`에 rename으로 표시, `defi/defi_tools.py`는 `legacy/python/defi/defi_tools.py`로 이동.

- [ ] **Step 3: `Cargo.toml` 작성**

`[package] name = "defi"`, `version = "2.0.0"`, `edition = "2021"`, `rust-version = "1.100"`. `[lib] path = "src/lib.rs"`, `[[bin]] name = "defi" path = "src/bin/defi.rs" required-features = ["cli"]`. `[features] default = ["cli"]`, `cli = ["dep:clap", "dep:tracing-subscriber"]`, `plot = ["dep:plotters"]`. 의존성은 spec §12 표의 `=버전` 그대로.

- [ ] **Step 4: `rust-toolchain.toml` 작성**

```toml
[toolchain]
channel = "1.100.1"
components = ["rustfmt", "clippy"]
```

- [ ] **Step 5: 실패하는 스모크 테스트 작성**

`src/lib.rs`:

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn crate_builds() {
        assert_eq!(2 + 2, 4);
    }
}
```

- [ ] **Step 6: 빌드/테스트**

Run: `cargo test --lib`
Expected: PASS 1 test. (`rust-toolchain.toml` 덕분에 1.100.1이 자동 설치됨)

- [ ] **Step 7: `.gitignore` 갱신 및 README 스텁**

`.gitignore`: `target/` 추가, 기존 `dist`/`defi.egg-info` 유지. README는 제목 + "Rust port in progress; Python implementation archived under `legacy/python/`" 3줄.

- [ ] **Step 8: Commit**

```bash
git add Cargo.toml rust-toolchain.toml src legacy README.md .gitignore
git commit -m "chore: scaffold Rust crate, pin toolchain, archive Python under legacy/"
```

---

### Task 2: 도메인 타입과 오류

**Files:**
- Create: `src/types.rs`, `src/error.rs`
- Modify: `src/lib.rs` (`pub mod types; pub mod error;`)

**Interfaces:**
- Consumes: 없음
- Produces:
  - `Address::parse(&str) -> Result<Address, Error>`, `Address::zero() -> Address`, `Display`, `FromStr`
  - `Ratio::new(f64) -> Result<Ratio, Error>`, `Ratio::get() -> f64`
  - `Pct::from_percent(f64) -> Pct`, `Pct::from_ratio(Ratio) -> Pct`, `Pct::get() -> f64`, `Display` = `"{:.2}%"`
  - `Point { ts: DateTime<Utc>, value: f64 }`, `TimeSeries::new(Vec<Point>)`, `points()`, `normalize_to_first()`, `merge_dedup(TimeSeries)`, `first()`, `last()`, `len()`, `is_empty()`
  - `Chain::bsc()`, `Chain::new(impl Into<String>)`, `as_str()`
  - `CoinId`, `Currency`, `TokenRef { chain, address, symbol, name }`
  - `Error` enum (아래) + `Error::exit_code() -> i32`

```rust
#[non_exhaustive]
pub enum Error {
    Http { provider: &'static str, status: u16, url: String, body: String },
    RateLimited { provider: &'static str, retry_after: Option<Duration> },
    Api { provider: &'static str, message: String },
    Decode { provider: &'static str, source: serde_json::Error, snippet: String },
    NotFound { kind: &'static str, query: String },
    AmbiguousSymbol { symbol: String, candidates: Vec<TokenRef> },
    MissingApiKey { provider: &'static str, env_var: &'static str, signup_url: &'static str },
    UnsupportedPool { kind: PoolKind, pool_address: Option<Address> },
    UnsupportedCurrency { provider: &'static str, requested: String, suggestion: &'static str },
    InvalidAddress(String),
    Config(String),
    Io(std::io::Error),
}
pub enum PoolKind { V2, V3, Stable, Unknown }
```

- [ ] **Step 1: 실패하는 테스트 작성**

`src/types.rs`의 `#[cfg(test)] mod tests`:

```rust
#[test]
fn address_parses_and_displays_lowercase() {
    let a = Address::parse("0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82").unwrap();
    assert_eq!(a.to_string(), "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82");
}
#[test]
fn address_rejects_short_hex() {
    assert!(matches!(Address::parse("0x1234"), Err(Error::InvalidAddress(_))));
}
#[test]
fn pct_displays_two_decimals() {
    assert_eq!(Pct::from_percent(75.0).to_string(), "75.00%");
}
#[test]
fn ratio_rejects_nan() {
    assert!(matches!(Ratio::new(f64::NAN), Err(Error::Config(_))));
}
#[test]
fn timeseries_normalizes_to_first_point() {
    let ts = TimeSeries::new(vec![
        Point { ts: Utc.timestamp_opt(0, 0).unwrap(), value: 2.0 },
        Point { ts: Utc.timestamp_opt(86400, 0).unwrap(), value: 4.0 },
    ]);
    let n = ts.normalize_to_first();
    assert_eq!(n.points()[1].value, 2.0);
}
#[test]
fn merge_dedup_keeps_later_value_for_same_day() {
    // 두 시리즈의 같은 UTC 날짜는 뒤 시리즈 값으로 하나만 남는다
}
```

`src/error.rs` 테스트: `Error::MissingApiKey { .. }.exit_code() == 3`, `RateLimited{..}.exit_code() == 4`, `NotFound{..}.exit_code() == 1`, `Http{..}`의 `to_string()`에 상태 코드와 provider가 포함.

- [ ] **Step 2: 실패 확인**

Run: `cargo test --lib types:: error::`
Expected: FAIL (unresolved types)

- [ ] **Step 3: 구현**

`Address`는 `[u8; 20]` 래퍼, `0x` 접두사 선택 허용, 정확히 40 hex만 수용. `Ratio::new`는 `is_finite()` 아니면 `Error::Config`. `Pct::from_ratio(r) = Pct(r.get() * 100.0)`. `TimeSeries::merge_dedup`은 `BTreeMap<NaiveDate, Point>` 후 정렬된 Vec. `Error::exit_code`: 3=MissingApiKey, 4=RateLimited, 그 외 1.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --lib types:: error::`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/types.rs src/error.rs src/lib.rs
git commit -m "feat: add domain types and typed error model"
```

---

### Task 3: 캐시와 레이트리미터

**Files:**
- Create: `src/cache.rs`, `src/ratelimit.rs`
- Modify: `src/lib.rs`
- Test: 모듈 내 `#[cfg(test)]`

**Interfaces:**
- Consumes: `Error`
- Produces:
  - `CacheConfig { dir: Option<PathBuf>, enabled: bool, max_mb: u64 }`, `Default` 구현
  - `Cache::open(CacheConfig) -> Cache` (**실패해도 panic 없음**), `get(&str) -> Option<Vec<u8>>`, `put(&str, &[u8], Duration)`, `clear_expired()`
  - `Provider` enum (`Llama`, `CoinGecko`, `Alchemy`, `DexPaprika`, `PancakeStatic`, `BscRpc`) + `as_str()`
  - `Limits::default()` — spec §8.3 표 값
  - `RateLimiter::new(Limits)`, `async acquire(Provider)`

- [ ] **Step 1: 실패하는 테스트 작성**

```rust
#[test]
fn zero_ttl_entry_is_not_returned() {
    let c = Cache::open(CacheConfig { dir: None, enabled: true, max_mb: 256 });
    c.put("k", b"v", Duration::ZERO);
    assert!(c.get("k").is_none());
}
#[test]
fn unwritable_dir_falls_back_to_memory() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let c = Cache::open(CacheConfig { dir: Some(file.path().to_path_buf()), enabled: true, max_mb: 256 });
    c.put("k", b"v", Duration::from_secs(60));
    assert_eq!(c.get("k").as_deref(), Some(&b"v"[..]));
}
#[test]
fn disk_cache_survives_reopen() { /* tempdir에 put → drop → reopen → get */ }
#[test]
fn bodies_over_five_megabytes_are_not_persisted() { /* dir에 파일이 생기지 않음 */ }

#[tokio::test(start_paused = true)]
async fn limiter_waits_after_budget_is_spent() {
    let l = RateLimiter::new(Limits::custom(Provider::CoinGecko, 2, Duration::from_secs(60)));
    l.acquire(Provider::CoinGecko).await;
    l.acquire(Provider::CoinGecko).await;
    let start = tokio::time::Instant::now();
    l.acquire(Provider::CoinGecko).await;
    assert!(start.elapsed() >= Duration::from_secs(60));
}
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --lib cache:: ratelimit::`
Expected: FAIL

- [ ] **Step 3: 구현**

캐시 키는 `provider|path|query` 문자열을 `DefaultHasher`로 16진수화. 디스크 파일은 `{fetched_at_unix_ms, body_b64}` JSON이 아니라 **`fetched_at` 헤더 8바이트 + 원본 바이트**로 저장한다(단순). 5MB 초과는 저장 생략. `open`은 디렉터리 생성 실패 시 `dir: None`으로 폴백하고 `tracing::warn!`만 남긴다. limiter는 `tokio::sync::Mutex<HashMap<Provider, VecDeque<Instant>>>`로 rolling window. `Limits::custom`은 테스트용 생성자.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --lib cache:: ratelimit::`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/cache.rs src/ratelimit.rs src/lib.rs
git commit -m "feat: add TTL cache and per-provider rate limiter"
```

---

### Task 4: HttpClient (재시도, 오류 분류, 캐시 통합)

**Files:**
- Create: `src/http.rs`
- Modify: `src/lib.rs`, `Cargo.toml` (`[dev-dependencies] wiremock`, `tokio test-util`)
- Test: `tests/http_retry.rs`

**Interfaces:**
- Consumes: `Cache`, `RateLimiter`, `Error`, `Provider`
- Produces:
  - `HttpConfig { connect_timeout: Duration, total_timeout: Duration, max_retries: u32, user_agent: String }`, `Default` = 10s/30s/3/`"defi-rs/2.0"`
  - `HttpClient::new(HttpConfig, RateLimiter, Option<Cache>) -> HttpClient`
  - `async get_json<T: DeserializeOwned>(&self, Provider, url: &str, query: &[(&str, String)]) -> Result<T, Error>`
  - `async get_bytes(&self, Provider, url: &str) -> Result<Vec<u8>, Error>`
  - `async post_json<T: DeserializeOwned, B: Serialize>(&self, Provider, url: &str, body: &B) -> Result<T, Error>`
  - `async post_json_raw<T: DeserializeOwned>(&self, Provider, url: &str, body: &[u8]) -> Result<T, Error>` (BSC 배치용)

- [ ] **Step 1: 실패하는 테스트 작성**

`tests/http_retry.rs`:

```rust
#[tokio::test]
async fn retries_429_then_succeeds() {
    let m = MockServer::start().await;
    Mock::given(method("GET")).and(path("/x")).respond_with(ResponseTemplate::new(429)
        .insert_header("retry-after", "0")).up_to_n_times(1).mount(&m).await;
    Mock::given(method("GET")).and(path("/x")).respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok":true}))).mount(&m).await;
    let c = client(2);
    let v: serde_json::Value = c.get_json(Provider::Llama, &format!("{}/x", m.uri()), &[]).await.unwrap();
    assert_eq!(v["ok"], true);
    assert_eq!(m.received_requests().await.unwrap().len(), 2);
}
#[tokio::test]
async fn exhausted_retries_return_rate_limited() { /* 429 4회 → Err(RateLimited) */ }
#[tokio::test]
async fn error_body_in_200_becomes_api_error() { /* 200 + {"error":{"message":"Token not found"}} → Err(Api) */ }
#[tokio::test]
async fn truncated_json_becomes_decode_with_snippet() { /* body "{\"a\":[1," → Err(Decode) & snippet 비어있지 않음 */ }
#[tokio::test]
async fn not_found_is_not_retried() { /* 404 → Err(NotFound), requests == 1 */ }
#[tokio::test]
async fn server_error_then_success() { /* 500, 200 → Ok, requests == 2 */ }
#[tokio::test]
async fn second_identical_get_is_served_from_cache() { /* requests == 1 */ }
#[tokio::test]
async fn retry_after_seconds_is_honored() { /* retry-after: 1 → elapsed >= 1s (start_paused) */ }
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --test http_retry`
Expected: FAIL (module 없음)

- [ ] **Step 3: 구현**

재시도 대상 408/429/500/502/503/504 + 네트워크 오류. 백오프 500ms·1s·2s ±20% 지터, `Retry-After`(초)와 DexPaprika 429 본문 `retry_after` 우선, 총 대기 30s 상한 후 `RateLimited`. 4xx는 재시도하지 않는다. 200 본문이 `{"error":...}`, `{"errors":[...]}`, `{"status":{"error_code":...}}`면 `Api`로 변환. 캐시 키는 `format!("{}|{}|{:?}", provider.as_str(), url, query)`, TTL은 호출자가 정한다 — `get_json_cached(provider, url, query, ttl)`을 추가로 제공하고 `get_json`은 캐시를 쓰지 않는다.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --test http_retry`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/http.rs tests/http_retry.rs Cargo.toml Cargo.lock
git commit -m "feat: add HttpClient with retry, backoff, error classification, caching"
```

---

### Task 5: 계산식 `impermanent_loss`, `compare`

**Files:**
- Create: `src/math.rs`
- Modify: `src/lib.rs`

**Interfaces:**
- Consumes: `Ratio`, `Pct`
- Produces:
  - `impermanent_loss(Ratio) -> Pct`
  - `CompareInput { days: u32, var_a: Pct, var_b: Pct, rw_pool_a: Pct, rw_pool_b: Pct, rw_pool_ab: Pct, fees_ab: Pct }`
  - `CompareResult { buy_hold: Pct, stake: Pct, farm: Pct, best: Strategy }`, `Strategy { BuyHold, Stake, Farm }`
  - `compare(&CompareInput) -> CompareResult`

- [ ] **Step 1: 실패하는 테스트 작성**

```rust
#[test]
fn iloss_matches_readme_example() {
    assert_eq!(impermanent_loss(Ratio::new(0.8).unwrap()).to_string(), "-0.62%");
}
#[test]
fn iloss_is_zero_at_parity() {
    assert!(impermanent_loss(Ratio::new(1.0).unwrap()).get().abs() < 1e-12);
}
#[test]
fn iloss_is_symmetric_and_never_positive() {
    for r in [0.01, 0.3, 0.8, 2.0, 10.0] {
        let a = impermanent_loss(Ratio::new(r).unwrap()).get();
        let b = impermanent_loss(Ratio::new(1.0 / r).unwrap()).get();
        assert!((a - b).abs() < 1e-9);
        assert!(a <= 1e-12);
    }
}
#[test]
fn compare_matches_readme_example() {
    let r = compare(&CompareInput {
        days: 20,
        var_a: Pct::from_percent(0.0), var_b: Pct::from_percent(150.0),
        rw_pool_a: Pct::from_percent(0.01), rw_pool_b: Pct::from_percent(0.05),
        rw_pool_ab: Pct::from_percent(0.2), fees_ab: Pct::from_percent(0.01),
    });
    assert_eq!(r.buy_hold.to_string(), "75.00%");
    assert_eq!(r.stake.to_string(), "75.60%");
    assert_eq!(r.farm.to_string(), "71.96%");
    assert_eq!(r.best, Strategy::Stake);
}
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --lib math::`
Expected: FAIL

- [ ] **Step 3: 구현**

`il = 2*sqrt(r)/(1+r) - 1`. `buy_hold = 0.5*var_a + 0.5*var_b`(퍼센트→소수 변환 후), `stake = buy_hold + 0.5*days*(rw_a+rw_b)`, `farm = buy_hold*(1+il) + days*(rw_ab + fees)` — **단순 일이자 모델**임을 doc comment 한 줄로 남긴다. `best`는 `farm > stake`면 `Farm`, 아니면 `Stake`(원본 동작 유지, `BuyHold`는 반환하지 않음).

- [ ] **Step 4: 통과 확인**

Run: `cargo test --lib math::`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/math.rs src/lib.rs
git commit -m "feat: port impermanent loss and strategy comparison math"
```

---

### Task 6: IL 시뮬레이션 `Surface`

**Files:**
- Modify: `src/math.rs`
- Test: 모듈 내 테스트

**Interfaces:**
- Consumes: `Address`, `Pct`, `Ratio`
- Produces:
  - `SurfaceInput { value_usd: f64, base: Address, quote: Address, base_pct: Pct, quote_pct: Pct, steps: usize, max_pct: u32 }`
  - `SurfacePoint { price_base_usd, price_quote_usd, ratio: Ratio, il: Pct, lp_value_usd }`
  - `SurfaceResult { il: Pct, value_final_usd: f64 }`
  - `Surface { initial: SurfacePoint, grid: Vec<SurfacePoint>, point: SurfaceResult }`
  - `iloss_surface(&SurfaceInput, spot_base_usd: f64, spot_quote_usd: f64) -> Result<Surface, Error>`

- [ ] **Step 1: 실패하는 테스트 작성**

```rust
#[test]
fn grid_has_steps_squared_points() {
    let s = surface(10, 300).unwrap();
    assert_eq!(s.grid.len(), 100);
}
#[test]
fn point_uses_requested_percentages() {
    let s = surface(10, 300).unwrap(); // base_pct=50, quote_pct=-25
    assert!(s.point.value_final_usd > 0.0);
    assert!(s.point.il.get() <= 0.0);
}
#[test]
fn zero_steps_is_a_config_error() {
    assert!(matches!(surface(0, 300), Err(Error::Config(_))));
}
#[test]
fn lp_value_equals_hold_value_times_il_factor() {
    // 각 그리드 점에서 lp_value_usd == hold_value * (1 + il)
}
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --lib math::`
Expected: FAIL

- [ ] **Step 3: 구현**

스팟 대비 `1..=max_pct`%를 `steps` 등분. 초기 수량 `q_base = (value/2)/spot_base`, `q_quote = (value/2)/spot_quote`는 내부에서만 쓴다. 각 점: `ratio = (p_b/spot_b)/(p_q/spot_q)`, `il`, `hold = p_b*q_base + p_q*q_quote`, `lp_value = hold*(1+il)`. `point`는 `base_pct/quote_pct` 위치의 단일 평가. `steps == 0 || max_pct == 0` → `Error::Config`.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --lib math::`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/math.rs
git commit -m "feat: add IL surface grid and point evaluation"
```

---

### Task 7: DefiLlama provider

**Files:**
- Create: `src/providers/mod.rs`, `src/providers/llama.rs`, `tests/fixtures/llama_*.json`
- Modify: `src/lib.rs`
- Test: `src/providers/llama.rs` 모듈 테스트 + `tests/serde_fixtures.rs`

**Interfaces:**
- Consumes: `HttpClient`, `Provider::Llama`, `TimeSeries`, `Point`
- Produces:
  - `pub const BASE: &str = "https://api.llama.fi";`
  - `Protocol { name, slug: Option<String>, chain: Option<String>, chains: Vec<String>, category: Option<String>, tvl: Option<f64>, mcap: Option<f64>, gecko_id: Option<String>, symbol: Option<String>, url: Option<String>, audits: Option<String>, change_1d: Option<f64>, change_7d: Option<f64>, description: Option<String> }` (`#[non_exhaustive]`)
  - `ProtocolDetail { meta: ProtocolMeta, tvl: TimeSeries }`
  - `async protocols(&HttpClient) -> Result<Vec<Protocol>, Error>`
  - `async protocol(&HttpClient, &str) -> Result<ProtocolDetail, Error>`
  - `async chain_tvl(&HttpClient, Option<&str>) -> Result<TimeSeries, Error>`
  - `async legacy_charts(&HttpClient) -> Result<TimeSeries, Error>`
  - `async prices(&HttpClient, &[String]) -> Result<HashMap<String, PricePoint>, Error>`, `PricePoint { price: f64, decimals: Option<u32>, symbol: Option<String>, timestamp: i64, confidence: Option<f64> }`

- [ ] **Step 1: 픽스처와 실패하는 테스트 작성**

`tests/fixtures/llama_protocols.json`: 2행(하나는 `tvl: null`, `audits: "0"`). `llama_protocol.json`: `tvl: [{"date":1541203200,"totalLiquidityUSD":34643}, ...]` 3점. `llama_charts.json`: `date`가 **문자열**. `llama_chain_tvl.json`: `date`가 **숫자**, `tvl` 키. `llama_prices.json`: 2키.

```rust
#[test]
fn parses_protocol_list_with_null_tvl() { /* tvl None, audits Some("0") */ }
#[test]
fn parses_protocol_detail_with_integer_dates() { /* tvl.last().ts == 2018-11-03 */ }
#[test]
fn parses_legacy_charts_with_string_dates() { /* 3 points, date string */ }
#[test]
fn parses_v2_chain_tvl_with_numeric_dates() { /* 3 points, value from "tvl" */ }
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --test serde_fixtures llama`
Expected: FAIL

- [ ] **Step 3: 구현**

`StringOrInt` helper로 `date`를 `i64`로 받는다(`#[serde(untagged)] enum StringOrInt { Str(String), Int(i64) }`). 모든 선택 필드는 `Option` + `#[serde(default)]`. `protocol()`은 `tvl` 키만 분리해 `TimeSeries`로 만들고 나머지를 `ProtocolMeta`로. URL은 `BASE` + path, 쿼리 없음.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --test serde_fixtures llama`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/providers tests/fixtures tests/serde_fixtures.rs
git commit -m "feat: add DefiLlama provider (protocols, TVL, prices)"
```

---

### Task 8: CoinGecko provider

**Files:**
- Create: `src/providers/coingecko.rs`, `tests/fixtures/gecko_*.json`
- Modify: `src/providers/mod.rs`, `tests/serde_fixtures.rs`

**Interfaces:**
- Consumes: `HttpClient`, `Provider::CoinGecko`, `CoinId`, `Currency`, `TimeSeries`
- Produces:
  - `pub const BASE: &str = "https://api.coingecko.com/api/v3";`
  - `Quote { coin: CoinId, currency: Currency, price: f64, provider: String }`
  - `CoinListing { id: CoinId, symbol: String, name: String, platforms: BTreeMap<String, String> }`
  - `CoinMarket { id, symbol, name, current_price: Option<f64>, market_cap: Option<f64>, market_cap_rank: Option<u32>, total_volume: Option<f64>, price_change_percentage_24h: Option<f64>, last_updated: Option<DateTime<Utc>> }`
  - `MarketRow { exchange, base, target, last: f64, volume: f64, spread: Option<f64>, volume_usd: f64, price_usd: f64, trust_score: Option<String>, timestamp: DateTime<Utc> }`
  - `async price(&HttpClient, &[CoinId], &[Currency]) -> Result<Vec<Quote>, Error>`
  - `async coin_ids(&HttpClient) -> Result<Vec<CoinListing>, Error>` — URL에 `include_platform=true`, TTL 24h
  - `async coin_markets(&HttpClient, u32, u32) -> Result<Vec<CoinMarket>, Error>`
  - `async exchange_markets(&HttpClient, &CoinId) -> Result<Vec<MarketRow>, Error>`
  - `async history(&HttpClient, &CoinId, &Currency, u32) -> Result<TimeSeries, Error>` — `days <= 365` 보장

- [ ] **Step 1: 픽스처와 실패하는 테스트 작성**

`gecko_price.json`, `gecko_list.json`(platforms 포함 2행), `gecko_markets.json`, `gecko_tickers.json`(1행, `bid_ask_spread_percentage` 없음), `gecko_market_chart.json`(epoch ms 3점).

```rust
#[test]
fn price_maps_each_coin_and_currency() { /* 2 coins x 2 currencies = 4 Quote */ }
#[test]
fn coin_list_includes_platforms() { /* platforms["ethereum"] == "0x..." */ }
#[test]
fn tickers_missing_spread_is_none() { /* spread == None */ }
#[test]
fn market_chart_ms_becomes_datetime() { /* 3 points */ }
#[test]
fn error_code_body_becomes_api_error() { /* 429 본문 {"status":{"error_code":429,...}} */ }
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --test serde_fixtures gecko`
Expected: FAIL

- [ ] **Step 3: 구현**

`simple/price`는 `{ "bitcoin": { "usd": 1.0 } }` 중첩 맵을 펼쳐 `Vec<Quote>`. `tickers`는 `converted_last.usd`/`converted_volume.usd`/`market.name`을 꺼내고 `bid_ask_spread_percentage`는 `Option`. `market_chart`는 `prices`/`market_caps`/`total_volumes` 배열을 인덱스로 합치고 `ts = Utc.timestamp_millis_opt`. `history`는 `days`가 365 초과면 `Error::Config`(provider는 호출자가 고른다). TTL: price 60s, list 24h, markets 5분, tickers 5분, history 24h.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --test serde_fixtures gecko`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/providers/coingecko.rs tests/fixtures tests/serde_fixtures.rs
git commit -m "feat: add CoinGecko provider with 365-day history cap"
```

---

### Task 9: Alchemy 장기 히스토리

**Files:**
- Create: `src/providers/alchemy.rs`, `tests/fixtures/alchemy_historical.json`
- Modify: `src/providers/mod.rs`, `src/error.rs` (필요 시 variant 추가 금지 — 기존 것으로)
- Test: `tests/alchemy_windows.rs`

**Interfaces:**
- Consumes: `HttpClient`, `Provider::Alchemy`, `Address`, `TimeSeries`
- Produces:
  - `pub const BASE: &str = "https://api.g.alchemy.com/prices/v1";`
  - `AlchemyTarget { Symbol(String), Contract { network: String, address: Address } }`
  - `async historical(&HttpClient, &str, &AlchemyTarget, i64, i64) -> Result<TimeSeries, Error>` — 단일 윈도우(≤366일)
  - `async historical_range(&HttpClient, &str, &AlchemyTarget, DateTime<Utc>, DateTime<Utc>) -> Result<TimeSeries, Error>` — 366일 윈도우 분할 + `merge_dedup`
  - `network_for_platform(&str) -> Option<&'static str>` (`ethereum`→`eth-mainnet`, `binance-smart-chain`→`bnb-mainnet`, `base`→`base-mainnet`)

- [ ] **Step 1: 실패하는 테스트 작성**

```rust
#[tokio::test]
async fn long_range_is_split_into_366_day_windows() {
    // 2024-01-01 ~ 2026-06-01 → 3 requests, wiremock가 요청 본문의 startTime을 기록
}
#[tokio::test]
async fn boundary_days_are_not_duplicated() {
    // 두 윈도우가 같은 날짜를 반환해도 결과 길이 = 고유 날짜 수
}
#[tokio::test]
async fn symbol_and_contract_targets_produce_expected_bodies() {
    // Symbol → {"symbol":"BTC",...}; Contract → {"network":"bnb-mainnet","address":"0x..."}
}
#[test]
fn zero_or_negative_range_is_config_error() { /* start >= end → Error::Config */ }
#[test]
fn range_over_twenty_thousand_days_is_config_error() {}
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --test alchemy_windows`
Expected: FAIL

- [ ] **Step 3: 구현**

요청 본문 `{ target..., startTime, endTime, interval: "1d", withMarketData: true }`(Symbol일 때만 `withMarketData`). 날짜는 RFC3339 UTC. 윈도우는 366일씩, 마지막 윈도우는 end에서 자름. `data[].timestamp`는 ISO8601, `value`는 **문자열**이므로 `f64`로 파싱(실패 시 `Error::Decode`). `marketCap`은 v1에서 버린다.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --test alchemy_windows`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/providers/alchemy.rs tests/alchemy_windows.rs tests/fixtures
git commit -m "feat: add Alchemy long-range history with 366-day windows"
```

---

### Task 10: PancakeSwap 큐레이티드 목록과 심볼 해석

**Files:**
- Create: `src/providers/pancakeswap.rs`
- Modify: `src/providers/mod.rs`
- Test: 모듈 내 테스트

**Interfaces:**
- Consumes: `HttpClient`, `Provider::PancakeStatic`, `Address`, `TokenRef`, `Error`
- Produces:
  - `pub const TOKENS_URL: &str = "https://tokens.pancakeswap.finance/pancakeswap-extended.json";`
  - `TokenQuery { input: String }`
  - `async curated_tokens(&HttpClient) -> Result<Vec<TokenRef>, Error>` — TTL 24h
  - `resolve(&[TokenRef], &TokenQuery) -> Result<TokenRef, Error>`

- [ ] **Step 1: 실패하는 테스트 작성**

픽스처: `tests/fixtures/pancake_tokens.json` 2행(`DEXE` 중복 2개 + `CAKE` 1개).

```rust
#[test]
fn address_input_bypasses_symbol_lookup() { /* "0x0e09..." → 그대로 */ }
#[test]
fn unique_symbol_resolves() { /* "cake" → CAKE */ }
#[test]
fn duplicate_symbol_is_ambiguous_with_candidates() { /* "dexe" → AmbiguousSymbol, candidates.len()==2 */ }
#[test]
fn unknown_symbol_is_not_found() {}
#[test]
fn bnb_aliases_to_wbnb() {}
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --lib pancakeswap::`
Expected: FAIL

- [ ] **Step 3: 구현**

목록 JSON은 `{ "tokens": [ {name, symbol, address, chainId, decimals, logoURI} ] }`. `chainId != 56`은 버린다. 심볼 비교는 ASCII 대소문자 무시. `BNB`→`WBNB`는 조회 전에 치환. 주소 입력 판별은 `Address::parse` 성공 여부.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --lib pancakeswap::`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/providers/pancakeswap.rs tests/fixtures
git commit -m "feat: add curated token list and safe symbol resolution"
```

---

### Task 11: DexPaprika provider

**Files:**
- Create: `src/providers/dexpaprika.rs`, `tests/fixtures/dexpaprika_*.json`
- Modify: `src/providers/mod.rs`
- Test: `tests/dexpaprika_paging.rs`

**Interfaces:**
- Consumes: `HttpClient`, `Provider::DexPaprika`, `Address`, `TokenRef`, `Error`
- Produces:
  - `pub const BASE: &str = "https://api.dexpaprika.com";`
  - `DexFilter { dex: Option<String>, limit: u32 }`, `PoolFilter { dex: Option<String>, limit: u32 }`
  - `DexToken { address: Address, name: String, symbol: String, price_usd: Option<f64>, liquidity_usd: Option<f64>, volume_usd_24h: Option<f64>, pools: Option<u32>, price_bnb: Option<f64> }`
  - `DexTokenDetail { token: DexToken, summary: Option<String> }`
  - `DexPool { pool_address: Address, dex: String, base: TokenRef, quote: TokenRef, price_usd: Option<f64>, liquidity_usd: Option<f64>, volume_usd_24h: Option<f64> }`
  - `async tokens(&HttpClient, &DexFilter, bool, Option<&str>) -> Result<Vec<DexToken>, Error>`
  - `async pools(&HttpClient, &PoolFilter, bool, Option<&str>) -> Result<Vec<DexPool>, Error>`
  - `async token(&HttpClient, &Address) -> Result<DexTokenDetail, Error>`
  - `async pools_by_token(&HttpClient, &Address, &str) -> Result<Vec<DexPool>, Error>`

- [ ] **Step 1: 픽스처와 실패하는 테스트 작성**

`dexpaprika_tokens.json`(1행 + `next_cursor`), `dexpaprika_pools.json`(1행 + `next_cursor`), `dexpaprika_token.json`.

```rust
#[tokio::test]
async fn all_false_makes_one_request() { /* 요청 수 == 1 */ }
#[tokio::test]
async fn all_true_requires_key() { /* None → MissingApiKey */ }
#[tokio::test]
async fn all_true_follows_cursor_until_empty() { /* 2페이지 → 2 요청, 결과 2개 */ }
#[tokio::test]
async fn unknown_token_is_not_found() { /* 404 → NotFound */ }
#[tokio::test]
async fn missing_price_is_none_not_zero() { /* price_usd None */ }
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --test dexpaprika_paging`
Expected: FAIL

- [ ] **Step 3: 구현**

쿼리: `tokens/search?limit=&sort=desc&order_by=volume_usd_24h[&cursor]`, `pools/search?limit=&dex_name=[&cursor]`. 키가 있으면 `Authorization: Bearer <key>` 헤더(정확한 헤더명은 응답 401 시 `MissingApiKey`로 안내). `next_cursor`가 null/빈 문자열이면 종료. `price_BNB`는 `None`으로 두고 facade가 계산한다.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --test dexpaprika_paging`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/providers/dexpaprika.rs tests/dexpaprika_paging.rs tests/fixtures
git commit -m "feat: add DexPaprika token and pool provider with cursor paging"
```

---

### Task 12: BSC JSON-RPC (V2 페어)

**Files:**
- Create: `src/providers/bsc_rpc.rs`
- Modify: `src/providers/mod.rs`
- Test: `tests/bsc_rpc.rs`

**Interfaces:**
- Consumes: `HttpClient`, `Provider::BscRpc`, `Address`, `Error`
- Produces:
  - `pub const DEFAULT_RPCS: &[&str] = &["https://bsc-rpc.publicnode.com"];`
  - `pub const PANCAKE_V2_FACTORY: &str = "0xcA143Ce32Fe78f1f7019d7d551a6402fC5350c73";`
  - `pub const SELECTOR_GET_PAIR: [u8; 4] = [0xe6, 0xa4, 0x39, 0x05];`
  - `pub const SELECTOR_GET_RESERVES: [u8; 4] = [0x09, 0x02, 0xf1, 0xac];`
  - `async get_pair(&HttpClient, &[String], &Address, &Address) -> Result<Address, Error>` — 없으면 `Address::zero()`
  - `async get_reserves(&HttpClient, &[String], &Address) -> Result<(u128, u128), Error>`
  - `async rpc_batch(&HttpClient, &[String], &[RpcCall]) -> Result<Vec<Vec<u8>>, Error>`, `RpcCall { to: Address, data: Vec<u8> }`

- [ ] **Step 1: 실패하는 테스트 작성**

```rust
#[test]
fn get_pair_calldata_is_selector_plus_two_padded_addresses() { /* 정확한 hex 문자열 비교 */ }
#[tokio::test]
async fn zero_result_means_no_pair() { /* "0x" + 64 zeros → Address::zero() */ }
#[tokio::test]
async fn reserves_decode_three_words_and_drop_the_third() { /* (u128, u128) */ }
#[tokio::test]
async fn batch_rejection_falls_back_to_single_calls() { /* batch -32000 → 개별 요청 성공 */ }
#[tokio::test]
async fn rpc_error_becomes_api_error() { /* {"error":{"code":-32005,...}} */ }
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --test bsc_rpc`
Expected: FAIL

- [ ] **Step 3: 구현**

JSON-RPC `eth_call`에 `{"to","data"}`. 결과 hex는 32바이트 워드 단위로 슬라이스. `getPair`는 1워드(주소는 뒤 20바이트), `getReserves`는 3워드(uint112 3개) 중 앞 2개만 사용. 배치가 `-32000`/`-32600`으로 거부되면 단건 루프로 폴백. RPC URL 목록은 앞에서부터 시도하고 실패 시 다음으로.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --test bsc_rpc`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/providers/bsc_rpc.rs tests/bsc_rpc.rs
git commit -m "feat: add BSC JSON-RPC pair lookup and reserve decoding"
```

---

### Task 13: 공개 파사드 `Defi`

**Files:**
- Create: `src/api.rs`, `src/config.rs`
- Modify: `src/lib.rs`
- Test: `tests/api_flows.rs`

**Interfaces:**
- Consumes: 모든 provider, `HttpClient`, `Cache`, `RateLimiter`
- Produces:
  - `Keys { dexpaprika: Option<String>, alchemy: Option<String> }`
  - `Config { http: HttpConfig, cache: CacheConfig, keys: Keys, limits: Limits, bsc_rpc: Vec<String>, gecko_base: String, llama_base: String, alchemy_base: String, dexpaprika_base: String, pancake_tokens_url: String }`
  - `Config::from_env()` — `DEXPAPRIKA_API_KEY`, `ALCHEMY_API_KEY`, `DEFI_CACHE_DIR`, `DEFI_RPC_URL`, `DEFI_TIMEOUT_SECS`
  - `HistoryRequest { coin: CoinId, vs: Currency, days: u32, provider: HistoryProvider, override_symbol: Option<String>, override_contract: Option<(String, Address)> }`
  - `HistoryProvider { Auto, CoinGecko, Alchemy }`
  - `DexPair { pair_address: Address, base: TokenRef, quote: TokenRef, reserve_base: u128, reserve_quote: u128, price_base_in_quote: f64 }`
  - `Defi::new(Config) -> Result<Defi, Error>` + spec §6 표의 메서드 전체
  - `Defi::history` 해석 규칙(spec §6.2), `Defi::dex_pair` V2 전용 규칙

- [ ] **Step 1: 실패하는 테스트 작성**

```rust
#[tokio::test]
async fn days_365_uses_coingecko() {}
#[tokio::test]
async fn days_366_without_key_is_missing_api_key() { /* exit_code 3 */ }
#[tokio::test]
async fn long_history_with_eur_is_unsupported_currency() {}
#[tokio::test]
async fn long_history_prefers_contract_when_platform_exists() { /* bnb-mainnet + address */ }
#[tokio::test]
async fn long_history_falls_back_to_symbol() { /* BTC */ }
#[tokio::test]
async fn ambiguous_long_history_symbol_errors() {}
#[tokio::test]
async fn dex_pair_zero_address_with_v3_pool_is_unsupported_pool() { /* pool_address Some */ }
#[tokio::test]
async fn dex_pair_returns_reserves_and_ratio() {}
#[tokio::test]
async fn dex_token_unknown_address_is_not_found() {}
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --test api_flows`
Expected: FAIL

- [ ] **Step 3: 구현**

`HistoryProvider::Auto`는 `days <= 365`면 CoinGecko, 아니면 Alchemy. Alchemy 경로는 `coin_ids()` 캐시로 id→`platforms`/`symbol`을 찾고 `network_for_platform` 매칭 → `AlchemyTarget::Contract`, 없으면 `Symbol`. 같은 심볼 후보가 2개 이상인데 플랫폼도 없으면 `AmbiguousSymbol`. `vs != usd` → `UnsupportedCurrency { suggestion: "expose a Coingecko-only history of 365 days or convert manually" }`. `dex_pair`: `get_pair` 0주소 → `pools_by_token(base,"pancakeswap_v3")`로 풀 존재 확인 → 있으면 `UnsupportedPool { kind: V3, pool_address }`, 없으면 `NotFound`. V2면 `get_reserves` 후 `price_base_in_quote = (r_quote as f64)/(r_base as f64)`, `TokenRef`는 큐레이티드 목록에서 주소로 채운다(없으면 심볼 빈 문자열).

- [ ] **Step 4: 통과 확인**

Run: `cargo test --test api_flows`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/api.rs src/config.rs src/lib.rs tests/api_flows.rs
git commit -m "feat: add Defi facade with history routing and V2 pair resolution"
```

---

### Task 14: CLI

**Files:**
- Modify: `src/bin/defi.rs`
- Test: `tests/cli.rs`

**Interfaces:**
- Consumes: `Defi`, `Config`, `math::*`
- Produces: spec §11의 하위 명령 전체, `--format json|csv`, 종료 코드 규칙

- [ ] **Step 1: 실패하는 테스트 작성**

`tests/cli.rs` — `env!("CARGO_BIN_EXE_defi")`로 프로세스 실행, 네트워크가 필요한 명령은 테스트하지 않는다.

```rust
#[test]
fn iloss_prints_percent() { /* defi iloss --ratio 0.8 → stdout "-0.62%" */ }
#[test]
fn compare_json_is_machine_readable() { /* --format json → serde_json::from_str 성공, buy_hold == 75.0 */ }
#[test]
fn unknown_flag_exits_2() {}
#[test]
fn missing_alchemy_key_exits_3() { /* DEFI_* 제거 + defi history bitcoin --days 400 */ }
#[test]
fn ambiguous_symbol_exits_1_and_lists_candidates() { /* 네트워크 필요 → #[ignore] */ }
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --test cli`
Expected: FAIL

- [ ] **Step 3: 구현**

`clap` derive. `#[tokio::main]`에서 `Defi::new` → 명령 실행 → `Err(e)`면 `eprintln!("{e}")` 후 `std::process::exit(e.exit_code())`. CSV는 헤더 1줄 + 행. `Pct`는 `Display`, `f64`는 그대로. `--verbose`는 `tracing_subscriber`를 켜고 벤더 출처를 stderr에 남긴다.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --test cli`
Expected: PASS (ignored 제외)

- [ ] **Step 5: Commit**

```bash
git add src/bin/defi.rs tests/cli.rs
git commit -m "feat: add CLI with json/csv output and typed exit codes"
```

---

### Task 15: 플롯 (feature `plot`)

**Files:**
- Create: `src/plot.rs`
- Modify: `src/lib.rs`, `src/bin/defi.rs` (`--png` 플래그)
- Test: 모듈 내 테스트

**Interfaces:**
- Consumes: `TimeSeries`, `Surface`
- Produces:
  - `write_line_png(&TimeSeries, &Path) -> Result<(), Error>`
  - `write_surface_heatmap_png(&Surface, &Path) -> Result<(), Error>`

- [ ] **Step 1: 실패하는 테스트 작성**

```rust
#[test]
fn writes_non_empty_png() { /* tempfile 경로, 파일 크기 > 1000 bytes, PNG magic number */ }
```

- [ ] **Step 2: 실패 확인**

Run: `cargo test --features plot --lib plot::`
Expected: FAIL

- [ ] **Step 3: 구현**

`plotters`의 `BitMapBackend`. 라인 차트는 날짜 인덱스 기반 x축, 히트맵은 `grid`를 `steps × steps` 격자로 재구성해 `il` 값 색상 매핑. 축 라벨은 USD/%. `#[cfg(feature = "plot")]`로 모듈 전체를 감싼다.

- [ ] **Step 4: 통과 확인**

Run: `cargo test --features plot --lib plot::`
Expected: PASS

- [ ] **Step 5: Commit**

```bash
git add src/plot.rs src/lib.rs src/bin/defi.rs
git commit -m "feat: add optional PNG line chart and surface heatmap"
```

---

### Task 16: 문서, 라이브 스모크, 마이그레이션 노트

**Files:**
- Modify: `README.md`
- Create: `tests/live.rs`, `docs/MIGRATION.md`

**Interfaces:**
- Consumes: 전체 공개 API
- Produces: 사용 문서, 원본 대비 breaking change 표, `#[ignore]` 라이브 테스트

- [ ] **Step 1: 라이브 스모크 테스트 작성**

`tests/live.rs`: `#[tokio::test] #[ignore]`로 llama protocols, coingecko price, dexpaprika token 1건씩. Alchemy는 `ALCHEMY_API_KEY`가 없으면 skip.

- [ ] **Step 2: 실행 확인**

Run: `cargo test --test live -- --ignored --test-threads=1`
Expected: PASS 3 tests (네트워크 필요)

- [ ] **Step 3: README 작성**

포함: 설치/빌드, 환경 변수 5개, 하위 명령 예시 5개, 종료 코드 표, 데이터 약관 고지(DefiLlama 개인/비상업, CoinGecko 출처 표기, DexPaprika beta), 의존성 정확 고정 이유, `legacy/python/` 안내.

- [ ] **Step 4: `docs/MIGRATION.md` 작성**

표: `iloss` 문자열 반환 → `Pct`, DataFrame → Vec/TimeSeries, `getChart` 기본값 변경(2배 차이), `days='max'` → Alchemy 키, `pcsTokenInfo` 심볼 첫 매치 → `AmbiguousSymbol`, `pcsSummary` 통합, `farmSimulate` 제거, `plt.show()` 제거.

- [ ] **Step 5: 전체 검증**

Run: `cargo fmt --check && cargo clippy --all-targets --all-features -- -D warnings && cargo test --all-features`
Expected: 모두 통과

- [ ] **Step 6: Commit**

```bash
git add README.md docs/MIGRATION.md tests/live.rs
git commit -m "docs: add usage, migration guide, and live smoke tests"
```

---

## Self-Review

- **Spec coverage:** §2 목표/비목표 → Task 1·14·16, §3 벤더 → Task 7–12, §4 접근법 B → Task 3·4·13, §5 구조 → Task 1·7–12, §6 매핑 → Task 7–14, §6.1 심볼 → Task 10, §6.2 Alchemy → Task 9·13, §7 타입 → Task 2, §7.1 Surface → Task 6, §8 HTTP → Task 3·4, §9 오류 → Task 2·4·13, §10 farmSimulate 제외 → Task 16 문서, §11 CLI → Task 14, §12 의존성 → Task 1, §13 테스트 → 각 Task, §14 라이선스 → Task 16, §15 위험 → Task 13·14·16. 누락 없음.
- **Step scan:** 모든 단계가 하나의 검증 가능한 행동. 위임 항목(spec §16)은 계획에서 결정하지 않았다.
- **Type consistency:** `Pct`/`Ratio`/`Address`/`TimeSeries`는 Task 2에서 정의되고 이후 모든 Task가 같은 시그니처를 쓴다. `HistoryProvider`/`PoolKind`/`Strategy` 이름은 Task 2·5·13에서 동일.
- **Review Focus:** 6개 항목 모두 담당 Task의 테스트로 고정했다(1→6·9, 2→13, 3→11·13, 4→14, 5→3, 6→9).
- **Proportion:** 구현 코드 본문 대신 시그니처·테스트·값만 적었다. 16개 Task.
