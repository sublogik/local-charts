//! Offline interaction checks with synthetic accounts and one real panel.
use super::{
    fixtures::*,
    gallery::{draw, edge, press, sample, test_screen, watch_screen, watched_control},
    *,
};
use crate::model::futures::{Reference, Sample};
use crate::ui::render_tests::Screen;
use std::sync::Arc;

#[test]
fn a_blocked_listing_explains_why_and_still_follows_prices_and_positions() {
    let (root, mut b) = montreal();
    b.positions.insert(
        10,
        Sample::new(
            Position {
                account: account(),
                held: -2,
                protected: 0,
                warning: None,
            },
            now(),
        ),
    );
    let s = snapshot(&b);
    let mut page = Page::default();
    page.follow(root, None);
    let mut screen = watch_screen(vec2(1050.0, 540.0));
    let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
    let labels = Screen::words(&out);
    assert!(
        labels
            .iter()
            .any(|w| w == words::reason(Reason::CanadianListing))
    );
    assert!(labels.iter().any(|w| w == "-2 · No stop"));
    assert!(labels.iter().any(|w| w == "+0.03%*"));
    assert!(labels.iter().any(|w| w.contains("10 CAD")));
    assert_eq!(page.wants().quotes.len(), 6);
    assert!(page.wants().margin.is_none());
    let trade = Screen::rect_of(&out, tr!("Trade")).unwrap().center();
    assert!(press(&mut screen, &mut page, &s, trade).is_empty());
    let last = Screen::rect_of(&out, "116.32").unwrap().center();
    assert!(matches!(press(&mut screen,&mut page,&s,last).as_slice(),
        [Action::Continuous{resolved,..}] if resolved.month.local_symbol.as_ref()=="CGBH7"));
    let watch = watched_control(&out);
    assert!(matches!(press(&mut screen,&mut page,&s,watch).as_slice(),
        [Action::Watch{target,add:false}] if target.month.con_id==10));
}

#[test]
fn recovery_is_for_the_current_outage_only() {
    let b = sample();
    let mut screen = test_screen(vec2(560.0, 360.0));
    let mut page = Page::default();
    let mut s = snapshot(&b);
    for recovery in [Recovery::TakeBack, Recovery::Reconnect, Recovery::SignIn] {
        s.state = State::Lost(recovery);
        let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
        let pos = Screen::rect_of(&out, words::lost(recovery, "").1)
            .unwrap()
            .center();
        assert_eq!(
            press(&mut screen, &mut page, &s, pos),
            [Action::Recover(recovery)]
        );
        draw(&mut screen, &mut page, &s, edge(pos, true));
        s.generation += 1;
        assert!(
            draw(&mut screen, &mut page, &s, edge(pos, false))
                .1
                .is_empty()
        );
        assert!(page.wants().quotes.is_empty() && page.wants().details.is_empty());
    }
}

#[test]
fn account_restrictions_do_not_disable_the_local_watchlist_or_expose_margin() {
    let b = sample();
    let mut s = snapshot(&b);
    let mut screen = watch_screen(vec2(1050.0, 530.0));
    let mut page = Page::default();
    for reason in [
        Reason::ApiReadOnly,
        Reason::AutoResubmit,
        Reason::ConfirmAccount,
        Reason::OtherSender,
        Reason::TradingOff,
        Reason::Restricted,
        Reason::UnknownListing,
    ] {
        s.state = State::ReadOnly(reason);
        let (out, _) = draw(&mut screen, &mut page, &s, vec![]);
        assert!(
            Screen::words(&out)
                .iter()
                .any(|w| w == words::reason(reason))
        );
        assert!(!Screen::words(&out).iter().any(|w| w.contains("12,650")));
        let watch = watched_control(&out);
        assert!(matches!(
            press(&mut screen, &mut page, &s, watch).as_slice(),
            [Action::Watch { add: false, .. }]
        ));
        assert!(page.wants().margin.is_none());
    }
}

#[test]
fn details_show_the_source_of_change_and_only_the_current_unmasked_amounts() {
    let mut b = sample();
    let mut screen = test_screen(vec2(1050.0, 700.0));
    let mut page = Page::default();
    let day = jiff::civil::date(2027, 3, 15);
    let leg = Inspection::Month(es(), 10);
    page.inspect = Some(leg.clone());
    let (frame, _) = draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    let text = Screen::words(&frame).join(" ");
    for visible in [
        "ESH7",
        "$302,112.50",
        "$12.50",
        "12,650",
        tr!("Settlement"),
        tr!("Session in local time"),
        tr!("Daily break"),
    ] {
        assert!(text.contains(visible), "{visible} missing from {text}");
    }
    let pos = Screen::rect_of(&frame, tr!("Check protection"))
        .unwrap()
        .center();
    assert!(
        matches!(press(&mut screen,&mut page,&snapshot(&b),pos).as_slice(),[Action::CheckProtection{target,..}] if target.month.con_id==10)
    );
    let q = &mut Arc::make_mut(b.quotes.get_mut(&10).unwrap()).value;
    q.reference = Some(Sample::new((day, Reference::PreviousClose(6018.0)), now()));
    q.trade_time_known = false;
    let (frame, _) = draw(&mut screen, &mut page, &snapshot(&b), vec![]);
    let words = Screen::words(&frame);
    assert!(words.iter().any(|w| w == tr!("Previous close")));
    assert!(words.iter().any(|w| w == tr!("Last price received")));
    assert!(!words.iter().any(|w| w.contains("0.40%")));
    for inspected in [
        leg,
        Inspection::Continuous(es(), 10),
        Inspection::Spread(es(), 10, 11),
    ] {
        let dated = matches!(inspected, Inspection::Month(..));
        page.inspect = Some(inspected);
        let mut s = snapshot(&b);
        s.private = true;
        let (frame, _) = draw(&mut screen, &mut page, &s, vec![]);
        let text = Screen::words(&frame).join(" ");
        assert!(text.contains(words::MASK));
        for leaked in [
            "6042", "302,112", "6088", "6018", "12.50", "12,650", "11,500", "2/2", "+2", "46.25",
            "45.25",
        ] {
            assert!(!text.contains(leaked), "{leaked} in {text}");
        }
        assert_eq!(Screen::rect_of(&frame, tr!("Trade")).is_some(), dated);
        assert!(page.wants().margin.is_none());
    }
}

#[test]
fn warnings_override_even_a_fully_covered_count_and_the_mask_hides_sizes() {
    let mut position = Position {
        account: account(),
        held: i64::MIN,
        protected: 1 << 63,
        warning: None,
    };
    assert!(words::protection(position).is_none());
    assert_eq!(words::position(position, true), words::MASK);
    for warning in [
        Warning::PendingCancel,
        Warning::Triggered,
        Warning::OutsideHours,
        Warning::Unconfirmed,
    ] {
        position.warning = Some(warning);
        assert_eq!(words::protection(position), Some(warning));
        assert_eq!(words::position(position, true), words::warning(warning));
    }
    position.warning = None;
    position.held = -2;
    for (protected, expected) in [
        (0, Some(Warning::NoStop)),
        (1, Some(Warning::TooFew)),
        (2, None),
        (3, Some(Warning::TooMany)),
    ] {
        position.protected = protected;
        assert_eq!(words::protection(position), expected);
    }
}
