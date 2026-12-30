use super::{
    fixtures::*,
    navigation::{Navigation, Selection},
    rows::{Intent, Rows},
    *,
};
use crate::model::futures::{Category, Group, Sample};
use std::sync::Arc;

fn nav() -> Navigation {
    Navigation::new(Settings::default()).unwrap()
}

#[test]
fn group_edits_are_atomic_and_settings_round_trip_without_account_data() {
    let mut nav = nav();
    nav.save_group(None, " Globex ", "MNQ\nCL\nHSI HKFE HKD")
        .unwrap();
    assert_eq!(nav.settings.list, List::Own(0));
    assert_eq!(nav.settings.mode, Mode::Overview);
    assert_eq!(nav.roots[2].exchange(), "HKFE");
    let saved = nav.settings.clone();
    for (name, lines, why) in [
        ("Broken", "ES\nBAD", Invalid::Root(2)),
        ("Double", "ES\n/es1!", Invalid::Duplicate(2)),
        (" ", "ES", Invalid::Name),
        ("Empty", " ", Invalid::Root(1)),
    ] {
        assert_eq!(nav.save_group(Some(0), name, lines), Err(why));
        assert_eq!(nav.settings, saved);
    }
    assert_eq!(nav.save_group(None, "GLOBEX", "ES"), Err(Invalid::Name));
    assert_eq!(
        nav.save_group(Some(55), "Other", "ES"),
        Err(Invalid::Missing)
    );
    nav.save_group(Some(0), "Micro", "MES\nMNQ").unwrap();
    let encoded = serde_json::to_string(&nav.settings).unwrap();
    assert_eq!(
        serde_json::from_str::<Settings>(&encoded).unwrap(),
        nav.settings
    );
    nav.delete_group(0);
    assert!(nav.settings.groups.is_empty());
    assert_eq!(nav.settings.list, List::BuiltIn(Category::Indices));
    let mut invalid = nav.settings.clone();
    invalid.list = List::Own(8);
    assert_eq!(invalid.validate(), Err(Invalid::Missing));
    for n in 0..Group::MAX_GROUPS {
        nav.save_group(None, &format!("G{n}"), "ES").unwrap();
    }
    assert_eq!(nav.save_group(None, "G", "ES"), Err(Invalid::Limit));
    nav.settings.groups.push(Group {
        name: "Too many".into(),
        roots: vec![es()],
    });
    assert_eq!(nav.settings.validate(), Err(Invalid::Limit));
}

#[test]
fn overview_uses_only_the_visible_roots_and_never_assumes_a_front() {
    let mut nav = nav();
    nav.choose(List::BuiltIn(Category::Indices));
    let mut b = book(6);
    b.chains.insert(es(), chain(es(), 6, 10, 11));
    let mut rows = Rows::default();
    let s = snapshot(&b);
    rows.update(&nav, &s);
    let mut wants = Wants::default();
    for n in 0..4 {
        rows.get(n, &nav, &s).unwrap().want(&mut wants, &nav, &s);
    }
    assert_eq!(wants.details.len(), 2);
    assert_eq!(wants.details[1].root.symbol(), "MES");
    assert_eq!(
        wants.quotes.iter().map(|q| q.con_id).collect::<Vec<_>>(),
        [11, 12]
    );
    assert!(rows.get(2, &nav, &s).unwrap().key().is_none());
    nav.expand(nav.roots[1].clone());
    rows.update(&nav, &s);
    assert_eq!(rows.len(&nav), 0);
    assert!(rows.pinned(&nav, &s).is_none());
}

#[test]
fn different_listings_do_not_share_a_label_or_a_link_target() {
    let mut b = book(6);
    let mut nav = nav();
    let mut rows = Rows::default();
    for (text, label) in [
        ("ES\nES OTHER USD", "ES CME"),
        ("ES\nES CME EUR", "ES USD"),
        ("ES\nES OTHER EUR", "ES CME USD"),
    ] {
        nav.save_group((!nav.settings.groups.is_empty()).then_some(0), "Own", text)
            .unwrap();
        let other = nav.roots[1].clone();
        b.chains
            .insert(other.clone(), chain(other.clone(), 2, 90, 90));
        let s = snapshot(&b);
        rows.update(&nav, &s);
        let first = rows.get(0, &nav, &s).unwrap();
        let second = rows.get(2, &nav, &s).unwrap();
        assert!(words::title(&first, true).contains(label));
        for compact in [true, false] {
            assert_ne!(
                words::title(&first, compact),
                words::title(&second, compact)
            );
        }
        assert_ne!(
            words::narrow_title(&first, true),
            words::narrow_title(&second, true)
        );
        let inspected = Inspection::of(&first).read(&nav, &s).unwrap();
        assert!(words::title(&inspected, true).contains(label));
        let Some(Action::Link(target)) = second.action(Intent::Select, &s) else {
            panic!()
        };
        assert_eq!(target.month.root, other);
        assert_eq!(target.month.con_id, 90);
    }
    nav.choose(List::BuiltIn(Category::Indices));
    nav.expand(es());
    duplicate_delivery(&mut b);
    let s = snapshot(&b);
    rows.update(&nav, &s);
    for (i, id) in [(1, 11), (2, 121_177_356)] {
        let row = rows.get(i, &nav, &s).unwrap();
        assert!(words::title(&row, false).contains(&format!("#{id}")));
        let Some(Action::Link(target)) = row.action(Intent::Select, &s) else {
            panic!()
        };
        assert_eq!(target.month.con_id, id);
    }
    nav.mode(Mode::Spreads);
    rows.update(&nav, &s);
    let first = rows.get(0, &nav, &s).unwrap();
    let second = rows.get(1, &nav, &s).unwrap();
    assert_ne!(words::title(&first, true), words::title(&second, true));
    assert_ne!(
        words::narrow_title(&first, false),
        words::narrow_title(&second, false)
    );
}

#[test]
fn rotation_shares_the_continuous_line_and_focus_survives_reordering() {
    let mut nav = nav();
    let b = book(18);
    let mut rows = Rows::default();
    let s = snapshot(&b);
    nav.follow(es(), Some(15));
    rows.update(&nav, &s);
    assert_eq!(rows.locate(&nav, &s), Some(5));
    let mut wants = Wants::default();
    rows.pinned(&nav, &s).unwrap().want(&mut wants, &nav, &s);
    for n in 0..7 {
        rows.get(n, &nav, &s).unwrap().want(&mut wants, &nav, &s);
    }
    assert_eq!(wants.details.len(), 1);
    assert_eq!(wants.quotes.len(), 7);
    assert_eq!(wants.quotes[3].priority, Priority::Visible);
    assert_eq!(wants.quotes[4].priority, Priority::Rotate);
    assert_eq!(wants.quotes[5].priority, Priority::Focused);
    nav.settings.descending = true;
    assert_eq!(rows.locate(&nav, &s), Some(12));
    assert_eq!(
        rows.get(12, &nav, &s).unwrap().key(),
        Some(Selection::Month(15))
    );
    nav.follow(es(), None);
    assert_eq!(rows.locate(&nav, &s), Some(17));
    wants.clear(2);
    assert!(wants.details.is_empty() && wants.quotes.is_empty());
}

#[test]
fn continuous_and_spreads_have_no_month_action_and_link_the_exact_delivery_only() {
    let mut nav = nav();
    let mut b = book(9);
    b.quotes.remove(&16);
    let s = snapshot(&b);
    let mut rows = Rows::default();
    rows.update(&nav, &s);
    let pin = rows.pinned(&nav, &s).unwrap();
    let Action::Continuous { series, resolved } = pin.action(Intent::Select, &s).unwrap() else {
        panic!()
    };
    assert!(series.contains(".CONTFUT."));
    assert_eq!(resolved.month.local_symbol.as_ref(), "ESH7");
    assert!(pin.action(Intent::Trade, &s).is_none() && pin.action(Intent::Watch, &s).is_none());
    let row = rows.get(1, &nav, &s).unwrap();
    let Some(Action::Link(target)) = row.action(Intent::Select, &s) else {
        panic!()
    };
    assert_eq!(target.month.con_id, 11);
    assert_eq!(target.month.local_symbol.as_ref(), "ESM7");
    assert_eq!(target.revision, s.revision);
    assert_eq!(
        row.action(Intent::Trade, &s),
        Some(Action::Ticket {
            target: target.clone(),
            account: account()
        })
    );
    assert_eq!(
        row.action(Intent::Watch, &s),
        Some(Action::Watch { target, add: true })
    );
    nav.mode(Mode::Spreads);
    rows.update(&nav, &s);
    assert_eq!(rows.len(&nav), 8);
    let spread = rows.get(0, &nav, &s).unwrap();
    assert_eq!(spread.key(), Some(Selection::Spread(10, 11)));
    assert_eq!(spread.spread(s.now_ms).unwrap().last.unwrap().value, -45.75);
    assert!(
        spread.action(Intent::Trade, &s).is_none() && spread.action(Intent::Select, &s).is_none()
    );
    // A missing spread leg needs a live line. A daily close cannot fill the gap.
    let mut wants = Wants {
        trends: true,
        ..Wants::default()
    };
    for i in [0, 5] {
        rows.get(i, &nav, &s).unwrap().want(&mut wants, &nav, &s);
    }
    assert!(wants.history.is_empty());
    assert_eq!(wants.quotes.len(), 3);
    assert_eq!(wants.quotes[0].priority, Priority::Visible);
    assert_eq!(wants.quotes[2].priority, Priority::Rotate);
}

#[test]
fn inspection_is_bound_to_its_delivery_and_both_spread_legs() {
    let mut nav = nav();
    let mut b = book(6);
    nav.settings.descending = true;
    let mut rows = Rows::default();
    let s = snapshot(&b);
    rows.update(&nav, &s);
    let month = rows.inspect(&nav, &s);
    assert_eq!(month, Inspection::Month(es(), 10));
    nav.follow(es(), Some(99));
    assert_eq!(rows.inspect(&nav, &s), Inspection::Missing);
    nav.follow(es(), None);
    let continuous = rows.inspect(&nav, &s);
    assert_eq!(continuous, Inspection::Continuous(es(), 10));
    nav.mode(Mode::Spreads);
    nav.selection = Some(Selection::Spread(10, 12));
    rows.update(&nav, &s);
    let pair = rows.inspect(&nav, &s);
    assert_eq!(pair, Inspection::Spread(es(), 10, 12));
    assert_eq!(pair.read(&nav, &s).unwrap().key(), nav.selection);
    assert!(rows.locate(&nav, &s).is_some());
    let front = Inspection::Month(es(), 10);
    assert_eq!(
        front.read(&nav, &s).unwrap().key(),
        Some(Selection::Month(10))
    );

    b.chains.insert(es(), chain(es(), 6, 10, 11));
    let s = snapshot(&b);
    rows.update(&nav, &s);
    assert!(pair.read(&nav, &s).is_none());
    assert!(rows.locate(&nav, &s).is_none());
    assert!(continuous.read(&nav, &s).is_none());
    assert_eq!(
        month.read(&nav, &s).unwrap().key(),
        Some(Selection::Month(10))
    );
    b.chains.insert(es(), chain(es(), 5, 11, 11));
    assert!(month.read(&nav, &snapshot(&b)).is_none());
}

#[test]
fn expiry_filter_handles_clock_changes_and_excludes_incompatible_calendar_pairs() {
    use crate::model::futures::{Chain, Terms};
    let mut nav = nav();
    let mut b = book(4);
    let mut months = b.chains[&es()].months().to_vec();
    Arc::make_mut(&mut months[0]).stops_ms = Some(now() + 1_000);
    Arc::make_mut(&mut months[1]).terms = Terms::new(Some(5.0), 0.25, 1);
    b.chains.insert(
        es(),
        Arc::new(Chain::new(es(), 1, now() - 5_000, false, months, Some(10))),
    );
    let mut s = snapshot(&b);
    let mut rows = Rows::default();
    nav.mode(Mode::Spreads);
    rows.update(&nav, &s);
    assert_eq!(rows.len(&nav), 2);
    assert_eq!(
        rows.get(0, &nav, &s).unwrap().key(),
        Some(Selection::Spread(10, 12))
    );
    assert!(Inspection::Spread(es(), 10, 11).read(&nav, &s).is_none());
    s.now_ms += 1_000;
    rows.update(&nav, &s);
    assert_eq!(rows.len(&nav), 0);
    s.now_ms -= 500;
    rows.update(&nav, &s);
    assert_eq!(rows.len(&nav), 2);
    nav.mode(Mode::Months);
    rows.update(&nav, &s);
    assert_eq!(rows.get(2, &nav, &s).unwrap().role, rows::Role::Next);
}

#[test]
fn stale_permissions_wrong_endpoints_and_nonready_states_cannot_target_a_ticket() {
    let nav = nav();
    let mut b = book(3);
    let mut rows = Rows::default();
    let mut s = snapshot(&b);
    rows.update(&nav, &s);
    let row = rows.get(0, &nav, &s).unwrap();
    let pin = rows.pinned(&nav, &s).unwrap();
    for state in [
        State::Loading,
        State::Asleep,
        State::Lost(Recovery::TakeBack),
        State::ReadOnly(Reason::OtherSender),
    ] {
        s.state = state;
        assert_eq!(
            row.action(Intent::Select, &s).is_some(),
            matches!(state, State::ReadOnly(_))
        );
        assert!(row.action(Intent::Trade, &s).is_none());
        assert_eq!(
            row.action(Intent::Watch, &s).is_some(),
            matches!(state, State::ReadOnly(_))
        );
        let mut wants = Wants::default();
        row.want(&mut wants, &nav, &s);
        assert_eq!(
            wants.quotes.is_empty(),
            matches!(state, State::Asleep | State::Lost(_))
        );
    }
    s.state = State::Ready;
    s.generation = 2;
    assert!(row.action(Intent::Trade, &s).is_none());
    s.generation = 1;
    let mut replaced = row.clone();
    replaced.near.as_mut().unwrap().generation = 0;
    assert!(replaced.action(Intent::Trade, &s).is_none());
    let mut disabled = row.clone();
    disabled.near.as_mut().unwrap().access = Err(Reason::UnknownListing);
    assert!(disabled.action(Intent::Trade, &s).is_none());
    s.now_ms += 900_000;
    assert!(row.action(Intent::Trade, &s).is_none());
    let mut s = snapshot(&b);
    s.account = Some(Account {
        paper: false,
        ..account()
    });
    assert!(row.action(Intent::Trade, &s).is_none());
    assert_eq!(
        s.permission(&row.near.as_ref().unwrap().month),
        Err(Reason::UnknownListing)
    );
    b.generation = 2;
    assert!(snapshot(&b).chain(&es()).is_none());
    b.generation = 1;
    b.permissions.get_mut(&10).unwrap().value.listing = "CBOT".into();
    assert!(row.action(Intent::Trade, &snapshot(&b)).is_none());
    b.permissions.get_mut(&10).unwrap().value.listing = "CME".into();
    b.permissions.get_mut(&10).unwrap().value.verdict = Err(Reason::CanadianListing);
    assert!(row.action(Intent::Trade, &snapshot(&b)).is_none());
    b.chains.insert(es(), chain(es(), 3, 10, 11));
    assert!(pin.action(Intent::Select, &snapshot(&b)).is_none());
    b.watchlist.clear();
    assert!(row.action(Intent::Watch, &snapshot(&b)).is_none());
}

#[test]
fn margin_is_daily_for_one_allowed_front_and_a_single_confirmed_account() {
    let mut b = book(3);
    let c = b.chains[&es()].clone();
    let f = c.front(now()).unwrap();
    let s = snapshot(&b);
    let key = s.margin(f).0.unwrap();
    assert_eq!(key.con_id, 10);
    assert_eq!(s.margin(c.next(now()).unwrap()), (None, None));
    let mut different = (**f).clone();
    different.terms.multiplier = Some(5.0);
    assert_eq!(s.margin(&different), (None, None));
    b.generation = 2;
    assert_eq!(snapshot(&b).margin(f), (None, None));
    b.generation = 1;
    b.permissions.get_mut(&10).unwrap().value.verdict = Err(Reason::CanadianListing);
    assert_eq!(snapshot(&b).margin(f), (None, None));
    b.permissions.get_mut(&10).unwrap().value.verdict = Ok(());
    let mut s = snapshot(&b);
    s.now_ms += 900_000;
    assert_eq!(s.margin(f), (None, None));
    s.now_ms = now();
    s.private = true;
    assert_eq!(s.margin(f), (None, None));
    s.private = false;
    s.state = State::ReadOnly(Reason::ApiReadOnly);
    assert_eq!(s.margin(f), (None, None));
    b.margins.insert(key, Sample::new(Margin::Checking, now()));
    assert_eq!(snapshot(&b).margin(f).0, None);
    b.margins
        .insert(key, Sample::new(Margin::Unavailable, now()));
    assert_eq!(snapshot(&b).margin(f).0, None);
    margin(&mut b);
    assert!(matches!(
        snapshot(&b).margin(f).1.unwrap().value,
        Margin::Reported { .. }
    ));
    b.margins.get_mut(&key).unwrap().value = Margin::Reported {
        initial: f64::MAX,
        maintenance: 1.0,
        currency: "USD".into(),
    };
    assert_eq!(snapshot(&b).margin(f).1.unwrap().value, Margin::Unavailable);
    b.margins.get_mut(&key).unwrap().at_ms -= 86_400_000;
    assert_eq!(snapshot(&b).margin(f).0, Some(key));
    margin(&mut b);
    let other = Account {
        key: 99,
        ..account()
    };
    b.permissions.get_mut(&10).unwrap().value.account = other;
    let mut s = snapshot(&b);
    s.account = Some(other);
    assert_eq!(s.margin(f).0.unwrap().account, other);
    assert_eq!(s.margin(f).1, None);
}

#[test]
fn expired_months_are_visible_on_request_but_cannot_consume_a_line() {
    let mut b = book(2);
    let old = b.chains[&es()].clone();
    let mut months = old.months().to_vec();
    let mut former = (*months[0]).clone();
    former.stops_ms = Some(now() - 500);
    months[0] = Arc::new(former);
    b.chains.insert(
        es(),
        Arc::new(crate::model::futures::Chain::new(
            es(),
            1,
            now(),
            true,
            months,
            Some(11),
        )),
    );
    let mut nav = nav();
    let mut rows = Rows::default();
    let s = snapshot(&b);
    rows.update(&nav, &s);
    assert_eq!(rows.len(&nav), 1);
    nav.settings.expired = true;
    rows.update(&nav, &s);
    assert_eq!(rows.len(&nav), 2);
    let row = rows.get(0, &nav, &s).unwrap();
    let mut wants = Wants::default();
    row.want(&mut wants, &nav, &s);
    assert!(wants.quotes.is_empty() && wants.details[0].expired);
    assert!(row.action(Intent::Trade, &s).is_none());
}
