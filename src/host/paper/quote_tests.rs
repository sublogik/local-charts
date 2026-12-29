//! A quote that triggers and fills nothing is only marked. These tests hold that shortcut to what
//! a quote did when every one of them copied the ledger, over random orders and prices.

use super::*;
use crate::clock::stopped::Stopped;
use crate::model::paper::{
    PaperCommissionConfiguration, PaperInstrument, PaperOrder, PaperOrderStatus,
};
use local_charts_market_core::DataSource;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex};

/// What every quote with a working order on its market did before the shortcut.
fn process_by_copy(host: &mut PaperHost, quote: PaperQuote) -> Result<(), PaperHostError> {
    let skip: HashSet<u64> = host.elsewhere.keys().copied().collect();
    let is_outdated = host
        .snapshot()
        .quotes
        .get(&quote.instrument_key)
        .is_some_and(|previous| quote.timestamp < previous.timestamp);
    let evaluates = !is_outdated
        && host.snapshot().orders.iter().any(|order| {
            order.instrument.key == quote.instrument_key
                && order.status.is_working()
                && !skip.contains(&order.account_id)
        });
    let mut candidate = PaperTradingEngine::new(host.engine.snapshot().clone());
    let result = candidate.process_except(quote, &skip);
    if !evaluates {
        host.engine = candidate;
        host.last_error = None;
        return Ok(());
    }
    if let Err(error) = check_integrity(candidate.snapshot()) {
        host.last_error = Some(error.clone());
        return Err(error);
    }
    if !same_ledger(candidate.snapshot(), host.engine.snapshot()) {
        host.store
            .lock()
            .unwrap()
            .save_paper_trading(candidate.snapshot())
            .unwrap();
        host.revision += 1;
        host.unheard_fills += new_fills(host.engine.snapshot(), candidate.snapshot());
    }
    host.engine = candidate;
    let result = result.map_err(PaperHostError::Engine);
    host.last_error = result.clone().err();
    result
}

/// A small repeatable generator (xorshift).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, end: u64) -> u64 {
        (self.next() >> 8) % end
    }

    fn percent(&mut self, chance: u64) -> bool {
        self.below(100) < chance
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.below(from.len() as u64) as usize])
    }
}

#[derive(Clone, Debug)]
enum Step {
    Quote(PaperQuote),
    Submit(PaperOrderRequest),
    Cancel(u64),
    Modify(u64, PaperOrderChanges),
    Move(u64, f64, bool),
    ShiftExits(u64, String, f64),
    Close(u64, String),
    Reverse(u64, String),
    Reset(u64),
    /// Another device takes the account over, as sync would write it.
    TakenOver(u64),
    Restart,
}

fn on_a_tick(price: f64) -> f64 {
    ((price * 4.0).round() / 4.0).max(0.25)
}

struct Market {
    instrument: PaperInstrument,
    price: f64,
    is_open: bool,
}

struct Scenario {
    random: Random,
    now: i64,
    markets: Vec<Market>,
    accounts: Vec<u64>,
}

impl Scenario {
    fn quote(&mut self, jumped: bool) -> PaperQuote {
        let at = self.random.below(self.markets.len() as u64) as usize;
        let reach = if self.random.percent(6) { 80 } else { 8 };
        let moved = self.random.below(2 * reach + 1) as f64 - reach as f64;
        let market = &mut self.markets[at];
        market.price = on_a_tick(market.price * (1.0 + moved / 1_000.0));
        // Shut for a while at a time, so that market orders come to wait for it.
        if self.random.percent(6) {
            market.is_open = !market.is_open;
        }
        let stale = jumped && self.random.percent(60);
        let last = market.price;
        let both_sides = self.random.percent(65);
        let age = match self.random.below(100) {
            _ if stale => 31_000,
            // Out of order when a newer price came before it.
            0..=3 => 5_000,
            4..=5 => -1_000,
            _ => 0,
        };
        PaperQuote {
            instrument_key: self.markets[at].instrument.key.clone(),
            bid: both_sides.then_some(last - 0.25),
            ask: both_sides.then_some(last + 0.25),
            last: (!self.random.percent(3)).then_some(last),
            timestamp: self.now - age,
            is_market_open: stale || self.markets[at].is_open,
        }
    }

    fn submit(&mut self, host: &PaperHost) -> Step {
        let account_id = self.random.pick(&self.accounts).unwrap();
        // Mostly a market the account's money can buy.
        let euro = account_id == self.accounts[2];
        let at = if self.random.percent(95) == euro {
            2
        } else {
            self.random.below(2) as usize
        };
        let (instrument, price) = (self.markets[at].instrument.clone(), self.markets[at].price);
        let away = |random: &mut Random| {
            on_a_tick(price * (1.0 + (random.below(61) as f64 - 30.0) / 1_000.0))
        };
        let side = if self.random.percent(50) {
            PaperOrderSide::Buy
        } else {
            PaperOrderSide::Sell
        };
        let kind = [
            PaperOrderType::Market,
            PaperOrderType::Limit,
            PaperOrderType::Stop,
            PaperOrderType::StopLimit,
        ][self.random.below(4) as usize];
        let up = if side.is_buy() { 1.0 } else { -1.0 };
        let limit = matches!(kind, PaperOrderType::Limit | PaperOrderType::StopLimit);
        let stop = matches!(kind, PaperOrderType::Stop | PaperOrderType::StopLimit);
        let stop_price = stop.then(|| away(&mut self.random));
        // All the small account has, so that a price beyond the stop costs more than it has.
        let all_in = (host.metrics(account_id).available_funds * 0.99 - 1.0) * 5.0;
        let all_in = (all_in / stop_price.unwrap_or(price) * 100.0).floor() / 100.0;
        let quantity = if account_id == self.accounts[1] && at == 0 && all_in > 0.0 {
            all_in
        } else {
            (1 + self.random.below(4)) as f64
        };
        Step::Submit(PaperOrderRequest {
            account_id,
            instrument,
            side,
            kind,
            quantity,
            limit_price: limit.then(|| away(&mut self.random)),
            stop_price,
            time_in_force: if self.random.percent(30) {
                PaperTimeInForce::Day
            } else {
                PaperTimeInForce::GoodTilCanceled
            },
            take_profit: self
                .random
                .percent(45)
                .then(|| on_a_tick(price * (1.0 + up * 0.02))),
            stop_loss: self
                .random
                .percent(45)
                .then(|| on_a_tick(price * (1.0 - up * 0.02))),
        })
    }

    fn step(&mut self, host: &PaperHost) -> Step {
        let jumped = self.random.percent(6);
        self.now += if jumped {
            45_000 + self.random.below(60_000) as i64
        } else {
            self.random.below(700) as i64
        };
        let working: Vec<&PaperOrder> = host
            .snapshot()
            .orders
            .iter()
            .filter(|order| order.status.is_working())
            .collect();
        let held: Vec<&PaperPosition> = host.snapshot().positions.iter().collect();
        let roll = self.random.below(1_000);
        let position = self.random.pick(&held);
        let step = match (roll, self.random.pick(&working)) {
            (0..=729, _) => None,
            (730..=889, _) => Some(self.submit(host)),
            (890..=914, Some(order)) => Some(Step::Cancel(order.id)),
            (915..=934, Some(order)) => Some(Step::Modify(
                order.id,
                PaperOrderChanges {
                    quantity: Some((1 + self.random.below(5)) as f64),
                    ..Default::default()
                },
            )),
            (935..=954, Some(order)) => {
                let price = order.marker_price().unwrap_or(100.0);
                let price = on_a_tick(price * (0.985 + self.random.below(31) as f64 / 1_000.0));
                Some(Step::Move(order.id, price, self.random.percent(50)))
            }
            (955..=964, _) => {
                position.map(|p| Step::ShiftExits(p.account_id, p.instrument.key.clone(), 0.5))
            }
            (965..=979, _) => position.map(|p| Step::Close(p.account_id, p.instrument.key.clone())),
            (980..=987, _) => {
                position.map(|p| Step::Reverse(p.account_id, p.instrument.key.clone()))
            }
            (988..=989, _) => self.random.pick(&self.accounts).map(Step::Reset),
            (990..=995, _) => self.random.pick(&self.accounts).map(Step::TakenOver),
            (996.., _) => Some(Step::Restart),
            _ => None,
        };
        step.unwrap_or_else(|| Step::Quote(self.quote(jumped)))
    }
}

fn settings(commission: PaperCommissionConfiguration, ticks: f64) -> PaperAccountSettings {
    let mut settings = PaperAccountSettings {
        commission,
        slippage_ticks: ticks,
        ..Default::default()
    };
    settings.leverage.crypto = 5.0;
    settings.leverage.futures = 20.0;
    settings
}

/// Three accounts: one with room, one that soon runs out of funds, one in euros.
fn open_accounts(host: &mut PaperHost) -> Vec<u64> {
    use PaperCommissionConfiguration::{FixedPerOrder, PerContract, Percentage};
    [
        (
            "Main",
            PaperCurrency::Usd,
            1e6,
            Percentage { value: 0.05 },
            1.0,
        ),
        (
            "Small",
            PaperCurrency::Usd,
            400.0,
            FixedPerOrder { value: 1.0 },
            0.0,
        ),
        (
            "Euro",
            PaperCurrency::Eur,
            5e3,
            PerContract { value: 0.5 },
            2.0,
        ),
    ]
    .into_iter()
    .map(|(name, currency, balance, fee, ticks)| {
        host.create_account(name, currency, balance, settings(fee, ticks))
            .unwrap()
    })
    .collect()
}

type Processes = fn(&mut PaperHost, PaperQuote) -> Result<(), PaperHostError>;

/// Runs the step and answers what it returned and whether it wrote to the database.
fn run(host: &mut PaperHost, step: &Step, process: Processes) -> (String, bool) {
    let before = host.store.lock().unwrap().change_stamp();
    let answer = match step.clone() {
        Step::Quote(quote) => format!("{:?}", process(host, quote)),
        Step::Submit(request) => format!("{:?}", host.submit(request)),
        Step::Cancel(id) => format!("{:?}", host.cancel(id)),
        Step::Modify(id, changes) => format!("{:?}", host.modify(id, changes)),
        Step::Move(id, price, together) => format!("{:?}", host.move_order(id, price, together)),
        Step::ShiftExits(id, key, by) => format!("{:?}", host.shift_exits(id, &key, by)),
        Step::Close(id, key) => format!("{:?}", host.close_position(id, &key)),
        Step::Reverse(id, key) => format!("{:?}", host.reverse_position(id, &key)),
        Step::Reset(id) => {
            let account = host.snapshot().accounts.iter().find(|a| a.id == id);
            let account = account.unwrap().clone();
            let balance = account.initial_balance;
            format!(
                "{:?}",
                host.reset_account(id, account.base_currency, balance, account.settings)
            )
        }
        Step::TakenOver(id) => {
            let store = host.store.clone();
            let owner = store
                .lock()
                .unwrap()
                .set_paper_owner(&id.to_string(), Some("other-device"));
            host.reload();
            format!("{owner:?}")
        }
        Step::Restart => {
            *host = PaperHost::load(host.store.clone());
            String::new()
        }
    };
    let after = host.store.lock().unwrap().change_stamp();
    (answer, before != after)
}

/// How often the runs met what they are for.
#[derive(Debug, Default)]
struct Met {
    idle: usize,
    fills: usize,
    triggers: usize,
    refused: usize,
    stale: usize,
    mirrored: usize,
}

#[test]
fn a_quote_does_what_it_did_when_each_one_copied_the_ledger() {
    let mut met = Met::default();
    let mut digest = DefaultHasher::new();
    let clock = Stopped::new(1_700_000_000_000);
    for seed in 1..=10u64 {
        clock.set(1_700_000_000_000);
        let open = || PaperHost::load(Arc::new(Mutex::new(Store::open_in_memory().unwrap())));
        let (mut host, mut copying) = (open(), open());
        let accounts = open_accounts(&mut host);
        assert_eq!(open_accounts(&mut copying), accounts);
        let market = |symbol: &str, source, price| Market {
            instrument: PaperInstrument::chart(symbol, symbol, source),
            price,
            is_open: true,
        };
        let mut scenario = Scenario {
            random: Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15)),
            now: 1_700_000_000_000,
            markets: vec![
                market("BTCUSDT", DataSource::Binance, 100.0),
                market("ES=F", DataSource::Yahoo, 5_000.0),
                market("BTC-EUR", DataSource::Coinbase, 200.0),
            ],
            accounts,
        };
        for at in 0..500 {
            let step = scenario.step(&copying);
            clock.set(scenario.now);
            let before = copying.snapshot().clone();
            let expected = run(&mut copying, &step, process_by_copy);
            let got = run(&mut host, &step, PaperHost::process_quote);
            let context = format!("seed {seed}, step {at}: {step:?}");
            assert_eq!(got, expected, "{context}");
            assert_eq!(host.snapshot(), copying.snapshot(), "{context}");
            assert_eq!(host.revision(), copying.revision(), "{context}");
            assert_eq!(host.last_error(), copying.last_error(), "{context}");
            assert_eq!(host.elsewhere, copying.elsewhere, "{context}");
            assert_eq!(host.drain_fills(), copying.drain_fills(), "{context}");
            let stored = |host: &PaperHost| host.store.lock().unwrap().paper_trading().unwrap();
            // The same on every build, so the output of two builds can be compared.
            expected.hash(&mut digest);
            if expected.1 {
                let saved = stored(&host);
                assert_eq!(saved, stored(&copying), "{context}");
                assert!(same_ledger(&saved, host.snapshot()), "{context}");
                serde_json::to_string(&(&saved.accounts, &saved.orders, &saved.fills))
                    .unwrap()
                    .hash(&mut digest);
                serde_json::to_string(&(&saved.positions, &saved.closed_trades, &saved.journal))
                    .unwrap()
                    .hash(&mut digest);
            } else {
                assert!(
                    same_ledger(&before, host.snapshot()),
                    "every change is saved: {context}"
                );
            }

            let Step::Quote(quote) = &step else { continue };
            let waits = |order: &&PaperOrder| {
                order.instrument.key == quote.instrument_key && order.status.is_working()
            };
            let waiting: Vec<&PaperOrder> = before.orders.iter().filter(waits).collect();
            let after = copying.snapshot();
            met.idle += usize::from(!waiting.is_empty() && !expected.1);
            met.fills += after.fills.len() - before.fills.len();
            met.stale += usize::from(expected.0.contains("StaleMarketData"));
            met.mirrored += waiting
                .iter()
                .filter(|order| copying.elsewhere.contains_key(&order.account_id))
                .count();
            for order in waiting {
                let now = after.orders.iter().find(|o| o.id == order.id).unwrap();
                met.triggers += usize::from(now.stop_triggered && !order.stop_triggered);
                met.refused += usize::from(now.status == PaperOrderStatus::Rejected);
            }
        }
    }
    println!("digest {:016x}, {met:?}", digest.finish());
    let least = [
        met.idle / 10,
        met.fills,
        met.triggers,
        met.refused,
        met.stale,
        met.mirrored,
    ];
    assert!(least.iter().all(|count| *count >= 5), "{met:?}");
}

/// The first quote that fills is all or nothing, however many were only marked before it.
#[test]
fn a_fill_that_cannot_be_saved_leaves_the_ledger_and_the_price_alone() {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let mut host = PaperHost::load(store.clone());
    let account_id = open_accounts(&mut host)[0];
    let instrument = PaperInstrument::chart("BTCUSDT", "Bitcoin", DataSource::Binance);
    let now = crate::clock::now_ms();
    let quote = |last: f64, after: i64| PaperQuote {
        instrument_key: instrument.key.clone(),
        bid: None,
        ask: None,
        last: Some(last),
        timestamp: now + after,
        is_market_open: true,
    };
    host.process_quote(quote(100.0, 0)).unwrap();
    host.submit(PaperOrderRequest {
        account_id,
        instrument: instrument.clone(),
        side: PaperOrderSide::Buy,
        kind: PaperOrderType::Limit,
        quantity: 1.0,
        limit_price: Some(90.0),
        stop_price: None,
        time_in_force: PaperTimeInForce::GoodTilCanceled,
        take_profit: None,
        stop_loss: None,
    })
    .unwrap();
    let broken = store.clone();
    let _ = std::thread::spawn(move || {
        let _held = broken.lock().unwrap();
        panic!("the database is lost while it is held");
    })
    .join();

    host.process_quote(quote(95.0, 1)).unwrap();
    let marked = host.snapshot().clone();
    assert_eq!(marked.quotes[&instrument.key].last, Some(95.0));
    let error = host.process_quote(quote(80.0, 2)).unwrap_err();
    assert_eq!(error, PaperHostError::StoreUnavailable);
    assert_eq!(*host.snapshot(), marked);
    assert_eq!(host.drain_fills(), 0);

    store.clear_poison();
    host.process_quote(quote(80.0, 3)).unwrap();
    assert_eq!(host.drain_fills(), 1);
    assert!(same_ledger(
        &store.lock().unwrap().paper_trading().unwrap(),
        host.snapshot()
    ));
}

mod cost {
    use super::*;
    use std::time::Instant;

    /// This thread's processor time in milliseconds.
    #[cfg(windows)]
    fn cpu_ms() -> f64 {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut made, mut ended, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the current thread's pseudo handle and four valid out-pointers.
        unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut made,
                &mut ended,
                &mut kernel,
                &mut user,
            )
        };
        let ms = |time: FILETIME| {
            ((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)) as f64 / 1e4
        };
        ms(kernel) + ms(user)
    }

    #[cfg(not(windows))]
    fn cpu_ms() -> f64 {
        f64::NAN
    }

    /// Prints the median, lowest and highest of three batches, each a quarter of a second or
    /// `most` runs, whichever is first.
    fn measure(label: &str, most: u32, mut f: impl FnMut()) {
        f();
        let mut batches: Vec<(f64, f64)> = (0..3)
            .map(|_| {
                let (start, cpu, mut runs) = (Instant::now(), cpu_ms(), 0u32);
                while runs == 0 || (runs < most && start.elapsed().as_millis() < 250) {
                    f();
                    runs += 1;
                }
                let each = f64::from(runs);
                (
                    (cpu_ms() - cpu) / each,
                    start.elapsed().as_secs_f64() * 1e3 / each,
                )
            })
            .collect();
        batches.sort_by(|a, b| a.0.total_cmp(&b.0));
        println!(
            "{label}: cpu ms {:.5} [{:.5}-{:.5}], wall ms {:.5}",
            batches[1].0, batches[0].0, batches[2].0, batches[1].1
        );
    }

    /// What a quote and an order cost by the length of the history and the orders waiting. Run on
    /// each revision, in release mode:
    /// `cargo test --release --lib paper_quote_cost -- --ignored --nocapture --test-threads=1`
    #[test]
    #[ignore = "timing"]
    fn paper_quote_cost() {
        let instrument = PaperInstrument::chart("BTCUSDT", "Bitcoin", DataSource::Binance);
        for fills in [0usize, 100, 1_000, 5_000] {
            for waiting in [0usize, 1, 20] {
                let path = crate::store::other_writer::database(&format!("quotes-{fills}"));
                let store = Arc::new(Mutex::new(Store::open(&path).unwrap()));
                let now = crate::clock::now_ms();
                let quote = |last: f64, n: i64| PaperQuote {
                    instrument_key: instrument.key.clone(),
                    bid: Some(last - 0.5),
                    ask: Some(last + 0.5),
                    last: Some(last),
                    timestamp: now + n,
                    is_market_open: true,
                };
                let mut engine = PaperTradingEngine::new(PaperTradingSnapshot::default());
                let account_id = engine
                    .create_account("Main", PaperCurrency::Usd, 1e6, Default::default())
                    .unwrap();
                engine.process(quote(100.0, 0)).unwrap();
                let order = |kind, side, limit_price, stop_price| PaperOrderRequest {
                    account_id,
                    instrument: instrument.clone(),
                    side,
                    kind,
                    quantity: 1.0,
                    limit_price,
                    stop_price,
                    time_in_force: PaperTimeInForce::GoodTilCanceled,
                    take_profit: None,
                    stop_loss: None,
                };
                let (buy, sell) = (PaperOrderSide::Buy, PaperOrderSide::Sell);
                for index in 0..fills {
                    let side = if index % 2 == 0 { buy } else { sell };
                    engine
                        .submit(order(PaperOrderType::Market, side, None, None))
                        .unwrap();
                }
                let far = |index: usize| match index % 3 {
                    0 => order(PaperOrderType::Limit, buy, Some(50.0), None),
                    1 => order(PaperOrderType::Stop, buy, None, Some(150.0)),
                    _ => order(PaperOrderType::StopLimit, buy, Some(151.0), Some(150.0)),
                };
                for index in 0..waiting {
                    engine.submit(far(index)).unwrap();
                }
                store
                    .lock()
                    .unwrap()
                    .save_paper_trading(engine.snapshot())
                    .unwrap();
                let mut host = PaperHost::load(store.clone());
                let case = format!("{fills} fills, {waiting} waiting");
                let mut n = 0;
                measure(&format!("{case}: quote"), u32::MAX, || {
                    n += 1;
                    host.process_quote(quote(100.0 + (n % 7) as f64, n))
                        .unwrap();
                });
                if waiting > 0 {
                    continue;
                }
                let mut place_and_cancel = || {
                    let id = host.submit(far(0)).unwrap();
                    host.cancel(id).unwrap();
                };
                place_and_cancel();
                let rows = |store: &Store| store.raw_connection().total_changes();
                let before = {
                    let store = store.lock().unwrap();
                    let emptied = store.raw_connection().query_row(
                        "PRAGMA wal_checkpoint(TRUNCATE)",
                        [],
                        |row| row.get::<_, i64>(0),
                    );
                    assert_eq!(emptied, Ok(0));
                    rows(&store)
                };
                place_and_cancel();
                let log = std::fs::metadata(path.with_extension("sqlite-wal")).unwrap();
                println!(
                    "{case}: place and cancel: {} rows changed, {} KB written",
                    rows(&store.lock().unwrap()) - before,
                    log.len() / 1024
                );
                // Each one lengthens the history, so every build does the same few.
                measure(&format!("{case}: place and cancel"), 40, place_and_cancel);
            }
        }
    }
}
