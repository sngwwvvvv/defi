# DeFi Advisory Rotation + Backtest Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** TVL 모멘텀 로테이션 전략을 순수 규칙 + 주간 cron + 주간 체결 기록으로 완성하고, 425일 홀드아웃 백테스트로 비용 후 벤치마크 초과수익을 측정하는 `defi-backtest`를 만든다.

**Architecture:** `signals/rotation.rs`의 순수 함수가 프로토콜 스냅샷을 `RotationPlan`(진입/유지/청산)으로 바꾼다. `jobs/rotation`이 DefiLlama 유니버스와 가격 이력을 모아 `protocols`/`protocol_snapshots`/`signals`에 쓰고, `signals/rotation.rs`의 같은 `plan()`을 `backtest` 모듈이 과거 데이터로 반복 호출한다. 체결 기록은 기존 `defi-api` 경로를 그대로 쓰되 로테이션 신호의 진입가를 스냅샷에서 채운다.

**Tech Stack:** Rust 1.100.1, tokio, reqwest(rustls), serde, thiserror, chrono, clap, axum, sqlx(PostgreSQL), uuid, toml, wiremock(dev), tower(dev).

**Spec:** `docs/superpowers/specs/2026-11-29-defi-advisory-system-design.md` (§6, §6.5, §11.1, §13 M3)

## Global Constraints

- Rust `1.100.1` 고정(`rust-toolchain.toml`), `Cargo.toml`의 `rust-version = "1.100"`, `Cargo.lock` 커밋.
- 직접 의존성은 정확 버전 `=x.y.z`로 고정한다. **새 의존성을 추가하지 않는다**(이 계획은 기존 의존성만 쓴다).
- 라이브러리 코드(`src/`, 바이너리 `main` 제외)에서 `unwrap()`, `expect()`, `panic!()` 금지. 테스트는 예외.
- 숫자는 문자열로 반환하지 않는다. `f64`/DB `double precision`을 쓰고 CLI에서만 포맷한다.
- 모든 `*_pct` 필드는 **퍼센트 숫자**다(`4.2` = +4.2%). 비율(`0.042`)과 섞지 않는다.
- 실행 모드는 `OFF | PAPER | LIVE` 3-state. `OFF`는 ENTER만 억제하고 EXIT/경고는 유지.
- `positions`가 보유의 유일한 진실이다. 신호를 무시했다고 보유로 간주하지 않는다.
- 벤더 호출은 cron/backtest만 한다. `defi-api` 요청 경로는 DB만 읽는다.
- 데이터가 오래되면 절대 `ENTER`가 아니라 `NO_DATA`다(보유 포지션 기준).
- 코드·주석·에러 메시지·CLI 도움말은 영어, 설계/계획/운영 문서는 한국어.
- API 읽기 경로에서 벤더를 호출하지 않는다.
- DB 테이블/컬럼은 snake_case, 시간은 `timestamptz`(UTC), 금액·비율은 `double precision`.
- `server` feature가 필요한 통합 테스트는 파일 첫 줄에 `#![cfg(feature = "server")]`를 둔다.
- API 토큰/DB URL/벤더 키는 로그에 남기지 않는다.

## Accepted Decisions

스펙이 비워 둔 지점은 다음과 같이 확정한다. 구현자는 다시 논의하지 말고 이대로 만든다.

1. **가격 이력 소스는 DefiLlama coins API** (`https://coins.llama.fi/chart/{keys}`), 키는 `coingecko:<gecko_id>`.
   현재 CoinGecko provider는 `days <= 365`로 막혀 있어 425일을 못 준다. DefiLlama는 무료·키 없이 440일을
   주는 것을 확인했다(BTC, AAVE, UNI, PENDLE). 라이브 스냅샷과 백테스트가 **같은 소스**를 쓴다.
2. **신선도는 `max_data_age_days = 1`** 로 판정한다. 일봉은 00:00 UTC에 찍히므로 24시간 벽시계 기준은
   정상적인 월요일 run을 stale로 만든다. "마지막 일봉이 하루 이상 뒤졌으면 stale"이 스펙의 의도다.
3. **로테이션은 `RISK_OFF`/`HOLD` 신호를 쓰지 않는다.** LP와 같은 패턴이다. 레짐은
   `protocol_snapshots.regime`과 `runs.stats.regime`에 남고, 보유 포지션의 청산 규칙은 계속 돈다.
4. **`protocol_snapshots.inputs_hash`는 NULL**로 둔다. 중복 방지는 `signals.dedupe_key`가 담당한다.
5. **로테이션 ENTER는 NAV 신선도 게이트를 적용하지 않는다.** NAV 게이트와 포트폴리오 한도(설계 §7.6)는
   Plan 3이 소유한다. 로테이션 신호는 수량 없이 "상위 3개 동일 가중"만 말한다.
6. **30일 보유 상한은 `EXIT`** 다(설계 §6.4의 "무효화" 목록). LP의 `REVIEW`와 다르다.
7. **백테스트 벤치마크는 BTC/ETH 50:50 바이홀드**(리밸런스 비용 없음). 전략만 회전 비용
   0.3% × 회전율을 낸다. 벤치마크에 비용을 물리면 가정이 하나 더 늘어난다.
8. **`/v1/brief`의 `rotation` 필드는 Plan 3까지 `null`** 로 둔다(`tests/api_read.rs:267`이 이미 그렇게 단언한다).
9. **TVL은 체인 스코프다.** 로테이션 유니버스는 Ethereum/Base만 보므로 TVL도 두 체인의 `chainTvls` 합을
   쓴다. 집계 TVL을 쓰면 BSC/Arbitrum에서 생긴 성장이 후보를 만들 수 있다.
10. **유니버스는 자동 그룹핑(B안)이다.** 후보 목록을 사람이 고르지 않는다(취향 편향). `/protocols`를
    부모 단위로 묶고, 부모 상세(`/protocol/{parent_slug}`)가 버전 합산 TVL과 `gecko_id`를 준다.
    토큰을 해석하지 못한 그룹은 조용히 버리지 않고 `runs.stats.skipped`에 이유와 함께 남긴다.
    생존편향(오늘 목록 기준)은 A안과 똑같이 남는다. B안은 선택 편향만 없앤다.

## Review Focus

1. `gecko_id`가 없거나, 가격 이력이 없거나, **Ethereum+Base 체인 TVL이 $1M 미만**인 프로토콜 — 집계 TVL로 대체하지 말고 후보에서 제외한다.
2. 같은 주에 두 번 실행 — 같은 ENTER가 두 개 생기면 안 된다(ISO 주 dedupe).
3. 상위 15 유니버스에서 빠진 **보유** 프로토콜 — 저장된 메타데이터로 계속 평가해 EXIT/NO_DATA를 낸다.
4. 스냅샷이 없는 로테이션 신호의 `/fill` — 진입가 NULL인 포지션이 아니라 409여야 한다.
5. 백테스트의 가격 공백 — 결측을 0으로 보지 말고 마지막 값을 이월한다(수익률 왜곡 방지).

---

## File Structure

| File | Responsibility |
|---|---|
| `src/universe.rs` (new) | 부모 그룹핑, 카테고리/체인/TVL 필터, 토큰 해석, skip 기록 |
| `src/signals/rotation.rs` (new) | 순수 규칙: 임계값, z-score 랭킹, `plan()`, 시계열 조회 헬퍼 |
| `src/signals/mod.rs` | `pub mod rotation;` 추가 |
| `src/store/protocols.rs` (new) | `protocols` upsert, `protocol_snapshots` insert/latest |
| `src/store/mod.rs` | `pub mod protocols;` |
| `src/jobs/regime.rs` (new) | 두 전략이 공유하는 30일 체인 TVL 레짐 |
| `src/jobs/rotation.rs` (new) | 유니버스 호출, 스냅샷 저장, 신호 생성 |
| `src/jobs/lp.rs` | `regime_risk_on` 제거 → `regime::risk_on` 사용, 디페그 가드 |
| `src/providers/llama.rs` | `chainTvls` 파서, `sum_chain_tvl`, `/chart` 파서, `price_chart()` |
| `src/api.rs` | `Defi::price_history()` |
| `src/backtest/mod.rs` (new) | 데이터 수집 + 리포트 + `run()` |
| `src/backtest/simulate.rs` (new) | 순수 포트폴리오 시뮬레이션 + 지표 |
| `src/bin/defi-backtest.rs` (new) | 얇은 CLI 래퍼 |
| `src/bin/defi-cron.rs` | `rotation` 서브커맨드 |
| `src/server/write.rs` | 로테이션 `/fill` 진입가 도출 |
| `config/signals.toml` | `[rotation]` 섹션, LP 디페그 임계값 |
| `Cargo.toml` | `backtest` feature + `defi-backtest` bin |
| `tests/rotation_universe.rs` (new) | 유니버스 그룹핑/필터 wiremock 테스트 |
| `tests/rotation_job.rs` (new) | DB + wiremock 잡 테스트 |
| `tests/rotation_backtest.rs` (new) | 백테스트 데이터 조립 테스트 |

---

### Task 1: Rotation thresholds, ranking, and series helpers (pure)

**Files:**
- Create: `src/signals/rotation.rs`
- Modify: `src/signals/mod.rs` (add `pub mod rotation;`)
- Modify: `config/signals.toml` (add `[rotation]`)

**Interfaces:**
- Consumes: `super::Action` (`crate::signals::Action`), `crate::types::{Point, TimeSeries}`.
- Produces:
  - `#[derive(Debug, Clone, PartialEq, serde::Deserialize)] #[serde(default)] pub struct RotationThresholds { pub min_tvl_usd: f64, pub universe_size: usize, pub top_n: usize, pub keep_rank: usize, pub max_price_7d_pct: f64, pub stop_loss_pct: f64, pub max_hold_days: i64, pub max_data_age_days: i64, pub chains: Vec<String>, pub excluded_categories: Vec<String> }`
  - `impl RotationThresholds { pub fn version(&self) -> String; #[cfg(any(feature = "server", feature = "backtest"))] pub fn from_toml(text: &str) -> Result<Self, Error> }`
  - `#[derive(Debug, Clone, PartialEq)] pub struct RotationMarket { pub slug: String, pub in_universe: bool, pub tvl_usd: f64, pub tvl7_pct: f64, pub tvl30_pct: f64, pub price_usd: f64, pub price7_pct: f64, pub price30_pct: f64, pub observed_at: DateTime<Utc> }`
  - `#[derive(Debug, Clone, PartialEq)] pub struct ScoredMarket { pub slug: String, pub score: f64 }`
  - `pub fn score(markets: &[RotationMarket], thresholds: &RotationThresholds) -> Vec<ScoredMarket>`
  - `pub fn value_at(series: &TimeSeries, at: DateTime<Utc>) -> Option<f64>`
  - `pub fn pct_change(now: f64, before: f64) -> Option<f64>`
  - `pub fn regime_risk_on(chain_tvl: &TimeSeries, at: DateTime<Utc>) -> bool`

- [ ] **Step 1: Write the failing tests**

In `src/signals/rotation.rs`, under `#[cfg(test)] mod tests`, with `fn now()` = `Utc.timestamp_opt(1_700_000_000, 0).unwrap()` and a helper
`fn market(slug: &str, tvl7: f64, tvl30: f64, price7: f64) -> RotationMarket` (tvl 100e6, price 10.0, `in_universe: true`, `observed_at: now()`):

```rust
#[test]
fn thresholds_load_from_toml_and_defaults_match_spec() {
    let t = RotationThresholds::from_toml(include_str!("../../config/signals.toml")).unwrap();
    assert_eq!(t.min_tvl_usd, 1_000_000.0);
    assert_eq!(t.universe_size, 15);
    assert_eq!(t.top_n, 3);
    assert_eq!(t.keep_rank, 5);
    assert_eq!(t.max_price_7d_pct, 25.0);
    assert_eq!(t.stop_loss_pct, 15.0);
    assert_eq!(t.max_hold_days, 30);
    assert_eq!(t.max_data_age_days, 1);
    assert_eq!(t.chains, ["Ethereum", "Base"]);
    assert_eq!(t.excluded_categories, ["Stablecoins", "CEX", "Bridge", "Canonical Bridge", "Chain"]);
    assert_eq!(t, RotationThresholds::default());
}

#[test]
fn candidates_require_positive_tvl_growth_and_a_cool_price() {
    let markets = vec![
        market("a", 10.0, 20.0, 0.0),
        market("b", -1.0, 20.0, 0.0),
        market("c", 10.0, -1.0, 0.0),
        market("d", 10.0, 20.0, 25.0),
    ];
    let ranked = score(&markets, &RotationThresholds::default());
    assert_eq!(ranked.iter().map(|s| s.slug.as_str()).collect::<Vec<_>>(), ["a"]);
}

#[test]
fn score_is_z7_plus_half_z30() {
    let markets = vec![market("a", 10.0, 10.0, 0.0), market("b", 20.0, 30.0, 0.0)];
    let ranked = score(&markets, &RotationThresholds::default());
    assert_eq!(ranked[0].slug, "b");
    assert!((ranked[0].score - 1.5).abs() < 1e-9);
    assert!((ranked[1].score + 1.5).abs() < 1e-9);
}

#[test]
fn equal_scores_rank_by_tvl_then_slug() {
    // Same growth => z of both columns is 0; the larger TVL wins, then the slug.
    let mut a = market("a", 10.0, 10.0, 0.0);
    a.tvl_usd = 200e6;
    let mut b = market("b", 10.0, 10.0, 0.0);
    b.tvl_usd = 100e6;
    let ranked = score(&[b.clone(), a.clone()], &RotationThresholds::default());
    assert_eq!(ranked[0].slug, "a");
    assert_eq!(ranked[1].slug, "b");
}

#[test]
fn non_finite_inputs_never_enter_the_ranking() {
    let mut broken = market("broken", 10.0, 10.0, 0.0);
    broken.price_usd = f64::NAN;
    let ranked = score(&[broken, market("ok", 10.0, 10.0, 0.0)], &RotationThresholds::default());
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].slug, "ok");
}

#[test]
fn value_at_uses_the_last_point_at_or_before() {
    let series = TimeSeries::new(vec![
        Point { ts: now() - chrono::Duration::days(10), value: 1.0 },
        Point { ts: now() - chrono::Duration::days(3), value: 2.0 },
        Point { ts: now(), value: 3.0 },
    ]);
    assert_eq!(value_at(&series, now() - chrono::Duration::days(5)), Some(1.0));
    assert_eq!(value_at(&series, now() - chrono::Duration::days(3)), Some(2.0));
    assert_eq!(value_at(&series, now() - chrono::Duration::days(11)), None);
}

#[test]
fn pct_change_is_hundred_based() {
    assert_eq!(pct_change(110.0, 100.0), Some(10.0));
    assert_eq!(pct_change(90.0, 100.0), Some(-10.0));
    assert_eq!(pct_change(1.0, 0.0), None);
    assert_eq!(pct_change(f64::NAN, 1.0), None);
}

#[test]
fn regime_is_the_last_value_against_thirty_days_earlier() {
    let points = |a: f64, b: f64, c: f64| TimeSeries::new(vec![
        Point { ts: now() - chrono::Duration::days(40), value: a },
        Point { ts: now() - chrono::Duration::days(30), value: b },
        Point { ts: now(), value: c },
    ]);
    assert!(regime_risk_on(&points(100.0, 80.0, 90.0), now()));
    assert!(!regime_risk_on(&points(100.0, 95.0, 90.0), now()));
    assert!(!regime_risk_on(&TimeSeries::new(Vec::new()), now()));
    assert!(!regime_risk_on(
        &TimeSeries::new(vec![Point { ts: now(), value: 90.0 }]),
        now()
    ));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server signals::rotation`
Expected: FAIL with "unresolved module" / "cannot find function `score`".

- [ ] **Step 3: Implement the thresholds, ranking, and helpers**

`RotationThresholds::default()` = the values in the test. `version()` = `format!("rotation-v1@{}", env!("DEFI_GIT_SHA"))`.
`from_toml` parses only the `[rotation]` table, mirroring `LpThresholds::from_toml` (own inner `SignalsFile { rotation: RotationThresholds }` struct, `Error::Config` on failure).

Ranking details, all pinned:
- Eligibility: `in_universe`, `tvl_usd` and `price_usd` finite and `> 0`; `tvl7_pct`, `tvl30_pct`, `price7_pct` finite; `tvl7_pct > 0.0`; `tvl30_pct > 0.0`; `price7_pct < thresholds.max_price_7d_pct`.
- z-score per column over eligible rows: `(x - mean) / std`, population std (`/ n`). If `std == 0.0` or `n < 2`, every z is `0.0`.
- `score = z(tvl7_pct) + 0.5 * z(tvl30_pct)`.
- Sort by `score` desc, then `tvl_usd` desc, then `slug` asc. Drop rows whose score is not finite.
- `value_at` = last point with `ts <= at`; `pct_change` = `(now / before - 1.0) * 100.0`, `None` when either is non-finite or `before <= 0.0`.
- `regime_risk_on` = the latest point's value is finite and greater than the last point at or before `at - 30 days`. Missing/short history is `false` (risk-off, never a default of on). This is the exact rule `jobs::lp` uses today; Task 5 makes LP call it too.

Add to `config/signals.toml`:

```toml
[rotation]
min_tvl_usd = 1000000.0
universe_size = 15
top_n = 3
keep_rank = 5
max_price_7d_pct = 25.0
stop_loss_pct = 15.0
max_hold_days = 30
max_data_age_days = 1
chains = ["Ethereum", "Base"]
excluded_categories = ["Stablecoins", "CEX", "Bridge", "Canonical Bridge", "Chain"]
```

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --features server signals::rotation`
Expected: PASS (8 tests).

- [ ] **Step 5: Commit**

```bash
git add src/signals/rotation.rs src/signals/mod.rs config/signals.toml
git commit -m "feat: add rotation thresholds and z-score ranking"
```

---

### Task 2: Rotation entry, hold, and exit plan (pure)

**Files:**
- Modify: `src/signals/rotation.rs`

**Interfaces:**
- Consumes: Task 1's `RotationMarket`, `RotationThresholds`, `score`.
- Produces:
  - `pub struct RotationHolding { pub slug: String, pub entry_price_usd: Option<f64>, pub opened_at: DateTime<Utc> }`
  - `pub struct RotationExit { pub slug: String, pub action: Action, pub reasons: Vec<String> }`
  - `pub struct RotationPlan { pub ranked: Vec<ScoredMarket>, pub entries: Vec<String>, pub holds: Vec<String>, pub exits: Vec<RotationExit> }`
  - `pub fn plan(markets: &[RotationMarket], holdings: &[RotationHolding], risk_on: bool, thresholds: &RotationThresholds, now: DateTime<Utc>) -> RotationPlan`

- [ ] **Step 1: Write the failing tests**

Helpers: `fn holding(slug: &str, entry: f64, days_open: i64) -> RotationHolding`; `fn ranks() -> Vec<RotationMarket>` returning
`a..f` with `tvl7_pct` 60, 50, 40, 30, 20, 10 (all `tvl30_pct: 10.0`, `price7_pct: 0.0`).

```rust
#[test]
fn entries_are_the_top_three_not_already_held() {
    let report = plan(&ranks(), &[holding("a", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert_eq!(report.entries, ["b", "c"]);
    assert!(report.exits.is_empty());
}

#[test]
fn a_held_candidate_inside_the_top_five_is_kept() {
    let report = plan(&ranks(), &[holding("d", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert_eq!(report.holds, ["d"]);
    assert!(report.exits.is_empty());
}

#[test]
fn a_held_candidate_outside_the_top_five_exits() {
    let report = plan(&ranks(), &[holding("f", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert_eq!(report.exits.len(), 1);
    assert_eq!(report.exits[0].action, Action::Exit);
    assert!(report.exits[0].reasons[0].contains("rank"));
}

#[test]
fn a_holding_that_left_the_universe_exits() {
    let mut markets = ranks();
    markets[5].in_universe = false; // "f" fell below the TVL floor
    let report = plan(&markets, &[holding("f", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert_eq!(report.exits[0].action, Action::Exit);
    assert!(report.exits[0].reasons[0].contains("universe"));
}

#[test]
fn risk_off_suppresses_entries_but_keeps_exits() {
    let report = plan(&ranks(), &[holding("f", 10.0, 1)], false, &RotationThresholds::default(), now());
    assert!(report.entries.is_empty());
    assert_eq!(report.exits.len(), 1);
}

#[test]
fn tvl_turn_negative_exits_before_the_rank_rule() {
    let mut markets = ranks();
    markets[0].tvl7_pct = -1.0; // "a" is held and would otherwise rank first
    let report = plan(&markets, &[holding("a", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert_eq!(report.exits[0].action, Action::Exit);
    assert!(report.exits[0].reasons[0].contains("tvl7"));
}

#[test]
fn stop_loss_triggers_at_minus_fifteen_percent() {
    let mut markets = ranks();
    markets[0].price_usd = 8.5; // entry 10.0
    let report = plan(&markets, &[holding("a", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert_eq!(report.exits[0].action, Action::Exit);
    assert!(report.exits[0].reasons[0].contains("stop"));

    markets[0].price_usd = 8.6;
    let report = plan(&markets, &[holding("a", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert!(report.exits.is_empty());
    assert_eq!(report.holds, ["a"]);
}

#[test]
fn max_holding_period_exits() {
    let report = plan(&ranks(), &[holding("a", 10.0, 30)], true, &RotationThresholds::default(), now());
    assert_eq!(report.exits[0].action, Action::Exit);
    assert!(report.exits[0].reasons[0].contains("held"));
}

#[test]
fn stale_market_is_no_data_not_an_entry() {
    let mut markets = ranks();
    for market in &mut markets {
        market.observed_at = now() - chrono::Duration::days(2);
    }
    let report = plan(&markets, &[], true, &RotationThresholds::default(), now());
    assert!(report.entries.is_empty());
    assert!(report.ranked.is_empty());

    let report = plan(&markets, &[holding("a", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert_eq!(report.exits[0].action, Action::NoData);
    assert!(report.exits[0].reasons[0].contains("old"));
}

#[test]
fn holding_without_market_data_is_no_data() {
    let report = plan(&ranks(), &[holding("gone", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert_eq!(report.exits[0].slug, "gone");
    assert_eq!(report.exits[0].action, Action::NoData);
}

#[test]
fn holding_without_entry_price_is_no_data() {
    let report = plan(&ranks(), &[holding("a", 10.0, 1)], true, &RotationThresholds::default(), now());
    assert!(report.exits.is_empty());

    let report = plan(
        &ranks(),
        &[RotationHolding { slug: "a".into(), entry_price_usd: None, opened_at: now() }],
        true,
        &RotationThresholds::default(),
        now(),
    );
    assert_eq!(report.exits[0].action, Action::NoData);
    assert!(report.exits[0].reasons[0].contains("entry price"));
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server signals::rotation`
Expected: FAIL with "cannot find function `plan`".

- [ ] **Step 3: Implement `plan()`**

Order inside `plan`, exactly:
1. `fresh` = markets whose `(now - observed_at).num_days() <= thresholds.max_data_age_days`; `ranked = score(&fresh, thresholds)`.
2. `entries` = only when `risk_on`: walk `ranked` in order, take slugs not in `holdings`, stop at `thresholds.top_n`.
3. For each holding, in input order:
   - no market with that slug → `NoData`, reason `"no market data"`.
   - market not fresh → `NoData`, reason `"data is N days old"`.
   - `tvl7_pct < 0.0` → `Exit`, reason `"tvl7 turned negative (X%)"`.
   - `entry_price_usd` is `None`, non-finite, or `<= 0` → `NoData`, reason `"no entry price recorded"`.
   - `price_usd <= entry_price_usd * (1 - stop_loss_pct/100)` → `Exit`, reason `"stop loss: price X vs entry Y (-Z%)"`.
   - `(now - opened_at).num_days() >= max_hold_days` → `Exit`, reason `"held N days (max M)"`.
   - `!market.in_universe` → `Exit`, reason `"left universe"`.
   - rank (1-based index in `ranked`) missing or `> keep_rank` → `Exit`, reason `"rank N outside top M"`.
   - otherwise `holds`.
4. `ranked` is returned unchanged for the caller's facts.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --features server signals::rotation`
Expected: PASS (19 tests).

- [ ] **Step 5: Commit**

```bash
git add src/signals/rotation.rs
git commit -m "feat: add rotation entry and exit plan"
```

---

### Task 3: Protocol metadata and snapshot store

**Files:**
- Create: `src/store/protocols.rs`
- Modify: `src/store/mod.rs` (add `pub mod protocols;`)
- Create: `tests/db_protocols.rs`

**Interfaces:**
- Produces:
  - `pub struct ProtocolRecord { pub slug: String, pub name: Option<String>, pub gecko_id: Option<String>, pub category: Option<String>, pub chains: Vec<String> }`
  - `pub struct ProtocolSnapshot { pub slug: String, pub taken_at: DateTime<Utc>, pub tvl_usd: f64, pub mcap_usd: Option<f64>, pub price_usd: f64, pub tvl7_pct: f64, pub tvl30_pct: f64, pub price7_pct: f64, pub price30_pct: f64, pub regime: String }`
  - `pub async fn upsert(db: &Db, record: &ProtocolRecord) -> Result<(), Error>`
  - `pub async fn insert_snapshot(db: &Db, snapshot: &ProtocolSnapshot) -> Result<(), Error>`
  - `pub async fn latest_snapshot(db: &Db, slug: &str) -> Result<Option<ProtocolSnapshot>, Error>`
  - `pub async fn get(db: &Db, slug: &str) -> Result<Option<ProtocolRecord>, Error>`

- [ ] **Step 1: Write the failing test**

`tests/db_protocols.rs` (follow `tests/db_pools.rs`: `#![cfg(feature = "server")]`, `DB_LOCK`, `test_db()` that truncates `protocols, protocol_snapshots RESTART IDENTITY CASCADE`, `#[ignore = "needs DATABASE_URL"]`):

```rust
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn upsert_refreshes_metadata_and_latest_snapshot_wins() {
    let _guard = DB_LOCK.lock().await;
    let db = test_db().await;
    let mut record = record("aave", Some("aave"));
    protocols::upsert(&db, &record).await.unwrap();
    record.name = Some("Aave v3".to_string());
    protocols::upsert(&db, &record).await.unwrap();
    assert_eq!(protocols::get(&db, "aave").await.unwrap().unwrap().name.as_deref(), Some("Aave v3"));

    protocols::insert_snapshot(&db, &snapshot("aave", 0, 10.0)).await.unwrap();
    protocols::insert_snapshot(&db, &snapshot("aave", 1, 11.0)).await.unwrap();
    let latest = protocols::latest_snapshot(&db, "aave").await.unwrap().unwrap();
    assert_eq!(latest.price_usd, 11.0);
    assert_eq!(latest.regime, "RISK_ON");
    assert!(protocols::latest_snapshot(&db, "missing").await.unwrap().is_none());
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"; cargo test --features server --test db_protocols -- --ignored`
Expected: FAIL to compile (module missing).

- [ ] **Step 3: Implement the store**

SQL is straightforward: `INSERT ... ON CONFLICT (slug) DO UPDATE SET name = $2, gecko_id = $3, category = $4, chains = $5, updated_at = now()`.
`insert_snapshot` writes `tvl_usd, mcap_usd, price_usd, tvl7_pct, tvl30_pct, price7_pct, price30_pct, regime` and leaves `inputs_hash` NULL.
`latest_snapshot` orders by `taken_at DESC, id DESC LIMIT 1`, selecting the struct's columns.
`get` selects `slug, name, gecko_id, category, chains` into `ProtocolRecord` (`FromRow`).

- [ ] **Step 4: Run test to verify it passes**

Run: `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"; cargo test --features server --test db_protocols -- --ignored`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/store/protocols.rs src/store/mod.rs tests/db_protocols.rs
git commit -m "feat: store protocol metadata and TVL snapshots"
```

---

### Task 4: Rotation universe selection (parent grouping)

**Files:**
- Create: `src/universe.rs`
- Modify: `src/lib.rs` (add `pub mod universe;`)
- Modify: `src/providers/llama.rs` (`chainTvls` parsing + `sum_chain_tvl`)
- Modify: `tests/fixtures/llama_protocol.json` + `tests/serde_fixtures.rs`
- Create: `tests/rotation_universe.rs`

**Interfaces:**
- Consumes: `Defi::{protocols, protocol, coin_ids}`, `RotationThresholds`, `llama::{Protocol, ProtocolDetail}`, `types::TimeSeries`.
- Produces:
  - `pub struct ProtocolDetail { pub meta: ProtocolMeta, pub tvl: TimeSeries, pub chain_tvls: std::collections::HashMap<String, TimeSeries> }`
  - `pub fn sum_chain_tvl(detail: &ProtocolDetail, chains: &[String]) -> Option<TimeSeries>` in `providers::llama`
  - `pub struct UniverseEntry { pub slug: String, pub name: String, pub gecko_id: String, pub category: Option<String>, pub chains: Vec<String>, pub tvl_usd: f64, pub mcap_usd: Option<f64>, pub detail: ProtocolDetail }`
  - `pub struct Skipped { pub slug: String, pub reason: String }`
  - `pub async fn rotation(defi: &Defi, thresholds: &RotationThresholds) -> Result<(Vec<UniverseEntry>, Vec<Skipped>), Error>` in `universe`

- [ ] **Step 1: Write the failing tests**

`tests/rotation_universe.rs` (wiremock only, no DB; `#![cfg(feature = "server")]` not needed —
this module compiles in the default build, so no cfg line):

```rust
#[test]
fn sum_chain_tvl_adds_the_configured_chains_by_timestamp() {
    // detail with Ethereum on days 0,1,2 and Base on days 1,2
    // -> 3 points; day 0 = ETH only; day 1 = ETH + Base.
}

#[tokio::test]
async fn versions_are_grouped_under_the_parent() {
    // /protocols: aave-v3 (9B) + aave-v2 (1B), both parentProtocol "parent#aave"
    // /protocol/aave: gecko_id "aave", chainTvls Ethereum 10B + Base 0.5B
    // -> exactly one entry, slug "aave", tvl_usd 10.5B
}

#[tokio::test]
async fn excluded_categories_are_dropped() {
    // /protocols: a Bridge group and a Lending group
    // -> only the Lending group is fetched and returned
}

#[tokio::test]
async fn token_falls_back_to_the_symbol() {
    // parent detail: gecko_id null, symbol "MORPHO"
    // /coins/list: [{"id":"morpho","symbol":"MORPHO"},{"id":"morpho-2","symbol":"MORPHO"}]
    // -> entry.gecko_id == "morpho" (exact group-slug match wins)
}

#[tokio::test]
async fn unresolvable_token_is_skipped_and_recorded() {
    // parent detail: gecko_id null, symbol "ZZZ" with no coin-list match
    // -> not in entries; skipped == [{slug, reason contains "token"}]
}

#[tokio::test]
async fn chain_scoped_tvl_applies_the_floor() {
    // group A: Ethereum 0.4M + Base 0.4M -> dropped
    // group B: Ethereum 2M -> kept
}

#[tokio::test]
async fn the_cap_is_applied_before_the_chain_filter() {
    // three groups with aggregate TVL 30/20/10 and universe_size 2.
    // only the first two are fetched; the smallest never gets a /protocol call.
}
```

`tests/serde_fixtures.rs`: change `tests/fixtures/llama_protocol.json`'s `chainTvls` to the live shape
(`"Ethereum": { "tvl": [{ "date": 1541203200, "totalLiquidityUSD": 34643 }] }`) and assert:

```rust
assert_eq!(detail.chain_tvls["Ethereum"].len(), 1);
assert_eq!(detail.chain_tvls["Ethereum"].last().unwrap().value, 34643.0);
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --test rotation_universe`
Expected: FAIL to compile (`universe` missing, `chain_tvls` missing).

- [ ] **Step 3: Implement the parser, chain sum, and universe selection**

**Parser.** Extend `ProtocolDetail` and the raw struct:

```rust
#[derive(serde::Deserialize)]
struct RawChainSeries { #[serde(default)] tvl: Vec<RawPoint> }

struct RawProtocolDetail {
    #[serde(flatten)] meta: ProtocolMeta,
    #[serde(default)] tvl: Vec<RawPoint>,
    #[serde(rename = "chainTvls", default)] chain_tvls: HashMap<String, RawChainSeries>,
}
```

`into_detail` maps each chain through `points_from_raw`. Keys like `Ethereum-borrowed`/`Ethereum-staking` stay in
the map but are never selected by `sum_chain_tvl`.

**`sum_chain_tvl`.** For each configured chain (case-insensitive key match), add its points into a
`BTreeMap<i64, f64>` keyed by timestamp; return the sorted `TimeSeries`. `None` when no configured chain
exists or the result is empty. Summing children is not needed: parent endpoints already aggregate versions.

**`universe::rotation`**, in order:
1. `defi.protocols()` and group rows: key = `parentProtocol` with the `parent#` prefix stripped, else the
   row's own `slug`. Keep the group's category (first non-null child category) and child `gecko_id`s.
2. Drop groups whose category matches `thresholds.excluded_categories` (case-insensitive).
3. Group aggregate TVL = sum of child `tvl` (ignore `None`). Drop `< min_tvl_usd`; sort desc and
   truncate to `universe_size`. This cap is applied **before** the chain-scope filter: a group whose
   aggregate is high but whose Ethereum/Base TVL is low consumes a slot and is not backfilled.
4. For each of those groups, `defi.protocol(&slug)` (failure → `Skipped`).
5. `sum_chain_tvl(&detail, &thresholds.chains)` (missing → `Skipped("no configured chain TVL")`).
   Latest value `< min_tvl_usd` → `Skipped("below TVL floor")`.
6. Token: `detail.meta.gecko_id` non-empty → use it; else any child `gecko_id`; else fetch
   `defi.coin_ids()` once and match the detail's `symbol` case-insensitively, preferring an id equal to
   the group slug, then an id starting with the slug, then a single candidate. Otherwise
   `Skipped("token unresolved")`.
7. `UniverseEntry { slug, name: detail.meta.name, gecko_id, category, chains: configured chains present
   in `chain_tvls`, tvl_usd: latest chain TVL, mcap_usd: detail.meta.mcap, detail }`.
8. Return `(entries, skipped)` in the order produced (no re-sort: the cap was applied on aggregate TVL).

Bounded work: at most `universe_size` heavy `/protocol/{slug}` calls per run. `registry` responses can be
large (Curve ~32 MB); the weekly cron needs `DEFI_TIMEOUT_SECS=120` (document it in Task 6's README step).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --test rotation_universe; cargo test --features server --test serde_fixtures`
Expected: PASS (7 + existing).

- [ ] **Step 5: Commit**

```bash
git add src/universe.rs src/lib.rs src/providers/llama.rs tests/rotation_universe.rs \
  tests/serde_fixtures.rs tests/fixtures/llama_protocol.json
git commit -m "feat: select the rotation universe by parent-grouped chain TVL"
```

---

### Task 5: Shared regime helper, price history, and the rotation job

**Files:**
- Create: `src/jobs/regime.rs`
- Create: `src/jobs/rotation.rs`
- Modify: `src/jobs/mod.rs` (add both modules)
- Modify: `src/jobs/lp.rs` (delete `regime_risk_on`, call `regime::risk_on`)
- Modify: `src/providers/llama.rs` (chart parser + `price_chart`)
- Modify: `src/api.rs` (add `price_history`)
- Create: `tests/rotation_job.rs`

**Interfaces:**
- Consumes: Task 1-4; `universe::rotation`, `UniverseEntry`, `Skipped`; `Defi::{protocol, chain_tvl, price_history}`; `signals::{insert, record_run_start, record_run_finish}`; `positions::list`.
- Produces:
  - `pub(crate) async fn risk_on(defi: &Defi) -> bool` in `jobs::regime`
  - `pub async fn price_history(&self, keys: &[String], start: DateTime<Utc>, span_days: u32) -> Result<HashMap<String, TimeSeries>, Error>` on `Defi`
  - `pub async fn price_chart(client: &HttpClient, base: &str, keys: &[String], start_secs: i64, span_days: u32) -> Result<HashMap<String, TimeSeries>, Error>` in `providers::llama`
  - `pub struct RunStats { pub universe: usize, pub observed: usize, pub entered: usize, pub exited: usize, pub holds: usize, pub no_data: usize, pub risk_on: bool }`
  - `pub async fn run(defi: &Defi, db: &Db, thresholds: &RotationThresholds, mode: Mode, now: DateTime<Utc>) -> Result<RunStats, Error>` in `jobs::rotation`

- [ ] **Step 1: Write the failing tests**

`tests/rotation_job.rs` mirrors `tests/lp_job.rs` (same `DB_LOCK`, `config(server)`, `test_db()`; the truncate list must add `protocols, protocol_snapshots`). Mounts:

```rust
async fn mount_universe(server: &MockServer) {
    // /protocols: aave (Ethereum, 9B), uni (Ethereum, 7B), pendle (Base, 3B),
    //            a Stablecoins row, a Bridge row
    // /protocol/{slug}: name, gecko_id, chainTvls { Ethereum|Base: { tvl: [now-30d, now-7d, now] } }
}

async fn mount_chart(server: &MockServer, now: DateTime<Utc>, rows: &[(&str, f64, f64)]) {
    // GET path_regex("/chart/.*") -> {"coins": {"coingecko:aave": {"prices":[...]}, ...}}
}
```

Tests:

```rust
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn run_stores_snapshots_and_enters_the_top_three() {
    // risk_on, 3 eligible protocols, fresh data.
    let stats = rotation::run(&defi, &db, &RotationThresholds::default(), Mode::Paper, now).await.unwrap();
    assert_eq!(stats.universe, 3);
    assert_eq!(stats.entered, 3);
    assert!(stats.risk_on);
    // protocol_snapshots: 3 rows, regime = 'RISK_ON'
    // signals: 3 ENTER, strategy = rotation, subject_type = protocol,
    //          dedupe_key starts with "rotation|aave|ENTER|<iso year>-W<iso week>"
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn second_run_in_the_same_week_does_not_duplicate() {
    // run twice; stats.entered == 0 on the second run; signals count still 3
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn risk_off_writes_snapshots_but_no_enter() {
    // chain TVL down 30d: stats.entered == 0, stats.risk_on == false, snapshots still stored
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn held_protocol_outside_the_universe_still_exits() {
    // insert a fill-driven open rotation position for "old" (metadata row + snapshot),
    // not in /protocols, but its detail+price still fetch fine.
    // Expect one EXIT signal for "old" with reason "left universe".
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn protocol_without_price_is_not_a_candidate() {
    // /chart omits coingecko:pendle; expect 2 ENTER signals and pendle has no snapshot row
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"; cargo test --features server --test rotation_job -- --ignored`
Expected: FAIL to compile (module missing).

- [ ] **Step 3: Implement regime, price history, and the job**

**Regime.** Move `/v2/historicalChainTvl` fetching from `jobs/lp.rs` into `jobs/regime.rs`:

```rust
pub(crate) async fn risk_on(defi: &Defi) -> bool {
    match defi.chain_tvl(None).await {
        Ok(series) => series.last().is_some_and(|last| {
            crate::signals::rotation::regime_risk_on(&series, last.ts)
        }),
        Err(_) => false,
    }
}
```

`lp.rs` then calls `regime::risk_on(defi)` and its local `regime_risk_on`/`REGIME_DAYS` are deleted. One implementation only: LP and rotation must never disagree, and the backtest replays the same function.

**Price chart.** `providers::llama`:

```rust
#[derive(serde::Deserialize)]
struct RawChart { coins: HashMap<String, RawChartSeries> }
#[derive(serde::Deserialize)]
struct RawChartSeries { prices: Vec<RawChartPoint> }
#[derive(serde::Deserialize)]
struct RawChartPoint { timestamp: i64, price: f64 }

pub async fn price_chart(client: &HttpClient, base: &str, keys: &[String], start_secs: i64, span_days: u32) -> Result<HashMap<String, TimeSeries>, Error>
```

GET `{base}/chart/{comma-joined-keys}?start={start_secs}&span={span_days}&period=1d` through `get_json_cached(Provider::Llama, ..., &[], TTL_TVL)`. Convert each price with `seconds_to_point`. A key absent from the response is simply absent from the map.

**Defi.** `price_history` calls `price_chart` with `self.base.llama_coins` and `start.timestamp()`.

**Job.** `collect_and_evaluate` does, in order:
1. `risk_on = regime::risk_on(defi).await`.
2. `let (universe, skipped) = universe::rotation(defi, thresholds).await?;`
3. Open rotation positions: `positions::list(db, mode_filter, Some(Open))` filtered by
   `strategy == "rotation"`; `mode_filter` is `None` when `mode == Off` (same as LP). Build
   `holdings: Vec<RotationHolding>` from them as `{ slug: subject_id, entry_price_usd, opened_at }`.
4. Held slugs missing from the universe: fetch `defi.protocol(slug)` and
   `llama::sum_chain_tvl(&detail, &thresholds.chains)`; `gecko_id` from `protocols::get`. A failure
   is recorded as `skipped` with reason `"held: ..."` and the position becomes `NoData`.
5. Price history: one batched `defi.price_history(&keys, now - 31 days, 31)` for the gecko ids of the
   universe plus the held slugs.
6. Build `RotationMarket` from `entry.detail`'s chain series (or the held detail) + the price series:
   `in_universe` is `true` for universe entries and `false` for held-only; `tvl7_pct =
   pct_change(tvl_now, tvl_7d)`, same for 30d/price; `observed_at = min(last chain-TVL ts, last price ts)`.
   Any missing/`None` value → skip that protocol and, if held, it appears as `NoData`.
7. `protocols::upsert` for each universe entry (name, gecko_id, category, chains).
   `protocols::insert_snapshot` for each built market (regime = `RISK_ON`/`RISK_OFF`).
8. `plan = rotation::plan(&markets, &holdings, risk_on, thresholds, now)`.
9. Insert ENTER signals only when `mode != Off`: one per `plan.entries`, facts = protocol name, rank,
   universe size, regime, score, tvl, tvl7/tvl30 pct, price, price7/price30 pct, data age days;
   invalidation = `{tvl7_pct_negative: true, stop_loss_pct, max_hold_days, keep_rank}`.
10. Insert EXIT/`NO_DATA` signals from `plan.exits`, facts = `position_id`, reasons, rank when known,
    entry/current price, `pnl_pct` when both prices exist.
11. Counts into `RunStats`; `runs` row via `record_run_start`/`record_run_finish` with
    `stats = {universe, observed, entered, exited, holds, no_data, regime, errors, skipped}` where
    `skipped` is the `Vec<Skipped>` serialized as-is. `exited` counts `Action::Exit` signals inserted;
    `no_data` counts `Action::NoData`. The same `run()` wrapper pattern as `jobs::lp::run` (failure still
    records `status = 'error'`).

Signal shape:

```rust
NewSignal {
    strategy: Strategy::Rotation,
    subject_type: "protocol".to_string(),
    subject_id: slug,
    action,
    score: Some(score) /* ENTER */,
    facts: json!({ ... }),
    invalidation: json!({ ... }),
    thresholds_version: thresholds.version(),
    code_version: env!("DEFI_GIT_SHA").to_string(),
    mode,
    expires_at: None,
    dedupe_key: format!("rotation|{slug}|{}|{}", action.as_str(), iso_week),
}
```

`iso_week` is `format!("{}-W{:02}", now.iso_week().year(), now.iso_week().week())` (`chrono::Datelike`).

`OFF` suppresses ENTER only; exits still insert.

- [ ] **Step 4: Run tests to verify they pass**

Run: `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"; cargo test --features server --test rotation_job -- --ignored`
Expected: PASS (5 tests). Also `cargo test --features server --test lp_job -- --ignored` must stay green
(regime refactor).

- [ ] **Step 5: Commit**

```bash
git add src/jobs/regime.rs src/jobs/rotation.rs src/jobs/mod.rs src/jobs/lp.rs \
  src/providers/llama.rs src/api.rs tests/rotation_job.rs
git commit -m "feat: add the weekly rotation job"
```

---

### Task 6: `defi-cron rotation` and README

**Files:**
- Modify: `src/bin/defi-cron.rs`
- Modify: `README.md`

**Interfaces:**
- Consumes: `rotation::run`, `RotationThresholds::from_toml`.
- Produces: `defi-cron rotation` subcommand.

- [ ] **Step 1: Add the subcommand**

```rust
enum Command {
    Lp,
    /// Rank protocol TVL momentum and emit weekly rotation signals.
    Rotation,
}
```

In `run()`, load the thresholds inside each arm (an unused binding would fail clippy):

```rust
match cli.command {
    Command::Lp => {
        let thresholds = LpThresholds::from_toml(&std::fs::read_to_string(&app.thresholds_path)?)?;
        // existing lp::run call
    }
    Command::Rotation => {
        let thresholds =
            RotationThresholds::from_toml(&std::fs::read_to_string(&app.thresholds_path)?)?;
        let stats = rotation::run(&defi, &db, &thresholds, app.mode, Utc::now()).await?;
        println!(
            "rotation: universe={} observed={} entered={} exited={} holds={} no_data={} regime={}",
            stats.universe, stats.observed, stats.entered, stats.exited, stats.holds,
            stats.no_data, if stats.risk_on { "RISK_ON" } else { "RISK_OFF" }
        );
    }
}
```

- [ ] **Step 2: Verify it builds and runs against a missing DB**

Run: `cargo build --features server --bin defi-cron`
Expected: builds. `cargo run --features server --bin defi-cron -- rotation` with a wrong `DATABASE_URL` prints the DB error and exits 1 (not a usage error).

- [ ] **Step 3: Update the README command list**

Add under the existing cron section: `rotation` runs weekly (Monday 00:00 UTC on Railway), needs no
extra env vars, and writes `protocol_snapshots` + `signals`. Add that the rotation cron needs a longer
timeout than the API (`DEFI_TIMEOUT_SECS=120`): one `/protocol/{slug}` response can exceed 30 MB
(Curve ~32 MB), and the default 30 s timeout would abort the run.

- [ ] **Step 4: Run the full check**

Run: `cargo fmt --check; cargo clippy --all-targets --all-features -- -D warnings`
Expected: 0.

- [ ] **Step 5: Commit**

```bash
git add src/bin/defi-cron.rs README.md
git commit -m "feat: add rotation subcommand to defi-cron"
```

---

### Task 7: Record rotation fills from the protocol snapshot

**Files:**
- Modify: `src/server/write.rs`
- Modify: `tests/api_write.rs`

**Interfaces:**
- Consumes: `store::protocols::latest_snapshot`, `signals::Strategy`.
- Produces: `/fill` derives `entry_price_usd` for rotation signals; `entry_ratio` and `entry_liquidity_usd` stay `None`.

- [ ] **Step 1: Write the failing tests**

In `tests/api_write.rs` add `protocols, protocol_snapshots` to the truncate list and two helpers: `insert_rotation_signal(db, slug, mode) -> Uuid` and `insert_protocol_snapshot(db, slug, price)`.

```rust
#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn rotation_fill_derives_the_entry_price_from_the_snapshot() {
    // signal: Strategy::Rotation, subject_type "protocol", subject_id "aave", subject "aave"
    // snapshot price 90.5
    // POST /fill {signal_id, size_usd: 1000}
    // 201; body entry_price_usd == 90.5, entry_ratio == null, entry_liquidity_usd == null,
    //      ratio_source == "snapshot"
}

#[tokio::test]
#[ignore = "needs DATABASE_URL"]
async fn rotation_fill_without_snapshot_is_conflict() {
    // no protocol snapshot -> 409, and positions is still empty
}
```

- [ ] **Step 2: Run tests to verify they fail**

Run: `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"; cargo test --features server --test api_write -- --ignored rotation_fill`
Expected: FAIL (409 for the first test; no protocol store yet).

- [ ] **Step 3: Branch `/fill` on the signal's strategy**

Replace the current snapshot block with (add `Strategy` to the `use crate::signals::{...}` line and import `crate::store::protocols`):

```rust
let (entry_ratio, entry_price_usd, entry_liquidity_usd, ratio_source) = match signal.strategy {
    Strategy::Lp => {
        let snapshot = pools::latest(&state.db, &signal.subject_id).await?;
        let entry_liquidity_usd = snapshot.as_ref().map(|snapshot| snapshot.liquidity_usd);
        let (ratio, source) = match body.entry_ratio {
            Some(ratio) => (Some(ratio), RatioSource::Human),
            None => {
                let snapshot = snapshot.ok_or_else(|| {
                    Error::Conflict(format!(
                        "no pool snapshot for {} to derive entry_ratio",
                        signal.subject_id
                    ))
                })?;
                (Some(snapshot.price_ratio), RatioSource::Snapshot)
            }
        };
        (ratio, body.entry_price_usd, entry_liquidity_usd, source)
    }
    Strategy::Rotation => {
        let snapshot = protocols::latest_snapshot(&state.db, &signal.subject_id)
            .await?
            .ok_or_else(|| {
                Error::Conflict(format!(
                    "no protocol snapshot for {} to derive entry_price_usd",
                    signal.subject_id
                ))
            })?;
        (body.entry_ratio, body.entry_price_usd.or(Some(snapshot.price_usd)), None, RatioSource::Snapshot)
    }
};
```

Keep the existing `NewPosition` construction, using the new bindings.

- [ ] **Step 4: Run tests to verify they pass**

Run: `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"; cargo test --features server --test api_write -- --ignored`
Expected: PASS (all tests, including the two new ones).

- [ ] **Step 5: Commit**

```bash
git add src/server/write.rs tests/api_write.rs
git commit -m "feat: derive rotation entry price when recording a fill"
```

---

### Task 8: Stablecoin depeg guard for LP candidates

**Files:**
- Modify: `src/signals/lp.rs`
- Modify: `src/jobs/lp.rs`
- Modify: `config/signals.toml`

**Interfaces:**
- Produces:
  - `pub const STABLECOINS: [&str; 4]` (lowercase BSC addresses: USDT, USDC, BUSD, FDUSD)
  - `pub fn depegged_stable(pool_tokens: &[&str], stable_prices: &std::collections::HashMap<String, f64>, max_depeg_pct: f64) -> Option<String>`
  - `LpThresholds.max_stable_depeg_pct: f64` (default `1.0`)

- [ ] **Step 1: Write the failing tests**

In `src/signals/lp.rs`:

```rust
#[test]
fn stable_within_one_percent_passes() {
    let mut prices = HashMap::new();
    prices.insert(STABLECOINS[0].to_string(), 0.995);
    assert_eq!(depegged_stable(&[STABLECOINS[0], "0xtoken"], &prices, 1.0), None);
}

#[test]
fn stable_beyond_one_percent_is_excluded() {
    let mut prices = HashMap::new();
    prices.insert(STABLECOINS[0].to_string(), 0.98);
    assert_eq!(depegged_stable(&[STABLECOINS[0], "0xtoken"], &prices, 1.0).as_deref(), Some(STABLECOINS[0]));
}

#[test]
fn missing_stable_price_is_treated_as_depegged() {
    let prices = HashMap::new();
    assert_eq!(depegged_stable(&[STABLECOINS[0]], &prices, 1.0).as_deref(), Some(STABLECOINS[0]));
}

#[test]
fn non_stable_pair_is_never_flagged() {
    let prices = HashMap::new();
    assert_eq!(depegged_stable(&["0xaaa", "0xbbb"], &prices, 1.0), None);
}
```

Also extend the existing `thresholds_load_from_toml_and_defaults_match_spec` with
`assert_eq!(t.max_stable_depeg_pct, 1.0);`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features server signals::lp`
Expected: FAIL (missing items).

- [ ] **Step 3: Implement the guard and wire it into candidate discovery**

- Add `max_stable_depeg_pct: f64` to `LpThresholds` (default `1.0`) and to `config/signals.toml` (`max_stable_depeg_pct = 1.0`).
- `depegged_stable` returns the first token that is in `STABLECOINS` and either has no price or deviates from `1.0` by more than `max_depeg_pct` percent.
- In `jobs::lp::candidates`, before filtering, fetch stable prices:

```rust
let keys: Vec<String> = STABLECOINS.iter().map(|token| format!("bsc:{token}")).collect();
let quotes = defi.prices(&keys).await?;
let stable_prices: HashMap<String, f64> = quotes
    .into_iter()
    .filter_map(|(key, point)| {
        let token = key.rsplit(':').next()?.to_ascii_lowercase();
        Some((token, point.price))
    })
    .collect();
```

Then drop any pool whose base or quote flags:

```rust
.filter(|pool| {
    let base = pool.base.to_string();
    let quote = pool.quote.to_string();
    depegged_stable(
        &[base.as_str(), quote.as_str()],
        &stable_prices,
        thresholds.max_stable_depeg_pct,
    )
    .is_none()
})
```

`defi.prices(...)` failing propagates out of `candidates`, which `collect_and_evaluate` already records as an error and treats as "no candidates" (fail closed: no stable pool ENTER without a peg check; open positions still evaluated).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --features server signals::lp`
Expected: PASS. Then `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"; cargo test --features server --test lp_job -- --ignored`
Expected: PASS — the LP job tests must now mount `/prices/current/bsc:...` (add a mock returning `1.0` for each stable).

- [ ] **Step 5: Commit**

```bash
git add src/signals/lp.rs src/jobs/lp.rs config/signals.toml tests/lp_job.rs
git commit -m "feat: exclude LP pools holding a depegged stablecoin"
```

---

### Task 9: Backtest simulation (pure)

**Files:**
- Create: `src/backtest/simulate.rs`
- Create: `src/backtest/mod.rs`
- Modify: `src/lib.rs` (`#[cfg(feature = "backtest")] pub mod backtest;`)
- Modify: `Cargo.toml` (feature)

**Interfaces:**
- Consumes: `RotationThresholds`, `RotationMarket`, `RotationHolding`, `rotation::plan`, `rotation::{pct_change, value_at}`, `types::TimeSeries`.
- Produces:
  - `pub struct ProtocolSeries { pub slug: String, pub tvl: TimeSeries, pub price: TimeSeries }`
  - `pub struct SimInput { pub series: Vec<ProtocolSeries>, pub benchmark: [TimeSeries; 2], pub chain_tvl: TimeSeries, pub start: DateTime<Utc>, pub days: usize }`
  - `pub struct SegmentReport { pub label: &'static str, pub return_pct: f64, pub max_drawdown_pct: f64, pub benchmark_return_pct: f64, pub excess_pct: f64 }`
  - `pub struct Report { pub full: SegmentReport, pub train: SegmentReport, pub holdout: SegmentReport, pub verdict: Verdict, pub excluded: Vec<String>, pub warnings: Vec<String> }`
  - `pub enum Verdict { Pass, Fail }`
  - `pub fn window(days: usize) -> Result<(usize, usize, usize), Error>` → `(warmup, train, holdout)`
  - `pub fn rebalance_cost(turnover: f64) -> f64` → `turnover * 0.003`
  - `pub fn simulate(input: &SimInput, thresholds: &RotationThresholds) -> Report`

- [ ] **Step 1: Write the failing tests**

In `src/backtest/simulate.rs`, synthetic daily series built by helpers:
`fn series(slug: &str, tvl_growth: f64, price_growth: f64, start: DateTime<Utc>, days: usize) -> ProtocolSeries`
(linear daily growth from 100.0) and `fn chain(start: DateTime<Utc>, days: usize, growth: f64) -> TimeSeries`
(linear from 100.0). Every `SimInput` passes `chain_tvl: chain(start, days, 0.2)` unless the test is about risk-off.

```rust
#[test]
fn window_matches_the_spec() {
    assert_eq!(window(425).unwrap(), (30, 300, 95));
    assert_eq!(window(365).unwrap(), (30, 245, 90));
    assert!(window(300).is_err());
}

#[test]
fn a_rising_universe_beats_a_flat_cash_portfolio() {
    // 3 protocols with positive TVL and price growth, benchmark flat.
    // full.return_pct > 0, holdout.excess_pct > 0, verdict == Pass.
}

#[test]
fn a_falling_universe_loses_to_the_benchmark() {
    // negative price growth everywhere; benchmark rising.
    // holdout.excess_pct < 0, verdict == Fail.
}

#[test]
fn rebalancing_cost_is_three_tenths_percent_of_turnover() {
    assert!((rebalance_cost(1.0) - 0.003).abs() < 1e-12);
    assert!((rebalance_cost(0.5) - 0.0015).abs() < 1e-12);
}

#[test]
fn first_rebalance_pays_its_cost_in_the_report() {
    // Flat prices, flat TVL: the only movement is the 0.3% cost of going
    // from all cash to three names. full.return_pct must be -0.3%.
    // (tvl7_pct == 0 fails the candidate filter, so give TVL a small rise.)
}

#[test]
fn max_drawdown_uses_daily_marks() {
    // A shaped series that rises then falls 20% inside the segment:
    // max_drawdown_pct <= -15 (weekly marks would hide part of it).
}

#[test]
fn missing_price_carries_the_last_value() {
    // remove 5 days from the middle of one price series.
    // The simulation must not return NaN or a jump, and must still emit a report.
}

#[test]
fn a_falling_chain_blocks_every_entry() {
    // chain_tvl falling over the window, protocols rising.
    // The strategy stays in cash: full.return_pct == 0 and every segment's
    // max_drawdown_pct == 0.
}
```

`#[test] fn missing_price_carries_the_last_value` covers Review Focus 5: `value_at` returns the last point at or before the day, so a gap simply repeats the prior price.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test --features backtest backtest::`
Expected: FAIL (module missing).

- [ ] **Step 3: Implement the simulation**

Pinned mechanics:
- `src/backtest/mod.rs` declares `mod simulate;`, defines `ProtocolSeries`, `SimInput`, `SegmentReport`, `Report`, `Verdict`, and re-exports `simulate`, `window`, `rebalance_cost`. `simulate.rs` holds only the mechanics below and its tests.
- Rebalance days: `warmup, warmup + 7, warmup + 14, ...` while `< days`, plus a final mark at `days - 1`.
- At each rebalance, for each protocol with finite `tvl`/`price` values at `d`, `d-7`, `d-30`, build a `RotationMarket` with `in_universe: true`, `observed_at = d` and `pct` fields from `pct_change`. Protocols missing any value are skipped **that week** (not excluded from the run).
- `plan(...)` with the current holdings (`entry_price_usd` from the purchase price, `opened_at` = purchase date) and `risk_on = regime_risk_on(&input.chain_tvl, d)`. `regime_risk_on` only looks at points at or before `d`, so there is no lookahead.
- Portfolio: start value `1.0`. Target weight `1.0 / top_n` per entered slug; anything unallocated stays in cash. Exits sell at that day's price. Cost `rebalance_cost(turnover)`, `turnover = 0.5 * Σ|Δweight|` over slugs plus cash, subtracted from cash.
- Daily equity = cash + Σ(units × price), `price` from `value_at` (last known value on gaps).
- `max_drawdown_pct` = worst peak-to-trough within the segment, negative.
- Benchmark = 0.5 BTC + 0.5 ETH units bought at the segment start, marked daily; no costs.
- Segments: `full` = `[warmup, days)`, `train` = `[warmup, warmup + train)`, `holdout` = `[warmup + train, days)`. Each segment normalizes to its own first day.
- `Verdict::Pass` iff `holdout.excess_pct > 0.0 && holdout.max_drawdown_pct >= -10.0`.
- Warnings: `"survivorship bias: only protocols with full history are included"`, and when `days < 425`, `"short window: N days"`.
- `excluded` = slugs dropped by the caller for insufficient history (set by `backtest::run`).

`Cargo.toml` (feature only; the `[[bin]]` entry comes in Task 10):

```toml
[features]
backtest = ["dep:toml"]
```

Also change `RotationThresholds::from_toml`'s gate to `#[cfg(any(feature = "server", feature = "backtest"))]`.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test --features backtest backtest::`
Expected: PASS (8 tests).

- [ ] **Step 5: Commit**

```bash
git add src/backtest src/lib.rs Cargo.toml
git commit -m "feat: add pure rotation backtest simulation"
```

---

### Task 10: Backtest data loading, report, and `defi-backtest`

**Files:**
- Modify: `src/backtest/mod.rs`
- Create: `src/bin/defi-backtest.rs`
- Modify: `Cargo.toml` (bin entry)
- Create: `tests/rotation_backtest.rs`

**Interfaces:**
- Consumes: `universe::rotation`, `llama::sum_chain_tvl`, `Defi::{price_history, chain_tvl}`, `simulate::{SimInput, ProtocolSeries}`.
- Produces: `pub async fn run(defi: &Defi, thresholds: &RotationThresholds, now: DateTime<Utc>) -> Result<Report, Error>`, `impl std::fmt::Display for Report`.

- [ ] **Step 1: Write the failing test**

`tests/rotation_backtest.rs` (feature `backtest`; wiremock only, no DB):

```rust
#![cfg(feature = "backtest")]

#[tokio::test]
async fn run_excludes_short_history_and_reports_the_holdout() {
    // /protocols + /protocol/{parent} + /coins/list: 2 usable groups, 1 under the TVL floor.
    // one usable group has only 100 days of history -> excluded.
    // /chart -> 430 daily points for every gecko id, flat benchmark.
    // /v2/historicalChainTvl -> rising chain TVL for the whole window.
    // run() returns: excluded == ["short"], report.holdout.label == "holdout",
    // report.warnings contains "survivorship", verdict is Pass or Fail (deterministic).
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --features backtest --test rotation_backtest`
Expected: FAIL (module missing / no `run`).

- [ ] **Step 3: Implement data loading and the binary**

`backtest::run`:
1. `let (universe, _skipped) = universe::rotation(defi, thresholds).await?;` — the same selection as the live job, so the backtest can never use a different universe.
2. Each `UniverseEntry.detail` already carries the full TVL history; take
   `llama::sum_chain_tvl(&entry.detail, &thresholds.chains)` as the TVL series. Only prices need fetching.
3. Fetch 425 days: `defi.price_history(&keys, now - 425 days, 425)` and `defi.chain_tvl(None)`.
4. `days` = 425 if the benchmark series spans at least 425 days, else 365 if it spans 365, else `Error::Data`.
5. Exclude protocols whose chain-scoped TVL or price series lacks a point at/before `now - days` or whose values are non-positive there.
6. `simulate(...)`, then attach `excluded` and the short-window warning.

`Report` implements `Display` as a fixed-width text table:

```
window     days=425  warmup=30  train=300  holdout=95
segment    return%   mdd%     bench%   excess%
full       ...
train      ...
holdout    ...
verdict    PASS | FAIL  (holdout excess > 0 and mdd <= 10%)
warnings   ...
excluded   ...
```

`src/bin/defi-backtest.rs` (and this `Cargo.toml` entry):

```toml
[[bin]]
name = "defi-backtest"
path = "src/bin/defi-backtest.rs"
required-features = ["backtest"]
```

```rust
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
```

- [ ] **Step 4: Add `defi-backtest` to the README and run the test and a real report**

Add to the README command list: `defi-backtest` needs no env vars or database, fetches 425 days of
history from DefiLlama, prints the train/holdout table, and its verdict is only informational until
Plan 4's paper-trading gate.

Run: `cargo test --features backtest --test rotation_backtest`
Expected: PASS.
Then the real one (network, ~20 requests):
`cargo run --features backtest --bin defi-backtest`
Expected: a report table. Record the verdict and the holdout numbers in the plan's "Backtest Result" section below.

- [ ] **Step 5: Commit**

```bash
git add src/backtest/mod.rs src/bin/defi-backtest.rs Cargo.toml tests/rotation_backtest.rs README.md \
  docs/superpowers/plans/2026-11-29-defi-advisory-rotation-backtest.md
git commit -m "feat: add defi-backtest report"
```

---

## Self-Review

**Spec coverage (Plan 2):** 유니버스(§6.2) T4, 입력(§6.3) T4/T5, 규칙(§6.4) T1/T2, 백테스트(§6.5) T9/T10,
주간 cron(§12) T6, 체결 기록(§5.2, §7.7 인접) T7, 스테이블 디페그 가드(§7.2) T8, M3(§13) 전체.

**Plan 1 위임 항목:** "스테이블 디페그 가드" T8. 나머지(24h 미기록, 만료 sweep, 한도/override, signals 모드 필터, `Idempotency-Key`)는 Plan 3 소유 그대로다.

**Review Focus → test:** 1 T4 `unresolvable_token_is_skipped_and_recorded` + T5 `protocol_without_price_is_not_a_candidate`, 2 T5 `second_run_in_the_same_week_does_not_duplicate`, 3 T5 `held_protocol_outside_the_universe_still_exits`, 4 T7 `rotation_fill_without_snapshot_is_conflict`, 5 T9 `missing_price_carries_the_last_value`.

## Accepted Limits and Deferrals

- **로테이션 포지션 한도/사이징 미구현.** 신호는 "상위 3개 동일 가중"만 말한다. 한도·`override`·NAV 게이트는 Plan 3.
- **`/v1/brief`의 `rotation`은 `null` 유지.** Plan 3이 채운다.
- **`signals.expires_at`은 `NULL`.** 만료 sweep은 Plan 3.
- **생존편향.** `/protocols`는 오늘 목록이므로 상방 편향이 남는다(자동 그룹핑도 없애지 못한다). 425일
  이력 없는 프로토콜은 제외하고 리포트에 경고한다.
- **토큰 해석 실패는 조용히 넘어가지 않는다.** 부모/자식 어디에도 `gecko_id`가 없고 symbol 매칭도
  실패한 그룹은 `runs.stats.skipped`에 `{slug, reason}`으로 남는다. 첫 실측 run에서 이 목록을 확인한다.
- **부모 상세 응답이 크다.** `/protocol/{slug}`는 수십 MB일 수 있다(Curve ~32 MB). 회전 cron은
  `DEFI_TIMEOUT_SECS=120`으로 돌린다. 주 1회·캐시 5분이므로 감당 가능한 비용이다.
- **RISK_OFF 파킹(carry)은 Plan 2.5.** 자산은 Aave v3 USDC(Ethereum/Base)로 확정됐다. 이 계획이
  끝난 뒤 별도 계획으로 만든다. 파킹 자금은 향후 포트폴리오 한도에서 cash-equivalent로 계산한다.
- **프로토콜 메타데이터 동기화는 주간 잡에서만.** 상장폐지/개명은 다음 run에서 반영된다.

## Backtest Result

2026-11-29 실행(`DEFI_TIMEOUT_SECS=120 cargo run --features backtest --bin defi-backtest`, 425일 창).

```
window     days=425  warmup=30  train=300  holdout=95
segment      return%      mdd%    bench%   excess%
full           -5.56    -46.13    -48.83     43.27
train          -6.62    -46.13    -30.68     24.06
holdout         7.78    -16.68    -26.38     34.16
bench kill  PASS  (after-cost excess > 0)
live gate   FAIL  (holdout mdd <= 10%)
verdict     FAIL  (requires both)
warnings   survivorship bias: only protocols with full history are included
excluded   ssv-network
```

- 벤치마크 kill(§6.5): **PASS** (+34.16%p 초과수익). 라이브 게이트(§11.1): **FAIL** (holdout MDD -16.68%, 한도 -10%). 종합 `verdict`: **FAIL**. 위 표의 수치는 이 구분 이전 실행에서 기록한 그대로이며 바꾸지 않았다(당시 출력은 `verdict` 한 줄).
- holdout 수익률 +7.78%, 벤치마크(BTC/ETH 50/50) -26.38%. 초과수익은 대부분 하락장 회피에서 나온다.
- 제외된 프로토콜: `ssv-network`(제외 사유는 기록하지 않는다. 사유별 기록은 이월).
- 이 결과는 정보용이다. 실자금 게이트는 Plan 4의 페이퍼 트레이딩이다.
- `/chart`는 키 수 × span이 500 포인트를 넘으면 400을 반환한다. `llama::price_chart`가 키를 `500 / span` 개씩 나눠 요청한다(주간 잡 포함).

## Execution Notes

- DB 테스트: `docker compose -f docker-compose.test.yml up -d` 후
  `$env:DATABASE_URL="postgres://postgres:test@localhost:55432/defi_test"`.
- `defi-api`/`defi-cron`은 `--features server`, `defi-admin`은 `--features cli`, `defi-backtest`는 `--features backtest`.
- `cargo clippy --all-targets --all-features -- -D warnings`가 `backtest` feature까지 포함한다.
- 백테스트는 DB를 쓰지 않는다. 네트워크만 쓴다.
- 실자금은 Plan 4의 8주 페이퍼 트레이딩을 통과하기 전까지 `DEFI_MODE=PAPER` 유지.
