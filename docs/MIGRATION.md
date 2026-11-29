# Migrating from the Python `defi` package

The Rust crate keeps the same math but changes the data layer. There are no
Python bindings; `import defi` no longer works.

| Python | Rust | Why |
|---|---|---|
| `dft.iloss(0.8)` → `"-0.62%"` | `math::impermanent_loss(Ratio::new(0.8)?)` → `Pct` | Numbers are no longer returned as strings; format at the edge |
| `dft.iloss(1.6, numerical=True)` | `impermanent_loss(...).get()` | The `numerical` flag is gone |
| `dft.compare(...)` returns strings | `math::compare(&CompareInput)` returns `Pct` fields + `Strategy` | Typed result |
| `getProtocols()` returns a DataFrame indexed by name | `Defi::protocols() -> Vec<Protocol>` | No DataFrame; sort/filter explicitly |
| `getProtocol(name)` returns `(dict, DataFrame)` | `Defi::protocol(slug) -> ProtocolDetail { meta, tvl }` | Typed pair |
| `getChart()` uses `/charts` | `chain_tvl()` uses `/v2/historicalChainTvl` | `/charts` double counts liquid staking; values differ ~2x. Use `legacy_charts()` for the old number |
| `geckoPrice` accepts comma strings | `Defi::price(&[CoinId], &[Currency])` | No string parsing inside the library |
| `geckoHistorical(id, days='max')` | `history(&HistoryRequest)` | `days='max'` is a 401 on free CoinGecko; >365 days needs Alchemy |
| `getGeckoIDs()` loops 20 pages | `coin_ids()` calls `/coins/list` once (21k ids) | Keyless CoinGecko is ~5 requests/minute |
| `farmSimulate()` | **removed** | Bugs: reward cumsum offset, `abs()` hides IL sign, statistics include helper columns. Rebuild separately if needed |
| `pcsSummary()` + `pcsTokens()` | `dex_tokens()` | Same DexPaprika search; one function |
| `pcsPairs()` | `dex_pools()` | Field names change; base/quote volume split is not available free |
| `pcsTokenInfo('cake')` | `resolve_token()` then `dex_token()` | Symbol lookup is restricted to the curated list; duplicates error |
| `pcsPairInfo('cake','bnb')` | `dex_pair(address, address)` | V2 only, on-chain; V3/stable return `UnsupportedPool` |
| `iloss_simulate()` returns `(value, il)` and a 3D plot | `math::iloss_surface()` returns a grid + point; CLI can write CSV/PNG | No blocking plot; 100×100 grid instead of 90,000 rows |
| `plt.show()` | nothing | Rendering is opt-in (`--grid`, `--png` with the `plot` feature) |

## Behaviour changes worth knowing

1. **`getChart` default changes the number.** `/v2/historicalChainTvl` excludes
   double counting; `/charts` is roughly twice as large. This is intentional.
2. **Symbols are dangerous and now fail loudly.** `CAKE` can be deployed by
   anyone, and the curated list already contains duplicate `DEXE`/`HERO`
   entries. Use contract addresses in scripts.
3. **One vendor per response.** Data from two vendors is never merged inside a
   single series or price call.
4. **Rate limits are enforced.** CoinGecko keyless allows about 5 requests per
   minute; the client waits instead of hammering and failing.
5. **Errors are typed.** Missing keys exit 3, exhausted retries exit 4. Vendor
   responses that are malformed (bad hex, bad timestamp, non-numeric price)
   surface as `Error::Data`, not as a configuration error.
6. **`price_BNB` is derived, not fetched.** The free DexPaprika feed has no BNB
   price, so it is computed as `price_usd / BNB price`; `null` if BNB is
   unavailable. Address-only lookups still leave symbol/name empty.
