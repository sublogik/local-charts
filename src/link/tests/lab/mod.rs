//! The real link server with a made-up market, driven over a control port, for the Android app's tests.
//! Compile with the other link tests so changes to the desktop feed also check the emulator fixture.
//! Only android/lab/lab.sh starts the long-running test.
use super::*;
use crate::link::desk::source::{Desktop, Heard, Lane, Reading, Source};
use crate::service::fake_tws;
use crate::service::ibkr::{ChartLink, Listed, LiveFeed, LivePrice};
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::search::SearchResult;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};

mod workspace;

struct State {
    gateway: GatewayStatus,
    taken: bool,
    delayed: bool,
    silent: bool,
    fails: Option<ErrorKind>,
    factor: f64,
    restored: Option<Instant>,
    open: Option<bool>,
    slow: Duration,
    room: usize,
    floors: HashMap<(String, i64), i64>,
}

struct LabMarket {
    state: Mutex<State>,
    wakes: Mutex<HashMap<u64, Notify>>,
    shift_ms: i64,
    depth: i64,
    reads: std::sync::atomic::AtomicUsize,
}

fn seed(symbol: &str) -> f64 {
    let ticker = symbol.split('@').next().unwrap_or(symbol);
    ticker.bytes().fold(7u32, |hash, byte| {
        hash.wrapping_mul(31).wrapping_add(byte.into())
    }) as f64
}

impl LabMarket {
    fn price(&self, symbol: &str, t_ms: i64) -> f64 {
        let h = seed(symbol);
        let t = t_ms as f64;
        let base = if symbol.contains(".CASH.") {
            1.17
        } else {
            40.0 + h % 460.0
        };
        let wave = 0.030 * (t / 5.1e7 + h).sin()
            + 0.008 * (t / 3.3e6 + h).sin()
            + 0.0020 * (t / 1.9e5 + h).sin()
            + 0.0008 * (t / 7.3e3 + h).sin();
        let digits = if symbol.contains(".CASH.") { 1e5 } else { 1e2 };
        let factor = if self.state.is_poisoned() {
            1.0
        } else {
            lock(&self.state).factor
        };
        (base * (1.0 + wave) * factor * digits).round() / digits
    }

    fn candle(&self, market: &VenueSymbol, tf: Timeframe, open: i64) -> Kline {
        let end = market
            .grid()
            .next_bucket_start_ms(tf, open)
            .min(self.now_ms());
        let step = ((end - open) / 8).max(1);
        let seen: Vec<f64> = (0..=8)
            .map(|n| self.price(market.as_str(), open + n * step))
            .collect();
        Kline {
            open_time: open,
            close_time: market.grid().next_bucket_start_ms(tf, open) - 1,
            open: seen[0],
            high: seen.iter().copied().fold(f64::MIN, f64::max),
            low: seen.iter().copied().fold(f64::MAX, f64::min),
            close: seen[8],
            volume: 100.0 + (open / 1000 % 977) as f64,
        }
    }

    /// Up to `count` candles before a history cursor, or through the current candle.
    fn window(
        &self,
        market: &VenueSymbol,
        tf: Timeframe,
        before: Option<i64>,
        count: usize,
    ) -> Vec<Kline> {
        // opens() has an exclusive end. Count the bar opening exactly now both
        // when setting the history floor and when returning the newest window.
        let through_now = self.now_ms().saturating_add(1);
        let end = before.unwrap_or(through_now).min(through_now);
        let grid = market.grid();
        let key = (market.as_str().to_owned(), grid.next_bucket_start_ms(tf, 0));
        let floor = {
            let held = lock(&self.state).floors.get(&key).copied();
            held.unwrap_or_else(|| {
                let floor = self
                    .opens(market, tf, through_now, self.depth as usize, i64::MIN)
                    .last()
                    .copied()
                    .unwrap_or(0);
                lock(&self.state).floors.insert(key, floor);
                floor
            })
        };
        let mut opens = self.opens(market, tf, end, count, floor);
        opens.reverse();
        opens
            .into_iter()
            .map(|open| self.candle(market, tf, open))
            .collect()
    }

    fn opens(
        &self,
        market: &VenueSymbol,
        tf: Timeframe,
        end: i64,
        count: usize,
        floor: i64,
    ) -> Vec<i64> {
        let grid = market.grid();
        let mut found = Vec::new();
        let mut at = end - 1;
        for _ in 0..400_000 {
            let open = grid.bucket_start_ms(tf, at);
            if open < floor || found.len() >= count {
                break;
            }
            if open < end && grid.is_traded(tf, open) && found.last() != Some(&open) {
                found.push(open);
            }
            at = open - 1;
        }
        found
    }

    fn say(&self, candles: Vec<Kline>) -> Result<Vec<Kline>, ProviderError> {
        let (slow, fails) = {
            let state = lock(&self.state);
            (state.slow, state.fails.clone())
        };
        std::thread::sleep(slow);
        match fails {
            Some(kind) => Err(ProviderError::new(DataSource::Ibkr, kind)),
            None => Ok(candles),
        }
    }

    fn wake(&self) {
        for wake in lock(&self.wakes).values() {
            wake.notify();
        }
    }
}

impl Source for LabMarket {
    fn latest(
        &self,
        market: &VenueSymbol,
        tf: Timeframe,
        _: Option<Instant>,
    ) -> Result<Reading, ProviderError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let candles = self.window(market, tf, None, 500);
        self.say(candles).map(Reading::from)
    }
    fn first(&self, _: &VenueSymbol, _: Timeframe) -> Option<Result<Vec<Kline>, ProviderError>> {
        None
    }
    fn older(
        &self,
        market: &VenueSymbol,
        tf: Timeframe,
        end: i64,
    ) -> Result<Vec<Kline>, ProviderError> {
        let candles = self.window(market, tf, Some(end), 1_000);
        self.say(candles)
    }
    fn search(&self, query: &str) -> Result<Vec<SearchResult>, ProviderError> {
        self.say(Vec::new())?;
        const ALL: [(&str, &str); 12] = [
            ("AAPL — Apple Inc.", "AAPL"),
            ("AMD — Advanced Micro Devices", "AMD"),
            ("NVDA — NVIDIA Corp.", "NVDA"),
            ("MSFT — Microsoft Corp.", "MSFT"),
            ("TSLA — Tesla Inc.", "TSLA"),
            ("SPY — SPDR S&P 500 ETF Trust", "SPY"),
            (
                "MESH7 — Micro E-mini S&P 500",
                "MESH7@CME.USD.FUT.730283085",
            ),
            (
                "MES — Micro E-mini S&P 500, continuous",
                "MES@CME.USD.CONTFUT.1",
            ),
            (
                "EUR.USD — Euro / US dollar",
                "EUR.USD@IDEALPRO.USD.CASH.12087792",
            ),
            ("BTC — Bitcoin", "BTC@PAXOS.USD.CRYPTO.479624278"),
            ("SHOP — Shopify Inc.", "SHOP@TSE.CAD.195014116"),
            ("SPX — S&P 500 Index", "SPX@CBOE.USD.IND.416904"),
        ];
        let wanted = query.to_uppercase();
        Ok(ALL
            .iter()
            .filter(|(name, _)| name.to_uppercase().contains(&wanted))
            .map(|(name, full)| SearchResult {
                symbol: (*name).to_owned(),
                full_symbol: (*full).to_owned(),
                source: DataSource::Ibkr,
                price: None,
                event: None,
                base: None,
                quote: None,
                names: Box::default(),
                etf: *full == "SPY",
                future: full.contains(".FUT.").then(|| {
                    Box::new(
                        local_charts_market_core::market::ibkr_listing::FutureExpiry {
                            root: "MES".into(),
                            month: Some(202_703),
                            expiry: Some(20_270_319),
                            continuous: false,
                        },
                    )
                }),
            })
            .collect())
    }
    fn listed(&self, market: &VenueSymbol) -> Option<Listed> {
        (market.as_str() == "AAPL").then(|| Listed {
            name: Some("Apple Inc.".to_owned()),
            exchange: Some("NASDAQ".to_owned()),
            tick: Some(0.01),
        })
    }
    fn known_name(&self, market: &VenueSymbol) -> Option<String> {
        (market.as_str() == "AAPL").then(|| "Apple Inc.".to_owned())
    }
    fn search_delay(&self) -> Duration {
        Duration::ZERO
    }
    fn pages_back(&self, _: Timeframe) -> bool {
        true
    }
    fn hear(&self, market: &VenueSymbol, _: Timeframe, reader: u64, wake: &Notify) -> Heard {
        lock(&self.wakes)
            .entry(reader)
            .or_insert_with(|| wake.clone());
        let now = self.now_ms();
        let price = self.price(market.as_str(), now - now % 300);
        let state = lock(&self.state);
        let price = (!state.silent && !state.taken && state.gateway == GatewayStatus::Connected)
            .then_some(LivePrice { price, at_ms: now });
        Heard {
            feed: LiveFeed {
                price,
                delayed: state.delayed,
                taken: state.taken,
            },
            bars_ms: None,
        }
    }
    fn link(&self, _: &Notify) -> ChartLink {
        let state = lock(&self.state);
        ChartLink {
            offline: state.gateway != GatewayStatus::Connected,
            restored: state.restored,
            ..Default::default()
        }
    }
    fn state(&self) -> Option<GatewayStatus> {
        Some(lock(&self.state).gateway)
    }
    fn room(&self) -> usize {
        lock(&self.state).room
    }
    fn history_room(&self) -> usize {
        12
    }
    fn is_trading(&self, _: &VenueSymbol, _: i64) -> Option<bool> {
        lock(&self.state).open
    }
    fn run(&self, _: Lane, _: &str, job: Box<dyn FnOnce() + Send>) {
        drop(std::thread::spawn(job));
    }
    fn now_ms(&self) -> i64 {
        crate::clock::now_ms() + self.shift_ms
    }
}

fn env(name: &str, otherwise: i64) -> i64 {
    std::env::var(name)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(otherwise)
}

fn market_at(start: i64, slow: Duration, depth: i64) -> Arc<LabMarket> {
    let shift_ms = if start == 0 {
        0
    } else {
        start - crate::clock::now_ms()
    };
    Arc::new(LabMarket {
        state: Mutex::new(State {
            gateway: GatewayStatus::Connected,
            taken: false,
            delayed: false,
            silent: false,
            fails: None,
            factor: 1.0,
            restored: None,
            open: Some(true),
            slow,
            room: 40,
            floors: HashMap::new(),
        }),
        wakes: Mutex::default(),
        shift_ms,
        depth,
        reads: Default::default(),
    })
}

#[test]
fn phone_lab_serves_fresh_history_and_reports_a_feed_failure() {
    let market = market_at(1_797_435_060_000, Duration::ZERO, 60);
    let symbol = VenueSymbol::new(DataSource::Ibkr, "AAPL");
    let reading = market.latest(&symbol, Timeframe::MINUTE_1, None).unwrap();
    assert_eq!(reading.candles.len(), 60);
    assert!(!reading.stale);
    assert_eq!(reading.age, Duration::ZERO);
    let oldest = reading.candles[0].open_time;
    assert!(
        market
            .older(&symbol, Timeframe::MINUTE_1, oldest)
            .unwrap()
            .is_empty()
    );
    lock(&market.state).fails = Some(ErrorKind::RateLimited);
    assert!(market.latest(&symbol, Timeframe::MINUTE_1, None).is_err());
}

#[test]
#[ignore = "interactive server for android/lab/lab.sh"]
fn lab() {
    // Running the ignored suite by itself must never start a permanent listener.
    if std::env::var("LC_LAB_RUN").as_deref() != Ok("1") {
        return;
    }
    let control =
        std::net::TcpListener::bind((HERE, env("LC_LAB_CONTROL", 31_900) as u16)).unwrap();
    let port = env("LC_LAB_PORT", 31_877) as u16;
    let market = market_at(
        env("LC_LAB_NOW", 0),
        Duration::from_millis(env("LC_LAB_SLOW", 40) as u64),
        env("LC_LAB_DEPTH", 2_300),
    );
    let ticker = Arc::clone(&market);
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(300));
            ticker.wake();
        }
    });

    let tws_port = env("LC_LAB_TWS", 0) as u16;
    let mut tws = None;
    let begin_tws = || {
        let fake = fake_tws::FakeTws::start(&format!("127.0.0.1:{tws_port}")).unwrap();
        fake.set_now(crate::clock::now_ms() / 1000);
        fake
    };
    let source: Arc<dyn Source> = if tws_port > 0 {
        tws = Some(begin_tws());
        crate::service::ibkr::apply(crate::service::ibkr::Connection {
            host: "127.0.0.1".to_owned(),
            port: Some(tws_port),
            reserved_lines: 0,
        });
        Arc::new(Desktop)
    } else {
        market.clone()
    };

    let mut identity = TlsIdentity::generate(&LINK, LINK_SUBJECT).unwrap();
    let keep = Arc::new(Memory::default());
    let mut workspace = workspace::Lab::new();
    let launch = |identity: &TlsIdentity, workspace: &workspace::Lab| {
        let identity = identity.clone();
        let mut phones = lock(&keep.phones).clone();
        phones.truncate(8);
        let started = LinkServer::start_at(
            Setup {
                phones,
                networks: Vec::new(),
                port: Some(port),
                keep: keep.clone(),
                identity: Box::new(move || Ok(identity)),
                scan: Arc::new(|_| Ok(vec![here(HERE)])),
                source: source.clone(),
                redraw: Notify::new(|| {}),
            },
            Pace {
                look: Duration::from_millis(100),
                times: Times::default(),
            },
        )
        .unwrap();
        started
            .install_workspace(Arc::new(workspace.host.clone()))
            .unwrap();
        let begun = Instant::now();
        while started.view().addresses.is_empty() && begun.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        started
    };
    let mut server = Some(launch(&identity, &workspace));
    println!("lab ready: link {port}");
    for stream in control.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut line = String::new();
        if BufReader::new(&stream).read_line(&mut line).is_err() {
            continue;
        }
        let path = line
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
            .trim_start_matches('/')
            .to_owned();
        let (name, value) = path.split_once('=').unwrap_or((&path, ""));
        let set = |change: &dyn Fn(&mut State)| {
            change(&mut lock(&market.state));
            market.wake();
            "ok".to_owned()
        };
        let on = value == "1";
        let answer = match name {
            "workspace" if value == "fresh" && server.is_none() => {
                workspace = workspace::Lab::new();
                "ok".to_owned()
            }
            "workspace" => workspace.run(value, &lock(&keep.phones)),
            "code" => match &server {
                Some(server) => {
                    server.start_code().unwrap();
                    let text = server.code().unwrap().to_string();
                    let mut parts: Vec<&str> = text.splitn(5, '.').collect();
                    let (addresses, own) = value.split_once(';').unwrap_or((value, ""));
                    parts[4] = if addresses.is_empty() {
                        "10.0.2.2"
                    } else {
                        addresses
                    };
                    if !own.is_empty() {
                        parts[3] = own;
                    }
                    parts.join(".")
                }
                None => "closed".to_owned(),
            },
            "view" => match &server {
                Some(server) => {
                    let view = server.view();
                    let (code, check) = match &view.code {
                        CodeState::Asking { check, .. } => ("asking", check.clone()),
                        CodeState::Used(_) => ("used", String::new()),
                        CodeState::Denied => ("denied", String::new()),
                        CodeState::Expired => ("expired", String::new()),
                        CodeState::Contested => ("contested", String::new()),
                        CodeState::Waiting { .. } => ("waiting", String::new()),
                        CodeState::None => ("none", String::new()),
                    };
                    let phones: Vec<_> = view.phones.iter().map(|phone| serde_json::json!({"name": phone.name, "connected": phone.connected})).collect();
                    serde_json::json!({"code": code, "check": check, "phones": phones,
                        "reads": market.reads.load(Ordering::SeqCst), "now": server.hub.desk.now_ms()}).to_string()
                }
                None => "closed".to_owned(),
            },
            "allow" => {
                if let Some(server) = &server
                    && let CodeState::Asking { check, .. } = server.view().code
                {
                    server.allow(&check);
                }
                "ok".to_owned()
            }
            "deny" => {
                if let Some(server) = &server {
                    server.deny();
                }
                "ok".to_owned()
            }
            "endcode" => {
                if let Some(server) = &server {
                    server.end_code();
                }
                "ok".to_owned()
            }
            "remove" => {
                if let Some(server) = &server {
                    for phone in server.view().phones {
                        let _ = server.remove(&phone.id);
                    }
                }
                "ok".to_owned()
            }
            "close" => {
                if let Some(server) = server.take() {
                    server.stop();
                }
                "ok".to_owned()
            }
            "open" => {
                if server.is_none() {
                    server = Some(launch(&identity, &workspace));
                }
                "ok".to_owned()
            }
            "identity" => {
                identity = TlsIdentity::generate(&LINK, LINK_SUBJECT).unwrap();
                "ok".to_owned()
            }
            "gateway" => {
                let gateway = match value {
                    "closed" => GatewayStatus::Closed,
                    "signed_out" => GatewayStatus::SignedOut,
                    _ => GatewayStatus::Connected,
                };
                set(&|state| {
                    state.gateway = gateway;
                    if gateway == GatewayStatus::Connected {
                        state.restored = Some(Instant::now());
                    }
                })
            }
            "taken" => set(&|state| state.taken = on),
            "delayed" => set(&|state| state.delayed = on),
            "silent" => set(&|state| state.silent = on),
            "market" => set(&|state| {
                state.open = match value {
                    "open" => Some(true),
                    "closed" => Some(false),
                    _ => None,
                }
            }),
            "room" => set(&|state| state.room = value.parse().unwrap_or(40)),
            "slow" => set(&|state| state.slow = Duration::from_millis(value.parse().unwrap_or(0))),
            "split" => set(&|state| state.factor = value.parse().unwrap_or(1.0)),
            "fail" => set(&|state| {
                state.fails = match value {
                    "unknown" => Some(ErrorKind::UnknownSymbol),
                    "plan" => Some(ErrorKind::NotInPlan),
                    "nodata" => Some(ErrorKind::NoData),
                    "night" => Some(ErrorKind::OvernightUnavailable),
                    "rate" => Some(ErrorKind::RateLimited),
                    _ => None,
                }
            }),
            "candles" => {
                // symbol;interval;session -> [[t, open, high, low, close]] the server would call the truth
                let mut parts = value.split(';');
                let (symbol, interval, session) = (
                    parts.next().unwrap_or(""),
                    parts.next().unwrap_or("1m"),
                    parts.next().unwrap_or("regular"),
                );
                let tf = super::super::wire::timeframe(interval).unwrap();
                let mode = super::super::wire::session_mode(session).unwrap();
                match super::super::desk::series::Key::wanted(symbol, tf, mode) {
                    Ok(key) => {
                        let rows: Vec<_> = market
                            .window(&key.market, tf, None, 3_000)
                            .iter()
                            .map(|candle| {
                                serde_json::json!([key.sent_ms(candle.open_time), candle.open])
                            })
                            .collect();
                        serde_json::Value::Array(rows).to_string()
                    }
                    Err(_) => "[]".to_owned(),
                }
            }
            "tws" => {
                match value {
                    "stop" => {
                        if let Some(fake) = tws.take() {
                            fake.stop();
                        }
                    }
                    "start" => {
                        if tws.is_none() {
                            tws = Some(begin_tws());
                        }
                    }
                    "take" => {
                        if let Some(fake) = &tws {
                            fake.options().data_taken = true;
                            fake.options().silent_updates = true;
                        }
                    }
                    "back" => {
                        if let Some(fake) = &tws {
                            fake.options().data_taken = false;
                            fake.options().silent_updates = false;
                        }
                    }
                    code => {
                        if let (Some(fake), Ok(code)) = (&tws, code.parse()) {
                            fake.signal(code);
                        }
                    }
                }
                "ok".to_owned()
            }
            "requests" => tws
                .as_ref()
                .map_or(0, |fake| fake.requests().len())
                .to_string(),
            "quit" => return,
            _ => "?".to_owned(),
        };
        if let Some(fake) = &tws {
            fake.set_now(crate::clock::now_ms() / 1000);
        }
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
            answer.len()
        );
    }
}
