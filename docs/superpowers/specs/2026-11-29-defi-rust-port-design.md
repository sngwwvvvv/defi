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
- **V3/stable 풀 페어 조회 없음.** V2만 정확히 계산하고, V3는 tick 순회가 필요해 별도 프로젝트다.
- **자동 벤더 폴백 없음.** 요청 단위로 벤더를 고르고, 한 응답에 두 벤더를 섞지 않는다.

**안티골** (기술적으로 동작해도 실패로 간주)
- 심볼만으로 토큰을 찾아 조용히 첫 매치를 반환하는 동작. BSC에서 이건 rug vector다.
- 벤더를 바꿨는데 같은 이름의 함수가 다른 스케일의 숫자를 조용히 반환하는 것.
- 429를 재시도 없이, 또는 무한정 재시도하는 것.
- 숫자를 문자열로 반환하는 것.

---

## 3. 리서치 결과 (제약)

### 3.1 확정된 무료 벤더

| 기능 | v1 구현 벤더 | 무료 한도 | 미구현 대체 후보 | 키 |
|---|---|---|---|---|
| 프로토콜 목록/TVL | DefiLlama `GET /protocols` | 수치 미공개(40연속 200 확인), `Cache-Control: max-age=300` | 없음 | 불필요 |
| 프로토콜 상세+TVL | DefiLlama `GET /protocol/{slug}` | 동일, 히스토리 전체(2017~), 일 단위 | 없음 | 불필요 |
| 체인/전체 TVL | DefiLlama `GET /v2/historicalChainTvl[/{chain}]` | 동일 | 없음 | 불필요 |
| 시세(다중 통화) | CoinGecko `simple/price` | **5 req/min**, 365일 히스토리 (`docs.coingecko.com/docs/keyless-public-api`) | CoinPaprika `tickers`, CMC 키리스 | 불필요 |
| 코인 목록/ID/플랫폼 | CoinGecko `coins/list?include_platform=true` (3.85MB, 21,188개, 1콜) | 5/min | CoinPaprika `coins` | 불필요 |
| 거래소 마켓 | CoinGecko `coins/{id}/tickers` | 5/min | CoinPaprika `coins/{id}/markets` | 불필요 |
| 히스토리 ≤365일 | CoinGecko `market_chart?days=365` | 365일 하드캡 | CoinPaprika 1y | 불필요 |
| **히스토리 >365일** | **Alchemy Prices** `POST /prices/v1/{key}/tokens/historical` | 30M CU/월, 15 rps, 366일/요청, 2014~ | Binance vision klines(가격만) | **무료 키 필수** |
| DEX 토큰 벌크 | DexPaprika `networks/bsc/tokens/search` | 키리스 15/min·1페이지 / 무료키 30/min·100k크레딧/30일 (`docs.dexpaprika.com/knowledge-base/rate-limits.md`) | Pancake 큐레이티드/GeckoTerminal | 벌크 페이징은 무료 키 |
| DEX 풀 벌크 | DexPaprika `networks/bsc/pools/search?dex_name=pancakeswap_v2` | v2 19,390풀 ≈ 194페이지 | GeckoTerminal(네트워크당 200풀 한계) | 무료 키 |
| 토큰 단건 | DexPaprika `networks/bsc/tokens/{addr}` | 15/min | DexScreener `tokens/v1/bsc/{addr}` | 불필요 |
| 토큰 심볼 해석 | PancakeSwap 큐레이티드 `pancakeswap-extended.json` (995개) | 키리스, 정적 파일 | 없음 | 불필요 |
| 토큰 USD/BNB 가격 | DefiLlama `coins.llama.fi/prices/current` | 50키/1콜, `price`+`timestamp`+`confidence` | Pancake `wallet-api/v1/prices/list`(GET 200 확인) | 불필요 |
| 페어 단건 (V2) | **온체인** `factory.getPair` + `pair.getReserves` (BSC 공개 RPC) | publicnode 배치 100콜/258ms, ~1,500콜/15초 후 429 | 없음 | 불필요 |

**Alchemy 키 범위**: 키는 **앱 단위**이며 체인별로 발급하지 않는다. 앱 생성 시 지원 체인을 복수 선택하고, RPC는 `{chain}.g.alchemy.com/v2/{key}`처럼 호스트만 체인별로 다르다. Prices API는 단일 호스트 `api.g.alchemy.com/prices/v1/{key}`이고 `symbol` 기반 요청에는 `network` 파라미터가 없으므로 **키 하나로 Ethereum/Base 등을 모두 커버**한다. 주소 기반 조회만 `network`가 필요하며 요청당 최대 3개 네트워크·25개 주소다. 무료 플랜은 앱 5개. (https://www.alchemy.com/docs/create-an-api-key, https://www.alchemy.com/docs/reference/pricing-plans)

### 3.2 사용하지 않는 것으로 확정

- `api.pancakeswap.info` / `api.pancakeswap.com`: 530 / 502.
- The Graph: 호스티드 서비스 종료, 게이트웨이는 키 필수(무료 100k 쿼리/월). PancakeSwap v2 BSC 서브그래프는 프록시에서 404. v3 BSC USD 필드는 사용 불가.
- Dune(무료 플랜 API 없음), Covalent/GoldRush(14일 트라이얼), Moralis(무료 플랜 없음), Bitquery(7일 트라이얼), BscScan/Etherscan V2(chain 56 유료), CoinCap(키 필수, 500크레딧/월), Messari(도메인 사망), CryptoCompare(무료 종료), CoinCodex(CC BY-NC, 상업 불가), Coinranking(키리스 1y·가격만).
- CoinMarketCap 키리스: 동작하지만 12개월 캡이고 symbol 기반이라 ID 매핑이 필요. **1차 구현에서 제외**, 폴백 후보로만 기록.

**v1 벤더 범위 확정**: 구현은 위 표의 6개(DefiLlama, CoinGecko, Alchemy, DexPaprika, PancakeSwap 큐레이티드 목록, BSC 공개 RPC)로 고정한다. 자동 폴백은 두지 않는다. CoinPaprika/CoinMarketCap/Binance/DexScreener/GeckoTerminal은 README에 "미구현 대체 후보"로만 남긴다. 이유: 폴백마다 id 체계(`btc-bitcoin` vs `bitcoin`)와 매핑 캐시가 필요해지고, "한 계산 한 벤더" 안티골을 지킬 수 없다.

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
| **B. 공통 계층 + 제한적 추상화 (선택)** | 단일 `HttpClient`(타임아웃/재시도/레이트리밋/캐시) + 실제 대체가 필요한 한 곳만 trait | 실패 모드를 한 곳에서 제거, 코드 +30% | 추상화가 조금 늘어남 |
| C. 전면 trait 추상화 | 모든 벤더를 trait + 런타임 선택 + 플러그인 | 최대 유연성 | 코드 2배, 지금 필요 없는 유연성 |

**선택: B.** 포팅의 실패 원인이 "벤더 의존 + 에러 처리 부재"였으므로, 공통 계층 하나로 그 두 가지를 강제하는 것이 가장 적은 코드로 문제를 없앤다. trait은 **장기 히스토리 한 곳에만** 둔다(같은 요청을 두 벤더가 수행할 수 있는 유일한 지점). DEX 조회는 벤더별 함수가 서로 대체 관계가 아니므로 trait 없이 구체 모듈로 둔다.

### 사용자 결정
- 산출물: **Rust 크레이트 + CLI** (Python 바인딩 없음).
- 365일 초과 히스토리: **Alchemy 무료 키 필수**. 키가 없으면 명확한 설정 오류를 반환하고 가입 URL을 안내한다.
- v1 벤더 범위: **6개로 축소**. 폴백 벤더는 구현하지 않고 문서화만.
- V3/stable 풀: **이번 범위 제외**. V2만 정확히 지원하고, V3 정식 구현(tick 순회)은 별도 프로젝트로 기록.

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
    coingecko.rs           # price, coin_ids, coin_markets, markets, history(≤365d)
    alchemy.rs             # long history (키 필수)
    dexpaprika.rs          # tokens, pools, token, pool
    pancakeswap.rs         # 큐레이티드 토큰 목록(심볼 해석)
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
| `geckoPrice(tokens, quote)` | `Defi::price(&[CoinId], &[Currency]) -> Vec<Quote>` | CoinGecko | 단일 벤더, 응답에 `provider` 표기 |
| `geckoList(page, per_page)` | `Defi::coin_markets(page, per_page) -> Vec<CoinMarket>` | CoinGecko | |
| `getGeckoIDs()` | `Defi::coin_ids() -> Vec<CoinId>` | CoinGecko `/coins/list?include_platform=true` | **1콜로 축소**, 심볼·플랫폼 맵도 여기서 파생 |
| `geckoMarkets(ticker)` | `Defi::exchange_markets(&CoinId) -> Vec<MarketRow>` | CoinGecko | `spread: Option<f64>` |
| `geckoHistorical(ticker, vs, days)` | `Defi::history(&HistoryRequest) -> TimeSeries` | ≤365: CoinGecko / Long: Alchemy | Long은 `ALCHEMY_API_KEY` 필요, §6.2 규칙 |
| `pcsSummary()` + `pcsTokens()` | `Defi::dex_tokens(&DexFilter) -> Vec<DexToken>` | DexPaprika | `summary`는 중복이라 하나로 통합 |
| `pcsPairs()` | `Defi::dex_pools(&PoolFilter) -> Vec<DexPool>` | DexPaprika | `base_volume`은 근사 또는 생략 |
| `pcsTokenInfo(sym_or_addr)` | `Defi::resolve_token(&TokenQuery) -> TokenRef` + `Defi::dex_token(&Address)` | 심볼: Pancake 큐레이티드 / 주소: DexPaprika | 심볼 중복은 에러 |
| `pcsPairInfo(base, quote)` | `Defi::dex_pair(&Address, &Address) -> DexPair` | 온체인 V2 전용 | V3/stable은 `UnsupportedPool { kind, pool_address }` |
| `iloss_simulate(...)` | `math::iloss_surface(&SurfaceInput) -> Surface` | DefiLlama prices | 90k행 → 100×100 그리드, §7.1 |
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

큐레이티드 목록은 `tokens.pancakeswap.finance/pancakeswap-extended.json`(995개, 키리스 정적 파일)이며 코인 목록 TTL(24h)로 캐시한다. USD/BNB 가격은 이 목록에 없으므로 DefiLlama `/prices/current`로 50개씩 조회한다.

### 6.2 장기 히스토리(Alchemy) 해석 규칙

`POST /prices/v1/{key}/tokens/historical`은 CoinGecko id를 모른다. `symbol` 또는 `network`+`address`만 받는다. 그래서:

1. `/coins/list?include_platform=true`(24h 캐시)로 `CoinId` → `{symbol, platforms}`를 얻는다.
2. `platforms`에 지원 네트워크가 있으면 **주소로 조회**한다(정확). 매핑: `ethereum`→`eth-mainnet`, `binance-smart-chain`→`bnb-mainnet`, `base`→`base-mainnet`. 실측: `bnb-mainnet` + CAKE 주소 → 200, `eth-mainnet` + 같은 주소 → 400 "Token not found".
3. 없으면 **심볼로 조회**한다(실측: `BTC` → 200, `marketCap` 포함).
4. 심볼이 같은 CoinId가 2개 이상이고 주소 후보도 없으면 `Error::AmbiguousSymbol`. `--symbol` 또는 `--network`+`--address`로 우회한다.
5. Alchemy는 **USD 전용**이다. `vs != usd`면 `Error::UnsupportedCurrency { provider: "alchemy", requested }`.
6. `interval`은 v1에서 `1d` 고정. Alchemy의 1d 최대 범위는 1년이므로 **366일 윈도우로 분할 요청**하고 UTC 날짜 기준으로 병합·중복 제거한다.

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

### 7.1 `Surface` (IL 시뮬레이션)

```rust
pub struct SurfaceInput {
    pub value_usd: f64,
    pub base: Address,
    pub quote: Address,
    pub base_pct: Pct,          // 점 평가용, 기본 0%
    pub quote_pct: Pct,
    pub steps: usize,           // 축당 스텝, 기본 100
    pub max_pct: u32,           // 그리드 상한, 기본 300(%)
}

pub struct SurfacePoint {
    pub price_base_usd: f64,
    pub price_quote_usd: f64,
    pub ratio: Ratio,
    pub il: Pct,
    pub lp_value_usd: f64,      // 보유가치 × (1 + il), 원본과 동일
}

pub struct SurfaceResult { pub il: Pct, pub value_final_usd: f64 }
pub struct Surface {
    pub initial: SurfacePoint,
    pub grid: Vec<SurfacePoint>,   // steps², 기본 10,000점
    pub point: SurfaceResult,      // base_pct/quote_pct 위치의 단일 평가
}
```

- 그리드는 **스팟 대비 1~300%의 절대 가격** 두 축이다. 원본 300×300(90,000점)은 100×100으로 줄인다.
- IL은 `ratio`만의 함수라 같은 비율 행끼리 값이 반복된다. 절대 가격 그리드가 의미를 갖는 이유는 `lp_value_usd` 때문이다. 이 점을 문서화한다.
- `--base-pct/--quote-pct`는 그리드를 이동시키지 않고 `point`만 계산한다(원본의 `(value_f, iloss)` 반환에 해당).
- CSV 컬럼: `price_base_usd, price_quote_usd, ratio, il_pct, lp_value_usd`.
- `plot` 피처에서는 `il_pct`의 2D 히트맵 PNG만 제공한다(3D 와이어프레임 재현 없음).

---

## 8. HTTP 계층

### 8.1 타임아웃·재시도
- 기본 connect 10s, total 30s. `Config::http`로 변경 가능.
- 재시도 대상: 네트워크 오류, 408, 429, 500, 502, 503, 504. 최대 3회, 지수 백오프 500ms→1s→2s, ±20% 지터.
- `Retry-After` 헤더와 DexPaprika 429 본문의 `retry_after`를 우선한다.
- 총 대기 상한 30s. 초과 시 `Error::RateLimited { provider, retry_after }`.
- 4xx(429 제외)는 재시도하지 않는다.

### 8.2 200-with-error 처리
이 프로바이더들은 HTTP 200에 오류 본문을 줄 수 있다. 반드시 타입 오류로 변환한다.
- Alchemy: `{"error":{"message":"Token not found: ..."}}`
- DexPaprika 429: `{"error":..., "retry_after": 49}`
- DefiLlama 잘못된 slug: HTTP 400 + `{"error": ...}`
- CoinGecko 429: `{"status":{"error_code":429,"error_message":...}}`

### 8.3 레이트리밋
프로바이더별 rolling-window limiter를 `HttpClient`가 요청 전에 통과시킨다. 기본값:

| provider | 기본 한도 | 근거 |
|---|---|---|
| coingecko | 5/min | 키리스 문서 |
| dexpaprika | 키 없으면 15/min, 키 있으면 30/min | 문서 |
| alchemy | 900/min (15 rps) | 문서 |
| llama | 300/min (보수적) | 미공개 |
| pancakeswap_static | 30/min | 정적 파일, 보수적 |
| bsc_rpc | 배치 100, 초당 5배치 | 실측 |

`--rate-limit provider=N` 으로 덮어쓸 수 있게 한다. 한도는 하드코딩된 상수가 아니라 `Config`에 둔다.

### 8.4 캐시
- 키: `provider + path + 정규화된 쿼리`.
- 저장: 원본 바이트 + `fetched_at`. 재파싱이 싸고 벤더 스키마 변경에 강하다.
- TTL: 시세 60s, 마켓 5분, 코인목록/ID 24h, 히스토리 24h(UTC 00:35 이후 무효화), TVL 5분, DEX 벌크 10분.
- 인메모리: 최대 256 엔트리, 초과 시 가장 오래된 것부터 제거.
- 디스크: `--cache-dir`(기본 `%LOCALAPPDATA%\defi\cache`, XDG는 `$XDG_CACHE_HOME/defi`, 그 외 `~/.cache/defi`). `{fetched_at, body}` JSON, tempfile+rename 원자적 쓰기.
- 디스크 정책: **5MB 초과 응답은 디스크에 저장하지 않는다**(메모리만). 따라서 `/protocols`(9.7MB)와 `/protocol/{slug}`(최대 73MB)는 디스크를 쓰지 않고, `/coins/list`(3.85MB)는 저장한다. 총량 상한 `--cache-max-mb`(기본 256MB)를 넘으면 mtime 기준 LRU로 제거하고, 시작 시 TTL 만료 파일을 정리한다.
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

    #[error("unsupported pool kind {kind:?} for pair lookup (pool: {pool_address:?})")]
    UnsupportedPool { kind: PoolKind, pool_address: Option<Address> },

    #[error("{provider} does not support {requested}; use {suggestion}")]
    UnsupportedCurrency { provider: &'static str, requested: String, suggestion: &'static str },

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

defi price <id,id> --vs usd,eur
defi coin-markets [--page 1] [--per-page 250]
defi coin-ids
defi markets <coin-id>
defi history <coin-id> --days 365 [--provider auto|coingecko|alchemy] \
             [--symbol SYM | --network NET --address ADDR]

defi dex-tokens [--dex pancakeswap_v2] [--limit 100] [--all]
defi dex-pools  [--dex pancakeswap_v2] [--limit 100] [--all]
defi dex-token  <address-or-symbol>
defi dex-pair   <base> <quote>

defi iloss-surface --base <addr> --quote <addr> --value 1000 \
                   --base-pct 50 --quote-pct -25 [--steps 100] \
                   [--grid out.csv] [--png surface.png]
```

공통: `--format json|csv`, `--no-cache`, `--refresh`, `--timeout 30`, `--verbose`, `--rate-limit <provider=N>`.
- 기본 출력 JSON. `csv`는 시계열/목록에만 허용.
- `--all`은 커서 페이징 전체 수집(DexPaprika 키 필요, 없으면 `MissingApiKey`).
- `dex-tokens`/`dex-pools` 기본은 1페이지만(키리스 동작).
- `history --days >365`에서 `vs != usd`면 종료 코드 1과 `UnsupportedCurrency`, 키가 없으면 종료 코드 3과 `MissingApiKey`.
- `dex-pair`가 V3/stable이면 종료 코드 1과 `UnsupportedPool`(풀 주소 포함). V2만 지원.
- `--symbol` / `--network`+`--address`는 장기 히스토리의 모호성 우회용이다.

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
- coingecko: `simple/price`, `coins/markets` 1행, `coins/{id}/tickers` 1행, `market_chart` 3점, `coins/list?include_platform=true` 2행(플랫폼 포함)
- alchemy: historical 3점(`symbol` 응답), by-address 응답 1점
- dexpaprika: tokens/search 1행 + `next_cursor`, pools/search 1행, tokens/{addr} 1행
- pancakeswap: `pancakeswap-extended.json` 2행(중복 심볼 포함)
- 데이터셋을 번들하지 않는다. 응답 **형태**만 담은 소량 샘플이며 README에 출처를 적는다.

**HTTP 동작 (wiremock)**
- 429 + `Retry-After` → 대기 후 재시도 성공.
- 429 3회 → `RateLimited`.
- 200 + `{"errors":[...]}` → `Api`.
- 잘린 JSON → `Decode` + snippet.
- 타임아웃 → 재시도 후 `Http`.
- 404 → `NotFound`(재시도 없음).
- 심볼 중복 → `AmbiguousSymbol`에 후보 주소 포함.
- `dex_pair`: `getPair` 0주소 + DexPaprika에 V3 풀 존재 → `UnsupportedPool { kind: V3, pool_address: Some(..) }`.
- 장기 히스토리 해석: 플랫폼 주소 있음 → by-address 호출 / 없음 → by-symbol / 심볼 중복 → `AmbiguousSymbol`.
- `vs=eur` + Alchemy → `UnsupportedCurrency`.
- `iloss_surface`: `steps=10`이면 100점, `point`가 `base_pct/quote_pct`와 일치, IL ≤ 0.
- 캐시 TTL 만료/`--refresh`/디스크 왕복/5MB 초과 응답은 디스크에 안 씀.
- 레이트리미터: paused time에서 N회 호출이 예상 시간만큼 걸리는지.

**라이브 (`#[ignore]`, 수동)**
- 각 벤더 1콜 스모크. 무료 한도 때문에 기본 테스트에서 제외.

---

## 14. 라이선스·약관

- 코드: MIT 유지(원본 저작자 표기 보존).
- **데이터는 저장소/크레이트에 포함하지 않는다.** DefiLlama 약관은 개인·비상업 라이선스이며 재배포와 상업적 이용을 제한한다(https://defillama.com/terms, 2025-06-24). 런타임에 호출해 호출자에게 돌려주는 것은 무료 API의 정상 소비 패턴이다.
- README에 명시: "데이터는 각 벤더 약관을 따릅니다. DefiLlama 데이터는 개인/비상업 용도입니다. 상업적 사용은 벤더와 별도 계약하세요."
- CoinGecko는 출처 표기 필요. CLI `--verbose`와 README에 표기.
- DexPaprika는 API 전용 약관이 사실상 없고 서비스가 "beta"다. **미해결 위험**으로 기록하고, 상업 배포 전 확인이 필요하다. PancakeSwap 내부 엔드포인트(`wallet-api`)는 v1에서 쓰지 않는다.
- 미구현 후보 벤더(CoinPaprika 등)의 약관은 README의 "향후 폴백" 절에만 적는다.

---

## 15. 위험과 완화

| 위험 | 완화 |
|---|---|
| 무료 벤더가 예고 없이 죽음 | 공통 계층, 벤더별 모듈 격리, 교체 지점은 히스토리 한 곳, 라이브 스모크 테스트 |
| DexPaprika 키 없이는 "전체" 불가 | 기본은 1페이지/큐레이티드 995로 동작, `--all`은 키 요구 |
| Alchemy 키 필수(사용자 결정) | `MissingApiKey`에 env 이름과 가입 URL 포함, ≤365일은 키 없이 동작 |
| Alchemy 심볼 모호성 | 플랫폼 주소 우선, 없으면 심볼, 중복이면 `AmbiguousSymbol` + 수동 우회 플래그 |
| Alchemy USD 전용 | `UnsupportedCurrency`로 즉시 실패(조용한 0 반환 금지) |
| 공개 RPC 배치 제한/불안정 | RPC URL 목록 설정, 실패 시 명시적 에러(다른 벤더 데이터로 대체하지 않음), V2만 보장 |
| 벤더 간 가격 불일치 | 한 계산에 한 벤더만 사용, `confidence`/`timestamp` 노출 |
| 미공개 레이트리밋 | 보수적 기본값 + 429 처리 + `--rate-limit` |
| V3/stable 풀 | `UnsupportedPool`(풀 주소 포함)로 명시적 실패. 정식 V3는 향후 별도 프로젝트 |
| ToS 불명확(DexPaprika) | 문서화 + 상업 사용 시 확인 요구 |

---

## 16. 빌더에게 남기는 것

- 커서 페이징 루프의 구체 형태(DexPaprika `next_cursor` 소진 방식).
- rolling-window limiter와 캐시의 내부 자료구조 선택.
- `compare()`의 필드 순서와 `CompareInput` 빌더 여부.
- CLI 하위 명령의 플래그 세부 이름.
- 픽스처를 어떤 응답에서 얼마나 잘라 담을지.
- BSC RPC 호출의 ABI 인코딩 세부(`getPair(address,address)` selector, 32바이트 패딩, `getReserves()` 디코딩).
- Alchemy 366일 윈도우 분할 시 경계 날짜 중복 제거 방식.
