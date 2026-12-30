//! The watchlist sidebar as pictures, in both themes: the default columns with the month's chart,
//! a wider list with every price column, the chart off, compact rows and loading charts. Run by
//! hand: `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib watchlist::gallery -- --ignored`.

use crate::model::watchlist::layout::Flags;
use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
use crate::model::watchlist::{
    Watchlist, WatchlistColumn, WatchlistInstrument, WatchlistSymbolDisplay,
};
use crate::ui::render_tests::Screen;
use crate::ui::theme;
use crate::ui::watchlist::sidebar::{self, WatchlistSidebarInput, WatchlistSidebarState};
use crate::ui::watchlist::values::Extra;
use eframe::egui::{self, Vec2};
use local_charts_market_core::DataSource;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::market::quote::{ExtendedQuote, ExtendedSession};
use local_charts_market_core::market::trend::Trend;
use std::collections::HashMap;

/// Symbol, name as a search hit gives it, price, day's change, volume, and the month's drift.
const MARKETS: [(DataSource, &str, &str, f64, f64, f64, f32); 8] = [
    (
        DataSource::Binance,
        "BTCUSDT",
        "BTCUSDT",
        67_099.99,
        -1_214.01,
        9_012.0,
        -0.08,
    ),
    (
        DataSource::Binance,
        "ETHUSDT",
        "ETHUSDT",
        1_898.22,
        -31.66,
        119_900.0,
        -0.12,
    ),
    (
        DataSource::Binance,
        "SOLUSDT",
        "SOLUSDT",
        75.26,
        -2.93,
        1_600_000.0,
        -0.2,
    ),
    (
        DataSource::Binance,
        "DOGEUSDT",
        "DOGEUSDT",
        0.06261,
        -0.00193,
        230_110_000.0,
        -0.1,
    ),
    (
        DataSource::Alpaca,
        "NVDA — NVIDIA Corporation",
        "NVDA",
        161.03,
        -7.0,
        17_240_000.0,
        -0.06,
    ),
    (
        DataSource::Alpaca,
        "AAPL — Apple Inc.",
        "AAPL",
        355.33,
        0.06,
        1_310_000.0,
        0.05,
    ),
    (
        DataSource::Alpaca,
        "TSLA — Tesla, Inc.",
        "TSLA",
        387.16,
        -12.34,
        1_710_000.0,
        0.04,
    ),
    (
        DataSource::Binance,
        "BNBUSDT",
        "BNBUSDT",
        614.74,
        -15.57,
        63_800.0,
        -0.05,
    ),
];

const DEFAULT_COLUMNS: [WatchlistColumn; 2] =
    [WatchlistColumn::Last, WatchlistColumn::ChangePercent];
const PRICE_COLUMNS: [WatchlistColumn; 3] = [
    WatchlistColumn::Last,
    WatchlistColumn::ChangePercent,
    WatchlistColumn::Volume,
];

/// A month of closes that wanders around a drift, the same for a market every run.
fn month(seed: usize, drift: f32) -> Vec<f32> {
    let mut level = 100.0_f32;
    (0..30)
        .map(|day| {
            let wobble = (((day * 7 + seed * 13) % 11) as f32 - 5.0) * 0.6;
            level += drift * 100.0 / 30.0 + wobble;
            level
        })
        .collect()
}

fn quote(last: f64, change: f64, volume: f64) -> WatchlistQuote {
    WatchlistQuote {
        last: Some(last),
        change: Some(change),
        change_percent: Some(change / (last - change) * 100.0),
        volume: Some(volume),
        freshness: Freshness::Live,
        ..Default::default()
    }
}

/// The stocks trading outside regular hours, one in each session, so each mark is pictured.
fn extended(symbol: &str, last: f64, change: f64) -> Option<ExtendedQuote> {
    let session = match symbol {
        "NVDA" => ExtendedSession::Pre,
        "AAPL" => ExtendedSession::Post,
        "TSLA" => ExtendedSession::Overnight,
        _ => return None,
    };
    Some(ExtendedQuote {
        session,
        price: last * 1.004,
        timestamp_ms: 0,
        regular_close: last,
        previous_close: Some(last - change),
        regular_close_ms: 0,
    })
}

struct Case {
    name: &'static str,
    columns: &'static [WatchlistColumn],
    shows_chart: bool,
    shows_description: bool,
    symbol_display: WatchlistSymbolDisplay,
    /// Extra width over the list's minimum.
    extra: f32,
    /// Trends known: false shows every chart still loading.
    loaded: bool,
}

#[test]
#[ignore = "writes pictures"]
fn gallery_of_the_sidebar() {
    let _restore = theme::RestoreDefaultTheme;
    let cases = [
        Case {
            name: "default",
            columns: &DEFAULT_COLUMNS,
            shows_chart: true,
            shows_description: true,
            symbol_display: WatchlistSymbolDisplay::CompanyName,
            extra: 0.0,
            loaded: true,
        },
        Case {
            name: "ticker-only",
            columns: &DEFAULT_COLUMNS,
            shows_chart: true,
            shows_description: true,
            symbol_display: WatchlistSymbolDisplay::Ticker,
            extra: 0.0,
            loaded: true,
        },
        Case {
            name: "volume-wide",
            columns: &PRICE_COLUMNS,
            shows_chart: true,
            shows_description: true,
            symbol_display: WatchlistSymbolDisplay::CompanyName,
            extra: 60.0,
            loaded: true,
        },
        Case {
            name: "chart-off",
            columns: &DEFAULT_COLUMNS,
            shows_chart: false,
            shows_description: true,
            symbol_display: WatchlistSymbolDisplay::CompanyName,
            extra: 0.0,
            loaded: true,
        },
        Case {
            name: "compact",
            columns: &DEFAULT_COLUMNS,
            shows_chart: true,
            shows_description: false,
            symbol_display: WatchlistSymbolDisplay::CompanyName,
            extra: 0.0,
            loaded: true,
        },
        Case {
            name: "loading",
            columns: &DEFAULT_COLUMNS,
            shows_chart: true,
            shows_description: true,
            symbol_display: WatchlistSymbolDisplay::CompanyName,
            extra: 0.0,
            loaded: false,
        },
    ];

    let mut list = Watchlist::new("Favorites");
    let mut quotes = HashMap::new();
    let mut trends = HashMap::new();
    for (index, (source, symbol, id, last, change, volume, drift)) in MARKETS.iter().enumerate() {
        let item = WatchlistInstrument::from_market(*source, symbol, id);
        let extended = extended(id, *last, *change);
        let quote = WatchlistQuote {
            extended,
            ..quote(*last, *change, *volume)
        };
        quotes.insert(item.instrument.key(), quote);
        trends.insert(item.instrument.key(), Trend::Ready(month(index, *drift)));
        list.add(item, None).expect("added");
    }
    let second = list.instruments().nth(1).map(|item| item.id);
    let lookup = |id: &InstrumentId| quotes.get(&id.key()).cloned();
    let flags = Flags::default();
    let no_trends = HashMap::new();

    for case in cases {
        let mut list = list.clone();
        list.display.columns = case.columns.to_vec();
        list.display.shows_chart = case.shows_chart;
        list.display.shows_description = case.shows_description;
        list.display.symbol_display = case.symbol_display;
        let width = if list.display.columns.len() > 3 {
            612.0
        } else {
            390.0
        } + case.extra;
        let lists = vec![list];
        for light in [false, true] {
            let mut screen = Screen::new(Vec2::new(width, 520.0));
            screen.ctx.set_theme(if light {
                egui::ThemePreference::Light
            } else {
                egui::ThemePreference::Dark
            });
            let mut state = WatchlistSidebarState::default();
            state.selected_entry = second;
            let input = WatchlistSidebarInput {
                extra: Default::default(),
                volume: &|_| None,
                fundamentals: &|_| None,
                today: crate::model::chart::events::new_york(0).0,
                lists: &lists,
                flags: &flags,
                quote: &lookup,
                trends: if case.loaded { &trends } else { &no_trends },
                focused_market: None,
                load_failed: false,
                error: None,
                import_report: None,
            };
            let mut last = None;
            // Hover the fifth row, so the pictures show a lit row beside the hairlines.
            let hover = egui::pos2(width * 0.5, 280.0);
            for _ in 0..4 {
                last = Some(screen.run(vec![egui::Event::PointerMoved(hover)], |ui| {
                    theme::sync(ui.ctx());
                    egui::CentralPanel::default()
                        .frame(egui::Frame::new().fill(theme::chrome()))
                        .show(ui, |ui| {
                            sidebar::show(ui, &mut state, &input);
                        });
                }));
            }
            let theme_name = if light { "light" } else { "dark" };
            screen.save(
                &format!("watchlist-{}-{theme_name}", case.name),
                last.expect("a frame"),
            );
        }
    }
}

/// The sidebar in the pseudo-locale, with markets and with an empty list, in both themes: every
/// word put through `tr!` shows in brackets, so a text with words and none is a literal that
/// skipped it. Column titles, sort keys and flags come from the model, which is not converted yet.
#[test]
fn the_sidebar_draws_in_the_pseudo_locale() {
    use crate::i18n::{Locale, with_locale};
    let _restore = theme::RestoreDefaultTheme;
    let data = [
        "BTCUSDT",
        "ETHUSDT",
        "SOLUSDT",
        "DOGEUSDT",
        "BNBUSDT",
        "NVDA",
        "AAPL",
        "TSLA",
        "NVIDIA",
        "Apple",
        "Tesla",
        "Favorites",
        "Last",
        "Chg",
        "Live",
        "1M",
        "Binance",
        "Alpaca",
    ];
    let mut full = Watchlist::new("Favorites");
    let mut quotes = HashMap::new();
    let mut trends = HashMap::new();
    for (index, (source, symbol, id, last, change, volume, drift)) in MARKETS.iter().enumerate() {
        let item = WatchlistInstrument::from_market(*source, symbol, id);
        quotes.insert(item.instrument.key(), quote(*last, *change, *volume));
        trends.insert(item.instrument.key(), Trend::Ready(month(index, *drift)));
        full.add(item, None).expect("added");
    }
    let lookup = |id: &InstrumentId| quotes.get(&id.key()).cloned();
    let flags = Flags::default();
    with_locale(Locale::PSEUDO, || {
        for (name, list) in [
            ("filled", full.clone()),
            ("empty", Watchlist::new("Favorites")),
        ] {
            let width = if list.display.columns.len() > 3 {
                612.0
            } else {
                390.0
            } + 60.0;
            let lists = vec![list];
            for light in [false, true] {
                let mut screen = Screen::new(Vec2::new(width, 520.0));
                screen.ctx.set_theme(if light {
                    egui::ThemePreference::Light
                } else {
                    egui::ThemePreference::Dark
                });
                let mut state = WatchlistSidebarState::default();
                let input = WatchlistSidebarInput {
                    extra: Default::default(),
                    volume: &|_| None,
                    fundamentals: &|_| None,
                    today: crate::model::chart::events::new_york(0).0,
                    lists: &lists,
                    flags: &flags,
                    quote: &lookup,
                    trends: &trends,
                    focused_market: None,
                    load_failed: false,
                    error: None,
                    import_report: None,
                };
                let mut last = None;
                for _ in 0..4 {
                    last = Some(screen.run(vec![], |ui| {
                        theme::sync(ui.ctx());
                        egui::CentralPanel::default()
                            .frame(egui::Frame::new().fill(theme::chrome()))
                            .show(ui, |ui| {
                                sidebar::show(ui, &mut state, &input);
                            });
                    }));
                }
                let output = last.expect("a frame");
                let loose = crate::ui::trade::pseudo_text::untranslated(&output, &data);
                let tag = if light { "light" } else { "dark" };
                screen.save(&format!("watchlist-{name}-pseudo-{tag}"), output);
                assert!(
                    loose.is_empty(),
                    "{name} ({tag}): texts that skipped `tr!`: {loose:?}"
                );
            }
        }
    });
}

/// The keyboard opens the same chooser as the title or the chart membership menu.
#[test]
#[ignore = "writes pictures"]
fn list_shortcut_gallery() {
    let _restore = theme::RestoreDefaultTheme;
    let mut list = Watchlist::new("Favorites");
    let item = WatchlistInstrument::from_market(DataSource::Ibkr, "AMD", "AMD");
    list.add(item.clone(), None).unwrap();
    let lists = [
        list,
        Watchlist::new("Daily breakouts"),
        Watchlist::new("Korean equities"),
    ];
    let input = WatchlistSidebarInput {
        extra: Default::default(),
        volume: &|_| None,
        fundamentals: &|_| None,
        today: crate::model::chart::events::new_york(0).0,
        lists: &lists,
        flags: &Flags::default(),
        quote: &|_| None,
        trends: &HashMap::new(),
        focused_market: None,
        load_failed: false,
        error: None,
        import_report: None,
    };
    for choose in [false, true] {
        let mut state = WatchlistSidebarState::default();
        let mut screen = Screen::new(Vec2::new(358.0, 466.0));
        screen.ctx.set_theme(egui::ThemePreference::Dark);
        let mut last = None;
        for pass in 0..6 {
            if pass == 1 {
                state.show_lists = true;
                state.add_to = choose.then(|| item.clone());
            }
            last = Some(screen.run(vec![], |ui| {
                theme::sync(ui.ctx());
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::chrome()))
                    .show(ui, |ui| {
                        sidebar::show(ui, &mut state, &input);
                    });
            }));
        }
        assert!(egui::Popup::is_any_open(&screen.ctx));
        screen.save(&format!("list-choose-{choose}"), last.unwrap());
    }
}

/// Real menu, pager and waiting rows, with a local fixture for prices.
#[test]
fn page_settings_choose_a_size_and_restore_scrolling() {
    use crate::model::watchlist::PageSettings;
    use crate::ui::render_tests::Clicker;
    use sidebar::WatchlistAction;
    let _restore = theme::RestoreDefaultTheme;
    for light in [false, true] {
        let mut list = Watchlist::new("Favorites");
        let mut quotes = HashMap::new();
        for (i, &(source, name, id, last, change, volume, _)) in MARKETS.iter().enumerate() {
            let item = WatchlistInstrument::from_market(source, name, id);
            let mut q = quote(last, change, volume);
            q.timestamp_ms = Some(crate::clock::now_ms() - i as i64 * 20_000);
            q.waiting_for_line = i == 2;
            if i != 3 {
                quotes.insert(item.instrument.key(), q);
            }
            list.add(item, None).unwrap();
        }
        let lookup = |id: &InstrumentId| quotes.get(&id.key()).cloned();
        let mut state = WatchlistSidebarState::default();
        let width = if list.display.columns.len() > 3 {
            612.0
        } else {
            390.0
        } + if light { 80.0 } else { 0.0 };
        let mut screen = Clicker::new(Vec2::new(760.0, 550.0));
        let tag = if light { "light" } else { "dark" };
        screen.context().set_theme(if light {
            egui::ThemePreference::Light
        } else {
            egui::ThemePreference::Dark
        });
        let mut draw = |ui: &mut egui::Ui| {
            theme::sync(ui.ctx());
            egui::Panel::right("watchlist")
                .exact_size(width)
                .frame(egui::Frame::new().fill(theme::chrome()))
                .show(ui, |ui| {
                    let actions = sidebar::show(
                        ui,
                        &mut state,
                        &WatchlistSidebarInput {
                            extra: Default::default(),
                            volume: &|_| None,
                            fundamentals: &|_| None,
                            today: crate::model::chart::events::new_york(0).0,
                            lists: std::slice::from_ref(&list),
                            flags: &Flags::default(),
                            quote: &lookup,
                            trends: &HashMap::new(),
                            focused_market: None,
                            load_failed: false,
                            error: None,
                            import_report: None,
                        },
                    );
                    for action in actions {
                        if let WatchlistAction::SetPages { pages, .. } = action {
                            list.display.pages = pages;
                        }
                    }
                });
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click("Watchlist options", &mut draw);
        screen.click_text("View", &mut draw);
        screen.save(&format!("watch-view-{tag}"), &mut draw);
        screen.click_text("5", &mut draw);
        screen.press_key(egui::Key::Escape, &mut draw);
        screen.press_key(egui::Key::Escape, &mut draw);
        screen.frame(vec![egui::Event::PointerGone], &mut draw);
        screen.save(&format!("watch-pages-{tag}"), &mut draw);
        assert!(
            screen.words().iter().any(|s| s == "Page 1 of 2"),
            "{:?}",
            screen.words()
        );
        assert!(
            screen
                .words()
                .iter()
                .any(|s| s.contains("Waiting for a line"))
        );
        screen.click("Next page (Page Down)", &mut draw);
        assert!(screen.words().iter().any(|s| s == "Page 2 of 2"));
        screen.click("Watchlist: Favorites", &mut draw);
        screen.click_text("Watchlist settings", &mut draw);
        screen.save(&format!("watch-settings-{tag}"), &mut draw);
        // The heading also answers to "Rows per page". The editable number
        // is drawn after the preset of the same size.
        screen.click_top_text("5", &mut draw);
        assert!(
            screen.popup_open(),
            "clicking the number must keep the field open"
        );
        screen.frame(vec![egui::Event::Text("3".into())], &mut draw);
        assert!(
            screen.words().iter().any(|word| word == "3"),
            "custom size entry: {:?}",
            screen.words()
        );
        screen.press_key(egui::Key::Enter, &mut draw);
        screen.press_key(egui::Key::Escape, &mut draw);
        screen.press_key(egui::Key::Escape, &mut draw);
        assert!(
            screen.words().iter().any(|s| s == "Page 1 of 3"),
            "{:?}",
            screen.words()
        );
        screen.click("Watchlist: Favorites", &mut draw);
        screen.click_text("Watchlist settings", &mut draw);
        screen.click_text("Scrolling list", &mut draw);
        let mut expected = PageSettings::paged(3);
        expected.enabled = false;
        assert_eq!(list.display.pages, expected);
    }
}

/// The UI pass only. No network, worker, rasterization or file I/O in the timed section.
/// Run alone with --ignored --nocapture --test-threads=1.
#[test]
#[ignore = "reports frame timings"]
fn thousand_symbol_frames() {
    use crate::model::watchlist::{PageSettings, WatchlistSortKey};
    use std::time::Instant;
    let mut list = Watchlist::new("Thousand");
    let mut quotes = HashMap::new();
    for i in 0..1000 {
        let symbol = format!("SYM{i:04}");
        let item = WatchlistInstrument::from_market(DataSource::Alpaca, &symbol, &symbol);
        quotes.insert(
            item.instrument.key(),
            quote(100.0 + f64::from(i), 0.5, 900.0),
        );
        list.push_unchecked(item);
    }
    let flags = Flags::new();
    let trends = HashMap::new();
    let lookup = |id: &InstrumentId| quotes.get(&id.key()).cloned();
    for (name, size, sorted) in [
        ("scroll", 0, false),
        ("sorted", 0, true),
        ("pages", 10, true),
    ] {
        if size > 0 {
            list.display.pages = PageSettings::paged(size);
        }
        if sorted {
            list.display.sort.key = WatchlistSortKey::Last;
            list.display.sort.ascending = false;
        }
        let mut screen = Screen::new(Vec2::new(438.0, 786.0));
        screen.ctx.set_pixels_per_point(1.0);
        let mut state = WatchlistSidebarState::default();
        state.set_shows_detail(false);
        let input = WatchlistSidebarInput {
            extra: Extra {
                revision: Some(Default::default()),
                ..Default::default()
            },
            volume: &|_| None,
            fundamentals: &|_| None,
            today: crate::model::chart::events::new_york(0).0,
            lists: std::slice::from_ref(&list),
            flags: &flags,
            quote: &lookup,
            trends: &trends,
            focused_market: None,
            load_failed: false,
            error: None,
            import_report: None,
        };
        let mut frame = || {
            screen.run(vec![], |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        std::hint::black_box(sidebar::show(ui, &mut state, &input));
                    });
            });
        };
        for _ in 0..10 {
            frame();
        }
        let mut samples = [0.0; 120];
        for sample in &mut samples {
            let started = Instant::now();
            frame();
            *sample = started.elapsed().as_secs_f64() * 1_000.0;
        }
        samples.sort_by(f64::total_cmp);
        eprintln!(
            "{name} 1000 rows, 120 frames, median {:.3} ms, p95 {:.3} ms",
            samples[60], samples[113]
        );
    }
}
