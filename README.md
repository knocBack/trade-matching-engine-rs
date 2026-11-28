# trade-rs

A deterministic limit order book matching engine in Rust, with an HTTP order API and a
WebSocket market-data feed. Strict price-time priority, integer prices, and one writer thread
that owns every book.

[![CI](https://github.com/knocBack/trade-matching-engine-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/knocBack/trade-matching-engine-rs/actions/workflows/ci.yml)

## Overview

- **Central limit order book.** Limit, market and cancel commands across a fixed set of
  symbols. Orders match by best price first, then oldest first at a price (price-time
  priority). A trade happens at the resting order's price.
- **Deterministic.** The matching core has no I/O, clocks, threads or randomness: the order of
  commands is its only notion of time. The same command tape produces byte-identical event
  output on every replay, in a fresh process, which is checked in tests.
- **Single-writer.** One engine thread owns all books. Other threads send it commands over a
  bounded queue; nothing is shared, so there are no locks around the book and no races over
  who fills first ([ADR-0003](docs/adr/0003-concurrency-model.md)).
- **Exact arithmetic.** Prices are `i64` ticks and quantities are `u64` base units; no floating
  point anywhere in matching ([ADR-0004](docs/adr/0004-fixed-point-prices.md)).
- **Self-trade prevention.** If an incoming order meets a resting order from the same owner,
  the resting order is cancelled and matching continues with the incoming remainder.
- **Bounded by design.** The HTTP adapter rejects with `503` instead of queueing without limit,
  and a WebSocket subscriber that falls behind is disconnected instead of buffered forever.

Status: milestones M0–M4 are done (order book, replay, HTTP, WebSocket feed). Persistence,
a simulator workload and deployment are next; see the [roadmap](#roadmap).

## Architecture

```mermaid
flowchart LR
    C["HTTP clients<br/>POST /orders · DELETE /orders/:id · GET /book"] --> A
    subgraph P["trade-http process"]
        A["HTTP adapter<br/>hyper + tokio<br/>in-flight limit 512"] -->|"try_send, never waits"| Q[("bounded command queue<br/>capacity 256")]
        Q --> E["engine thread<br/>sole owner of every book<br/>assigns command index"]
        E -->|"event batch (oneshot)"| A
        E -->|"top-N L2 + trade + BBO,<br/>per-symbol sequence"| R[("per-symbol ring<br/>1,024 events")]
        R --> W["WebSocket tasks<br/>one symbol per connection"]
    end
    A -.->|"503 when full"| C
    W --> S["subscribers<br/>trade ticks · BBO · L2"]
```

| Crate | Role |
|---|---|
| [`crates/orderbook`](crates/orderbook) | The matching core: `OrderBook` (one symbol) and `MultiSymbolBook` (a fixed registry of independent books). Synchronous, no I/O. |
| [`crates/replay`](crates/replay) | The `Engine` command-in/events-out loop, the command and event tape formats, and the `trade-replay` binary for offline deterministic replay. |
| [`crates/http`](crates/http) | The `trade-http` server: bounded HTTP/1.1 order API and the WebSocket market-data feed. |

Inside a book, each side is a `BTreeMap` of price levels, each level is a FIFO `VecDeque` of
resting orders, and a `HashMap` finds an order's level for cancels
([ADR-0002](docs/adr/0002-book-data-structure.md)). The engine thread publishes each command's
events to the market-data ring; JSON encoding and socket writes happen in separate tasks, off
the engine thread. Full wire formats are in [docs/HTTP.md](docs/HTTP.md) and
[docs/requirements/M4.md](docs/requirements/M4.md).

## Results

Measured on 2026-11-28 on an Apple M1 (8 logical CPUs, 16 GiB, macOS 15.7.3), rustc 1.87.0,
release profile. The machine was a shared workstation, not an isolated benchmark host, and the
numbers move by tens of percent between runs. The complete method, raw output and caveats are
in [docs/benchmarks/RESULTS.md](docs/benchmarks/RESULTS.md).

| What | Result | Command |
|---|---|---|
| One limit order fills one resting order (raw book) | ~0.16 µs (book dropped outside the timer), ~0.22 µs (included) | `cargo bench -p trade-orderbook --bench orderbook` |
| Limit order sweeps 10 price levels (raw book) | ~1.1 µs (1.0–1.3 µs across runs) | same |
| One match through the replay engine loop (builds event records) | ~0.44 µs | `cargo bench -p trade-replay --bench replay` |
| Cancel from a level 1,000+ orders deep | 4.5–6.3 µs (linear scan; see limitations) | `cargo bench -p trade-orderbook --bench orderbook` |
| Mixed order flow, one thread, ~2,000 resting orders | 7.1–7.5 M orders/s median; per-command p50 125 ns, p99 417 ns, p99.9 1.3–1.6 µs | `cargo bench -p trade-orderbook --bench order_flow` |
| HTTP, loopback, k6 on the same host, 4 symbols, ≤ 10,000 orders/s | every request `200`; p50 0.05–0.2 ms, p99 0.5–1.0 ms | `loadtest/run.sh <dir> 1000 5000 10000` |
| HTTP, 15,000 orders/s offered | no errors in two of three runs; p99 2.5 ms and 4.6 ms (6.9 ms in a run overlapping heavy host load) | `loadtest/run.sh <dir> 15000` |
| HTTP, 20,000 orders/s offered | degraded: p99 23 ms, queue full, connection limit hit | `loadtest/run.sh <dir> 20000` |
| HTTP + 8 WebSocket subscribers, 500 orders/s for 120 s | p90 0.9455 ms, 0 errors, no subscriber disconnects (recorded 2026-09-29, not re-run) | [M4 evidence](docs/evidence/M4/baseline-2026-09-29/README.md) |

The first four rows time the library in-process and are not request latency: the HTTP rows
include parsing, queueing, JSON and the loopback socket. The mixed-flow throughput is a single
thread with no I/O, so it is an upper bound on what the engine can do, not what the server
delivers. The HTTP numbers are limited by the HTTP layer, k6 competing for the same cores and
the default limits (queue 256, 1,024 connections), not by matching.

Not claimed: a maximum throughput, results from a separate load-generator machine, WebSocket
capacity, persistence, or scaling beyond one process. The long-term target of sustained
15,000–20,000 orders/s with p99 under 5 ms is a goal; it was met at 15,000/s in two of three
runs and not at 20,000/s.

## Run it

```sh
# Test (27 tests: property tests against an independent model, golden replay bytes, HTTP, WebSocket)
cargo test --workspace

# Benchmarks
cargo bench -p trade-orderbook --bench orderbook -p trade-replay --bench replay   # Criterion
cargo bench -p trade-orderbook --bench order_flow -- --json /tmp/order_flow.json   # throughput + percentiles

# Run the server
cargo run --release -p trade-http -- --symbols A,B,C,D

# Send orders
curl -sS localhost:8080/orders -H 'Content-Type: application/json' \
  -d '{"type":"limit","symbol":"A","order_id":1,"owner_id":7,"side":"sell","price_ticks":100,"quantity":10}'
curl -sS localhost:8080/orders -H 'Content-Type: application/json' \
  -d '{"type":"limit","symbol":"A","order_id":2,"owner_id":8,"side":"buy","price_ticks":100,"quantity":4}'
curl -sS 'localhost:8080/book?symbol=A'
curl -sS -X DELETE 'localhost:8080/orders/1?symbol=A'

# Market data: WebSocket upgrade on GET /market-data?symbol=A
# with subprotocol trade-rs.market-data.v1 (first frame is an L2 snapshot)

# Load test the HTTP path (needs k6)
cargo build --release -p trade-http
loadtest/run.sh /tmp/k6-out 1000 5000 10000 15000
python3 loadtest/summarize.py /tmp/k6-out

# Replay a command tape offline; the output is byte-identical every run
cargo run --release -p trade-replay -- \
  crates/replay/tests/fixtures/prevention-continuation.commands.jsonl /tmp/events.jsonl
```

CI runs `cargo fmt --check`, `cargo clippy -D warnings` and `cargo test --workspace` on every
pull request.

## Design decisions and limitations

Decisions are written up as [architecture decision records](docs/adr/) with the options that
were rejected:

| Decision | Why | ADR |
|---|---|---|
| Rust | No garbage collector and explicit ownership make the single-writer rule something the compiler enforces. A learning choice as much as a performance one; Go was not ruled out as fast enough. | [0001](docs/adr/0001-rust-over-go.md) |
| `BTreeMap` of levels, `VecDeque` per level | Shortest path to a correct book. Cancel is the known cost. | [0002](docs/adr/0002-book-data-structure.md) |
| One writer thread, bounded queue | Price-time priority is a total order, so parallel writers would make fills depend on thread scheduling. | [0003](docs/adr/0003-concurrency-model.md) |
| Integer ticks | Equality at a price level must be exact. | [0004](docs/adr/0004-fixed-point-prices.md) |
| Agents as ordinary clients | The simulator talks to the engine over the same API as anyone else. | [0005](docs/adr/0005-abides-as-clients.md) |
| One process before any cluster | Add infrastructure only when a measurement asks for it. | [0006](docs/adr/0006-monolith-first.md) |
| Many symbols, one engine thread | Books are isolated now, so splitting by symbol later does not change them. | [0007](docs/adr/0007-multi-symbol-single-thread.md) |

Known limitations:

- **Cancel scans its price level.** It is O(orders at that level): about 0.2 µs when the level
  holds one order and 4.5–6.3 µs at 1,024. A linked-list or arena design would make it O(1);
  that is deferred until a measurement shows it matters.
- **One thread for every symbol.** One busy symbol slows the others. Sharding by symbol is
  possible because books never touch each other, but it is not built.
- **In memory only.** There is no persistence or journal; a restart starts with empty books.
- **Narrow order model.** Limit (good until cancelled), market and cancel. No order modify,
  immediate-or-cancel, fill-or-kill, stop orders or auctions. The symbol set is fixed at start.
- **Per-command work on the engine thread.** Each successful command also builds a top-N L2
  snapshot and publishes to the market-data ring before the next command runs.
- **No authentication or TLS** on the HTTP adapter; it listens on loopback by default.
- **The feed is not a replay service.** A gap or a slow subscriber ends the connection; the
  recovery path is to reconnect and read a fresh initial snapshot.
- **Benchmarks are single-machine, co-located and noisy.** See the results page for scope.

## Roadmap

Each step ships something that works and is measured before the next is added
([docs/ROADMAP.md](docs/ROADMAP.md)).

| | Milestone | State |
|---|---|---|
| M0 | Workspace and CI | done |
| M1 | Multi-symbol order book with property tests | done |
| M2 | Engine loop and deterministic offline replay | done |
| M3 | Bounded HTTP order API and first load baseline | done |
| M4 | WebSocket market-data feed | done |
| M5a/b | Simulated agent workload with stage timestamps; latency histograms with attribution | next |
| M6 | Asynchronous PostgreSQL persistence off the matching thread | planned |
| M7 | Containers and a small single-node Kubernetes deployment | planned |
| M8 | Load from a separate machine | planned |
| M9 | Journal, snapshots and replay-based recovery | planned |

## Documentation

[docs/HTTP.md](docs/HTTP.md) HTTP API, limits and flags ·
[docs/requirements/M4.md](docs/requirements/M4.md) WebSocket v1 contract ·
[docs/benchmarks/RESULTS.md](docs/benchmarks/RESULTS.md) measured results ·
[docs/BENCHMARK.md](docs/BENCHMARK.md) baseline definitions ·
[docs/adr/](docs/adr/) decisions ·
[docs/DELIVERY.md](docs/DELIVERY.md) how changes are reviewed and merged ·
[docs/RESOURCES.md](docs/RESOURCES.md) source material ·
[docs/reference/](docs/reference/) PRD and ABIDES papers
