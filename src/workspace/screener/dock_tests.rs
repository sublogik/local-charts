//! The docked screener in a whole workspace frame: who gets the keys, the pointer and the rows,
//! what a move keeps, and the pictures of it.
use super::*;
use crate::host::paper::PaperHost;
use crate::model::Tool;
use crate::service::screener::FakeScan;
use crate::ui::render_tests::{Clicker, gallery_dir};
use crate::workspace::screener::Panel;
use crate::workspace::test_support::{chart_with_drawings_on, empty_workspace};
use egui::{Key, Modifiers, Pos2, Vec2};
use local_charts_market_core::Kline;
use local_charts_market_core::lock::lock;
use local_charts_market_core::screener::{Candidate, Cap, Metrics, Row};
use std::sync::{Arc, Mutex, MutexGuard};

pub(super) fn rows(tickers: &[&str]) -> Vec<Row> {
    let day = 86_400_000;
    tickers
        .iter()
        .enumerate()
        .map(|(n, ticker)| {
            let slope = 0.05 + n as f64 * 0.013;
            let bars: Vec<_> = (1..=260)
                .map(|i| {
                    let close = 31.0 + n as f64 * 17.3 + slope * i as f64;
                    Kline {
                        open_time: i * day,
                        close_time: (i + 1) * day - 1,
                        open: close - 0.4,
                        close: close + ((i * 7 + n as i64 * 3) % 11) as f64 * 0.09 - 0.4,
                        high: close + 1.1,
                        low: close - 0.9,
                        volume: 900_000.0 + ((i * 37) % 23) as f64 * 71_000.0,
                    }
                })
                .collect();
            Row {
                stock: Candidate {
                    ticker: (*ticker).into(),
                    name: format!("{ticker} Inc."),
                    cap: Cap::AtLeast(300.0 + n as f64 * 211.0),
                },
                data: Metrics::calculate(&bars, 6).unwrap(),
                extended: Default::default(),
            }
        })
        .collect()
}

pub(super) const TICKERS: [&str; 14] = [
    "ADBE", "AMD", "AVGO", "CRWD", "DDOG", "GEV", "HOOD", "META", "MSFT", "NET", "NVDA", "PLTR",
    "TSLA", "VRT",
];

/// A chart tab as its window draws it, and whatever it asked of the app.
pub(super) struct Rig {
    pub(super) screen: Clicker,
    pub(super) tab: ChartWorkspace,
    paper: Arc<Mutex<PaperHost>>,
    asked: Vec<WorkspaceAction>,
}

impl Rig {
    pub(super) fn new(size: Vec2) -> Self {
        let mut tab = empty_workspace(1);
        chart_with_drawings_on(&mut tab, &InstrumentId::new(DataSource::Ibkr, "SPY"), &[1]);
        Self::with(tab, size)
    }

    fn with(mut tab: ChartWorkspace, size: Vec2) -> Self {
        tab.watchlist_pane.set_visible(false);
        let paper = Arc::new(Mutex::new(PaperHost::load(tab.store.clone())));
        let screen = Clicker::new(size);
        screen.context().set_pixels_per_point(1.0);
        let mut rig = Self {
            screen,
            tab,
            paper,
            asked: Vec::new(),
        };
        rig.panel().placement = Default::default();
        rig
    }

    fn panel(&mut self) -> MutexGuard<'_, Panel> {
        lock(&self.tab.screener.panel)
    }

    /// A finished scan with these rows.
    pub(super) fn scanned(&mut self, tickers: &[&str]) {
        let mut panel = self.panel();
        panel.loaded = true;
        panel.progress.rows = rows(tickers);
        panel.progress.checked = 50;
        panel.progress.total = 50;
        panel.progress.completed = true;
        panel.progress.stamp = 1_797_987_600_000;
    }

    pub(super) fn frame(&mut self, events: Vec<Event>) {
        let (tab, paper, asked) = (&mut self.tab, &self.paper, &mut self.asked);
        self.screen
            .frame(events, &mut |ui| asked.extend(tab.ui(ui, paper)));
    }

    pub(super) fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(Vec::new());
        }
    }

    pub(super) fn click(&mut self, at: Pos2) {
        let (tab, paper, asked) = (&mut self.tab, &self.paper, &mut self.asked);
        self.screen
            .click_at(at, &mut |ui| asked.extend(tab.ui(ui, paper)));
    }

    fn press(&mut self, name: &str) {
        let at = self.screen.rect_of(name).center();
        self.click(at);
    }

    pub(super) fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.frame(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.settle();
    }

    pub(super) fn text(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.settle();
    }

    pub(super) fn row(&self, ticker: &str) -> Rect {
        let dock = self.dock();
        self.screen
            .rects_of(ticker)
            .into_iter()
            .find(|text| dock.contains(text.center()))
            .unwrap_or_else(|| panic!("no row {ticker}: {:?}", self.screen.words()))
    }

    pub(super) fn dock(&self) -> Rect {
        self.tab.screener_dock.rect.expect("docked")
    }

    pub(super) fn symbol(&self) -> &str {
        &self.tab.charts[0].symbol
    }

    pub(super) fn save(&mut self, name: &str) {
        let (tab, paper) = (&mut self.tab, &self.paper);
        self.screen.save(name, &mut |ui| {
            tab.ui(ui, paper);
        });
    }
}

pub(super) fn ctrl() -> Modifiers {
    Modifiers {
        ctrl: true,
        command: true,
        ..Default::default()
    }
}

#[test]
fn the_sidebar_icon_docks_it_here_and_puts_it_away_with_its_scan_running() {
    let mut rig = Rig::new(vec2(1400.0, 800.0));
    rig.settle();
    rig.press("Stock screener");
    rig.settle();
    let (scan, job) = FakeScan::start();
    scan.report(rows(&TICKERS), 50);
    rig.panel().job = Some(job);
    rig.settle();
    rig.row("NVDA");
    rig.press("Close");
    assert!(!rig.tab.screener.docked_in(1));
    assert!(!scan.is_stopped(), "putting it away does not end a scan");
    scan.finish();
    rig.press("Stock screener");
    crate::service::work_queue::wait_until("the scan ended while it was away", || {
        rig.settle();
        rig.panel().job.is_none()
    });
    rig.row("NVDA");
    assert!(rig.panel().progress.completed);
    // Its Stop button does end one.
    let (scan, job) = FakeScan::start();
    rig.panel().job = Some(job);
    rig.settle();
    rig.press("Stop");
    assert!(scan.is_stopped());
}

#[test]
fn a_row_changes_the_active_chart_and_leaves_the_screener_as_it_was() {
    use crate::model::tab::link::{LinkColor, LinkSignal};
    let mut rig = Rig::new(vec2(1400.0, 800.0));
    let second = chart_with_drawings_on(
        &mut rig.tab,
        &InstrumentId::new(DataSource::Ibkr, "QQQ"),
        &[],
    );
    rig.tab.focus_chart(second);
    rig.tab.set_link(Some(LinkColor::Orange));
    rig.scanned(&TICKERS);
    rig.tab.toggle_screener(false);
    let (scan, job) = FakeScan::start();
    scan.report(rows(&TICKERS), 50);
    rig.panel().job = Some(job);
    rig.settle();
    rig.tab.take_link_signals();
    rig.click(rig.row("AMD").center());
    assert_eq!(rig.tab.charts[0].symbol, "SPY");
    assert_eq!(rig.tab.charts[1].symbol, "AMD");
    assert!(rig.tab.screener.docked_in(1));
    assert!(!scan.is_stopped());
    let told = rig.tab.take_link_signals();
    assert!(
        matches!(&told[..], [LinkSignal::Market(item)] if item.instrument.symbol == "AMD"),
        "tabs of the same colour follow: {told:?}"
    );
}

/// Dock, its own tab, a second chart tab: the same scan, search, sort, selection, half-made filter
/// and scroll position in each.
#[test]
fn a_move_keeps_everything_on_screen_and_the_scan() {
    let mut rig = Rig::new(vec2(1400.0, 620.0));
    let many: Vec<String> = (0..60).map(|n| format!("AA{n:02}")).collect();
    let tickers: Vec<&str> = many.iter().map(String::as_str).collect();
    rig.scanned(&tickers);
    rig.tab.toggle_screener(false);
    let (scan, job) = FakeScan::start();
    scan.report(rows(&tickers), 90);
    rig.panel().job = Some(job);
    rig.settle();
    // The first is the filter of that name.
    let heading = rig.screen.rects_of("Price")[1].center();
    rig.click(heading);
    let field = rig.screen.rects_of("Search symbol")[0].center();
    rig.click(field);
    rig.text("AA");
    // The rows in view. The chart's own title may repeat one.
    let shown = |rig: &Rig| -> std::collections::BTreeSet<String> {
        let words = rig.screen.words();
        words
            .into_iter()
            .filter(|word| many.contains(word))
            .collect()
    };
    let at = rig.dock().center() + vec2(0.0, 150.0);
    rig.frame(vec![Event::PointerMoved(at)]);
    for _ in 0..4 {
        rig.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -120.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        }]);
    }
    for _ in 0..8 {
        rig.settle();
    }
    let picked = shown(&rig).into_iter().nth(3).unwrap();
    rig.click(rig.row(&picked).center());
    rig.settle();
    let before = shown(&rig);
    let topmost = |rig: &Rig| {
        let height = |row: &String| {
            let places = rig.screen.rects_of(row).into_iter();
            // Below the headings, which leaves out the chart's title.
            places
                .map(|text| text.top() as i32)
                .filter(|y| *y > 200)
                .min()
        };
        shown(rig)
            .into_iter()
            .min_by_key(|row| height(row).unwrap_or(i32::MAX))
    };
    let top = topmost(&rig);
    assert!(before.len() > 4);
    // The highest price is first now.
    let mut below = before.iter().rev().skip_while(|row| **row != picked);
    let next = below.nth(1);
    let next = next.unwrap().clone();

    // A tab of its own, drawn in the same context as another window of the app is.
    let screener = rig.tab.screener.clone();
    screener.undock(Place::Tab);
    let mut own = |ui: &mut egui::Ui| {
        let dock = Rect::from_min_size(pos2(500.0, 44.0), vec2(520.0, 540.0));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(dock));
        let spot = Spot {
            place: Place::Tab,
            ..Spot::default()
        };
        screener.show(
            &mut ui,
            Seat {
                spot,
                ..Seat::default()
            },
        );
    };
    for _ in 0..4 {
        rig.screen.frame(Vec::new(), &mut own);
    }
    assert_eq!(topmost(&rig), top, "scrolled");
    assert!(!scan.is_stopped());

    // Docked in another chart tab.
    let mut other = empty_workspace(2);
    other.set_screener(&rig.tab.screener);
    other.watchlist_pane.set_visible(false);
    rig.tab = other;
    rig.tab.dock_screener(true);
    rig.settle();
    assert!(rig.tab.screener.docked_in(2));
    assert_eq!(shown(&rig), before);
    assert!(rig.screen.words().contains(&"AA".to_owned()), "the search");
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(rig.tab.chart_count(), 0, "no chart to browse with yet");
    rig.key(Key::Enter, Modifiers::NONE);
    assert_eq!(rig.symbol(), next, "the arrow went on from the row picked");
    assert!(!scan.is_stopped());
    scan.finish();
}

#[test]
fn a_row_of_a_blank_tab_opens_its_first_chart() {
    let mut rig = Rig::with(empty_workspace(1), vec2(1400.0, 800.0));
    rig.scanned(&TICKERS);
    rig.tab.toggle_screener(false);
    rig.settle();
    rig.click(rig.row("AMD").center());
    assert_eq!(rig.symbol(), "AMD");
    assert!(rig.tab.screener.docked_in(1));
}

#[test]
fn a_row_menu_adds_a_chart_or_asks_for_a_tab() {
    let mut rig = Rig::new(vec2(1400.0, 800.0));
    rig.scanned(&TICKERS);
    rig.tab.toggle_screener(false);
    rig.settle();
    let menu = |rig: &mut Rig, row: &str, item: &str| {
        let at = rig.row(row).center();
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        rig.frame(vec![Event::PointerMoved(at)]);
        rig.frame(vec![button(true)]);
        rig.frame(vec![button(false)]);
        rig.settle();
        let at = rig.screen.rects_of(item)[0].center();
        rig.click(at);
    };
    menu(&mut rig, "AMD", "Add to this layout");
    assert_eq!(rig.tab.chart_count(), 2);
    assert_eq!(rig.symbol(), "SPY");
    rig.asked.clear();
    menu(&mut rig, "NVDA", "Open in new chart tab");
    assert!(
        matches!(&rig.asked[..], [WorkspaceAction::OpenWatchlistInNewTab(item)]
            if item.instrument.symbol == "NVDA"),
        "{:?}",
        rig.asked
    );
    assert_eq!(rig.tab.chart_count(), 2);
}

#[test]
fn keys_go_to_the_side_pressed_last_and_never_to_both() {
    let mut rig = Rig::new(vec2(1500.0, 850.0));
    rig.scanned(&TICKERS);
    rig.tab.toggle_screener(false);
    rig.settle();
    let chart = rig.tab.charts[0].id;
    let plot = pos2(300.0, 400.0);

    // Nothing pressed yet: the chart has them, and a letter starts a symbol search there.
    rig.text("A");
    assert!(rig.tab.symbol_picker.is_open());
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.tab.symbol_picker.is_open());

    // A press on a row gives them to the screener: arrows walk the rows and open them, letters
    // do nothing, and Delete leaves the chart's selected drawing alone.
    rig.click(rig.row("AMD").center());
    rig.key(Key::ArrowDown, Modifiers::NONE);
    let after = rig.symbol().to_owned();
    assert_ne!(after, "AMD", "the arrow opened the next row");
    // Loaded: the drawings are drawn, and take keys, only over candles.
    let candle = crate::workspace::test_support::candle;
    rig.tab.charts[0].candles = (0..60).map(|i| candle(i * 60_000, 50.0)).collect();
    rig.tab.charts[0].loading = false;
    *rig.tab.charts[0].drawings.shown_mut() =
        vec![crate::workspace::test_support::rectangle(1, 100)];
    rig.tab.tools.select(chart, vec![1]);
    rig.key(Key::Delete, Modifiers::NONE);
    assert_eq!(rig.tab.charts[0].drawings.iter().count(), 1);
    rig.text("M");
    assert!(!rig.tab.symbol_picker.is_open());
    assert_eq!(rig.symbol(), after);

    // Typing in its search field stays there.
    let field = rig.screen.rects_of("Search symbol")[0].center();
    rig.click(field);
    rig.text("NV");
    assert!(!rig.tab.symbol_picker.is_open());
    assert!(rig.screen.words().contains(&"NVDA".to_owned()));
    assert!(!rig.screen.words().contains(&"TSLA".to_owned()));

    // A press on the chart takes them back: the same keys act there, and the rows stay put.
    rig.click(plot);
    rig.tab.tools.select(chart, vec![1]);
    rig.key(Key::Delete, Modifiers::NONE);
    assert_eq!(rig.tab.charts[0].drawings.iter().count(), 0);
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(rig.symbol(), after);
    rig.text("T");
    assert!(rig.tab.symbol_picker.is_open());
    // The picker names markets of its own, TSLA among them.
    assert!(
        rig.screen.words().contains(&"NV".to_owned()),
        "the search in the screener is still NV"
    );
}

/// The window opens at the top right, on top of the dock.
#[test]
fn a_window_over_the_dock_has_its_own_presses_and_typing() {
    for fit in [Fit::Beside, Fit::Over] {
        let mut rig = Rig::new(vec2(1500.0, 850.0));
        rig.scanned(&TICKERS);
        rig.tab.screener.set_fit(fit);
        rig.tab.toggle_screener(false);
        rig.settle();
        let chart = rig.tab.charts[0].id;
        rig.tab.open_drawing_properties(chart, 1);
        rig.settle();
        rig.settle();
        // The window's tab. The text tool in the rail has the same name, but only as a picture.
        rig.click(rig.screen.rects_of("Text")[0].center());
        let field = rig.screen.rects_of("Add text to this drawing")[0];
        assert!(rig.dock().contains(field.center()));
        rig.click(field.center());
        rig.text("hello");
        let words = rig.screen.words();
        assert!(words.contains(&"hello".to_owned()), "{fit:?}: {words:?}");
        // With no field focused the arrows are not the rows' either.
        rig.click(rig.screen.rects_of("Text")[0].center());
        let before = rig.symbol().to_owned();
        rig.key(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(rig.symbol(), before, "{fit:?}");
        // The dock is part of the page: a press on it leaves the window on top.
        rig.click(rig.screen.rects_of("Results  14")[0].center());
        rig.settle();
        rig.click(field.center());
        rig.text("!");
        let words = rig.screen.words();
        assert!(words.contains(&"hello!".to_owned()), "{fit:?}: {words:?}");
    }
}

/// Whatever hid the charts gives way to the one a row was opened on.
#[test]
fn a_row_never_opens_on_a_chart_that_cannot_be_seen() {
    let open = |fit, width: f32, window: f32| {
        let mut rig = Rig::new(vec2(window, 850.0));
        rig.scanned(&TICKERS);
        rig.tab.screener.set_fit(fit);
        rig.tab.screener.set_width(width);
        rig.tab.dock_screener(true);
        rig.settle();
        rig
    };
    // Maximized.
    let mut rig = open(Fit::Beside, 520.0, 1500.0);
    let beside = rig.dock();
    rig.key(Key::M, Modifiers::SHIFT);
    assert!(rig.dock().width() > 1000.0);
    rig.click(rig.row("AMD").center());
    rig.settle();
    assert_eq!(rig.symbol(), "AMD");
    assert_eq!(rig.dock(), beside);
    // Over all of them at its own width, which comes back with the next session.
    let mut rig = open(Fit::Over, 3000.0, 1500.0);
    let covered = rig.dock();
    rig.click(rig.row("AMD").center());
    rig.settle();
    assert_eq!(rig.symbol(), "AMD");
    assert!((rig.dock().left() - covered.left() - place::CHART_MIN).abs() < 1.0);
    assert_eq!(rig.tab.screener.placement().width, 3000.0);
    // No room for both.
    let mut rig = open(Fit::Beside, 520.0, 520.0);
    rig.click(rig.row("AMD").center());
    rig.settle();
    assert_eq!(rig.symbol(), "AMD");
    assert!(!rig.tab.screener.docked_in(1));
    assert_eq!(rig.panel().progress.rows.len(), TICKERS.len());
}

#[test]
fn chords_belong_to_the_owner_and_symbol_search_works_from_either() {
    let mut rig = Rig::new(vec2(1500.0, 850.0));
    rig.scanned(&TICKERS);
    rig.tab.dock_screener(true);
    rig.settle();
    // Save names the screen, not the layout.
    rig.key(Key::S, ctrl());
    assert!(rig.tab.screener.prompting());
    assert!(!rig.tab.layout.is_prompting());
    rig.key(Key::Escape, Modifiers::NONE);
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.tab.screener.prompting());
    assert!(rig.tab.screener.docked_in(1), "Esc never closes it");
    // Undo is the screen's.
    let edits = rig.tab.charts[0].symbol.clone();
    rig.key(Key::Z, ctrl());
    assert_eq!(rig.symbol(), edits);
    rig.key(Key::K, ctrl());
    assert!(
        rig.tab.symbol_picker.is_open(),
        "Ctrl+K searches the chart's symbol"
    );
}

#[test]
fn escape_puts_one_thing_away_at_a_time_and_then_gives_the_keys_back() {
    let mut rig = Rig::new(vec2(1500.0, 850.0));
    rig.scanned(&TICKERS);
    rig.tab.dock_screener(true);
    rig.settle();
    rig.tab.arm_tool(Tool::TrendLine);
    // Covering the charts, then back.
    let beside = rig.dock();
    rig.key(Key::M, Modifiers::SHIFT);
    assert!(rig.dock().width() > beside.width() + 100.0);
    rig.key(Key::Escape, Modifiers::NONE);
    assert_eq!(rig.dock(), beside);
    // The filters, which cover the rows of a narrow dock.
    rig.press("Filters");
    assert!(rig.screen.words().contains(&"KK_1M".to_owned()));
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.screen.words().contains(&"KK_1M".to_owned()));
    assert!(rig.tab.screener_has_keys());
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.tab.screener_has_keys());
    assert!(rig.tab.screener.docked_in(1));
    assert!(
        rig.tab.tools.active_tool() == Tool::TrendLine,
        "none of them reached the chart"
    );
    rig.key(Key::Escape, Modifiers::NONE);
    assert_ne!(rig.tab.tools.active_tool(), Tool::TrendLine);
}

#[test]
fn over_the_charts_it_takes_the_pointer_and_the_wheel() {
    let mut rig = Rig::new(vec2(1500.0, 850.0));
    rig.scanned(&TICKERS);
    let bars = crate::workspace::test_support::candle;
    rig.tab.charts[0].candles = (0..400)
        .map(|i| bars(i * 60_000, 50.0 + i as f64))
        .collect();
    rig.tab.charts[0].loading = false;
    rig.tab.screener.set_fit(Fit::Over);
    rig.settle();
    let view = |rig: &Rig| format!("{:?}", rig.tab.charts[0].chart.horizontal());
    let wheel = |rig: &mut Rig, at| {
        rig.frame(vec![Event::PointerMoved(at)]);
        rig.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 60.0),
            modifiers: Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        }]);
        rig.settle();
        rig.settle();
    };
    let at = pos2(1200.0, 500.0);
    let before = view(&rig);
    wheel(&mut rig, at);
    let bare = view(&rig);
    assert_ne!(before, bare, "the chart zooms where nothing lies over it");
    rig.tab.toggle_screener(false);
    rig.settle();
    assert!(rig.dock().contains(at));
    let before = view(&rig);
    wheel(&mut rig, at);
    assert_eq!(before, view(&rig));
    let from = at;
    rig.frame(vec![Event::PointerButton {
        pos: from,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    rig.frame(vec![Event::PointerMoved(from - vec2(80.0, 0.0))]);
    rig.frame(vec![Event::PointerButton {
        pos: from - vec2(80.0, 0.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    rig.settle();
    assert_eq!(before, view(&rig), "a drag over it does not pan the chart");
}

#[test]
fn its_edge_resizes_it_in_both_modes_and_the_width_is_kept() {
    let mut rig = Rig::new(vec2(1600.0, 850.0));
    rig.tab.toggle_screener(false);
    for fit in [Fit::Beside, Fit::Over] {
        rig.tab.screener.set_fit(fit);
        rig.tab.screener.set_width(place::DEFAULT);
        rig.settle();
        let rect = rig.dock();
        assert_eq!(rect.width(), place::DEFAULT);
        let grab = pos2(rect.left() + 2.0, 420.0);
        let to = grab - vec2(150.0, 0.0);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        rig.frame(vec![Event::PointerMoved(grab)]);
        rig.frame(vec![button(grab, true)]);
        rig.frame(vec![Event::PointerMoved(grab - vec2(60.0, 0.0))]);
        rig.frame(vec![Event::PointerMoved(to)]);
        rig.frame(Vec::new());
        assert!((rig.dock().left() - to.x).abs() < 3.0, "{fit:?}");
        assert_eq!(rig.tab.screener.placement().width, place::DEFAULT);
        rig.frame(vec![button(to, false)]);
        rig.settle();
        let width = rig.tab.screener.placement().width;
        assert!((width - 668.0).abs() < 5.0, "{fit:?}: {width}");
        let saved: place::Placement = lock(&rig.tab.store).setting(place::KEY).unwrap();
        assert_eq!(saved.width, width);
        let edge = pos2(rig.dock().left() + 2.0, 420.0);
        for _ in 0..2 {
            rig.frame(vec![Event::PointerMoved(edge), button(edge, true)]);
            rig.frame(vec![button(edge, false)]);
        }
        rig.settle();
        assert_eq!(rig.tab.screener.placement().width, place::DEFAULT);
    }
}

#[test]
fn the_focused_edge_is_moved_with_the_arrows_and_the_rows_stay() {
    let mut rig = Rig::new(vec2(1600.0, 850.0));
    rig.scanned(&TICKERS);
    rig.tab.dock_screener(true);
    rig.settle();
    let edge = rig.screen.rect_of("Resize the screener");
    assert!(edge.width() >= 8.0);
    rig.screen
        .context()
        .memory_mut(|memory| memory.request_focus(super::edge_id()));
    rig.settle();
    for (key, width) in [
        (Key::ArrowLeft, place::DEFAULT + EDGE_STEP),
        (Key::ArrowRight, place::DEFAULT),
        (Key::ArrowRight, place::DEFAULT - EDGE_STEP),
    ] {
        rig.key(key, Modifiers::NONE);
        assert_eq!(rig.dock().width(), width);
    }
    assert_eq!(rig.symbol(), "SPY");
}

/// A copy of the window without its side panels leaves this one out like the others.
#[test]
fn beside_the_charts_it_is_one_of_the_side_panels() {
    let mut rig = Rig::new(vec2(1600.0, 850.0));
    rig.settle();
    let without = rig.tab.snapshot.sidebar.map(|side| side.left());
    rig.tab.toggle_screener(false);
    rig.settle();
    let side = rig.tab.snapshot.sidebar.unwrap();
    assert_eq!(side.left(), rig.dock().left());
    rig.tab.screener.set_fit(Fit::Over);
    rig.settle();
    let over = rig.tab.snapshot.sidebar.map(|side| side.left());
    assert_eq!(over, without);
}

#[test]
fn a_window_too_narrow_covers_the_charts_and_keeps_the_choice() {
    let mut rig = Rig::new(vec2(1500.0, 800.0));
    rig.tab.toggle_screener(false);
    rig.settle();
    let plot = |rig: &Rig| rig.tab.lay_out_screener(Rect::EVERYTHING).unwrap().1.fit;
    assert_eq!(plot(&rig), Fit::Beside);
    let (_, laid) = rig
        .tab
        .lay_out_screener(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 500.0)))
        .unwrap();
    assert_eq!(laid.fit, Fit::Over);
    assert!(!laid.beside_fits);
    assert_eq!(rig.tab.screener.placement().fit, Fit::Beside);
}

/// Pictures of the docked screener in a whole tab.
#[test]
fn screener_dock_gallery() {
    use crate::ui::theme::{self, AppTheme};
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    for light in [false, true] {
        let look = if light { "light" } else { "dark" };
        let theme = if light {
            AppTheme::Light
        } else {
            AppTheme::Dark
        };
        let open = |blank: bool, fit, width: f32, size: Vec2| {
            theme::install(&egui::Context::default(), theme);
            let mut rig = if blank {
                Rig::with(empty_workspace(1), size)
            } else {
                Rig::new(size)
            };
            egui_extras::install_image_loaders(&rig.screen.context());
            if !blank {
                let candle = crate::workspace::test_support::candle;
                let day = 86_400_000;
                rig.tab.charts[0].candles = (0..420)
                    .map(|i| {
                        let t = i as f64;
                        let close = 480.0 + (t / 13.0).sin() * 14.0 + t * 0.21;
                        Kline {
                            close_time: (i + 20_000 - 420) * day + day - 1,
                            open: close - (t * 1.7).sin() * 4.0,
                            high: close + 5.0,
                            low: close - 5.0,
                            ..candle((i + 20_000 - 420) * day, close)
                        }
                    })
                    .collect();
                rig.tab.charts[0].loading = false;
            }
            rig.scanned(&TICKERS);
            rig.tab.screener.set_fit(fit);
            rig.tab.screener.set_width(width);
            rig.tab.toggle_screener(false);
            for _ in 0..4 {
                rig.settle();
            }
            rig
        };
        let full = vec2(1540.0, 860.0);
        for (name, blank, fit, width, size) in [
            ("beside", false, Fit::Beside, 520.0, full),
            ("over", false, Fit::Over, 700.0, full),
            ("wide", false, Fit::Beside, 1050.0, full),
            ("least", false, Fit::Beside, 360.0, vec2(960.0, 620.0)),
            ("blank", true, Fit::Beside, 520.0, full),
            ("crowded", false, Fit::Beside, 520.0, vec2(700.0, 620.0)),
            ("zoomed", false, Fit::Beside, 360.0, vec2(960.0, 620.0)),
            ("long", false, Fit::Beside, 520.0, vec2(960.0, 620.0)),
            ("long-least", false, Fit::Beside, 360.0, vec2(960.0, 620.0)),
            ("nord", false, Fit::Beside, 520.0, full),
        ] {
            use crate::i18n::Locale;
            let language = if name.starts_with("long") {
                Locale::PSEUDO
            } else {
                Locale::ENGLISH
            };
            crate::i18n::with_locale(language, || {
                // The case before may have worn colours of its own.
                drop(theme::RestoreDefaultTheme);
                let mut rig = open(blank, fit, width, size);
                if name == "zoomed" {
                    rig.screen.context().set_pixels_per_point(1.5);
                    rig.settle();
                }
                if name == "nord" {
                    use crate::model::app_theme::AppBuiltIn::{Nord, SolarizedLight};
                    let ctx = rig.screen.context();
                    theme::wear(Some(&ctx), &Nord.palette(), &SolarizedLight.palette());
                    rig.settle();
                }
                rig.save(&format!("screener-dock-{name}-{look}"));
                if name == "beside" {
                    rig.press("More");
                    rig.save(&format!("screener-dock-more-{look}"));
                    rig.key(Key::Escape, Modifiers::NONE);
                    rig.press("Filters");
                    rig.save(&format!("screener-dock-filters-{look}"));
                }
                if name == "crowded" {
                    rig.press("More");
                    rig.save(&format!("screener-dock-crowded-more-{look}"));
                }
                if name == "wide" {
                    rig.click(rig.row("AVGO").center());
                    rig.key(Key::M, Modifiers::SHIFT);
                    rig.save(&format!("screener-dock-maximized-{look}"));
                }
                if name == "over" {
                    let at = rig.row("AVGO").center();
                    let button = |pressed| Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    };
                    rig.frame(vec![Event::PointerMoved(at)]);
                    rig.frame(vec![button(true)]);
                    rig.frame(vec![button(false)]);
                    rig.settle();
                    rig.save(&format!("screener-dock-row-menu-{look}"));
                }
            });
        }
    }
}

#[test]
fn asleep_it_keeps_the_rows_in_view_in_their_order_and_no_others() {
    let mut rig = Rig::new(vec2(1400.0, 700.0));
    let names: Vec<String> = (0..400).map(|n| format!("T{n:03}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    rig.tab.dock_screener(false);
    rig.scanned(&names);
    rig.settle();
    let kept = rig.tab.screener.give_up_results();
    assert!((3..60).contains(&kept.rows.len()), "{}", kept.rows.len());
    let shown: Vec<&str> = kept.rows.iter().map(|row| row[0].as_str()).collect();
    let mut tops: Vec<f32> = shown.iter().map(|name| rig.row(name).top()).collect();
    assert!(tops.is_sorted(), "{shown:?}");
    tops.dedup();
    assert_eq!(tops.len(), shown.len());
}
