use super::*;

#[test]
fn inert_prices_and_disabled_reviews_really_do_nothing() {
    for state in [
        State::Asleep,
        State::Lost("offline".into()),
        State::ReadOnly("restricted".into()),
        State::Loading,
        State::Ready,
    ] {
        let mut s = fixture();
        let canada = state == State::Ready;
        if canada {
            s.permission
                .values_mut()
                .for_each(|p| *p = Listing::Canadian);
        }
        let mut page = strategy(&s, Strategy::Vertical);
        let basket = page.selection.basket.clone();
        s.state = state;
        let mut view = viewer(vec2(320., 220.));
        let ask = price(s.quotes[&31].data[Column::Ask].unwrap().value);
        let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
        view.frame(vec![], &mut frame);
        if canada {
            assert!(
                view.words()
                    .contains(&words::reason(&s, Block::Canadian).to_string())
            );
        }
        view.click_text(&ask, &mut frame);
        view.click_text(tr!("Review combo"), &mut frame);
        assert_eq!(page.selection.basket, basket);
        if matches!(s.state, State::Asleep | State::Lost(_)) {
            assert_eq!(*page.wants(), Demand::default());
        }
    }
}

#[test]
fn double_click_links_the_selected_half_of_the_strike_and_lost_can_retry() {
    for side in [Right::Call, Right::Put] {
        let mut view = viewer(vec2(900., 480.));
        let mut page = OptionChain::default();
        let mut s = fixture();
        let mut actions = vec![];
        let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
        view.frame(vec![], &mut frame);
        let strike = view.rects_of(&price(100.))[0];
        let at = if side == Right::Call {
            strike.left_center()
        } else {
            strike.right_center()
        };
        view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
        for _ in 0..2 {
            view.frame(vec![press_at(at, true)], &mut frame);
            view.frame(vec![press_at(at, false)], &mut frame);
        }
        assert_eq!(
            actions,
            [Action::Open(
                s.chains[0].rows[15].contract(side).unwrap().clone()
            )]
        );
        s.state = State::Lost("Gateway".into());
        let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
        view.frame(vec![], &mut frame);
        view.click_text(tr!("Reconnect"), &mut frame);
        assert_eq!(actions.last(), Some(&Action::Reconnect));
    }
}

#[test]
fn review_checks_every_leg_even_if_the_new_net_is_identical() {
    for change in [
        "unrelated",
        "same net",
        "other side",
        "frozen",
        "account",
        "stale",
        "masked",
        "bounced",
    ] {
        let mut s = fixture();
        let mut page = strategy(&s, Strategy::Vertical);
        let before = page.selection.basket.clone();
        let mut view = viewer(vec2(900., 460.));
        let mut actions = vec![];
        let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
        view.frame(vec![], &mut frame);
        let at = view.rects_of(tr!("Review combo"))[0].center();
        view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
        view.frame(vec![press_at(at, true)], &mut frame);
        s.revision += 1;
        match change {
            "same net" => {
                for leg in before.legs() {
                    let q = s.quotes.get_mut(&leg.contract.id).unwrap();
                    for c in [Column::Bid, Column::Ask] {
                        q.data[c].as_mut().unwrap().at_ms += 1;
                    }
                }
            }
            "other side" => {
                s.quotes.get_mut(&31).unwrap().data[Column::Bid]
                    .as_mut()
                    .unwrap()
                    .value -= 0.01
            }
            "frozen" | "bounced" => {
                let saved = s.clone();
                let q = s.quotes.get_mut(&31).unwrap();
                if change == "frozen" {
                    q.feed = Feed::Frozen;
                } else {
                    q.data[Column::Ask].as_mut().unwrap().value += 0.01;
                }
                view.frame(vec![], &mut |ui| actions.extend(page.show(ui, &s)));
                s = saved;
            }
            "account" => s.generation += 1,
            "stale" => s.now_ms += 6000,
            "masked" => s.masked = true,
            _ => {
                s.quotes.remove(&1);
            }
        }
        view.frame(vec![press_at(at, false)], &mut |ui| {
            actions.extend(page.show(ui, &s))
        });
        if change == "unrelated" {
            assert_eq!(actions, [s.review(&before).unwrap()]);
        } else {
            assert!(actions.is_empty(), "{change}");
        }
        if change == "account" {
            assert!(page.selection.basket.legs().is_empty());
        }
    }
}

#[test]
fn compact_leg_picker_edits_and_removes_the_correct_contract() {
    let s = fixture();
    let mut page = strategy(&s, Strategy::IronCondor);
    let mut view = viewer(vec2(320., 220.));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    let first = view
        .words()
        .into_iter()
        .find(|w| w.ends_with("98P"))
        .unwrap();
    view.click_text(&first, &mut frame);
    let last = view
        .words()
        .into_iter()
        .find(|w| w.ends_with("102C"))
        .unwrap();
    view.click_top_text(&last, &mut frame);
    page = OptionChain::wake(page.sleep(&s));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    view.click(tr!("Increase ratio"), &mut frame);
    assert_eq!(page.selection.basket.legs()[3].quantity, 2);
    assert_eq!(page.selection.basket.legs()[0].quantity, 1);
    view.click(tr!("Remove"), &mut |ui| {
        page.show(ui, &s);
    });
    assert_eq!(page.selection.basket.legs().len(), 3);
    assert!(
        page.selection
            .basket
            .legs()
            .iter()
            .all(|l| l.contract.strike != 102.)
    );
    assert_eq!(page.wants().focused, 3);
}

#[test]
fn a_pending_calendar_load_cannot_replace_a_new_manual_leg() {
    for click in [true, false] {
        let mut s = fixture();
        let back = s.chains.remove(1);
        let mut page = strategy(&s, Strategy::Calendar);
        let mut view = viewer(vec2(900., 480.));
        view.frame(vec![], &mut |ui| {
            page.show(ui, &s);
        });
        assert_eq!(page.wants().calendar.as_ref(), Some(&back.expiry));
        if click {
            let ask = price(s.quotes[&31].data[Column::Ask].unwrap().value);
            view.click_text(&ask, &mut |ui| {
                page.show(ui, &s);
            });
        }
        s.chains.push(back);
        view.frame(vec![], &mut |ui| {
            page.show(ui, &s);
        });
        let legs = page.selection.basket.legs();
        assert_eq!(legs.len(), if click { 1 } else { 2 });
        assert_eq!(legs[0].quantity, if click { 1 } else { -1 });
        assert!(page.wants().calendar.is_none());
        assert_eq!(page.wants().focused, legs.len());
    }
}

#[test]
fn losing_the_connection_while_paused_keeps_a_read_only_slice_on_resume() {
    let mut s = fixture();
    let mut page = OptionChain::default();
    page.selection.sync(&s);
    page.selection.first = Some(21);
    let mut view = viewer(vec2(320., 220.));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    view.click(tr!("Pause"), &mut frame);
    let kept = page.sleep(&s);
    assert!(!kept.frame.quotes.is_empty());
    page = OptionChain::wake(kept);
    let mut offline = Snapshot::loading(s.underlying.clone(), s.today, NOW + 10_000, s.generation);
    offline.state = State::Lost("outage".into());
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &offline).is_empty());
    view.frame(vec![], &mut frame);
    assert!(view.words().contains(&price(106.)));
    view.click(tr!("Resume"), &mut frame);
    assert_eq!(*page.wants(), Demand::default());
    offline.state = State::Loading;
    view.frame(vec![], &mut |ui| {
        page.show(ui, &offline);
    });
    assert!(
        view.words()
            .contains(&tr!("Snapshot · {time}", time = clock(s.confirmed_ms)))
    );
    assert_eq!(page.wants().quotes[0].strike, 106.);
    s.now_ms += 12_000;
    view.frame(vec![], &mut |ui| {
        page.show(ui, &s);
    });
    assert_eq!(page.wants().quotes[0].strike, 106.);
    assert_eq!(page.selection.first, Some(21));
}

#[test]
#[ignore = "writes the compact leg picker and locale examples under DEGENVIEW_GALLERY_DIR"]
fn leg_and_language_gallery() {
    use crate::i18n::{Locale, with_locale};
    let s = fixture();
    for locale in Locale::all() {
        with_locale(locale, || {
            assert_eq!(OptionChain::title(), tr!("Option chain"));
            let mut view = viewer(vec2(320., 220.));
            let mut page = strategy(&s, Strategy::IronCondor);
            let mut frame = |ui: &mut Ui| {
                page.show(ui, &s);
            };
            view.frame(vec![], &mut frame);
            view.save(&format!("options-lang-{}", locale.tag()), &mut frame);
            if locale == Locale::ENGLISH {
                let first = view
                    .words()
                    .into_iter()
                    .find(|w| w.ends_with("98P"))
                    .unwrap();
                view.click_text(&first, &mut frame);
                assert!(view.popup_open());
                view.save("options-legs", &mut frame);
            }
        })
    }
}

#[test]
fn a_failed_preset_does_not_silently_review_the_old_strategy() {
    let mut s = fixture();
    let mut page = strategy(&s, Strategy::Vertical);
    let before = page.selection.basket.clone();
    s.spot = None;
    let mut view = viewer(vec2(900., 480.));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    view.click_text(words::strategy(Strategy::Vertical), &mut frame);
    view.click_top_text(words::strategy(Strategy::Straddle), &mut frame);
    assert!(
        view.words()
            .contains(&tr!("These legs are not listed.").to_owned())
    );
    view.click_text(tr!("Review combo"), &mut frame);
    assert_eq!(page.selection.basket, before);
}

#[test]
fn masking_hides_positions_and_the_strategy_without_discarding_the_legs() {
    let mut s = fixture();
    let mut page = strategy(&s, Strategy::Vertical);
    let mut view = viewer(vec2(900., 480.));
    for masked in [false, true, false] {
        s.masked = masked;
        let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
        view.frame(vec![], &mut frame);
        let at = view.rects_of(&price(100.))[0].left_center();
        view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
        for _ in 0..10 {
            view.frame(vec![], &mut frame);
        }
        let text = view.words();
        assert_eq!(
            text.contains(&tr!("Unprotected short option").to_owned()),
            !masked,
            "{text:?}"
        );
        assert_eq!(
            text.contains(&words::strategy(Strategy::Vertical).to_owned()),
            !masked
        );
        assert_eq!(text.iter().any(|w| w.ends_with("100C")), !masked);
        assert_eq!(text.iter().any(|w| w.starts_with("Net ")), !masked);
        assert_eq!(page.selection.basket.legs().len(), 2);
    }
}

#[test]
fn a_tick_arriving_with_the_press_cannot_change_what_the_user_picked() {
    for review in [false, true] {
        for case in [
            "unchanged",
            "price",
            "time",
            "replaced",
            "read-only",
            "listing",
            "opposite",
            "mode",
            "unrelated",
        ] {
            let mut s = fixture();
            let mut page = if review {
                strategy(&s, Strategy::Vertical)
            } else {
                OptionChain::default()
            };
            let mut view = viewer(vec2(1000., 600.));
            let mut actions = vec![];
            if case == "listing" {
                s.permission.remove(&31);
            }
            if case == "opposite" {
                s.quotes.get_mut(&31).unwrap().data[Column::Bid]
                    .as_mut()
                    .unwrap()
                    .at_ms -= 6000;
            }
            if case == "read-only" {
                s.state = State::ReadOnly("API".into());
            }
            let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
            view.frame(vec![], &mut frame);
            let ask = price(s.quotes[&31].data[Column::Ask].unwrap().value);
            let at = if review {
                view.rects_of(tr!("Review combo"))[0]
            } else {
                view.rects_of(&ask)[0]
            }
            .center();
            view.frame(vec![egui::Event::PointerMoved(at)], &mut frame);
            s.revision += 1;
            let q = s.quotes.get_mut(&31).unwrap();
            match case {
                "price" => q.data[Column::Ask].as_mut().unwrap().value += 0.05,
                "time" => q.data[Column::Ask].as_mut().unwrap().at_ms += 1,
                "replaced" if !review => page.selection.first = Some(page.range.start + 1),
                "replaced" => page
                    .builder
                    .choose(&mut page.selection, &s, Strategy::Straddle),
                "read-only" => s.state = State::Ready,
                "mode" => page.selection.builder = !page.selection.builder,
                "listing" => {
                    s.permission.insert(31, Listing::Cleared);
                }
                "opposite" => q.data[Column::Bid].as_mut().unwrap().at_ms += 6000,
                "unrelated" => q.data[Column::Volume].as_mut().unwrap().value += 1.,
                _ => {}
            }
            let mut frame = |ui: &mut Ui| actions.extend(page.show(ui, &s));
            view.frame(vec![press_at(at, true)], &mut frame);
            view.frame(vec![press_at(at, false)], &mut frame);
            if case == "mode" && !review {
                assert!(page.selection.basket.legs().is_empty());
            }
            assert_eq!(
                actions.len(),
                usize::from(matches!(case, "unchanged" | "unrelated")),
                "review={review}, {case}"
            );
        }
    }
}
