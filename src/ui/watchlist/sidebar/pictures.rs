//! Offline screens of the real components. The requested width includes the
//! rail. Set SIDEBAR_CASE, SIDEBAR_LANGUAGE, SIDEBAR_WIDTH, SIDEBAR_THEME
//! and SIDEBAR_SCALE to render a subset while comparing with sidebar.html.
use super::*;
use crate::i18n::{Locale, with_locale};
use crate::model::alert::{AlertAsset, AlertCondition, AlertState, PriceAlert};
use crate::model::watchlist::quote::Freshness;
use crate::ui::render_tests::{Clicker, Screen};
use crate::ui::watchlist::{
    appearance::{Block, Density, Field},
    values::{Extra, History, Position},
};
use crate::ui::workspace::quick_access as rail;
use local_charts_market_core::{
    DataSource, Kline,
    market::{
        quote::{ExtendedQuote, ExtendedSession},
        session,
    },
    screener::MovingAverages,
};

struct Desk {
    list: Watchlist,
    quotes: HashMap<String, WatchlistQuote>,
    marks: Flags,
    first: WatchlistInstrument,
    trends: HashMap<String, Trend>,
    history: HashMap<String, History>,
    positions: HashMap<String, Position>,
    expected: HashMap<String, Day>,
    alerts: HashMap<String, Vec<PriceAlert>>,
    facts: Option<Snapshot>,
    today: Day,
}

fn sample(case: &str) -> Desk {
    let today: Day = "2026-02-09".parse().unwrap();
    let now = crate::clock::now_ms();
    let names = [
        ("ALDR", "Alder Systems", 128.03, 6.37),
        ("TILA", "Tilia Networks", 114.39, -1.80),
        ("SYLO", "Sylo Energy", 82.94, 3.69),
        ("RVEL", "Ravel Textiles", 161.20, -5.42),
        ("LYNX", "Lynx Robotics", 48.13, 4.12),
        ("MESA", "Mesa Mining", 44.99, -0.42),
        ("BRCH", "Birch Corp.", 136.83, 2.18),
        ("VCTA", "Vecta Capital", 71.24, -1.16),
        ("PANO", "Panorama", 15.36, 0.2),
        ("ALTO", "Alto Labs", 48.72, -1.14),
    ];
    let mut list = Watchlist::new("Favorites");
    let mut quotes = HashMap::new();
    let mut marks = Flags::default();
    let mut trends = HashMap::new();
    let mut section = None;
    for (n, &(symbol, name, last, change)) in names.iter().enumerate() {
        if n == 0 || n == 4 {
            section = Some(
                list.add_section(if n == 0 { "Core" } else { "On watch" }, None)
                    .unwrap()
                    .id,
            );
        }
        let item = WatchlistInstrument::from_market(
            DataSource::Alpaca,
            &format!("{symbol} — {name}"),
            symbol,
        );
        let key = item.instrument.key();
        let mut q = WatchlistQuote {
            last: Some(last),
            change: Some(change),
            change_percent: Some(change / (last - change) * 100.),
            volume: Some(8_300_000. + n as f64 * 125_000.),
            freshness: Freshness::Live,
            timestamp_ms: Some(now - 4000),
            ..Default::default()
        };
        if case == "warnings" && n == 0 {
            q.freshness = Freshness::Stale;
            q.delayed = true;
            q.timestamp_ms = Some(now - 2_200_000);
        }
        if case == "extended" && n < 5 {
            q.extended = Some(ExtendedQuote {
                session: if n % 2 == 0 {
                    ExtendedSession::Post
                } else {
                    ExtendedSession::Pre
                },
                price: last + change / 9.,
                regular_close: last,
                regular_close_ms: now - 4_200_000,
                previous_close: Some(last - change),
                timestamp_ms: now - 32_000,
            });
        }
        if matches!(case, "pages" | "waiting" | "sorted") {
            match n {
                1 => {
                    q.waiting_for_line = true;
                    q.freshness = Freshness::Stale;
                    q.timestamp_ms = Some(now - 338_000);
                }
                2 => {
                    q.delayed = true;
                    q.freshness = Freshness::Delayed;
                    q.timestamp_ms = Some(now - 900_000);
                }
                3 => {
                    q.freshness = Freshness::Stale;
                    q.timestamp_ms = Some(now - 7_500_000);
                }
                4 => {
                    q = WatchlistQuote::default();
                    q.waiting_for_line = true;
                }
                5 => q.freshness = Freshness::MarketClosed,
                _ => {}
            }
        }
        if n == 0 || n == 3 || n == 6 {
            marks.insert(key.clone(), WatchlistFlag::ALL[(n + 2) % 6]);
        }
        quotes.insert(key.clone(), q);
        trends.insert(
            key,
            Trend::Ready(
                (0..32)
                    .map(|i| {
                        (last - change
                            + change * i as f64 / 31.
                            + change * ((i * 11 + n) % 5) as f64 / 21.)
                            as f32
                    })
                    .collect(),
            ),
        );
        list.add(item, section).unwrap();
    }
    let first = list.instruments().next().unwrap().clone();
    let key = first.instrument.key();
    let end = i64::from(today.epoch_days());
    let bars = (end - 500..=end)
        .filter(|&day| session::is_trading_day(day))
        .map(|day| {
            let price = 128.03 - (end - day) as f64 * 0.1 + ((end - day) % 6) as f64 * 0.13;
            Kline {
                open_time: session::open_ms(day),
                close_time: session::close_ms(day) - 1,
                open: price - 2.,
                high: price + 0.15,
                low: price - 6.36,
                close: price,
                volume: if day == end { 8_300_000. } else { 3_200_000. },
            }
        })
        .collect::<Vec<_>>();
    let history = HashMap::from([(
        key.clone(),
        History {
            bars: bars.into(),
            fetched_ms: session::close_ms(end),
        },
    )]);
    let positions = HashMap::from([(key.clone(), Position::manual(40., Some(4531.2)))]);
    let expected = HashMap::from([(key.clone(), today.plus(78))]);
    let mut rules = Vec::new();
    for condition in [
        AlertCondition::CrossesAbove { target: 129. },
        AlertCondition::CrossesBelow { target: 104. },
        AlertCondition::Crosses { target: 147.80 },
    ] {
        rules.push(PriceAlert::new(
            AlertAsset::new(first.instrument.clone(), "ALDR", "Alder Systems"),
            condition,
            now,
        ));
    }
    rules[1].state = AlertState::Paused;
    let alerts = HashMap::from([(key, rules)]);
    if matches!(case, "pages" | "sorted") {
        list.display.pages = watchlist::PageSettings::paged(5);
    }
    if case == "sorted" {
        list.display.sort = WatchlistSort {
            key: WatchlistSortKey::Last,
            ascending: false,
        };
    }
    if case == "empty" {
        list.entries.clear();
    }
    let mut snapshot = crate::ui::fundamentals::sample::snapshot();
    if let Some(data) = &mut snapshot.filings.data {
        Arc::make_mut(&mut data.value).name = "Alder Systems".into();
    }
    if case == "partial" {
        snapshot.facts.data = None;
        snapshot.facts.error = Some(degenview_fundamentals::Error::MissingContact);
    }
    Desk {
        list,
        quotes,
        marks,
        first,
        trends,
        history,
        positions,
        expected,
        alerts,
        facts: (case != "missing").then_some(snapshot),
        today,
    }
}

fn state(desk: &Desk, case: &str) -> WatchlistSidebarState {
    let mut state = WatchlistSidebarState::default();
    let list = &desk.list;
    state.select_list(list.id);
    let density = match case {
        "compact" | "pages" => Density::Compact,
        "slim" | "warnings" => Density::Slim,
        "detailed" | "company" | "financials" | "alerts" | "averages" | "reaction" | "partial" => {
            Density::Detailed
        }
        _ => Density::Comfortable,
    };
    let mut look = Look::preset(density);
    let first = match case {
        "alerts" => Some(Block::Alerts),
        "averages" => Some(Block::Averages),
        "financials" => Some(Block::Statements),
        "reaction" => Some(Block::Reaction),
        "partial" => Some(Block::Stats),
        _ => None,
    };
    if let Some(first) = first {
        look.company.sections.sort_by_key(|s| s.block != first);
    }
    if case == "waiting" {
        state.shows_detail = false;
    }
    if case == "positions" {
        for column in &mut look.list.columns {
            column.visible = matches!(
                column.field,
                Field::Position | Field::Profit | Field::Alerts
            );
        }
    }
    if case == "filter" {
        state.filter_visible = true;
        state.filter.text = "does not match".into();
    }
    if case == "filtered" {
        state.filter_visible = true;
        state.filter.text = "systems".into();
    }
    if case == "empty" {
        state.shows_detail = false;
    }
    if matches!(case, "everything" | "no-logo" | "warnings") {
        use crate::ui::watchlist::identity::Naming;
        let mut chart = true;
        let preset = if case == "everything" {
            Naming::Everything
        } else {
            Naming::Beside
        };
        preset.apply(&mut look.list.identity, &mut chart);
        for col in &mut look.list.columns {
            if col.field == Field::Trend {
                col.visible = chart;
            }
        }
        preset.apply(&mut look.company.identity, &mut look.company.chart);
        look.list.shade_change = true;
        look.list.separators = false;
        look.list.section_count = false;
        if case == "everything" {
            look.list.identity.logo_size = 26;
            look.list.identity.font_size = 15;
            look.list.height = 50;
        }
    }
    state.apply_look(list.id, look);
    if matches!(case, "detailed" | "company" | "alerts") {
        state.pinned = Some(desk.first.clone());
    }
    state.stock.list_folded = first.is_some() || matches!(case, "company" | "missing");
    let id = &desk.first.instrument;
    state.stock.select(id);
    let day = i64::from(desk.today.epoch_days());
    state.stock.data = Some(Ok(crate::service::screener::levels::Snapshot {
        fetched_ms: session::close_ms(day),
        levels: MovingAverages {
            day,
            close: 128.03,
            levels: std::array::from_fn(|i| Some(127.71 - i as f64 * 5.36)),
        },
    }));
    state.stock.selected = Some(0xfff);
    state.stock.alerts.active[0] = Some(0.25);
    state.stock.alerts.has_regular_trade = true;
    match case {
        "blocks" | "header-options" => state.editor.open(list.id, editor::Sheet::Company),
        "columns" | "row-options" => state.editor.open(list.id, editor::Sheet::Columns),
        "save" => state.editor.open(list.id, editor::Sheet::Save),
        "lists" => state.show_lists = true,
        _ => {}
    }
    state.editor.advanced = matches!(case, "header-options" | "row-options");
    state
}

impl Desk {
    fn draw(
        &self,
        ui: &mut egui::Ui,
        case: &str,
        state: &mut WatchlistSidebarState,
        rail: bool,
    ) -> Vec<WatchlistAction> {
        let lookup = |id: &InstrumentId| self.quotes.get(&id.key()).cloned();
        let position = |key: &str| self.positions.get(key).copied();
        let snapshot = |id: &InstrumentId| {
            (id == &self.first.instrument)
                .then(|| self.facts.clone())
                .flatten()
        };
        let input = WatchlistSidebarInput {
            lists: std::slice::from_ref(&self.list),
            flags: &self.marks,
            quote: &lookup,
            trends: &self.trends,
            focused_market: (!matches!(case, "empty" | "failed" | "filter"))
                .then_some(&self.first.instrument),
            load_failed: case == "failed",
            error: None,
            import_report: None,
            fundamentals: &snapshot,
            volume: &|_| None,
            today: self.today,
            extra: Extra {
                known: Some(&snapshot),
                revision: Some(Default::default()),
                intraday: Some(&self.trends),
                history: (case != "missing").then_some(&self.history),
                positions: Some(&position),
                expected: Some(&self.expected),
                alerts: Some(&self.alerts),
                ..Default::default()
            },
        };
        theme::sync(ui.ctx());
        if rail {
            let tools = rail::Tool::ALL.map(|tool| rail::Entry {
                tool,
                enabled: true,
                open: tool == rail::Tool::Watchlist,
            });
            egui::Panel::right("rail")
                .exact_size(rail::WIDTH)
                .frame(egui::Frame::new().fill(theme::chrome()))
                .show(ui, |ui| {
                    rail::bar(ui, &rail::Preferences::default(), &tools, 2, true);
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::chrome()))
            .show(ui, |ui| show(ui, state, &input))
            .inner
    }
}

fn selected(name: &str, part: &str) -> bool {
    std::env::var(name).map_or(true, |value| value.split(',').any(|s| s == part))
}

#[test]
#[ignore = "writes the sidebar matrix for comparison with sidebar.html"]
fn sidebar_pictures() {
    let _restore = theme::RestoreDefaultTheme;
    for case in [
        "compact",
        "comfortable",
        "detailed",
        "slim",
        "extended",
        "pages",
        "sorted",
        "waiting",
        "company",
        "financials",
        "reaction",
        "averages",
        "alerts",
        "partial",
        "missing",
        "positions",
        "columns",
        "blocks",
        "appearance",
        "row-options",
        "header-options",
        "no-logo",
        "everything",
        "warnings",
        "save",
        "lists",
        "empty",
        "failed",
        "filter",
        "filtered",
    ] {
        if !selected("SIDEBAR_CASE", case) {
            continue;
        }
        let desk = sample(case);
        for locale in Locale::all().filter(|l| selected("SIDEBAR_LANGUAGE", l.tag())) {
            with_locale(locale, || {
                for light in [false, true] {
                    let mode = if light { "light" } else { "dark" };
                    if !selected("SIDEBAR_THEME", mode) {
                        continue;
                    }
                    for width in [220, 300, 340, 360, 480] {
                        if width == 220 && !matches!(case, "slim" | "warnings" | "no-logo")
                            || !selected("SIDEBAR_WIDTH", &width.to_string())
                        {
                            continue;
                        }
                        for scale in [100, 150, 200] {
                            if !selected("SIDEBAR_SCALE", &scale.to_string()) {
                                continue;
                            }
                            let mut state = state(&desk, case);
                            let mut screen = Screen::new(egui::vec2(
                                width as f32,
                                if state.stock.list_folded { 960. } else { 786. },
                            ));
                            screen.ctx.set_theme(if light {
                                egui::ThemePreference::Light
                            } else {
                                egui::ThemePreference::Dark
                            });
                            // Screen queues 2x for its first frame. Apply that before
                            // choosing 1x, which otherwise looks like a no-op.
                            screen.run(vec![], |_| {});
                            screen.ctx.set_pixels_per_point(scale as f32 / 100.);
                            let mut run = || {
                                screen.run(vec![], |ui| {
                                    if case == "appearance" {
                                        let lists = crate::model::pages::ListPages {
                                            watchlists: vec![
                                                (
                                                    desk.list.id,
                                                    desk.list.name.clone(),
                                                    Default::default(),
                                                ),
                                                (
                                                    desk.list.id + 1,
                                                    "Second".into(),
                                                    Default::default(),
                                                ),
                                            ],
                                            ..Default::default()
                                        };
                                        theme::sync(ui.ctx());
                                        egui::CentralPanel::default().show(ui, |ui| {
                                            crate::ui::settings::appearance::sidebar(
                                                ui,
                                                &lists,
                                                &state.preferences,
                                                false,
                                            );
                                        });
                                    } else {
                                        desk.draw(ui, case, &mut state, true);
                                    }
                                })
                            };
                            for _ in 0..3 {
                                run();
                            }
                            let output = run();
                            assert_eq!(output.pixels_per_point, scale as f32 / 100.);
                            let name = format!("{case}-{}-{mode}-{width}-{scale}", locale.tag());
                            eprintln!("{name}  {:?}", Screen::truncated_text(&output));
                            screen.save(&name, output);
                        }
                    }
                }
            });
        }
    }
}

#[test]
fn the_alert_actions_belong_to_their_own_rule() {
    let desk = sample("alerts");
    let mut state = state(&desk, "alerts");
    let mut click = Clicker::new(egui::vec2(340., 670.));
    let mut actions = Vec::new();
    let mut frame = |ui: &mut egui::Ui| actions.extend(desk.draw(ui, "alerts", &mut state, true));
    for _ in 0..3 {
        click.frame(vec![], &mut frame);
    }
    click.click("Resume", &mut frame);
    let paused = desk.alerts[&desk.first.instrument.key()][1].id;
    assert_eq!(
        actions,
        [WatchlistAction::SetAlertState {
            id: paused,
            state: AlertState::Active
        }]
    );
}

#[test]
fn sidebar_density_from_appearance_and_header_is_shared_by_list() {
    use crate::model::pages::ListPages;
    use crate::ui::settings::appearance;

    let desk = sample("comfortable");
    let id = desk.list.id;
    let mut state = state(&desk, "comfortable");
    let mut named = Look::preset(Density::Comfortable);
    named.company = Look::preset(Density::Slim).company;
    named.list.identity.logo = false;
    named.list.day_bar = false;
    named.company.identity.font_size = 16;
    state.apply_look(id, named.clone());
    let mut header = Clicker::new(egui::vec2(360., 750.));
    let mut frame = |ui: &mut egui::Ui| {
        desk.draw(ui, "comfortable", &mut state, false);
    };
    for _ in 0..3 {
        header.frame(vec![], &mut frame);
    }
    header.click("Sidebar appearance", &mut frame);
    header.click_text("Save as preset", &mut frame);
    open_sheet(&mut header, &mut frame);
    header.click_text("Preset name", &mut frame);
    header.frame(vec![egui::Event::Text("Review".into())], &mut frame);
    header.click_text("Save", &mut frame);
    header.click("Sidebar appearance", &mut frame);
    header.save("sidebar-presets", &mut frame);
    header.click_text("Slim", &mut frame);
    assert_eq!(state.look, Look::preset(Density::Slim));
    let selected = state.selected_entry;
    let lists = ListPages {
        watchlists: vec![
            (id, desk.list.name.clone(), Default::default()),
            (id + 1, "Second".into(), Default::default()),
        ],
        ..Default::default()
    };
    let store = crate::store::Store::open_in_memory().unwrap();
    use crate::host::sidebar;
    assert_eq!(state.preferences.named["Review"], named);
    sidebar::save(&store, &Preferences::default(), &state.preferences).unwrap();
    let mut settings = Clicker::new(egui::vec2(520., 495.));
    let mut draw = |ui: &mut egui::Ui| {
        let before = sidebar::load(&store).unwrap();
        if let Some(choice) = appearance::sidebar(ui, &lists, &before, false) {
            sidebar::apply(&store, &before, choice.list, choice.look).unwrap();
        }
        appearance::list_pages(ui, &lists);
    };
    for _ in 0..3 {
        settings.frame(vec![], &mut draw);
    }
    settings.click("Favorites: Slim", &mut draw);
    settings.save("sidebar-appearance", &mut draw);
    settings.click_text("Detailed", &mut draw);
    state.preferences = std::sync::Arc::new(sidebar::load(&store).unwrap());
    header.frame(vec![], &mut |ui| {
        desk.draw(ui, "comfortable", &mut state, false);
    });
    assert_eq!(state.look, Look::preset(Density::Detailed));
    assert_eq!(
        state.preferences.panel_width(Some(id)),
        Density::Detailed.width()
    );
    assert!(!state.preferences.lists.contains_key(&(id + 1)));
    assert_eq!(state.selected_entry, selected);
    settings.click("Second: Custom", &mut draw);
    settings.click_text("Review", &mut draw);
    let saved = sidebar::load(&store).unwrap();
    assert_eq!(saved.lists[&id], state.look);
    assert_eq!(saved.lists[&(id + 1)], named);
    assert_eq!(saved.title(&named), "Review");
    assert_eq!(
        saved.panel_width(Some(id)),
        Density::Detailed.width(),
        "Changing another list in Settings resized the current one"
    );
    assert_eq!(
        saved.panel_width(Some(id + 1)),
        Density::Comfortable.width()
    );
}

#[test]
#[ignore = "measures a thousand synthetic rows off screen"]
fn sidebar_frame_time() {
    let mut desk = sample("comfortable");
    for i in 10..1000 {
        let symbol = format!("X{i}");
        let item = WatchlistInstrument::from_market(DataSource::Alpaca, &symbol, &symbol);
        desk.list.add(item, None).unwrap();
    }
    assert_eq!(desk.list.instruments().count(), 1000);
    let mut state = state(&desk, "comfortable");
    state.shows_detail = false;
    let mut screen = Screen::new(egui::vec2(360., 786.));
    let mut frame = || {
        screen.run(vec![], |ui| {
            desk.draw(ui, "comfortable", &mut state, true);
        });
    };
    for _ in 0..10 {
        frame();
    }
    let mut times = [0u128; 200];
    for time in &mut times {
        let start = std::time::Instant::now();
        frame();
        *time = start.elapsed().as_micros();
    }
    times.sort_unstable();
    eprintln!("1000 rows, median {} µs, p95 {} µs", times[100], times[189]);
}

#[test]
fn a_density_change_keeps_the_first_visible_market_and_the_selection() {
    let mut desk = sample("comfortable");
    for i in 10..50 {
        let symbol = format!("X{i}");
        desk.list
            .add(
                WatchlistInstrument::from_market(DataSource::Alpaca, &symbol, &symbol),
                None,
            )
            .unwrap();
    }
    let mut state = state(&desk, "comfortable");
    state.shows_detail = false;
    let mut screen = Clicker::new(egui::vec2(360., 520.));
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "comfortable", &mut state, false);
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.frame(
        vec![egui::Event::PointerMoved(egui::pos2(100., 200.))],
        &mut draw,
    );
    screen.frame(
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., -665.),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        }],
        &mut draw,
    );
    for _ in 0..8 {
        screen.frame(vec![], &mut draw);
    }
    let first = state.drawn_markets()[0].clone();
    assert_ne!(first, desk.first.instrument);
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "comfortable", &mut state, false);
    };
    screen.click("Sidebar appearance", &mut draw);
    screen.click_text("Slim", &mut draw);
    assert_eq!(state.look, Look::preset(Density::Slim));
    assert_eq!(state.drawn_markets()[0], first);
    assert_eq!(state.selected_entry, Some(desk.first.id));
}

#[test]
fn a_saved_delayed_quote_keeps_both_warnings_in_rows_and_the_company() {
    let mut desk = sample("waiting");
    let q = desk.quotes.get_mut(&desk.first.instrument.key()).unwrap();
    q.freshness = Freshness::Stale;
    q.delayed = true;
    let mut state = state(&desk, "slim");
    let mut screen = Clicker::new(egui::vec2(190., 786.));
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "slim", &mut state, false);
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.save("sidebar-saved-delayed", &mut draw);
    let words = screen.words();
    assert!(
        words
            .iter()
            .filter(|s| s.contains("Saved") && s.contains("Delayed"))
            .count()
            >= 2,
        "{words:?}"
    );

    state.set_shows_detail(false);
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "slim", &mut state, false);
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.save("sidebar-folded-warnings", &mut draw);
    let words = screen.words();
    assert!(
        words
            .iter()
            .filter(|s| s.contains("Saved") && s.contains("Delayed"))
            .count()
            >= 2,
        "{words:?}"
    );
}

/// The centered sheet first measures the scroll area, then the fixed
/// preview. Resolve the button after both have taken their final places.
fn open_sheet(screen: &mut Clicker, draw: &mut impl FnMut(&mut egui::Ui)) {
    for _ in 0..5 {
        screen.frame(vec![], draw);
    }
}

#[test]
fn row_switches_change_the_preview_and_leave_one_identity_and_quote_warnings() {
    let desk = sample("waiting");
    let mut state = state(&desk, "waiting");
    // The independently configured folded company should not contribute the row's ticker.
    state.pinned = desk.list.instruments().nth(1).cloned();
    state.editor.open(desk.list.id, editor::Sheet::Columns);
    let mut screen = Clicker::new(egui::vec2(760., 860.));
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "waiting", &mut state, false);
    };
    open_sheet(&mut screen, &mut draw);
    screen.click("Logo", &mut draw);
    screen.click("Ticker Symbol", &mut draw);
    screen.save("sidebar-row-preview", &mut draw);
    let words = screen.words();
    assert!(
        words.iter().filter(|s| *s == "Alder Systems").count() >= 2,
        "{words:?}"
    );
    assert!(!words.iter().any(|s| s == "ALDR"));
    assert!(
        words.iter().filter(|s| *s == "Core").count() >= 2,
        "preview the section as well as the row"
    );
    screen.click("Company Name", &mut draw);
    screen.press_key(egui::Key::Escape, &mut draw);
    let words = screen.words();
    assert!(words.iter().any(|s| s == "ALDR" || s == "Alder Systems"));
    assert!(words.iter().any(|s| s.contains("Delayed")));
    assert!(words.iter().any(|s| s.contains("Saved")));
    screen.click("Actions for Alder Systems", &mut draw);
    assert!(screen.popup_open());
    assert!(!state.look.list.identity.logo);
    assert_eq!(state.preferences.title(&state.look), "Custom");
}

#[test]
fn company_switches_preview_the_pin_without_changing_the_list() {
    let desk = sample("waiting");
    let mut state = state(&desk, "blocks");
    let pinned = desk.list.instruments().nth(2).unwrap().clone();
    state.pinned = Some(pinned.clone());
    let list = state.look.list.clone();
    let mut screen = Clicker::new(egui::vec2(760., 860.));
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "blocks", &mut state, false);
    };
    open_sheet(&mut screen, &mut draw);
    assert!(screen.words().iter().any(|s| s == "Preview"));
    screen.click("Logo", &mut draw);
    screen.click("Ticker Symbol", &mut draw);
    screen.click("Advanced, collapsed", &mut draw);
    screen.click("Quote status", &mut draw);
    screen.click("Small chart", &mut draw);
    screen.save("sidebar-company-preview", &mut draw);
    let words = screen.words();
    assert!(
        words.iter().filter(|s| *s == pinned.shown_name()).count() >= 2,
        "{words:?}"
    );
    assert!(words.iter().filter(|s| s.contains("Delayed")).count() >= 2);
    assert!(!state.look.company.identity.logo);
    assert!(!state.look.company.identity.status);
    assert!(state.detail_month);
    assert_eq!(state.look.list, list);
    assert_eq!(state.pinned, Some(pinned));
    assert_eq!(state.preferences.title(&state.look), "Custom");
}

#[test]
fn ready_names_drive_the_chart_column_and_reset_restores_its_demand() {
    let desk = sample("comfortable");
    let mut state = state(&desk, "comfortable");
    state.editor.open(desk.list.id, editor::Sheet::Columns);
    let mut screen = Clicker::new(egui::vec2(760., 900.));
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "comfortable", &mut state, false);
    };
    open_sheet(&mut screen, &mut draw);
    screen.click("Symbol Display: Custom", &mut draw);
    assert!(screen.popup_open());
    screen.save("sidebar-identity-choices", &mut draw);
    screen.click_text("Name only", &mut draw);
    screen.frame(vec![], &mut draw);
    assert!(!state.look.list.column(Field::Trend).unwrap().visible);
    assert!(state.trend_demand().is_empty());
    assert_eq!(
        state.look.list.identity.primary(&desk.first),
        "Alder Systems"
    );
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "comfortable", &mut state, false);
    };
    screen.click("Symbol Display: Name only", &mut draw);
    screen.click_text("Everything", &mut draw);
    screen.click("Advanced, collapsed", &mut draw);
    screen.save("sidebar-row-options", &mut draw);
    screen.click("Small chart", &mut draw);
    screen.frame(vec![], &mut draw);
    assert!(!state.look.list.column(Field::Trend).unwrap().visible);
    assert!(state.trend_demand().is_empty());
    assert!(state.look.list.identity.earnings && state.look.list.identity.dividend);
    let mut draw = |ui: &mut egui::Ui| {
        desk.draw(ui, "comfortable", &mut state, false);
    };
    screen.click_text("Reset", &mut draw);
    screen.frame(vec![], &mut draw);
    assert_eq!(state.look, Look::preset(Density::Comfortable));
    assert!(!state.trend_demand().is_empty());
}

#[test]
fn section_day_bars_follow_the_filter_across_pages_and_do_not_add_quote_lines() {
    use crate::ui::accessibility::AccessNodes;
    let mut desk = sample("comfortable");
    desk.list.display.pages = watchlist::PageSettings::paged(2);
    let mut state = state(&desk, "comfortable");
    state.set_shows_detail(false);
    let mut screen = Screen::new(egui::vec2(470., 650.));
    let mut tree = AccessNodes::start(&screen.ctx);
    let mut check = |desk: &Desk, state: &mut WatchlistSidebarState, label: &str| {
        for _ in 0..3 {
            tree.absorb(screen.run(vec![], |ui| {
                desk.draw(ui, "comfortable", state, false);
            }));
        }
        assert!(tree.find(label).is_some(), "{label}");
        assert!(state.quote_demand().len() <= 2);
    };
    check(
        &desk,
        &mut state,
        "Core section, 4 symbols: 2 advancing, 2 declining",
    );
    let id = desk.list.sections().next().unwrap().id;
    desk.list.set_section_collapsed(id, true).unwrap();
    check(
        &desk,
        &mut state,
        "Core section, 4 symbols: 2 advancing, 2 declining",
    );
    state.filter.text = "Tilia".into();
    check(
        &desk,
        &mut state,
        "Core section, 1 symbol: 0 advancing, 1 declining",
    );
    let mut look = state.look.clone();
    look.list.section_count = false;
    state.apply_look(desk.list.id, look.clone());
    check(&desk, &mut state, "Core: 0 advancing, 1 declining");
    look.list.day_bar = false;
    state.apply_look(desk.list.id, look);
    check(&desk, &mut state, "Core");
}

#[test]
fn row_marks_require_the_actual_alert_position_and_announcements() {
    use crate::ui::accessibility::AccessNodes;
    let mut desk = sample("everything");
    let mut state = state(&desk, "everything");
    let mut look = state.look.clone();
    look.list.symbol_width = 300;
    state.apply_look(desk.list.id, look.clone());
    state.set_shows_detail(false);
    let next = desk.today.plus(5);
    let actions = &mut desk
        .facts
        .as_mut()
        .unwrap()
        .actions
        .data
        .as_mut()
        .unwrap()
        .value;
    Arc::make_mut(actions).dividends[0].ex_date = next;
    let mut screen = Screen::new(egui::vec2(640., 786.));
    let mut tree = AccessNodes::start(&screen.ctx);
    let marks = [
        "My position".to_owned(),
        "Alert".to_owned(),
        format!(
            "Expected earnings: {}",
            crate::ui::fundamentals::date(desk.today.plus(78))
        ),
        format!(
            "Next ex-dividend date: {}",
            crate::ui::fundamentals::date(next)
        ),
    ];
    let mut check = |desk: &Desk, state: &mut WatchlistSidebarState, shown: [bool; 4]| {
        for _ in 0..3 {
            tree.absorb(screen.run(vec![], |ui| {
                desk.draw(ui, "everything", state, false);
            }));
        }
        for (label, show) in marks.iter().zip(shown) {
            assert_eq!(tree.find(label).is_some(), show, "{label}");
        }
        let reported = format!(
            "Last earnings report: {}",
            crate::ui::fundamentals::date(desk.today)
        );
        tree.find(&reported).is_some()
    };
    assert!(!check(&desk, &mut state, [true; 4]));
    assert!(state.columns.actions && state.columns.filings);
    assert!(!state.columns.facts, "marks need no statements");
    look.list.identity.earnings = false;
    look.list.identity.dividend = false;
    state.apply_look(desk.list.id, look.clone());
    check(&desk, &mut state, [true, true, false, false]);
    assert!(!state.columns.actions && !state.columns.filings);
    look.list.identity.earnings = true;
    look.list.identity.dividend = true;
    state.apply_look(desk.list.id, look);
    desk.facts = None;
    desk.expected
        .insert(desk.first.instrument.key(), desk.today.plus(-1));
    desk.positions.clear();
    for alert in desk.alerts.values_mut().flatten() {
        alert.state = AlertState::Paused;
    }
    assert!(!check(&desk, &mut state, [false; 4]));

    // The sample announced on the 29th and filed the annual report the
    // next day. Only the announcement should have a mark on its own date.
    desk.facts = sample("everything").facts;
    desk.expected.clear();
    desk.today = "2026-01-29".parse().unwrap();
    assert!(check(&desk, &mut state, [false; 4]));
    desk.today = desk.today.plus(1);
    assert!(!check(&desk, &mut state, [false; 4]));
}
