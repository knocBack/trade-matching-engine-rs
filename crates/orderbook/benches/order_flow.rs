//! Sustained mixed order-flow throughput and per-command latency percentiles.
//!
//! The Criterion suite in `orderbook.rs` times one command against a hand-built book.
//! This target answers a different question: how many commands per second does one
//! `OrderBook` sustain on a realistic limit/market/cancel mix, and what is the
//! per-command latency distribution on a book that is already populated?
//!
//! Method:
//! 1. A fixed-seed generator builds the command stream against a shadow book. It tracks live
//!    orders so every cancel targets a resting order, and forces cancels once the book holds
//!    `TARGET_DEPTH` orders, which keeps depth roughly steady instead of growing.
//! 2. Throughput: the stream is replayed `RUNS` times on a fresh book with one timer around
//!    the whole loop. Each run's final snapshot must equal the shadow book's (determinism).
//! 3. Latency: each command is timed individually (execute plus dropping its outcome) and
//!    the first tenth is discarded as book fill. `Instant` on Apple Silicon ticks at 24 MHz
//!    (about 41.7 ns), so percentiles are quantised; `timer floor` reports the empty-loop cost.
//!
//! Run: `cargo bench -p trade-orderbook --bench order_flow -- --json <path>`

use std::collections::HashMap;
use std::hint::black_box;
use std::time::Instant;
use trade_orderbook::{
    BookSnapshot, Command, Disposition, Effect, OrderBook, OrderId, OwnerId, PriceTicks, Quantity,
    Side, Symbol,
};

const COMMANDS: usize = 1_000_000;
const RUNS: usize = 7;
const LATENCY_PASSES: usize = 3;
const SEED: u64 = 0x9E37_79B9_7F4A_7C15;
const MID: i64 = 10_000;
const OWNERS: u64 = 64;
const TARGET_DEPTH: usize = 2_000;

/// xorshift64*: deterministic, dependency-free.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    fn between(&mut self, low: i64, high: i64) -> i64 {
        low + self.below((high - low + 1) as u64) as i64
    }
}

#[derive(Default)]
struct Mix {
    limits: u64,
    markets: u64,
    cancels: u64,
    fills: u64,
    stp_cancels: u64,
    limits_that_rested: u64,
    depth_sum: u64,
}

/// Resting orders the generator tracks so every cancel targets a live order and the
/// book stays near `TARGET_DEPTH` instead of growing without bound.
#[derive(Default)]
struct Live {
    remaining: HashMap<u64, u64>,
    pool: Vec<u64>,
}

impl Live {
    fn rest(&mut self, id: u64, quantity: u64) {
        self.remaining.insert(id, quantity);
        self.pool.push(id);
    }

    fn fill(&mut self, id: u64, quantity: u64) {
        if let Some(left) = self.remaining.get_mut(&id) {
            *left -= quantity;
            if *left == 0 {
                self.remaining.remove(&id);
            }
        }
    }

    /// Removes and returns a uniformly random live order; stale pool entries are skipped.
    fn take(&mut self, rng: &mut Rng) -> Option<u64> {
        while !self.pool.is_empty() {
            let index = rng.below(self.pool.len() as u64) as usize;
            let id = self.pool.swap_remove(index);
            if self.remaining.remove(&id).is_some() {
                return Some(id);
            }
        }
        None
    }
}

fn symbol() -> Symbol {
    Symbol::new("XYZ")
}

fn generate() -> (Vec<Command>, BookSnapshot, Mix) {
    let mut rng = Rng(SEED);
    let mut shadow = OrderBook::new(symbol());
    let mut live = Live::default();
    let mut commands = Vec::with_capacity(COMMANDS);
    let mut mix = Mix::default();
    let mut next_id = 1_u64;
    while commands.len() < COMMANDS {
        let roll = rng.below(100);
        let side = if rng.below(2) == 0 {
            Side::Buy
        } else {
            Side::Sell
        };
        let owner = OwnerId(1 + rng.below(OWNERS));
        let cancel_target = if roll < 25 || live.remaining.len() >= TARGET_DEPTH {
            live.take(&mut rng)
        } else {
            None
        };
        let command = if let Some(id) = cancel_target {
            Command::Cancel {
                symbol: symbol(),
                order_id: OrderId(id),
            }
        } else if roll < 35 {
            next_id += 1;
            Command::Market {
                symbol: symbol(),
                order_id: OrderId(next_id),
                owner_id: owner,
                side,
                quantity: Quantity(rng.between(1, 5) as u64),
            }
        } else {
            next_id += 1;
            let price = match side {
                Side::Buy => MID + rng.between(-30, 1),
                Side::Sell => MID + rng.between(-1, 30),
            };
            Command::Limit {
                symbol: symbol(),
                order_id: OrderId(next_id),
                owner_id: owner,
                side,
                limit_price: PriceTicks(price),
                quantity: Quantity(rng.between(1, 10) as u64),
            }
        };
        let outcome = shadow
            .execute(command.clone())
            .expect("generator only emits valid commands");
        for effect in &outcome.effects {
            match effect {
                Effect::Fill(trade) => {
                    mix.fills += 1;
                    live.fill(trade.maker_order_id.0, trade.quantity.0);
                }
                Effect::RestingMakerCancelled { maker_order_id, .. } => {
                    mix.stp_cancels += 1;
                    live.remaining.remove(&maker_order_id.0);
                }
            }
        }
        match &command {
            Command::Limit { order_id, .. } => {
                mix.limits += 1;
                if let Disposition::Resting { remaining } = outcome.disposition {
                    mix.limits_that_rested += 1;
                    live.rest(order_id.0, remaining.0);
                }
            }
            Command::Market { .. } => mix.markets += 1,
            Command::Cancel { .. } => mix.cancels += 1,
        }
        mix.depth_sum += live.remaining.len() as u64;
        commands.push(command);
    }
    (commands, shadow.snapshot(), mix)
}

fn throughput_run(commands: &[Command], expected: &BookSnapshot) -> f64 {
    let input = commands.to_vec();
    let mut book = OrderBook::new(symbol());
    let start = Instant::now();
    for command in input {
        black_box(book.execute(command).expect("generated stream is valid"));
    }
    let seconds = start.elapsed().as_secs_f64();
    assert!(
        &book.snapshot() == expected,
        "replay diverged from the shadow book"
    );
    commands.len() as f64 / seconds
}

fn latency_pass(commands: &[Command]) -> Vec<u32> {
    let input = commands.to_vec();
    let mut book = OrderBook::new(symbol());
    let mut samples = Vec::with_capacity(input.len());
    for command in input {
        let start = Instant::now();
        drop(black_box(book.execute(command)));
        samples.push(start.elapsed().as_nanos() as u32);
    }
    samples.drain(..samples.len() / 10);
    samples
}

fn timer_floor() -> Vec<u32> {
    (0..COMMANDS)
        .map(|_| {
            let start = Instant::now();
            black_box(());
            start.elapsed().as_nanos() as u32
        })
        .collect()
}

#[derive(Clone, Copy)]
struct Percentiles {
    p50: u32,
    p90: u32,
    p99: u32,
    p999: u32,
    max: u32,
}

fn percentiles(mut samples: Vec<u32>) -> Percentiles {
    samples.sort_unstable();
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q) as usize];
    Percentiles {
        p50: at(0.50),
        p90: at(0.90),
        p99: at(0.99),
        p999: at(0.999),
        max: *samples.last().expect("non-empty"),
    }
}

fn median<T: Copy + Ord>(mut values: Vec<T>) -> T {
    values.sort_unstable();
    values[values.len() / 2]
}

fn median_percentiles(passes: &[Percentiles]) -> Percentiles {
    let pick = |f: fn(&Percentiles) -> u32| median(passes.iter().map(f).collect());
    Percentiles {
        p50: pick(|p| p.p50),
        p90: pick(|p| p.p90),
        p99: pick(|p| p.p99),
        p999: pick(|p| p.p999),
        max: pick(|p| p.max),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let json_path = args
        .iter()
        .position(|arg| arg == "--json")
        .and_then(|index| args.get(index + 1));

    let (commands, snapshot, mix) = generate();
    let resting: usize = snapshot
        .bids
        .iter()
        .chain(&snapshot.asks)
        .map(|level| level.orders.len())
        .sum();
    let levels = snapshot.bids.len() + snapshot.asks.len();
    let mean_depth = mix.depth_sum / COMMANDS as u64;

    let _warmup = throughput_run(&commands, &snapshot);
    let mut rates: Vec<f64> = (0..RUNS)
        .map(|_| throughput_run(&commands, &snapshot))
        .collect();
    rates.sort_by(f64::total_cmp);
    let (rate_min, rate_median, rate_max) = (rates[0], rates[RUNS / 2], rates[RUNS - 1]);

    let latency = median_percentiles(
        &(0..LATENCY_PASSES)
            .map(|_| percentiles(latency_pass(&commands)))
            .collect::<Vec<_>>(),
    );
    let floor = percentiles(timer_floor());

    println!("order_flow: {COMMANDS} commands, seed {SEED:#x}, single OrderBook, one thread");
    println!(
        "mix: {} limit ({} rested), {} market, {} cancel; {} fills, {} self-trade cancels",
        mix.limits, mix.limits_that_rested, mix.markets, mix.cancels, mix.fills, mix.stp_cancels
    );
    println!(
        "book depth: mean {mean_depth} resting orders while generating; final {resting} across {levels} price levels"
    );
    println!(
        "throughput ({RUNS} runs, orders/s): median {rate_median:.0}, min {rate_min:.0}, max {rate_max:.0}"
    );
    println!(
        "latency ({LATENCY_PASSES} passes, median of per-pass ns): p50 {} p90 {} p99 {} p99.9 {} max {}",
        latency.p50, latency.p90, latency.p99, latency.p999, latency.max
    );
    println!(
        "timer floor (empty loop, ns): p50 {} p90 {} p99 {} p99.9 {} max {}",
        floor.p50, floor.p90, floor.p99, floor.p999, floor.max
    );

    if let Some(path) = json_path {
        let json = format!(
            concat!(
                "{{\n",
                "  \"bench\": \"order_flow\",\n",
                "  \"commands\": {commands},\n",
                "  \"seed\": \"{seed:#x}\",\n",
                "  \"os\": \"{os}\",\n",
                "  \"arch\": \"{arch}\",\n",
                "  \"logical_cpus\": {cpus},\n",
                "  \"mix\": {{\"limit\": {limits}, \"limit_rested\": {rested}, \"market\": {markets}, ",
                "\"cancel\": {cancels}, \"fills\": {fills}, \"self_trade_cancels\": {stp}}},\n",
                "  \"book_depth\": {{\"mean_resting_orders\": {mean_depth}, \"final_resting_orders\": {resting}, ",
                "\"final_price_levels\": {levels}}},\n",
                "  \"throughput_orders_per_s\": {{\"runs\": {runs}, \"median\": {median:.0}, ",
                "\"min\": {min:.0}, \"max\": {max:.0}}},\n",
                "  \"latency_ns\": {{\"passes\": {passes}, \"p50\": {p50}, \"p90\": {p90}, ",
                "\"p99\": {p99}, \"p99_9\": {p999}, \"max\": {lmax}}},\n",
                "  \"timer_floor_ns\": {{\"p50\": {f50}, \"p90\": {f90}, \"p99\": {f99}, ",
                "\"p99_9\": {f999}, \"max\": {fmax}}}\n",
                "}}\n"
            ),
            commands = COMMANDS,
            seed = SEED,
            os = std::env::consts::OS,
            arch = std::env::consts::ARCH,
            cpus = std::thread::available_parallelism().map_or(0, |n| n.get()),
            limits = mix.limits,
            rested = mix.limits_that_rested,
            markets = mix.markets,
            cancels = mix.cancels,
            fills = mix.fills,
            stp = mix.stp_cancels,
            mean_depth = mean_depth,
            resting = resting,
            levels = levels,
            runs = RUNS,
            median = rate_median,
            min = rate_min,
            max = rate_max,
            passes = LATENCY_PASSES,
            p50 = latency.p50,
            p90 = latency.p90,
            p99 = latency.p99,
            p999 = latency.p999,
            lmax = latency.max,
            f50 = floor.p50,
            f90 = floor.p90,
            f99 = floor.p99,
            f999 = floor.p999,
            fmax = floor.max,
        );
        std::fs::write(path, json).expect("write --json output");
    }
}
