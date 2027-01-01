#[path = "look_tests.rs"]
mod look;
use super::*;
use crate::model::portfolio::card::CardKind;
use crate::model::watchlist::quote::Freshness;
use crate::service::discovery::coin_index::CoinIndex;
use crate::service::discovery::names::Listed;
use crate::service::watchlist_quotes::{
    Config, QuoteAccess, QuoteProvider, Supply, WatchlistQuoteBook, WatchlistQuoteCoordinator,
};
use crate::ui::render_tests::{Screen, gallery_dir};
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::ports::http;
use local_charts_market::venue::options::{OptionChain, OptionQuote};
use local_charts_market::venue::quotes::{Outcome, QuoteRequest};
use local_charts_market::venue::search::EventInfo;
use local_charts_market_core::Listing;
use local_charts_market_core::calendar::civil_from_days;
use local_charts_market_core::market::option;
use local_charts_market_core::{Kline, Timeframe};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn pair(source: DataSource, symbol: &str, base: &str, quote: &str) -> SearchResult {
    SearchResult::new(source, symbol, symbol).pair(base, quote)
}

/// Canned provider answers: what each exchange lists for a handful of queries.
fn stub_search(source: DataSource, query: &str) -> Result<Vec<SearchResult>, ProviderError> {
    use DataSource::{Alpaca, Binance, CoinGecko, Coinbase, DexScreener};
    match (source, query) {
        (
            DataSource::Ibkr,
            "mes" | "/mes" | "mesh7" | "/mesh7" | "/mesh2027" | "mesh2027" | "mes1!",
        ) => Ok(micro_contracts()),
        // A root can also be an unrelated equity. It must not displace the IBKR series.
        (DataSource::Yahoo, "mes") => Ok(vec![SearchResult::new(
            DataSource::Yahoo,
            "MES — Example share",
            "MES",
        )]),
        (DataSource::Ibkr, "000660") => Ok(vec![SearchResult::new(
            DataSource::Ibkr,
            "000660 — SK hynix · KRX · KRW",
            "000660@KRX.KRW.135790",
        )]),
        (DataSource::Yahoo, "000660") => Ok(vec![SearchResult::new(
            DataSource::Yahoo,
            "000660.KS — SK hynix",
            "000660.KS",
        )]),
        (Binance, "btc") => Ok(vec![
            pair(Binance, "BTCTRY", "BTC", "TRY"),
            pair(Binance, "BTCFDUSD", "BTC", "FDUSD"),
            pair(Binance, "BTCUSDC", "BTC", "USDC"),
            pair(Binance, "BTCUSDT", "BTC", "USDT"),
            pair(Binance, "ETHBTC", "ETH", "BTC"),
        ]),
        (Coinbase, "btc") => Ok(vec![
            pair(Coinbase, "BTC-EUR", "BTC", "EUR"),
            pair(Coinbase, "BTC-USDT", "BTC", "USDT"),
            pair(Coinbase, "BTC-USD", "BTC", "USD"),
        ]),
        (DexScreener, "btc") => Ok(vec![
            pair(DexScreener, "WBTC/WETH", "WBTC", "WETH")
                .named(Some("Wrapped BTC"), Some("Wrapped Ether")),
            pair(DexScreener, "BTC/USDC", "BTC", "USDC").named(Some("Bitcoin"), Some("USD Coin")),
        ]),
        (CoinGecko, "btc") => Ok(vec![SearchResult::new(CoinGecko, "BTC", "bitcoin")]),
        (DataSource::Yahoo, "appl") => Ok(vec![SearchResult::new(
            DataSource::Yahoo,
            "AAPL — Apple Inc.",
            "AAPL",
        )]),
        (Alpaca, "btc") => Ok(vec![SearchResult::new(
            Alpaca,
            "BTC — Grayscale Bitcoin Mini Trust",
            "BTC",
        )]),
        (Binance, "btcusdt") => Ok(vec![pair(Binance, "BTCUSDT", "BTC", "USDT")]),
        (DataSource::CryptoCap, "total") => Ok(vec![SearchResult::new(
            DataSource::CryptoCap,
            "TOTAL — Crypto Total Market Cap",
            "TOTAL",
        )]),
        (DexScreener, "total") => Ok(vec![pair(DexScreener, "TOTAL/USDC", "TOTAL", "USDC")]),
        (Alpaca, "aapl") => Ok(vec![SearchResult::new(Alpaca, "AAPL — Apple Inc.", "AAPL")]),
        (Alpaca, "spy") => Ok(vec![
            SearchResult::new(Alpaca, "SPY — SPDR S&P 500 ETF Trust", "SPY").fund(true),
            SearchResult::new(Alpaca, "SPYG — Spyglass Corp.", "SPYG"),
        ]),
        (Binance, "eth") => Ok(vec![
            pair(Binance, "ETHUSDT", "ETH", "USDT"),
            pair(Binance, "ETHBTC", "ETH", "BTC"),
        ]),
        (Coinbase, "eth") => Ok(vec![pair(Coinbase, "ETH-USD", "ETH", "USD")]),
        (Alpaca, _) => Err(ProviderError::new(Alpaca, ErrorKind::MissingKey)),
        (DataSource::Oanda, "eurusd") => Ok(vec![pair(DataSource::Oanda, "EUR_USD", "EUR", "USD")]),
        (DataSource::Oanda, _) => Err(ProviderError::new(DataSource::Oanda, ErrorKind::MissingKey)),
        (DataSource::Polymarket, "fed") => Ok(vec![
            chance(DataSource::Polymarket, "Fed decision", "Cut", Some(0.2)),
            chance(DataSource::Polymarket, "Fed decision", "Hold", Some(0.7)),
            chance(DataSource::Polymarket, "Fed decision", "Hike", Some(0.1)),
            chance(DataSource::Polymarket, "Rain tomorrow?", "Yes", Some(0.4)),
        ]),
        (DataSource::Kalshi, "fed") => Ok(vec![
            chance(DataSource::Kalshi, "Fed rate", "Above 5%", Some(0.6)),
            chance(DataSource::Kalshi, "Fed rate", "Below 5%", Some(0.3)),
        ]),
        (DataSource::Kalshi, "boom") => Err(ProviderError::refused(
            local_charts_market_core::DataSource::Kalshi,
            "Kalshi is down",
        )),
        _ => Ok(Vec::new()),
    }
}

/// One choice of a prediction event, as a provider lists it.
fn chance(source: DataSource, event: &str, label: &str, chance: Option<f64>) -> SearchResult {
    SearchResult {
        etf: false,
        future: None,
        price: chance,
        event: Some(EventInfo {
            title: event.into(),
            stats: Box::new(if event == "Fed decision" {
                local_charts_market::venue::search::EventStats {
                    volume: Some(31_625_167),
                    volume_24h: Some(4_615_988),
                    liquidity: Some(1_834_558),
                    open_interest: Some(5_149_829),
                    ends_at_ms: Some(1_796_000_000_000),
                    category: None,
                    about: Some(
                        "The FED interest rates are defined in this market by the upper bound of the target federal funds range, which the Federal Open Market Committee sets at each of its meetings."
                            .into(),
                    ),
                }
            } else {
                local_charts_market::venue::search::EventStats::default()
            }),
            ..EventInfo::default()
        }),
        ..SearchResult::new(source, label, format!("{event}/{label}"))
    }
}

fn micro_contracts() -> Vec<SearchResult> {
    use local_charts_market_core::market::ibkr_listing::FutureExpiry;
    // Deliberately unordered, including a duplicate. These are local gallery/test fixtures.
    [
        ("MESZ7", Some(20271217), 4),
        ("MESH7", Some(20270319), 1),
        ("MES", None, 1),
        ("MESH8", Some(20280317), 5),
        ("MESM7", Some(20270617), 2),
        ("MESM8", Some(20280616), 6),
        ("MESU8", Some(20280915), 7),
        ("MESU7", Some(20270917), 3),
        ("MESH7", Some(20270319), 1),
    ]
    .into_iter()
    .map(|(ticker, expiry, id)| {
        let kind = if expiry.is_some() { "FUT" } else { "CONTFUT" };
        let mut hit = SearchResult::new(
            DataSource::Ibkr,
            format!("{ticker} — Micro E-mini S&P 500 Stock Price Index"),
            format!("{ticker}@CME.USD.{kind}.{id}"),
        );
        hit.future = Some(Box::new(FutureExpiry {
            root: "MES".into(),
            month: expiry.map(|day| day / 100),
            expiry,
            continuous: expiry.is_none(),
        }));
        hit
    })
    .collect()
}

fn stub_trending(source: DataSource, _limit: usize) -> Result<Vec<SearchResult>, ProviderError> {
    match source {
        DataSource::Polymarket => Ok(vec![
            chance(source, "Election", "Left", Some(0.45)),
            chance(source, "Election", "Right", Some(0.55)),
            chance(source, "Bitcoin above 100k?", "Yes", Some(0.62)),
        ]),
        _ => Ok(Vec::new()),
    }
}

fn stub_related(asset: &str) -> Vec<SearchResult> {
    if asset == "BTC" {
        vec![
            pair(DataSource::Binance, "BTCUSDT", "BTC", "USDT"),
            pair(DataSource::Binance, "BTCUSDC", "BTC", "USDC"),
            pair(DataSource::Binance, "BTCUSDS", "BTC", "USDS"),
            pair(DataSource::Binance, "BTCFDUSD", "BTC", "FDUSD"),
            pair(DataSource::Coinbase, "BTC-USD", "BTC", "USD"),
            pair(DataSource::Coinbase, "BTC-USDT", "BTC", "USDT"),
            pair(DataSource::Coinbase, "BTC-USDC", "BTC", "USDC"),
        ]
    } else {
        Vec::new()
    }
}

impl SymbolPicker {
    /// Exercise the actual picker from other sheets, without a provider connection.
    pub(crate) fn offline(store: SharedStore) -> Self {
        Self::with_backend(store, STUB)
    }
}

const STUB: Backend = Backend {
    ibkr_cached: |_| None,
    ibkr_state: || (0, std::time::Duration::ZERO),
    search: stub_search,
    known: |_, _| Vec::new(),
    related: |asset, _| stub_related(asset),
    trending: stub_trending,
    coin_names: stub_coin_names,
    listed_names: |_| stub_listed_names(),
    traditional: |_| Arc::default(),
    candles: stub_candles,
    chain: stub_chain,
};

/// Seven strikes either way for AAPL and forty for NVDA (more than the list shows at once), two
/// dates; no options on anything else.
fn stub_chain(
    _: DataSource,
    underlying: &str,
    expiry: Option<i64>,
) -> Result<OptionChain, ProviderError> {
    if underlying != "AAPL" && underlying != "NVDA" {
        return Ok(OptionChain {
            underlying: underlying.to_owned(),
            ..OptionChain::default()
        });
    }
    let near = option::parse("AAPL261218C00200000")
        .expect("contract")
        .expiry_day;
    let day = expiry.unwrap_or(near);
    let (_, month, date) = civil_from_days(day);
    let side = |letter: char| {
        (0..if underlying == "NVDA" { 40 } else { 7 })
            .map(|step: u32| {
                let strike = 185 + step * 5;
                OptionQuote {
                    symbol: format!(
                        "{underlying}26{month:02}{date:02}{letter}{:08}",
                        strike * 1_000
                    ),
                    strike: f64::from(strike),
                    last: Some((40.0 - f64::from(step) * 5.0).abs() + 1.25),
                    close: None,
                    bid: Some(4.3),
                    ask: Some(4.4),
                    volume: Some(1_200 + u64::from(step)),
                    open_interest: Some(54_000),
                    implied_volatility: Some(0.254),
                    in_the_money: (letter == 'C') == (strike < 202),
                }
            })
            .collect()
    };
    Ok(OptionChain {
        underlying: underlying.to_owned(),
        underlying_price: Some(201.5),
        expiries: vec![near, near + 7],
        expiry: Some(day),
        calls: side('C'),
        puts: side('P'),
    })
}

/// A day that rose, for every market but the ones that have no history.
fn stub_candles(
    source: DataSource,
    symbol: &str,
    _timeframe: Timeframe,
    limit: u32,
) -> Result<Vec<Kline>, ProviderError> {
    if symbol.contains("NOHISTORY") {
        return Err(ProviderError::new(source, ErrorKind::NoData));
    }
    let level = if symbol.starts_with("BTC") {
        75_400.0
    } else if symbol.starts_with("AAPL") {
        226.0
    } else {
        100.0
    };
    Ok((0..i64::from(limit))
        .map(|index| {
            let step = index as f64 / 140.0 + (index % 7) as f64 * 0.0007;
            let close = level * (1.0 + step / 100.0 + ((index as f64 / 9.0).sin()) * 0.0015);
            Kline {
                open_time: index * 900_000,
                close_time: (index + 1) * 900_000 - 1,
                open: close,
                high: close,
                low: close,
                close,
                volume: 0.0,
            }
        })
        .collect())
}

fn stub_coin_names() -> Arc<CoinIndex> {
    Arc::new(CoinIndex::of(&[
        ("bitcoin", "btc", "Bitcoin"),
        ("ethereum", "eth", "Ethereum"),
        ("tether", "usdt", "Tether"),
    ]))
}

fn stub_listed_names() -> Arc<Listed> {
    Arc::new(Listed::default())
}

fn press(key: Key, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers,
    }
}

fn quote(last: f64, change: f64, percent: f64, freshness: Freshness) -> WatchlistQuote {
    WatchlistQuote {
        last: Some(last),
        change: Some(change),
        change_percent: Some(percent),
        freshness,
        ..WatchlistQuote::default()
    }
}

struct Rig {
    screen: Screen,
    picker: SymbolPicker,
    store: SharedStore,
    on_tab: Vec<InstrumentId>,
    quote: Option<WatchlistQuote>,
    replacing: Option<String>,
    overlaid: Vec<InstrumentId>,
    overlays: crate::model::overlay::OverlayList,
    can_overlay: bool,
    cards_on_tab: Vec<PortfolioCard>,
    in_list: Vec<InstrumentId>,
}

impl Rig {
    /// A picker opened on `query`, with the answers in.
    fn new(width: f32, query: &str) -> Self {
        Self::sized(width, 760.0, query)
    }

    fn sized(width: f32, height: f32, query: &str) -> Self {
        let store: SharedStore = Arc::new(Mutex::new(
            crate::store::Store::open_in_memory().expect("in-memory store"),
        ));
        // These fixtures exercise the entire provider catalogue, including unconfigured feeds.
        let mut feeds = feeds::Feeds::default();
        assert!(feeds.save(&store, feeds::Change::All(true)));
        let mut picker = SymbolPicker::with_backend(store.clone(), STUB);
        picker.open(query, None);
        let screen = Screen::new(vec2(width, height));
        egui_extras::install_image_loaders(&screen.ctx);
        let mut rig = Self {
            screen,
            picker,
            store,
            on_tab: Vec::new(),
            quote: None,
            replacing: Some("ETHUSDT".to_owned()),
            overlaid: Vec::new(),
            overlays: Default::default(),
            can_overlay: false,
            cards_on_tab: Vec::new(),
            in_list: Vec::new(),
        };
        rig.settle();
        rig
    }

    /// The middle of the leftmost place `text` is painted: its row in the list.
    fn at_text(&mut self, text: &str) -> egui::Pos2 {
        fn find(shape: &egui::Shape, text: &str, found: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Text(painted) if painted.galley.text() == text => {
                    found.push(painted.pos + painted.galley.size() / 2.0);
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().for_each(|shape| find(shape, text, found));
                }
                _ => {}
            }
        }
        let output = self.frame_with_output(Vec::new()).1;
        let mut found = Vec::new();
        for clipped in &output.shapes {
            find(&clipped.shape, text, &mut found);
        }
        found
            .into_iter()
            .min_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap_or_else(|| panic!("{text} is not painted"))
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Option<Output> {
        self.frame_with_output(events).0
    }

    fn frame_with_output(
        &mut self,
        events: Vec<egui::Event>,
    ) -> (Option<Output>, egui::FullOutput) {
        let mut found = None;
        let picker = &mut self.picker;
        picker.set_overlay_styles(self.overlays.as_slice());
        let env = Env {
            on_tab: &self.on_tab,
            quote: self.quote.as_ref(),
            replacing: self.replacing.as_deref(),
            overlaid: &self.overlaid,
            can_overlay: self.can_overlay,
            cards_on_tab: &self.cards_on_tab,
            in_list: &self.in_list,
        };
        let output = self.screen.run(events, |ui| {
            if let Some(output) = picker.show(ui.ctx(), &env) {
                found = Some(output);
            }
        });
        (found, output)
    }

    /// Whether the picker still waits for something it draws: a search (or the pause before it),
    /// the highlighted asset's other markets, the names or the preview's chart.
    fn is_waiting(&mut self) -> bool {
        if !self.picker.is_open() {
            return false;
        }
        let ctx = self.screen.ctx.clone();
        let highlighted = self.picker.highlighted.as_ref().and_then(Item::market);
        let highlighted = highlighted.cloned();
        self.picker.listing(&ctx).searching
            || self.picker.home.loading()
            || highlighted.is_some_and(|of| self.picker.search.related(&ctx, &of).is_none())
            || self.picker.caches.names.is_loading()
            || self.picker.caches.chart.is_loading(&ctx)
    }

    /// Runs frames until every answer is in and drawn, then a few more for egui's animations
    /// (the harness's clock moves a tenth of a second a frame).
    fn settle(&mut self) {
        /// Frames in a row with nothing to wait for.
        const STILL: usize = 5;
        // Only ends a test whose answer never comes; nothing waits this long when it does.
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut still = 0;
        while still < STILL {
            // Idle on both sides of the frame: it drew every answer and asked for nothing new.
            let idle = !self.is_waiting();
            self.frame(Vec::new());
            if idle && !self.is_waiting() {
                still += 1;
            } else {
                still = 0;
                assert!(Instant::now() < deadline, "the picker never settled");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) -> Option<Output> {
        let output = self.frame(vec![press(key, modifiers)]);
        self.frame(Vec::new());
        output
    }

    fn type_text(&mut self, text: &str) {
        self.frame(vec![egui::Event::Text(text.to_owned())]);
        self.settle();
    }

    /// The captions in the list.
    fn heads(&mut self) -> Vec<String> {
        let ctx = self.screen.ctx.clone();
        let listing = self.picker.listing(&ctx);
        self.picker
            .rows(&listing)
            .heads
            .into_iter()
            .map(|(_, head)| head)
            .collect()
    }

    /// What the list holds now, as the exchanges name the markets.
    fn names(&mut self) -> Vec<String> {
        let ctx = self.screen.ctx.clone();
        let listing = self.picker.listing(&ctx);
        self.picker.rows(&listing).iter().map(item_name).collect()
    }
}

/// What a row is called.
fn item_name(item: &Item) -> String {
    match item {
        Item::Market(result) | Item::Choice(result) => result.symbol.clone(),
        Item::Family(family) => family.key.root.clone(),
        Item::Event(head) => head.title.clone(),
        Item::List(group) => group.name.clone(),
        Item::Tile(tile) => tile.title.clone(),
        Item::Underlying(result) => result.full_symbol.clone(),
        Item::Strike(strike) => strike
            .active()
            .map(|contract| contract.result.full_symbol.clone())
            .unwrap_or_default(),
    }
}

#[test]
fn it_opens_searching_for_the_current_market_with_the_text_selected() {
    let mut rig = Rig::new(1100.0, "BTCUSDT");
    assert!(rig.picker.is_open());
    assert_eq!(rig.picker.query(), "BTCUSDT");
    assert_eq!(rig.names(), ["BTCUSDT"]);
    assert!(rig.screen.ctx.memory(|memory| memory.focused()).is_some());
    // The first thing typed replaces the whole ticker.
    rig.type_text("btc");
    assert_eq!(rig.picker.query(), "btc");
}

#[test]
fn every_exchanges_dollar_markets_of_the_asset_come_before_the_rest() {
    let mut rig = Rig::new(1100.0, "btc");
    let names = rig.names();
    let at = |name: &str| {
        names
            .iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("{name} is listed"))
    };
    let dollars = [
        "BTCUSDT",
        "BTCUSDC",
        "BTCFDUSD",
        "BTC-USD",
        "BTC-USDT",
        "BTC/USDC",
        "BTC",
        "BTC — Grayscale Bitcoin Mini Trust",
    ];
    assert_eq!(names[..dollars.len()], dollars);
    for odd in ["BTCTRY", "BTC-EUR", "ETHBTC", "WBTC/WETH"] {
        assert!(
            at(odd) >= dollars.len(),
            "{odd} comes after the dollar markets"
        );
    }
    // Other quotes of the asset itself come before lookalikes that merely contain it.
    assert!(at("BTCTRY") < at("ETHBTC"));
    assert!(at("BTC-EUR") < at("WBTC/WETH"));
}

#[test]
fn the_arrows_move_the_highlight_and_wrap() {
    let mut rig = Rig::new(1100.0, "btc");
    assert_eq!(rig.picker.highlight, 0);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(rig.picker.highlight, 1);
    rig.key(Key::ArrowUp, Modifiers::NONE);
    rig.key(Key::ArrowUp, Modifiers::NONE);
    let last = rig.names().len() - 1;
    assert_eq!(rig.picker.highlight, last);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(rig.picker.highlight, 0);
}

#[test]
fn return_replaces_with_the_highlighted_market_and_closes() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    let Some(Output::Replace(result)) = output else {
        panic!("expected a replace, got {output:?}");
    };
    assert_eq!(result.symbol, "BTCUSDC");
    assert!(!rig.picker.is_open());
    let recents = recents::load_recents(&rig.store.lock().unwrap());
    assert_eq!(recents[0].full_symbol, "BTCUSDC");
}

#[test]
fn shift_return_adds_instead_of_replacing() {
    let mut rig = Rig::new(1100.0, "btc");
    let output = rig.frame(vec![press(Key::Enter, Modifiers::SHIFT)]);
    assert!(matches!(output, Some(Output::Add(result)) if result.symbol == "BTCUSDT"));
    assert!(!rig.picker.is_open());
}

#[test]
fn option_return_draws_the_market_over_the_chart_and_closes() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.can_overlay = true;
    let output = rig.frame(vec![press(Key::Enter, Modifiers::ALT)]);
    assert!(matches!(output, Some(Output::Overlay(result)) if result.symbol == "BTCUSDT"));
    assert!(!rig.picker.is_open(), "a one-off compare closes the picker");
}

#[test]
fn a_chart_that_takes_no_overlay_ignores_option_return() {
    let mut rig = Rig::new(1100.0, "btc");
    // The key still replaces: the chart is not asked for something it cannot do.
    let output = rig.frame(vec![press(Key::Enter, Modifiers::ALT)]);
    assert!(matches!(output, Some(Output::Replace(_))), "{output:?}");
}

#[test]
fn comparing_keeps_the_picker_open_so_several_markets_can_be_added() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.picker.open_compare();
    assert_eq!(rig.picker.mode(), PickMode::Compare);
    rig.type_text("btc");
    let first = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(first, Some(Output::Overlay(result)) if result.symbol == "BTCUSDT"));
    assert!(rig.picker.is_open());
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let second = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(second, Some(Output::Overlay(result)) if result.symbol == "BTCUSDC"));
    assert!(rig.picker.is_open());
}

#[test]
fn comparing_still_adds_a_chart_on_shift_return_and_then_closes() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.picker.open_compare();
    rig.type_text("btc");
    let output = rig.frame(vec![press(Key::Enter, Modifiers::SHIFT)]);
    assert!(matches!(output, Some(Output::Add(_))));
    assert!(!rig.picker.is_open());
}

#[test]
fn a_market_already_on_the_chart_is_not_picked_again_while_comparing() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.picker.open_compare();
    rig.type_text("btc");
    rig.overlaid = vec![InstrumentId::new(DataSource::Binance, "BTCUSDT")];
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(output.is_none(), "{output:?}");
    assert!(rig.picker.is_open());
}

#[test]
fn the_footer_names_what_return_will_do_in_each_mode() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.can_overlay = true;
    let footer = |rig: &mut Rig| {
        let (_, output) = rig.frame_with_output(Vec::new());
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let texts = footer(&mut rig);
    assert!(texts.iter().any(|t| t == "Replace ETHUSDT"), "{texts:?}");
    assert!(texts.iter().any(|t| t == "Compare"), "{texts:?}");
    rig.picker.open_compare();
    rig.frame(Vec::new());
    let texts = footer(&mut rig);
    assert!(
        texts.iter().any(|t| t == "Compare with ETHUSDT"),
        "{texts:?}"
    );
    assert!(texts.iter().all(|t| t != "Replace ETHUSDT"));
}

#[test]
fn tab_walks_the_market_tabs_and_each_narrows_the_list() {
    let mut rig = Rig::new(1100.0, "btc");
    assert_eq!(rig.picker.scope, Scope::All);
    rig.key(Key::Tab, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.picker.scope, Scope::Stocks);
    assert_eq!(rig.names(), ["BTC — Grayscale Bitcoin Mini Trust"]);
    rig.key(Key::Tab, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.picker.scope, Scope::Etfs);
    assert!(rig.names().is_empty());
    rig.key(Key::Tab, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.picker.scope, Scope::Indices);
    assert!(rig.names().is_empty());
    rig.key(Key::Tab, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.picker.scope, Scope::Crypto);
    assert!(!rig.names().iter().any(|name| name.contains("Grayscale")));
    rig.key(Key::Tab, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.picker.scope, Scope::Forex);
    assert!(!rig.names().iter().any(|name| name.contains("Grayscale")));
    rig.key(Key::Tab, Modifiers::NONE);
    assert_eq!(rig.picker.scope, Scope::Futures);
    rig.key(Key::Tab, Modifiers::NONE);
    assert_eq!(rig.picker.scope, Scope::Options);
    rig.key(Key::Tab, Modifiers::NONE);
    assert_eq!(rig.picker.scope, Scope::Predictions);
    rig.key(Key::Tab, Modifiers::NONE);
    assert_eq!(rig.picker.scope, Scope::Dashboards);
    rig.key(Key::Tab, Modifiers::NONE);
    assert_eq!(rig.picker.scope, Scope::Watchlists);
    rig.key(Key::Tab, Modifiers::NONE);
    assert_eq!(rig.picker.scope, Scope::All);

    // Tab moves no focus: the box still has the keyboard, so typing searches.
    rig.type_text("eth");
    assert_eq!(rig.picker.query(), "eth");
}

/// A picker on the Options tab with AAPL's chain open.
fn apple_chain() -> Rig {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Options);
    rig.type_text("appl");
    assert_eq!(rig.names(), ["AAPL"]);
    // Return on the stock opens its chain instead of picking it.
    assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
    rig.settle();
    rig
}

#[test]
fn a_stock_opens_its_chain_and_return_takes_the_strike_at_the_money() {
    let mut rig = apple_chain();
    assert_eq!(rig.picker.options.underlying(), Some("AAPL"));
    assert_eq!(rig.names().len(), 7);
    let Some(Output::Replace(picked)) = rig.key(Key::Enter, Modifiers::NONE) else {
        panic!("a contract replaces the chart's market");
    };
    // 200 is the strike nearest the share's 201.50.
    assert_eq!(picked.full_symbol, "AAPL261218C00200000");
    assert_eq!(picked.source, DataSource::Yahoo);
    assert!(!rig.picker.is_open());
}

#[test]
fn the_stocks_open_at_their_top_after_a_chain_scrolled_down() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Options);
    rig.picker.open_chain(DataSource::Yahoo, "NVDA");
    rig.settle();
    // Down to the last of the forty, from the one at the money.
    for _ in 0..36 {
        rig.key(Key::ArrowDown, Modifiers::NONE);
    }
    rig.settle();
    rig.key(Key::Escape, Modifiers::NONE);
    rig.settle();
    // In the list at the left, not only in the preview of the highlighted row.
    let first = rig.names()[0].clone();
    assert!(rig.at_text(&first).x < 400.0, "{first} is scrolled out");
}

#[test]
fn the_chain_moves_its_cursor_between_calls_and_puts_narrows_by_strike_and_escape_leads_back_before_it_closes()
 {
    let mut rig = apple_chain();
    assert_eq!(
        rig.picker.highlighted().expect("a call").symbol,
        "AAPL261218C00200000"
    );
    rig.key(Key::ArrowRight, Modifiers::NONE);
    rig.settle();
    // The strike stays; the cursor crosses to its put.
    assert_eq!(
        rig.picker.highlighted().expect("a put").symbol,
        "AAPL261218P00200000"
    );
    assert_eq!(rig.names().len(), 7);
    assert!(rig.names().iter().all(|name| name.contains('P')));
    rig.type_text("19");
    assert_eq!(rig.names(), ["AAPL261218P00190000", "AAPL261218P00195000"]);
    rig.key(Key::Escape, Modifiers::NONE);
    rig.settle();
    assert!(rig.picker.is_open());
    assert_eq!(rig.picker.options.underlying(), None);
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.picker.is_open());
}

#[test]
fn the_sheet_is_wide_only_on_a_chain_and_eases_between_the_two_widths() {
    let mut rig = Rig::sized(1500.0, 760.0, "");
    rig.picker.set_scope(Scope::Options);
    rig.settle();
    // The stocks to choose from fit the ordinary sheet.
    assert_eq!(rig.picker.sheet_width, Some(SIZE.x));
    rig.type_text("AAPL");
    rig.settle();
    rig.key(Key::Enter, Modifiers::NONE);
    // One frame later it is on its way, no further than a step, and not yet there.
    rig.frame(Vec::new());
    let on_the_way = rig.picker.sheet_width.expect("a width");
    assert!(
        on_the_way > SIZE.x && on_the_way < OPTIONS_WIDTH,
        "{on_the_way}"
    );
    rig.settle();
    assert_eq!(rig.picker.sheet_width, Some(OPTIONS_WIDTH));
    rig.key(Key::Escape, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.picker.sheet_width, Some(SIZE.x));
}

/// Where the put of `strike` is painted: well to the right of the strike's plate.
fn put_of(rig: &mut Rig, strike: &str) -> egui::Pos2 {
    rig.at_text(strike) + egui::vec2(190.0, 0.0)
}

#[test]
fn the_pointer_moves_the_cursor_to_the_half_it_is_over_and_a_click_picks_that_contract() {
    let mut rig = apple_chain();
    let put = put_of(&mut rig, "205");
    rig.frame(vec![egui::Event::PointerMoved(put)]);
    rig.frame(vec![egui::Event::PointerMoved(put + egui::vec2(1.0, 0.0))]);
    // The highlighted row is read at the start of the next frame.
    rig.frame(Vec::new());
    assert_eq!(
        rig.picker.highlighted().expect("a put").symbol,
        "AAPL261218P00205000"
    );
    let Some(Output::Replace(picked)) = rig.frame(click_at(put)) else {
        panic!("a click on a put replaces the chart's market");
    };
    assert_eq!(picked.full_symbol, "AAPL261218P00205000");
}

#[test]
fn the_share_s_price_is_a_line_between_its_strikes_and_each_side_shows_its_open_interest() {
    let mut rig = apple_chain();
    // 201.50: the line is over 205, whose row is under it.
    let line = rig.at_text("AAPL 201.50");
    let strike_200 = rig.at_text("200");
    let strike_205 = rig.at_text("205");
    assert!(strike_200.y < line.y && line.y < strike_205.y);
    for caption in [
        "Calls",
        "Puts",
        "Strike",
        "Bid",
        "Ask",
        "Open int.",
        "Volume",
    ] {
        rig.at_text(caption);
    }
}

#[test]
fn a_letter_in_a_chain_searches_for_another_stock() {
    let mut rig = apple_chain();
    rig.type_text("m");
    assert_eq!(rig.picker.options.underlying(), None);
    assert_eq!(rig.picker.query(), "m");
}

#[test]
fn another_tab_does_not_inherit_a_chains_strike_filter() {
    let mut rig = apple_chain();
    rig.type_text("19");
    rig.picker.set_scope(Scope::All);
    assert_eq!(rig.picker.query(), "");
    rig.picker.set_scope(Scope::Options);
    assert_eq!(rig.picker.options.underlying(), None);
}

#[test]
fn a_chart_of_an_option_opens_its_chain_at_its_strike() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker
        .open("AAPL261218P00210000", Some(DataSource::Alpaca));
    rig.settle();
    assert_eq!(rig.picker.options.source(), Some(DataSource::Alpaca));
    assert_eq!(rig.picker.scope, Scope::Options);
    assert_eq!(rig.picker.query(), "");
    let highlighted = rig.picker.highlighted().expect("a contract");
    assert_eq!(highlighted.symbol, "AAPL261218P00210000");
    rig.settle();
}

#[test]
fn a_stock_without_options_says_so_and_leads_back() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Options);
    rig.picker.open_chain(DataSource::Yahoo, "MSFT");
    rig.settle();
    assert!(rig.names().is_empty());
    rig.at_text("No options for MSFT");
    rig.key(Key::Backspace, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.picker.options.underlying(), None);
    // Before anything is typed the well-known stocks are offered.
    assert_eq!(rig.heads(), ["Popular"]);
}

#[test]
fn the_previews_button_opens_a_stocks_option_chain() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.caches.preview = true;
    rig.picker.set_scope(Scope::Options);
    rig.settle();
    assert_eq!(rig.picker.options.underlying(), None);
    let target = egui::Id::unique("symbol_picker_action")
        .with(Some(rig.picker.highlighted().unwrap().key()));
    let button = rig
        .screen
        .ctx
        .read_response(target)
        .expect("the preview's button")
        .rect
        .center();
    rig.frame(vec![egui::Event::PointerMoved(button)]);
    assert!(rig.frame(click_at(button)).is_none());
    assert!(rig.picker.options.underlying().is_some());
}

#[test]
fn the_source_chosen_for_a_stock_lists_its_chain() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Options);
    assert_eq!(
        rig.picker.scope.venues(),
        [DataSource::Alpaca, DataSource::Yahoo, DataSource::Ibkr]
    );
    // Before anything is typed the stocks are the keyless source's, unless another is chosen.
    rig.settle();
    let popular = rig.picker.highlighted().expect("a stock");
    assert_eq!(popular.source, DataSource::Yahoo);
    rig.picker.set_venue(Some(DataSource::Alpaca));
    rig.settle();
    let popular = rig.picker.highlighted().expect("a stock");
    assert_eq!(popular.source, DataSource::Alpaca);
    rig.picker.open_chain(DataSource::Alpaca, "AAPL");
    rig.settle();
    let contract = rig.picker.highlighted().expect("a contract");
    assert_eq!(contract.source, DataSource::Alpaca);
    assert_eq!(contract.symbol, "AAPL261218C00200000");
    // Tests run with no key saved: an Alpaca contract is held back like its shares.
    assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
    assert_eq!(
        rig.picker.pick_needs_credentials,
        Some(SettingsPage::Alpaca)
    );
}

#[test]
fn provider_help_stays_on_yahoo_while_the_initial_symbol_is_replaced() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_on_feed("NVDA", DataSource::Yahoo);
    rig.settle();
    assert_eq!(rig.picker.lookup().venue, Some(DataSource::Yahoo));
    rig.type_text("appl");
    assert_eq!(rig.picker.lookup().venue, Some(DataSource::Yahoo));
    assert_eq!(rig.names(), ["AAPL — Apple Inc."]);
}

#[test]
fn a_venue_narrows_the_list_to_one_exchange() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.picker.set_venue(Some(DataSource::Coinbase));
    rig.settle();
    assert_eq!(rig.names(), ["BTC-USD", "BTC-USDT", "BTC-EUR"]);
    // A venue the next scope does not list is dropped with it.
    rig.picker.set_scope(Scope::Stocks);
    assert_eq!(rig.picker.venue, None);
}

#[test]
fn a_stock_needs_an_alpaca_key_before_it_opens() {
    let mut rig = Rig::new(1100.0, "aapl");
    // Tests run with no key saved.
    assert_eq!(rig.names(), ["AAPL — Apple Inc."]);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(output.is_none());
    assert!(rig.picker.is_open());
    assert_eq!(
        rig.picker.pick_needs_credentials,
        Some(SettingsPage::Alpaca)
    );
}

#[test]
fn opening_an_oanda_market_without_credentials_prompts_for_oanda_settings() {
    let mut rig = Rig::new(1100.0, "eurusd");
    assert_eq!(rig.names(), ["EUR_USD"]);
    assert!(
        rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
            .is_none()
    );
    let lookup = rig.picker.lookup();
    let listing = rig.picker.listing(&rig.screen.ctx);
    let notice = rig.picker.notice(&listing, &lookup).expect("setup prompt");
    assert_eq!(notice.settings, Some(SettingsPage::Oanda));
}

#[test]
fn a_missing_alpaca_key_is_a_card_with_a_settings_button_not_a_hint() {
    let mut rig = Rig::new(1100.0, "eth");
    let ctx = rig.screen.ctx.clone();
    let lookup = rig.picker.lookup();
    let listing = rig.picker.listing(&ctx);
    let notice = rig
        .picker
        .notice(&listing, &lookup)
        .expect("stocks cannot be searched");
    assert_eq!(notice.title, "Get deeper stock history with Alpaca");
    assert_eq!(notice.settings, Some(SettingsPage::Alpaca));
    // Another failure of the stock search has nothing to set up.
    let mut listing = rig.picker.listing(&ctx);
    listing.errors = vec![(
        DataSource::Alpaca,
        ProviderError::http(
            DataSource::Alpaca,
            http::Error::Network("timed out".to_owned()),
        ),
    )];
    let notice = rig.picker.notice(&listing, &lookup).expect("a failure");
    assert_eq!(notice.title, "Stocks could not be searched");
    assert_eq!(notice.settings, None);
    // Nothing to say while stocks are not in the scope.
    rig.picker.set_scope(Scope::Crypto);
    rig.settle();
    let lookup = rig.picker.lookup();
    let listing = rig.picker.listing(&ctx);
    assert!(rig.picker.notice(&listing, &lookup).is_none());
}

#[test]
fn a_missing_oanda_login_prompts_only_where_oanda_is_the_venue() {
    // On the broad All tab the missing Oanda login is not the empty state: the ordinary
    // no-results message stays, naming every venue searched.
    let mut rig = Rig::new(1100.0, "");
    rig.type_text("zzz");
    let shown = texts(&mut rig);
    assert!(
        shown.iter().any(|text| text
            == "Nothing matches “zzz”. Searched: Binance, Coinbase, OKX, Kraken, Bybit, Bitget, KuCoin, BingX, Gate.io, MEXC, Bitvavo, Bitstamp, Bitpanda, Robinhood, Hyperliquid, CRYPTOCAP, DEXScreener, CoinGecko, Alpaca, Yahoo Finance, Interactive Brokers, Charles Schwab, Massive, Vietcap, Moscow Exchange, Tiingo, Oanda, Twelve Data, biquote, and Deriv."),
        "{shown:?}"
    );
    assert!(
        !shown
            .iter()
            .any(|text| text == "Oanda could not be searched"),
        "{shown:?}"
    );
    let ctx = rig.screen.ctx.clone();
    let lookup = rig.picker.lookup();
    let listing = rig.picker.listing(&ctx);
    // The Alpaca card still shows (as it always did on All); no Oanda card does.
    assert_eq!(
        rig.picker
            .notice(&listing, &lookup)
            .and_then(|n| n.settings),
        Some(SettingsPage::Alpaca),
        "no Oanda credential card on the All tab"
    );

    // On the Forex tab Tiingo still answers, so the missing Oanda login is no card there either.
    rig.picker.set_scope(Scope::Forex);
    rig.settle();
    let ctx = rig.screen.ctx.clone();
    let lookup = rig.picker.lookup();
    let listing = rig.picker.listing(&ctx);
    assert!(rig.picker.notice(&listing, &lookup).is_none());
    let shown = texts(&mut rig);
    assert!(
        shown.iter().any(|text| text
            == "Nothing matches “zzz”. Searched: Yahoo Finance, Interactive Brokers, Charles Schwab, Massive, Tiingo, Oanda, Twelve Data, and biquote."),
        "{shown:?}"
    );

    // An OANDA: prefix on the All tab targets Oanda the same way.
    let mut rig = Rig::new(1100.0, "");
    rig.type_text("oanda:zzz");
    let ctx = rig.screen.ctx.clone();
    let lookup = rig.picker.lookup();
    assert_eq!(lookup.venue, Some(DataSource::Oanda));
    let listing = rig.picker.listing(&ctx);
    let notice = rig.picker.notice(&listing, &lookup).expect("a notice");
    assert_eq!(notice.settings, Some(SettingsPage::Oanda));
}

#[test]
fn a_closed_alpaca_offer_stays_closed_but_still_explains_an_alpaca_search() {
    let mut rig = Rig::new(1100.0, "eth");
    let ctx = rig.screen.ctx.clone();
    let offer = |rig: &mut Rig| {
        let lookup = rig.picker.lookup();
        let listing = rig.picker.listing(&ctx);
        rig.picker.notice(&listing, &lookup)
    };
    assert!(offer(&mut rig).expect("the offer").dismissible);
    rig.picker.dismiss_offer(&ctx);
    assert!(offer(&mut rig).is_none());
    // Reopening reads the choice back.
    rig.picker.open("eth", None);
    rig.settle();
    assert!(offer(&mut rig).is_none());
    // Asked for by name, Alpaca finds nothing without a key: the card says why.
    rig.picker.open("alpaca:eth", None);
    rig.settle();
    let notice = offer(&mut rig).expect("why nothing was found");
    assert_eq!(notice.settings, Some(SettingsPage::Alpaca));
    assert!(!notice.dismissible);
}

#[test]
fn clicking_the_close_button_puts_the_alpaca_offer_away() {
    let mut rig = Rig::new(1100.0, "eth");
    let title = "Get deeper stock history with Alpaca";
    assert!(texts(&mut rig).iter().any(|text| text == title));
    let close = rig
        .screen
        .ctx
        .read_response(egui::Id::unique("symbol_picker_notice_close"))
        .expect("a close button")
        .rect
        .center();
    rig.frame(vec![egui::Event::PointerMoved(close)]);
    assert!(rig.frame(click_at(close)).is_none());
    assert!(!texts(&mut rig).iter().any(|text| text == title));
    assert!(rig.picker.is_open());
}

fn lists() -> Vec<WatchlistGroup> {
    vec![
        WatchlistGroup {
            name: "Favorites".into(),
            markets: vec![
                pair(DataSource::Binance, "BTCUSDT", "BTC", "USDT"),
                pair(DataSource::Coinbase, "ETH-USD", "ETH", "USD"),
            ],
        },
        WatchlistGroup {
            name: "Stocks".into(),
            markets: vec![SearchResult::new(
                DataSource::Alpaca,
                "AAPL — Apple Inc.",
                "AAPL",
            )],
        },
    ]
}

/// What a frame of the picker costs by how many markets it lists.
#[test]
#[ignore = "benchmark"]
fn long_result_list_frame_cost() {
    println!("markets  cpu ms/frame");
    for count in [1, 10, 50, 400, 2_000] {
        let mut rig = Rig::new(1100.0, "");
        rig.picker.set_scope(Scope::Watchlists);
        rig.picker.set_watchlists(vec![WatchlistGroup {
            name: "Long".into(),
            // Vietnamese shares: no logo is looked for, so nothing goes to the network.
            markets: (0..count)
                .map(|index| {
                    SearchResult::new(DataSource::Vci, format!("V{index}"), format!("V{index}"))
                })
                .collect(),
        }]);
        rig.settle();
        let cpu = crate::ui::render_tests::frame_cost(|_| rig.frame_with_output(Vec::new()).1);
        println!("{count:>7} {cpu:>13.3}");
    }
}

#[test]
fn the_watchlists_tab_lists_each_list_in_order_and_filters_without_searching() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Watchlists);
    assert!(rig.picker.wants_watchlists());
    assert!(rig.names().is_empty(), "nothing before the lists arrive");
    rig.picker.set_watchlists(lists());
    assert_eq!(rig.names(), ["BTCUSDT", "ETH-USD", "AAPL — Apple Inc."]);
    assert_eq!(rig.heads(), ["Favorites", "Stocks"]);
    // The box filters what the lists hold; a list with no match loses its caption.
    rig.type_text("eth");
    assert_eq!(rig.names(), ["ETH-USD"]);
    assert_eq!(rig.heads(), ["Favorites"]);
    // A venue narrows it too.
    rig.picker.query.clear();
    rig.picker.set_venue(Some(DataSource::Alpaca));
    assert_eq!(rig.names(), ["AAPL — Apple Inc."]);
    // Return opens the highlighted market.
    rig.picker.set_venue(None);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(output, Some(Output::Replace(result)) if result.symbol == "ETH-USD"));
}

#[test]
fn a_fund_is_listed_on_the_etfs_tab_and_on_all_but_not_among_the_stocks() {
    let mut rig = Rig::new(1100.0, "spy");
    rig.settle();
    assert_eq!(
        rig.names(),
        ["SPY — SPDR S&P 500 ETF Trust", "SPYG — Spyglass Corp."]
    );
    rig.picker.set_scope(Scope::Stocks);
    rig.settle();
    assert_eq!(rig.names(), ["SPYG — Spyglass Corp."]);
    rig.picker.set_scope(Scope::Etfs);
    rig.settle();
    assert_eq!(rig.names(), ["SPY — SPDR S&P 500 ETF Trust"]);
    // The options of a fund are looked for beside the shares'.
    rig.picker.set_scope(Scope::Options);
    rig.settle();
    assert_eq!(rig.names().len(), 2);
}

#[test]
fn a_fund_says_so_in_its_kind_column_and_the_empty_tabs_offer_the_well_known_ones() {
    let fund =
        SearchResult::new(DataSource::Alpaca, "SPY — SPDR S&P 500 ETF Trust", "SPY").fund(true);
    let share = SearchResult::new(DataSource::Alpaca, "AAPL — Apple Inc.", "AAPL");
    assert_eq!(super::search::hit_kind(&fund), "ETF");
    assert_eq!(super::search::trading_kind(&fund), "ETF");
    assert_eq!(super::search::hit_kind(&share), "Stock");
    let popular = super::search::popular();
    let in_tab = |scope: Scope| -> Vec<String> {
        popular
            .iter()
            .filter(|hit| scope.shows(hit))
            .map(|hit| hit.full_symbol.clone())
            .collect()
    };
    let funds = in_tab(Scope::Etfs);
    assert!(
        funds.iter().any(|ticker| ticker == "SPY") && funds.len() >= 8,
        "{funds:?}"
    );
    let stocks = in_tab(Scope::Stocks);
    assert!(stocks.iter().any(|ticker| ticker == "AAPL"));
    assert!(
        stocks.iter().all(|ticker| !funds.contains(ticker)),
        "{stocks:?}"
    );
}

#[test]
fn escape_closes() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.picker.is_open());
    assert!(rig.picker.highlighted().is_none());
}

fn click_at(pos: egui::Pos2) -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        })
        .into()
}

fn right_click_at(pos: egui::Pos2) -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        })
        .into()
}

/// Right-clicks the second row, then clicks `offset` below the pointer, where the menu's rows are.
fn pick_from_the_row_menu(rig: &mut Rig, offset: f32) -> Option<Output> {
    // The list starts at y = 167 in a 1100 x 760 window; a row is 56 tall.
    let row = rig.at_text("BTCUSDC");
    rig.frame(vec![egui::Event::PointerMoved(row)]);
    rig.frame(right_click_at(row));
    rig.settle();
    let item = row + vec2(24.0, offset);
    rig.frame(vec![egui::Event::PointerMoved(item)]);
    let output = rig.frame(click_at(item));
    rig.frame(Vec::new());
    output
}

#[test]
fn right_clicking_a_row_offers_replace_and_add_as_new_chart() {
    let mut rig = Rig::new(1100.0, "btc");
    let output = pick_from_the_row_menu(&mut rig, 18.0);
    let Some(Output::Replace(result)) = output else {
        panic!("the first item replaces, got {output:?}");
    };
    assert_eq!(result.symbol, "BTCUSDC", "the row that was right-clicked");
    assert!(!rig.picker.is_open());

    let mut rig = Rig::new(1100.0, "btc");
    let output = pick_from_the_row_menu(&mut rig, 18.0 + 24.0);
    assert!(
        matches!(&output, Some(Output::Add(result)) if result.symbol == "BTCUSDC"),
        "the second item adds, got {output:?}"
    );
}

#[test]
fn a_chart_that_takes_overlays_adds_compare_to_the_row_menu() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.can_overlay = true;
    // Replace, Compare with ETHUSDT, Add to this tab.
    let output = pick_from_the_row_menu(&mut rig, 18.0 + 24.0);
    assert!(
        matches!(&output, Some(Output::Overlay(result)) if result.symbol == "BTCUSDC"),
        "the second item compares, got {output:?}"
    );
    let mut rig = Rig::new(1100.0, "btc");
    rig.can_overlay = true;
    let output = pick_from_the_row_menu(&mut rig, 18.0 + 48.0);
    assert!(
        matches!(&output, Some(Output::Add(_))),
        "the third adds, got {output:?}"
    );
}

#[test]
fn with_no_chart_to_replace_the_menu_only_adds() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.replacing = None;
    let output = pick_from_the_row_menu(&mut rig, 18.0);
    assert!(matches!(&output, Some(Output::Add(result)) if result.symbol == "BTCUSDC"));
}

#[test]
fn typing_still_searches_after_a_click_on_a_tab_or_a_menu() {
    let mut rig = Rig::new(1100.0, "BTCUSDT");
    let search = Id::unique("symbol_picker_search");
    let has_keyboard = |rig: &Rig| rig.screen.ctx.memory(|memory| memory.has_focus(search));
    let click = |rig: &mut Rig, pos: egui::Pos2| {
        rig.frame(vec![egui::Event::PointerMoved(pos)]);
        // A person's press and release come in frames of their own.
        for event in click_at(pos) {
            rig.frame(vec![event]);
        }
        rig.settle();
    };

    let crypto = rig.at_text("Crypto");
    click(&mut rig, crypto);
    assert_eq!(rig.picker.scope, Scope::Crypto);
    // The text it opened with is still selected, so typing replaces it.
    rig.type_text("btc");
    assert_eq!(rig.picker.query(), "btc");

    // The box does not take the keyboard back while a menu is open, and does once it closes.
    let row = rig.at_text("BTCUSDC");
    rig.frame(vec![egui::Event::PointerMoved(row)]);
    rig.frame(right_click_at(row));
    rig.settle();
    assert!(egui::Popup::is_any_open(&rig.screen.ctx));
    assert!(!has_keyboard(&rig));
    let beside = rig.at_text("Crypto");
    click(&mut rig, beside);
    assert!(!egui::Popup::is_any_open(&rig.screen.ctx));
    assert!(has_keyboard(&rig));
}

#[test]
fn a_click_outside_the_sheet_closes_it_and_a_click_inside_does_not() {
    let mut rig = Rig::new(1100.0, "btc");
    // The footer is inside the modal at any sheet height.
    let footer = rig.at_text("Navigate");
    rig.frame(vec![egui::Event::PointerMoved(footer)]);
    rig.frame(click_at(footer));
    rig.frame(Vec::new());
    assert!(rig.picker.is_open(), "a click in the sheet leaves it open");
    rig.frame(vec![egui::Event::PointerMoved(pos2(6.0, 6.0))]);
    rig.frame(click_at(pos2(6.0, 6.0)));
    rig.frame(Vec::new());
    assert!(!rig.picker.is_open(), "a click outside closes it");
}

#[test]
fn an_empty_box_lists_the_recent_picks_in_scope() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    rig.picker.open("", None);
    rig.settle();
    assert_eq!(rig.names(), ["BTCUSDT"]);
    assert_eq!(rig.heads(), ["Recent"]);
    // Nothing recent in this scope: the popular stocks stand in.
    rig.picker.set_scope(Scope::Stocks);
    assert_eq!(rig.heads(), ["Popular"]);
    assert_eq!(rig.names()[0], "AAPL");
}

#[test]
fn before_anything_is_picked_the_popular_markets_are_listed() {
    let mut rig = Rig::new(1100.0, "");
    assert_eq!(rig.heads(), ["Popular"]);
    let names = rig.names();
    assert_eq!(names[0], "BTCUSDT");
    assert!(names.contains(&"AAPL".to_owned()));
    rig.picker.set_scope(Scope::Crypto);
    assert!(rig.names().iter().all(|name| name.ends_with("USDT")));
    // Return opens the first of them.
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(output, Some(Output::Replace(result)) if result.symbol == "BTCUSDT"));
}

#[test]
fn the_highlighted_market_is_the_one_the_workspace_prices() {
    let mut rig = Rig::new(1100.0, "btc");
    let market = rig.picker.highlighted().expect("a row is highlighted");
    assert_eq!(
        market.key(),
        InstrumentId::new(DataSource::Binance, "BTCUSDT").key()
    );
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let next = rig.picker.highlighted().expect("another row");
    assert_ne!(market.key(), next.key());
}

#[test]
fn it_draws_at_every_size_with_and_without_the_detail_panel() {
    for width in [480.0, 568.0, 700.0, 780.0, 1100.0] {
        let mut rig = Rig::new(width, "btc");
        rig.quote = Some(quote(76_075.70, 208.12, 0.27, Freshness::Live));
        rig.on_tab = vec![InstrumentId::new(DataSource::Binance, "BTCUSDT")];
        rig.settle();
        rig.picker.set_scope(Scope::Stocks);
        rig.settle();
    }
}

/// The text the last frame drew, as the footer and the rows say it.
fn texts(rig: &mut Rig) -> Vec<String> {
    let (_, output) = rig.frame_with_output(Vec::new());
    output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

/// A picker on the Predictions tab with the stub's answers to "fed" in.
fn predictions_rig() -> Rig {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Predictions);
    rig.type_text("fed");
    rig
}

/// The choice rows of the open event called `title`.
fn choice_of(rig: &mut Rig, label: &str) -> Item {
    let ctx = rig.screen.ctx.clone();
    let listing = rig.picker.listing(&ctx);
    rig.picker
        .rows(&listing)
        .items
        .into_iter()
        .find(|item| matches!(item, Item::Choice(result) if result.symbol == label))
        .unwrap_or_else(|| panic!("{label} is listed"))
}

#[test]
fn the_predictions_tab_groups_choices_under_their_event_and_folds_them() {
    let mut rig = predictions_rig();
    // Providers answer in order; several events start folded, and a lone choice is a market.
    assert_eq!(rig.names(), ["Fed decision", "Yes", "Fed rate"]);
    assert!(rig.heads().is_empty(), "answers to a query have no caption");
    // Return on a header shows its choices, likeliest first, and picks nothing.
    let output = rig.key(Key::Enter, Modifiers::NONE);
    assert!(output.is_none(), "{output:?}");
    assert_eq!(
        rig.names(),
        ["Fed decision", "Hold", "Cut", "Hike", "Yes", "Fed rate"]
    );
    rig.key(Key::Enter, Modifiers::NONE);
    assert_eq!(rig.names(), ["Fed decision", "Yes", "Fed rate"]);
    assert!(rig.picker.is_open());
}

#[test]
fn a_venue_narrows_the_predictions_to_one_provider() {
    let mut rig = predictions_rig();
    rig.picker.set_venue(Some(DataSource::Kalshi));
    rig.settle();
    // One event alone starts open.
    assert_eq!(rig.names(), ["Fed rate", "Above 5%", "Below 5%"]);
    rig.picker.set_venue(Some(DataSource::Polymarket));
    rig.settle();
    assert_eq!(rig.names(), ["Fed decision", "Yes"]);
}

#[test]
fn return_on_a_lone_prediction_choice_uses_it_like_any_market() {
    let mut rig = predictions_rig();
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    let Some(Output::Replace(result)) = output else {
        panic!("expected a replace, got {output:?}");
    };
    assert_eq!(result.symbol, "Yes");
    assert_eq!(result.event.expect("event").title, "Rain tomorrow?");
    // Predictions are never remembered as recent markets.
    assert!(recents::load_recents(&rig.store.lock().unwrap()).is_empty());
}

#[test]
fn ticked_choices_are_charted_together_led_by_the_first_in_event_order() {
    let mut rig = predictions_rig();
    rig.key(Key::Enter, Modifiers::NONE);
    for label in ["Cut", "Hold"] {
        let item = choice_of(&mut rig, label);
        rig.picker.tick(&item);
    }
    assert_eq!(predictions::ticked_count(rig.picker.ticked.as_ref()), 2);
    assert!(
        texts(&mut rig).iter().any(|text| text == "Chart 2 choices"),
        "the footer offers to chart them"
    );
    // Return on a choice of that event takes every tick, not just the row.
    rig.key(Key::ArrowDown, Modifiers::NONE);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    let Some(Output::Replace(result)) = output else {
        panic!("expected a replace, got {output:?}");
    };
    let series = result.event.expect("event").series;
    let labels: Vec<&str> = series.iter().map(|choice| choice.label.as_str()).collect();
    assert_eq!(labels, ["Hold", "Cut"]);
    assert_eq!(result.symbol, "Hold");
}

#[test]
fn one_ticked_choice_gets_its_own_button_and_is_what_return_takes() {
    let mut rig = predictions_rig();
    rig.key(Key::Enter, Modifiers::NONE);
    let item = choice_of(&mut rig, "Cut");
    rig.picker.tick(&item);
    assert!(
        texts(&mut rig).iter().any(|text| text == "Chart 1 choice"),
        "the footer offers to chart it"
    );
    // Return on another choice of the event takes the tick, not the highlighted row.
    rig.key(Key::ArrowDown, Modifiers::NONE);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    let Some(Output::Replace(result)) = output else {
        panic!("expected a replace, got {output:?}");
    };
    assert_eq!(result.symbol, "Cut");
    // Unticking it takes the button away again.
    rig.picker.tick(&item);
    assert!(
        texts(&mut rig)
            .iter()
            .all(|text| !text.starts_with("Chart ") || text.ends_with("chart"))
    );
}

#[test]
fn a_watchlist_names_the_button_for_ticked_choices_as_an_add() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_for_watchlist("Favorites");
    rig.picker.set_scope(Scope::Predictions);
    rig.type_text("fed");
    rig.key(Key::Enter, Modifiers::NONE);
    for label in ["Cut", "Hold"] {
        let item = choice_of(&mut rig, label);
        rig.picker.tick(&item);
    }
    assert!(texts(&mut rig).iter().any(|text| text == "Add 2 choices"));
}

#[test]
fn ticks_do_not_follow_the_user_to_another_event_or_tab() {
    let mut rig = predictions_rig();
    rig.key(Key::Enter, Modifiers::NONE);
    for label in ["Cut", "Hold"] {
        let item = choice_of(&mut rig, label);
        rig.picker.tick(&item);
    }
    // Return elsewhere (the lone choice) uses that row alone.
    for _ in 0..4 {
        rig.key(Key::ArrowDown, Modifiers::NONE);
    }
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(
        matches!(&output, Some(Output::Replace(r)) if r.symbol == "Yes" && r.event.as_ref().is_some_and(|e| e.series.is_empty())),
        "{output:?}"
    );

    let mut rig = predictions_rig();
    rig.key(Key::Enter, Modifiers::NONE);
    let item = choice_of(&mut rig, "Cut");
    rig.picker.tick(&item);
    rig.picker.set_scope(Scope::All);
    assert!(rig.picker.ticked.is_none());
}

#[test]
fn an_empty_predictions_box_lists_the_trending_events() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Predictions);
    rig.settle();
    assert_eq!(rig.heads(), ["Trending on Polymarket"]);
    assert_eq!(rig.names(), ["Election", "Yes"]);
    // Kalshi cannot say what is busiest: nothing is listed, and the topics stay.
    rig.picker.set_venue(Some(DataSource::Kalshi));
    rig.settle();
    assert!(rig.names().is_empty());
    assert!(rig.heads().is_empty());
    rig.picker.set_venue(None);
    assert_eq!(rig.names(), ["Election", "Yes"]);
}

#[test]
fn a_provider_that_fails_is_named_and_the_others_still_answer() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Predictions);
    rig.type_text("boom");
    let ctx = rig.screen.ctx.clone();
    let listing = rig.picker.listing(&ctx);
    assert_eq!(listing.errors.len(), 1);
    assert_eq!(listing.errors[0].0, DataSource::Kalshi);
    assert!(rig.names().is_empty());
}

fn portfolios() -> Vec<Portfolio> {
    vec![Portfolio::new(1, "Main", 0), Portfolio::new(2, "Alts", 0)]
}

fn dashboards_rig(with_portfolios: bool) -> Rig {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Dashboards);
    assert!(rig.picker.wants_portfolios());
    if with_portfolios {
        rig.picker.set_portfolios(portfolios());
    }
    rig.settle();
    rig
}

#[test]
fn the_empty_indices_tab_lists_every_index_that_is_known_under_its_own_caption() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Indices);
    rig.settle();
    assert_eq!(
        rig.heads(),
        [
            "US indices",
            "Crypto market cap",
            "Vietnam indices",
            "Synthetic indices"
        ]
    );
    let names = rig.names();
    assert_eq!(names.len(), 11 + 6 + 6 + 52, "{names:?}");
    assert_eq!(names[11], "TOTAL — Crypto Total Market Cap");
    assert!(names.contains(&"BTC.D — Bitcoin Dominance".to_owned()));
    assert!(names.contains(&"VNINDEX — VN-Index".to_owned()));
    // The caps are one provider's: narrowed to it, they stand alone under their own caption.
    rig.picker.set_venue(Some(DataSource::CryptoCap));
    assert_eq!(rig.heads(), ["Crypto market cap"]);
    assert_eq!(rig.names().len(), 6);
    // Vietcap's boards stand alone the same way, narrowed to it.
    rig.picker.set_venue(Some(DataSource::Vci));
    assert_eq!(rig.heads(), ["Vietnam indices"]);
    assert_eq!(rig.names().len(), 6);
    // And Deriv's.
    rig.picker.set_venue(Some(DataSource::Deriv));
    assert_eq!(rig.heads(), ["Synthetic indices"]);
    assert_eq!(rig.names().len(), 52);
    // The stock tab does not list them. The crypto tab lists what is typed, below.
    rig.picker.set_venue(None);
    rig.picker.set_scope(Scope::Stocks);
    rig.settle();
    assert!(!rig.names().iter().any(|name| name.starts_with("TOTAL")));
    // Its box is empty to popular markets (or recent picks), not to a headed list of the six.
    rig.picker.set_scope(Scope::Crypto);
    rig.settle();
    assert_eq!(rig.heads(), ["Popular"]);
}

#[test]
fn a_crypto_market_cap_is_listed_on_the_crypto_tab_above_the_tokens_that_carry_its_name() {
    for scope in [Scope::All, Scope::Crypto, Scope::Indices] {
        let mut rig = Rig::new(1100.0, "");
        rig.picker.set_scope(scope);
        rig.type_text("total");
        let names = rig.names();
        let cap = names
            .iter()
            .position(|name| name.starts_with("TOTAL — "))
            .unwrap_or_else(|| panic!("{scope:?}: {names:?}"));
        match names.iter().position(|name| name == "TOTAL/USDC") {
            // A token called TOTAL on a DEX is on the tabs of tokens, behind the index.
            Some(pool) => assert!(cap < pool, "{scope:?}: {names:?}"),
            None => assert_eq!(scope, Scope::Indices, "{scope:?}: {names:?}"),
        }
    }
}

#[test]
fn the_dashboards_tab_lists_the_indices_then_the_portfolio_views() {
    let mut rig = dashboards_rig(true);
    let names = rig.names();
    assert_eq!(names.len(), 8, "{names:?}");
    assert_eq!(names[0], "Altcoin Season History");
    assert_eq!(names[4], "Portfolio Value Chart");
    assert_eq!(rig.heads(), ["Crypto sentiment", "Portfolio"]);
    // Nothing on this tab has a price to fetch.
    assert!(rig.picker.highlighted().is_none());
    rig.type_text("allocation");
    assert_eq!(rig.names(), ["Allocation"]);
}

#[test]
fn an_index_replaces_the_chart_like_a_market_and_a_view_adds_a_card() {
    let mut rig = dashboards_rig(true);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    let Some(Output::Replace(result)) = output else {
        panic!("an index replaces, got {output:?}");
    };
    assert_eq!(result.source, DataSource::CoinMarketCap);
    assert_eq!(
        result.full_symbol,
        local_charts_market_core::market::cmc::CHART_TYPES[0].0
    );
    assert!(recents::load_recents(&rig.store.lock().unwrap()).is_empty());

    let mut rig = dashboards_rig(true);
    for _ in 0..4 {
        rig.key(Key::ArrowDown, Modifiers::NONE);
    }
    assert!(texts(&mut rig).iter().any(|text| text == "Add card"));
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    let Some(Output::AddCard(card)) = output else {
        panic!("a view adds a card, got {output:?}");
    };
    assert_eq!((card.kind, card.portfolio_id), (CardKind::ValueChart, None));
}

#[test]
fn the_portfolio_filter_scopes_the_cards() {
    let mut rig = dashboards_rig(true);
    rig.picker.set_filter(Filter::Portfolio(Some(2)));
    for _ in 0..5 {
        rig.key(Key::ArrowDown, Modifiers::NONE);
    }
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    let Some(Output::AddCard(card)) = output else {
        panic!("a view adds a card, got {output:?}");
    };
    assert_eq!((card.kind, card.portfolio_id), (CardKind::Value, Some(2)));
    // The filter is the portfolios', not the exchanges'.
    let menu = rig.picker.filter_menu().expect("a filter");
    assert_eq!(menu.label, "Alts");
    assert!(menu.active);
}

#[test]
fn without_a_portfolio_the_tab_offers_the_indices_and_says_where_views_come_from() {
    let mut rig = dashboards_rig(false);
    assert_eq!(rig.names().len(), 4);
    assert_eq!(rig.heads(), ["Crypto sentiment"]);
    let ctx = rig.screen.ctx.clone();
    let listing = rig.picker.listing(&ctx);
    assert!(rig.picker.rows(&listing).note.is_some());
    assert!(rig.picker.filter_menu().is_none(), "nothing to filter by");
    // A card already on the tab is checked.
    let mut rig = dashboards_rig(true);
    rig.cards_on_tab = vec![PortfolioCard::new(CardKind::Allocation, None)];
    rig.settle();
    let item = Item::Tile(
        dashboards::groups(&portfolios(), None, "")
            .remove(1)
            .tiles
            .remove(2),
    );
    let state = rig.picker.row_state(
        0,
        &item,
        &Env {
            on_tab: &[],
            quote: None,
            replacing: None,
            overlaid: &[],
            can_overlay: false,
            cards_on_tab: &rig.cards_on_tab,
            in_list: &[],
        },
    );
    assert!(state.on_chart);
}

#[test]
fn the_add_mode_adds_a_chart_and_says_so() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_add();
    rig.type_text("btc");
    assert_eq!(rig.picker.mode(), PickMode::Add);
    let shown = texts(&mut rig);
    assert!(shown.iter().any(|text| text == "Add chart"), "{shown:?}");
    assert!(shown.iter().all(|text| !text.starts_with("Replace")));
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(output, Some(Output::Add(result)) if result.symbol == "BTCUSDT"));
    assert!(!rig.picker.is_open());
}

#[test]
fn the_watchlist_mode_follows_markets_and_stays_open_for_the_next() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_for_watchlist("Favorites");
    rig.type_text("btc");
    assert_eq!(rig.picker.mode(), PickMode::Watchlist);
    let shown = texts(&mut rig);
    assert!(
        shown
            .iter()
            .any(|text| text == "Add Binance · BTCUSDT to Favorites"),
        "{shown:?}"
    );
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(output, Some(Output::Watchlist(result)) if result.symbol == "BTCUSDT"));
    assert!(
        rig.picker.is_open(),
        "the next market is one keystroke away"
    );
    assert!(texts(&mut rig).iter().any(|text| text == "Added BTCUSDT"));
    // ⇧Return does the same: a watchlist has nothing to replace.
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::SHIFT)]);
    assert!(matches!(output, Some(Output::Watchlist(_))), "{output:?}");
    // What a watchlist follows is not a recent chart.
    assert!(recents::load_recents(&rig.store.lock().unwrap()).is_empty());
}

fn binance(symbol: &str) -> InstrumentId {
    InstrumentId::new(DataSource::Binance, symbol)
}

/// A picker adding to "Favorites" that already holds `held`, with `query` answered.
fn favorites_rig(held: Vec<InstrumentId>, query: &str) -> Rig {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_for_watchlist("Favorites");
    rig.in_list = held;
    rig.type_text(query);
    rig
}

#[test]
fn the_watchlist_footer_names_the_market_the_return_key_adds() {
    let mut rig = favorites_rig(Vec::new(), "btc");
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let shown = texts(&mut rig);
    assert!(
        shown
            .iter()
            .any(|text| text == "Add Binance · BTCUSDC to Favorites"),
        "{shown:?}"
    );
    rig.picker.set_scope(Scope::Stocks);
    rig.picker.query.clear();
    rig.type_text("aapl");
    let shown = texts(&mut rig);
    assert!(
        shown
            .iter()
            .any(|text| text == "Add Alpaca · AAPL to Favorites"),
        "{shown:?}"
    );
}

#[test]
fn a_long_event_title_is_cut_in_the_footer_hint() {
    let result = chance(
        DataSource::Polymarket,
        "Will the Federal Reserve cut interest rates at its next meeting?",
        "Yes",
        Some(0.4),
    );
    assert_eq!(
        market_label(&result),
        "Polymarket · Will the Federal Reserve cu…"
    );
    assert_eq!(
        market_label(&pair(DataSource::Binance, "BTCUSDT", "BTC", "USDT")),
        "Binance · BTCUSDT"
    );
}

#[test]
fn a_market_the_list_already_holds_is_checked_and_never_added_twice() {
    let mut rig = favorites_rig(vec![binance("BTCUSDT")], "btc");
    let shown = texts(&mut rig);
    assert!(
        shown.iter().any(|text| text == "Already in Favorites"),
        "{shown:?}"
    );
    assert!(shown.iter().all(|text| !text.starts_with("Add Binance")));
    let ctx = rig.screen.ctx.clone();
    let listing = rig.picker.listing(&ctx);
    let rows = rig.picker.rows(&listing);
    let env = |in_list| Env {
        on_tab: &[],
        quote: None,
        replacing: None,
        overlaid: &[],
        can_overlay: false,
        cards_on_tab: &[],
        in_list,
    };
    let held = [binance("BTCUSDT")];
    let checked = |index: usize| rig.picker.row_state(index, &rows.items[index], &env(&held));
    assert!(checked(0).on_chart, "BTCUSDT is in the list");
    assert!(!checked(1).on_chart);

    // Return, ⇧Return and a click do nothing, and nothing is acknowledged.
    for modifiers in [Modifiers::NONE, Modifiers::SHIFT] {
        let output = rig.frame(vec![press(Key::Enter, modifiers)]);
        assert!(output.is_none(), "{output:?}");
    }
    assert!(rig.picker.is_open());
    let shown = texts(&mut rig);
    assert!(
        shown.iter().all(|text| !text.starts_with("Added")),
        "{shown:?}"
    );

    // The next market adds as usual, and the list then holds it.
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(output, Some(Output::Watchlist(r)) if r.symbol == "BTCUSDC"));
    assert!(texts(&mut rig).iter().any(|text| text == "Added BTCUSDC"));
}

#[test]
fn a_portfolio_view_the_list_holds_is_checked_and_not_added_again() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_for_watchlist("Favorites");
    rig.picker.set_scope(Scope::Dashboards);
    rig.picker.set_portfolios(portfolios());
    rig.in_list = vec![PortfolioCard::new(CardKind::Allocation, None).instrument_id()];
    rig.settle();
    let tile = dashboards::groups(&portfolios(), None, "")
        .remove(1)
        .tiles
        .remove(2);
    let pick = SymbolPicker::tile_pick(&tile);
    let item = Item::Tile(tile);
    rig.picker.highlighted = Some(item.clone());
    let held = rig.in_list.clone();
    let env = Env {
        on_tab: &[],
        quote: None,
        replacing: None,
        overlaid: &[],
        can_overlay: false,
        cards_on_tab: &[],
        in_list: &held,
    };
    assert!(rig.picker.row_state(0, &item, &env).on_chart);
    assert_eq!(rig.picker.footer(&env).return_hint, "Already in Favorites");
    assert!(rig.picker.commit(pick, PickKind::Watchlist, &env).is_none());
}

#[test]
fn what_the_list_holds_is_ignored_outside_a_watchlists_picker() {
    let mut rig = Rig::new(1100.0, "");
    rig.in_list = vec![binance("BTCUSDT")];
    rig.type_text("btc");
    let shown = texts(&mut rig);
    assert!(
        shown.iter().all(|text| !text.starts_with("Already")),
        "{shown:?}"
    );
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(matches!(output, Some(Output::Replace(_))), "{output:?}");
}

#[test]
fn a_prefixed_query_searches_the_symbol_on_that_venue_alone() {
    for mode_open in [
        (|picker: &mut SymbolPicker| picker.open("", None)) as fn(&mut SymbolPicker),
        |picker| picker.open_add(),
        |picker| picker.open_for_watchlist("Favorites"),
    ] {
        let mut rig = Rig::new(1100.0, "");
        mode_open(&mut rig.picker);
        rig.type_text("coinbase:btc");
        assert_eq!(rig.names(), ["BTC-USD", "BTC-USDT", "BTC-EUR"]);
        assert_eq!(rig.picker.filter_menu().unwrap().label, "Coinbase");
    }
    // The prefix wins over the pull-down, in any case and with spaces.
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_venue(Some(DataSource::Coinbase));
    rig.type_text(" BINANCE : BTCUSDT");
    assert_eq!(rig.names(), ["BTCUSDT"]);
    // A US exchange needs no key: without one it is Yahoo's.
    rig.picker.query.clear();
    // The stub's Yahoo answers this spelling.
    rig.type_text("nasdaq:appl");
    assert_eq!(rig.names(), ["AAPL — Apple Inc."]);
    assert_eq!(rig.picker.lookup().venue, Some(DataSource::Yahoo));
}

#[test]
fn a_prefix_with_no_symbol_yet_lists_the_venues_own_markets() {
    let mut rig = Rig::new(1100.0, "");
    rig.type_text("binance:");
    let names = rig.names();
    assert!(!names.is_empty());
    assert!(names.iter().all(|name| name.ends_with("USDT")), "{names:?}");
    assert_eq!(rig.heads(), ["Popular"]);
}

#[test]
fn a_venue_nothing_serves_is_named_and_the_symbol_searched_everywhere() {
    let mut rig = Rig::new(1100.0, "");
    rig.type_text("poloniex:btc");
    assert!(rig.names().contains(&"BTCUSDT".to_owned()));
    assert_eq!(
        rig.heads(),
        ["POLONIEX isn't supported · matches from other venues"]
    );

    // Nothing found: the card says so and lists what was searched, and Return stays inert.
    let mut rig = Rig::new(1100.0, "");
    rig.type_text("poloniex:zzz");
    let shown = texts(&mut rig);
    assert!(
        shown.iter().any(|text| text
            == "POLONIEX isn't supported. Searched: Binance, Coinbase, OKX, Kraken, Bybit, Bitget, KuCoin, BingX, Gate.io, MEXC, Bitvavo, Bitstamp, Bitpanda, Robinhood, Hyperliquid, CRYPTOCAP, DEXScreener, CoinGecko, Alpaca, Yahoo Finance, Interactive Brokers, Charles Schwab, Massive, Vietcap, Moscow Exchange, Tiingo, Oanda, Twelve Data, biquote, and Deriv."),
        "{shown:?}"
    );
    assert!(
        rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
            .is_none()
    );
    assert!(rig.picker.is_open());
}

#[test]
fn a_plain_miss_lists_the_venues_that_were_searched() {
    let mut rig = Rig::new(1100.0, "");
    rig.type_text("zzz");
    let shown = texts(&mut rig);
    assert!(
        shown.iter().any(|text| text
            == "Nothing matches “zzz”. Searched: Binance, Coinbase, OKX, Kraken, Bybit, Bitget, KuCoin, BingX, Gate.io, MEXC, Bitvavo, Bitstamp, Bitpanda, Robinhood, Hyperliquid, CRYPTOCAP, DEXScreener, CoinGecko, Alpaca, Yahoo Finance, Interactive Brokers, Charles Schwab, Massive, Vietcap, Moscow Exchange, Tiingo, Oanda, Twelve Data, biquote, and Deriv."),
        "{shown:?}"
    );
    rig.picker.set_venue(Some(DataSource::Coinbase));
    rig.settle();
    let shown = texts(&mut rig);
    assert!(
        shown
            .iter()
            .any(|text| text == "Nothing matches “zzz”. Searched: Coinbase."),
        "{shown:?}"
    );
    assert!(
        rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
            .is_none()
    );
}

#[test]
fn a_venue_the_tab_does_not_list_says_so() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Stocks);
    rig.type_text("binance:btc");
    assert!(rig.names().is_empty());
    let shown = texts(&mut rig);
    assert!(
        shown
            .iter()
            .any(|text| text == "Binance has no markets under Stocks. Try another tab."),
        "{shown:?}"
    );
}

#[test]
fn the_watchlist_mode_adds_views_and_predictions_and_skips_its_own_tab() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_for_watchlist("Favorites");
    let mut seen = vec![rig.picker.scope];
    for _ in 0..Scope::TABS.len() {
        rig.key(Key::Tab, Modifiers::NONE);
        seen.push(rig.picker.scope);
    }
    assert!(!seen.contains(&Scope::Watchlists), "{seen:?}");
    assert!(seen.contains(&Scope::Predictions) && seen.contains(&Scope::Dashboards));

    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_for_watchlist("Favorites");
    rig.picker.set_scope(Scope::Dashboards);
    rig.picker.set_portfolios(portfolios());
    rig.settle();
    for _ in 0..4 {
        rig.key(Key::ArrowDown, Modifiers::NONE);
    }
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(
        matches!(output, Some(Output::WatchlistCard(_))),
        "{output:?}"
    );
    assert!(rig.picker.is_open());

    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_for_watchlist("Favorites");
    rig.picker.set_scope(Scope::Predictions);
    rig.type_text("fed");
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.frame(vec![press(Key::Enter, Modifiers::NONE)]);
    assert!(
        matches!(&output, Some(Output::Watchlist(r)) if r.symbol == "Yes"),
        "{output:?}"
    );
}

#[test]
fn comparing_offers_only_the_tabs_whose_markets_can_be_drawn_over_a_chart() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_compare();
    let mut seen = Vec::new();
    for _ in 0..Scope::TABS.len() {
        rig.key(Key::Tab, Modifiers::NONE);
        seen.push(rig.picker.scope);
    }
    assert_eq!(
        seen[..9],
        [
            Scope::Stocks,
            Scope::Etfs,
            Scope::Indices,
            Scope::Crypto,
            Scope::Forex,
            Scope::Futures,
            Scope::Options,
            Scope::Watchlists,
            Scope::All
        ]
    );
}

/// The picker as pictures. Run by hand with `DEGENVIEW_GALLERY_DIR` set (and `DEGENVIEW_GALLERY_ONLY`
/// to draw some of them).
#[test]
#[ignore = "writes images for a person to look at"]
fn gallery_of_the_symbol_picker() {
    if gallery_dir().is_none() {
        return;
    }
    let bitcoin = quote(76_075.70, 208.12, 0.27, Freshness::Live);
    let apple = quote(228.40, 1.15, 0.51, Freshness::Live);
    for (name, width, query, scope, price) in [
        ("symbol-picker-all", 1100.0, "btc", Scope::All, &bitcoin),
        (
            "symbol-picker-stocks",
            1100.0,
            "aapl",
            Scope::Stocks,
            &apple,
        ),
        ("symbol-picker-narrow", 640.0, "btc", Scope::All, &bitcoin),
        ("symbol-picker-notice", 1100.0, "eth", Scope::All, &bitcoin),
        (
            "symbol-picker-notice-narrow",
            640.0,
            "eth",
            Scope::All,
            &bitcoin,
        ),
        (
            "symbol-picker-watchlists",
            1100.0,
            "",
            Scope::Watchlists,
            &bitcoin,
        ),
        ("symbol-picker-short", 1100.0, "btc", Scope::All, &bitcoin),
        ("symbol-picker-none", 1100.0, "zzzz", Scope::All, &bitcoin),
        ("symbol-picker-empty", 1100.0, "", Scope::All, &bitcoin),
    ] {
        let height = if name.ends_with("short") {
            560.0
        } else {
            760.0
        };
        let mut rig = Rig::sized(width, height, query);
        rig.quote = Some(price.clone());
        rig.on_tab = vec![InstrumentId::new(DataSource::Binance, "BTCUSDT")];
        rig.picker.set_watchlists(lists());
        rig.picker.set_scope(scope);
        rig.settle();
        let (_, output) = rig.frame_with_output(Vec::new());
        rig.screen.save(name, output);
    }

    // Shorter and narrower sheets: what the preview and the columns give up, and a market with
    // no history to chart.
    for (name, width, height, query) in [
        ("symbol-picker-height-560", 1100.0, 560.0, "btc"),
        ("symbol-picker-height-448", 1100.0, 448.0, "btc"),
        ("symbol-picker-width-860", 860.0, 760.0, "btc"),
        ("symbol-picker-width-808", 808.0, 760.0, "btc"),
    ] {
        let mut rig = Rig::sized(width, height, query);
        rig.quote = Some(bitcoin.clone());
        rig.can_overlay = true;
        rig.settle();
        let (_, output) = rig.frame_with_output(Vec::new());
        rig.screen.save(name, output);
    }

    // A row's right-click menu.
    let mut rig = Rig::new(1100.0, "btc");
    rig.quote = Some(bitcoin.clone());
    let row = rig.at_text("BTCUSDC");
    rig.frame(vec![egui::Event::PointerMoved(row)]);
    rig.frame(right_click_at(row));
    rig.settle();
    let (_, output) = rig.frame_with_output(Vec::new());
    rig.screen.save("symbol-picker-row-menu", output);

    // The other tabs and modes, in both appearances.
    type Setup = fn(&mut Rig);
    let scenes: [(&str, f32, Setup); 24] = [
        ("symbol-picker-predictions", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Predictions);
            rig.type_text("fed");
        }),
        ("symbol-picker-predictions-open", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Predictions);
            rig.type_text("fed");
            rig.key(Key::Enter, Modifiers::NONE);
            rig.key(Key::ArrowDown, Modifiers::NONE);
        }),
        ("symbol-picker-predictions-ticked", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Predictions);
            rig.type_text("fed");
            rig.key(Key::Enter, Modifiers::NONE);
            for label in ["Cut", "Hold"] {
                let item = choice_of(rig, label);
                rig.picker.tick(&item);
            }
            rig.key(Key::ArrowDown, Modifiers::NONE);
        }),
        ("symbol-picker-predictions-trending", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Predictions);
        }),
        ("symbol-picker-predictions-none", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Predictions);
            rig.type_text("zzzz");
        }),
        ("symbol-picker-dashboards", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Dashboards);
            rig.picker.set_portfolios(portfolios());
            rig.key(Key::ArrowDown, Modifiers::NONE);
            rig.key(Key::ArrowDown, Modifiers::NONE);
            rig.key(Key::ArrowDown, Modifiers::NONE);
            rig.key(Key::ArrowDown, Modifiers::NONE);
            rig.key(Key::ArrowDown, Modifiers::NONE);
        }),
        ("symbol-picker-dashboards-none", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Dashboards);
        }),
        ("symbol-picker-narrow-predictions", 568.0, |rig| {
            rig.picker.set_scope(Scope::Predictions);
        }),
        ("symbol-picker-narrow-dashboards", 568.0, |rig| {
            rig.picker.set_scope(Scope::Dashboards);
            rig.picker.set_portfolios(portfolios());
        }),
        ("symbol-picker-narrow-all", 568.0, |rig| {
            rig.type_text("btc");
        }),
        ("symbol-picker-venue-menu", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Predictions);
            rig.picker.set_venue(Some(DataSource::Polymarket));
            rig.type_text("fed");
            rig.settle();
            // The pull-down at the right of the tabs.
            let button = rig.at_text("Polymarket");
            rig.frame(vec![egui::Event::PointerMoved(button)]);
            rig.frame(click_at(button));
            rig.settle();
        }),
        ("symbol-picker-venue-groups", 1100.0, |rig| {
            rig.type_text("btc");
            let button = rig.at_text("All venues");
            rig.frame(vec![egui::Event::PointerMoved(button)]);
            rig.frame(click_at(button));
            rig.settle();
        }),
        ("symbol-picker-add", 1100.0, |rig| {
            rig.picker.open_add();
            rig.type_text("btc");
        }),
        ("symbol-picker-watchlist-duplicate-narrow", 700.0, |rig| {
            rig.picker.open_for_watchlist("Favorites");
            rig.in_list = vec![binance("BTCUSDT")];
            rig.type_text("btc");
        }),
        ("symbol-picker-unsupported-venue-narrow", 700.0, |rig| {
            rig.type_text("poloniex:zzz");
        }),
        (
            "symbol-picker-unsupported-venue-matches-narrow",
            700.0,
            |rig| {
                rig.type_text("poloniex:btc");
            },
        ),
        ("symbol-picker-watchlist", 1100.0, |rig| {
            rig.picker.open_for_watchlist("Favorites");
            rig.type_text("btc");
            rig.key(Key::Enter, Modifiers::NONE);
        }),
        ("symbol-picker-options-stocks", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Options);
        }),
        ("symbol-picker-options-alpaca-chain", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Options);
            rig.picker.open_chain(DataSource::Alpaca, "AAPL");
        }),
        ("symbol-picker-options-chain", 1400.0, |rig| {
            rig.picker.set_scope(Scope::Options);
            rig.picker.open_chain(DataSource::Yahoo, "AAPL");
        }),
        ("symbol-picker-options-expiry-menu", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Options);
            rig.picker.open_chain(DataSource::Yahoo, "AAPL");
            rig.settle();
            let button = rig.at_text("Dec 18, 2026");
            rig.frame(vec![egui::Event::PointerMoved(button)]);
            rig.frame(click_at(button));
            rig.settle();
        }),
        ("symbol-picker-options-none", 1100.0, |rig| {
            rig.picker.set_scope(Scope::Options);
            rig.picker.open_chain(DataSource::Yahoo, "MSFT");
        }),
        ("symbol-picker-narrow-options-alpaca", 568.0, |rig| {
            rig.picker.set_scope(Scope::Options);
            rig.picker.open_chain(DataSource::Alpaca, "AAPL");
        }),
        ("symbol-picker-narrow-options", 568.0, |rig| {
            rig.picker.set_scope(Scope::Options);
            rig.picker.open_chain(DataSource::Yahoo, "AAPL");
        }),
    ];
    for (suffix, appearance) in [
        ("dark", theme::AppTheme::Dark),
        ("light", theme::AppTheme::Light),
    ] {
        for (name, width, setup) in scenes {
            // `DEGENVIEW_GALLERY_ONLY=options` draws only the pictures whose name has it.
            if std::env::var("DEGENVIEW_GALLERY_ONLY").is_ok_and(|only| !name.contains(&only)) {
                continue;
            }
            let mut rig = Rig::sized(width, 760.0, "");
            theme::apply(&rig.screen.ctx, appearance);
            rig.quote = Some(bitcoin.clone());
            setup(&mut rig);
            rig.settle();
            let (_, output) = rig.frame_with_output(Vec::new());
            rig.screen.save(&format!("{name}-{suffix}"), output);
        }
    }
}

/// The picker in the pseudo-locale at its narrowest, on a few tabs, in both appearances: the tabs,
/// the filter pull-down, the footer's hints and the empty answers all fit their room.
/// `DEGENVIEW_GALLERY_DIR=<dir>` writes the pictures.
#[test]
fn the_picker_draws_in_the_pseudo_locale() {
    use crate::i18n::{Locale, with_locale};
    use crate::ui::chart::painted_text;

    let _theme = crate::ui::theme::RestoreDefaultTheme;
    let bitcoin = quote(76_075.70, 208.12, 0.27, Freshness::Live);
    for (theme_name, app_theme) in [
        ("dark", crate::ui::theme::AppTheme::Dark),
        ("light", crate::ui::theme::AppTheme::Light),
    ] {
        for (name, query, scope) in [
            ("all", "btc", Scope::All),
            ("none", "zzzz", Scope::All),
            ("empty", "", Scope::All),
            ("predictions", "", Scope::Predictions),
            ("dashboards", "", Scope::Dashboards),
        ] {
            with_locale(Locale::PSEUDO, || {
                let mut rig = Rig::sized(640.0, 560.0, query);
                crate::ui::theme::apply(&rig.screen.ctx, app_theme);
                rig.quote = Some(bitcoin.clone());
                rig.on_tab = vec![InstrumentId::new(DataSource::Binance, "BTCUSDT")];
                rig.picker.set_watchlists(lists());
                rig.picker.set_scope(scope);
                rig.settle();
                let (_, output) = rig.frame_with_output(Vec::new());
                let texts = painted_text::of(&output);
                let active = match scope {
                    Scope::All => "All",
                    Scope::Predictions => "Predictions",
                    Scope::Dashboards => "Dashboards",
                    _ => unreachable!(),
                };
                painted_text::assert_painted(&texts, active);
                painted_text::assert_painted(&texts, "Navigate");
                assert_tabs_unclipped(&output, &Scope::tabs(rig.picker.mode()));
                if gallery_dir().is_some() {
                    eprintln!("{name}: {:?}", painted_text::unbracketed(&texts));
                    rig.screen
                        .save(&format!("pseudo-symbol-picker-{name}-{theme_name}"), output);
                }
                if scope == Scope::All {
                    let overflow = rig
                        .screen
                        .ctx
                        .read_response(Id::unique("symbol_picker_tabs_overflow"))
                        .expect("narrow pseudo-locale tabs open an overflow menu")
                        .rect
                        .center();
                    rig.frame(vec![egui::Event::PointerMoved(overflow)]);
                    rig.frame(click_at(overflow));
                    rig.settle();
                    let (_, menu_out) = rig.frame_with_output(Vec::new());
                    let menu_texts = painted_text::of(&menu_out);
                    painted_text::assert_painted(&menu_texts, "Predictions");
                }
            });
        }
    }
}

/// Asserts that no painted tab label is horizontally clipped by its clip rect.
fn assert_tabs_unclipped(output: &egui::FullOutput, tabs: &[Scope]) {
    let titles: Vec<&str> = tabs.iter().map(|tab| tab.title()).collect();
    fn walk(shape: &egui::Shape, clip: Rect, titles: &[&str]) {
        match shape {
            egui::Shape::Text(text) if titles.contains(&text.galley.text()) => {
                let left = text.pos.x;
                let right = text.pos.x + text.galley.size().x;
                assert!(
                    left >= clip.min.x - 0.5 && right <= clip.max.x + 0.5,
                    "tab {:?} was clipped: [{left}, {right}] outside [{}, {}]",
                    text.galley.text(),
                    clip.min.x,
                    clip.max.x
                );
            }
            egui::Shape::Vec(shapes) => {
                shapes.iter().for_each(|shape| walk(shape, clip, titles));
            }
            _ => {}
        }
    }
    for clipped in &output.shapes {
        walk(&clipped.shape, clipped.clip_rect, &titles);
    }
}

/// Asserts that `title` is painted whole and unclipped inside `output`.
fn assert_tab_visible_unclipped(output: &egui::FullOutput, title: &str) {
    fn walk(shape: &egui::Shape, clip: Rect, title: &str, found: &mut bool) {
        match shape {
            egui::Shape::Text(text) if text.galley.text() == title => {
                let left = text.pos.x;
                let right = text.pos.x + text.galley.size().x;
                if left >= clip.min.x - 0.5 && right <= clip.max.x + 0.5 {
                    *found = true;
                }
            }
            egui::Shape::Vec(shapes) => {
                shapes
                    .iter()
                    .for_each(|shape| walk(shape, clip, title, found));
            }
            _ => {}
        }
    }
    let mut found = false;
    for clipped in &output.shapes {
        walk(&clipped.shape, clipped.clip_rect, title, &mut found);
    }
    assert!(found, "tab {title:?} is not visible and unclipped");
}

#[test]
fn every_exchange_s_row_says_what_it_trades() {
    let mut rig = Rig::new(1100.0, "btc");
    // The names load beside the search; Binance and Coinbase list none of their own.
    rig.settle();
    for caption in ["Symbol", "Description", "Venue", "Bitcoin"] {
        rig.at_text(caption);
    }
}

#[test]
fn the_preview_s_button_does_what_return_does() {
    let mut rig = Rig::new(1100.0, "btc");
    rig.picker.caches.preview = true;
    rig.settle();
    let button = rig.at_text("Replace chart");
    rig.frame(vec![egui::Event::PointerMoved(button)]);
    let output = rig.frame(click_at(button));
    assert!(
        matches!(&output, Some(Output::Replace(result)) if result.symbol == "BTCUSDT"),
        "got {output:?}"
    );
}

#[test]
fn the_button_adds_nothing_a_watchlist_already_holds() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.open_for_watchlist("Favorites");
    rig.picker.caches.preview = true;
    rig.in_list = vec![binance("BTCUSDT")];
    rig.type_text("btc");
    let button = rig.at_text("Add to watchlist");
    rig.frame(vec![egui::Event::PointerMoved(button)]);
    assert!(rig.frame(click_at(button)).is_none());
    assert!(rig.picker.is_open());
}

#[test]
fn the_venue_menu_names_its_categories_only_when_there_are_several() {
    let mut rig = Rig::new(1100.0, "btc");
    let headings = |picker: &SymbolPicker| {
        let menu = picker.filter_menu().expect("a venue menu");
        menu.headings().into_iter().flatten().collect::<Vec<_>>()
    };
    assert_eq!(
        headings(&rig.picker),
        [
            "Crypto exchanges",
            "DEX & aggregators",
            "Stocks & forex",
            "Synthetic indices"
        ]
    );
    rig.picker.set_scope(Scope::Predictions);
    assert!(headings(&rig.picker).is_empty());
    rig.picker.set_scope(Scope::Crypto);
    // biquote lists coins beside its currencies, so its category stands on the Crypto tab.
    assert_eq!(
        headings(&rig.picker),
        ["Crypto exchanges", "DEX & aggregators", "Stocks & forex"]
    );
}

#[test]
fn listed_futures_are_under_futures_and_yahoos_pairs_under_forex() {
    let gold = SearchResult::new(DataSource::Yahoo, "GC=F — Gold", "GC=F");
    let euro = SearchResult::new(DataSource::Yahoo, "EURUSD=X — Euro / US Dollar", "EURUSD=X");
    let stock = SearchResult::new(DataSource::Yahoo, "AAPL — Apple Inc.", "AAPL");
    let index = SearchResult::new(DataSource::Yahoo, "^GSPC — S&P 500", "^GSPC");
    let vn30 = SearchResult::new(
        DataSource::Vci,
        "VN30F1M — VN30 Futures, 1st month",
        "VN30F1M",
    );
    for (result, own, other) in [
        (&vn30, Scope::Futures, Scope::Forex),
        (&gold, Scope::Futures, Scope::Forex),
        (&euro, Scope::Forex, Scope::Futures),
    ] {
        assert!(Scope::All.shows(result));
        assert!(own.shows(result));
        assert!(!other.shows(result));
        assert!(!Scope::Stocks.shows(result));
        assert!(!Scope::Indices.shows(result));
        assert!(!Scope::Crypto.shows(result));
    }
    // The stocks and the indices stay off the tabs the futures and pairs are on.
    for tab in [Scope::Forex, Scope::Futures] {
        assert!(!tab.shows(&stock) && !tab.shows(&index));
    }
    assert!(Scope::Stocks.shows(&stock) && Scope::Indices.shows(&index));
    // Only Yahoo and Vietcap have futures here: a forex source's markets are never listed there.
    let oanda = SearchResult::new(DataSource::Oanda, "XAU_USD", "XAU_USD");
    assert!(!Scope::Futures.shows(&oanda));
    assert_eq!(
        Scope::Futures.venues(),
        [
            DataSource::Yahoo,
            DataSource::Ibkr,
            DataSource::Schwab,
            DataSource::Vci
        ]
    );
    assert_eq!(search::hit_kind(&vn30), "Futures");
    assert_eq!(search::hit_kind(&gold), "Futures");
    assert_eq!(search::hit_kind(&euro), "Forex");
    assert_eq!(search::hit_kind(&stock), "Stock");
    assert_eq!(search::trading_kind(&gold), "Futures");
}

#[test]
fn the_forex_tab_offers_yahoos_currency_pairs_while_the_box_is_empty() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Forex);
    rig.settle();
    let names = rig.names();
    assert!(
        !names.iter().any(|name| name.starts_with("GC=F")),
        "{names:?}"
    );
    assert!(
        names.iter().any(|name| name.starts_with("EURUSD=X")),
        "{names:?}"
    );
    assert!(
        !names.iter().any(|name| name.starts_with("AAPL")),
        "{names:?}"
    );
}

#[test]
fn the_futures_tab_offers_the_known_futures_only_while_the_box_is_empty() {
    let mut rig = Rig::new(1100.0, "");
    rig.picker.set_scope(Scope::Futures);
    rig.settle();
    let names = rig.names();
    use local_charts_market_core::market::contract::{CONTRACTS, ContractKind};
    let futures = CONTRACTS
        .iter()
        .filter(|contract| contract.kind == ContractKind::Future)
        .count();
    assert_eq!(names.len(), futures, "{names:?}");
    assert!(names.iter().any(|name| name == "GC=F — Gold"), "{names:?}");
    assert!(names.iter().any(|name| name == "ZC=F — Corn"), "{names:?}");
    let vietnam = "VN30F1M — VN30 Futures, 1st month";
    assert!(names.iter().any(|name| name == vietnam), "{names:?}");
    assert!(
        names
            .iter()
            .all(|name| name.contains("=F") || name.starts_with("VN")),
        "{names:?}"
    );
}

#[test]
fn a_picker_open_in_another_window_does_not_hold_this_ones_scroll() {
    let mut rig = Rig::sized(1100.0, 460.0, "btc");
    // The other window's picker, on a list too short to scroll.
    let mut other = SymbolPicker::with_backend(rig.store.clone(), STUB);
    other.open("eth", None);
    let window = egui::ViewportId::from_hash_of("another window");
    let names = rig.names();
    for _ in 1..names.len() {
        rig.key(Key::ArrowDown, Modifiers::NONE);
        rig.screen.run_in(window, Vec::new(), |ui| {
            let env = Env {
                on_tab: &[],
                quote: None,
                replacing: None,
                overlaid: &[],
                can_overlay: false,
                cards_on_tab: &[],
                in_list: &[],
            };
            other.show(ui.ctx(), &env);
        });
    }
    // The last row is highlighted, so it is in the list at the left, not only in its preview.
    let last = names.last().expect("rows");
    assert!(
        rig.at_text(last).x < 400.0,
        "the list stopped short of {last}"
    );
}

/// What Pine Studio and the alert editor open: a spread of two markets is taken as typed.
#[test]
fn a_script_takes_a_spread_typed_in_the_box() {
    let mut rig = Rig::new(800.0, "btc");
    rig.picker.open_for_script("BTCUSDT", None);
    rig.settle();
    rig.type_text("BINANCE:BTCUSDT-COINBASE:BTC-USD");

    let mut picked = None;
    for events in [vec![press(Key::Enter, Modifiers::NONE)], Vec::new()] {
        let picker = &mut rig.picker;
        rig.screen.run(events, |ui| {
            picked = picker.show_for_script(ui.ctx()).or(picked.take());
        });
    }
    assert_eq!(
        picked,
        Some(ScriptPick::Market(InstrumentId::new(
            DataSource::Formula,
            "BINANCE:BTCUSDT-COINBASE:BTC-USD"
        )))
    );
    assert!(!rig.picker.is_open());
}

/// Pine Studio's picker and the alert sheet's share a layer, and egui keeps a closed layer's
/// place. A tap presses and releases in one frame, raising the sheet along with the picker it
/// opens, which must still end up over the sheet.
#[test]
fn a_picker_opened_from_a_sheet_lies_over_it_though_the_layer_is_older() {
    let mut rig = Rig::new(800.0, "btc");
    rig.picker.close();
    rig.frame(Vec::new());

    let centre = egui::pos2(400.0, 380.0);
    let tap = [true, false].map(|pressed| egui::Event::PointerButton {
        pos: centre,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    });
    let frame = |rig: &mut Rig, events: Vec<egui::Event>| {
        let picker = &mut rig.picker;
        rig.screen.run(events, |ui| {
            let ctx = ui.ctx().clone();
            kit::sheet::show(&ctx, egui::Id::unique("host-sheet"), 400.0, |ui| {
                let size = vec2(400.0, 300.0);
                if ui
                    .allocate_exact_size(size, egui::Sense::click())
                    .1
                    .clicked()
                {
                    picker.open_for_script("btc", None);
                }
            });
            picker.show_for_script(&ctx);
        });
    };
    frame(&mut rig, Vec::new());
    frame(&mut rig, vec![egui::Event::PointerMoved(centre)]);
    frame(&mut rig, tap.to_vec());
    for _ in 0..4 {
        frame(&mut rig, Vec::new());
    }

    assert!(rig.picker.is_open(), "the tap opened it");
    let ctx = &rig.screen.ctx;
    let picker = egui::LayerId::new(
        egui::Order::Foreground,
        kit::sheet::window_id(ctx, egui::Id::unique("symbol_picker")),
    );
    assert_eq!(ctx.layer_id_at(centre), Some(picker));
}

/// Pine Studio and a script alert have no workspace to price the highlighted market for them.
#[test]
fn a_scripts_picker_only_requests_quotes_with_the_preview_visible() {
    let book = WatchlistQuoteBook::default();
    let coordinator = WatchlistQuoteCoordinator::with_provider(
        book.clone(),
        Arc::new(|| {}),
        Arc::new(NoPrices),
        Config::default(),
    );
    let mut rig = Rig::new(980.0, "btc");
    rig.picker.open_for_script("BTCUSDT", None);
    rig.settle();
    install_quotes(
        &rig.screen.ctx,
        QuoteAccess {
            book,
            coordinator: coordinator.clone(),
        },
    );

    let picker = &mut rig.picker;
    rig.screen.run(Vec::new(), |ui| {
        picker.show_for_script(ui.ctx());
    });

    assert!(!coordinator.has_subscriptions());
    picker.caches.preview = true;
    rig.screen.run(Vec::new(), |ui| {
        picker.show_for_script(ui.ctx());
    });
    assert!(coordinator.has_subscriptions());
    picker.caches.preview = false;
    rig.screen.run(Vec::new(), |ui| {
        picker.show_for_script(ui.ctx());
    });
    assert!(!coordinator.has_subscriptions());
}

struct NoPrices;

impl QuoteProvider for NoPrices {
    fn supply(&self, _: Listing) -> Supply {
        Supply::None
    }

    fn quotes(&self, _: Listing, _: &[QuoteRequest]) -> Result<Outcome, ProviderError> {
        Ok(Outcome::default())
    }

    fn batch_size(&self, _: Listing) -> usize {
        1
    }

    fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
        None
    }
}

#[test]
fn numeric_search_lists_the_venue_and_currency_and_opens_the_qualified_instrument() {
    let mut rig = Rig::new(1000., "000660");
    rig.picker.set_scope(Scope::Stocks);
    rig.settle();
    let (_, out) = rig.frame_with_output(vec![]);
    let words = Screen::words(&out);
    assert!(words.iter().any(|w| w == "KRX · KRW"), "{words:?}");
    assert!(words.iter().any(|w| w == "000660"), "{words:?}");
    assert!(!words.iter().any(|w| w.contains("@KRX.")));
    if gallery_dir().is_some() {
        rig.screen.save("picker-korea", out);
    }
    assert!(
        !words
            .iter()
            .any(|w| w.contains("stock history with Alpaca"))
    );
    let at = rig.at_text("Interactive Brokers");
    rig.frame(vec![egui::Event::PointerMoved(at)]);
    let picked = rig.frame(click_at(at));
    assert!(
        matches!(&picked,Some(Output::Replace(item)) if item.source==DataSource::Ibkr && item.full_symbol=="000660@KRX.KRW.135790"),
        "{picked:?}"
    );
}
#[test]
fn narrow_tabs_move_whole_overflow_categories_to_a_menu_without_clipping() {
    let all_tabs = Scope::tabs(PickMode::Chart);

    // Wide window: every tab fits whole with no overflow button.
    let mut wide = Rig::sized(1000.0, 600.0, "btc");
    let (_, out) = wide.frame_with_output(Vec::new());
    assert_tabs_unclipped(&out, &all_tabs);
    for tab in &all_tabs {
        assert_tab_visible_unclipped(&out, tab.title());
    }
    assert!(
        wide.screen
            .ctx
            .read_response(Id::unique("symbol_picker_tabs_overflow"))
            .is_none(),
        "wide picker needs no tab overflow menu"
    );

    // Narrow windows: zero mid-word clipping, selected tab always visible, hidden tabs reachable.
    for width in [568.0, 640.0] {
        let mut rig = Rig::sized(width, 600.0, "btc");
        let (_, out) = rig.frame_with_output(Vec::new());
        assert_tabs_unclipped(&out, &all_tabs);
        assert_tab_visible_unclipped(&out, Scope::All.title());

        // Open the overflow menu and switch to Watchlists by clicking it.
        let overflow = rig
            .screen
            .ctx
            .read_response(Id::unique("symbol_picker_tabs_overflow"))
            .unwrap_or_else(|| panic!("overflow button missing at {width}pt"))
            .rect
            .center();
        rig.frame(vec![egui::Event::PointerMoved(overflow)]);
        rig.frame(click_at(overflow));
        rig.settle();
        let watchlists = rig.at_text(Scope::Watchlists.title());
        rig.frame(vec![egui::Event::PointerMoved(watchlists)]);
        rig.frame(click_at(watchlists));
        rig.settle();
        assert_eq!(rig.picker.scope, Scope::Watchlists);
        let (_, out) = rig.frame_with_output(Vec::new());
        assert_tabs_unclipped(&out, &all_tabs);
        assert_tab_visible_unclipped(&out, Scope::Watchlists.title());

        // Dashboards is also kept whole and unclipped when selected.
        rig.picker.set_scope(Scope::Dashboards);
        rig.settle();
        let (_, out) = rig.frame_with_output(Vec::new());
        assert_tabs_unclipped(&out, &all_tabs);
        assert_tab_visible_unclipped(&out, Scope::Dashboards.title());
    }

    // Tab key cycles every scope at 568pt and always keeps the active tab visible and unclipped.
    let mut rig = Rig::sized(568.0, 600.0, "btc");
    for expected in &all_tabs {
        assert_eq!(rig.picker.scope, *expected);
        let (_, out) = rig.frame_with_output(Vec::new());
        assert_tabs_unclipped(&out, &all_tabs);
        assert_tab_visible_unclipped(&out, expected.title());
        rig.key(Key::Tab, Modifiers::NONE);
        rig.settle();
    }
    assert_eq!(rig.picker.scope, Scope::All);

    // Pure partition unit check: promotes selected index into visible without exceeding budget.
    let (visible, hidden) = tabs::partition_tabs(&[40.0, 50.0, 60.0, 70.0], 8.0, Some(3), 130.0);
    assert_eq!(visible, [0, 3]);
    assert_eq!(hidden, [1, 2]);
}

#[test]
fn futures_enter_uses_real_continuous_and_arrow_keys_reach_exact_dated_contracts() {
    let mut rig = Rig::new(1100., "MES");
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "MES@CME.USD.CONTFUT.1"
    );
    assert_eq!(rig.names(), ["MES", "MES — Example share"]);
    // Before the host can deliver any quote, the preview already knows this is history only.
    rig.picker.caches.preview = true;
    rig.settle();
    rig.at_text("Periodic updates");
    rig.picker.caches.preview = false;
    let output = rig.key(Key::Enter, Modifiers::NONE);
    assert!(
        matches!(output, Some(Output::Replace(hit)) if hit.full_symbol == "MES@CME.USD.CONTFUT.1")
    );

    rig.picker.open_typed("IBKR:MES");
    rig.picker.set_scope(Scope::Futures);
    rig.settle();
    rig.key(Key::ArrowRight, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.names().len(), 8);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "MESH7@CME.USD.FUT.1"
    );
    rig.key(Key::ArrowLeft, Modifiers::NONE);
    rig.settle();
    assert_eq!(rig.names(), ["MES"]);
    // Opening by key cannot restore a selection from the folded group.
    rig.key(Key::ArrowRight, Modifiers::NONE);
    rig.settle();
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "MES@CME.USD.CONTFUT.1"
    );
    rig.key(Key::ArrowLeft, Modifiers::NONE);
    rig.settle();
    let expand = rig.at_text("+7");
    rig.frame(vec![egui::Event::PointerMoved(expand)]);
    assert!(rig.frame(click_at(expand)).is_none());
    rig.settle();
    assert_eq!(rig.names().len(), 8);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "MESM7@CME.USD.FUT.2"
    );
    let output = rig.key(Key::Enter, Modifiers::SHIFT);
    assert!(matches!(output, Some(Output::Add(hit)) if hit.full_symbol == "MESM7@CME.USD.FUT.2"));
}

#[test]
fn futures_enter_before_ibkr_replies_waits_for_the_requested_contract_only() {
    let mut rig = Rig::new(1080., "");
    let ctx = rig.screen.ctx.clone();
    for (query, target) in [
        ("/MES", "MES@CME.USD.CONTFUT.1"),
        ("IBKR:MESH7", "MESH7@CME.USD.FUT.1"),
    ] {
        rig.picker.open_typed(query);
        // Latch Enter before dispatching the stub, independent of the worker's speed.
        let mut keys = Keys {
            pick: true,
            ..Default::default()
        };
        rig.picker.future_keys(&ctx, &Rows::default(), &mut keys);
        assert!(!keys.pick && rig.picker.pending_future.is_some());
        let deadline = Instant::now() + Duration::from_secs(15);
        while rig.picker.listing(&ctx).searching {
            assert!(Instant::now() < deadline, "broker stub did not reply");
            std::thread::yield_now();
        }
        let output = rig.frame(vec![]);
        assert!(matches!(output, Some(Output::Replace(hit)) if hit.full_symbol == target));
    }
    rig.picker.open_typed("MES");
    let mut keys = Keys {
        pick: true,
        ..Default::default()
    };
    rig.picker.future_keys(&ctx, &Rows::default(), &mut keys);
    assert!(rig.picker.pending_future.is_some());
    rig.picker.set_scope(Scope::Stocks);
    rig.settle();
    assert!(rig.picker.pending_future.is_none());
    assert!(rig.picker.is_open());
}

#[test]
fn futures_named_expiries_are_direct_and_a_missing_continuous_is_never_guessed() {
    for query in ["MESH7", "IBKR:MESH2027"] {
        let mut rig = Rig::new(1080., query);
        assert_eq!(rig.names().len(), 1);
        let output = rig.key(Key::Enter, Modifiers::NONE);
        assert!(
            matches!(output, Some(Output::Replace(hit)) if hit.full_symbol == "MESH7@CME.USD.FUT.1")
        );
    }
    let mut hits = micro_contracts();
    let unlisted = futures::group(&hits, "MESM2030", &Default::default(), PickMode::Chart).unwrap();
    assert!(unlisted.is_empty());
    let mut local = hits[1].clone();
    local.future.as_mut().unwrap().month = None;
    let items = futures::group(
        std::slice::from_ref(&local),
        "MESH7",
        &Default::default(),
        PickMode::Chart,
    )
    .unwrap();
    assert_eq!(items, [Item::Market(local)]);
    // Unknown shortcut but a genuine family name in the provider's metadata.
    let generic: Vec<_> = hits
        .iter()
        .cloned()
        .map(|mut hit| {
            hit.symbol = hit.symbol.replacen("MES", "QX99", 1);
            hit.full_symbol = hit.full_symbol.replacen("MES", "QX99", 1);
            hit.future.as_mut().unwrap().root = "QX99".to_owned();
            hit
        })
        .collect();
    let items = futures::group(&generic, "QX99", &Default::default(), PickMode::Chart).unwrap();
    assert!(
        matches!(&items[..], [Item::Family(family)] if family.count == 7 && family.market().is_some())
    );
    let [Item::Family(first)] = &items[..] else {
        unreachable!()
    };
    let mut venues = generic.clone();
    venues.extend(generic.iter().cloned().map(|mut hit| {
        hit.full_symbol = hit.full_symbol.replace("@CME.USD.", "@EUREX.EUR.");
        hit
    }));
    let open = [first.key.clone()].into_iter().collect();
    let split = futures::group(&venues, "QX99", &open, PickMode::Chart).unwrap();
    assert_eq!(split.len(), 9);
    assert!(matches!(&split[0], Item::Family(family) if family.open && family.count == 7));
    assert!(
        split[1..8]
            .iter()
            .all(|item| matches!(item, Item::Market(hit) if hit.full_symbol.contains("@CME.USD.")))
    );
    assert!(matches!(&split[8], Item::Family(family) if !family.open && family.count == 7));
    let exact = futures::group(&venues, "QX99H2027", &open, PickMode::Chart).unwrap();
    assert_eq!(exact.len(), 2);
    assert!(
        exact
            .iter()
            .all(|item| matches!(item, Item::Market(hit) if hit.ticker() == "QX99H7"))
    );

    hits.retain(|hit| !hit.source.is_continuous_future(&hit.full_symbol));
    let items = futures::group(&hits, "MES", &Default::default(), PickMode::Chart).unwrap();
    let [Item::Family(family)] = items.as_slice() else {
        panic!("family expected")
    };
    assert_eq!(family.count, 7);
    assert!(family.market().is_none());
}

#[test]
fn futures_watchlist_asks_for_dated_contracts_and_retains_their_ids() {
    let mut rig = Rig::new(1080., "MES");
    assert!(matches!(
        rig.key(Key::Enter, Modifiers::NONE),
        Some(Output::Replace(_))
    ));
    rig.picker.open_for_watchlist("Favorites");
    rig.settle();
    // A chart-only continuous series from recents cannot become a watchlist quote.
    assert!(!rig.picker.recents.is_empty());
    assert!(
        rig.picker
            .highlighted
            .as_ref()
            .and_then(Item::market)
            .is_none_or(|hit| !hit.source.is_continuous_future(&hit.full_symbol))
    );
    rig.type_text("MES");
    assert!(rig.picker.highlighted().is_none());
    assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
    rig.settle();
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let output = rig.key(Key::Enter, Modifiers::NONE);
    assert!(
        matches!(output, Some(Output::Watchlist(hit)) if hit.full_symbol == "MESH7@CME.USD.FUT.1")
    );
    assert!(rig.picker.is_open());

    // A shortcut for a different venue with the same root must not silently offer CME.
    let ctx = rig.screen.ctx.clone();
    for other in ["MES@EUREX.USD.CONTFUT.1", "MES@CME.EUR.CONTFUT.1"] {
        rig.picker.open_watchlist_contracts(&ctx, "Indices", other);
        rig.settle();
        assert!(rig.names().is_empty(), "{other}");
        assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
    }

    // An Enter on the opener itself must not fold or select the new sheet's first row.
    rig.screen
        .run(vec![press(Key::Enter, Modifiers::NONE)], |ui| {
            rig.picker
                .open_watchlist_contracts(ui.ctx(), "Indices", "MES@CME.USD.CONTFUT.1");
            assert!(!Keys::read(ui.ctx(), ChainKeys::None).pick);
        });
    rig.settle();
    assert_eq!(rig.names().len(), 8);
    assert_eq!(rig.picker.list_name, "Indices");
    assert!(rig.picker.highlighted().is_none());
    rig.in_list = vec![InstrumentId::new(DataSource::Ibkr, "MESH7@CME.USD.FUT.1")];
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert!(matches!(rig.key(Key::Enter, Modifiers::SHIFT),
        Some(Output::Watchlist(hit)) if hit.full_symbol == "MESM7@CME.USD.FUT.2"));
    assert!(rig.picker.is_open());
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.picker.is_open());
}

#[test]
#[ignore = "IBKR futures families and dated contracts, using fixture data only"]
fn gallery_of_futures_families() {
    if gallery_dir().is_none() {
        return;
    }
    for (name, width, height, preview) in [
        ("desktop", 1120., 730., false),
        ("compact", 608., 460., false),
        ("preview", 1050., 690., true),
    ] {
        let mut rig = sample_contracts(width, height, preview);
        let (_, out) = rig.frame_with_output(vec![]);
        rig.screen.save(&format!("contracts-{name}"), out);
        rig.key(Key::ArrowRight, Modifiers::NONE);
        rig.settle();
        let (_, out) = rig.frame_with_output(vec![]);
        rig.screen.save(&format!("contracts-{name}-expanded"), out);
    }
}

fn sample_contracts(width: f32, height: f32, preview: bool) -> Rig {
    let mut rig = Rig::sized(width, height, "");
    assert!(rig.picker.feeds.save(&rig.store, feeds::Change::Restore));
    assert!(
        rig.picker
            .feeds
            .save(&rig.store, feeds::Change::Set(DataSource::Ibkr, true))
    );
    rig.picker.open_typed("MES");
    rig.picker.set_scope(Scope::Futures);
    rig.picker.caches.preview = preview;
    rig.settle();
    rig
}

impl SymbolPicker {
    /// Settled in memory with the same sample contracts as the individual modal renders.
    pub(crate) fn sample_expiries() -> Self {
        let mut rig = sample_contracts(1120., 730., false);
        rig.key(Key::ArrowRight, Modifiers::NONE);
        rig.settle();
        rig.picker
    }
}

/// A paced broker, with a faster feed already on screen. No wall-clock
/// sleeps or actual connection, even when running in parallel.
fn waiting_for_nvda() -> Rig {
    let mut rig = Rig::new(1140., "");
    rig.picker.backend.ibkr_state = || (0, Duration::from_secs(30));
    assert!(rig.picker.feeds.save(&rig.store, feeds::Change::All(false)));
    assert!(
        rig.picker
            .feeds
            .save(&rig.store, feeds::Change::Set(DataSource::Yahoo, true))
    );
    assert!(rig.picker.feeds.save(
        &rig.store,
        feeds::Change::Priority(0, Some(DataSource::Ibkr))
    ));
    rig.picker.open_typed("nvda");
    rig.picker.search.receive(
        DataSource::Yahoo,
        "nvda",
        Ok(vec![SearchResult::new(
            DataSource::Yahoo,
            "NVDA — NVIDIA",
            "NVDA",
        )]),
    );
    rig.frame(vec![]);
    assert_eq!(rig.picker.highlighted().unwrap().source, DataSource::Yahoo);
    rig
}

fn broker_nvda() -> SearchResult {
    SearchResult::new(DataSource::Ibkr, "NVDA — NVIDIA", "NVDA")
}

#[test]
fn fast_enter_waits_for_the_preferred_feed_retains_modifiers_and_ignores_partial_hits() {
    for modifiers in [Modifiers::NONE, Modifiers::SHIFT, Modifiers::ALT] {
        let mut rig = waiting_for_nvda();
        rig.can_overlay = true;
        assert!(rig.frame(vec![press(Key::Enter, modifiers)]).is_none());
        assert!(rig.frame(vec![]).is_none());
        rig.picker.search.receive(
            DataSource::Ibkr,
            "nvda",
            Ok(vec![
                SearchResult::new(DataSource::Ibkr, "NVDAX", "NVDAX"),
                broker_nvda(),
            ]),
        );
        let out = rig.frame(vec![]);
        match out {
            Some(Output::Replace(hit)) if modifiers == Modifiers::NONE => {
                assert_eq!(hit, broker_nvda())
            }
            Some(Output::Add(hit)) if modifiers == Modifiers::SHIFT => {
                assert_eq!(hit, broker_nvda())
            }
            Some(Output::Overlay(hit)) if modifiers == Modifiers::ALT => {
                assert_eq!(hit, broker_nvda())
            }
            _ => panic!("wrong action for {modifiers:?}"),
        }
    }
}

#[test]
fn enter_uses_an_enabled_exact_pair_after_stock_preferences_even_when_already_open() {
    use DataSource::{Binance, Coinbase, Ibkr, Yahoo};
    for (query, expected, modifiers, late) in [
        ("ethusdt", "ETHUSDT", Modifiers::NONE, false),
        ("ETHUSDT", "ETHUSDT", Modifiers::SHIFT, true),
        ("ETHUSDT.P", "ETHUSDT.P", Modifiers::NONE, false),
    ] {
        let mut rig = waiting_for_nvda();
        for source in [Binance, Coinbase] {
            assert!(
                rig.picker
                    .feeds
                    .save(&rig.store, feeds::Change::Set(source, true))
            );
        }
        assert!(
            rig.picker
                .feeds
                .save(&rig.store, feeds::Change::Priority(1, Some(Yahoo)))
        );
        rig.picker.open_typed(query);
        let key = query.to_lowercase();
        let pairs = vec![
            pair(Binance, "WBETHUSDT", "WBETH", "USDT"),
            pair(Binance, "ETHUSDT.P", "ETH", "USDT"),
            pair(Binance, "ETHUSDT", "ETH", "USDT"),
        ];
        rig.picker.search.receive(Yahoo, &key, Ok(vec![]));
        let send = late.then(|| rig.picker.search.delay_answer(Binance, &key));
        if !late {
            rig.picker.search.receive(Binance, &key, Ok(pairs.clone()));
            rig.picker.search.receive(
                Coinbase,
                &key,
                Ok(vec![pair(Coinbase, "ETH-USDT", "ETH", "USDT")]),
            );
        }
        rig.frame(vec![]);
        assert!(rig.frame(vec![press(Key::Enter, modifiers)]).is_none());
        rig.picker.search.receive(Ibkr, &key, Ok(vec![]));
        if let Some(send) = send {
            assert!(rig.frame(vec![]).is_none());
            send.send(Ok(pairs)).unwrap();
        }
        let selected = match rig.frame(vec![]) {
            Some(Output::Replace(hit)) if modifiers == Modifiers::NONE => hit,
            Some(Output::Add(hit)) if modifiers == Modifiers::SHIFT => hit,
            _ => panic!("Enter lost the exact listing for {query}"),
        };
        assert_eq!(selected.source, Binance);
        assert_eq!(selected.full_symbol, expected);
    }
}

#[test]
fn missing_broker_match_needs_a_choice_and_late_replies_cannot_steal_it() {
    let mut rig = waiting_for_nvda();
    assert!(
        rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
            .is_none()
    );
    rig.picker
        .search
        .receive(DataSource::Ibkr, "nvda", Ok(vec![]));
    assert!(rig.frame(vec![]).is_none());
    assert_eq!(rig.picker.selection_intent.missing, Some(DataSource::Ibkr));
    assert!(
        rig.frame(vec![press(Key::ArrowDown, Modifiers::NONE)])
            .is_none()
    );
    rig.picker
        .search
        .receive(DataSource::Ibkr, "nvda", Ok(vec![broker_nvda()]));
    rig.frame(vec![]);
    assert!(
        matches!(rig.frame(vec![press(Key::Enter, Modifiers::NONE)]),
        Some(Output::Replace(hit)) if hit.source == DataSource::Yahoo)
    );
    let mut rig = waiting_for_nvda();
    assert!(
        rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
            .is_none()
    );
    rig.picker
        .search
        .receive(DataSource::Ibkr, "nvda", Ok(vec![broker_nvda()]));
    assert!(rig.frame(vec![egui::Event::Text("X".into())]).is_none());
    assert!(rig.frame(vec![]).is_none());
    assert!(rig.picker.is_open());
    assert!(rig.picker.query().to_ascii_lowercase().ends_with('x'));
}

#[test]
fn ibkr_directory_answers_before_debounce_and_the_last_character_wins_over_enter() {
    let mut rig = waiting_for_nvda();
    rig.picker.backend.ibkr_cached = |query| (query == "nvda").then(|| (vec![broker_nvda()], true));
    rig.picker.open_typed("nvd");
    rig.frame(vec![]);
    rig.frame(vec![]);
    assert!(
        rig.frame(vec![
            egui::Event::Text("A".into()),
            press(Key::Enter, Modifiers::NONE)
        ])
        .is_none()
    );
    assert!(matches!(rig.frame(vec![]), Some(Output::Replace(hit)) if hit == broker_nvda()));
    rig.picker.open_typed("NVDA");
    rig.picker.search.edited();
    assert!(
        matches!(rig.frame(vec![press(Key::Enter, Modifiers::NONE)]), Some(Output::Replace(hit)) if hit == broker_nvda())
    );
}

#[test]
fn only_edits_before_return_are_submitted_and_escape_never_commits() {
    let mut rig = waiting_for_nvda();
    rig.picker.backend.ibkr_cached = |query| (query == "nvda").then(|| (vec![broker_nvda()], true));
    for one_packet in [true, false] {
        rig.picker.open_typed("nv");
        rig.frame(vec![]);
        rig.frame(vec![]);
        let mut events = vec![
            egui::Event::Text("D".into()),
            press(Key::Enter, Modifiers::NONE),
        ];
        if one_packet {
            events.push(egui::Event::Text("A".into()));
        }
        assert!(rig.frame(events).is_none());
        if !one_packet {
            assert!(rig.frame(vec![egui::Event::Text("A".into())]).is_none());
        }
        assert!(
            rig.frame(vec![]).is_none(),
            "only the old spelling was submitted"
        );
        assert!(rig.picker.query().eq_ignore_ascii_case("nvda"));
        assert!(rig.picker.is_open());
        assert!(
            matches!(rig.key(Key::Enter,Modifiers::NONE),Some(Output::Replace(hit)) if hit==broker_nvda())
        );
    }
    rig.picker.open_typed("nvda");
    rig.frame(vec![]);
    assert!(
        rig.frame(vec![
            press(Key::Enter, Modifiers::NONE),
            press(Key::Escape, Modifiers::NONE)
        ])
        .is_none()
    );
    assert!(!rig.picker.is_open());
}

#[test]
fn a_completed_futures_lookup_never_substitutes_a_stock_or_another_month() {
    let mut rig = Rig::new(1080., "");
    for query in ["MES", "MESH7", "IBKR:MESH7"] {
        rig.picker.open_submitted(query);
        let slot = rig
            .picker
            .lookup()
            .search_key(DataSource::Ibkr, rig.picker.scope);
        rig.picker.search.receive(
            DataSource::Ibkr,
            &slot,
            Ok(vec![SearchResult::new(DataSource::Ibkr, "MES", "MES")]),
        );
        assert!(rig.frame(vec![]).is_none());
        assert_eq!(rig.picker.selection_intent.missing, Some(DataSource::Ibkr));
        assert!(rig.picker.is_open());
    }
}

#[test]
fn two_fallbacks_respect_order_errors_and_do_not_race_the_broker() {
    use DataSource::{Ibkr, Vci, Yahoo};
    use feeds::Change;
    for (broker, first, expected) in [
        (
            Ok(vec![broker_nvda()]),
            Ok(vec![SearchResult::new(Vci, "NVDA", "NVDA")]),
            Ibkr,
        ),
        (
            Ok(vec![]),
            Ok(vec![SearchResult::new(Vci, "NVDA", "NVDA")]),
            Vci,
        ),
        (
            Err(ProviderError::interrupted(Ibkr)),
            Ok(vec![SearchResult::new(Vci, "NVDAA", "NVDAA")]),
            Yahoo,
        ),
    ] {
        let mut rig = waiting_for_nvda();
        for (index, feed) in [(1, Vci), (2, Yahoo)] {
            assert!(
                rig.picker
                    .feeds
                    .save(&rig.store, Change::Priority(index, Some(feed)))
            );
        }
        rig.picker.open_typed("NVDA");
        assert_eq!(
            rig.picker.feeds.order(),
            [Some(Ibkr), Some(Vci), Some(Yahoo)]
        );
        rig.picker.search.receive(
            Yahoo,
            "nvda",
            Ok(vec![SearchResult::new(Yahoo, "NVDA", "NVDA")]),
        );
        rig.picker.search.receive(Vci, "nvda", first);
        assert!(
            rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
                .is_none()
        );
        assert!(rig.frame(vec![]).is_none());
        rig.picker.search.receive(Ibkr, "nvda", broker);
        let Some(Output::Replace(hit)) = rig.frame(vec![]) else {
            panic!("expected {expected:?} after the primary replied");
        };
        assert_eq!(hit.source, expected);
        assert_eq!(hit.full_symbol, "NVDA");
        // Reordering is a swap, never a duplicate. Hiding a prioritized
        // provider promotes the remaining feeds; Reset clears both slots.
        assert!(
            rig.picker
                .feeds
                .save(&rig.store, Change::Priority(0, Some(Yahoo)))
        );
        assert_eq!(
            rig.picker.feeds.order(),
            [Some(Yahoo), Some(Vci), Some(Ibkr)]
        );
        assert!(rig.picker.feeds.save(&rig.store, Change::Set(Vci, false)));
        assert_eq!(rig.picker.feeds.order(), [Some(Yahoo), Some(Ibkr), None]);
        assert!(rig.picker.feeds.save(&rig.store, Change::Priority(1, None)));
        assert_eq!(rig.picker.feeds.order(), [Some(Yahoo), None, None]);
        assert!(rig.picker.feeds.save(&rig.store, Change::Restore));
        assert_eq!(rig.picker.feeds.order(), [None; 3]);
    }
}

#[test]
fn a_catalogue_result_that_requires_setup_yields_to_a_usable_fallback() {
    let mut rig = waiting_for_nvda();
    use DataSource::{Alpaca, Ibkr, Yahoo};
    for (index, source) in [(1, Alpaca), (2, Yahoo)] {
        assert!(
            rig.picker
                .feeds
                .save(&rig.store, feeds::Change::Priority(index, Some(source)))
        );
    }
    rig.picker.open_submitted("NVDA");
    for source in [Alpaca, Yahoo] {
        rig.picker.search.receive(
            source,
            "nvda",
            Ok(vec![SearchResult::new(source, "NVDA", "NVDA")]),
        );
    }
    rig.picker.search.receive(Ibkr, "nvda", Ok(vec![]));
    assert!(matches!(rig.frame(vec![]),Some(Output::Replace(hit)) if hit.source==Yahoo));
}
#[test]
fn a_preference_follows_visibility_and_explicit_venue_wins() {
    use feeds::Change;
    let mut rig = waiting_for_nvda();
    assert_eq!(rig.picker.feeds.preferred(), Some(DataSource::Ibkr));
    rig.picker.set_venue(Some(DataSource::Yahoo));
    assert!(
        matches!(rig.frame(vec![press(Key::Enter, Modifiers::NONE)]),
        Some(Output::Replace(hit)) if hit.source == DataSource::Yahoo)
    );
    assert!(rig.picker.feeds.save(&rig.store, Change::Preload(false)));
    assert!(
        rig.picker
            .feeds
            .save(&rig.store, Change::Set(DataSource::Ibkr, false))
    );
    assert!(rig.picker.feeds.save(&rig.store, Change::All(true)));
    rig.picker.open_add();
    assert_eq!(rig.picker.feeds.preferred(), None);
    assert!(
        rig.picker
            .feeds
            .save(&rig.store, Change::Priority(0, Some(DataSource::Yahoo)))
    );
    rig.picker.open_typed("IBKR:NVDA");
    rig.picker
        .search
        .receive(DataSource::Ibkr, "nvda", Ok(vec![broker_nvda()]));
    assert!(
        matches!(rig.frame(vec![press(Key::Enter, Modifiers::NONE)]),
        Some(Output::Replace(hit)) if hit.source == DataSource::Ibkr)
    );
    assert!(rig.picker.feeds.save(&rig.store, Change::Restore));
    rig.picker.open_add();
    assert_eq!(rig.picker.feeds.preferred(), None);
}

#[test]
fn feed_choices_survive_reopening_and_hidden_prefix_is_one_search_only() {
    use feeds::Change;
    let mut rig = Rig::new(1080., "btc");
    let mut other = SymbolPicker::with_backend(rig.store.clone(), STUB);
    other.open_compare();
    let ctx = &rig.screen.ctx;
    assert!(other.feeds.save(&rig.store, Change::All(false)));
    assert!(
        other
            .feeds
            .save(&rig.store, Change::Set(DataSource::Coinbase, true))
    );
    ctx.request_repaint();
    rig.settle();
    assert_eq!(rig.names(), ["BTC-USD", "BTC-USDT", "BTC-EUR"]);
    assert_eq!(
        rig.picker.lookup().searched(Scope::All),
        [DataSource::Coinbase]
    );
    rig.picker.open_for_watchlist("Favorites");
    rig.type_text("BINANCE:BTCUSDT");
    assert_eq!(rig.names(), ["BTCUSDT"]);
    assert_eq!(
        rig.picker.highlighted().unwrap().source,
        DataSource::Binance
    );
    assert!(!rig.picker.feeds.contains(DataSource::Binance));
    rig.picker.open_for_script("btc", None);
    rig.settle();
    assert_eq!(
        rig.picker.highlighted().unwrap().source,
        DataSource::Coinbase
    );
    assert!(rig.picker.feeds.save(&rig.store, Change::Restore));
    other.open_add();
    assert!(other.feeds.contains(DataSource::Yahoo));
    assert!(other.feeds.contains(DataSource::Binance));
    assert!(!other.feeds.contains(DataSource::Bybit));
    // The explicit hiding of an active market survives a new picker and auto-detection.
    assert!(
        other
            .feeds
            .save(&rig.store, Change::Set(DataSource::Yahoo, false))
    );
    rig.picker.open("AAPL", Some(DataSource::Yahoo));
    assert!(!rig.picker.feeds.contains(DataSource::Yahoo));
    assert_ne!(rig.picker.venue, Some(DataSource::Yahoo));
}

#[test]
fn feed_defaults_restore_a_saved_gateway_and_an_explicit_prefix_can_reach_it_once() {
    use crate::service::ibkr::{CONNECTION_KEY, Connection};
    use feeds::Change;
    let mut rig = Rig::new(1080., "");
    // A local settings fixture only. Never initialize or connect a real Gateway.
    let saved = Connection {
        reserved_lines: 12,
        ..Default::default()
    };
    rig.store
        .lock()
        .unwrap()
        .set_setting(CONNECTION_KEY, &saved)
        .unwrap();
    assert!(rig.picker.feeds.save(&rig.store, Change::Restore));
    rig.picker.open_add();
    for source in [
        DataSource::Ibkr,
        DataSource::Yahoo,
        DataSource::Binance,
        DataSource::Coinbase,
        DataSource::Polymarket,
        DataSource::Kalshi,
    ] {
        assert!(rig.picker.feeds.contains(source), "{source:?}");
    }
    assert!(
        rig.picker
            .feeds
            .save(&rig.store, Change::Set(DataSource::Ibkr, false))
    );
    rig.picker.open_typed("MES");
    rig.settle();
    assert_eq!(rig.names(), ["MES — Example share"]);
    rig.picker.open_typed("IBKR:MES");
    rig.settle();
    assert_eq!(rig.names(), ["MES"]);
    assert_eq!(
        rig.picker.highlighted().unwrap().symbol,
        "MES@CME.USD.CONTFUT.1"
    );
    assert!(!rig.picker.feeds.contains(DataSource::Ibkr));
    // The chart's shortcut goes straight to this venue's expiries even with IBKR hidden.
    rig.picker
        .open_contracts(&rig.screen.ctx, "MES@CME.USD.CONTFUT.1");
    rig.settle();
    assert_eq!(rig.picker.scope, Scope::Futures);
    assert_eq!(rig.names().len(), 8);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let pick = rig.key(Key::Enter, Modifiers::NONE);
    assert!(matches!(pick, Some(Output::Replace(hit)) if hit.full_symbol == "MESH7@CME.USD.FUT.1"));
    assert!(!rig.picker.feeds.contains(DataSource::Ibkr));
    rig.picker
        .open_watchlist_contracts(&rig.screen.ctx, "Active", "MES@CME.USD.CONTFUT.1");
    rig.settle();
    rig.type_text("H2027");
    let pick = rig.key(Key::Enter, Modifiers::NONE);
    assert!(
        matches!(pick, Some(Output::Watchlist(hit)) if hit.full_symbol == "MESH7@CME.USD.FUT.1")
    );
    assert!(!rig.picker.feeds.contains(DataSource::Ibkr));
    rig.picker.open_typed("MES");
    rig.settle();
    assert_eq!(rig.names(), ["MES — Example share"]);
    assert!(rig.picker.feeds.save(&rig.store, Change::Restore));
    rig.picker.open_add();
    assert!(rig.picker.feeds.contains(DataSource::Ibkr));
    assert_eq!(
        rig.store
            .lock()
            .unwrap()
            .setting::<Connection>(CONNECTION_KEY),
        Some(saved)
    );
}

#[test]
fn feed_editor_does_not_pick_a_chart_and_reset_restores_search() {
    let mut rig = Rig::new(1080., "btc");
    let at = rig.at_text(&format!("Feeds · {}", rig.picker.feeds.visible.len()));
    rig.frame(vec![egui::Event::PointerMoved(at)]);
    rig.frame(click_at(at));
    rig.settle();
    assert!(rig.picker.feeds.editing);
    assert!(rig.key(Key::Enter, Modifiers::NONE).is_none());
    let hide = rig.at_text("Hide all");
    rig.frame(vec![egui::Event::PointerMoved(hide)]);
    rig.frame(click_at(hide));
    rig.settle();
    assert!(rig.picker.feeds.visible.is_empty());
    let source = rig.at_text("Coinbase");
    rig.frame(vec![egui::Event::PointerMoved(source)]);
    rig.frame(click_at(source));
    rig.settle();
    assert_eq!(rig.picker.feeds.visible.as_ref(), &[DataSource::Coinbase]);
    let reset = rig.at_text("Restore defaults");
    rig.frame(vec![egui::Event::PointerMoved(reset)]);
    rig.frame(click_at(reset));
    rig.key(Key::Escape, Modifiers::NONE);
    rig.settle();
    assert!(rig.picker.is_open() && !rig.picker.feeds.editing);
    assert_eq!(rig.picker.query(), "btc");
    assert!(rig.picker.feeds.contains(DataSource::Binance));
    assert!(!rig.picker.feeds.contains(DataSource::Bybit));
}

#[test]
fn hide_all_removes_suggestions_trending_and_related_markets() {
    let mut rig = Rig::new(1080., "");
    assert!(rig.picker.feeds.save(&rig.store, feeds::Change::All(false)));
    rig.picker.open_add();
    for scope in [
        Scope::All,
        Scope::Options,
        Scope::Futures,
        Scope::Indices,
        Scope::Predictions,
    ] {
        rig.picker.set_scope(scope);
        rig.settle();
        assert!(rig.names().is_empty(), "{scope:?}");
        assert!(rig.picker.filter_menu().is_none());
        rig.at_text("No feeds selected for this tab");
    }
    rig.picker.open_typed("BINANCE:BTCUSDT");
    rig.settle();
    let hit = rig
        .picker
        .highlighted
        .as_ref()
        .unwrap()
        .market()
        .unwrap()
        .clone();
    assert_eq!(
        rig.picker.search.related(&rig.screen.ctx, &hit),
        Some(Vec::new())
    );
}

#[test]
#[ignore = "search feed management at normal and compact window widths"]
fn gallery_of_search_feeds() {
    if gallery_dir().is_none() {
        return;
    }
    for (name, width, height) in [("desktop", 1140., 730.), ("compact", 608., 460.)] {
        let mut rig = Rig::sized(width, height, "btc");
        assert!(rig.picker.feeds.save(&rig.store, feeds::Change::Restore));
        assert!(rig.picker.feeds.save(
            &rig.store,
            feeds::Change::Priority(0, Some(DataSource::Ibkr))
        ));
        for (index, source) in [(1, DataSource::Yahoo), (2, DataSource::Coinbase)] {
            assert!(
                rig.picker
                    .feeds
                    .save(&rig.store, feeds::Change::Priority(index, Some(source)))
            );
        }
        rig.picker.open("btc", Some(DataSource::Ibkr));
        rig.settle();
        let (_, out) = rig.frame_with_output(vec![]);
        rig.screen.save(&format!("feeds-{name}-search"), out);
        rig.picker.feeds.editing = true;
        rig.settle();
        let (_, out) = rig.frame_with_output(vec![]);
        rig.screen.save(&format!("feeds-{name}"), out);
        let at = rig.at_text("Interactive Brokers");
        rig.frame(vec![egui::Event::PointerMoved(at)]);
        rig.frame(click_at(at));
        rig.settle();
        let (_, out) = rig.frame_with_output(vec![]);
        rig.screen.save(&format!("feeds-{name}-preferred"), out);
    }
}

#[test]
#[ignore = "a compact market list and its optional detail view"]
fn gallery_of_new_search() {
    if gallery_dir().is_none() {
        return;
    }
    let mut rig = Rig::new(1000., "btc");
    for expanded in [false, true] {
        rig.picker.caches.preview = expanded;
        rig.settle();
        let (_, out) = rig.frame_with_output(vec![]);
        rig.screen.save(&format!("picker-new-{expanded}"), out);
    }
}

#[test]
fn a_covered_symbol_picker_waits_for_its_own_escape() {
    let mut rig = Rig::sized(960.0, 620.0, "btc");
    let env = Env {
        on_tab: &[],
        quote: None,
        replacing: None,
        overlaid: &[],
        can_overlay: false,
        cards_on_tab: &[],
        in_list: &[],
    };
    kit::sheet::under_another_sheet("min-symbol-picker", vec2(960.0, 620.0), |ctx| {
        assert!(rig.picker.show(ctx, &env).is_none());
        assert!(rig.picker.is_open());
    });
}

/// The same edit, production layout and local inputs before and after a picker change.
/// Measure the event frame and the frame immediately after it. Do not wait out the network
/// debounce or put the cost of constructing the fixtures on the typing path.
#[test]
#[ignore = "timing and pictures on a quiet machine"]
fn typing_with_loaded_listings() {
    let mut rig = Rig::new(1536., "");
    rig.picker.set_watchlists(
        (0..10)
            .map(|group| WatchlistGroup {
                name: format!("List {group}"),
                markets: (0..5000)
                    .map(|n| {
                        let ticker = format!("A{group}{n:04}");
                        SearchResult::new(
                            DataSource::Yahoo,
                            format!("{ticker} — Alder {n}"),
                            ticker,
                        )
                    })
                    .collect(),
            })
            .collect(),
    );
    rig.picker.offer_dismissed = true;
    for scope in [Scope::All, Scope::Watchlists] {
        rig.picker.set_scope(scope);
        let mut elapsed = Vec::new();
        let mut immediate = 0;
        let mut saved = 0;
        for trial in 0..5 {
            rig.picker.query.clear();
            rig.picker.search.edited();
            rig.frame(vec![]);
            for text in ["A", "A4", "A42", "A420", "A4201", "A42017"] {
                let event = egui::Event::Text(text[text.len() - 1..].to_owned());
                let start = Instant::now();
                let (_, first) = rig.frame_with_output(vec![event]);
                let first_time = start.elapsed();
                let selected = rig.picker.highlighted();
                let (_, next) = rig.frame_with_output(vec![]);
                elapsed.push((first_time, start.elapsed()));
                if first_time >= Duration::from_millis(5) {
                    eprintln!("{scope:?}, trial {trial}, {text}: {first_time:?}");
                }
                assert_eq!(rig.picker.query(), text);
                // The input field itself can contain an exact ticker.
                let words = Screen::words(&first);
                let found = words.iter().any(|word| {
                    word.len() == 6
                        && word.starts_with(text)
                        && word[1..].bytes().all(|b| b.is_ascii_digit())
                        && (word != text || selected.as_ref().is_some_and(|id| id.symbol == *word))
                });
                // On a broad prefix, more highly ranked local markets can fill the viewport.
                // Count them only if the first visible listing itself matches the new text.
                let local = selected
                    .as_ref()
                    .is_some_and(|id| id.symbol.starts_with(text) && words.contains(&id.symbol));
                saved += usize::from(found);
                immediate += usize::from(found || local);
                if trial == 0 && text == "A" {
                    rig.screen.save(&format!("first-key-{scope:?}"), next);
                }
            }
        }
        elapsed.sort_unstable();
        let n = elapsed.len();
        eprintln!(
            "{scope:?}, 50,000 listings: {immediate}/{n} event frames have a local hit ({saved} saved); \
                   event and two-frame times, p50 {:?}, p95 {:?}, max {:?}",
            elapsed[n / 2],
            elapsed[n * 95 / 100],
            elapsed[n - 1]
        );
    }
}

#[test]
fn first_key_uses_loaded_listings_and_a_completion_only_replaces_its_own_hints() {
    let mut rig = Rig::new(1200., "");
    let stock = |symbol: &str, company: &str| {
        SearchResult::new(DataSource::Yahoo, format!("{symbol} — {company}"), symbol)
    };
    let first = stock("QZA", "Field Test");
    let second = stock("QZB", "Sữa Việt");
    rig.picker.set_watchlists(vec![WatchlistGroup {
        name: "Saved".into(),
        markets: vec![first.clone(), second.clone(), first.clone()],
    }]);
    let (_, frame) = rig.frame_with_output(vec![egui::Event::Text("Q".into())]);
    assert!(Screen::words(&frame).contains(&"QZA".to_string()));
    assert_eq!(
        rig.names()
            .iter()
            .filter(|hit| *hit == &first.symbol)
            .count(),
        1
    );
    rig.frame(vec![egui::Event::Text("Z".into())]);
    assert_eq!(rig.names(), [first.symbol.clone(), second.symbol.clone()]);
    rig.picker
        .search
        .receive(DataSource::Yahoo, "q", Ok(vec![stock("Q", "Too late")]));
    rig.frame(vec![press(Key::ArrowDown, Modifiers::NONE)]);
    assert_eq!(rig.picker.highlighted().unwrap().symbol, "QZB");

    // A late exact match on a different feed must not move an explicit selection.
    rig.picker.search.receive(
        DataSource::Alpaca,
        "qz",
        Ok(vec![SearchResult::new(DataSource::Alpaca, "QZ", "QZ")]),
    );
    rig.frame(vec![]);
    assert_eq!(rig.picker.highlighted().unwrap().symbol, "QZB");
    assert_eq!(rig.names(), ["QZ".to_string(), first.symbol, second.symbol]);

    // If the selected listing goes away, Return must not choose its replacement.
    rig.picker
        .search
        .receive(DataSource::Yahoo, "qz", Ok(Vec::new()));
    assert!(
        rig.frame(vec![press(Key::Enter, Modifiers::NONE)])
            .is_none()
    );
    assert_eq!(rig.names(), ["QZ"]);
    rig.picker.query = "sua viet".into();
    rig.picker.search.edited();
    assert_eq!(rig.names(), ["QZB — Sữa Việt"]);
    rig.picker.set_venue(Some(DataSource::Alpaca));
    assert!(rig.names().is_empty());
}

#[test]
fn a_first_frame_hint_is_not_a_provider_answer_to_a_submitted_ticker() {
    let mut rig = Rig::new(1200., "");
    rig.picker.set_watchlists(vec![WatchlistGroup {
        name: "Saved".into(),
        markets: vec![SearchResult::new(DataSource::Yahoo, "QZZ — Partial", "QZZ")],
    }]);
    let delayed = rig.picker.search.delay_answer(DataSource::Yahoo, "qz");
    assert!(
        rig.frame(vec![
            egui::Event::Paste("QZ".into()),
            press(Key::Enter, Modifiers::NONE)
        ])
        .is_none()
    );
    assert_eq!(rig.picker.highlighted().unwrap().symbol, "QZZ");
    assert!(rig.frame(vec![]).is_none());
    let exact = SearchResult::new(DataSource::Yahoo, "QZ — Exact", "QZ");
    delayed.send(Ok(vec![exact.clone()])).unwrap();
    assert!(matches!(rig.frame(vec![]), Some(Output::Replace(hit)) if hit == exact));
}

#[test]
fn keyboard_wrap_reaches_an_unpainted_watchlist_market_across_sections() {
    let mut rig = Rig::new(1000., "");
    rig.picker.set_scope(Scope::Watchlists);
    rig.picker.set_watchlists(
        (0..20)
            .map(|i| WatchlistGroup {
                name: format!("Set {i}"),
                markets: (0..50)
                    .map(|j| {
                        let symbol = format!("Z{i:02}{j:02}");
                        SearchResult::new(DataSource::Yahoo, &symbol, &symbol)
                    })
                    .collect(),
            })
            .collect(),
    );
    rig.settle();
    let (_, out) = rig.frame_with_output(vec![]);
    assert!(!Screen::words(&out).contains(&"Z1949".to_owned()));
    rig.key(Key::ArrowUp, Modifiers::NONE);
    rig.settle();
    let (_, out) = rig.frame_with_output(vec![]);
    assert!(Screen::words(&out).contains(&"Z1949".to_owned()));
    assert!(
        matches!(rig.key(Key::Enter, Modifiers::NONE), Some(Output::Replace(hit)) if hit.full_symbol == "Z1949")
    );
}
