//! Exercise the real panel in offline workspaces with an in-memory store.
use super::super::{ChartWorkspace, Kind, Settings, State, Ui, settings, tests::workspace};
use crate::ui::render_tests::Screen;
use local_charts_market_core::{DataSource, InstrumentId, lock::lock};

#[test]
fn a_daily_result_must_match_the_current_position_currency_and_time() {
    use super::{DOUBT_AFTER_MS, Position, Rates, daily};
    use crate::trading::ibkr::{
        event::{PositionNews, Results},
        snapshot::Figures,
    };
    let rates = Rates::of(&Figures {
        account: [(("NetLiquidation".into(), "CAD".into()), "100".into())].into(),
        ..Default::default()
    });
    let mut p = Position::new(PositionNews {
        quantity: 1.5,
        ..Default::default()
    });
    p.news.contract.id.currency = "CAD".into();
    p.results = Some(Results {
        quantity: Some(1.5),
        daily: Some(-6.),
        ..Default::default()
    });
    const AT: i64 = 1_782_931_098_000;
    p.results_ms = Some(AT);
    assert_eq!(daily(&p, &rates, false, AT).unwrap().1, -1);
    for now in [AT - 1, AT + DOUBT_AFTER_MS + 1] {
        assert!(daily(&p, &rates, false, now).is_none());
    }
    p.news.quantity = 1.;
    assert!(daily(&p, &rates, false, AT).is_none());
    p.news.quantity = 1.5;
    p.news.contract.id.currency = "USD".into();
    assert!(daily(&p, &rates, true, AT).is_none());
    p.news.contract.id.currency = "CAD".into();
    p.results.as_mut().unwrap().daily = Some(f64::INFINITY);
    assert!(daily(&p, &rates, true, AT).is_none());
}

fn alt_b() -> Vec<egui::Event> {
    [true, false]
        .map(|pressed| egui::Event::Key {
            key: egui::Key::B,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::ALT,
        })
        .into()
}

fn footer(w: &mut ChartWorkspace, ui: &mut Ui) {
    w.reserve_status_keys(ui);
    w.show_chart_status(ui, &mut Vec::new());
}

#[test]
fn alt_b_reveals_the_rest_of_a_quote_block_without_changing_the_chart() {
    let mut w = workspace();
    let mut settings = Settings::default();
    let bar = &mut settings.library.shared;
    bar.blocks.retain(|b| b.kind == Kind::Quotes);
    let block = &mut bar.blocks[0];
    block.count = 1;
    for symbol in ["LYNX", "MESA"] {
        block.toggle_quote(InstrumentId::new(DataSource::Yahoo, symbol));
    }
    lock(&w.store)
        .set_setting(crate::model::bottom_bar::KEY, &settings.library)
        .unwrap();
    let mut screen = Screen::new(egui::vec2(900., 640.));
    w.charts[1].chart.set_visible_candles(37);
    let first = InstrumentId::new(DataSource::Yahoo, "LYNX");
    let second = InstrumentId::new(DataSource::Yahoo, "MESA");
    let mut frame = |press| {
        let events = if press { alt_b() } else { vec![] };
        let output = screen.run(events, |ui| footer(&mut w, ui));
        let subscribers = |i| w.quote_coordinator.subscriber_count(i);
        (
            Screen::words(&output).join(" "),
            subscribers(&first),
            subscribers(&second),
        )
    };
    let (closed, a, b) = frame(false);
    assert!(
        closed.contains("LYNX") && !closed.contains("MESA"),
        "{closed}"
    );
    assert_eq!((a, b), (1, 0));
    frame(true);
    let (expanded, a, b) = frame(false);
    assert_eq!((a, b), (1, 1));
    assert!(
        expanded.contains("MESA"),
        "Alt+B left the second quote hidden: {expanded}"
    );
    frame(true);
    let (closed, a, b) = frame(false);
    assert!(!closed.contains("MESA"));
    assert_eq!((a, b), (1, 0));
    assert_eq!(w.charts[1].chart.visible_candles(), 37);
    assert!(
        w.charts
            .iter()
            .all(|c| c.inbox.is_none() && c.older_inbox.is_none())
    );
}

#[test]
fn escape_closes_the_clicked_quote_popup_then_the_extra_line_and_releases_it() {
    use crate::model::bottom_bar::{
        KEY,
        tray::{self, Size, Tray},
    };
    use crate::ui::render_tests::Clicker;
    let mut w = workspace();
    let mut settings = Settings::default();
    let bar = &mut settings.library.shared;
    bar.blocks.retain(|b| b.kind == Kind::Quotes);
    let block = &mut bar.blocks[0];
    block.expanded_only = true;
    let pick = InstrumentId::new(DataSource::Yahoo, "MESA");
    block.toggle_quote(pick.clone());
    settings.trays.insert(
        egui::ViewportId::ROOT.0.value(),
        Tray {
            open: true,
            size: Size::Two,
            overlay: false,
        },
    );
    lock(&w.store).set_setting(KEY, &settings.library).unwrap();
    lock(&w.store)
        .set_setting(tray::KEY, &settings.trays)
        .unwrap();

    let mut view = Clicker::new(egui::vec2(820., 680.));
    let chart = std::cell::Cell::new(egui::Pos2::ZERO);
    let mut draw = |ui: &mut Ui| {
        footer(&mut w, ui);
        chart.set(ui.available_rect_before_wrap().center());
    };
    for _ in 0..3 {
        view.frame(vec![], &mut draw);
    }
    let caption = view
        .words()
        .into_iter()
        .find(|s| s.contains("MESA"))
        .unwrap();
    view.click_text(&caption, &mut draw);
    assert!(view.popup_open());
    view.press_key(egui::Key::Escape, &mut draw);
    assert!(!view.popup_open());
    assert!(view.words().contains(&caption));
    view.press_key(egui::Key::Escape, &mut draw);
    assert!(
        !view.words().contains(&caption),
        "second Escape left the quote visible"
    );
    assert_eq!(w.quote_coordinator.subscriber_count(&pick), 0);
    let mut draw = |ui: &mut Ui| footer(&mut w, ui);
    view.frame(alt_b(), &mut draw);
    view.click_at(chart.get(), &mut draw);
    view.press_key(egui::Key::Escape, &mut draw);
    assert!(
        view.words().contains(&caption),
        "Escape belongs to the chart after clicking it"
    );
    view.frame(alt_b(), &mut draw);
    assert_eq!(w.quote_coordinator.subscriber_count(&pick), 0);
}

#[test]
fn switching_a_narrow_tray_releases_the_inactive_blocks_lines() {
    use crate::model::bottom_bar::KEY;
    use crate::ui::render_tests::Clicker;
    let mut w = workspace();
    let mut settings = Settings::default();
    let bar = &mut settings.library.shared;
    bar.blocks.retain(|b| b.kind == Kind::Quotes);
    let pick = InstrumentId::new(DataSource::Yahoo, "MESA");
    let fund = InstrumentId::new(DataSource::Yahoo, "XLK");
    bar.blocks[0].toggle_quote(pick.clone());
    bar.add(Kind::Sectors).unwrap();
    for b in &mut bar.blocks {
        b.expanded_only = true;
    }
    lock(&w.store).set_setting(KEY, &settings.library).unwrap();
    let counts = |w: &ChartWorkspace| {
        (
            w.quote_coordinator.subscriber_count(&pick),
            w.quote_coordinator.subscriber_count(&fund),
        )
    };
    let mut view = Clicker::new(egui::vec2(450., 730.));
    for _ in 0..2 {
        view.frame(vec![], &mut |ui| footer(&mut w, ui));
    }
    assert_eq!(counts(&w), (0, 0));
    view.frame(alt_b(), &mut |ui| footer(&mut w, ui));
    assert_eq!(counts(&w), (1, 0));
    view.click_text(crate::i18n::tr!("Sector funds"), &mut |ui| {
        footer(&mut w, ui)
    });
    assert_eq!(counts(&w), (0, 1));
    view.frame(alt_b(), &mut |ui| footer(&mut w, ui));
    assert!(!w.quote_coordinator.has_subscriptions());

    // More can bring a particular card straight to the front.
    view.click(crate::i18n::tr!("Status bar"), &mut |ui| footer(&mut w, ui));
    view.click_text(crate::i18n::tr!("Sector funds"), &mut |ui| {
        footer(&mut w, ui)
    });
    assert_eq!(counts(&w), (0, 1));
    view.frame(alt_b(), &mut |ui| footer(&mut w, ui));
    assert!(!w.quote_coordinator.has_subscriptions());
}

#[test]
fn an_overflow_quote_only_borrows_a_line_while_it_can_be_seen() {
    let mut w = workspace();
    let mut settings = Settings::default();
    let bar = &mut settings.library.shared;
    bar.blocks.retain(|b| b.kind == Kind::Quotes);
    bar.shorten = false;
    let pick = InstrumentId::new(DataSource::Yahoo, "MESA");
    bar.blocks[0].toggle_quote(pick.clone());
    for symbol in ["LYNX", "BRCH", "VCTA", "TILA"] {
        bar.blocks[0].toggle_quote(InstrumentId::new(DataSource::Yahoo, symbol));
    }
    bar.blocks[0].count = 5;
    lock(&w.store)
        .set_setting(crate::model::bottom_bar::KEY, &settings.library)
        .unwrap();
    let mut screen = Screen::new(egui::vec2(350., 600.));
    screen.run(vec![], |_| {});
    let mut frame = |events| {
        let output = screen.run(events, |ui| footer(&mut w, ui));
        let visible = Screen::words(&output).iter().any(|s| s.contains("MESA"));
        (visible, w.quote_coordinator.subscriber_count(&pick))
    };
    assert_eq!(frame(vec![]), (false, 0));
    frame(alt_b());
    assert_eq!(frame(vec![]), (true, 1));
    assert_eq!(frame(alt_b()), (false, 0));
}

#[test]
fn the_hidden_count_opens_the_block_and_a_drag_commits_only_on_release() {
    use egui::{Event, Modifiers, PointerButton, pos2, vec2};
    let mut w = workspace();
    let mut settings = Settings::default();
    let bar = &mut settings.library.shared;
    bar.shorten = false;
    bar.blocks.retain(|b| b.kind == Kind::Quotes);
    let b = &mut bar.blocks[0];
    for symbol in ["LYNX", "MESA", "BRCH", "VCTA", "TILA"] {
        b.toggle_quote(InstrumentId::new(DataSource::Yahoo, symbol));
    }
    b.count = 5;
    lock(&w.store)
        .set_setting(crate::model::bottom_bar::KEY, &settings.library)
        .unwrap();
    let mut screen = Screen::new(vec2(350., 720.));
    screen.run(vec![], |_| {});
    let mut frame = |events| {
        let mut edge = 0.;
        let output = screen.run(events, |ui| {
            footer(&mut w, ui);
            edge = ui.available_rect_before_wrap().bottom();
        });
        (edge, output)
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let (closed, output) = frame(vec![]);
    let count = Screen::rect_of(&output, "1")
        .expect("one hidden block, not five quotes")
        .center();
    frame(vec![Event::PointerMoved(count)]);
    frame(vec![button(count, true)]);
    frame(vec![button(count, false)]);
    let (open, output) = frame(vec![]);
    assert!(Screen::words(&output).iter().any(|s| s.contains("MESA")));
    assert!(open < closed);
    let grip = pos2(230., open + 1.);
    frame(vec![Event::PointerMoved(grip)]);
    frame(vec![button(grip, true)]);
    let down = pos2(grip.x, closed + 1.);
    for pos in [grip.lerp(down, 0.5), down] {
        assert_eq!(frame(vec![Event::PointerMoved(pos)]).0, open);
    }
    frame(vec![button(down, false)]);
    assert_eq!(frame(vec![]).0, closed);

    // Double-clicking the grip should recover the size from before the drag.
    frame(vec![Event::PointerMoved(down)]);
    for _ in 0..2 {
        frame(vec![button(down, true)]);
        frame(vec![button(down, false)]);
    }
    assert_eq!(frame(vec![]).0, open);
    assert_eq!(frame(alt_b()).0, closed);
    assert!(!w.quote_coordinator.has_subscriptions());
}

#[test]
fn the_tray_opens_over_the_grid_or_docks_at_the_last_size_in_each_window() {
    use crate::model::bottom_bar::{
        KEY,
        tray::{self, Size, Tray},
    };
    use egui::{Key, Modifiers, ViewportId};
    let mut w = workspace();
    let first = ViewportId::ROOT;
    let second = ViewportId::from_hash_of("secondary");
    let mut settings = Settings::default();
    let bar = &mut settings.library.shared;
    bar.blocks.retain(|b| b.kind == Kind::Quotes);
    let block = &mut bar.blocks[0];
    block.expanded_only = true;
    let pick = InstrumentId::new(DataSource::Yahoo, "MESA");
    block.toggle_quote(pick.clone());
    settings.trays.insert(
        second.0.value(),
        Tray {
            overlay: true,
            size: Size::Three,
            open: false,
        },
    );
    lock(&w.store).set_setting(KEY, &settings.library).unwrap();
    lock(&w.store)
        .set_setting(tray::KEY, &settings.trays)
        .unwrap();

    let keys = |keys: &[(Key, Modifiers)]| {
        keys.iter()
            .flat_map(|&(key, modifiers)| {
                [true, false].map(move |pressed| egui::Event::Key {
                    key,
                    modifiers,
                    pressed,
                    repeat: false,
                    physical_key: None,
                })
            })
            .collect()
    };
    let mut screen = Screen::new(egui::vec2(900., 720.));
    screen.run(vec![], |_| {});
    let mut frame = |w: &mut ChartWorkspace, window, events| {
        let mut edge = 0.;
        let out = screen.run_in(window, events, |ui| {
            footer(w, ui);
            edge = ui.available_rect_before_wrap().bottom();
        });
        let visible = Screen::words(&out).iter().any(|s| s.contains("MESA"));
        let saved = settings::Cache::default()
            .refresh(&w.store)
            .trays
            .get(&window.0.value())
            .copied()
            .unwrap_or_default();
        (edge, visible, saved)
    };
    // Keyboard activation can arrive on the very first frame of a new
    // workspace, before any mouse targets have been registered.
    assert!(frame(&mut w, first, alt_b()).1);
    let (closed, visible, _) = frame(&mut w, first, keys(&[(Key::Escape, Modifiers::NONE)]));
    assert!(!visible && !w.quote_coordinator.has_subscriptions());
    frame(
        &mut w,
        first,
        keys(&[(Key::F6, Modifiers::NONE), (Key::End, Modifiers::NONE)]),
    );
    let (full, visible, _) = frame(&mut w, first, keys(&[(Key::Enter, Modifiers::NONE)]));
    assert!(visible && full < closed);
    let (three, _, saved) = frame(&mut w, first, keys(&[(Key::ArrowDown, Modifiers::ALT)]));
    assert_eq!(saved.size, Size::Three);
    let (two, visible, saved) = frame(&mut w, first, keys(&[(Key::ArrowDown, Modifiers::ALT)]));
    assert!(visible && full < three && three < two && two < closed);
    assert_eq!(saved.size, Size::Two);
    assert_eq!(
        frame(&mut w, first, keys(&[(Key::Escape, Modifiers::NONE)])).0,
        closed
    );
    assert!(!w.quote_coordinator.has_subscriptions());
    let (other, visible, _) = frame(&mut w, second, vec![]);
    assert!(!visible);
    frame(&mut w, second, alt_b());
    let (overlaid, visible, saved) = frame(&mut w, second, vec![]);
    assert!(visible && saved.open && saved.overlay);
    assert_eq!(overlaid, other);

    // Recreate the workspace's in-memory view of settings, like a relaunch.
    w.suspend_bar_quotes();
    w.bottom = State::default();
    let (edge, visible, saved) = frame(&mut w, first, vec![]);
    assert_eq!((edge, visible, saved.size), (closed, false, Size::Two));
    assert_eq!(frame(&mut w, first, alt_b()).0, two);
    let (_, visible, saved) = frame(&mut w, second, vec![]);
    assert_eq!(
        saved,
        Tray {
            open: true,
            size: Size::Three,
            overlay: true
        }
    );
    assert!(visible, "a restored overlay must render on its first frame");
}

#[test]
fn two_windows_hiding_the_same_figures_must_not_reveal_them_again() {
    use crate::{
        i18n::tr,
        model::bottom_bar::{Bar, Block},
        ui::{render_tests::Clicker, workspace::bottom_bar as bar_ui},
    };
    let press = |private: bool| {
        let mut data = bar_ui::Snapshot {
            private,
            account: Some(bar_ui::Account {
                ibkr: true,
                paper: true,
                positions: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        };
        data.tray.open = true;
        data.apply_privacy();
        let mut block = Block::new(Kind::Positions, 4);
        block.expanded_only = true;
        let mut bar = Bar::default();
        bar.blocks = vec![block];
        let mut state = bar_ui::State::default();
        let mut view = Clicker::new(egui::vec2(820., 760.));
        let mut actions = Vec::new();
        let mut draw = |ui: &mut Ui| {
            let mut rect = ui.max_rect();
            rect.min.y = rect.bottom() - bar.height as f32;
            let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            actions.extend(bar_ui::show(&mut strip, &mut state, &bar, &data));
        };
        for _ in 0..3 {
            view.frame(vec![], &mut draw);
        }
        view.click(
            if private {
                tr!("Show figures")
            } else {
                tr!("Hide figures")
            },
            &mut draw,
        );
        assert_eq!(actions.len(), 1);
        actions.pop().unwrap()
    };
    // Both windows drew the eye before either edit reached the shared store.
    let mut w = workspace();
    let ctx = egui::Context::default();
    for hide in [press(false), press(false)] {
        w.status_action(hide, &mut Vec::new(), &ctx);
        assert!(
            lock(&w.store).privacy_mode(),
            "a second Hide must leave figures hidden"
        );
    }
    w.status_action(press(true), &mut Vec::new(), &ctx);
    assert!(!lock(&w.store).privacy_mode());
}
