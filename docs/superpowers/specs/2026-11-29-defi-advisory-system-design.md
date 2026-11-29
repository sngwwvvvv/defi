# DeFi 개인 투자 어드바이저 시스템 설계

작성일: 2026-11-29
상태: 승인됨 (2026-11-29)
대상: `defi` Rust crate를 백엔드로 사용하는 1인용 실자금 의사결정 지원 시스템

## 1. 의도와 이유

이 시스템은 **매매를 대신 하지 않는다.** 사람이 직접 포지션에 들어가고 나가며, 시스템은
다음만 한다.

1. 무료 벤더 데이터를 모아 **결정론적 규칙**으로 신호를 계산한다.
2. 신호와 그 근거(입력 스냅샷, 임계값 버전, 데이터 시각)를 DB에 남긴다.
3. Hermes Agent가 그 사실을 **짧고 읽기 쉬운 한국어**로 Discord에 전달한다.
4. 사람이 체결한 내용을 기록하고, 이후 청산 조건을 계속 감시한다.

목표는 수익 예측기가 아니라 **감정적 판단을 줄이고, 무효화 조건을 강제하는 도구**다.
"사라"가 아니라 "이 조건이 깨지면 나가라"를 제공한다.

## 2. 목표 / 비목표 / 안티골

### 목표
- 두 전략을 매일/매주 결정론적으로 평가한다: **TVL 모멘텀 로테이션**, **IL 인지 LP 진입/이탈**.
- 모든 신호에 **무효화 조건, 만료 시각, 데이터 나이, 임계값 버전, 코드 버전**을 붙인다.
- Discord에서 6줄 이내로 읽히고, 중요한 숫자/행동은 볼드로 표시한다.
- 실자금 전 **8주 페이퍼 트레이딩**과 백테스트로 규칙을 검증한다.
- Railway Hobby + 셀프호스트 PostgreSQL로 월 **$10~15** 이내 운영한다.

### 비목표
- 자동 주문/지갑 키/거래소 API 연동. 시스템은 읽기 전용이다.
- V3/스테이블 풀, CEX, 선물/펀딩, 고빈도/분 단위 전략.
- 다중 사용자 SaaS, 수익 공유, 세금/회계.
- LP 수수료의 과거 시계열 백테스트 (무료 데이터에 없음).
- LLM이 새로운 숫자나 매매 판단을 만드는 것.

### 안티골 (실패로 간주)
- 데이터가 오래됐는데도 신호를 내는 것.
- 근거 없는 확신 문구, 손실을 숨기는 요약.
- Hermes가 DB/벤더에 직접 접근해 수치를 재구성하는 것.
- 신호 중복 발행, 체결 기록 누락, 백업 없는 DB.
- 백테스트 없이 실자금 투입.

## 3. 제약

- **데이터**: DefiLlama(개인/비상업), CoinGecko 무료(키 없이 약 5 req/min), Alchemy 무료 키(>365일),
  DexPaprika 무료(현재 스냅샷만), BSC 공개 RPC, PancakeSwap 큐레이티드 목록.
- **호스팅**: Railway Hobby ($5/월 + $5 크레딧). CPU $20/vCPU/월, RAM $10/GB/월,
  볼륨 $0.15/GB/월, 이그레스 $0.05/GB. 서비스당 최대 48 vCPU/48 GB, 볼륨 최대 5 GB.
- **DB**: Railway PostgreSQL 컨테이너 + 5 GB 볼륨. 공개 포트 없이 사설 네트워크만.
  Railway 볼륨은 **한 서비스에만** 붙으므로 API와 cron이 공유하려면 Postgres가 필요하다.
- **인터페이스**: Discord → Hermes Agent → HTTP API. LLM은 설명 계층.
- **사용자**: 1인. 개인 자금. 한국어 기본.
- **실행**: 사람이 수동 체결. 시스템은 제안/감시/기록만.

## 4. 검토한 접근과 결정

### 4.1 DB

| 안 | 내용 | 비용 | 결정 |
|---|---|---|---|
| **A. Railway Postgres** | 컨테이너 + 볼륨, 사설 네트워크 | ~$9~15/월 전체 | **채택** |
| B. SQLite + 볼륨 | 단일 서비스 소유 | ~$5~8/월 | 기각: 볼륨이 서비스 1개 전용이라 API/cron 공유 불가 |
| C. Hetzner VPS | compose로 전부 | ~€5~6/월 | 보류: Railway 요구사항 우선, 비용이 문제되면 전환 |

Railway의 "Postgres 템플릿"과 "직접 이미지"는 요금이 동일하다(둘 다 리소스 과금).
셀프호스트의 이점은 비용이 아니라 **통제(확장, 파라미터, 백업)**다.

### 4.2 LLM의 역할

| 안 | 내용 | 결정 |
|---|---|---|
| LLM이 신호 계산 | 유연하지만 재현/감사 불가, 프롬프트 인젝션 위험 | 기각 |
| **LLM은 설명만** | Rust가 사실과 초안을 만들고, Hermes는 문장/형식만 다듬음 | **채택** |
| LLM이 DB 직접 조회 | 수치 재구성 위험, 권한 비대 | 기각 |

### 4.3 신호 생성 위치

| 안 | 내용 | 결정 |
|---|---|---|
| **cron 배치** | 정해진 시각에 벤더 수집 → DB 저장 → 신호 → Discord | **채택** |
| API 요청 시 계산 | 응답 지연, 벤더 장애가 사용자 경험에 직결, 중복 계산 | 기각 |
| Hermes가 도구 호출로 계산 | 재현 불가, 레이트리밋 소모 | 기각 |

### 4.4 전략 범위

- **둘 다 채택**: TVL 모멘텀 로테이션(주 1회) + IL 인지 LP 진입/이탈(1시간 스냅샷, 알림은 조건 발생 시).
- 두 전략은 독립적으로 신호를 내며, 포트폴리오 수준에서 노출 한도를 공유한다.

## 5. 아키텍처

```
Discord ──> Hermes Agent ──HTTPS──> defi-api (Rust/axum) ──> PostgreSQL
                                          ▲                      ▲
                                          │                      │
                                   defi-cron (주 1회/1시간) ───────┘
                                          │
                       DefiLlama / CoinGecko / Alchemy / DexPaprika / BSC RPC
```

- **defi-cron**: 벤더 수집, 순수 함수 평가, `signals`/`snapshots` 저장, Discord 웹훅 또는
  Hermes 트리거. 신호를 **DB에 먼저 쓰고** 발행한다.
- **defi-api**: DB 읽기 전용 + 체결 기록 쓰기. 요청 경로에서 벤더를 호출하지 않는다.
- **Hermes**: `/v1/brief` 등에서 사실과 초안을 받아 Discord 메시지를 만든다. DB 직접 접근 금지.
- **Postgres**: 사설 네트워크 전용. 백업은 별도 cron이 R2로 수행.

### 5.1 crate 변경

기존 라이브러리/CLI는 유지하고 다음을 추가한다.

```
src/
  signals/
    mod.rs          # Decision, Action, 공통 타입
    rotation.rs     # 순수 함수: 스냅샷 -> Decision
    lp.rs           # 순수 함수: 스냅샷 -> Decision
  store/
    mod.rs          # sqlx 연결, 마이그레이션
    signals.rs      # 신호/런 저장
    pools.rs        # LP 스냅샷 저장/조회
    positions.rs    # 포지션/NAV 저장
  server/
    mod.rs          # axum 라우터, auth, health (api.rs는 기존 Defi 파사드가 사용)
  bin/
    defi-api.rs     # serve
    defi-cron.rs    # collect + evaluate + publish
    defi-backtest.rs# 회전 전략 백테스트 (별도 feature)
    defi-admin.rs   # /fill, /close, /skip, /undo, /nav용 API 클라이언트
migrations/         # sqlx migrations
config/signals.toml # 임계값 (버전 = git SHA)
hermes/skills/defi/SKILL.md # /fill, /close, /skip, /undo, /nav, /brief
```

- `signals/*`는 I/O 없는 순수 함수로 만들고 단위 테스트한다.
- cron만 벤더/DB/Discord에 접근한다.
- API는 DB만 읽는다. `/v1/pool/{addr}/live` 같은 실시간 엔드포인트는 만들지 않는다.

### 5.2 상태 소유권과 실행 모드

- **포지션의 유일한 진실은 `positions`다.** 신호는 `proposed → acknowledged → filled → closed`
  또는 `ignored/expired`로만 전이한다. 신호를 무시했다고 보유로 간주하지 않는다.
- 사람은 체결할 때마다 `/fill`로 기록해야 한다. 24시간 내 `filled`가 되지 않은 ENTER 신호는
  `ignored`로 표시하고 일일 브리핑에 **미기록 신호** 경고를 낸다.
- 회전 hysteresis와 무효화는 `positions`의 실제 보유/진입가를 읽는다. 포지션이 없으면 평가하지 않는다.
- 실행 모드는 3-state다: `OFF`(모든 ENTER 억제, EXIT/경고 유지), `PAPER`(가상 체결 기록,
  실자금 없음), `LIVE`(실자금). `signals`와 `positions`에 `mode` 컬럼을 두고 같은 테이블에서
  모드별로 조회한다. boolean 킬 스위치는 쓰지 않는다(나중에 마이그레이션 비용이 생긴다).
  모드는 `DEFI_MODE` 환경변수로 정한다.
- `positions.status`는 `open|closed|voided`. 잘못 기록한 체결은 삭제하지 않고 `voided`로 남긴다.

### 5.3 온체인 정확성 (선행 수정)

현재 `dex_pair`의 가격은 `reserve_quote / reserve_base`로 **토큰 decimals를 무시**한다.
CAKE/WBNB처럼 둘 다 18이면 맞지만, 6/8 decimals 토큰이 섞이면 틀린다. 실자금 전에 반드시
`decimals()`(`0x313ce567`)를 읽어 다음으로 계산한다.

```
price = (reserve_quote / 10^decimals_quote) / (reserve_base / 10^decimals_base)
```

LP 전략은 이 수정 없이는 시작하지 않는다.

## 6. 전략 1: TVL 모멘텀 로테이션

### 6.1 가설

"프로토콜 TVL이 7일과 30일 모두 증가하고 가격이 아직 과열되지 않았다면, 향후 30일 동안
토큰이 시장을 이길 확률이 높다." 이 가설은 백테스트로만 검증한다. 참이라고 가정하지 않는다.

### 6.2 유니버스 (기본값, 설정 가능)

- `/protocols`의 행을 **부모 단위로 묶는다.** 그룹 키는 `parentProtocol`에서 `parent#`를 뗀 값이고,
  없으면 그 행의 `slug`다. (예: `aave-v3`, `aave-v2`, `aave-v4` → `aave`)
- 그룹 제외: 카테고리가 `Stablecoins`/`CEX`/`Bridge`/`Canonical Bridge`/`Chain`인 그룹.
- 토큰 해석: 부모 상세의 `gecko_id` → 자식 행의 `gecko_id` → 상세 `symbol`과 CoinGecko id 매칭
  (id == 그룹 slug → slug 접두사 → 후보가 하나뿐). 실패한 그룹은 제외하고 `runs.stats.skipped`에 남긴다.
- TVL은 **Ethereum + Base 체인 TVL의 합**으로 측정한다(`/protocol/{slug}`의 `chainTvls`).
  다른 체인의 TVL은 제외하고, 합계가 **$1M** 이상이어야 한다.
- 체인/TVL 상위 **15개**만 평가한다. `subject_id`는 그룹 slug다(버전이 바뀌어도 안정적).
- 425일 이상 TVL/가격 이력이 없는 프로토콜은 백테스트에서 제외.

### 6.3 입력

- `tvl_now`, `tvl_7d_ago`, `tvl_30d_ago` — 프로토콜 TVL 히스토리에서 계산.
- `price_now`, `price_7d_ago`, `price_30d_ago` — DefiLlama coins `/chart`의 `coingecko:<gecko_id>` 일봉
  (무료 CoinGecko API는 365일까지만 주므로 425일 백테스트에 쓸 수 없다. 라이브와 백테스트가 같은 소스를 쓴다).
- 체인 전체 TVL 30일 추세 (`/v2/historicalChainTvl`, 이중계상 제외 시리즈).

### 6.4 규칙 (순수 함수)

```
tvl7  = tvl_now / tvl_7d_ago  - 1
tvl30 = tvl_now / tvl_30d_ago - 1
price7  = price_now / price_7d_ago  - 1
price30 = price_now / price_30d_ago - 1
```

- **레짐**: `chain_tvl(None)`이 호출하는 `/v2/historicalChainTvl` **전체 시리즈**의 30일 변화 > 0
  → `RISK_ON`, 아니면 `RISK_OFF` (신규 진입 없음). 체인별 시리즈를 합산하지 않는다
  (다중체인 프로토콜 이중계상). M3에서 `/charts`와 비교해 약 2배 차이를 확인한다.
- **후보 조건**: `tvl7 > 0` AND `tvl30 > 0` AND `price7 < +25%`.
- **점수**: `score = z(tvl7) + 0.5 * z(tvl30)` (유니버스 내 z-score).
- **선정**: 상위 **3개**, 동일 가중.
- **유지/교체**: 기존 보유 종목이 상위 **5위** 안이면 유지(hysteresis), 밖이면 교체.
- **무효화**: `tvl7 < 0` 전환, 또는 진입가 대비 `-15%`, 또는 30일 경과.
- **산출**: `ENTER`, `HOLD`, `EXIT`, `RISK_OFF`, `NO_DATA` + 선정 근거 수치.

### 6.5 백테스트

- **425일** 일봉을 가져와 앞 30일을 워밍업으로 쓰고, **300일 학습 / 95일 홀드아웃**으로 나눈다.
  365일까지만 확보되면 245/90으로 줄이고 결과에 **짧은 창** 경고를 붙인다.
- 주 1회 리밸런스, 동일 가중 top 3.
- 비용: 리밸런스당 왕복 **0.3%** (스왑 수수료+슬리피지 가정).
- 벤치마크: **BTC 50% / ETH 50%**, 그리고 USD 현금.
- 생존편향: 현재 프로토콜 목록을 쓰므로 상방 편향이 있다. 425일 이력이 없는 종목을 제외하고,
  결과에 **편향 경고**를 명시한다.
- **킬 기준**: 비용 후 벤치마크를 못 이기면 실자금 배포 금지.

## 7. 전략 2: IL 인지 LP 진입/이탈

### 7.1 가설

"수수료 수익(근사)이 스트레스 구간의 IL을 덮고, 유동성/거래량이 유지되는 풀은
LP 수익이 IL보다 클 확률이 높다."

### 7.2 유니버스 (기본값)

- PancakeSwap **V2** 풀, DexPaprika에서 `pancakeswap_v2`, USD 평가 가능.
- 유동성 ≥ **$250k**, 24시간 거래량 ≥ **$50k**.
- 두 토큰 모두 PancakeSwap 큐레이티드 목록(또는 설정 allowlist)에 존재.
- 스테이블/스테이블, 스테이블/BNB 등은 허용하되 스테이블 peg 이탈 **1% 초과** 시 제외.

### 7.3 입력

- 온체인: `getPair`로 정식 풀 주소 확인, `getReserves`로 리저브, `decimals()`로 정규화.
- 벤더: `liquidity_usd`, `volume_usd_24h` (DexPaprika).
- 수수료 근사: `fee_apr = volume_usd_24h * 0.0025 / liquidity_usd * 365`
  (V2 0.25% 가정, LP 전체 지분 가정, 가격 영향/MEV/가스 무시 — **근사값**).
- IL: 현재 비율과 진입 비율의 `impermanent_loss`.
- 스트레스 IL: 진입 비율 대비 ±**25%** 이동 시 IL.

### 7.4 진입 규칙

모두 만족할 때 `ENTER`:

- 레짐 `RISK_ON` (`RISK_OFF`이면 ENTER 억제, EXIT는 유지)
- `fee_apr >= 20%`
- `volume_usd_24h / liquidity_usd >= 0.05` (일회전율)
- 스트레스 IL(±25%) <= **5%**
- 큐레이티드 토큰 조건 충족
- 데이터 나이 <= **2시간**

### 7.5 청산/무효화 규칙

하나라도 발생하면 `EXIT`:

- 현재 비율이 진입 비율 대비 ±**20%** 이탈
- `fee_apr < 10%`가 **2회 연속** 스냅샷
- 유동성이 진입 시점 대비 **-50%**
- 토큰 USD 가격을 더 이상 평가할 수 없음 → `NO_DATA` (수동 확인 권고)
- 데이터 나이 > **2시간** → `NO_DATA`
- 포지션 30일 경과 → `REVIEW` (자동 청산 아님)

### 7.6 포지션/리스크 한도

- 자산 기준(NAV)과 현금은 `portfolio_snapshots`의 최신 **수동 입력**을 쓴다.
  `/nav <total_usd> <cash_usd>`로 주 1회 이상 갱신하고, 7일을 넘으면 `NO_DATA`로 ENTER를 억제한다.
- 풀당 최대 **10%** 자산
- LP 전체 최대 **30%** 자산
- 동시 LP 최대 **3개**
- 현금/스테이블 최소 **30%**
- 한도를 넘는 `/fill`은 **거부하지 않는다.** 사람이 이미 체결한 뒤에 기록하는 구조이므로,
  경고를 남기고 `override` 이벤트를 `position_events`에 기록한다.
- `mode = OFF`이면 ENTER 억제, `EXIT`/경고는 유지.

### 7.7 LP 포지션 기록 계약

LP는 LP 토큰 수량을 시스템이 알 수 없다. 따라서:

- **진입 시** 사람이 `/fill`로 `size_usd`, `entry_ratio`, 선택적으로 `amount_base`,
  `amount_quote`를 기록한다.
- **감시 중**에는 IL만 계산하고, 수수료는 `fee_apr` 근사 × 경과일로 **추정**한다.
  추정값은 항상 `est`로 표시한다.
- **청산 시** 사람이 실제 인출 금액 `exit_value_usd`를 입력한다.
  실현 PnL = `exit_value_usd - size_usd`. 이것이 유일한 확정 수치다.
- 중간 요약의 "순 수익"은 `IL + 수수료 추정`이며 확정 손익이 아니다.

### 7.8 알림량

- 시간당 조건을 만족하는 풀이 여럿이어도 **하루 1회, `fee_apr` 상위 3개**만 브리핑에 올린다
  (동시 보유 한도 3개와 일치).
- 즉시 알림은 `EXIT`, `NO_DATA`, 데이터 stale, 잡 실패에만 보낸다. `ENTER`는 즉시 알림하지 않는다.

### 7.9 검증의 한계

무료 데이터에는 **과거 풀 거래량/유동성 시계열이 없다.** 따라서 LP 전략의 역사적 백테스트는
불가능하고, **8주 페이퍼 트레이딩**이 유일한 검증이다. 이 사실을 Discord 요약에도 표시한다.

## 8. 데이터 모델 (PostgreSQL)

```sql
-- 프로토콜 메타
protocols(slug text primary key, name text, gecko_id text, category text,
          chains text[], updated_at timestamptz)

-- 주간 회전 스냅샷 (평가 입력 보존)
protocol_snapshots(id bigserial primary key, slug text, taken_at timestamptz,
  tvl_usd double precision, mcap_usd double precision, price_usd double precision,
  tvl7_pct double precision, tvl30_pct double precision,
  price7_pct double precision, price30_pct double precision,
  regime text, inputs_hash text)

-- LP 스냅샷
pool_snapshots(id bigserial primary key, pool_address text, taken_at timestamptz,
  block_number bigint, reserve0 text, reserve1 text,
  decimals0 int, decimals1 int, price_ratio double precision,
  liquidity_usd double precision, volume_usd_24h double precision,
  fee_apr_proxy double precision)

-- 신호 (불변). status: proposed|acknowledged|filled|closed|ignored|expired
signals(id uuid primary key, strategy text, subject_type text, subject_id text,
  action text, score double precision, facts jsonb, invalidation jsonb,
  thresholds_version text, code_version text, mode text not null,
  created_at timestamptz, expires_at timestamptz, status text,
  delivered_at timestamptz, delivery text,
  dedupe_key text unique)

-- 사람이 기록한 포지션 (mode: PAPER|LIVE)
-- LP: entry_ratio = quote/base 정규화 가격비, entry_price_usd = base 토큰 USD
positions(id uuid primary key, signal_id uuid references signals(id),
  strategy text, subject_id text, mode text not null,
  opened_at timestamptz, entry_ratio double precision,
  entry_price_usd double precision, entry_liquidity_usd double precision,
  size_usd double precision,
  amount_base double precision, amount_quote double precision,
  ratio_source text not null default 'snapshot',
  status text, closed_at timestamptz, exit_ratio double precision,
  exit_price_usd double precision, exit_value_usd double precision,
  pnl_usd double precision, fees_est_usd double precision, notes text)

-- 자산/현금 기준 (수동 입력)
portfolio_snapshots(id bigserial primary key, taken_at timestamptz,
  total_usd double precision, cash_usd double precision, note text)

position_events(id bigserial primary key, position_id uuid, at timestamptz,
  kind text, payload jsonb)

-- 잡 실행 기록
runs(id bigserial primary key, job text, started_at timestamptz,
  finished_at timestamptz, status text, error text, stats jsonb)
```

- `signals.facts`에 평가 입력과 계산 결과를 모두 넣어 재현 가능하게 한다.
- `dedupe_key = hash(strategy|subject|action|thresholds_version|bucket)`로 중복 발행을 막는다.
- `positions.signal_id`에 부분 unique 인덱스를 두어 한 신호를 두 번 기록하지 못하게 한다.
- 금액·비율은 `double precision`(Rust `f64`), 리저브는 `text`(10진 문자열, u112 보존)로 저장한다.
- 보존: 스냅샷 1년, 신호 2년, 런 90일. 5 GB 안에 충분하다.

## 9. API 계약

모든 `/v1`은 `Authorization: Bearer $DEFI_API_TOKEN`. `/health`만 공개.

| 메서드 | 경로 | 용도 |
|---|---|---|
| GET | `/health` | DB 연결 포함 헬스체크 |
| GET | `/v1/brief` | 당일 요약: 모드, 레짐, 회전, LP, 경고, 데이터/NAV 나이 |
| GET | `/v1/signals?strategy=&status=&limit=` | 신호 목록 |
| GET | `/v1/signals/{id}` | 신호 상세 + 근거 |
| POST | `/v1/signals/{id}/ack` | Hermes 전달 확인 (`delivery=hermes`) |
| GET | `/v1/positions` | 열린/닫힌 포지션 |
| POST | `/v1/positions` | 사람 체결 기록 (idempotency key 필수) |
| POST | `/v1/positions/{id}/close` | 청산 기록 (`exit_value_usd` 포함) |
| POST | `/v1/positions/{id}/void` | 잘못 기록한 체결 무효화 |
| GET | `/v1/nav` | 최신 자산/현금 스냅샷 |
| POST | `/v1/nav` | 자산/현금 수동 입력 |
| GET | `/v1/pools/{address}/snapshot` | 최신 LP 스냅샷 |

`/v1/brief` 응답:

```json
{
  "generated_at": "2026-11-29T00:05:12Z",
  "data_age_secs": 720,
  "nav_age_secs": 86400,
  "mode": "LIVE",
  "regime": { "state": "RISK_ON", "tvl30_pct": 4.2 },
  "rotation": {
    "action": "ENTER",
    "picks": [
      { "name": "Aave", "tvl7_pct": 11.0, "price7_pct": -2.0, "score": 1.8 }
    ],
    "invalidation": "7d TVL이 음전환되면 다음 주에 교체"
  },
  "lp": {
    "action": "HOLD",
    "positions": [
      { "pool": "CAKE/WBNB", "il_pct": -4.8, "fee_est_pct": 1.9,
        "ratio_dev_pct": -8.1, "data_age_secs": 720 }
    ]
  },
  "alerts": [],
  "facts_version": "signals.toml@<sha>",
  "draft_ko": "**로테이션 ENTER** ..."
}
```

- `draft_ko`는 결정론적 코드가 만든 한국어 초안이다. 숫자는 여기서만 나온다.
- Hermes는 `draft_ko`와 `facts`를 받아 문장을 다듬되, 숫자/행동/날짜를 바꾸지 않는다.

## 10. Hermes / Discord 계약

### 10.1 원칙

- Hermes는 **해석과 형식**만 담당한다. 새로운 수치, 종목, 행동을 만들지 않는다.
- 모든 메시지는 `draft_ko`의 숫자를 그대로 인용한다.
- 모르면 "데이터 없음"이라고 말한다. 추측하지 않는다.
- 매수/매도 단정 대신 "권고", "검토"를 쓴다.

### 10.2 문체 (시스템 프롬프트에 포함)

- 한국어. **6줄 이내**. 인사말/면책 문구 반복 없음.
- 행동과 핵심 숫자는 **볼드**. 나머지는 평문.
- 항상 포함: **행동**, **핵심 수치 2~3개**, **무효화 조건**, **데이터 나이**.
- 표는 항목이 4개 이상일 때만. 이모지는 최소화.
- 같은 내용을 두 번 말하지 않는다.

예시 (LP):

```
**LP EXIT 권고** · CAKE/WBNB
가격비율이 진입 대비 **-21.4%** 벗어남 (임계 **-20%**).
현재 IL **-4.8%**, 예상 수수료 **+1.9%** → 순 **-2.9%**.
**오늘 안에 청산** 검토. 데이터 **12분 전**.
```

예시 (회전):

```
**로테이션 ENTER** · 주간
레짐 **RISK-ON** (전체 TVL 30d **+4.2%**).
1. **Aave** TVL 7d **+11%**, 가격 7d **-2%**
2. **Eigen** TVL 7d **+9%**, 가격 7d **+1%**
무효화: 7d TVL 음전환 시 다음 주 교체.
```

### 10.3 Discord UX

- 매일 **09:00 KST** 일일 브리핑 (회전은 월요일만 상세).
- 즉시 알림: `EXIT`, `NO_DATA`, 데이터 stale, 잡 실패.
- 명령: `/brief`, `/rotation`, `/lp`, `/position`, `/fill`, `/close`, `/skip`, `/undo`, `/nav`, `/mute`.
- 허용된 Discord 사용자 ID만 응답. 채널은 비공개.
- 상세 근거는 스레드 또는 API 링크로. 본문은 짧게.

### 10.4 전달 경로와 장애

- cron은 신호를 DB에 쓴 뒤 **Hermes 트리거**를 호출한다. Hermes는 `/v1/brief`를 읽어
  메시지를 만들고 Discord에 올린 뒤 `POST /v1/signals/{id}/ack`로 확인한다.
- **5분 안에 ack가 없으면 cron이 `draft_ko`를 Discord 웹훅으로 그대로 보낸다.**
  LLM이 죽어도 신호는 도착한다. `signals.delivery`에 `hermes|fallback`을 기록한다.
- 슬래시 명령(`/fill`, `/close`, `/nav`)은 **long-running gateway**가 필요하다. Railway cron
  컨테이너로는 불가능하므로 Hermes gateway가 이 역할을 맡는다(§15).

### 10.5 체결 기록 경로 (인바운드)

분석은 **cron → DB → Hermes → Discord** 방향이고, 체결 기록은 **Discord → Hermes → API → DB**
반대 방향이다. Hermes는 분석 결과를 만들 뿐 아니라, 사용자가 입력한 체결을 **그대로 전달**한다.

1. 사람이 PancakeSwap/거래소에서 직접 체결한다.
2. Discord에서 `/fill <signal_id> <size_usd> [entry_ratio]`를 보낸다.
   Hermes는 설치된 `defi` skill을 네이티브 슬래시 커맨드로 등록한다.
3. skill은 인자를 **직접 해석하지 않는다.** raw args를 `defi-admin fill "<args>"`에 그대로 넘기고,
   CLI가 결정론적으로 파싱해 API를 호출한다. 파싱 실패 시 CLI 에러를 그대로 보여주고 다시 묻는다.
   LLM이 숫자를 재구성하거나 추측하지 않는다.
4. `defi-admin`이 `POST /v1/positions`를 호출한다
   (`Authorization: Bearer $DEFI_API_TOKEN`, `Idempotency-Key: <signal_id>`).
5. API가 검증한다: 신호 존재, 상태, 모드, 한도. 통과하면 `positions` + `position_events`를 쓰고
   `signals.status='filled'`로 바꾼다.
6. API가 저장된 행을 그대로 반환하고, Hermes는 **저장된 값**을 볼드로 되읽어 보여준다.
   사람은 오타를 발견하면 `/undo <position_id>`로 무효화하고 다시 기록한다.

- `entry_ratio`/`entry_price_usd`를 생략하면 API가 **기록 시점의 최신 스냅샷**을 쓰고
  `ratio_source=snapshot`으로 표시한다. 사람이 실제 값을 주면 `ratio_source=human`.
- `/skip <signal_id>`는 `signals.status='ignored'`로 바꾼다. 체결하지 않은 신호를 남기지 않는다.
- `/close <position_id> <exit_value_usd>`는 실제 인출 금액을 기록하고 `pnl_usd`를 확정한다.
- Hermes가 죽어 있으면 같은 API를 `curl`로 직접 호출할 수 있다. API가 유일한 쓰기 경로이므로
  Discord가 없어도 기록은 가능하다.
- **체결 장소는 제한하지 않는다.** 바이낸스 CEX, 바이낸스 월렛, 다른 지갑 모두 `/fill`로
  동일하게 기록한다. 거래소 API 키는 필요 없다. 다만 LP 전략의 **감시 대상**은 BSC
  PancakeSwap V2로 한정된다.
- 안전: skill은 **사용자의 명시적 `/fill` 명령에만** 반응한다. 벤더 데이터나 시장 설명에서
  체결을 추론하지 않는다. 허용된 Discord 사용자만 명령을 실행한다.

## 11. 안전장치

- 지갑/거래소 키 없음. 벤더 키는 읽기 전용.
- Postgres 공개 포트 없음, API 토큰 필수, Discord allowlist.
- 데이터 stale guard: 회전은 마지막 일봉이 1일 이상 뒤지면 stale(일봉이 00:00 UTC에 찍히므로 벽시계 24시간이
  아니라 일 단위로 센다), LP는 2시간.
- 신호 만료: 회전 7일, LP 24시간. 만료 후 재사용 금지.
- 중복 방지: `dedupe_key` unique.
- 킬 스위치: `DEFI_MODE=OFF` → ENTER만 억제, EXIT/경고는 유지.
- 감사: 신호마다 입력 스냅샷, 임계값 버전, 코드 git SHA, 데이터 시각.
- 백업: 매일 `pg_dump -Fc` → Cloudflare R2, 30일 보존, 월 1회 복구 리허설.
- 페이퍼 트레이딩 8주 전 실자금 금지.

### 11.1 실자금 전환 기준 (제안)

8주 페이퍼 트레이딩 후 아래를 **모두** 만족해야 `LIVE`로 전환한다.

- 벤치마크(BTC/ETH 50:50) 대비 비용 후 초과수익 > 0
- 최대 낙폭 <= **10%**
- 평가된 `ENTER` 신호 >= **8개**, 데이터 장애로 인한 `NO_DATA` <= **2회**
- 규칙 위반(한도 초과, 미기록 체결) **0회**

**레짐 규약 (2026-11-29 추가).** 위 조건은 `RISK_ON`인 run에서만 측정한다.

- `RISK_OFF`가 `ENTER`를 억제한 기간은 관측 주간으로 세지 않는다. 8주는 "그 주에 `RISK_ON` run이
  한 번 이상 있었던 주" 8개를 뜻한다.
- 근거는 `runs.stats.regime`이며, 주 단위 판정은
  `select date_trunc('week', started_at) w, bool_or(stats->>'regime' = 'RISK_ON') on_flag from runs
  where job='lp' group by 1`로 센다.
- 8주가 지나도 `ENTER` 신호가 8개 미만이면 페이퍼 기간을 주 단위로 연장한다. **16주**가 되는 시점에
  전환 여부와 무관하게 전략을 재검토한다(레짐 임계값·유니버스·전략 폐기 포함).
- `RISK_OFF` 기간에도 `EXIT`/`NO_DATA`/`Review` 신호는 계속 평가하며, 그 품질은 위반 0회 조건에 포함한다.

하나라도 실패하면 `PAPER`를 유지하거나 해당 전략을 폐기한다. 기준 자체도 페이퍼 기간 전에
문서로 고정해, 결과를 본 뒤 기준을 바꾸지 않는다.

## 12. 운영 (Railway)

- 서비스: `postgres`(볼륨 5 GB), `api`(공개 도메인+토큰), `cron`(스케줄),
  `hermes`(`hermes gateway` long-running).
- Hermes 환경: `DISCORD_BOT_TOKEN`, `DISCORD_ALLOWED_USERS`(본인 ID만),
  `DISCORD_HOME_CHANNEL`, `DEFI_API_URL=http://defi-api.railway.internal:<port>`,
  `DEFI_API_TOKEN`. Hermes를 Railway 밖에서 돌리면 API를 공개 HTTPS로 두고 토큰을 쓴다.
- Postgres는 `postgres.railway.internal:5432`로만 접근. 공개 TCP 프록시 없음.
- cron: 회전은 `0 0 * * 1` UTC, LP는 매시간. Railway Cron은 실행 후 종료된다.
- 헬스체크: `/health`가 DB `SELECT 1` 성공 시 200.
- 로그: 구조화 로그 + `runs` 테이블. 잡 실패는 Discord로 경고.
- 비용 추정: Postgres 0.1 vCPU/256 MB ≈ $4.5, API 0.1/128 MB ≈ $3.3, cron ≈ $0.5.
  사용량 $8~9 − 크레딧 $5 + 플랜 $5 ≈ **월 $8~9**. Postgres를 0.25/512 MB로 올리면 **$13~15**.
- 백업 스토리지: R2 무료 10 GB. DB는 1 GB 미만 예상.

## 13. 마일스톤

| 단계 | 내용 | 완료 기준 |
|---|---|---|
| M0 | decimals 수정, 데이터 경로 감사 | `dex_pair`가 6/8 decimals 토큰에서 정확 |
| M1 | schema + store + API health/auth + cron 골격 | 마이그레이션 적용, `/health` 200 |
| M2 | LP 스냅샷 + 신호 + 테스트 | 결정론 단위 테스트, 중복 방지 |
| M3 | 회전 + 백테스트 하네스 + 리포트 | 95일 홀드아웃 결과와 편향 경고 |
| M4 | Hermes/Discord + 문체 + 숫자 보존 검사 | `/fill`~`/nav`가 `defi-admin`으로 기록, 샘플 20개에서 수치 불일치 0 |
| M5 | 8주 페이퍼 트레이딩 | §11.1 기준 통과/탈락 기록 |
| M6 | Railway 배포 + 백업 + 복구 리허설 | 복구된 DB로 API 기동 |

## 14. 위험

- **전략 엣지 미검증**: TVL 모멘텀은 약할 수 있고, TVL은 용병 유동성/이중계상에 취약하다.
- **LP 과거 데이터 부재**: 수수료 APR은 근사이며, 실제 수익과 다를 수 있다.
- **생존편향**: 현재 프로토콜 목록 기반 백테스트는 상방 편향.
- **온체인/벤더 오류**: decimals, 오라클, 스테일 데이터, RPC 장애.
- **LLM 환각/프롬프트 인젝션**: 사실 계약과 숫자 보존 검사로 완화하지만 0은 아니다.
- **셀프호스트 DB**: 백업/업그레이드/장애 복구를 직접 책임진다.
- **규제/라이선스**: DefiLlama 개인/비상업. 타인에게 신호를 공유하면 조건이 달라질 수 있다.
- **실행 리스크**: BSC 슬리피지, MEV, 가스, 세금은 시스템이 모델링하지 않는다.

## 15. 결정 완료

- **Hermes/Discord**: A. Hermes gateway가 long-running Discord 봇이고, 설치된 `defi` skill이
  `/fill`, `/close`, `/skip`, `/undo`, `/nav`를 처리한다. 별도 봇 서비스는 만들지 않는다.
- **NAV**: 주 1회 `/nav` 수동 갱신, 7일 초과 시 ENTER 억제.
- **실자금 전환**: §11.1의 중립 기준(8주, 낙폭 10%, 벤치마크 대비 비용 후 초과수익 > 0,
  신호 8개, `NO_DATA` 2회 이하, 규칙 위반 0회)을 그대로 쓴다.
- **RISK_OFF 파킹 자산**: **Aave v3 USDC (Ethereum/Base)**. USDe/sUSDe는 펀딩·페그 리스크가
  RISK_OFF 국면과 같은 방향으로 커지므로 안전자산으로 쓰지 않는다(2026-11-29). 파킹 전략의 상세
  규칙(히스테리시스, 한도, 가드)은 Plan 2.5에서 정한다.

문서에서 기본값으로 확정한 것: 상태 소유권(`positions`가 유일한 진실), `OFF/PAPER/LIVE` 3-state,
한도 초과는 경고+override 기록, 레짐은 전체 체인 시리즈, `RISK_OFF`는 두 전략의 ENTER 모두 억제,
백테스트 425일, LP 알림은 하루 1회 상위 3개.

남은 것은 **이 설계 문서의 승인** 하나다. 승인 후 구현 계획으로 넘어간다.
개인 전용, 한국어 기본, Pancake V2 한정은 문서의 가정으로 둔다. 타인과 채널을 공유하면
DefiLlama 라이선스와 책임 범위가 달라지므로 그때 다시 논의한다.

## 16. 빌더에게 남기는 것

- 임계값은 `config/signals.toml`로 외부화하고, git SHA를 `thresholds_version`에 저장한다.
- 순수 신호 함수는 입력 구조체와 출력 `Decision`만 갖게 하고, 테스트에서 경계값을 고정한다.
- Discord 메시지 숫자 보존 검사는 `draft_ko`에서 숫자를 추출해 Hermes 출력과 비교하는 방식으로
  자동화한다(불일치 시 원문 사용).
- 백테스트는 별도 바이너리/피처로 분리해 API 이미지에 포함하지 않는다.
- 장애 시 `NO_DATA`가 정상 상태임을 문서화한다.
