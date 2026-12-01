# Measured results, 2026-11-28

Raw output is in [`results/2026-11-28/`](results/2026-11-28/). Older evidence stays where it
was recorded: [M2](M2.md), [M3 baseline](../evidence/M3/baseline-2026-09-26/README.md) and
[M4 baseline](../evidence/M4/baseline-2026-09-29/README.md).

## Machine and toolchain

| | |
|---|---|
| Host | Apple M1, 8 logical CPUs, 16 GiB RAM, macOS 15.7.3 (arm64) |
| Rust | rustc 1.87.0 (17067e9ac 2025-05-09), LLVM 20.1.1, edition 2024 |
| Cargo profile | `bench` / `release` defaults (opt-level 3, no LTO, no CPU-specific flags) |
| Code under test | `7ef097b` (main) plus the benchmark additions in this change; no engine code changed |
| k6 | v1.4.2 |
| Host state | A shared developer workstation: browsers and other build jobs were running. One-minute load average was 3–9 during the runs below and about 30 during one k6 repeat (marked). No CPU pinning, no power or thermal control. Treat every number as "this machine, this afternoon". |

`cargo test --workspace`: 27 tests passed, 0 failed
([summary](results/2026-11-28/cargo-test-summary.txt)).

## 1. Engine in isolation (Criterion, in-process)

Command: `cargo bench -p trade-orderbook --bench orderbook -p trade-replay --bench replay`
(full output: [criterion.txt](results/2026-11-28/criterion.txt)). Each figure is the Criterion
point estimate (middle of its interval) from one run. Repeating the whole suite gave values
within roughly ±30% for the same benchmark (the cancel benchmarks on deep levels varied more),
so do not read differences under about 30% as real.

| Benchmark | Time | What it measures |
|---|---:|---|
| `direct/limit_match/full_one_maker` | 217 ns | Limit order fills one resting order. Includes dropping the book and the outcome. |
| `direct/limit_match_drop_excluded/full_one_maker` | 157 ns | Same, with the book dropped outside the timed region. |
| `direct/limit_match/partial_maker` | 196 ns | Limit order partly fills one resting order. |
| `direct/limit_match/sweep_10_levels` | 1.26 µs | Limit order walks 10 price levels, 10 fills. |
| `direct/resting_limit/new_level` | 157 ns | Non-crossing limit order opens a new price level. |
| `direct/cancel/depth_1/0` | 211 ns | Cancel the only order at a level. |
| `direct/cancel/depth_1024/{0,512,1023}` | 4.5–6.3 µs | Cancel from a level 1,024 orders deep (linear scan, see ADR-0002). |
| `router/dispatch_drop_excluded/one_maker_match/{1,64,1024}` | 250 / 276 / 332 ns | Same match through `MultiSymbolBook` with 1, 64, 1,024 symbols. |
| `engine/one_maker_fill` (`trade-replay`) | 438 ns | One match through the replay `Engine`: adds command index and materialised event records. |
| `codec/decode_two_commands` | 3.86 µs | Decode a two-command tape. |
| `replay/end_to_end_memory_two_commands` | 5.54 µs | Decode, execute and encode a two-command tape in memory. |

### Which number is "per match"? (the 189 ns versus 336–384 ns question)

Both figures were true of different things, and neither can be traced to a recorded run:

- **Not found in the repo.** `189` appears in no file on any branch. The résumé line
  ("~189 ns per one-maker match, ~0.92 µs ten-level sweep") has no stored output behind it.
- **336–384 ns** is in [M2.md](M2.md). It is `engine/one_maker_fill`, the `trade-replay` engine
  loop, which also builds the event records. Measured now: **438 ns** (earlier runs today:
  424 and 465 ns). It was taken with `sample_size 10` and 10 ms of measurement, so it is a
  rougher estimate than the full-length runs here.
- **The raw book** (`trade_orderbook::OrderBook::execute`) is the cheaper surface. Today's
  one-maker limit match is **157 ns** with the drop excluded and **217 ns** with it included
  (range across runs today: 152–219 ns). A "189 ns" figure sits inside that range, so it is
  plausible for this surface but is not reproducible as a single number. The ten-level sweep
  was 1.0–1.3 µs across today's runs, never as low as 0.92 µs at the point estimate.

Current, defensible statement: **about 0.2 µs per one-maker match on the raw book, about
0.4 µs through the replay engine loop, about 1.1 µs for a ten-level sweep**, on this machine.
These are library timings, not request latency.

### A measurement artefact worth knowing

`router/dispatch/*` and `direct/cancel/*` use `iter_batched`, which drops the book inside the
timed region. For the router that makes the time grow with symbol count (242 ns, 2.9 µs,
34 µs for 1, 64, 1,024 symbols) because it is tearing down N books, not because dispatch is
O(N): dispatch is one `HashMap` lookup. The `*_drop_excluded` benchmarks added here use
`iter_batched_ref` and show 250 ns, 276 ns, 332 ns for the same three sizes. The original
benchmarks are unchanged so older numbers stay comparable.

## 2. Sustained mixed order flow (single thread, no I/O)

Command: `cargo bench -p trade-orderbook --bench order_flow -- --json out.json`
([run 1](results/2026-11-28/order_flow-run1.json), [run 2](results/2026-11-28/order_flow-run2.json),
[run 3](results/2026-11-28/order_flow-run3.json)). Source: `crates/orderbook/benches/order_flow.rs`.

Workload: one `OrderBook`, one thread, 1,000,000 commands from a fixed-seed generator. About
50% limit orders (almost all rest), 8% market orders, 43% cancels, around 125,000 fills. Prices
within ±30 ticks of 10,000, 64 owners (so self-trade prevention fires occasionally), cancels
always target a live order, and cancels are forced once 2,000 orders rest, so the book holds a
steady ~2,000 resting orders across ~60 price levels. Every replay's final book must equal the
generator's shadow book, so each run also checks determinism.

| | Run 1 | Run 2 | Run 3 |
|---|---:|---:|---:|
| Throughput, median of 7 runs (orders/s) | 7.15 M | 7.27 M | 7.46 M |
| Throughput, min – max of 7 runs | 5.7 – 8.0 M | 5.3 – 7.8 M | 4.2 – 7.8 M |
| Per-command latency p50 | 125 ns | 125 ns | 125 ns |
| p90 | 208 ns | 208 ns | 208 ns |
| p99 | 417 ns | 417 ns | 417 ns |
| p99.9 | 1.58 µs | 1.25 µs | 1.33 µs |
| max | 378 µs | 231 µs | 412 µs |

Caveats: `Instant` on Apple Silicon ticks every ~41.7 ns, so every latency above is quantised to
that step (125 ns is three ticks); the empty-loop timer floor is 0–42 ns at p99. Latency covers
`execute` plus dropping the returned outcome, but not building the command. The max is
operating-system scheduling noise on a busy machine, not engine behaviour. The low end of each
throughput range is the shared host stealing time.

## 3. Through the HTTP path (k6, loopback)

Script: [`loadtest/k6-orders.js`](../../loadtest/k6-orders.js); runner:
[`loadtest/run.sh`](../../loadtest/run.sh); summary table:
`python3 loadtest/summarize.py <dir>`. The runner starts a fresh release `trade-http` per rate
with default limits (`--queue-capacity 256`, `--in-flight 512`, `--connections 1024`, symbols
`A,B,C,D`) and drives an open-loop constant arrival rate: 5 s warm-up, then 20 s measured.
Every request is an order command (limit sell, limit buy that fills, resting limit buy, cancel
of that resting order), so requests/s equals order commands/s. k6 and the server share the
same 8 cores. Server counters show no lost commands in any stage: commands admitted equals
commands completed, and abnormal engine exits are zero.

Command: `loadtest/run.sh <dir> 1000 2000 5000 10000 15000 20000 30000`
([ramp](results/2026-11-28/k6/ramp/)).

| Offered /s | Completed /s | p50 | p90 | p99 | p99.9 | Errors / overload / dropped |
|---:|---:|---:|---:|---:|---:|---|
| 1,000 | 1,000 | 0.22 ms | 0.31 ms | 0.50 ms | 2.0 ms | none |
| 2,000 | 2,000 | 0.13 ms | 0.20 ms | 0.55 ms | 1.6 ms | none |
| 5,000 | 5,000 | 0.06 ms | 0.08 ms | 0.60 ms | 1.9 ms | none |
| 10,000 | 10,000 | 0.05 ms | 0.13 ms | 0.73 ms | 2.8 ms | none |
| 15,000 | 15,000 | 0.06 ms | 0.27 ms | 2.46 ms | 12.1 ms | none |
| 20,000 | 19,649 | 0.08 ms | 0.95 ms | 23.2 ms | 109 ms | 4,258 failed (4,257 rejected at the connection limit), 1 × 503, 7,021 dropped by k6 |
| 30,000 | 23,098 | 0.63 ms | 20.0 ms | 49.4 ms | 80 ms | 202,018 failed, 282 × 503, 138,343 dropped |

Repeats of the stages that matter:

| Offered /s | Quiet repeat ([load avg ~6](results/2026-11-28/k6/repeat-quiet/)) | Repeat under heavy host load ([load avg 20–30](results/2026-11-28/k6/repeat-host-loaded/)) |
|---:|---|---|
| 5,000 | p99 0.57 ms, no errors | not run |
| 10,000 | p99 0.95 ms, no errors | p99 1.05 ms, p99.9 57 ms, 193 × 503 (queue filled) |
| 15,000 | p99 4.55 ms, no errors | p99 6.88 ms, no 503s, 943 iterations dropped by k6 |

What this supports:

- Up to 10,000 order commands/s offered, the server answered every request with HTTP 200 and
  p99 stayed near 1 ms, except in the run that overlapped heavy load on the host.
- 15,000/s is at the edge on this setup: p99 was 2.5 ms and 4.6 ms in the two quiet runs and
  6.9 ms in the loaded one.
- At 20,000/s with default limits the run degraded: the queue reached its cap of 256 and the
  server's 1,024-connection limit rejected 4,257 connections as k6 added virtual users. The
  engine itself is not the limit here (section 2 shows it matching millions of orders/s in
  process); the HTTP layer, the generator on the same cores, and the default limits are.

What it does not support: a maximum-throughput figure, a statement about a separate load
generator machine, or any WebSocket capacity claim. The M4 feed was last measured at 500
commands/s with 8 subscribers (p90 0.9455 ms, no disconnects) and was not re-run here.

The long-term PRD budget (sustained 15,000–20,000 orders/s, sub-millisecond median, p99 under
5 ms) is a goal. On this machine the median is well under 1 ms at every stage up to 15,000/s,
p99 was under 5 ms at 15,000/s in two of three runs, and the 20,000/s stage did not meet it.

## Reproduce

```sh
cargo test --workspace
cargo bench -p trade-orderbook --bench orderbook -p trade-replay --bench replay
cargo bench -p trade-orderbook --bench order_flow -- --json /tmp/order_flow.json
cargo build --release -p trade-http
loadtest/run.sh /tmp/k6-out 1000 5000 10000 15000 20000
python3 loadtest/summarize.py /tmp/k6-out
```
