#!/usr/bin/env bash
# Steps the offered order-command rate against a fresh trade-http release server per rate.
# Usage: loadtest/run.sh <output-dir> [rate ...]   (default rates below)
# Writes <output-dir>/rate-<N>.k6.json (k6 summary) and rate-<N>.server.json (final server
# counters), plus env.txt. Requires k6 and a release build:  cargo build --release -p trade-http
set -euo pipefail

out=${1:?usage: run.sh <output-dir> [rate ...]}
shift || true
rates=("$@")
[ ${#rates[@]} -gt 0 ] || rates=(1000 2000 5000 10000 15000 20000 30000)

root=$(cd "$(dirname "$0")/.." && pwd)
server="$root/target/release/trade-http"
mkdir -p "$out"
{
  date -u
  uptime
  sw_vers
  sysctl -n machdep.cpu.brand_string hw.ncpu hw.memsize
  rustc -vV
  k6 version
  git -C "$root" rev-parse HEAD
} > "$out/env.txt" 2>&1

for rate in "${rates[@]}"; do
  "$server" --listen 127.0.0.1:8080 --symbols A,B,C,D > "$out/rate-$rate.server.out" 2> "$out/rate-$rate.server.err" &
  pid=$!
  sleep 1
  echo "load average before rate $rate: $(uptime | sed 's/.*load averages*: //')" >> "$out/env.txt"
  RATE=$rate k6 run --quiet --summary-export "$out/rate-$rate.k6.json" "$root/loadtest/k6-orders.js" \
    > "$out/rate-$rate.k6.txt" 2>&1 || true
  kill -TERM "$pid"
  wait "$pid" || true
  tail -n 1 "$out/rate-$rate.server.out" > "$out/rate-$rate.server.json"
  echo "rate $rate done"
done
