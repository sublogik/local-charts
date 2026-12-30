use super::*;

#[test]
fn a_press_stays_on_the_same_price_throughout_the_gesture() {
    for change in [
        "other", "move", "quote", "mode", "missing", "gap", "pause", "readonly", "account",
    ] {
        let mut s = fixture();
        let mut page = OptionChain::default();
        let mut view = viewer(vec2(900., 640.));
        let mut actions = Vec::new();
        let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
        view.frame(vec![], &mut frame);
        let ask = s.quotes[&31].data[Column::Ask].unwrap();
        let at = view.rects_of(&price(ask.value))[0].center();
        view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
        view.frame(vec![press_at(at, true)], &mut frame);
        let original = s.clone();
        match change {
            "move" => page.selection.first = Some(page.range.start + 1),
            "quote" => {
                s.quotes.get_mut(&31).unwrap().data[Column::Ask]
                    .as_mut()
                    .unwrap()
                    .value += 0.05
            }
            "mode" => page.selection.builder = true,
            "gap" => {
                let c = &s.chains[0];
                let mut rows = c.rows.clone();
                rows[15].call = None;
                s.chains[0] = Arc::new(Chain {
                    expiry: c.expiry.clone(),
                    at_ms: c.at_ms,
                    rows,
                });
            }
            "missing" => {
                s.quotes.remove(&31);
            }
            "pause" => page.selection.paused = true,
            "readonly" => s.state = State::ReadOnly("API".into()),
            "account" => s.generation += 1,
            _ => {
                s.quotes.remove(&1);
            }
        }
        s.revision += 1;
        view.frame(vec![], &mut |ui| actions.extend(page.show(ui, &s)));
        if change == "quote" {
            assert!(view.words().contains(&price(ask.value + 0.05)));
            assert!(!view.words().contains(&price(ask.value)));
        }
        page.selection.first = None;
        page.selection.builder = false;
        page.selection.paused = false;
        s = original;
        s.revision += 2;
        view.frame(vec![press_at(at, false)], &mut |ui| {
            actions.extend(page.show(ui, &s))
        });
        if change == "other" {
            let [Action::Prefill(seen)] = actions.as_slice() else {
                panic!("{actions:?}")
            };
            assert_eq!(seen.revision, s.revision);
            assert_eq!(seen.price, ask);
            assert_eq!(seen.leg.contract.id, 31);
        } else {
            assert!(actions.is_empty(), "{change}");
        }
        assert!(page.selection.basket.legs().is_empty());
    }
}

#[test]
fn two_strikes_in_the_same_pixel_are_not_a_double_click() {
    let s = fixture();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(320., 220.));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    let at = view.rects_of(&price(100.))[0].center();
    view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
    view.frame(vec![press_at(at, true)], &mut frame);
    view.frame(vec![press_at(at, false)], &mut frame);
    page.selection.first = Some(page.range.start + 1);
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    view.frame(vec![press_at(at, true), press_at(at, false)], &mut frame);
    assert!(view.rects_of(&price(101.))[0].contains(at));
}

#[test]
fn shortcuts_leave_the_focused_editor_alone() {
    let s = fixture();
    let mut view = viewer(vec2(320., 270.));
    let mut page = OptionChain::default();
    page.selection.sync(&s);
    page.selection.first = Some(14);
    let mut value = String::new();
    let mut frame = |ui: &mut Ui| {
        ui.text_edit_singleline(&mut value).request_focus();
        assert!(page.show(ui, &s).is_empty());
    };
    view.frame(vec![], &mut frame);
    let at = view.rects_of(&price(100.))[0].center();
    view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
    for key in [Key::ArrowDown, Key::C, Key::Space] {
        view.press_key(key, &mut frame);
    }
    assert_eq!(page.selection.first, Some(14));
    assert!(!page.selection.paused);
    assert!(!page.wants().quotes.is_empty());
}

#[test]
fn twelve_panels_have_independent_controls_in_one_window() {
    let s = fixture();
    let mut pages: [OptionChain; 12] = std::array::from_fn(|_| OptionChain::default());
    let mut view = viewer(vec2(1280., 660.));
    let mut frame = |ui: &mut Ui| {
        for (i, page) in pages.iter_mut().enumerate() {
            let at = ui.max_rect().min + vec2((i % 4) as f32 * 320., (i / 4) as f32 * 220.);
            let area = Rect::from_min_size(at, vec2(320., 220.));
            let mut slot = ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(area));
            assert!(page.show(&mut slot, &s).is_empty());
        }
    };
    view.frame(vec![], &mut frame);
    let switch = view.rects_of(tr!("Puts"));
    assert_eq!(switch.len(), 12);
    let at = switch
        .iter()
        .map(|r| r.center())
        .max_by(|a, b| (a.x + a.y).total_cmp(&(b.x + b.y)))
        .unwrap();
    view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
    view.frame(vec![press_at(at, true)], &mut frame);
    view.frame(vec![press_at(at, false)], &mut frame);
    let strike = view
        .rects_of(&price(100.))
        .into_iter()
        .map(|r| r.center())
        .max_by(|a, b| (a.x + a.y).total_cmp(&(b.x + b.y)))
        .unwrap();
    view.frame(vec![egui::Event::PointerMoved(strike)], &mut frame);
    view.press_key(Key::ArrowDown, &mut frame);
    for (i, page) in pages.iter().enumerate() {
        assert_eq!(page.selection.first.is_some(), i == 11);
        let expected = if i == 11 { Right::Put } else { Right::Call };
        assert!(!page.wants().quotes.is_empty());
        assert!(page.wants().quotes.iter().all(|c| c.right == expected));
    }
}

#[test]
fn only_executable_prices_and_a_listed_double_click_have_actions() {
    for gone in [false, true] {
        let mut s = fixture();
        let mut page = OptionChain::default();
        page.selection.sync(&s);
        if gone {
            // The chain may still be displayed while the catalog is reloading.
            s.expiries = Catalog::default();
            s.catalog_ms = None;
        }
        let mut view = viewer(vec2(320., 220.));
        let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
        view.frame(vec![], &mut frame);
        view.click_text(
            &number(
                Column::Delta,
                s.quotes[&31].data[Column::Delta].unwrap().value,
            ),
            &mut frame,
        );
        let at = view.rects_of(&price(100.))[0].center();
        view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
        view.frame(vec![press_at(at, true)], &mut frame);
        view.frame(vec![press_at(at, false)], &mut frame);
        if !gone {
            for _ in 0..5 {
                view.frame(vec![], &mut frame);
            }
        }
        view.frame(vec![press_at(at, true)], &mut frame);
        view.frame(vec![press_at(at, false)], &mut frame);
    }
}

#[test]
fn the_last_column_stays_enabled_and_reset_restores_the_defaults() {
    let s = fixture();
    let mut page = OptionChain::default();
    page.selection.columns = vec![Column::BreakEven];
    let mut view = viewer(vec2(1150., 590.));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    view.click_text(tr!("Columns"), &mut frame);
    view.click_top_text(words::column(Column::BreakEven), &mut frame);
    assert_eq!(page.selection.columns, [Column::BreakEven]);
    if !view.popup_open() {
        view.click_text(tr!("Columns"), &mut |ui| {
            page.show(ui, &s);
        });
    }
    view.click_top_text(tr!("Reset"), &mut |ui| {
        page.show(ui, &s);
    });
    assert!(page.selection.columns.is_empty());
    assert!(
        view.words()
            .contains(&words::column(Column::Bid).to_owned())
    );
}

#[test]
fn a_click_straddling_two_rows_is_not_a_price_choice() {
    for cross in [false, true] {
        let s = fixture();
        let mut page = OptionChain::default();
        let mut view = viewer(vec2(320., 220.));
        let mut actions = Vec::new();
        let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
        view.frame(vec![], &mut frame);
        let at =
            |id| view.rects_of(&price(s.quotes[&id].data[Column::Ask].unwrap().value))[0].center();
        let boundary = at(31).lerp(at(33), 0.5);
        let start = boundary - vec2(0., 2.);
        let end = if cross {
            boundary + vec2(0., 2.)
        } else {
            start
        };
        view.frame(vec![egui::Event::PointerMoved(start)], &mut frame);
        view.frame(
            vec![
                press_at(start, true),
                egui::Event::PointerMoved(end),
                press_at(end, false),
            ],
            &mut frame,
        );
        assert_eq!(actions.len(), usize::from(!cross), "{cross} {actions:?}");
    }
}
