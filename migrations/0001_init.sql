-- Advisory system schema (design section 8). Money, ratios and scores are
-- double precision; reserves stay text so u112 amounts survive unchanged.

create table protocols (
    slug text primary key,
    name text,
    gecko_id text,
    category text,
    chains text[],
    updated_at timestamptz
);

create table protocol_snapshots (
    id bigserial primary key,
    slug text,
    taken_at timestamptz,
    tvl_usd double precision,
    mcap_usd double precision,
    price_usd double precision,
    tvl7_pct double precision,
    tvl30_pct double precision,
    price7_pct double precision,
    price30_pct double precision,
    regime text,
    inputs_hash text
);

create table pool_snapshots (
    id bigserial primary key,
    pool_address text,
    base_token text,
    quote_token text,
    taken_at timestamptz,
    block_number bigint,
    reserve0 text,
    reserve1 text,
    decimals0 int,
    decimals1 int,
    price_ratio double precision,
    liquidity_usd double precision,
    volume_usd_24h double precision,
    fee_apr_proxy double precision
);

create table signals (
    id uuid primary key,
    strategy text,
    subject_type text,
    subject_id text,
    action text,
    score double precision,
    facts jsonb,
    invalidation jsonb,
    thresholds_version text,
    code_version text,
    mode text not null check (mode in ('OFF', 'PAPER', 'LIVE')),
    created_at timestamptz,
    expires_at timestamptz,
    status text check (status in (
        'proposed', 'acknowledged', 'filled', 'closed', 'ignored', 'expired'
    )),
    delivered_at timestamptz,
    delivery text,
    dedupe_key text unique
);

create table positions (
    id uuid primary key,
    signal_id uuid references signals(id),
    strategy text,
    subject_id text,
    mode text not null check (mode in ('PAPER', 'LIVE')),
    opened_at timestamptz,
    entry_ratio double precision,
    entry_price_usd double precision,
    entry_liquidity_usd double precision,
    size_usd double precision,
    amount_base double precision,
    amount_quote double precision,
    ratio_source text not null default 'snapshot',
    status text check (status in ('open', 'closed', 'voided')),
    closed_at timestamptz,
    exit_ratio double precision,
    exit_price_usd double precision,
    exit_value_usd double precision,
    pnl_usd double precision,
    fees_est_usd double precision,
    notes text
);

create unique index positions_one_per_signal on positions (signal_id)
    where signal_id is not null;

create table position_events (
    id bigserial primary key,
    position_id uuid,
    at timestamptz,
    kind text,
    payload jsonb
);

create table portfolio_snapshots (
    id bigserial primary key,
    taken_at timestamptz,
    total_usd double precision,
    cash_usd double precision,
    note text
);

create table runs (
    id bigserial primary key,
    job text,
    started_at timestamptz,
    finished_at timestamptz,
    status text,
    error text,
    stats jsonb
);

create index signals_strategy_created_at on signals (strategy, created_at desc);
create index signals_status on signals (status);
create index pool_snapshots_pool_address_taken_at on pool_snapshots (pool_address, taken_at desc);
create index positions_status on positions (status);
create index positions_mode on positions (mode);
