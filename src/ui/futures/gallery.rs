//! Synthetic pictures only. Set DEGENVIEW_GALLERY_DIR to an existing
//! directory and run ui::futures::gallery with --ignored --nocapture.
use super::{fixtures::*, *};
use crate::i18n::{Locale, with_locale};
use crate::model::futures::Sample;
use crate::ui::render_tests::Screen;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Vec2};
use std::time::Instant;

// The first pass applies Screen's 2x scale using egui's previous viewport.
// Let the context settle before the page ever sees it, including on cold start.
pub(super) fn test_screen(size: Vec2) -> Screen {
    let mut screen = Screen::new(size);
    screen.run(Vec::new(), |_| {});
    screen
}

pub(super) fn watch_screen(size: Vec2) -> Screen {
    let screen = test_screen(size);
    screen.ctx.enable_accesskit();
    screen
}

/// The named, checked control remains identifiable in every language.
pub(super) fn watched_control(output: &egui::FullOutput) -> Pos2 {
    let bounds = output
        .platform_output
        .accesskit_update
        .as_ref()
        .expect("accessibility tree")
        .nodes
        .iter()
        .find(|(_, node)| {
            node.label() == Some(tr!("Remove from watchlist"))
                && node.toggled() == Some(egui::accesskit::Toggled::True)
        })
        .and_then(|(_, node)| node.bounds())
        .expect("watchlist membership");
    egui::pos2(
        ((bounds.x0 + bounds.x1) / 2.) as f32,
        ((bounds.y0 + bounds.y1) / 2.) as f32,
    )
}

pub(super) fn sample() -> Book {
    let mut b = book(14);
    margin(&mut b);
    for (id, protected) in [(10, 2), (11, 0)] {
        b.positions.insert(
            id,
            Sample::new(
                Position {
                    account: account(),
                    held: 2,
                    protected,
                    warning: None,
                },
                now() - 5_000,
            ),
        );
    }
    b
}

pub(super) fn draw(
    screen: &mut Screen,
    page: &mut Page,
    s: &Snapshot<'_>,
    events: Vec<Event>,
) -> (egui::FullOutput, Vec<Action>) {
    let mut out = Vec::new();
    let frame = screen.run(events, |ui| out = page.show(ui, s));
    (frame, out)
}

pub(super) fn edge(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        },
    ]
}

pub(super) fn press(
    screen: &mut Screen,
    page: &mut Page,
    s: &Snapshot<'_>,
    pos: Pos2,
) -> Vec<Action> {
    let mut result = Vec::new();
    for pressed in [true, false] {
        let events = edge(pos, pressed);
        result.extend(draw(screen, page, s, events).1);
    }
    result
}

pub(super) fn key(key: Key) -> Vec<Event> {
    vec![Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]
}

#[test]
fn price_ticks_rebuild_only_the_changed_visible_month_and_never_subscribe_offscreen() {
    let mut b = book(1_000);
    let mut page = Page::default();
    let mut screen = test_screen(vec2(320.0, 220.0));
    let render = |screen: &mut Screen, page: &mut Page, b: &Book| {
        draw(screen, page, &snapshot(b), vec![]);
        page.cache.cells.iter().map(|c| c.builds).sum::<usize>()
    };
    let before = render(&mut screen, &mut page, &b);
    assert_eq!(render(&mut screen, &mut page, &b), before);
    assert!(page.wants().quotes.len() < 12);
    b.quotes.insert(999, std::sync::Arc::new(quote(7)));
    assert_eq!(render(&mut screen, &mut page, &b), before);
    b.quotes.insert(11, std::sync::Arc::new(quote(3)));
    assert_eq!(render(&mut screen, &mut page, &b), before + 1);
    // Reusing the first visible cell for a month with no ticks must also
    // remove the previous delivery's sparkline.
    let mut wide = test_screen(vec2(1050.0, 360.0));
    render(&mut wide, &mut page, &b);
    assert!(page.cache.cells[0].shows_trend());
    b.quotes.remove(&10);
    render(&mut wide, &mut page, &b);
    assert!(!page.cache.cells[0].shows_trend());
    assert!(!page.cache.pin.as_ref().unwrap().shows_trend());
    page.hide();
    assert!(
        page.wants().details.is_empty()
            && page.wants().quotes.is_empty()
            && page.wants().margin.is_none()
    );
}

#[test]
fn a_clock_tick_alone_can_reveal_fields_or_reset_the_session_volume() {
    use crate::model::futures::Trend;
    use std::sync::Arc;
    let mut screen = test_screen(vec2(1050.0, 540.0));
    let mut page = Page::default();
    let mut b = book(1);
    let mut q = quote(0);
    q.value.reference = None;
    q.value.last.as_mut().unwrap().at_ms = now() + 1;
    q.value.bid.as_mut().unwrap().at_ms = now() + 2;
    q.value.ask.as_mut().unwrap().at_ms = now() + 3;
    q.value.volume.as_mut().unwrap().at_ms = now() + 4;
    q.value.open_interest.as_mut().unwrap().at_ms = now() + 5;
    q.value.trend = Trend::new(vec![
        Sample::new(6042.0, now()),
        Sample::new(6042.25, now() + 6),
    ]);
    b.quotes.insert(10, Arc::new(q));
    let mut s = snapshot(&b);
    for (offset, label) in ["6042.25", "6042 / —", "6042 / 6042.5", "1.21M", "2.11M"]
        .into_iter()
        .enumerate()
    {
        let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
        assert!(Screen::rect_of(&out, label).is_none());
        s.now_ms = now() + offset as i64 + 1;
        let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
        assert!(
            Screen::rect_of(&out, label).is_some(),
            "{label} in {:?}",
            Screen::words(&out)
        );
    }
    assert_eq!(page.wants().history.len(), 1);
    let before = page.cache.pin.as_ref().unwrap().builds;
    s.now_ms += 1;
    draw(&mut screen, &mut page, &s, vec![]);
    assert!(page.wants().history.is_empty());
    assert!(page.cache.pin.as_ref().unwrap().builds > before);

    s.now_ms = ms("2027-03-15T21:59:59Z");
    let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
    assert!(Screen::rect_of(&out, "1.21M").is_some());
    s.now_ms += 1_000;
    let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
    assert!(Screen::rect_of(&out, "1.21M").is_none());
    assert!(Screen::rect_of(&out, "2.11M").is_some());
    page.inspect = Some(Inspection::Month(es(), 10));
    let mut tall = test_screen(vec2(1050.0, 1_100.0));
    let (out, _) = draw(&mut tall, &mut page, &s, vec![]);
    let text = Screen::words(&out).join(" ");
    assert!(
        text.contains("2,111,144") && !text.contains("1,214,792"),
        "{text}"
    );
}

#[test]
fn history_is_for_visible_gaps_and_expired_closes_cannot_become_quotes() {
    use crate::model::futures::{HistoryKey, Trend};
    use std::sync::Arc;
    let mut b = book(45);
    let expired = with_expired(&mut b);
    let mut sparse = quote(0);
    sparse.value.trend = Trend::default();
    b.quotes.insert(10, Arc::new(sparse));
    b.quotes.insert(9, Arc::new(quote(7)));
    let front = HistoryKey::for_month(b.chains[&es()].front(now()).unwrap(), 1, now()).unwrap();
    let mut page = Page::default();
    let mut screen = test_screen(vec2(1050.0, 530.0));
    draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    assert_eq!(page.wants().history, [front]);
    let mut small = test_screen(vec2(320.0, 220.0));
    draw(&mut small, &mut page, &snapshot(&b), vec![]);
    assert!(page.wants().history.is_empty());
    page.nav.settings.expired = true;
    draw(&mut small, &mut page, &snapshot(&b), vec![]);
    assert_eq!(page.wants().history, [expired]);
    b.history.insert(
        10,
        history(HistoryKey {
            generation: 7,
            ..front
        }),
    );
    let mut future = history(expired);
    Arc::get_mut(&mut future).unwrap().at_ms = now() + 1;
    b.history.insert(9, future);
    let (frame, _) = draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    assert_eq!(page.wants().history, [front, expired]);
    assert!(Screen::rect_of(&frame, "5972.75").is_none());
    b.history.insert(9, history(expired));
    b.history.insert(10, history(front));
    let (frame, _) = draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    assert!(page.wants().history.is_empty());
    assert!(page.wants().quotes.iter().all(|q| q.con_id != 9));
    let shown = Screen::words(&frame);
    assert!(shown.iter().any(|w| w == "5972.75"));
    assert!(shown.iter().any(|w| w == "823K"));
    assert!(
        shown
            .iter()
            .any(|w| w == crate::i18n::tr_c!("price", "Close"))
    );
    assert!(shown.iter().filter(|w| *w == tr!("Daily")).count() >= 3);
    let mut masked = snapshot(&b);
    masked.private = true;
    let (frame, _) = draw(&mut screen, &mut page, &masked, vec![]);
    assert!(Screen::rect_of(&frame, "5972.75").is_none());
    assert!(page.cache.cells.iter().all(|c| !c.shows_trend()));
    b.history.clear();
    let mut masked = snapshot(&b);
    masked.private = true;
    draw(&mut screen, &mut page, &masked, vec![]);
    assert!(page.wants().history.is_empty());
    page.nav.mode(Mode::Spreads);
    draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    assert!(page.wants().history.is_empty());
    page.nav.mode(Mode::Months);
    draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    assert!(!page.wants().history.is_empty());
    page.hide();
    assert!(page.wants().history.is_empty());
}

#[test]
fn clicks_and_arrows_return_only_the_seen_contract_and_one_action() {
    let b = sample();
    let s = snapshot(&b);
    let mut page = Page::default();
    let mut screen = watch_screen(vec2(1050.0, 520.0));
    let (output, _) = draw(&mut screen, &mut page, &s, vec![]);
    let first = Screen::rect_of(&output, "6042.25").unwrap();
    let next = Screen::rect_of(&output, "6088").unwrap();
    assert!(
        matches!(press(&mut screen,&mut page,&s,first.center()).as_slice(),
        [Action::Continuous{resolved,..}] if resolved.month.con_id==10)
    );
    assert!(
        matches!(press(&mut screen,&mut page,&s,next.center()).as_slice(),
        [Action::Link(target)] if target.month.con_id==11)
    );
    assert!(
        matches!(draw(&mut screen,&mut page,&s,key(Key::ArrowDown)).1.as_slice(),
        [Action::Link(target)] if target.month.con_id==12)
    );
    let mut inactive = s.clone();
    inactive.focused = false;
    assert!(
        draw(&mut screen, &mut page, &inactive, key(Key::ArrowUp))
            .1
            .is_empty()
    );
    // Consecutive clicks without a quiet frame catch controls that
    // disappear from egui hit testing on the previous button's release.
    let watch = watched_control(&output);
    assert!(matches!(press(&mut screen,&mut page,&s,watch).as_slice(),
        [Action::Watch{target,add:false}] if target.month.con_id==10));
    let trade = Screen::rect_of(&output, tr!("Trade")).unwrap().center();
    assert!(matches!(press(&mut screen,&mut page,&s,trade).as_slice(),
        [Action::Ticket {target,..}] if target.month.con_id==10));
    let badge = Screen::rect_of(&output, "+2 · No stop").unwrap().center();
    assert!(matches!(press(&mut screen,&mut page,&s,badge).as_slice(),
        [Action::CheckProtection {target,..}] if target.month.con_id==11));

    // A translated column or a qualified root cannot displace the
    // watchlist and ticket actions in the medium tier.
    for locale in Locale::all() {
        with_locale(locale, || {
            for w in [420.0, 510.0, 560.0] {
                let mut screen = watch_screen(vec2(w, 360.0));
                let mut page = Page::default();
                page.nav
                    .save_group(None, "Listings", "ES\nES CME EUR")
                    .unwrap();
                let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
                let trade = Screen::rect_of(&frame, tr!("Trade"))
                    .unwrap_or_else(|| panic!("ticket unavailable {w} {}", locale.tag()))
                    .center();
                let watch = watched_control(&frame);
                assert!(matches!(press(&mut screen,&mut page,&s,watch).as_slice(),
                    [Action::Watch{target,add:false}] if target.month.con_id==10));
                assert!(matches!(press(&mut screen,&mut page,&s,trade).as_slice(),
                    [Action::Ticket{target,..}] if target.month.con_id==10));
            }
        })
    }
}

#[test]
fn disabled_controls_and_mid_click_changes_never_link_or_trade_a_different_month() {
    let b = sample();
    let s = snapshot(&b);
    let mut page = Page::default();
    let mut screen = test_screen(vec2(1050.0, 520.0));
    let mut locked = s.clone();
    locked.state = State::ReadOnly(Reason::ApiReadOnly);
    let (frame, _) = draw(&mut screen, &mut page, &locked, vec![]);
    let trade = Screen::rect_of(&frame, tr!("Trade")).unwrap().center();
    assert!(press(&mut screen, &mut page, &locked, trade).is_empty());
    assert!(page.wants().margin.is_none() && !page.wants().quotes.is_empty());
    let last = Screen::rect_of(&frame, "6088").unwrap().center();
    assert!(
        matches!(press(&mut screen,&mut page,&locked,last).as_slice(),
        [Action::Link(target)] if target.month.con_id == 11)
    );
    draw(&mut screen, &mut page, &s, vec![]);
    let edge = |pressed| edge(trade, pressed);
    for switch in 0..3 {
        page.nav.settings.descending = false;
        draw(&mut screen, &mut page, &s, vec![]);
        assert!(draw(&mut screen, &mut page, &s, edge(true)).1.is_empty());
        let mut new = s.clone();
        match switch {
            0 => new.state = State::Lost(Recovery::SignIn),
            1 => {
                new.account = Some(Account {
                    paper: false,
                    ..account()
                })
            }
            _ => page.nav.settings.descending = true,
        }
        assert!(draw(&mut screen, &mut page, &new, edge(false)).1.is_empty());
    }
}

#[test]
fn an_open_inspector_cannot_change_the_target_of_a_ticket() {
    let mut b = sample();
    let mut page = Page::default();
    let mut screen = test_screen(vec2(560.0, 360.0));
    page.follow(es(), Some(11));
    let s = snapshot(&b);
    draw(&mut screen, &mut page, &s, vec![]);
    let mut open = Vec::new();
    page.choice(Choice::Inspect, &s, &mut open);
    let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
    assert_eq!(page.wants().quotes.len(), 1);
    assert_eq!(page.wants().quotes[0].con_id, 11);
    assert!(page.wants().margin.is_none());
    let trade = Screen::rect_of(&frame, tr!("Trade")).unwrap().center();
    assert!(matches!(press(&mut screen,&mut page,&s,trade).as_slice(),
        [Action::Ticket{target,..}] if target.month.con_id==11));
    draw(&mut screen, &mut page, &s, edge(trade, true));
    b.chains.insert(es(), chain(es(), 4, 12, 12));
    let s = snapshot(&b);
    let (frame, result) = draw(&mut screen, &mut page, &s, edge(trade, false));
    assert!(result.is_empty() && page.wants().quotes.is_empty());
    assert!(Screen::rect_of(&frame, tr!("Trade")).is_none());
    assert!(
        Screen::words(&frame)
            .join(" ")
            .contains(tr!("The selected contract is unavailable."))
    );
    let back = Screen::rect_of(&frame, tr!("Back")).unwrap().center();
    assert!(press(&mut screen, &mut page, &s, back).is_empty());
    assert!(page.inspect.is_none());
    page.choice(Choice::Inspect, &s, &mut open);
    let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
    assert!(Screen::rect_of(&frame, tr!("Trade")).is_none());
    assert!(open.is_empty());
}

#[test]
fn a_press_does_not_follow_a_roll_permission_account_or_watchlist_change() {
    let mut b = sample();
    let mut screen = watch_screen(vec2(1050.0, 520.0));
    let mut page = Page::default();
    for (case, label) in [
        Some("6042.25"),
        None,
        Some("+2 · No stop"),
        Some(tr!("Trade")),
    ]
    .into_iter()
    .enumerate()
    {
        let s = snapshot(&b);
        let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
        let pos = match label {
            Some(text) => Screen::rect_of(&frame, text).unwrap().center(),
            None => watched_control(&frame),
        };
        assert!(
            draw(&mut screen, &mut page, &s, edge(pos, true))
                .1
                .is_empty()
        );
        match case {
            0 => {
                b.chains.insert(es(), chain(es(), 14, 10, 11));
            }
            1 => {
                b.watchlist.clear();
            }
            2 => b.positions.get_mut(&11).unwrap().value.held = -1,
            _ => b.permissions.get_mut(&10).unwrap().value.verdict = Ok(()),
        }
        assert!(
            draw(&mut screen, &mut page, &snapshot(&b), edge(pos, false))
                .1
                .is_empty(),
            "{case}"
        );
        if case == 2 {
            b.permissions.get_mut(&10).unwrap().value.verdict = Err(Reason::TradingOff);
        }
    }
    // Both accounts can open the same ticket and neither has a position.
    // Only the account binding should cancel the click.
    b.positions.remove(&10);
    page.inspect = Some(Inspection::Month(es(), 10));
    let s = snapshot(&b);
    let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
    let pos = Screen::rect_of(&frame, tr!("Trade")).unwrap().center();
    draw(&mut screen, &mut page, &s, edge(pos, true));
    let live = Account {
        paper: false,
        ..account()
    };
    b.permissions.get_mut(&10).unwrap().value.account = live;
    let mut next = snapshot(&b);
    next.account = Some(live);
    assert!(
        draw(&mut screen, &mut page, &next, edge(pos, false))
            .1
            .is_empty()
    );
}

#[test]
fn an_unknown_first_notice_day_is_not_part_of_the_delivery_warning() {
    let gold = Root::parse("GC").unwrap();
    let mut b = Book {
        generation: 1,
        ..Book::default()
    };
    let months = chain(gold.clone(), 2, 10, 10);
    assert!(months.months()[0].roll_hint(now()));
    assert!(months.months()[0].first_notice.is_none());
    b.chains.insert(gold.clone(), months);
    let mut s = snapshot(&b);
    s.account = None;
    let mut screen = test_screen(vec2(720., 800.));
    let mut page = Page::default();
    page.follow(gold, Some(10));
    draw(&mut screen, &mut page, &s, vec![]);
    page.choice(Choice::Inspect, &s, &mut vec![]);
    let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
    let words = Screen::words(&frame).join(" ");
    assert!(words.contains("Last trading day"), "{words}");
    assert!(words.contains("First notice day Unknown"), "{words}");
    assert!(words.contains("Check the next contract month."), "{words}");
    assert!(!words.contains("before first notice or the last trade"));
}

#[test]
fn retained_and_private_frames_never_reveal_account_or_price_text() {
    let mut b = sample();
    let mut page = Page::default();
    let mut screen = test_screen(vec2(1050.0, 530.0));
    let mut s = snapshot(&b);
    let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
    assert!(Screen::words(&frame).iter().any(|w| w.contains("12,650")));
    assert!(page.cache.pin.as_ref().unwrap().shows_trend());
    assert!(Screen::rect_of(&frame, "+0.40%").is_some());
    let kept = page.sleep();
    assert!(kept.bytes() <= Kept::LIMIT && !kept.rows.is_empty());
    assert!(page.cache.cells.is_empty() && page.wants().quotes.is_empty());
    page.wake(kept);
    s.private = true;
    for _ in 0..2 {
        let (frame, actions) = draw(&mut screen, &mut page, &s, vec![]);
        assert!(actions.is_empty());
        let words = Screen::words(&frame).join(" ");
        assert!(words.contains(words::MASK));
        assert!(!page.cache.pin.as_ref().unwrap().shows_trend());
        assert!(page.cache.cells.iter().all(|c| !c.shows_trend()));
        for leaked in [
            "12,650", "6042", "6088", "+2 ·", "$12.50", "2/2", "+0.40%", "-0.14%",
        ] {
            assert!(!words.contains(leaked), "{leaked} in {words}");
        }
    }
    b.chains.clear();
    let mut s = snapshot(&b);
    s.state = State::Lost(Recovery::Reconnect);
    let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
    assert!(Screen::words(&frame).iter().any(|w| w == "6042.25"));
    let reconnect = Screen::rect_of(&frame, tr!("Reconnect")).unwrap().center();
    assert_eq!(
        press(&mut screen, &mut page, &s, reconnect),
        [Action::Recover(Recovery::Reconnect)]
    );
    assert!(page.wants().quotes.is_empty());
}

#[test]
#[ignore = "writes synthetic futures pictures"]
fn pictures() {
    for (name, size) in [
        ("small", vec2(320.0, 220.0)),
        ("medium", vec2(560.0, 360.0)),
        ("large", vec2(1050.0, 540.0)),
    ] {
        for state in [
            "ready",
            "cold",
            "loading",
            "asleep",
            "lost",
            "readonly",
            "canada",
            "checking",
            "unmapped",
            "delayed",
            "hover",
            "private",
            "expired",
            "spreads",
            "overview",
            "details",
            "details-pseudo",
            "details-private",
            "spread-info",
            "continuous-info",
            "light",
            "pseudo",
            "group-menu",
            "root-menu",
            "editor",
            "long-editor",
            "long-root",
            "two-listings",
            "custom",
            "previous-day",
        ] {
            with_locale(
                if state.contains("pseudo") {
                    Locale::PSEUDO
                } else {
                    Locale::ENGLISH
                },
                || picture(name, size, state),
            );
        }
    }
}

#[test]
#[ignore = "writes the smallest slot in the other languages"]
fn localized_pictures() {
    for locale in Locale::all().filter(|&l| l != Locale::ENGLISH) {
        with_locale(locale, || {
            for state in [
                "ready",
                "lost",
                "readonly",
                "spreads",
                "details",
                "root-menu",
                "group-menu",
                "long-editor",
            ] {
                picture(locale.tag(), vec2(320.0, 220.0), state);
            }
        });
    }
}

fn picture(name: &str, size: Vec2, state: &str) {
    let mut b = if state == "cold" {
        Book::default()
    } else {
        sample()
    };
    let mut screen = test_screen(size);
    let light = state == "light";
    theme::apply(
        &screen.ctx,
        if light {
            theme::AppTheme::Light
        } else {
            theme::AppTheme::Dark
        },
    );
    let mut page = Page::default();
    if state == "canada" {
        let (root, blocked) = montreal();
        b = blocked;
        page.nav
            .save_group(None, "Montréal", "CGB CDE CAD")
            .unwrap();
        page.follow(root, None);
    }
    if state == "two-listings" {
        duplicate_delivery(&mut b);
    }
    if state == "custom" {
        b.chains.insert(es(), chain(es(), 2, 10, 10));
        page.nav
            .save_group(None, "My contracts", "ES\nES CME EUR\nES OTHER USD")
            .unwrap();
        for (i, root) in page.nav.roots.iter().enumerate().skip(1) {
            let id = 10 + 2 * i as i32;
            b.chains
                .insert(root.clone(), chain(root.clone(), 2, id, id));
        }
    }
    if state == "long-root" {
        let root = Root::parse("FUTURES123456789 EXCHANGE_NAME USD").unwrap();
        b.chains.clear();
        b.chains
            .insert(root.clone(), chain(root.clone(), 6, 10, 10));
        page.follow(root, None);
    }
    if state == "long-editor" {
        let lines = (0..crate::model::futures::Group::MAX_ROOTS)
            .map(|i| format!("R{i} CME USD"))
            .collect::<Vec<_>>()
            .join(
                "
",
            );
        page.nav.save_group(None, "Overnight", &lines).unwrap();
        page.choice(Choice::Edit(0), &snapshot(&b), &mut Vec::new());
    }
    if state == "unmapped" {
        b.chains.insert(es(), chain(es(), 5, 10, 99));
        page.follow(es(), None);
    }
    if state == "checking" {
        b.margins.clear();
    }
    if state == "delayed" {
        for quote in b.quotes.values_mut() {
            let q = &mut std::sync::Arc::make_mut(quote).value;
            q.feed = crate::model::futures::Feed::Delayed;
            q.last.as_mut().unwrap().at_ms -= 900_000;
        }
    }
    if state == "expired" {
        let key = with_expired(&mut b);
        b.history.insert(9, history(key));
        page.nav.settings.expired = true;
    }
    if state == "overview" {
        page.nav.mode(Mode::Overview);
        for (i, root) in page.nav.roots.iter().enumerate().skip(1) {
            let id = 100 + i as i32 * 10;
            b.chains
                .insert(root.clone(), chain(root.clone(), 2, id, id));
            b.quotes.insert(id, std::sync::Arc::new(quote(i)));
            b.quotes.insert(id + 1, std::sync::Arc::new(quote(i + 1)));
        }
    }
    let mut s = snapshot(&b);
    s.zone = jiff::tz::TimeZone::get("America/New_York").unwrap();
    match state {
        "cold" | "loading" => s.state = State::Loading,
        "asleep" => s.state = State::Asleep,
        "lost" => s.state = State::Lost(Recovery::TakeBack),
        "previous-day" => {
            s.confirmed_ms = Some(s.now_ms - 86_400_000);
            s.state = State::Lost(Recovery::Reconnect);
        }
        "readonly" => s.state = State::ReadOnly(Reason::ApiReadOnly),
        "private" => s.private = true,
        "spreads" => page.nav.mode(Mode::Spreads),
        "details" | "details-pseudo" | "details-private" => {
            page.inspect = Some(Inspection::Month(es(), 10));
            s.private = state == "details-private";
        }
        "spread-info" => {
            page.nav.mode(Mode::Spreads);
            page.inspect = Some(Inspection::Spread(es(), 10, 11));
        }
        "continuous-info" => page.inspect = Some(Inspection::Continuous(es(), 10)),
        "editor" => page.editor = Some(Editor::group(None, &es())),
        _ => {}
    }
    let (first, _) = draw(&mut screen, &mut page, &s, vec![]);
    if state == "hover" {
        let pos = Screen::rect_of(&first, "6088").unwrap().center();
        draw(&mut screen, &mut page, &s, vec![Event::PointerMoved(pos)]);
        for _ in 0..10 {
            draw(&mut screen, &mut page, &s, vec![]);
        }
    }
    if state.ends_with("menu") {
        let trigger = if state == "root-menu" {
            "ES · CME"
        } else {
            "America Index"
        };
        let pos = Screen::rect_of(&first, trigger)
            .map(|r| r.center())
            .unwrap_or_else(|| egui::pos2(16.0, 14.0));
        press(&mut screen, &mut page, &s, pos);
        draw(&mut screen, &mut page, &s, vec![]);
    }
    let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
    println!("{name} {state} cuts {:?}", Screen::truncated_text(&frame));
    screen.save(&format!("futures-{name}-{state}"), frame);
}

#[test]
#[ignore = "measures 100 wake cycles at each size"]
fn wake_cost() {
    let b = sample();
    let s = snapshot(&b);
    for size in [vec2(320.0, 220.0), vec2(560.0, 360.0), vec2(1050.0, 540.0)] {
        let mut page = Page::default();
        let mut screen = test_screen(size);
        let mut times = Vec::new();
        draw(&mut screen, &mut page, &s, vec![]);
        let mut bytes = 0;
        for i in 0..100 {
            let kept = page.sleep();
            if i == 0 {
                bytes = kept.bytes();
            }
            assert_eq!(kept.bytes(), bytes);
            assert!(bytes <= Kept::LIMIT);
            let start = Instant::now();
            page.wake(kept);
            let (output, actions) = draw(&mut screen, &mut page, &s, vec![]);
            times.push(start.elapsed());
            assert!(actions.is_empty());
            assert!(
                Screen::words(&output)
                    .iter()
                    .any(|w| w.contains("Snapshot"))
            );
            draw(&mut screen, &mut page, &s, vec![]);
        }
        times.sort_unstable();
        println!(
            "{size:?}: {bytes} bytes, median {:?}, p99 {:?}, worst {:?}",
            times[50], times[98], times[99]
        );
    }
}
