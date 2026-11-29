# DeFi tools Rust 포팅 설계

- 날짜: 2026-11-29
- 상태: 승인 대기
- 대상 저장소: `sngwwvvvv/defi` (원본 `gauss314/defi` 포크, MIT)
- 리서치 근거: 2026-11-29 이 머신에서 실제 HTTP 호출로 검증. 문서화된 한도는 공식 문서 URL을 함께 적는다.

---

## 1. 의도와 이유

현재 저장소는 2022년에 멈춘 단일 파이썬 파일(`defi/defi_tools.py`, 606줄)이다. 계산식 일부는 지금도 정확하지만, 데이터 경로는 대부분 죽었다.

- PancakeSwap 정보 API는 **HTTP 530**(origin DNS 삭제). 공식 v3 서브그래프의 USD 필드는 `1.1e51` 스케일로 깨져 있다.
- CoinGecko 키리스는 **~5 req/min**으로 조여졌고 히스토리는 **365일 하드캡**이다. `days='max'`는 401이며, `getGeckoIDs()`의 20페이지 루프가 429로 죽는 원인이다.
- 모든 `requests.get`에 타임아웃·상태코드 확인·재시도가 없다. 429/530 응답이 `KeyError`/`JSONDecodeError`로 터진다.
- 숫자를 퍼센트 문자열(`"75.00%"`)로 반환해 계산에 다시 쓸 수 없다. DataFrame은 인덱스 중복·컬럼명 위치 대입 등 취약한 관용구를 만든다.

목표는 **Rust 크레이트 + CLI**로 포팅해 (1) 타입으로 단위 혼동과 문자열 숫자를 없애고, (2) 요청 계층 하나에 타임아웃·재시도·레이트리밋·캐시를 강제하며, (3) 죽은 벤더가 생겨도 전체가 멈추지 않게 하는 것이다.

---

## 2. 목표 / 비목표 / 안티골

**목표**
- `farmSimulate`를 제외한 모든 기능을 Rust로 이식하고, 각 기능이 실제로 검증된 무료 벤더를 쓰게 한다.
- 오류를 타입으로 구분해 호출자가 재시도·설정 누락·데이터 없음을 구분하게 한다.
- 의존성을 정확한 버전으로 고정하고 툴체인과 lockfile을 저장소에 커밋한다.
- CLI에서 사람이 쓰는 경로와 스크립트가 쓰는 경로(JSON/CSV, 종료 코드)를 모두 제공한다.

**비목표**
- Python 바인딩(PyO3) 없음. 기존 `import defi`는 깨진다.
- `farmSimulate` 이식 없음(사유는 §10).
- matplotlib 3D 서피스 재현 없음. 3D 데이터는 그리드로 반환하고 2D 히트맵 PNG를 선택 제공.
- 자체 인덱서/DB 없음. 벤더 응답을 그때그때 정규화한다.
- 데이터를 저장소나 크레이트에 번들하지 않는다(라이선스, §9).

**안티골** (기술적으로 동작해도 실패로 간주)
- 심볼만으로 토큰을 찾아 조용히 첫 매치를 반환하는 동작. BSC에서 이건 rug vector다.
- 벤더를 바꿨는데 같은 이름의 함수가 다른 스케일의 숫자를 조용히 반환하는 것.
- 429를 재시도 없이, 또는 무한정 재시도하는 것.
- 숫자를 문자열로 반환하는 것.

---

## 3. 리서치 결과 (제약)

### 3.1 확정된 무료 벤더

| 기능 | 1순위 | 무료 한도 | 폴백 | 키 |
|---|---|---|---|---|
| 프로토콜 목록/TVL | DefiLlama `GET /protocols` | 수치 미공개(40연속 200 확인), `Cache-Control: max-age=300` | 없음 | 불필요 |
| 프로토콜 상세+TVL | DefiLlama `GET /protocol/{slug}` | 동일, 히스토리 전체(2017~), 일 단위 | 없음 | 불필요 |
| 체인/전체 TVL | DefiLlama `GET /v2/historicalChainTvl[/{chain}]` | 동일 | 없음 | 불필요 |
| 시세(다중 통화) | CoinGecko `simple/price` | **5 req/min**, 365일 히스토리 (`docs.coingecko.com/docs/keyless-public-api`) | CoinPaprika `tickers` (20k/월, 10 rps) | 불필요 |
| 코인 목록/ID | CoinGecko `coins/list` (21,188개, 1콜) | 5/min | CoinPaprika `coins` (62k, 상위 2,000만 시세) | 불필요 |
| 거래소 마켓 | CoinGecko `coins/{id}/tickers` | 5/min | CoinPaprika `coins/{id}/markets` (spread 없음) | 불필요 |
| 히스토리 ≤365일 | CoinGecko `market_chart?days=365` | 365일 하드캡 | CoinPaprika 1y | 불필요 |
| **히스토리 >365일** | **Alchemy Prices** `POST /prices/v1/{key}/tokens/historical` | 30M CU/월, 15 rps, 366일/요청, 2014~ | 없음(키 필수) | **무료 키 필수** |
| DEX 토큰 벌크 | DexPaprika `networks/bsc/tokens/search` | 키리스 15/min·1페이지 / 무료키 30/min·100k크레딧/30일 (`docs.dexpaprika.com/knowledge-base/rate-limits.md`) | PancakeSwap 큐레이티드 995 + `wallet-api` 가격 | 벌크 페이징은 무료 키 |
| DEX 풀 벌크 | DexPaprika `networks/bsc/pools/search?dex_name=pancakeswap_v2` | v2 19,390풀 ≈ 194페이지 | GeckoTerminal(네트워크당 200풀 한계) | 무료 키 |
| 토큰 단건 | DexPaprika `networks/bsc/tokens/{addr}` | 15/min | DexScreener `tokens/v1/bsc/{addr}` | 불필요 |
| 페어 단건 | **온체인** `factory.getPair` + `pair.getReserves` (BSC 공개 RPC) | publicnode 배치 100콜/258ms, ~1,500콜/15초 후 429 | DexScreener `token-pairs` → quote 필터 | 불필요 |
| IL 시뮬 가격 | DefiLlama `coins.llama.fi/prices/current/bsc:{a},bsc:{b}` | 50키/1콜, `price`+`timestamp`+`confidence` | Pancake `wallet-api/v1/prices/list` | 불필요 |

**Alchemy 키 범위**: 키는 **앱 단위**이며 체인별로 발급하지 않는다. 앱 생성 시 지원 체인을 복수 선택하고, RPC는 `{chain}.g.alchemy.com/v2/{key}`처럼 호스트만 체인별로 다르다. Prices API는 단일 호스트 `api.g.alchemy.com/prices/v1/{key}`이고 `symbol` 기반 요청에는 `network` 파라미터가 없으므로 **키 하나로 Ethereum/Base 등을 모두 커버**한다. 주소 기반 조회만 `network`가 필요하며 요청당 최대 3개 네트워크·25개 주소다. 무료 플랜은 앱 5개. (https://www.alchemy.com/docs/create-an-api-key, https://www.alchemy.com/docs/reference/pricing-plans)

### 3.2 사용하지 않는 것으로 확정

- `api.pancakeswap.info` / `api.pancakeswap.com`: 530 / 502.
- The Graph: 호스티드 서비스 종료, 게이트웨이는 키 필수(무료 100k 쿼리/월). PancakeSwap v2 BSC 서브그래프는 프록시에서 404. v3 BSC USD 필드는 사용 불가.
- Dune(무료 플랜 API 없음), Covalent/GoldRush(14일 트라이얼), Moralis(무료 플랜 없음), Bitquery(7일 트라이얼), BscScan/Etherscan V2(chain 56 유료), CoinCap(키 필수, 500크레딧/월), Messari(도메인 사망), CryptoCompare(무료 종료), CoinCodex(CC BY-NC, 상업 불가), Coinranking(키리스 1y·가격만).
- CoinMarketCap 키리스: 동작하지만 12개월 캡이고 symbol 기반이라 ID 매핑이 필요. **1차 구현에서 제외**, 폴백 후보로만 기록.

### 3.3 데이터 품질 제약 (설계에 직접 반영)

1. 같은 토큰·같은 분의 가격이 벤더마다 ~0.4% 다르다(GeckoTerminal 1.5397 / Pancake wallet-api 1.5416 / DexPaprika 1.5430 / 온체인 1.5462). **한 계산 안에서 벤더를 섞지 않는다.**
2. `base_volume`/`quote_volume`은 무료 비-서브그래프 벤더가 제공하지 않는다. `volume_usd`만 있고, 이를 가격으로 나눈 값은 근사치다.
3. `liquidity_BNB`는 어디에도 없다. `liquidity_usd / bnb_usd`로 유도한다.
4. `price_BNB`도 없다. `price_usd / bnb_usd`로 유도한다.
5. 스팸 토큰 필터는 DexPaprika의 `no_index`/`status` 힌트 정도다. "전부"는 스팸을 포함한다.
6. 유동성이 없는 토큰은 가격이 없다. 원본의 "낡은 가격 문자열 반환"에 해당하는 동작은 두지 않고 `NotFound`/`None`으로 반환한다.
7. DefiLlama `/protocols`는 9.7MB, 일부 `/protocol/{slug}`는 73MB다. 페이지네이션 파라미터를 무시한다.
8. DefiLlama `/charts`와 `/v2/historicalChainTvl`은 값이 약 2배 다르다(131.9B vs 67.3B). 전자는 이중계상 포함 레거시이며 무료 OpenAPI 스펙에 없다.

---

## 4. 접근법과 선택

| 접근법 | 내용 | 장점 | 단점 |
|---|---|---|---|
| A. 얇은 직결 포트 | 벤더별 모듈에 1순위를 하드코딩 | 코드 최소, 가장 빠름 | 재시도·한도·캐시가 모듈마다 복붙, 벤더 사망 시 호출부 수정 |
| **B. 공통 계층 + 제한적 추상화 (선택)** | 단일 `HttpClient`(타임아웃/재시도/레이트리밋/캐시) + 실제 대체가 필요한 두 곳만 trait | 실패 모드를 한 곳에서 제거, 코드 +30% | 추상화가 조금 늘어남 |
| C. 전면 trait 추상화 | 모든 벤더를 trait + 런타임 선택 + 플러그인 | 최대 유연성 | 코드 2배, 지금 필요 없는 유연성 |

**선택: B.** 포팅의 실패 원인이 "벤더 의존 + 에러 처리 부재"였으므로, 공통 계층 하나로 그 두 가지를 강제하는 것이 가장 적은 코드로 문제를 없앤다. trait은 **장기 히스토리**와 **DEX 조회**에만 둔다(둘 다 실제로 대체 경로가 검증됨).

### 사용자 결정
- 산출물: **Rust 크레이트 + CLI** (Python 바인딩 없음).
- 365일 초과 히스토리: **Alchemy 무료 키 필수**. 키가 없으면 명확한 설정 오류를 반환하고 가입 URL을 안내한다.

### 필자의 결정 (수정 가능)
- 저장소 최상위에 Rust 크레이트를 두고, 파이썬 구현은 `legacy/python/`으로 `git mv`(히스토리 보존). README는 Rust 기준으로 재작성.
- 숫자는 절대 문자열로 반환하지 않는다. 포맷은 CLI 책임.
- 온체인 페어 조회는 `alloy` 없이 JSON-RPC + selector 직접 인코딩. 의존성 트리를 줄이기 위함.
- DataFrame 없음. `TimeSeries` + typed struct.
- 플롯은 `plot` 피처(기본 off), 2D PNG만. 3D는 CSV 그리드.
- CLI 기본 출력 JSON, 시계열은 `--format csv`.

---

## 5. 아키텍처

```
Cargo.toml                 # crate + [[bin]] defi, exact pins
rust-toolchain.toml        # 1.100.1, rustfmt+clippy
Cargo.lock                 # 커밋
src/
  lib.rs
  error.rs                 # Error enum (thiserror), Result<T>
  config.rs                # Config, Keys, env 로딩
  http.rs                  # HttpClient: timeout, UA, retry, rate limit, cache
  cache.rs                 # 인메모리 + 디스크 TTL 캐시
  ratelimit.rs             # 프로바이더별 rolling-window limiter
  types.rs                 # Address, Pct, Ratio, TimeSeries, Chain, TokenRef
  math.rs                  # impermanent_loss, compare, iloss_surface
  api.rs                   # Defi: 고수준 파사드(원본 함수 1:1 대응)
  providers/
    mod.rs
    llama.rs               # protocols, protocol, chain_tvl, legacy_charts, prices
    coingecko.rs           # price, coin_ids, coin_markets, markets, history
    coinpaprika.rs         # price, coins, markets, history (폴백)
    alchemy.rs             # long history (키 필수)
    dexpaprika.rs           # tokens, pools, token, pool
    dexscreener.rs         # token pairs (폴백)
    pancakeswap.rs         # 큐레이티드 토큰 목록 + wallet-api 가격
    bsc_rpc.rs             # getPair, getReserves, batch
  plot.rs                  # feature = "plot"
src/bin/defi.rs            # clap CLI
tests/
  math.rs
  serde_fixtures.rs
  http_retry.rs            # wiremock
  symbol_resolution.rs
  cache.rs
tests/fixtures/            # 2KB 이하 응답 형태 샘플
docs/superpowers/specs/
```

### 5.1 계층 규칙
- 벤더 모듈은 **HTTP를 직접 호출하지 않는다**. `HttpClient`만 쓴다.
- 벤더 모듈은 원본 응답 구조체(serde)만 안다. 공개 타입(`types.rs`)으로 변환하는 것은 벤더 모듈 책임이다.
- `api.rs`만 공개 파사드다. 벤더 모듈은 `pub(crate)`.
- `math.rs`는 네트워크를 모른다. 순수 함수만 둔다.

---

## 6. 원본 → Rust 매핑

| 원본 (Python) | Rust 공개 API | 벤더 | 비고 |
|---|---|---|---|
| `iloss(price_ratio, numerical)` | `math::impermanent_loss(Ratio) -> Pct` | 없음 | `numerical` 파라미터 삭제(호출자가 포맷) |
| `compare(days, ...)` | `math::compare(&CompareInput) -> CompareResult` | 없음 | 반환은 `Pct` 필드 + `Strategy` enum |
| `getProtocols()` | `Defi::protocols() -> Vec<Protocol>` | DefiLlama | name 인덱스 DataFrame 대신 정렬 옵션 |
| `getProtocol(name)` | `Defi::protocol(slug) -> ProtocolDetail` | DefiLlama | `tvl: TimeSeries`, `meta: ProtocolMeta` |
| `getChart()` | `Defi::chain_tvl(None) -> TimeSeries` | DefiLlama v2 | **기본값 변경**, `legacy_charts()` 별도 제공 |
| `geckoPrice(tokens, quote)` | `Defi::price(&[CoinId], &[Currency]) -> Vec<Quote>` | CoinGecko → CoinPaprika | 벤더 혼용 금지 |
| `geckoList(page, per_page)` | `Defi::coin_markets(page, per_page) -> Vec<CoinMarket>` | CoinGecko → CoinPaprika | |
| `getGeckoIDs()` | `Defi::coin_ids() -> Vec<CoinId>` | CoinGecko `/coins/list` | **1콜로 축소** |
| `geckoMarkets(ticker)` | `Defi::exchange_markets(&CoinId) -> Vec<MarketRow>` | CoinGecko → CoinPaprika | `spread: Option<f64>` |
| `geckoHistorical(ticker, vs, days)` | `Defi::history(&HistoryRequest) -> TimeSeries` | ≤365: CoinGecko / Long: Alchemy | Long은 `ALCHEMY_API_KEY` 필요 |
| `pcsSummary()` + `pcsTokens()` | `Defi::dex_tokens(&DexFilter) -> Vec<DexToken>` | DexPaprika → Pancake curated | `summary`는 중복이라 하나로 통합 |
| `pcsPairs()` | `Defi::dex_pools(&PoolFilter) -> Vec<DexPool>` | DexPaprika → GeckoTerminal | `base_volume`은 근사 또는 생략 |
| `pcsTokenInfo(sym_or_addr)` | `Defi::resolve_token(&TokenQuery) -> TokenRef` + `Defi::dex_token(&Address)` | Pancake curated → DexPaprika → DexScreener | 심볼 중복은 에러 |
| `pcsPairInfo(base, quote)` | `Defi::dex_pair(&Address, &Address) -> DexPair` | 온체인 V2 → DexScreener | V3/stable은 명시적 미지원 에러 |
| `iloss_simulate(...)` | `math::iloss_surface(&SurfaceInput) -> Surface` | DefiLlama prices | 90k행 → 해석적 그리드 |
| `toFloatPartial(df)` | 삭제 | | serde가 대체 |
| `farmSimulate(...)` | **제외** | | §10 |

### 6.1 심볼 해석 규칙 (보안)
1. `0x` + 40 hex → 주소로 취급, 검증 후 사용.
2. 아니면 **PancakeSwap 큐레이티드 목록(995개)** 에서만 해석.
   - 정확히 1개 → 사용.
   - 0개 → `Error::NotFound`.
   - 2개 이상 → `Error::AmbiguousSymbol { symbol, candidates }`. 절대 추측하지 않는다.
3. `BNB` → `WBNB` 별칭 유지.
4. `dex_pair`는 심볼 매칭을 하지 않는다. 주소 두 개로 `factory.getPair`를 호출한다(순서 무관).

---

## 7. 타입 설계

```rust
/// 검증된 EVM 주소. 대소문자 무시 파싱, 표시는 소문자 0x.
pub struct Address([u8; 20]);

/// 0.5 = 50%. 생성자에서 유한값 검증.
pub struct Ratio(f64);
/// 150.0 = 150%. Display는 "150.00%".
pub struct Pct(f64);

pub struct Point { pub ts: DateTime<Utc>, pub value: f64 }
pub struct TimeSeries(Vec<Point>);   // normalize_to_first(), first/last, len

pub struct Chain(String);            // Chain::BSC, Chain::ETH 상수 제공
pub struct CoinId(String);           // CoinGecko id ("bitcoin")
pub struct Currency(String);         // "usd", "eur"

pub struct TokenRef { pub chain: Chain, pub address: Address, pub symbol: String, pub name: String }
```

- 통화 금액은 `f64` + `_usd`/`_bnb` 필드명 규칙. `Pct`/`Ratio`만 newtype으로 강제한다(단위 혼동이 실제 버그였던 곳).
- 문자열 숫자 금지. `DexToken.price_usd: Option<f64>`.
- 공개 struct는 `#[non_exhaustive]`로 두어 벤더 필드 추가가 breaking change가 되지 않게 한다.
- 열거형으로 표현 가능한 것은 문자열로 두지 않는다: `Strategy { BuyHold, Stake, Farm }`, `HistoryProvider { Auto, CoinGecko, Alchemy }`, `PoolKind { V2, V3, Stable }`.

---

## 8. HTTP 계층

### 8.1 타임아웃·재시도
- 기본 connect 10s, total 30s. `Config::http`로 변경 가능.
- 재시도 대상: 네트워크 오류, 408, 429, 500, 502, 503, 504. 최대 3회, 지수 백오프 500ms→1s→2s, ±20% 지터.
- `Retry-After` 헤더와 DexPaprika 429 본문의 `retry_after`를 우선한다.
- 총 대기 상한 30s. 초과 시 `Error::RateLimited { provider, retry_after }`.
- 4xx(429 제외)는 재시도하지 않는다.

### 8.2 200-with-error 처리
이 프로바이더들은 HTTP 200에 오류 본문을 준다. 반드시 타입 오류로 변환한다.
- The Graph: `{"errors":[...]}`
- CoinMarketCap: `{"status":{"error_code":...}}`
- DexPaprika 429: `{"error":..., "retry_after": 49}`
- DefiLlama 잘못된 slug: HTTP 400 + `{"error": ...}`

### 8.3 레이트리밋
프로바이더별 rolling-window limiter를 `HttpClient`가 요청 전에 통과시킨다. 기본값:

| provider | 기본 한도 | 근거 |
|---|---|---|
| coingecko | 5/min | 키리스 문서 |
| coinpaprika | 600/min (10/s) | 문서 |
| dexpaprika | 키 없으면 15/min, 키 있으면 30/min | 문서 |
| geckoterminal | 10/min | 문서 |
| llama | 300/min (보수적) | 미공개 |
| dexscreener | 120/min (보수적) | 미공개 |
| binance.vision | 6000 weight/min | 문서 |
| bsc_rpc | 배치 100, 초당 5배치 | 실측 |

`--rate-limit provider=N` 으로 덮어쓸 수 있게 한다. 한도는 하드코딩된 상수가 아니라 `Config`에 둔다.

### 8.4 캐시
- 키: `provider + path + 정규화된 쿼리`.
- 저장: 원본 바이트 + `fetched_at`. 재파싱이 싸고 벤더 스키마 변경에 강하다.
- TTL: 시세 60s, 마켓 5분, 코인목록/ID 24h, 히스토리 24h(UTC 00:35 이후 무효화), TVL 5분, DEX 벌크 10분.
- 인메모리: 최대 256 엔트리, 초과 시 가장 오래된 것부터 제거.
- 디스크: `--cache-dir`(기본 `%LOCALAPPDATA%\defi\cache`, XDG는 `$XDG_CACHE_HOME/defi`, 그 외 `~/.cache/defi`). `{fetched_at, body}` JSON, tempfile+rename 원자적 쓰기.
- `--no-cache`, `--refresh` 제공.
- **디스크 캐시가 기본인 이유**: DexPaprika 무료 키는 30일 100k 크레딧이고 v2 전체 스냅샷 1회가 ~194크레딧이다. 캐시 없이는 일 1회 스냅샷도 한도에 근접한다.

### 8.5 메모리
`/protocols` 9.7MB, `/protocol/curve-dex` 73MB. `bytes()` + `serde_json::from_slice`로 한 번만 버퍼링한다(최악 ~200MB 피크). 
`shortcut: 73MB 응답을 통째로 버퍼링한다, 스트리밍 파서가 필요해지면 reqwest stream + Deserializer로 교체`

---

## 9. 오류 모델

```rust
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("{provider}: HTTP {status} for {url}")]
    Http { provider: &'static str, status: u16, url: String, body: String },

    #[error("{provider}: rate limited{}", ...)]
    RateLimited { provider: &'static str, retry_after: Option<Duration> },

    #[error("{provider}: {message}")]
    Api { provider: &'static str, message: String },

    #[error("{provider}: invalid response: {source}")]
    Decode { provider: &'static str, source: serde_json::Error, snippet: String },

    #[error("not found: {kind} {query}")]
    NotFound { kind: &'static str, query: String },

    #[error("ambiguous symbol {symbol}: {candidates:?}")]
    AmbiguousSymbol { symbol: String, candidates: Vec<TokenRef> },

    #[error("{provider} requires an API key; set {env_var} (get one: {signup_url})")]
    MissingApiKey { provider: &'static str, env_var: &'static str, signup_url: &'static str },

    #[error("unsupported pool kind {kind:?} for pair lookup")]
    UnsupportedPool { kind: PoolKind },

    #[error("configuration: {0}")]
    Config(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}
```

- 라이브러리 코드에 `unwrap()`/`expect()` 없음. 테스트와 `main`의 최종 처리만 예외.
- `Decode`는 응답 앞 200바이트를 `snippet`으로 담아 벤더 스키마 변경을 즉시 진단하게 한다.
- CLI 종료 코드: 0 성공, 1 런타임 오류, 2 사용법 오류, 3 API 키 누락, 4 재시도 후 레이트리밋.

---

## 10. 제외: `farmSimulate`

이식하지 않는다. 근거:
- `rewards = cumsum(apr/365)`가 첫날부터 보상을 더한다(오프셋).
- 통계(CAGR/변동성/샤프)를 `ratio`/`iloss`/`rewards` 보조 컬럼까지 포함해 계산한 뒤 일부만 골라 그린다.
- `ax_upleft.plot(farm.iloss.abs())`로 IL 부호를 없앤다.
- `sigmas`/`cagrs`가 보상 컬럼 때문에 왜곡되고, 샤프가 0에 가까운 분모로 폭발할 수 있다.

같은 목적이 필요해지면 별도 설계로 새로 만든다(정확한 일별 복리, 보조 컬럼 제외, 명시적 벤치마크). 이번 범위에 넣지 않는다.

`compare()`는 유지한다. IL을 산술평균에 곱하는 형태는 LP 가치 변화와 대수적으로 일치하며, 보상은 "일 단순이자" 모델로 문서화한다. 원본의 두 함수가 서로 다른 복리 모델을 쓴 것이 혼란의 원인이었고, 한쪽을 제거하면 남은 쪽의 의미가 명확해진다.

---

## 11. CLI

```
defi iloss --ratio 0.8
defi compare --days 20 --var-a 0 --var-b 150 \
             --rw-a 0.01 --rw-b 0.05 --rw-ab 0.2 --fees-ab 0.01

defi protocols [--chain Ethereum] [--sort tvl] [--top 50]
defi protocol <slug> [--legacy-charts]
defi chain-tvl [--chain Ethereum] [--legacy-charts]

defi price <id,id> --vs usd,eur [--provider coingecko|coinpaprika]
defi coin-markets [--page 1] [--per-page 250]
defi coin-ids
defi markets <coin-id>
defi history <coin-id> --days 365 [--provider auto|coingecko|alchemy]

defi dex-tokens [--dex pancakeswap_v2] [--limit 100] [--all]
defi dex-pools  [--dex pancakeswap_v2] [--limit 100] [--all]
defi dex-token  <address-or-symbol>
defi dex-pair   <base> <quote>

defi iloss-surface --base <addr> --quote <addr> --value 1000 \
                   --base-pct 50 --quote-pct -25 [--grid out.csv] [--png surface.png]
```

공통: `--format json|csv`, `--no-cache`, `--refresh`, `--timeout 30`, `--verbose`, `--rate-limit <provider=N>`.
- 기본 출력 JSON. `csv`는 시계열/목록에만 허용.
- `--all`은 커서 페이징 전체 수집(DexPaprika 키 필요, 없으면 `MissingApiKey`).
- `dex-tokens`/`dex-pools` 기본은 1페이지만(키리스 동작).

---

## 12. 의존성 고정

| crate | 고정 버전 | 용도 |
|---|---|---|
| tokio | `=1.54.1` | async 런타임, time |
| reqwest | `=0.13.5` | HTTP, rustls-tls, gzip |
| serde | `=1.0.229` | 직렬화 |
| serde_json | `=1.0.154` | JSON |
| thiserror | `=2.0.21` | 오류 |
| chrono | `=0.4.45` | 시각 |
| clap | `=4.6.10` | CLI (derive) |
| tracing | `=0.1.44` | 로그 |
| tracing-subscriber | `=0.3.23` | CLI 로그 |
| plotters | `=0.3.7` | feature `plot` |
| wiremock | `=0.6.5` | dev: HTTP 테스트 |
| tempfile | `=3.27.0` | dev: 캐시 테스트 |

- `rust-toolchain.toml`: `channel = "1.100.1"`, `components = ["rustfmt","clippy"]`.
- `Cargo.lock` 커밋. `Cargo.toml`의 `rust-version = "1.100"`.
- `[profile.release] lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`.
- 정확한 `=` 고정은 라이브러리 소비자의 semver 중복 제거를 막는 트레이드오프다. 이 저장소의 주 용도가 CLI이므로 재현성을 택한다. README에 명시.
- `tokio-util`/`bytes`/`futures`는 1차 구현에서 **넣지 않는다**. 스트리밍이 필요해질 때 추가.
- CI는 이번 범위 아님. `cargo fmt --check`, `cargo clippy -D warnings`, `cargo test`를 README에 적는다.

---

## 13. 테스트

**단위 (네트워크 없음)**
- `impermanent_loss`: `Ratio(0.8)` → -0.62%, `Ratio(1.0)` → 0%, 대칭성 `IL(r) == IL(1/r)`, 항상 ≤ 0.
- `compare`: README 예시 → buy_hold 75.00%, stake 75.60%, farm 71.96%, Best=Stake.
- `Pct`/`Ratio` Display, `Address` 파싱(대소문자, 길이 오류), `TimeSeries::normalize_to_first`.

**serde 픽스처 (2KB 이하, 형태만)**
- llama: `/protocols` 1행, `/protocol/{slug}` tvl 3점, `/charts`(date 문자열), `/v2/historicalChainTvl`(date 숫자)
- coingecko: `simple/price`, `coins/markets` 1행, `coins/{id}/tickers` 1행, `market_chart` 3점, `coins/list` 2행
- alchemy: historical 3점
- dexpaprika: tokens/search 1행 + `next_cursor`, pools/search 1행
- dexscreener: tokens/v1 1쌍
- pancakeswap: `wallet-api` 가격 2키
- 데이터셋을 번들하지 않는다. 응답 **형태**만 담은 소량 샘플이며 README에 출처를 적는다.

**HTTP 동작 (wiremock)**
- 429 + `Retry-After` → 대기 후 재시도 성공.
- 429 3회 → `RateLimited`.
- 200 + `{"errors":[...]}` → `Api`.
- 잘린 JSON → `Decode` + snippet.
- 타임아웃 → 재시도 후 `Http`.
- 404 → `NotFound`(재시도 없음).
- 심볼 중복 → `AmbiguousSymbol`에 후보 주소 포함.
- 캐시 TTL 만료/`--refresh`/디스크 왕복.
- 레이트리미터: paused time에서 N회 호출이 예상 시간만큼 걸리는지.

**라이브 (`#[ignore]`, 수동)**
- 각 벤더 1콜 스모크. 무료 한도 때문에 기본 테스트에서 제외.

---

## 14. 라이선스·약관

- 코드: MIT 유지(원본 저작자 표기 보존).
- **데이터는 저장소/크레이트에 포함하지 않는다.** DefiLlama 약관은 개인·비상업 라이선스이며 재배포와 상업적 이용을 제한한다(https://defillama.com/terms, 2025-06-24). 런타임에 호출해 호출자에게 돌려주는 것은 무료 API의 정상 소비 패턴이다.
- README에 명시: "데이터는 각 벤더 약관을 따릅니다. DefiLlama 데이터는 개인/비상업 용도입니다. 상업적 사용은 벤더와 별도 계약하세요."
- CoinGecko는 출처 표기 필요. CoinPaprika는 "Powered by CoinPaprika" 필요. CLI `--verbose`와 README에 표기.
- DexPaprika/DexScreener/GeckoTerminal은 API 전용 약관이 없거나 "beta"다. **미해결 위험**으로 기록하고, 상업 배포 전 확인이 필요하다.

---

## 15. 위험과 완화

| 위험 | 완화 |
|---|---|
| 무료 벤더가 예고 없이 죽음 | 공통 계층 + 폴백 2곳, 벤더별 모듈 격리, 라이브 스모크 테스트 |
| DexPaprika 키 없이는 "전체" 불가 | 기본은 1페이지/큐레이티드 995로 동작, `--all`은 키 요구 |
| Alchemy 키 필수(사용자 결정) | `MissingApiKey`에 env 이름과 가입 URL 포함, ≤365일은 키 없이 동작 |
| 공개 RPC 배치 제한/불안정 | RPC URL 목록 설정, 실패 시 DexScreener 폴백, V2만 보장 |
| 벤더 간 가격 불일치 | 한 계산에 한 벤더만 사용, `confidence`/`timestamp` 노출 |
| 미공개 레이트리밋 | 보수적 기본값 + 429 처리 + `--rate-limit` |
| V3/stale 풀 | 명시적 `UnsupportedPool` 에러, 조용한 오답 금지 |
| ToS 불명확(DEX 벤더) | 문서화 + 상업 사용 시 확인 요구 |

---

## 16. 빌더에게 남기는 것

- 커서 페이징 루프의 구체 형태(DexPaprika `next_cursor` 소진 방식).
- rolling-window limiter와 캐시의 내부 자료구조 선택.
- `compare()`의 필드 순서와 `CompareInput` 빌더 여부.
- CLI 하위 명령의 플래그 세부 이름.
- 픽스처를 어떤 응답에서 얼마나 잘라 담을지.
- `iloss_surface` 그리드 해상도 기본값(원본 300×300 = 90,000점은 과함; 100×100 제안).
