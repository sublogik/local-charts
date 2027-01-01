use super::*;
use crate::model::panel::options::tests::{NOW, sample};
use crate::ui::render_tests::{Clicker, Screen};

mod bench;
mod combinations;
mod gestures;
mod interactions;
mod visibility;
mod wake;

fn strategy(s: &Snapshot, kind: Strategy) -> OptionChain {
    let mut page = OptionChain::default();
    page.selection.sync(s);
    page.selection.builder = true;
    page.builder.choose(&mut page.selection, s, kind);
    page
}

fn fixture() -> Snapshot {
    let mut s = sample(31);
    let mut directed = s.expiries[0].clone();
    Arc::make_mut(&mut directed.series).exchange = "CBOE".into();
    let mut dates = s.expiries.to_vec();
    dates.push(directed);
    s.expiries = dates.into();
    s.positions.insert(
        31,
        Position {
            at_ms: NOW - 1000,
            quantity: -2.,
            average: Some(3.6),
            working: 0.,
            unprotected: true,
        },
    );
    s
}

fn show(page: &mut OptionChain, screen: &mut Screen, s: &Snapshot) -> egui::FullOutput {
    screen.run(vec![], |ui| {
        page.show(ui, s);
    })
}

#[test]
fn page_owns_no_lines_when_paused_and_releases_the_hidden_side() {
    let s = fixture();
    let mut page = OptionChain::default();
    let mut screen = Screen::new(vec2(320., 220.));
    // egui applies the test context's 2x zoom before accepting its first actual size.
    screen.run(vec![], |_| {});
    let out = show(&mut page, &mut screen, &s);
    assert!(Screen::words(&out).contains(&tr_c!("option chain column", "Strike").to_owned()));
    assert!(!page.wants().quotes.is_empty());
    assert!(page.wants().quotes.iter().all(|c| c.right == Right::Call));
    assert!(page.wants().quotes.iter().any(|c| c.id == 31));
    screen.size = vec2(650., 420.);
    show(&mut page, &mut screen, &s);
    assert!(page.wants().quotes.iter().any(|c| c.right == Right::Put));
    page.selection.paused = true;
    show(&mut page, &mut screen, &s);
    assert_eq!(*page.wants(), Demand::default());
}

#[test]
#[ignore = "writes option panel PNGs under DEGENVIEW_GALLERY_DIR"]
fn gallery() {
    for (name, width, height) in [
        ("slot", 320., 220.),
        ("split", 650., 420.),
        ("full", 1190., 640.),
    ] {
        for (theme_name, mode) in [
            ("dark", theme::AppTheme::Dark),
            ("light", theme::AppTheme::Light),
        ] {
            let mut screen = Screen::new(vec2(width, height));
            theme::apply(&screen.ctx, mode);
            for state in [
                "ready", "loading", "asleep", "lost", "readonly", "empty", "delayed", "strategy",
                "paused", "rotating", "canada", "frozen",
            ] {
                let mut page = OptionChain::default();
                let mut s = fixture();
                page.selection.sync(&s);
                match state {
                    "loading" => {
                        s.state = State::Loading;
                        s.chains.clear();
                    }
                    "asleep" => s.state = State::Asleep,
                    "lost" => s.state = State::Lost("IB Gateway".into()),
                    "readonly" => s.state = State::ReadOnly("Read-Only API".into()),
                    "empty" => {
                        s.expiries = Catalog::default();
                        s.chains.clear();
                    }
                    "delayed" => {
                        s.needs_opra = true;
                        for q in s.quotes.values_mut() {
                            q.feed = Feed::Delayed;
                        }
                    }
                    "rotating" => {
                        s.lines = Lines {
                            open: 2,
                            granted: 2,
                            rotating_since_ms: Some(NOW - 2000),
                        };
                        for (id, q) in &mut s.quotes {
                            q.active = *id == 31 || *id == 32;
                            if !q.active {
                                for col in [Column::Bid, Column::Ask] {
                                    q.data[col].as_mut().unwrap().at_ms -=
                                        i64::from(id.abs_diff(31)) * 3000;
                                }
                            }
                        }
                    }
                    "frozen" => {
                        s.spot_feed = Feed::Frozen;
                        for q in s.quotes.values_mut() {
                            q.feed = Feed::Frozen;
                        }
                    }
                    "canada" => {
                        s.permission
                            .values_mut()
                            .for_each(|p| *p = Listing::Canadian);
                        page.selection.builder = true;
                        page.builder
                            .choose(&mut page.selection, &s, Strategy::Vertical);
                    }
                    "strategy" => {
                        page.selection.builder = true;
                        page.builder
                            .choose(&mut page.selection, &s, Strategy::IronCondor);
                    }
                    "paused" => {
                        show(&mut page, &mut screen, &s);
                        page.selection.paused = true;
                        page = OptionChain::wake(page.sleep(&s));
                    }
                    _ => {}
                }
                show(&mut page, &mut screen, &s);
                let output = show(&mut page, &mut screen, &s);
                screen.save(&format!("chain-{name}-{theme_name}-{state}"), output);
            }
        }
    }
}

fn viewer(size: egui::Vec2) -> Clicker {
    let mut clicker = Clicker::new(size);
    clicker.frame(Vec::new(), &mut |_| {});
    clicker
}

#[test]
fn the_table_routes_drafts_by_side_and_can_instead_build_a_review() {
    let s = fixture();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(1150., 590.));
    let mut actions = Vec::new();
    let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
    view.frame(Vec::new(), &mut frame);
    let ask = price(s.quotes[&31].data[Column::Ask].unwrap().value);
    let bid = price(s.quotes[&32].data[Column::Bid].unwrap().value);
    view.click_text(&ask, &mut frame);
    view.click_text(&bid, &mut frame);
    view.click_text(tr!("Strategy"), &mut frame);
    view.click_text(&ask, &mut frame);
    view.click_text(&bid, &mut frame);
    view.click_text(tr!("Review combo"), &mut frame);
    view.click(tr!("Clear"), &mut frame);
    assert!(page.selection.basket.legs().is_empty());
    let [
        Action::Prefill(buy),
        Action::Prefill(sell),
        Action::ReviewCombo { legs, net },
    ] = actions.as_slice()
    else {
        panic!("{actions:?}")
    };
    assert_eq!((buy.leg.contract.id, buy.leg.quantity), (31, 1));
    assert_eq!((sell.leg.contract.id, sell.leg.quantity), (32, -1));
    assert_eq!(legs, &[buy.clone(), sell.clone()]);
    assert!((net.ask - (buy.price.value - sell.price.value)).abs() < 1e-8);
}

fn press_at(at: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn changing_the_ask_during_a_click_cannot_prepare_an_unseen_price() {
    let mut s = fixture();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(650., 420.));
    let mut actions = vec![];
    let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
    view.frame(Vec::new(), &mut frame);
    let ask = s.quotes[&31].data[Column::Ask].unwrap();
    let pos = view.rects_of(&price(ask.value))[0].center();
    view.frame(vec![egui::Event::PointerMoved(pos)], &mut frame);
    view.frame(vec![press_at(pos, true)], &mut frame);
    s.quotes.get_mut(&31).unwrap().data[Column::Ask] = Figure::received(ask.value + 0.05, NOW);
    view.frame(vec![press_at(pos, false)], &mut |ui| {
        actions.extend(page.show(ui, &s))
    });
    assert!(actions.is_empty());
}

#[test]
fn keyboard_scroll_center_and_pause_change_what_the_panel_requests() {
    let s = fixture();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(320., 220.));
    let mut frame = |ui: &mut Ui| {
        page.show(ui, &s);
    };
    view.frame(Vec::new(), &mut frame);
    let pos = view.rects_of("100.00")[0].center();
    view.frame(vec![egui::Event::PointerMoved(pos)], &mut frame);
    let start = page.range.start;
    view.press_key(Key::ArrowDown, &mut |ui| {
        page.show(ui, &s);
    });
    assert_eq!(page.range.start, start + 1);
    view.press_key(Key::ArrowUp, &mut |ui| {
        page.show(ui, &s);
    });
    assert_eq!(page.range.start, start);
    view.press_key(Key::ArrowUp, &mut |ui| {
        page.show(ui, &s);
    });
    view.press_key(Key::C, &mut |ui| {
        page.show(ui, &s);
    });
    assert_eq!(page.range.start, start);
    view.press_key(Key::Space, &mut |ui| {
        page.show(ui, &s);
    });
    assert_eq!(*page.wants(), Demand::default());
    view.press_key(Key::Space, &mut |ui| {
        page.show(ui, &s);
    });
    assert_eq!(page.wants().quotes[0].id, 31);
    view.click_text(tr!("Puts"), &mut |ui| {
        page.show(ui, &s);
    });
    assert_eq!(page.wants().quotes[0].id, 32);
}

#[test]
fn filters_select_the_requested_chain_and_real_contracts() {
    let s = fixture();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(1150., 590.));
    let mut frame = |ui: &mut Ui| {
        page.show(ui, &s);
    };
    view.frame(Vec::new(), &mut frame);
    view.click_text(&words::expiry(&s, &s.expiries[0]), &mut frame);
    assert!(view.popup_open());
    let day = s.expiries[1].day;
    view.click_top_text(&kit::time_text::date_text(day * 86_400_000), &mut frame);
    view.click_text(&tr!("Strikes {value}", value = 10), &mut frame);
    view.click_top_text("6", &mut frame);
    assert_eq!(page.wants().expiry.as_ref().unwrap().day, day);
    assert_eq!(page.wants().quotes.len(), 12);
    assert!(page.wants().quotes.iter().all(|c| c.expiry.day == day));
    let mut frame = |ui: &mut Ui| {
        page.show(ui, &s);
    };
    view.click_text(tr!("Columns"), &mut frame);
    view.click_top_text(words::column(Column::BreakEven), &mut frame);
    assert!(page.selection.columns.contains(&Column::BreakEven));
    let mut frame = |ui: &mut Ui| {
        page.show(ui, &s);
    };
    if view.popup_open() {
        view.press_key(Key::Escape, &mut frame);
    }
    view.click_text("SMART", &mut frame);
    view.click_top_text("CBOE · TEST × 100", &mut frame);
    assert_eq!(page.wants().expiry.as_ref(), s.expiries.last());
    assert!(page.wants().quotes.is_empty());
}

#[test]
#[ignore = "writes opened option picker menus under DEGENVIEW_GALLERY_DIR"]
fn menu_gallery() {
    let s = fixture();
    for (name, size) in [("slot", vec2(320., 220.)), ("full", vec2(1100., 575.))] {
        for menu in [
            "expiry", "strikes", "exchange", "columns", "strategy", "filters",
        ] {
            if menu == "filters" && name != "slot" {
                continue;
            }
            let mut page = OptionChain::default();
            page.selection.builder = menu == "strategy";
            let mut view = viewer(size);
            let mut frame = |ui: &mut Ui| {
                page.show(ui, &s);
            };
            view.frame(Vec::new(), &mut frame);
            match menu {
                "expiry" => view.click_text(&words::expiry(&s, &s.expiries[0]), &mut frame),
                "filters" => view.click_text(tr!("Filters"), &mut frame),
                "strikes" | "exchange" | "columns" if name == "slot" => {
                    view.click_text(tr!("Filters"), &mut frame);
                    view.click_top_text(
                        match menu {
                            "strikes" => tr!("Strikes"),
                            "exchange" => tr!("Exchange"),
                            _ => tr!("Columns"),
                        },
                        &mut frame,
                    );
                }
                "strikes" => view.click_text(&tr!("Strikes {value}", value = 10), &mut frame),
                "exchange" => view.click_text("SMART", &mut frame),
                "columns" => view.click(tr!("Columns"), &mut frame),
                _ => view.click_text(tr!("Custom"), &mut frame),
            }
            assert!(view.popup_open(), "{name} {menu}");
            view.save(&format!("options-menu-{name}-{menu}"), &mut frame);
        }
    }
}

fn scroll_columns(view: &mut Clicker, frame: &mut impl FnMut(&mut Ui)) {
    let at = view
        .rects_of(words::column(Column::Volume))
        .last()
        .unwrap()
        .center();
    view.frame(
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0., -600.),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
                source: egui::MouseWheelSource::Unknown,
            },
        ],
        frame,
    );
    for _ in 0..8 {
        view.frame(vec![], frame);
    }
}

#[test]
fn compact_filters_change_the_same_strikes_route_and_columns() {
    for filter in [tr!("Strikes"), tr!("Exchange"), tr!("Columns")] {
        let s = fixture();
        let mut page = OptionChain::default();
        let mut view = viewer(vec2(320., 220.));
        let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
        view.frame(vec![], &mut frame);
        view.click_text(tr!("Filters"), &mut frame);
        view.click_top_text(filter, &mut frame);
        view.click_top_text(tr!("Back"), &mut frame);
        view.click_top_text(filter, &mut frame);
        if filter == tr!("Strikes") {
            view.click_top_text("6", &mut frame);
            assert_eq!(page.selection.strikes, Some(6));
        } else if filter == tr!("Exchange") {
            view.click_top_text("CBOE · TEST × 100", &mut frame);
            assert_eq!(page.wants().expiry.as_ref(), s.expiries.last());
            assert!(page.wants().quotes.is_empty());
        } else {
            view.click_top_text(words::column(Column::Volume), &mut frame);
            scroll_columns(&mut view, &mut frame);
            view.click_top_text(words::column(Column::Time), &mut frame);
            assert!(page.selection.columns.contains(&Column::Volume));
            assert!(page.selection.columns.contains(&Column::Time));
            assert_eq!(page.selection.first, None);
            let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
            view.click_top_text(tr!("Reset"), &mut frame);
            assert!(page.selection.columns.is_empty());
        }
    }
}
