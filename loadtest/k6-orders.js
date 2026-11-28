import http from 'k6/http';
import exec from 'k6/execution';
import { Counter } from 'k6/metrics';

// Order-command-only load for trade-http: one constant-arrival-rate stage (open loop)
// with a short warm-up scenario followed by the measured scenario. Every request is an
// order command (POST /orders or DELETE /orders/{id}); there are no GET /book reads, so
// requests/s equals order commands/s. Derived from the earlier max-QPS ramp script, with
// cancels that always target a live resting order (that script produced ~25% 404s).
//
// Per-VU cycle of four commands, symbol fixed per VU (A..D round-robin):
//   0. limit sell @100 q1   (rests, or fills a buyer left by another VU)
//   1. limit buy  @100 q1   (fills a resting sell, or rests)
//   2. limit buy  @90  q1   (never crosses, rests)
//   3. DELETE the order from step 2 (always live)
// Sell and buy use different owner ids so self-trade prevention does not trigger.

const BASE = __ENV.BASE_URL || 'http://127.0.0.1:8080';
const SYMBOLS = ['A', 'B', 'C', 'D'];
const RATE = Number(__ENV.RATE || 1000);
const WARMUP = Number(__ENV.WARMUP_SECONDS || 5);
const DURATION = Number(__ENV.DURATION_SECONDS || 20);
const VUS = Math.min(Math.max(Math.floor(RATE / 20), 20), 500);

http.setResponseCallback(http.expectedStatuses(200));

const common = {
  executor: 'constant-arrival-rate',
  rate: RATE,
  timeUnit: '1s',
  preAllocatedVUs: VUS,
  maxVUs: Math.min(Math.max(RATE, 100), 2000),
  gracefulStop: '2s',
  exec: 'run',
};

export const options = {
  scenarios: {
    warmup: { ...common, duration: `${WARMUP}s` },
    measure: { ...common, duration: `${DURATION}s`, startTime: `${WARMUP}s` },
  },
  summaryTrendStats: ['avg', 'min', 'med', 'p(90)', 'p(95)', 'p(99)', 'p(99.9)', 'max'],
  thresholds: {
    // Declared only so k6 reports these tagged sub-metrics in --summary-export.
    'http_req_duration{scenario:measure}': ['p(99)<60000'],
    'http_req_failed{scenario:measure}': ['rate<=1'],
    'http_reqs{scenario:measure}': ['count>=0'],
    'dropped_iterations{scenario:measure}': ['count>=0'],
    'status_200{scenario:measure}': ['count>=0'],
    'status_503{scenario:measure}': ['count>=0'],
    'status_other{scenario:measure}': ['count>=0'],
  },
};

const status200 = new Counter('status_200');
const status503 = new Counter('status_503');
const statusOther = new Counter('status_other');

let step = 0;
let restingBuy = 0;

function post(symbol, id, owner, side, price) {
  return http.post(
    `${BASE}/orders`,
    JSON.stringify({
      type: 'limit', symbol, order_id: id, owner_id: owner, side,
      price_ticks: price, quantity: 1,
    }),
    { headers: { 'Content-Type': 'application/json' } },
  );
}

export function run() {
  const vu = exec.vu.idInInstance;
  const symbol = SYMBOLS[vu % SYMBOLS.length];
  const id = vu * 1000000000 + step;
  const phase = step % 4;
  let res;
  if (phase === 0) res = post(symbol, id, vu * 2, 'sell', 100);
  else if (phase === 1) res = post(symbol, id, vu * 2 + 1, 'buy', 100);
  else if (phase === 2) {
    restingBuy = id;
    res = post(symbol, id, vu * 2 + 1, 'buy', 90);
  } else {
    res = http.del(`${BASE}/orders/${restingBuy}?symbol=${symbol}`);
  }
  step += 1;

  if (res.status === 200) status200.add(1);
  else if (res.status === 503) status503.add(1);
  else statusOther.add(1);
}
