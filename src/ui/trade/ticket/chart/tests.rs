use super::super::tests::{Rig, Surface, key, pointer, working};
use super::*;
use crate::model::ticket::fixtures::*;
use egui::{Event, Modifiers, Pos2};

fn label(r: &Rig, needle: &str) -> String {
    r.words()
        .into_iter()
        .find(|w| w.contains(needle))
        .unwrap_or_else(|| panic!("No {needle} in {:?}", r.words()))
}

fn drag(r: &mut Rig, at: Pos2, dy: f32, linked: bool) -> Vec<Action> {
    let mut press = pointer(at, true);
    if linked && let Event::PointerButton { modifiers, .. } = &mut press {
        modifiers.shift = true;
    }
    assert!(r.frame(vec![Event::PointerMoved(at)]).is_empty());
    assert!(r.frame(vec![press]).is_empty());
    let end = at + vec2(0., dy);
    assert!(r.frame(vec![Event::PointerMoved(end)]).is_empty());
    r.frame(vec![pointer(end, false)])
}

#[test]
fn a_ghost_moves_only_the_intended_levels_and_opens_the_exact_row() {
    for mode in 0..3 {
        let mut r = Rig::new(Surface::Chart, 620., 362.);
        r.order(bracket());
        r.ticket.drag_on_chart = true;
        if mode == 2 {
            r.ticket.draft.targets[0].fields.limit = "126.505".into();
        }
        let before = r.ticket.draft.clone();
        r.settle();
        let entry = r.at(&label(&r, "DRAFT Entry"));
        assert!(drag(&mut r, entry, -20., mode != 0).is_empty());
        let mut expected = before;
        if mode != 2 {
            expected.fields.limit = "123.4".into();
        }
        if mode == 1 {
            for (step, price) in expected.targets.iter_mut().zip(["128.5", "131", "134.75"]) {
                step.fields.limit = price.into();
            }
            expected.stops[0].fields.trigger = "119.5".into();
        }
        assert_eq!(r.ticket.draft, expected);
        if mode == 2 {
            assert_eq!(r.ticket.notice, Some(Issue::Tick));
        }
        r.settle();
        let l = label(&r, "DRAFT TP2");
        assert!(matches!(&r.click(&l)[..], [Action::OpenTicket]));
        assert_eq!(r.ticket.form.focus, Some(Role::Target(2)));
    }
}

pub(crate) fn trailing(s: &mut Snapshot) {
    let stop = |id, plan, price: &str, qty: &str| {
        let t = order(s, id, Role::Stop(1), Kind::Stop, price);
        Working {
            terms: Terms {
                kind: Kind::TrailLimit,
                trail: Some(n("3")),
                offset: Some(n("0.10")),
                ..t.terms
            },
            plan: Some(plan),
            total: n(qty),
            ..t
        }
    };
    let orders = vec![
        stop(12, 9, "117.5", "40"),
        stop(13, 9, "116.5", "60"),
        stop(14, 10, "110", "32"),
    ];
    Arc::make_mut(&mut s.book).orders = orders.into();
}

#[test]
fn a_trailing_range_proposes_every_slice_from_only_that_plan() {
    let mut r = Rig::new(Surface::Chart, 690., 362.);
    trailing(&mut r.s);
    r.settle();
    let range = label(&r, "116.5–117.5");
    assert!(range.contains("100"));
    assert_eq!(r.words().iter().filter(|v| v.contains("SL1")).count(), 2);
    assert!(
        matches!(&r.click(&range)[..],[Action::Edit{order,linked,..}] if order.permanent_id==13 && linked.len()==1 && linked[0].permanent_id==12)
    );
    r.settle();
    let at = r.at(&range);
    let actions = drag(&mut r, at, -10., false);
    let [
        Action::Change {
            before,
            after,
            linked,
            ..
        },
    ] = &actions[..]
    else {
        panic!("missing change")
    };
    assert_eq!(before.permanent_id, 13);
    assert_eq!(after.trigger, Some(n("117.5")));
    assert_eq!(after.trail, Some(n("2")));
    assert_eq!(after.offset, Some(n("0.1")));
    assert_eq!(linked.len(), 1);
    assert_eq!(linked[0].0.permanent_id, 12);
    assert_eq!(linked[0].1.trigger, Some(n("118.5")));
    assert_eq!(linked[0].1.trail, Some(n("2")));
    assert_eq!(r.s.book.orders[1].terms.trigger, Some(n("116.5")));
    Arc::make_mut(&mut r.s.book)
        .orders
        .update(|v| v[0].terms.trail = Some(n("0.5")));
    r.settle();
    assert!(
        drag(&mut r, at, -10., false).is_empty(),
        "a range is all or nothing"
    );
    assert_eq!(r.ticket.notice, Some(Issue::Tick));
}

#[test]
fn unresolved_entries_keep_a_read_path_even_without_a_price_or_visible_lines() {
    let mut r = Rig::new(Surface::Chart, 320., 220.);
    working(&mut r.s);
    let b = Arc::make_mut(&mut r.s.book);
    b.orders.update(|rows| {
        let o = &mut rows[2];
        o.terms.kind = Kind::Market;
        o.terms.limit = None;
        o.status = Status::Unconfirmed;
    });
    for enabled in [true, false] {
        r.ticket.visibility.enabled = enabled;
        r.ticket.visibility.entries = false;
        r.settle();
        let check = label(&r, "Unconfirmed");
        assert!(matches!(&r.click(&check)[..],[Action::Check(b)] if b.identity==r.s.book.identity));
    }
    r.s.state = State::Lost("Disconnected".into());
    r.settle();
    assert!(r.words().iter().all(|s| !s.contains("Check")));
    r.s.privacy = true;
    r.settle();
    assert!(r.words().is_empty());
}

#[test]
fn price_line_words_distinguish_closing_a_position_from_requesting_a_cancel() {
    for (width, close, cancel) in [
        (235., "Close", "Cancel"),
        (720., "Close position", "Cancel order"),
    ] {
        let mut r = Rig::new(Surface::Chart, width, 362.);
        working(&mut r.s);
        r.settle();
        assert!(
            matches!(r.click(close).as_slice(), [Action::ClosePosition(b)] if b.identity == r.s.book.identity)
        );
        r.settle();
        assert!(r.click(cancel).is_empty());
        assert!(
            r.ticket
                .overlay
                .cancel
                .as_ref()
                .is_some_and(|(_, order, chart)| *chart && order.owner)
        );
        r.s.synthetic = true;
        r.settle();
        assert!(r.ticket.overlay.cancel.is_none());
        assert!(!r.words().iter().any(|t| t == close || t == cancel));
    }
}

#[test]
fn chart_layout_work_scales_with_visible_levels() {
    // Let the headless screen finish its initial 2x to 1x DPI change.
    let mut r = Rig::new(Surface::Dialog, 320., 220.);
    r.settle();
    r.surface = Surface::Chart;
    working(&mut r.s);
    let template = r.s.book.orders[3].clone();
    let mut entries = r.s.book.orders.to_vec();
    entries.extend((1..=5000).map(|id| Working {
        permanent_id: id + 50,
        terms: Terms {
            limit: Some(Number::from(1000 + id)),
            ..template.terms
        },
        ..template.clone()
    }));
    Arc::make_mut(&mut r.s.book).orders = entries.into();
    r.settle();
    let n = r.ticket.overlay.captions.prepared;
    assert_eq!(n, 5);
    r.s.now += 100;
    Arc::make_mut(&mut r.s.book).complete_at = r.s.now;
    r.settle();
    assert_eq!(r.ticket.overlay.captions.prepared, n);
    Arc::make_mut(&mut r.s.book)
        .orders
        .update(|v| v[0].filled = Number::ONE);
    r.settle();
    assert_eq!(r.ticket.overlay.captions.prepared, n + 1);
}

#[test]
fn chart_menu_keeps_the_clicked_price_and_never_opens_on_a_forbidden_contract() {
    for mode in 0..5 {
        let mut r = Rig::new(Surface::Chart, 540., 395.);
        r.settle();
        let at = pos2(51., 40.);
        for pressed in [true, false] {
            r.frame(vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button: PointerButton::Secondary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        match mode {
            1 => r.s.synthetic = true,
            2 => r.s.replay = true,
            3 => Arc::make_mut(&mut r.s.market).contract.listing = Listing::Canadian,
            4 => Arc::make_mut(&mut r.s.market).proof.live = false,
            _ => (),
        }
        r.settle();
        if mode == 3 {
            assert!(r.ticket.overlay.context.is_none());
            continue;
        }
        let item = label(&r, "Sell Stop @ 122.06");
        let out = r.click(&item);
        if mode == 0 {
            assert!(matches!(&out[..], [Action::OpenTicket]));
            assert_eq!(r.ticket.draft.side, Side::Sell);
            assert_eq!(r.ticket.draft.fields.kind, Kind::Stop);
            assert_eq!(r.ticket.draft.fields.trigger, "122.06");
        } else {
            assert!(out.is_empty());
        }
        r.frame(vec![key(Key::Escape, true)]);
        r.settle();
        assert!(r.ticket.overlay.context.is_none());
    }
}

#[test]
fn chart_controls_keep_local_choices_separate_from_an_all_charts_request() {
    let mut r = Rig::new(Surface::Eye, 480., 540.);
    r.settle();
    r.click("Eye");
    r.settle();
    assert!(r.click("Past trades").is_empty());
    assert!(r.ticket.wants(&r.s).unwrap().trades);
    r.settle();
    if !r.words().iter().any(|w| w == "Quick buttons") {
        r.click("Eye");
        r.settle();
    }
    assert!(r.click("Quick buttons").is_empty());
    assert!(!r.ticket.visibility.quick);
    r.settle();
    if !r.words().iter().any(|w| w == "Quick buttons") {
        r.click("Eye");
        r.settle();
    }
    assert!(matches!(
        &r.click("Show quick buttons on all charts")[..],
        [Action::ShowQuickEverywhere(true)]
    ));
    assert!(r.ticket.visibility.quick);
}

#[test]
fn hiding_the_selected_layer_or_escape_ends_pointer_capture_immediately() {
    for case in 0..4 {
        let mut r = Rig::new(Surface::Chart, 620., 362.);
        working(&mut r.s);
        if case == 2 {
            r.order(bracket());
            r.ticket.drag_on_chart = true;
        }
        r.settle();
        let at = r.at(&label(&r, if case == 2 { "DRAFT Entry" } else { "TP1" }));
        r.press(at);
        assert!(r.ticket.overlay.drag.is_some());
        let events = match case {
            0 => vec![key(Key::Escape, true)],
            1 => {
                r.ticket.visibility.targets = false;
                vec![]
            }
            2 => {
                r.ticket.visibility.enabled = false;
                vec![]
            }
            _ => {
                r.s.state = State::ReadOnly("Read only".into());
                vec![]
            }
        };
        assert!(r.frame(events).is_empty());
        assert!(r.ticket.overlay.drag.is_none(), "drag survived {case}");
        assert!(r.frame(vec![pointer(at, false)]).is_empty());
    }
}

#[test]
fn existing_exits_never_draw_an_unrelated_draft_entry() {
    let mut r = Rig::new(Surface::Chart, 670., 380.);
    r.ticket.load(
        &r.s,
        Draft {
            existing: true,
            method: Method::Existing,
            ..bracket()
        },
    );
    r.ticket.drag_on_chart = true;
    r.settle();
    let words = r.words().join(" ");
    assert!(
        words.contains("DRAFT TP1") && !words.contains("DRAFT Entry"),
        "{words}"
    );
}
