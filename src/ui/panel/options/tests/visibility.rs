use super::*;

#[test]
fn each_clip_owns_only_what_can_be_seen() {
    let s = fixture();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(1100., 610.));
    view.frame(vec![], &mut |ui| {
        page.show(ui, &s);
    });
    assert!(page.wants().quotes.iter().any(|c| c.right == Right::Put));
    let mut slot = viewer(vec2(320., 220.));
    let mut reference = OptionChain::default();
    slot.frame(vec![], &mut |ui| {
        reference.show(ui, &s);
    });
    for origin in [vec2(0., 0.), vec2(170., 152.), vec2(780., 390.)] {
        view.frame(vec![], &mut |ui| {
            let area = Rect::from_min_size(ui.max_rect().min + origin, vec2(320., 220.));
            ui.set_clip_rect(area);
            assert!(page.show(ui, &s).is_empty());
        });
        assert_eq!(page.wants().quotes.len(), reference.wants().quotes.len());
        assert_eq!(page.wants(), reference.wants());
    }
    view.frame(vec![], &mut |ui| {
        ui.set_clip_rect(Rect::NOTHING);
        assert!(page.show(ui, &s).is_empty());
    });
    assert_eq!(*page.wants(), Demand::default());
}

#[test]
fn a_hidden_frame_ends_a_double_click() {
    let s = fixture();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(1100., 610.));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    // Each test frame advances by 100 ms. Allow a frame for hiding and one for restoring.
    view.frame(vec![], &mut |ui| {
        ui.ctx()
            .options_mut(|o| o.input_options.max_double_click_delay = 1.);
        frame(ui);
    });
    let at = view.rects_of(&price(100.))[0].left_center();
    view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
    view.frame(vec![press_at(at, true)], &mut frame);
    view.frame(vec![press_at(at, false)], &mut frame);
    view.frame(vec![], &mut |ui| {
        ui.set_clip_rect(Rect::NOTHING);
        frame(ui);
    });
    view.frame(vec![], &mut frame);
    view.frame(vec![press_at(at, true)], &mut frame);
    view.frame(vec![press_at(at, false)], &mut frame);
}

#[test]
fn open_pickers_stop_following_an_unavailable_chain() {
    for trigger in ["expiry", "preset", "account", "privacy", "asleep", "pause"] {
        let mut s = fixture();
        let mut page = strategy(&s, Strategy::IronCondor);
        page.selection.first = Some(6);
        let mut view = viewer(vec2(1100., 610.));
        let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
        view.frame(vec![], &mut frame);
        let label = if trigger == "expiry" {
            words::expiry(&s, &s.expiries[0])
        } else {
            words::strategy(Strategy::IronCondor).to_owned()
        };
        view.click_text(&label, &mut frame);
        assert!(view.popup_open());
        match trigger {
            "account" => {
                s.generation += 1;
            }
            "asleep" => s.state = State::Asleep,
            "pause" => page.selection.paused = true,
            "privacy" => {
                s.masked = true;
            }
            _ => s.state = State::Lost("offline".into()),
        }
        view.frame(vec![], &mut |ui| assert!(page.show(ui, &s).is_empty()));
        assert!(!view.popup_open(), "{trigger}");
        if trigger == "expiry" || trigger == "asleep" {
            let symbol = view
                .words()
                .into_iter()
                .find(|w| w.starts_with("TEST "))
                .unwrap();
            view.click_text(&symbol, &mut |ui| assert!(page.show(ui, &s).is_empty()));
            assert_eq!(page.selection.first, Some(6));
        }
        if s.masked || trigger == "account" {
            assert!(!view.words().contains(&label));
            assert_eq!(page.wants().focused, 0);
        }
        assert_eq!(
            page.selection.basket.legs().len(),
            if trigger == "account" { 0 } else { 4 }
        );
    }
}

#[test]
fn an_invisible_strategy_cannot_accept_a_leg() {
    let s = fixture();
    let mut page = OptionChain::default();
    page.selection.builder = true;
    let mut view = viewer(vec2(320., 145.));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    let ask = price(s.quotes[&31].data[Column::Ask].unwrap().value);
    view.click_text(&ask, &mut frame);
    assert!(page.selection.basket.legs().is_empty());
}

#[test]
fn switching_expiry_chips_and_routes_preserves_the_selected_series_and_day() {
    let mut s = fixture();
    let requested = s.expiries[2].clone();
    let mut routed = s.expiries.last().unwrap().clone();
    routed.day = requested.day;
    let mut dates = s.expiries.to_vec();
    dates.push(routed.clone());
    dates.reverse();
    s.expiries = dates.into();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(1170., 540.));
    for index in [2, 3, 1, 0, 2] {
        let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
        view.frame(vec![], &mut frame);
        view.click_text(&words::expiry(&s, &s.expiries[index]), &mut frame);
        assert_eq!(page.wants().expiry.as_ref(), Some(&s.expiries[index]));
        assert!(
            page.wants()
                .quotes
                .iter()
                .all(|c| c.expiry == s.expiries[index])
        );
    }
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.click_text("SMART", &mut frame);
    view.click_top_text("CBOE · TEST × 100", &mut frame);
    assert_eq!(page.wants().expiry.as_ref(), Some(&routed));
    assert!(page.wants().quotes.is_empty());
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.click_text("CBOE", &mut frame);
    view.click_top_text("SMART · TEST × 100", &mut frame);
    assert_eq!(page.wants().expiry.as_ref(), Some(&requested));
    assert!(page.wants().quotes.iter().all(|c| c.expiry == requested));
}
