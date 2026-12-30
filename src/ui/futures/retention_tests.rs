//! Panel lifecycle and privacy exercised with the real offscreen renderer.
use super::{
    fixtures::*,
    gallery::{draw, sample, test_screen},
    navigation::Selection,
    *,
};
use crate::model::futures::{Chain, Hours, Session};
use crate::ui::render_tests::Screen;
use std::sync::Arc;

#[test]
fn a_wake_preserves_the_view_but_reconciles_demand_with_the_new_book() {
    let b = book(80);
    let mut page = Page::default();
    let mut screen = test_screen(vec2(560.0, 360.0));
    page.nav.settings.descending = true;
    page.follow(es(), Some(18));
    let s = snapshot(&b);
    draw(&mut screen, &mut page, &s, vec![]);
    draw(&mut screen, &mut page, &s, vec![]);
    assert!(page.nav.scroll > 0.0);
    let kept = page.sleep();
    let scroll = kept.scroll;
    assert_eq!(kept.selection, Some(Selection::Month(18)));
    let first = kept.rows[0].key();
    let mut page = Page::new(page.settings().clone()).unwrap();
    page.wake(kept);
    let empty = Book {
        generation: 2,
        ..Book::default()
    };
    let mut pending = snapshot(&empty);
    pending.generation = 2;
    pending.now_ms += 86_400_000;
    for _ in 0..3 {
        let (out, actions) = draw(&mut screen, &mut page, &pending, vec![]);
        let words = Screen::words(&out).join(" ");
        assert!(words.contains("Snapshot"));
        let timestamp = words::clock(s.confirmed_ms.unwrap(), &pending.zone, true);
        assert!(words.contains(&timestamp), "{words}");
        assert!(actions.is_empty());
        assert_eq!(page.nav.scroll, scroll);
        assert_eq!(page.cache.cells[0].row.as_ref().unwrap().key(), first);
        assert_eq!(page.wants().details.len(), 1);
        assert!(page.wants().quotes.is_empty() && page.wants().margin.is_none());
    }
    let mut replacement = book(80);
    replacement.generation = 2;
    Arc::make_mut(replacement.chains.get_mut(&es()).unwrap()).generation = 2;
    let mut available = snapshot(&replacement);
    available.generation = 2;
    draw(&mut screen, &mut page, &available, vec![]);
    assert!(page.kept.is_none());
    assert_eq!(page.nav.selection, Some(Selection::Month(18)));
    assert!(page.settings().descending);
    assert_eq!(page.nav.scroll, scroll);
    assert_eq!(page.wants().generation, 2);
    assert!(
        page.wants()
            .quotes
            .iter()
            .any(|d| d.con_id == 18 && d.priority == Priority::Focused)
    );

    // An old grant is not enough, even with the same generation and instant.
    let kept = page.sleep();
    page.wake(kept);
    let mut changed = book(3);
    changed.chains.insert(es(), chain(es(), 3, 1000, 1000));
    draw(&mut screen, &mut page, &snapshot(&changed), vec![]);
    assert!(page.wants().quotes.is_empty());
    draw(&mut screen, &mut page, &snapshot(&changed), vec![]);
    assert!(page.wants().quotes.iter().all(|q| q.con_id >= 1000));
}

#[test]
fn slept_overviews_cannot_reappear_after_a_group_edit_or_an_incoming_link() {
    let b = book(3);
    let mut page = Page::default();
    page.nav.save_group(None, "Index", "ES\nNQ").unwrap();
    let mut screen = test_screen(vec2(560.0, 360.0));
    draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    let kept = page.sleep();
    page.nav.save_group(Some(0), "Index", "ES\nRTY").unwrap();
    page.wake(kept);
    assert!(page.kept.is_none());
    for change in 0..5 {
        let mut page = Page::default();
        draw(&mut screen, &mut page, &snapshot(&b), vec![]);
        let kept = page.sleep();
        match change {
            0 => page.nav.settings.expired = true,
            1 => page.nav.settings.descending = true,
            2 => page.nav.settings.mode = Mode::Spreads,
            3 => page.nav.settings.list = List::BuiltIn(crate::model::futures::Category::Energy),
            _ => page.nav.settings.root = Root::parse("CL").unwrap(),
        }
        page.wake(kept);
        assert!(page.kept.is_none() && !page.waking);
    }
    page.follow(es(), Some(10));
    draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    let kept = page.sleep();
    page.follow(es(), Some(12));
    page.wake(kept);
    assert_eq!(page.nav.selection, Some(Selection::Month(12)));
    assert!(!page.waking);
    let kept = page.sleep();
    page.wake(kept);
    page.follow(es(), Some(11));
    assert!(!page.waking && page.kept.is_none());
}

#[test]
fn no_other_accounts_position_or_margin_can_be_restored_from_table_or_details() {
    let b = sample();
    let live = Account {
        paper: false,
        ..account()
    };
    let mut screen = test_screen(vec2(1050.0, 760.0));
    for inspection in [false, true] {
        for switch_before_sleep in [false, true] {
            let mut page = Page::default();
            draw(&mut screen, &mut page, &snapshot(&b), vec![]);
            let mut next = snapshot(&b);
            next.account = Some(live);
            if inspection {
                page.inspect = Some(Inspection::Month(es(), 10));
            }
            let mut current = snapshot(&b);
            if switch_before_sleep {
                current.account = Some(live);
            }
            draw(&mut screen, &mut page, &current, vec![]);
            let kept = page.sleep();
            if inspection {
                assert!(kept.pin.is_none());
                assert_eq!(kept.rows.len(), 1);
                assert_eq!(kept.inspected().unwrap().key(), Some(Selection::Month(10)));
            }
            page.wake(kept);
            assert_eq!(page.inspect.is_some(), inspection);
            for state in [State::Ready, State::Lost(Recovery::Reconnect)] {
                next.state = state;
                let (out, actions) = draw(&mut screen, &mut page, &next, vec![]);
                let words = Screen::words(&out).join(" ");
                assert!(actions.is_empty());
                for leaked in ["+2 ·", "2/2", "12,650", "11,500"] {
                    assert!(!words.contains(leaked), "{leaked} in {words}");
                }
                let kept = page.kept.as_ref().unwrap();
                assert!(kept.spec.as_ref().is_none_or(|v| v.margin.is_none()));
                assert!(
                    kept.rows
                        .iter()
                        .chain(kept.pin.iter())
                        .flat_map(|r| r.near.iter().chain(r.far.iter()))
                        .all(|a| a.position.is_none() && a.access.is_err())
                );
            }
        }
    }
}

#[test]
fn sleep_caps_even_oversized_rows_and_rejects_future_snapshots() {
    let mut b = sample();
    let mut page = Page::default();
    let mut screen = test_screen(vec2(560.0, 360.0));
    draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    let kept = page.sleep();
    page.wake(kept);
    let mut rewind = snapshot(&b);
    rewind.now_ms -= 10_000;
    let (out, _) = draw(&mut screen, &mut page, &rewind, vec![]);
    assert!(page.kept.is_none());
    assert!(Screen::rect_of(&out, "6042.25").is_none());
    let old = b.chains[&es()].clone();
    let mut months = old.months().to_vec();
    let hours = Hours::new(
        jiff::tz::TimeZone::UTC,
        (0..20_000)
            .map(|n| Session {
                start_ms: now() + n * 2_000,
                end_ms: now() + n * 2_000 + 1_000,
            })
            .collect(),
    );
    Arc::make_mut(&mut months[0]).hours = hours;
    b.chains.insert(
        es(),
        Arc::new(Chain::new(es(), 1, now() - 60_000, false, months, Some(10))),
    );
    for inspected in [false, true] {
        page.inspect = inspected.then(|| Inspection::Month(es(), 10));
        draw(&mut screen, &mut page, &snapshot(&b), vec![]);
        let kept = page.sleep();
        assert!(kept.bytes() <= Kept::LIMIT);
        assert!(kept.rows.is_empty() && kept.spec.is_none() && kept.pin.is_none());
    }
}

#[test]
fn clipped_rows_do_not_cost_a_line_or_keep_an_invisible_margin_preview() {
    let mut b = sample();
    b.margins.clear();
    let s = snapshot(&b);
    let mut page = Page::default();
    let mut screen = test_screen(vec2(1050.0, 520.0));
    let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
    let y = Screen::rect_of(&out, "6106.5").unwrap().center().y;
    screen.run(Vec::new(), |ui| {
        let mut clip = ui.clip_rect();
        clip.min.y = y - 4.0;
        clip.max.y = y + 4.0;
        ui.set_clip_rect(clip);
        assert!(page.show(ui, &s).is_empty());
    });
    assert_eq!(
        page.wants()
            .quotes
            .iter()
            .map(|q| q.con_id)
            .collect::<Vec<_>>(),
        [12]
    );
    assert_eq!(page.wants().margin, None);
    let saved = page.sleep();
    assert_eq!(saved.rows.len(), 1);
    assert_eq!(saved.rows[0].key(), Some(Selection::Month(12)));
    assert!(saved.pin.is_none() && saved.spec.is_none());
    page.wake(saved);
    screen.run(Vec::new(), |ui| {
        let mut clip = ui.clip_rect();
        clip.min.y = y - 4.0;
        clip.max.y = y + 4.0;
        ui.set_clip_rect(clip);
        assert!(page.show(ui, &s).is_empty());
    });
    assert_eq!(
        page.wants()
            .quotes
            .iter()
            .map(|q| q.con_id)
            .collect::<Vec<_>>(),
        [12]
    );

    // A clip from the host can skip both rows of the first root.
    // Validate a retained overview against what was actually visible.
    page = Page::default();
    page.nav.mode(Mode::Overview);
    let mes = Root::parse("MES").unwrap();
    let mut b = book(2);
    b.chains.insert(mes.clone(), chain(mes.clone(), 2, 12, 12));
    b.quotes.insert(12, Arc::new(quote(2)));
    let s = snapshot(&b);
    let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
    let y = Screen::rect_of(&out, "6106.5").unwrap().center().y;
    screen.run(Vec::new(), |ui| {
        let mut clip = ui.clip_rect();
        clip.min.y = y - 4.0;
        clip.max.y = y + 4.0;
        ui.set_clip_rect(clip);
        page.show(ui, &s);
    });
    let kept = page.sleep();
    assert!(kept.matches(&page.nav));
    assert_eq!(kept.rows.len(), 1);
    assert_eq!(kept.rows[0].root, mes);
}
