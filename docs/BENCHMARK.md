# M3 benchmark baseline

The qualifying three-run release-profile loopback evidence in
[`evidence/M3/baseline-2026-09-26`](evidence/M3/baseline-2026-09-26/README.md)
is the current M3 baseline. It is not a service-level promise or the later PRD
capacity budget.

## Current co-located baseline

- **Offered order-command HTTP rate:** 500 requests per second. RPS and QPS are
  aliases here.
- **Latency:** client-observed HTTP-wall p90 at or below one second.

The rate is offered load, not an assertion that every offered request is accepted.
The definition deliberately does not mandate an order mix, warm-up duration,
transport protocol, binary-heap identity, or a zero-rejection policy.

## Exploratory probes

M3 may separately label 100K-500K offered requests per second as
**exploratory probes**. They are not current pass thresholds, acceptance criteria, or
capacity promises.

## Canonical evidence

The canonical evidence records observed client HTTP-wall and load-generator results
for the current baseline. Overload handling is assessed separately: an overload
rejection must be immediate and non-waiting, without this document selecting an HTTP
response status.

## M4 WebSocket comparison evidence

[`evidence/M4/baseline-2026-09-29`](evidence/M4/baseline-2026-09-29/README.md)
records the first release-profile, loopback/co-located M4 comparison: the same 500
offered order-command requests/s fixture with eight healthy WebSocket subscribers at
the default 1,024-event ring capacity. It completed every HTTP command with zero
errors and overload, held HTTP-wall p90 to 0.945500 ms, and delivered contiguous
sequences without reader disconnect or resync. It met the carried one-second HTTP
p90 threshold at the agreed offered rate. It establishes neither maximum QPS nor a
WebSocket capacity claim.

## Current measured results

[`benchmarks/RESULTS.md`](benchmarks/RESULTS.md) records the 2026-11-28 engine microbenchmarks,
sustained order-flow throughput and the k6 order-command ramp through the HTTP path, with the
machine, toolchain and exact commands. The k6 ramp there is the first measurement above the
500 offered commands/s baseline; it is still co-located loopback evidence, not a capacity
promise.
