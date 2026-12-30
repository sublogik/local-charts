//! The gestures on what an indicator draws, from the real pointer over a layout of charts to the
//! settings and menus they open, and pictures of both.

use super::*;
use crate::i18n::{Locale, with_locale};
use crate::model::chart::context::Target;
use crate::model::pine::command::NewScript;
use crate::ui::chart::scope::strip::Reach;
use crate::ui::render_tests::{Screen, gallery_dir, nearest_on_line, painted_lines};
use crate::ui::theme;
use crate::ui::workspace::studies::ProfilePage;
use eframe::egui::{Color32, Event, FullOutput, PointerButton, pos2, vec2};
use local_charts_market_core::Kline;
use local_charts_pine::compiler::program::InputValue;

const AVERAGE: &str = "//@version=6\nindicator(\"Moving average\", overlay = true)\nlength = input.int(20, \"Length\")\nplot(ta.sma(close, length) + 1.5, \"MA\", color = color.orange, linewidth = 2)\n";
const MOMENTUM: &str = "//@version=6\nindicator(\"Momentum\")\nlength = input.int(10, \"Length\")\nplot(close - close[length], \"Momentum\", color = color.teal)\n";
const LONG: &str = "//@version=6\nindicator(\"Adaptive session-weighted moving average with volatility bands\", overlay = true)\nlength = input.int(20, \"Length\")\nplot(ta.sma(close, length) + 1.5, \"MA\", color = color.orange, linewidth = 2)\n";
/// `color.orange` and `color.teal`.
const ORANGE: Color32 = Color32::from_rgb(0xFF, 0x98, 0x00);
const TEAL: Color32 = Color32::from_rgb(0x00, 0x89, 0x7B);

/// A tab of charts drawn as the app draws it, with the pointer's presses noted as it notes them.
struct Stage {
    workspace: ChartWorkspace,
    host: PaperHost,
    screen: Screen,
    /// The scripts put on, with their charts.
    scripts: Vec<(u64, u64)>,
}

impl Stage {
    fn empty(size: Vec2) -> Self {
        let store: SharedStore = Arc::new(Mutex::new(
            crate::store::Store::open_in_memory().expect("in-memory store"),
        ));
        let book = WatchlistQuoteBook::default();
        let workspace = ChartWorkspace::empty(
            1,
            Timeframe::DAY_1,
            Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
            book.clone(),
            WatchlistQuoteCoordinator::new(book, Arc::new(|| {})),
            store.clone(),
        );
        Self {
            workspace,
            host: PaperHost::load(store),
            screen: Screen::new(size),
            scripts: Vec::new(),
        }
    }

    fn chart(&mut self, id: u64, timeframe: Timeframe, step: i64, visible: usize) {
        let mut chart = Chart::blank(id, "DEMO", DataSource::Ibkr);
        chart.own_timeframe = Some(timeframe);
        chart
            .chart
            .set_market(chart.source, &chart.symbol, timeframe);
        chart.chart.set_visible_candles(visible);
        let mut last = 110.;
        chart.candles = (0..160)
            .map(|i| {
                let n = (i + id as i64 * 19) as f64;
                let open = last;
                last += 0.05 + 0.65 * (n * 0.31).sin() + 0.18 * (n * 1.7).cos();
                Kline {
                    open_time: 1_750_000_000_000 + i * step,
                    close_time: 1_750_000_000_000 + (i + 1) * step - 1,
                    open,
                    close: last,
                    high: open.max(last) + 0.23,
                    low: open.min(last) - 0.18,
                    volume: 3_000. + 8_500. * (n * 7.2).cos().abs(),
                }
            })
            .collect();
        self.workspace.charts.push(chart);
    }

    fn script(&mut self, chart: u64, id: &str, name: &str, source: &str) -> u64 {
        self.script_of_length(chart, id, name, source, None)
    }

    fn script_of_length(
        &mut self,
        chart: u64,
        id: &str,
        name: &str,
        source: &str,
        length: Option<i64>,
    ) -> u64 {
        let mut script = NewScript::new(Some(id.to_owned()), name, source);
        if let Some(length) = length {
            script.inputs = [("length".to_owned(), InputValue::Int(length))].into();
        }
        let instance = self.workspace.insert_script(chart, script).unwrap();
        self.scripts.push((chart, instance));
        instance
    }

    /// Three charts of one market. The first has every kind of indicator, the last has no EMA and
    /// no script.
    fn three(size: Vec2) -> Self {
        let mut stage = Self::empty(size);
        for (id, timeframe, step) in [
            (1, Timeframe::MINUTE_1, 60_000),
            (2, Timeframe::MINUTE_15, 900_000),
            (3, Timeframe::DAY_1, 86_400_000),
        ] {
            stage.chart(id, timeframe, step, 74);
            let chart = stage.workspace.charts.last_mut().unwrap();
            chart.indicators.show_volume = true;
            chart.indicators.show_ema = id != 3;
            chart.indicators.visible_volume_profile = id != 2;
            if id != 3 {
                stage.script(id, "moving average", "Moving average", AVERAGE);
                stage.script(id, "momentum", "Momentum", MOMENTUM);
            }
        }
        stage.workspace.focused = Some(1);
        stage.workspace.columns = vec![
            ChartColumn::new(11, vec![1]),
            ChartColumn::new(12, vec![2, 3]),
        ];
        stage.settle();
        stage
    }

    /// Eight charts in two rows: the script with a long name is on six, one of them with
    /// two copies set up otherwise, on another in an older version, and not on the last.
    fn eight(size: Vec2) -> Self {
        Self::eight_with(size, false)
    }

    /// The same, or with one copy of the script on `every` chart.
    fn eight_with(size: Vec2, every: bool) -> Self {
        let mut stage = Self::empty(size);
        let name = "Adaptive session-weighted moving average with volatility bands";
        for id in 1..=8 {
            let (timeframe, step) = match id % 3 {
                0 => (Timeframe::DAY_1, 86_400_000),
                1 => (Timeframe::MINUTE_1, 60_000),
                _ => (Timeframe::MINUTE_15, 900_000),
            };
            stage.chart(id, timeframe, step, 40);
            match id {
                _ if every => {
                    stage.script(id, "adaptive", name, LONG);
                }
                8 => {}
                7 => {
                    stage.script(id, "adaptive", name, &LONG.replace("+ 1.5", "+ 1.4"));
                }
                6 => {
                    for length in [9, 21] {
                        stage.script_of_length(id, "adaptive", name, LONG, Some(length));
                    }
                }
                _ => {
                    stage.script(id, "adaptive", name, LONG);
                }
            }
        }
        stage.workspace.focused = Some(1);
        stage.workspace.columns = (0..4)
            .map(|column| ChartColumn::new(11 + column, vec![column + 1, column + 5]))
            .collect();
        stage.settle();
        stage
    }

    fn settle(&mut self) {
        crate::service::work_queue::wait_until("the scripts did not run", || {
            self.frame(vec![]);
            self.scripts.iter().all(|(chart, id)| {
                let mut charts = self.workspace.charts.iter();
                let chart = charts.find(|c| c.id == *chart).unwrap();
                chart.chart.pine_status(*id).is_some()
            })
        });
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        let Self {
            workspace,
            host,
            screen,
            ..
        } = self;
        screen.run(events, |ui| {
            let window = ui.max_rect();
            let ctx = ui.ctx().clone();
            workspace.note_press(&ctx);
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(theme::background()))
                .show(ui, |ui| {
                    workspace.show_script_dock(ui);
                    workspace.show_profile_dock(ui);
                    workspace.render_grid(ui, host, window);
                });
            workspace.show_script_popover(&ctx);
            let _ = workspace.show_context_ui(&ctx, host);
            crate::ui::kit::focus::note_typing(&ctx, workspace.typing_id());
            workspace.note_over_charts(&ctx);
        })
    }

    fn idle(&mut self, frames: usize) -> FullOutput {
        for _ in 0..frames {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }

    /// The middle of a stretch of a line of `colour`, the one nearest `near`.
    fn on_line(&mut self, colour: Color32, near: Pos2) -> Pos2 {
        nearest_on_line(&painted_lines(&self.frame(vec![])), colour, near)
    }

    /// Clicks `times` in a row, from rest, and lets what opens settle.
    fn press(&mut self, at: Pos2, button: PointerButton, times: usize) {
        self.frame(vec![Event::PointerMoved(at)]);
        for _ in 0..times {
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
        }
        self.idle(8);
    }

    fn escape(&mut self) {
        self.key(egui::Key::Escape);
    }

    fn key(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: Default::default(),
            }]);
        }
        self.idle(8);
    }

    fn words(&mut self) -> Vec<String> {
        Screen::words(&self.frame(vec![]))
    }

    /// The middle of the text reading `word`.
    fn word_at(&mut self, word: &str) -> Pos2 {
        let output = self.frame(vec![]);
        let words = Screen::words(&output);
        let rect = Screen::rect_of(&output, word);
        rect.unwrap_or_else(|| panic!("no {word:?} in {words:?}"))
            .center()
    }

    fn says(&mut self, text: &str) -> bool {
        self.words().iter().any(|word| word == text)
    }
}

const WIDE: Vec2 = vec2(1180., 700.);

/// A press that shuts nothing is the chart's: with edits in one indicator's settings a double
/// click on another gets as far as asking about them.
#[test]
fn a_double_click_on_another_indicator_asks_about_the_edits_in_the_settings_open_now() {
    let mut stage = Stage::three(WIDE);
    let ema = stage.on_line(theme::EMA, pos2(390., 300.));
    stage.press(ema, PointerButton::Primary, 2);
    let editor = stage.workspace.context.profile_editor.as_mut();
    editor.expect("the EMA's settings").draft.ema_period = 9;
    // Far from the window the first ones opened in.
    let average = stage.on_line(ORANGE, pos2(90., 300.));
    stage.press(average, PointerButton::Primary, 2);
    assert!(stage.says("Discard changes?"), "{:?}", stage.words());
    // Esc answers the question alone: the settings under it stay, edits and all.
    stage.escape();
    assert!(!stage.says("Discard changes?"));
    let editor = stage.workspace.context.profile_editor.as_ref();
    assert_eq!(editor.expect("still there").draft.ema_period, 9);
    assert!(stage.workspace.script_popover.is_none());
}

#[test]
fn a_press_on_the_chart_never_drops_the_edits_of_a_scripts_settings() {
    let mut stage = Stage::three(WIDE);
    let average = stage.on_line(ORANGE, pos2(390., 300.));
    stage.press(average, PointerButton::Primary, 2);
    let popover = stage.workspace.script_popover.as_mut();
    popover
        .expect("the script's settings")
        .edit_for_test("length", InputValue::Int(50));
    // On the same line, well away from where the first double click was.
    let elsewhere = stage.on_line(ORANGE, pos2(90., 300.));
    stage.press(elsewhere, PointerButton::Primary, 2);
    let popover = stage.workspace.script_popover.as_ref().expect("still open");
    assert!(popover.edits().0.is_some(), "with the edit");
    // Another indicator's settings ask before they take its place.
    let ema = stage.on_line(theme::EMA, pos2(90., 300.));
    stage.press(ema, PointerButton::Primary, 2);
    assert!(stage.says("Discard changes?"), "{:?}", stage.words());
    stage.escape();
    assert!(!stage.says("Discard changes?"));
    let popover = stage.workspace.script_popover.as_ref().expect("still open");
    assert!(popover.edits().0.is_some(), "with the edit");
    assert!(stage.workspace.context.profile_editor.is_none());
}

/// A script's settings with an edit in them, and a line of the script well away from them.
fn edited_script_settings() -> (Stage, Pos2) {
    let mut stage = Stage::three(WIDE);
    let average = stage.on_line(ORANGE, pos2(390., 300.));
    stage.press(average, PointerButton::Primary, 2);
    let popover = stage.workspace.script_popover.as_mut();
    popover
        .expect("the script's settings")
        .edit_for_test("length", InputValue::Int(50));
    let elsewhere = stage.on_line(ORANGE, pos2(90., 300.));
    (stage, elsewhere)
}

fn length_on_the_chart(stage: &Stage) -> Option<InputValue> {
    let (chart, id) = stage.scripts[0];
    let mut charts = stage.workspace.charts.iter();
    let chart = charts.find(|c| c.id == chart).unwrap();
    let mut scripts = chart.chart.pine_instances().iter();
    let script = scripts.find(|script| script.id == id).unwrap();
    script.input_values().get("length").cloned()
}

fn keeps_its_edit(stage: &Stage) -> bool {
    let popover = stage.workspace.script_popover.as_ref();
    popover.is_some_and(|popover| popover.edits().0.is_some())
}

#[test]
fn a_menu_over_edited_script_settings_has_its_keys_to_itself() {
    let (mut stage, at) = edited_script_settings();
    stage.press(at, PointerButton::Secondary, 1);
    assert!(stage.workspace.context.menu.is_some());
    stage.escape();
    assert!(stage.workspace.context.menu.is_none(), "Esc shuts the menu");
    assert!(keeps_its_edit(&stage), "and nothing else");
    // Return on a menu with no row chosen is not for the Apply button under it.
    stage.press(at, PointerButton::Secondary, 1);
    let before = length_on_the_chart(&stage);
    stage.key(egui::Key::Enter);
    assert_eq!(length_on_the_chart(&stage), before);
    assert!(keeps_its_edit(&stage));
    stage.escape();
    // With nothing over them the settings have their keys again.
    stage.escape();
    assert!(stage.workspace.script_popover.is_none());
}

#[test]
fn a_dialog_over_edited_script_settings_has_its_keys_to_itself() {
    let (mut stage, _) = edited_script_settings();
    let key = IndicatorKey::Script(stage.scripts[0].1);
    let before = length_on_the_chart(&stage);
    stage.workspace.start_adding_to_charts(1, key);
    stage.idle(4);
    // A press on the dialog itself takes the focus off its button, which leaves Return to nobody.
    let ctx = stage.screen.ctx.clone();
    if let Some(focused) = ctx.memory(|memory| memory.focused()) {
        ctx.memory_mut(|memory| memory.surrender_focus(focused));
    }
    stage.key(egui::Key::Enter);
    assert_eq!(length_on_the_chart(&stage), before, "nothing is applied");
    assert!(keeps_its_edit(&stage));
    assert!(stage.workspace.context.add_to_charts.is_some());
    stage.escape();
    assert!(stage.workspace.context.add_to_charts.is_none());
    assert!(keeps_its_edit(&stage), "Esc answers the dialog alone");
    stage.key(egui::Key::Enter);
    assert_eq!(length_on_the_chart(&stage), Some(InputValue::Int(50)));
}

/// What the first chart is given to draw, its settings being edited or not.
fn drawn_on_first(stage: &Stage) -> IndicatorConfig {
    let stored = stage.workspace.charts[0].indicators.clone();
    let previewed = stage.workspace.context.previewed(1, &stored);
    previewed.unwrap_or(stored)
}

#[test]
fn a_built_in_removed_or_undone_while_its_settings_are_open_is_gone() {
    let mut stage = Stage::three(WIDE);
    for (docked, edited) in [(true, false), (true, true), (false, true)] {
        let open = |stage: &mut Stage, kind| {
            let workspace = &mut stage.workspace;
            workspace.open_native_settings(1, kind, None);
            workspace.select_indicator(1, IndicatorKey::BuiltIn(kind));
            let editor = workspace.context.profile_editor.as_mut();
            let editor = editor.expect("settings");
            editor.panel.docked = docked;
            if edited {
                editor.draft.ema_period = 9;
                editor.draft.bands.period = 33;
            }
            stage.idle(2);
            assert!(stage.workspace.context.profile_editor.is_some());
        };
        open(&mut stage, BuiltIn::Ema);
        let remove = Action::Remove(BuiltIn::Ema);
        stage.workspace.apply_indicator_action(1, &remove);
        stage.idle(1);
        assert!(stage.workspace.context.profile_editor.is_none());
        assert!(!drawn_on_first(&stage).show_ema);
        let ctx = stage.screen.ctx.clone();
        stage.workspace.undo(&ctx);

        let add = Action::Add(BuiltIn::Bollinger);
        stage.workspace.apply_indicator_action(1, &add);
        open(&mut stage, BuiltIn::Bollinger);
        stage.workspace.undo(&ctx);
        stage.idle(1);
        assert!(stage.workspace.context.profile_editor.is_none());
        assert!(!drawn_on_first(&stage).show_bollinger);
    }
    // One that is not on the chart yet is shown there as Apply would put it, and stays open. Put
    // on some other way and taken off again, it is gone as well.
    let kind = BuiltIn::Bollinger;
    stage.workspace.open_native_settings(1, kind, None);
    stage.idle(2);
    assert!(drawn_on_first(&stage).show_bollinger);
    for action in [Action::Add(kind), Action::Remove(kind)] {
        assert!(stage.workspace.context.profile_editor.is_some());
        stage.workspace.apply_indicator_action(1, &action);
        stage.idle(1);
    }
    assert!(stage.workspace.context.profile_editor.is_none());
}

#[test]
fn open_built_in_settings_follow_a_change_made_elsewhere() {
    let mut stage = Stage::three(WIDE);
    stage.workspace.open_native_settings(1, BuiltIn::Ema, None);
    let editor = stage.workspace.context.profile_editor.as_mut().unwrap();
    editor.panel.docked = true;
    editor.strip.set_reach(Reach::All);
    editor.strip.only_changes = false;
    stage.idle(2);
    let period = Action::EmaPeriod(50);
    stage.workspace.apply_indicator_action(1, &period);
    stage.idle(1);
    assert_eq!(drawn_on_first(&stage).ema_period, 50);
    let editor = stage.workspace.context.profile_editor.as_ref().unwrap();
    assert_eq!(editor.draft.ema_period, 50, "the window shows it");
    assert!(!editor.edited());
    stage.workspace.finish_profile_settings(true);
    for chart in &stage.workspace.charts[..2] {
        assert_eq!(chart.indicators.ema_period, 50);
    }

    // What was edited here stays edited; the rest follows.
    for chart in &mut stage.workspace.charts {
        chart.indicators.show_bollinger = true;
    }
    stage
        .workspace
        .open_native_settings(1, BuiltIn::Bollinger, None);
    let editor = stage.workspace.context.profile_editor.as_mut().unwrap();
    editor.strip.set_reach(Reach::This);
    editor.draft.bands.period = 33;
    stage.workspace.charts[0].indicators.bands.multiplier = 350;
    stage.idle(1);
    let editor = stage.workspace.context.profile_editor.as_ref().unwrap();
    assert_eq!(editor.draft.bands.period, 33);
    assert_eq!(editor.draft.bands.multiplier, 350);
    assert!(editor.edited());
    // Changed elsewhere and applied before another frame is drawn.
    stage.workspace.charts[0].indicators.bands.multiplier = 300;
    stage.workspace.finish_profile_settings(true);
    let bands = stage.workspace.charts[0].indicators.bands;
    assert_eq!((bands.period, bands.multiplier), (33, 300));
}

#[test]
fn a_press_on_the_chart_puts_unedited_script_settings_away() {
    let mut stage = Stage::three(WIDE);
    let average = stage.on_line(ORANGE, pos2(390., 300.));
    stage.press(average, PointerButton::Primary, 2);
    assert!(stage.workspace.script_popover.is_some());
    stage.press(pos2(60., 640.), PointerButton::Primary, 1);
    assert!(stage.workspace.script_popover.is_none());
}

#[test]
fn a_script_that_still_asks_for_its_points_is_not_reported_as_added() {
    let mut stage = Stage::three(WIDE);
    let source = "//@version=6\nindicator(\"Anchored\", overlay = true)\nfrom = input.time(0, \"From\", confirm = true)\nplot(close)\n";
    let id = stage.script(1, "anchored", "Anchored", source);
    stage.workspace.context.notice = None;
    stage.workspace.add_script_copies(1, id, &[2, 3]);
    assert!(stage.workspace.context.notice.is_none());
}

/// Regular days and days with the extended hours, side by side: an indicator goes to all of them
/// alike, also while the days are being read again, and the hours stay each chart's own.
#[test]
fn an_indicator_reaches_regular_and_extended_days_and_undo_keeps_them_apart() {
    use local_charts_market_core::market::session::SessionMode::{ExtendedDays, Regular};
    let mut stage = Stage::empty(WIDE);
    for id in 1..=3 {
        stage.chart(id, Timeframe::DAY_1, 86_400_000, 74);
        stage
            .workspace
            .charts
            .last_mut()
            .unwrap()
            .indicators
            .show_ema = id != 3;
    }
    stage.workspace.columns = (1..=3)
        .map(|id| ChartColumn::new(10 + id, vec![id]))
        .collect();
    stage.workspace.focused = Some(1);
    let ctx = stage.screen.ctx.clone();
    let hours = |stage: &Stage| {
        let charts = stage.workspace.charts.iter();
        charts.map(|chart| chart.shown_session).collect::<Vec<_>>()
    };
    let averages = |stage: &Stage| {
        let charts = stage.workspace.charts.iter();
        charts
            .map(|chart| (chart.indicators.show_ema, chart.indicators.ema_period))
            .collect::<Vec<_>>()
    };
    let old = averages(&stage);
    let workspace = &mut stage.workspace;
    workspace.apply_session_to(2, &[2], ExtendedDays, &ctx);
    assert!(workspace.charts[1].candles.is_empty(), "read again");
    let mixed = [Regular, ExtendedDays, Regular];
    assert_eq!(hours(&stage), mixed);

    stage.workspace.open_native_settings(1, BuiltIn::Ema, None);
    let editor = stage.workspace.context.profile_editor.as_mut().unwrap();
    editor.draft.ema_period = 9;
    editor.strip.set_reach(Reach::All);
    editor.strip.set_add(true);
    stage.idle(2);
    // The hours change while the settings are up, which leaves them and the charts chosen alone.
    let workspace = &mut stage.workspace;
    workspace.apply_session_to(1, &[1, 3], ExtendedDays, &ctx);
    stage.idle(2);
    let editor = stage.workspace.context.profile_editor.as_ref().unwrap();
    assert_eq!(editor.strip.targets().len(), 3);
    stage.key(egui::Key::Enter);
    assert!(stage.workspace.context.profile_editor.is_none());
    assert_eq!(averages(&stage), [(true, 9); 3]);
    assert_eq!(hours(&stage), [ExtendedDays; 3]);

    stage.workspace.undo(&ctx);
    assert_eq!(averages(&stage), old);
    assert_eq!(hours(&stage), [ExtendedDays; 3]);
    stage.workspace.undo(&ctx);
    assert_eq!(hours(&stage), mixed);
    stage.workspace.undo(&ctx);
    assert_eq!(hours(&stage), [Regular; 3]);
    for _ in 0..3 {
        stage.workspace.redo(&ctx);
    }
    assert_eq!(averages(&stage), [(true, 9); 3]);
    assert_eq!(hours(&stage), [ExtendedDays; 3]);
}

/// Pictures of the menus and the settings over charts with synthetic candles, written when
/// `DEGENVIEW_GALLERY_DIR` names a folder.
#[test]
#[ignore = "Render indicator menus and settings over charts with synthetic candles"]
fn gallery_of_indicator_clicks() {
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    // The app at 150% in a window of the same size.
    let large = vec2(787., 467.);
    let german = Locale::from_tag("de").expect("German");
    let (primary, secondary) = (PointerButton::Primary, PointerButton::Secondary);
    for (name, light, size, locale) in [
        ("hover", false, WIDE, Locale::ENGLISH),
        ("selected", true, WIDE, Locale::ENGLISH),
        ("menu", false, WIDE, Locale::ENGLISH),
        ("menu-light", true, WIDE, Locale::ENGLISH),
        ("menu-large", false, large, Locale::ENGLISH),
        ("menu-pseudo", false, WIDE, Locale::PSEUDO),
        ("profile-menu", false, WIDE, Locale::ENGLISH),
        ("pane-menu", true, WIDE, Locale::ENGLISH),
        ("ema-this", false, WIDE, Locale::ENGLISH),
        ("ema-all", true, WIDE, Locale::ENGLISH),
        ("ema-large", false, large, Locale::ENGLISH),
        ("ema-pseudo", false, WIDE, Locale::PSEUDO),
        ("ema-small", false, vec2(420., 520.), Locale::ENGLISH),
        ("ema-chooser", false, WIDE, Locale::ENGLISH),
        ("volume-this", true, WIDE, Locale::ENGLISH),
        ("profile-all", false, WIDE, Locale::ENGLISH),
        ("profile-large", true, large, Locale::ENGLISH),
        ("profile-dock", false, WIDE, Locale::ENGLISH),
        ("script-this", false, WIDE, Locale::ENGLISH),
        ("script-all", true, WIDE, Locale::ENGLISH),
        ("script-large", false, large, Locale::ENGLISH),
        ("script-pseudo", false, WIDE, Locale::PSEUDO),
        ("script-chooser", true, WIDE, Locale::ENGLISH),
        ("script-dock", false, WIDE, Locale::ENGLISH),
        ("script-german", false, WIDE, german),
        ("script-discard", false, WIDE, Locale::ENGLISH),
        ("add-to-charts", false, WIDE, Locale::ENGLISH),
        ("eight-menu", false, WIDE, Locale::ENGLISH),
        ("eight-all", false, WIDE, Locale::ENGLISH),
        ("eight-chooser", true, WIDE, Locale::ENGLISH),
        ("pane-hover", true, WIDE, Locale::ENGLISH),
        ("eight-hover", false, WIDE, Locale::ENGLISH),
        ("eight-ema-all", false, WIDE, Locale::ENGLISH),
        ("eight-ema-chooser", true, WIDE, Locale::ENGLISH),
        ("eight-ema-discard", true, WIDE, Locale::ENGLISH),
        ("eight-every", true, WIDE, Locale::ENGLISH),
        ("script-small", true, vec2(420., 520.), Locale::ENGLISH),
        ("profile-small", false, vec2(420., 520.), Locale::ENGLISH),
        ("profile-presets", false, WIDE, Locale::ENGLISH),
    ] {
        with_locale(locale, || {
            let screen_theme = if light {
                theme::AppTheme::Light
            } else {
                theme::AppTheme::Dark
            };
            let eight = name.starts_with("eight");
            let mut stage = if name == "eight-every" {
                Stage::eight_with(size, true)
            } else if eight {
                Stage::eight(size)
            } else {
                Stage::three(size)
            };
            theme::apply(&stage.screen.ctx, screen_theme);
            if name.starts_with("eight-ema") {
                for chart in &mut stage.workspace.charts {
                    chart.indicators.show_ema = true;
                }
                stage.idle(2);
            }
            let near = if eight {
                pos2(size.x * 0.17, size.y * 0.25)
            } else {
                pos2(size.x * 0.33, size.y * 0.4)
            };
            let average = stage.on_line(ORANGE, near);
            let ema = |stage: &mut Stage| stage.on_line(theme::EMA, near);
            match name {
                "hover" => {
                    let at = ema(&mut stage);
                    stage.press(at, primary, 0);
                }
                "pane-hover" => {
                    let at = stage.on_line(TEAL, near);
                    stage.press(at, primary, 0);
                }
                "eight-hover" => stage.press(average, primary, 0),
                "eight-ema-discard" => {
                    let at = Rect::from_min_size(near, Vec2::ZERO);
                    let workspace = &mut stage.workspace;
                    workspace.open_native_settings(1, BuiltIn::Ema, Some(at));
                    let editor = workspace.context.profile_editor.as_mut();
                    editor.expect("settings").draft.ema_period = 9;
                    // The window is up before the question, as it always is for a person.
                    stage.idle(3);
                    let script = stage.scripts[0].1;
                    stage.workspace.open_script_popover(1, script, at);
                }
                "selected" => stage.press(average, primary, 1),
                "pane-menu" => {
                    let at = stage.on_line(TEAL, near);
                    stage.press(at, secondary, 1);
                }
                "profile-menu" => {
                    let probe = stage.workspace.charts[0].chart.legend_rects();
                    let at = probe.last().unwrap().left_bottom() + vec2(120., 90.);
                    stage.workspace.open_context_menu(
                        1,
                        ContextRequest {
                            target: Target::Indicator {
                                key: IndicatorKey::BuiltIn(BuiltIn::Vrvp),
                            },
                            ..ContextRequest::status_line(at)
                        },
                    );
                    stage.press(pos2(5., 5.), primary, 0);
                }
                "add-to-charts" => {
                    let key = IndicatorKey::Script(stage.scripts[0].1);
                    stage.workspace.start_adding_to_charts(1, key);
                    stage.press(pos2(5., 5.), primary, 0);
                }
                "script-discard" => {
                    stage.press(average, primary, 2);
                    let popover = stage.workspace.script_popover.as_mut();
                    popover
                        .expect("settings")
                        .edit_for_test("length", InputValue::Int(50));
                    let at = stage.on_line(theme::EMA, pos2(90., 300.));
                    stage.press(at, primary, 2);
                }
                _ if name.starts_with("menu") || name == "eight-menu" => {
                    stage.press(average, secondary, 1);
                }
                _ if name.contains("ema") => {
                    if name == "ema-small" || eight {
                        // The charts are too small for its line to be clear of the others.
                        let at = eight.then(|| Rect::from_min_size(near, Vec2::ZERO));
                        stage.workspace.open_native_settings(1, BuiltIn::Ema, at);
                    } else {
                        let at = ema(&mut stage);
                        stage.press(at, primary, 2);
                    }
                    let editor = stage.workspace.context.profile_editor.as_mut();
                    let editor = editor.expect("settings");
                    if name != "ema-this" {
                        editor.draft.ema_period = 9;
                        editor.strip.set_reach(Reach::All);
                    }
                    if name.ends_with("chooser") {
                        editor.strip.open_chooser_for_test();
                    }
                }
                "volume-this" => {
                    let at = Rect::from_min_size(pos2(300., 60.), Vec2::ZERO);
                    stage
                        .workspace
                        .open_native_settings(1, BuiltIn::Volume, Some(at));
                }
                _ if name.starts_with("profile") => {
                    let at = Rect::from_min_size(pos2(300., 60.), Vec2::ZERO);
                    stage
                        .workspace
                        .open_native_settings(1, BuiltIn::Vrvp, Some(at));
                    let editor = stage.workspace.context.profile_editor.as_mut();
                    let editor = editor.expect("settings");
                    editor.panel.page = ProfilePage::Style;
                    editor.panel.docked = name == "profile-dock";
                    if name == "profile-presets" {
                        editor.panel.page = ProfilePage::Presets;
                    }
                    editor.draft.profile.right = true;
                    editor.draft.profile.width = 45;
                    editor.strip.set_reach(Reach::All);
                }
                _ => {
                    if name == "script-small" {
                        // As for the EMA above.
                        let id = stage.scripts[0].1;
                        let at = Rect::from_min_size(pos2(100., 60.), Vec2::ZERO);
                        stage.workspace.open_script_popover(1, id, at);
                    } else {
                        stage.press(average, primary, 2);
                    }
                    let popover = stage.workspace.script_popover.as_mut();
                    let popover = popover.expect("settings");
                    if name == "script-dock" {
                        popover.set_docked(true);
                    }
                    if name != "script-this" {
                        popover.edit_for_test("length", InputValue::Int(50));
                        stage.idle(1);
                        let popover = stage.workspace.script_popover.as_mut();
                        let strip = popover.unwrap().strip_mut().expect("a strip");
                        strip.set_reach(Reach::All);
                        if name.ends_with("chooser") {
                            strip.open_chooser_for_test();
                        }
                        if name == "script-dock" {
                            // As picking it with the pointer does: the others take the edit.
                            let popover = stage.workspace.script_popover.as_mut();
                            popover.unwrap().follow_soon();
                            stage.workspace.settle_live_settings();
                        }
                    }
                }
            }
            let output = stage.idle(7);
            stage.screen.save(&format!("indicator-{name}"), output);
        });
    }
}

/// Two charts of one market with an alert above and one below, the lines hidden on the second.
fn two_with_alerts(size: Vec2) -> Stage {
    use crate::model::alert::{AlertAsset, AlertCondition};
    let mut stage = Stage::empty(size);
    stage.chart(1, Timeframe::MINUTE_15, 900_000, 74);
    stage.chart(2, Timeframe::MINUTE_15, 900_000, 74);
    stage.workspace.charts[1].candles = stage.workspace.charts[0].candles.clone();
    stage.workspace.focused = Some(1);
    stage.workspace.columns = vec![ChartColumn::new(11, vec![1]), ChartColumn::new(12, vec![2])];
    let shown = &stage.workspace.charts[0].candles[95..];
    let high = shown.iter().map(|bar| bar.high).fold(f64::MIN, f64::max);
    let low = shown.iter().map(|bar| bar.low).fold(f64::MAX, f64::min);
    let alerts = [0.8, 0.25].map(|share| {
        let target = ((low + (high - low) * share) * 100.0).round() / 100.0;
        let asset = AlertAsset::new(
            InstrumentId::new(DataSource::Ibkr, "DEMO"),
            "DEMO".to_owned(),
            "DEMO".to_owned(),
        );
        let mut alert = PriceAlert::new(asset, AlertCondition::Crosses { target }, 0);
        alert.id = (share * 100.0) as u64;
        alert
    });
    stage.workspace.set_price_alerts(&alerts);
    stage.workspace.sync_context_panels();
    stage.workspace.charts[1]
        .chart
        .appearance_mut()
        .canvas
        .alert_lines = false;
    stage.settle();
    stage.idle(4);
    stage
}

/// The middle of each alert's triangle, by the chart it is on: left or right of `middle`.
fn alert_marks(output: &FullOutput, middle: f32) -> [Vec<Pos2>; 2] {
    let mut marks = [Vec::new(), Vec::new()];
    for clipped in &output.shapes {
        if let egui::Shape::Path(path) = &clipped.shape
            && let [tip, a, b] = path.points[..]
            && path.closed
            && a.x == b.x
            && (tip.y - (a.y + b.y) / 2.0).abs() < 0.1
        {
            marks[usize::from(tip.x > middle)].push(pos2((tip.x + a.x) / 2.0, tip.y));
        }
    }
    marks
}

#[test]
fn a_right_click_on_an_alerts_triangle_switches_that_charts_lines_and_offers_them_to_the_others() {
    let mut stage = two_with_alerts(WIDE);
    let shown = |stage: &Stage| {
        [0, 1].map(|index| {
            let chart = &stage.workspace.charts[index].chart;
            chart.appearance().canvas.alert_lines
        })
    };
    let marks = alert_marks(&stage.idle(1), WIDE.x / 2.0);
    assert_eq!(marks.each_ref().map(Vec::len), [2, 2], "{marks:?}");
    stage.press(marks[1][0], PointerButton::Secondary, 1);
    let row = stage.word_at("Alert lines");
    stage.press(row, PointerButton::Primary, 1);
    assert_eq!(shown(&stage), [true, true]);
    stage.press(marks[0][0], PointerButton::Secondary, 1);
    let row = stage.word_at("Alert lines");
    stage.press(row, PointerButton::Primary, 1);
    assert_eq!(shown(&stage), [false, true]);
    stage.press(marks[0][0], PointerButton::Secondary, 1);
    let row = stage.word_at("Apply alert lines to charts…");
    stage.press(row, PointerButton::Primary, 1);
    let apply = stage.word_at("Apply");
    stage.press(apply, PointerButton::Primary, 1);
    assert_eq!(shown(&stage), [false, false]);
}

/// Pictures of the above, written when `DEGENVIEW_GALLERY_DIR` names a folder.
#[test]
#[ignore = "Render two charts with synthetic candles, one without its alert lines"]
fn gallery_of_alert_lines_per_chart() {
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    let mut stage = two_with_alerts(WIDE);
    let output = stage.idle(1);
    let marks = alert_marks(&output, WIDE.x / 2.0);
    stage.screen.save("alert-lines-per-chart", output);
    let highest = marks[0].iter().copied().min_by(|a, b| a.y.total_cmp(&b.y));
    stage.press(highest.expect("a mark"), PointerButton::Secondary, 1);
    let output = stage.idle(1);
    stage.screen.save("alert-menu", output);
    let row = stage.word_at("Apply alert lines to charts…");
    stage.press(row, PointerButton::Primary, 1);
    let output = stage.idle(1);
    stage.screen.save("alert-lines-dialog", output);
}
