//! The docked screener and an indicator's settings in one tab: whose the keys, the presses and
//! the charts are when both are up, and what undo takes back.
use super::tests::{Rig, TICKERS};
use super::*;
use crate::model::chart::name_mark;
use crate::model::indicators::BuiltIn;
use crate::ui::render_tests::gallery_dir;
use crate::workspace::test_support::candle;
use egui::{Key, Modifiers, PointerButton, Pos2, Vec2};
use local_charts_market_core::Kline;

const SIZE: Vec2 = vec2(1500.0, 850.0);
/// A stretch of the average that no window opened in these tests lies over.
const LEFT: Pos2 = pos2(180.0, 400.0);

/// Days of a stock with an average through them, on every chart that has none.
fn load(rig: &mut Rig) {
    let day = 86_400_000;
    for chart in &mut rig.tab.charts {
        chart.indicators.show_ema = true;
        chart.candles = (0..420)
            .map(|i| {
                let t = i as f64;
                let close = 480.0 + (t / 9.0).sin() * 24.0 + t * 0.21;
                Kline {
                    close_time: (i + 20_000 - 420) * day + day - 1,
                    open: close - (t * 1.7).sin() * 4.0,
                    high: close + 5.0,
                    low: close - 5.0,
                    volume: 1_000.0 + 40.0 * (i % 17) as f64,
                    ..candle((i + 20_000 - 420) * day, close)
                }
            })
            .collect();
        chart.loading = false;
    }
}

fn rig(fit: Fit) -> Rig {
    let mut rig = Rig::new(SIZE);
    rig.tab.charts[0].drawings.shown_mut().clear();
    load(&mut rig);
    rig.scanned(&TICKERS);
    rig.tab.screener.set_fit(fit);
    rig.settle();
    rig
}

fn press(rig: &mut Rig, at: Pos2, button: PointerButton, times: usize) {
    rig.frame(vec![Event::PointerMoved(at)]);
    for pressed in [true, false].repeat(times) {
        rig.frame(vec![Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        }]);
    }
    rig.settle();
}

fn draft(rig: &mut Rig) -> Option<usize> {
    let (draft, _) = rig.tab.context.native_settings_for_test()?;
    Some(draft.ema_period)
}

fn edit(rig: &mut Rig, period: usize) {
    let settings = rig.tab.context.native_settings_for_test();
    settings.expect("the settings").0.ema_period = period;
    rig.settle();
}

/// Double-clicks the average and makes a change in the settings that opens.
fn edited_average(rig: &mut Rig, period: usize) {
    let at = rig.screen.on_line(theme::EMA, LEFT);
    press(rig, at, PointerButton::Primary, 2);
    assert!(draft(rig).is_some(), "the average's settings");
    edit(rig, period);
}

fn applied(rig: &Rig) -> usize {
    rig.tab.charts[0].indicators.ema_period
}

/// Rows open, one after the other, on the chart whose settings are up. The settings stay with
/// their edits, each side answers its own Return and Esc, and undo takes the steps back in turn.
#[test]
fn rows_and_open_settings_keep_to_their_own_keys_on_one_chart() {
    for fit in [Fit::Beside, Fit::Over] {
        let mut rig = rig(fit);
        let before = applied(&rig);
        edited_average(&mut rig, 9);
        rig.tab.toggle_screener(false);
        rig.settle();
        assert_eq!(draft(&mut rig), Some(9), "{fit:?}: beside a narrower chart");

        rig.click(rig.row("AMD").center());
        assert_eq!(rig.symbol(), "AMD");
        rig.key(Key::ArrowDown, Modifiers::NONE);
        let row = rig.symbol().to_owned();
        assert_ne!(row, "AMD");
        rig.key(Key::Enter, Modifiers::NONE);
        assert_eq!(applied(&rig), before, "{fit:?}: Return was for the row");
        assert_eq!(draft(&mut rig), Some(9), "{fit:?}: the edit is still there");

        // The first Esc is the screener's, which gives the keys back, the next the settings'.
        assert!(rig.tab.screener_has_keys());
        rig.key(Key::Escape, Modifiers::NONE);
        assert!(!rig.tab.screener_has_keys(), "{fit:?}");
        assert_eq!(draft(&mut rig), Some(9), "{fit:?}");
        rig.key(Key::Enter, Modifiers::NONE);
        assert_eq!(applied(&rig), 9, "{fit:?}: now Return is the settings'");
        assert_eq!(draft(&mut rig), None);
        assert_eq!(rig.symbol(), row);

        let ctx = rig.screen.context();
        rig.tab.undo(&ctx);
        assert_eq!((applied(&rig), rig.symbol()), (before, row.as_str()));
        rig.tab.undo(&ctx);
        assert_eq!((applied(&rig), rig.symbol()), (before, "AMD"));
        rig.tab.undo(&ctx);
        assert_eq!(rig.symbol(), "SPY");
        rig.tab.redo(&ctx);
        rig.tab.redo(&ctx);
        rig.tab.redo(&ctx);
        assert_eq!((applied(&rig), rig.symbol()), (9, row.as_str()));
    }
}

/// The settings lie over the dock: what is pressed and typed in them is theirs, and a press on
/// the dock beside them is the screener's again.
#[test]
fn settings_over_the_dock_have_their_own_presses_and_typing() {
    for fit in [Fit::Beside, Fit::Over] {
        let mut rig = rig(fit);
        rig.tab.dock_screener(true);
        rig.settle();
        let over = Rect::from_center_size(rig.dock().center_top() + vec2(0.0, 60.0), Vec2::ZERO);
        let chart = rig.tab.charts[0].id;
        rig.tab
            .open_native_settings(chart, BuiltIn::Ema, Some(over));
        rig.settle();
        let before = applied(&rig);
        let shown = rig.screen.rects_of(&before.to_string());
        let field = *shown
            .iter()
            .find(|rect| rig.dock().contains(rect.center()))
            .expect("the length, over the dock");
        rig.click(field.center());
        rig.key(Key::A, super::tests::ctrl());
        rig.text("9");
        rig.key(Key::ArrowDown, Modifiers::NONE);
        assert_eq!(rig.symbol(), "SPY", "{fit:?}: not the rows' arrow");
        rig.key(Key::Enter, Modifiers::NONE);
        if draft(&mut rig).is_some() {
            rig.key(Key::Enter, Modifiers::NONE);
        }
        assert_eq!(applied(&rig), 9, "{fit:?}");
        assert_eq!(draft(&mut rig), None);
        assert_eq!(rig.symbol(), "SPY");
        rig.click(rig.row("AMD").center());
        rig.key(Key::ArrowDown, Modifiers::NONE);
        assert_ne!(rig.symbol(), "AMD", "{fit:?}: the rows' again");
    }
}

/// A press on a row puts settings with nothing edited away and is the row's all the same, with
/// the keys that follow it.
#[test]
fn a_press_on_a_row_beside_unedited_settings_gives_the_screener_the_keys() {
    let mut rig = rig(Fit::Beside);
    rig.tab.toggle_screener(false);
    rig.settle();
    let at = rig.screen.on_line(theme::EMA, LEFT);
    press(&mut rig, at, PointerButton::Primary, 2);
    assert!(draft(&mut rig).is_some());
    rig.click(rig.row("AMD").center());
    assert_eq!(draft(&mut rig), None);
    assert_eq!(rig.symbol(), "AMD");
    assert!(rig.tab.screener_has_keys());
    rig.key(Key::ArrowDown, Modifiers::NONE);
    assert_ne!(rig.symbol(), "AMD");
}

/// What an indicator draws under the screener answers none of its gestures there.
#[test]
fn an_indicator_under_the_screener_is_out_of_reach() {
    let mut rig = rig(Fit::Over);
    let under = rig.screen.on_line(theme::EMA, pos2(1200.0, 400.0));
    press(&mut rig, under, PointerButton::Secondary, 1);
    assert!(
        rig.tab.context_menu_open(),
        "in reach while nothing covers it"
    );
    rig.key(Key::Escape, Modifiers::NONE);
    rig.tab.toggle_screener(false);
    rig.settle();
    assert!(rig.dock().contains(under));
    for (button, times) in [
        (PointerButton::Primary, 2),
        (PointerButton::Middle, 1),
        (PointerButton::Secondary, 1),
    ] {
        press(&mut rig, under, button, times);
        assert!(draft(&mut rig).is_none(), "{button:?}");
        assert!(!rig.tab.context_menu_open(), "{button:?}");
        assert!(rig.tab.charts[0].indicators.show_ema, "{button:?}");
        rig.key(Key::Escape, Modifiers::NONE);
    }
}

/// One right-click, one menu: the bare chart's has the app's name and the hours of its days, an
/// indicator's has neither. Both leave the screener's keys alone once shut.
#[test]
fn the_charts_menu_and_an_indicators_say_what_is_theirs() {
    let _shown = name_mark::set_for_test(true);
    let mut rig = rig(Fit::Beside);
    rig.tab.dock_screener(true);
    rig.settle();
    let hide = crate::i18n::tr!("Hide the {app} name", app = crate::build_info::PICTURE_NAME);
    let says = |rig: &Rig, text: &str| rig.screen.words().iter().any(|word| word == text);

    let on = rig.screen.on_line(theme::EMA, LEFT);
    press(&mut rig, on, PointerButton::Secondary, 1);
    assert!(says(&rig, tr!("Settings…")), "{:?}", rig.screen.words());
    assert!(!says(&rig, &hide));
    assert!(!says(&rig, tr!("Trading session")));
    assert!(!rig.tab.screener_has_keys(), "the press was on the chart");
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.tab.context_menu_open());

    // Edited settings stay up under the chart's own menu, which has Esc and its rows to itself.
    edited_average(&mut rig, 9);
    // Beside the settings, under the bars.
    let bare = rig.dock().left_bottom() - vec2(200.0, 60.0);
    press(&mut rig, bare, PointerButton::Secondary, 1);
    assert!(says(&rig, &hide), "{:?}", rig.screen.words());
    assert!(says(&rig, tr!("Trading session")));
    rig.key(Key::Escape, Modifiers::NONE);
    assert!(!rig.tab.context_menu_open());
    assert_eq!(draft(&mut rig), Some(9));
    press(&mut rig, bare, PointerButton::Secondary, 1);
    let row = rig.screen.rects_of(&hide)[0].center();
    rig.click(row);
    assert!(!name_mark::shown());
    assert!(!rig.tab.context_menu_open());
    assert_eq!(
        draft(&mut rig),
        Some(9),
        "the switch is not the settings' press"
    );
}

/// In a window of its own the screener has that window's keys. Settings with edits in them in the
/// charts' window neither take them nor hear them.
#[test]
fn a_screener_window_and_settings_in_the_charts_window_do_not_share_keys() {
    let mut rig = rig(Fit::Beside);
    edited_average(&mut rig, 9);
    let before = applied(&rig);
    rig.tab.screener.undock(Place::Window);
    let screener = rig.tab.screener.clone();
    let ctx = rig.screen.context();
    let own = egui::ViewportId::from_hash_of("screener-window");
    let mut opened = Vec::new();
    let mut step = |rig: &mut Rig, key: Option<Key>| {
        rig.frame(Vec::new());
        let events = key.map(|key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        let input = egui::RawInput {
            viewport_id: own,
            viewports: std::iter::once((own, egui::ViewportInfo::default())).collect(),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
            events: events.into_iter().collect(),
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            assert!(!crate::ui::kit::popover::is_open(ui.ctx()));
            assert!(!focus::any_menu_open(ui.ctx()));
            opened.extend(screener.show(
                ui,
                Seat {
                    spot: Spot {
                        place: Place::Window,
                        ..Spot::default()
                    },
                    escape: focus::escape_below_popups(ui.ctx()),
                    ..Seat::default()
                },
            ));
        });
        output.textures_delta.clear();
    };
    for key in [
        None,
        None,
        Some(Key::ArrowDown),
        None,
        Some(Key::Enter),
        Some(Key::Escape),
        None,
    ] {
        step(&mut rig, key);
    }
    let open = |outcome: &Outcome| matches!(outcome, Outcome::Ask(Request::Open(_)));
    assert!(opened.iter().any(open), "Return opened the row: {opened:?}");
    assert_eq!(draft(&mut rig), Some(9));
    assert_eq!(applied(&rig), before);
}

/// Pictures of the pieces together.
#[test]
#[ignore = "writes images: DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib gallery_of_the_dock_with_settings -- --ignored"]
fn gallery_of_the_dock_with_settings() {
    use crate::ui::theme::AppTheme;
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    let _shown = name_mark::set_for_test(true);
    for (look, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        for fit in [Fit::Beside, Fit::Over] {
            theme::install(&egui::Context::default(), app_theme);
            let mut rig = rig(fit);
            egui_extras::install_image_loaders(&rig.screen.context());
            let place = if fit == Fit::Beside { "beside" } else { "over" };
            edited_average(&mut rig, 9);
            rig.tab.toggle_screener(false);
            rig.settle();
            rig.click(rig.row("AMD").center());
            load(&mut rig);
            rig.settle();
            rig.save(&format!("together-settings-{place}-{look}"));
            rig.tab.dismiss_native_settings();
            rig.settle();
            let on = rig.screen.on_line(theme::EMA, LEFT);
            press(&mut rig, on, PointerButton::Secondary, 1);
            rig.save(&format!("together-indicator-menu-{place}-{look}"));
            rig.key(Key::Escape, Modifiers::NONE);
            let bare = pos2(on.x + 200.0, 120.0);
            press(&mut rig, bare, PointerButton::Secondary, 1);
            rig.save(&format!("together-chart-menu-{place}-{look}"));
        }
    }
}
