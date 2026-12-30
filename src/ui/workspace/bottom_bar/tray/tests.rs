//! Synthetic viewport, shared observations and the same chart actions as the footer.
use super::super::tests::{NOW, asset, fixture, news_row, one, paint, screen, trading};
use super::*;
use crate::{
    model::news::{Source, StoryId},
    ui::render_tests::Clicker,
};
use std::sync::Arc;

pub(super) fn stories(data: &mut Snapshot) {
    let rows = [
        "Alder announces quarterly results",
        "Tilia plans a new distribution centre",
        "Birch reports first quarter sales",
        "New research hub opens at Mesa",
    ]
    .into_iter()
    .enumerate()
    .map(|(n, title)| {
        let mut story = (*news_row()).clone();
        story.title = title.into();
        story.target.key = StoryId::new(Source::Finnhub, &format!("example-{n}")).unwrap();
        story.published = Some(NOW - (n as i64 + 1) * 60000);
        Arc::new(story)
    })
    .collect::<Vec<_>>();
    data.headlines = Some(rows.into());
}

#[test]
fn a_narrow_overlay_switches_blocks_and_routes_only_the_selected_story() {
    let mut data = fixture();
    data.tray.open = true;
    data.tray.overlay = true;
    stories(&mut data);
    let second = data.headlines.as_ref().unwrap()[1].clone();
    let mut bar = one(Kind::Quotes);
    let news = bar.add(Kind::Headlines).unwrap();
    // A compact control can overflow ahead of the richer cards. Keep it
    // reachable, but start the narrow tray on the first tall block.
    let date = bar.add(Kind::Date).unwrap();
    bar.move_to(date, 0);
    for b in &mut bar.blocks {
        b.expanded_only = true;
    }
    let mut clicker = Clicker::new(vec2(465., 900.));
    let mut state = State::default();
    let mut actions = Vec::new();
    let mut hits = 0;
    let mut draw = |ui: &mut Ui| {
        actions.extend(paint(ui, &mut state, &bar, &data));
        if ui
            .allocate_rect(ui.available_rect_before_wrap(), Sense::click_and_drag())
            .clicked()
        {
            hits += 1;
        }
    };
    for _ in 0..4 {
        clicker.frame(vec![], &mut draw);
    }
    assert!(clicker.words().iter().any(|s| s == "MESA"));
    clicker.click_text(tr!("News"), &mut draw);
    assert!(!clicker.words().iter().any(|s| s == "MESA"));
    clicker.click_text(&second.title, &mut draw);
    assert_eq!(actions, [Action::ReadNews(second.target.clone())]);
    assert_eq!(state.tray.shown, [news]);
    assert_eq!(hits, 0);
}

#[test]
fn the_registered_shortcut_replaces_alt_b_and_ignores_held_keys() {
    use crate::ui::shortcut::custom;
    let original = custom::current();
    let entry = custom::entries()
        .into_iter()
        .find(|e| e.id() == "TOGGLE_STATUS_TRAY")
        .unwrap();
    let change = entry.record(Key::F8, Modifiers::NONE).unwrap();
    assert!(custom::install(change.bindings));
    let mut view = screen(900., 640., 1., false);
    let bar = one(Kind::Clock);
    let mut state = State::default();
    let mut tray = Tray::default();
    let mut press = |key, modifiers| {
        let event = egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        view.run(vec![event], |ui| {
            state.tray.reserve(ui);
            tray = state.tray_input(ui, &bar, tray);
        });
        tray.open
    };
    let old = press(Key::B, Modifiers::ALT);
    let new = press(Key::F8, Modifiers::NONE);
    let held = press(Key::F8, Modifiers::NONE);
    let hint = shortcut::TOGGLE_STATUS_TRAY.hint(tr!("Expand"));
    assert!(custom::install(original));
    assert!(!old && new && held && hint.contains("F8"));
}

#[test]
fn a_tray_card_can_move_back_to_the_strip_from_its_options_menu() {
    let mut data = fixture();
    data.tray.open = true;
    let mut bar = one(Kind::Quotes);
    bar.blocks[0].expanded_only = true;
    let mut state = State::default();
    let mut view = Clicker::new(vec2(820., 760.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
    for _ in 0..3 {
        view.frame(vec![], &mut draw);
    }
    view.click(tr!("Options"), &mut draw);
    assert!(
        view.popup_open(),
        "the card must offer the same placement as its strip menu"
    );
    view.click_text(tr!("Only when expanded"), &mut draw);
    assert_eq!(actions, [Action::ExpandedOnly(4)]);
}

#[test]
fn more_can_choose_a_height_without_dragging() {
    let data = fixture();
    let bar = one(Kind::Quotes);
    let mut state = State::default();
    let mut clicker = Clicker::new(vec2(900., 680.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
    for _ in 0..3 {
        clicker.frame(vec![], &mut draw);
    }
    clicker.click(tr!("Status bar"), &mut draw);
    clicker.click_text(tr!("Bar height"), &mut draw);
    clicker.click(tr!("Back"), &mut draw);
    clicker.click_text(tr!("Bar height"), &mut draw);
    clicker.click_text(tr!("Three lines"), &mut draw);
    assert_eq!(actions, [Action::Height(Some(Size::Three))]);
}

#[test]
fn every_sector_and_index_opens_the_instrument_behind_the_display_name() {
    for kind in [Kind::Sectors, Kind::Quotes] {
        let (mut bar, mut data) = super::gallery::example();
        data.tray.open = true;
        bar.blocks.retain(|b| b.expanded_only && b.kind == kind);
        let rows = &data.quotes[&bar.blocks[0].id];
        assert_eq!(rows.len(), if kind == Kind::Sectors { 11 } else { 4 });
        let mut view = Clicker::new(vec2(1180., 950.));
        let mut state = State::default();
        let mut actions = Vec::new();
        let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
        for _ in 0..3 {
            view.frame(vec![], &mut draw);
        }
        for row in rows {
            let i = &row.instrument;
            let title = if kind == Kind::Sectors {
                markets::quick_symbol(kind, row).unwrap()
            } else {
                i.source.index(&i.symbol).unwrap().name
            };
            view.click_text(title, &mut draw);
        }
        let expected = rows
            .iter()
            .map(|q| Action::OpenChart(q.instrument.clone()))
            .collect::<Vec<_>>();
        assert_eq!(actions, expected);
    }
}

#[test]
fn the_tall_list_uses_all_observations_and_targets_the_instrument_not_its_rank() {
    let mut data = fixture();
    data.tray.open = true;
    let mut bar = one(Kind::Watchlist);
    let b = &mut bar.blocks[0];
    b.count = 1;
    b.expanded_only = true;
    let mut clicker = Clicker::new(vec2(840., 900.));
    let mut state = State::default();
    let mut actions = Vec::new();
    let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
    for _ in 0..3 {
        clicker.frame(vec![], &mut draw);
    }
    clicker.click_text("TILA", &mut draw);
    assert_eq!(actions, [Action::OpenChart(asset("TILA"))]);
    let at = clicker.rects_of("LYNX")[0].center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
    clicker.frame(vec![egui::Event::PointerMoved(at)], &mut draw);
    clicker.frame(vec![button(true)], &mut draw);
    data.quotes.get_mut(&4).unwrap().swap(0, 1);
    let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
    clicker.frame(vec![], &mut draw);
    clicker.frame(vec![button(false)], &mut draw);
    assert!(!actions.contains(&Action::OpenChart(asset("MESA"))));
}

#[test]
fn the_last_row_of_a_large_snapshot_can_be_scrolled_to_and_opened() {
    let mut data = fixture();
    data.tray.open = true;
    let mut bar = one(Kind::Watchlist);
    bar.blocks[0].expanded_only = true;
    let seed = &data.quotes[&4][0];
    let rows: Vec<_> = (0..75)
        .map(|n| {
            let mut q = seed.clone();
            q.instrument = asset(&format!("ROW{n}"));
            q.delayed = true;
            q.freshness = None;
            q.spark.clear();
            q
        })
        .collect();
    data.quotes.insert(4, rows[..10].to_vec());
    data.tray_scans.insert(4, rows.into());
    data.lists_used.insert(
        4,
        super::super::Coverage {
            scanned: true,
            total: 75,
            up: 75,
            at: Some(NOW),
            ..Default::default()
        },
    );
    let mut state = State::default();
    let mut view = Clicker::new(vec2(550., 900.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
    for _ in 0..3 {
        view.frame(vec![], &mut draw);
    }
    assert!(
        view.words()
            .iter()
            .any(|s| s.contains(tr!("Screener snapshot")))
    );
    let pos = view.rects_of("ROW1")[0].center();
    view.frame(vec![egui::Event::PointerMoved(pos)], &mut draw);
    view.frame(
        vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0., -3000.),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        }],
        &mut draw,
    );
    for _ in 0..8 {
        view.frame(vec![], &mut draw);
    }
    view.click_text("ROW74", &mut draw);
    assert_eq!(actions, [Action::OpenChart(asset("ROW74"))]);
}

#[test]
fn the_full_positions_table_never_reveals_a_masked_position_or_its_direction() {
    let mut data = fixture();
    data.tray.open = true;
    trading(&mut data, false);
    let mut bar = one(Kind::Positions);
    bar.blocks[0].expanded_only = true;
    data.account.as_mut().unwrap().rows.push(Position {
        symbol: "BRCH".into(),
        quantity: "-135".into(),
        last: None,
        day: Some(("+126.25 USD".into(), 1)),
    });
    let mut view = screen(900., 900., 1., false);
    for private in [false, true] {
        data.private = private;
        data.apply_privacy();
        let mut state = State::default();
        let mut frame = || {
            view.run(vec![], |ui| {
                assert_eq!(paint(ui, &mut state, &bar, &data), None);
            })
        };
        frame();
        let out = frame();
        let words = crate::ui::render_tests::Screen::words(&out).join(" ");
        assert!(words.contains(tr!("Paper")), "{words}");
        for value in ["BRCH", "-135", "+126.25 USD"] {
            assert_eq!(words.contains(value), !private, "{words}");
        }
    }
}

#[test]
fn a_portfolio_mover_opens_the_valued_instrument_and_hides_its_quote_in_private() {
    let mut data = fixture();
    data.tray.open = true;
    let mut bar = one(Kind::Holdings);
    bar.blocks[0].expanded_only = true;
    bar.blocks[0].count = 1;
    let mut state = State::default();
    let mut view = Clicker::new(vec2(840., 900.));
    let mut actions = Vec::new();
    let mut draw = |ui: &mut Ui| actions.extend(paint(ui, &mut state, &bar, &data));
    for _ in 0..3 {
        view.frame(vec![], &mut draw);
    }
    assert!(
        view.words().iter().any(|s| s == "44.99"),
        "{:?}",
        view.words()
    );
    view.click_text("MESA", &mut draw);
    assert_eq!(actions, [Action::OpenChart(asset("MESA"))]);
    data.private = true;
    data.apply_privacy();
    view.frame(vec![], &mut |ui| {
        paint(ui, &mut state, &bar, &data);
    });
    let words = view.words().join(" ");
    for secret in ["MESA", "44.99", "-1.07", "180.30"] {
        assert!(!words.contains(secret), "{words}");
    }
}

#[test]
fn the_editor_saves_placement_with_the_block_and_height_with_the_window() {
    let data = fixture();
    let mut state = State::default();
    let mut settings = Settings::default();
    settings.library.shared = one(Kind::Sectors);
    state.edit(4);
    let mut view = Clicker::new(vec2(1600., 880.));
    let mut draw = |ui: &mut Ui| {
        if let Some(next) = state.editor(
            ui.ctx(),
            Id::unique("tray-editor"),
            1,
            Some(4),
            &settings,
            &data,
        ) {
            settings = next;
        }
    };
    for _ in 0..4 {
        view.frame(vec![], &mut draw);
    }
    view.click(tr!("Only when expanded"), &mut draw);
    view.click_text(tr!("Two lines"), &mut draw);
    view.click(tr!("Overlay charts"), &mut draw);
    view.click_text(tr!("Done"), &mut draw);
    let block = &settings.library.shared.blocks[0];
    assert!(block.visible && block.expanded_only);
    assert_eq!(
        settings.trays[&1],
        Tray {
            open: false,
            size: Size::Two,
            overlay: true
        }
    );
    assert_eq!(settings.trays.len(), 1);
}
