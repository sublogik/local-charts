use super::tests::{Rig, Surface, working};
use super::*;
use crate::model::ticket::fixtures::*;
use egui::pos2;
use std::time::{Duration, Instant};

fn many_orders() -> Rig {
    let mut rig = Rig::new(Surface::Panel, 360., 560.);
    working(&mut rig.s);
    let template = rig.s.book.orders[3].clone();
    Arc::make_mut(&mut rig.s.book).orders = (0..5000)
        .map(|i| Working {
            permanent_id: 10 + i,
            total: Number::from(1000 + i),
            ..template.clone()
        })
        .collect();
    rig.ticket.initialized = true;
    rig.ticket.mode = Mode::Open;
    rig
}

#[test]
fn opening_a_large_book_prepares_only_visible_rows_and_reuses_unchanged_layouts() {
    let mut rig = many_orders();
    rig.settle();
    let initial = rig.ticket.rows.prepared;
    assert!((1..30).contains(&initial));
    assert!(rig.words().join(" ").contains("1000"));
    rig.settle();
    assert_eq!(rig.ticket.rows.prepared, initial);
    let b = Arc::make_mut(&mut rig.s.book);
    b.orders.update(|v| v[1].filled = Number::TEN);
    rig.settle();
    assert_eq!(rig.ticket.rows.prepared, initial + 1);
    rig.scroll(pos2(120., 320.), -1400.);
    assert!(rig.ticket.rows.visible().next().unwrap().permanent_id > 20);
    assert!(rig.ticket.rows.prepared < 90);
    let first = rig.ticket.rows.visible().next().unwrap().clone();
    let kept = rig.ticket.sleep(&rig.s);
    assert!(kept.bytes() < 256 * 1024);
    rig.ticket = Ticket::wake(kept);
    assert!(rig.frame(vec![]).is_empty());
    let words = rig.words().join(" ");
    assert!(
        words.contains("Snapshot") && words.contains(&first.total.to_string()),
        "{words}"
    );
    rig.settle();
    assert_eq!(
        rig.ticket.rows.visible().next().unwrap().permanent_id,
        first.permanent_id
    );
}

#[test]
fn waking_shows_the_last_snapshot_but_needs_a_new_acceptance_for_the_same_draft() {
    let mut rig = Rig::new(Surface::Sidebar, 315., 700.);
    rig.open(bracket());
    rig.ticket.armed = true;
    rig.ticket.drag_on_chart = true;
    rig.ticket.quick.quantity = "25".into();
    let kept = rig.ticket.sleep(&rig.s);
    assert!(kept.bytes() < 256 * 1024);
    rig.ticket = Ticket::wake(kept);
    rig.s.state = State::Loading;
    rig.settle();
    assert!(rig.words().join(" ").contains("Snapshot"));
    assert!(!rig.ticket.armed && !rig.ticket.drag_on_chart && rig.ticket.review.is_none());
    rig.s.state = State::Ready;
    rig.settle();
    assert_eq!(rig.ticket.draft, bracket());
    assert_eq!(rig.ticket.quick.quantity, "25");
    assert!(rig.click("Review Buy 100 SAMP").is_empty());
    let p = rig.s.reply.as_ref().unwrap().clone();
    rig.ticket.open(&rig.s, p.clone(), p.request.clone());
    assert_eq!(rig.ticket.notice, Some(Issue::Stale));
    assert!(rig.ticket.review.is_none());
    rig.ticket.notice = None;
    rig.s.now += 4000;
    let b = Arc::make_mut(&mut rig.s.book);
    b.position.at = rig.s.now;
    b.complete_at = rig.s.now;
    rig.s.reply = Some(Arc::new(Preview {
        id: 2,
        ..accepted(&rig.s, (*p.request).clone())
    }));
    rig.settle();
    assert!(matches!(
        rig.click("Review Buy 100 SAMP").as_slice(),
        [Action::Review {
            approval: Approval::ShowConfirmation,
            ..
        }]
    ));
    assert!(rig.ticket.review.is_some());
    assert_eq!(
        rig.ticket.wants(&rig.s).unwrap().history,
        Some(Period::Today)
    );
}

#[test]
fn snapshots_are_bounded_and_never_follow_a_new_account_or_contract() {
    for change in 0..4 {
        let mut rig = Rig::new(Surface::Panel, 320., 220.);
        rig.order(bracket());
        if change == 0 {
            rig.ticket.draft.amount = "9".repeat(260 * 1024);
        }
        rig.ticket.quick.quantity = "42".into();
        let kept = rig.ticket.sleep(&rig.s);
        assert!(kept.bytes() <= 256 * 1024);
        match change {
            1 => Arc::make_mut(&mut rig.s.book).identity.generation += 1,
            2 => Arc::make_mut(&mut rig.s.market).contract.exchange = "ARCA".into(),
            3 => rig.s.privacy = true,
            _ => (),
        }
        rig.ticket = Ticket::wake(kept);
        assert!(rig.frame(vec![]).is_empty());
        assert!(!rig.words().join(" ").contains("Snapshot"));
        assert_eq!(rig.ticket.draft, Draft::default());
        assert!(rig.ticket.quick.quantity.is_empty());
    }
}

#[test]
fn a_route_has_a_name_even_when_the_feed_reorders_it() {
    let mut rig = Rig::new(Surface::Panel, 365., 510.);
    rig.order(draft());
    let m = Arc::make_mut(&mut rig.s.market);
    let mut direct = m.routes[0].clone();
    direct.name = "ARCA".into();
    m.routes = vec![direct.clone(), m.routes[0].clone()].into();
    rig.settle();
    assert_eq!(
        &*rig.ticket.draft.request(&rig.s, false).unwrap().route,
        "SMART"
    );
    let kept = rig.ticket.sleep(&rig.s);
    Arc::make_mut(&mut rig.s.market).routes = vec![direct].into();
    rig.ticket = Ticket::wake(kept);
    rig.settle();
    assert_eq!(rig.ticket.draft.request(&rig.s, false), Err(Issue::Route));
}

#[test]
fn a_hundred_wakes_never_retain_the_large_book_or_permission_to_trade() {
    let mut rig = many_orders();
    rig.settle();
    let mut first = 0;
    for i in 0..100 {
        let asleep = rig.ticket.sleep(&rig.s);
        if i == 0 {
            first = asleep.bytes();
        }
        assert_eq!(asleep.bytes(), first);
        assert!(first <= 256 * 1024);
        assert_eq!(rig.s.book.orders.readers(), 1);
        rig.ticket = Ticket::wake(asleep);
        assert!(rig.frame(vec![]).is_empty());
        assert!(rig.words().join(" ").contains("Snapshot"));
        assert!(rig.frame(vec![]).is_empty());
        assert!(!rig.ticket.armed);
    }
}

#[test]
#[ignore = "headless timing, run on an idle builder"]
fn twelve_slots_and_a_hundred_cold_wakes() {
    use crate::ui::{chart::card::PriceScale, render_tests::Screen, theme};
    use egui::{Rect, UiBuilder, vec2};
    let mut screen = Screen::new(vec2(4. * 320., 3. * 220.));
    screen.run(vec![], |_| {});
    screen.ctx.set_pixels_per_point(1.);
    let mut s = sample();
    working(&mut s);
    let mut slots: [Ticket; 12] = std::array::from_fn(|_| Ticket::default());
    let mut largest = 0;
    let mut wakes = vec![];
    for (workload, mode) in [
        ("charts + quick buttons", None),
        ("quick panels", Some(Mode::Quick)),
        ("order forms", Some(Mode::Ticket)),
        ("open orders (5,000)", Some(Mode::Open)),
    ] {
        if mode == Some(Mode::Open) {
            s = many_orders().s;
            // Include the cost of deciding whether a visible order is editable.
            Arc::make_mut(&mut s.book).orders.update(|v| {
                for o in v {
                    o.owner = true;
                    o.role = Role::Entry;
                }
            });
        }
        if let Some(mode) = mode {
            for t in &mut slots {
                t.mode = mode;
                t.initialized = true;
            }
        }
        let mut elapsed = Vec::new();
        for i in 0..105 {
            let start = Instant::now();
            let output = screen.run(vec![], |ui| {
                theme::sync(ui.ctx());
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ui, |ui| {
                        for (j, t) in slots.iter_mut().enumerate() {
                            let top_left = pos2((j % 4) as f32 * 320., (j / 4) as f32 * 220.);
                            let slot = Rect::from_min_size(top_left, vec2(320., 220.)).shrink(6.);
                            ui.scope_builder(UiBuilder::new().max_rect(slot).id_salt(j), |ui| {
                                ui.set_clip_rect(slot);
                                if mode.is_none() {
                                    assert!(t.quick_header(ui, &s).is_empty());
                                    let plot = ui.available_rect_before_wrap();
                                    let scale =
                                        PriceScale::linear(105., 140., plot.top(), plot.height());
                                    assert!(
                                        t.show_markers(ui, &s, plot, &scale, |_| None).is_empty()
                                    );
                                } else {
                                    assert!(t.show(ui, &s).is_empty());
                                }
                                assert!(t.dialogs(ui, &s).is_empty());
                            });
                        }
                    });
            });
            if i >= 5 {
                elapsed.push(start.elapsed());
            }
            if i == 104 {
                // Catch an accidentally empty or hidden panel in the benchmark.
                let words = Screen::words(&output);
                assert!(words.len() >= 12, "{workload} {words:?}");
                if mode == Some(Mode::Open) {
                    assert!(slots.iter().all(|t| t.rows.visible().count() > 0));
                }
            }
        }
        elapsed.sort_unstable();
        eprintln!(
            "12 {workload}, 100 frames p50 {:?}, p95 {:?}, max {:?}",
            elapsed[50], elapsed[95], elapsed[99]
        );
    }
    for mut rig in [
        many_orders(),
        Rig::new(Surface::Sidebar, 310., 750.),
        Rig::new(Surface::Panel, 320., 220.),
    ] {
        rig.settle();
        for _ in 0..100 {
            let kept = rig.ticket.sleep(&rig.s);
            largest = largest.max(kept.bytes());
            let start = Instant::now();
            rig.ticket = Ticket::wake(kept);
            assert!(rig.frame(vec![]).is_empty());
            let elapsed = start.elapsed();
            assert!(rig.words().join(" ").contains("Snapshot"));
            wakes.push(elapsed);
            assert!(rig.frame(vec![]).is_empty());
        }
    }
    wakes.sort_unstable();
    eprintln!(
        "300 wakes, p50 {:?}, p95 {:?}, slowest {:?}, largest Kept {largest} B",
        wakes[150], wakes[285], wakes[299]
    );
    assert!(wakes[299] < Duration::from_millis(100));
}
