use super::*;
use jiff::{civil::date, tz::TimeZone};

fn ms(s: &str) -> i64 {
    s.parse::<Timestamp>().unwrap().as_millisecond()
}

fn hours() -> Hours {
    Hours::new(
        TimeZone::get("America/Chicago").unwrap(),
        [
            ("2027-03-14T22:00Z", "2027-03-15T12:45Z"),
            ("2027-03-15T13:30Z", "2027-03-15T21:00Z"),
            ("2027-03-15T22:00Z", "2027-03-16T21:00Z"),
            ("2027-03-16T22:00Z", "2027-03-17T21:00Z"),
            ("2027-03-17T22:00Z", "2027-03-18T21:00Z"),
            ("2027-03-18T22:00Z", "2027-03-19T21:00Z"),
            ("2027-03-21T22:00Z", "2027-03-22T21:00Z"),
            ("2027-03-22T22:00Z", "2027-03-23T21:00Z"),
        ]
        .map(|(a, b)| Session {
            start_ms: ms(a),
            end_ms: ms(b),
        })
        .into(),
    )
}

fn contract(id: i32, month: i8) -> Contract {
    Contract {
        root: Root::parse("/ES1!").unwrap(),
        con_id: id,
        local_symbol: match month {
            3 => "ESH7",
            6 => "ESM7",
            _ => "ESU7",
        }
        .into(),
        delivery: date(2027, month, 1),
        last_trade: Some(date(2027, month, 19)),
        expiration: Some(date(2027, month, 19)),
        first_notice: None,
        stops_ms: None,
        terms: Terms::new(Some(50.0), 0.25, 1),
        hours: hours(),
        listing: Some("CME".into()),
    }
}

#[test]
fn preset_and_own_families_preserve_listing_identity() {
    let symbols: Vec<_> = Category::Indices
        .roots()
        .map(|r| r.symbol().to_owned())
        .collect();
    assert_eq!(
        symbols,
        ["ES", "MES", "NQ", "MNQ", "YM", "MYM", "RTY", "M2K", "VXM"]
    );
    for category in Category::ALL {
        assert!(category.roots().count() >= 3);
    }
    assert_eq!(Root::parse("6E").unwrap().ib_symbol(), "EUR");
    assert_eq!(Root::parse("/EUR1!"), Root::parse("6E"));
    assert_eq!(Root::parse("eur CME USD"), Root::parse("6E"));
    assert_eq!(Root::parse("EUR OTHER USD").unwrap().symbol(), "EUR");
    assert_eq!(Root::parse("6E OTHER USD").unwrap().ib_symbol(), "6E");
    assert_eq!(Root::parse("VIX CFE USD").unwrap().ib_symbol(), "VIX");
    assert_eq!(Root::parse("VIX CFE USD"), Root::parse("VX"));
    assert!(Root::parse(&format!("ES{}", " ".repeat(Root::MAX_INPUT))).is_none());
    assert_eq!(Root::parse("hsi hkfe hkd").unwrap().currency(), "HKD");
    for bad in [
        "",
        "ES.",
        "//ES",
        "ES1!1!",
        "HSI",
        "HSI HKFE",
        "HSI HKFE HKD more",
        "ES SMART USD",
        "ES CME U",
        "ES CME CAD.USD",
        "ES ſmart USD",
        "ES CME UſD",
        "ES CME ßD",
        "ES CME U2D",
        "ES\nCME USD",
        "@ HKFE HKD",
        "∀ CME USD",
    ] {
        assert_eq!(Root::parse(bad), None, "{bad}");
    }
    let mut group = Group {
        name: "Energy".into(),
        roots: vec![Root::parse("CL").unwrap()],
    };
    group.roots.push(Root::parse("CL OTHER EUR").unwrap());
    assert!(group.valid());
    let text = serde_json::to_string(&group).unwrap();
    assert_eq!(serde_json::from_str::<Group>(&text).unwrap(), group);
    assert!(serde_json::from_str::<Group>(&text.replace("NYMEX", "SMART")).is_err());
    group.roots.push(Root::parse("cl").unwrap());
    assert!(!group.valid());
    group.roots.pop();
    group.name = "Bad\u{202e}name".into();
    assert!(!group.valid());
}

#[test]
fn roll_follows_the_confirmed_contract_even_while_an_earlier_month_trades() {
    let now = ms("2027-03-15T16:00Z");
    let make = |id, rows: Vec<Contract>| {
        Chain::new(
            Root::parse("ES").unwrap(),
            3,
            now,
            false,
            rows.into_iter().map(Arc::new).collect(),
            id,
        )
    };
    let rows = vec![
        contract(2, 6),
        contract(1, 3),
        contract(3, 9),
        contract(2, 6),
    ];
    let chain = make(Some(2), rows.clone());
    assert_eq!(chain.months().len(), 3);
    assert_eq!(chain.front(now).unwrap().delivery, date(2027, 6, 1));
    assert_eq!(chain.next(now).unwrap().con_id, 3);
    assert!(chain.front(now - 1).is_none());
    assert!(chain.current(3, now));
    assert!(!chain.current(4, now));
    assert!(!chain.current(3, now + 900_000));
    assert!(!chain.current(3, now - 1));
    assert_ne!(
        chain.continuous_symbol(now),
        chain.front(now).unwrap().symbol()
    );
    assert!(make(None, rows.clone()).front(now).is_none());
    assert!(make(Some(4), rows.clone()).continuous_symbol(now).is_none());
    let mut conflict = rows.clone();
    conflict.push(contract(2, 3));
    assert!(make(Some(2), conflict).front(now).is_none());
    let mut two = rows;
    two.push(contract(5, 9));
    assert!(make(Some(2), two).next(now).is_none());
}

#[test]
fn expiry_uses_the_exchange_clock_and_last_trade_cutoff_and_history_has_a_limit() {
    let mut cl = contract(7, 1);
    cl.root = Root::parse("CL").unwrap();
    cl.local_symbol = "CLF7".into();
    cl.last_trade = Some(date(2026, 12, 21));
    cl.expiration = Some(date(2026, 12, 22));
    let start = ms("2026-12-21T02:00Z");
    let stop = ms("2026-12-21T19:30Z");
    assert_eq!(cl.days_to_expiry(start), Some(2));
    assert!(!cl.active(stop - 1)); // date alone is not a clock
    cl.stops_ms = Some(stop);
    assert!(cl.active(stop - 1));
    assert!(!cl.active(stop));
    let mut incomplete = cl.clone();
    incomplete.last_trade = None;
    incomplete.stops_ms = None;
    assert!(!incomplete.active(start));
    // A cutoff on the following day cannot validate trading on an
    // inconsistent, earlier expiry day.
    incomplete.last_trade = Some(date(2026, 12, 23));
    incomplete.stops_ms = Some(ms("2026-12-23T19:30Z"));
    assert!(!incomplete.active(ms("2026-12-22T15:30Z")));
    let load = |at, expired| {
        Chain::new(
            cl.root.clone(),
            1,
            at,
            expired,
            vec![Arc::new(cl.clone())],
            Some(7),
        )
    };
    assert!(load(stop, false).months().is_empty());
    assert_eq!(load(stop, true).months()[0].delivery, date(2027, 1, 1));
    assert!(load(stop, true).front(stop).is_none());
    assert!(load(ms("2028-12-23T12:00Z"), true).months().is_empty());
    assert_eq!(load(ms("2028-12-22T12:00Z"), true).months().len(), 1);
}

#[test]
fn split_hours_breaks_weekends_and_early_notice() {
    let hours = hours();
    let evening = ms("2027-03-14T23:00Z");
    assert_eq!(hours.trading_day(evening), Some(date(2027, 3, 15)));
    let split = hours.window(evening).unwrap().pause.unwrap();
    assert_eq!(split.end_ms - split.start_ms, 45 * 60_000);
    assert_eq!(hours.trading_day(split.start_ms), None);
    assert!(hours.window(split.end_ms).unwrap().is_open);
    let pause = hours.window(ms("2027-03-15T21:01Z")).unwrap();
    assert!(!pause.is_open);
    assert_eq!(pause.pause.unwrap().end_ms, ms("2027-03-15T22:00Z"));
    assert_eq!(hours.window(ms("2027-03-20T18:00Z")).unwrap().pause, None);
    let mut c = contract(4, 6);
    let now = ms("2027-03-15T14:00Z");
    assert!(!c.roll_hint(now));
    c.first_notice = Some(date(2027, 3, 22));
    assert!(c.roll_hint(now)); // Monday to Monday, two sessions on the 15th
    c.first_notice = Some(date(2027, 3, 23));
    assert!(!c.roll_hint(now));
    c.first_notice = Some(date(2027, 3, 14));
    assert!(c.roll_hint(now));
    let mut malformed = hours.sessions().to_vec();
    malformed[0].end_ms = malformed[1].end_ms;
    assert!(
        Hours::new(TimeZone::UTC, malformed)
            .window(evening)
            .is_none()
    );
}

#[test]
fn a_tick_in_market_units_has_the_right_cash_value() {
    let corn = Terms::new(Some(5000.0), 0.0025, 100);
    assert_eq!(corn.tick(), Some(0.25));
    assert_eq!(corn.tick_value(), Some(12.5));
    assert_eq!(corn.notional(449.0), Some(22_450.0));
    assert_eq!(Terms::new(Some(0.1), 5.0, 1).tick_value(), Some(0.5));
    assert_eq!(
        Terms::new(Some(1000.0), 0.01, 1).notional(-14.5),
        Some(-14_500.0)
    );
    assert_eq!(Terms::new(Some(1000.0), 0.01, 0).notional(10.0), None);
    for bad in [f64::NAN, f64::MAX, f64::INFINITY, 0.0, -1.0] {
        assert_eq!(Terms::new(Some(bad), 1.0, 1).tick_value(), None);
        assert_eq!(Terms::new(Some(1.0), bad, 1).tick(), None);
    }
}

#[test]
fn change_is_for_the_right_session_and_knows_what_was_used() {
    let day = date(2027, 3, 15);
    let now = ms("2027-03-15T14:00Z");
    let c = contract(1, 3);
    let mut q = Quote {
        last: Some(Sample::new(-18.0, now)),
        reference: Some(Sample::new((day, Reference::Settlement(-20.0)), now - 10)),
        ..Quote::default()
    };
    assert_eq!(q.change(&c, now), None);
    q.trade_time_known = true;
    assert_eq!(
        q.change(&c, now),
        Some((Reference::Settlement(-20.0), 10.0))
    );
    assert_eq!(q.change(&c, now - 1), None);
    assert_eq!(q.change(&c, now + 86_400_000), None);
    assert!(q.change(&c, ms("2027-03-15T21:01Z")).is_some());
    assert_eq!(q.change(&c, ms("2027-03-16T21:01Z")), None);
    assert_eq!(q.change(&c, ms("2027-03-28T17:00Z")), None);
    q.volume = Some(Sample::new(123, now));
    assert_eq!(q.volume_at(&c, now - 1), None);
    assert_eq!(q.volume_at(&c, ms("2027-03-15T21:59:59Z")), q.volume);
    assert_eq!(q.volume_at(&c, ms("2027-03-15T22:00Z")), None);
    q.volume = Some(Sample::new(0, ms("2027-03-15T22:00Z")));
    assert_eq!(q.volume_at(&c, ms("2027-03-16T12:01Z")), q.volume);
    let mut no_sessions = c.clone();
    no_sessions.hours = Hours::new(TimeZone::UTC, vec![]);
    assert_eq!(q.volume_at(&no_sessions, ms("2027-03-15T22:01Z")), q.volume);
    assert_eq!(q.volume_at(&no_sessions, ms("2027-03-16T12:01Z")), None);
    q.reference = Some(Sample::new((day, Reference::PreviousClose(15.0)), now));
    assert!(matches!(
        q.change(&c, now),
        Some((Reference::PreviousClose(_), _))
    ));
    for bad in [0.0, f64::NAN, f64::MAX] {
        q.reference = Some(Sample::new((day, Reference::Settlement(bad)), now));
        assert_eq!(q.change(&c, now), None);
    }
}

#[test]
fn indicative_spreads_cross_sides_and_refuse_incoherent_legs() {
    let now = ms("2027-03-15T14:00Z");
    let (near, mut far) = (contract(1, 3), contract(2, 6));
    let quotes = |v: f64, at| Quote {
        feed: Feed::Live,
        last: Some(Sample::new(v, at)),
        bid: Some(Sample::new(v - 0.25, at)),
        ask: Some(Sample::new(v + 0.5, at)),
        trade_time_known: true,
        ..Quote::default()
    };
    let a = quotes(100.0, now);
    let mut b = quotes(101.0, now - 3000);
    let spread = |c: &Contract, q: &Quote, t| Spread::between((&near, &a), (c, q), t);
    let s = spread(&far, &b, now).unwrap();
    assert_eq!(s.last, Some(Sample::new(-1.0, now - 3000)));
    assert_eq!(s.bid.unwrap().value, -1.75);
    assert_eq!(s.ask.unwrap().value, -0.25);
    assert!(spread(&far, &b, now + 40_000).is_none());
    assert!(spread(&far, &quotes(101.0, now - 6000), now).is_none());
    assert!(spread(&near, &b, now).is_none());
    b.feed = Feed::Delayed;
    assert!(spread(&far, &b, now).is_none());
    let mut delayed = a.clone();
    delayed.feed = Feed::Delayed;
    let delayed_spread = |t| Spread::between((&near, &delayed), (&far, &b), t);
    assert!(delayed_spread(now + 27_000).unwrap().bid.is_some());
    let prices = delayed_spread(now + 900_000).unwrap();
    assert_eq!(prices.last.unwrap().value, -1.0);
    assert!(prices.bid.is_none() && prices.ask.is_none());
    assert!(delayed_spread(now + 1_800_000).is_none());
    b.feed = Feed::Live;
    far.terms.multiplier = Some(5.0);
    assert!(spread(&far, &b, now).is_none());
    far.terms = near.terms;
    far.root = Root::parse("CL").unwrap();
    assert!(spread(&far, &b, now).is_none());
    b.bid = Some(Sample::new(200.0, now));
    assert_eq!(b.sides(now), (None, None));
}

#[test]
fn trends_keep_only_the_newest_valid_points_and_apply_corrections() {
    let mut points: Vec<_> = (1..=40).rev().map(|t| Sample::new(5.0, t)).collect();
    points.extend([
        Sample::new(6.0, 40),
        Sample::new(f64::NAN, 41),
        Sample::new(f64::MAX, 42),
    ]);
    let trend = Trend::new(points);
    assert_eq!(trend.points().len(), Trend::MAX);
    assert_eq!(trend.points().first().unwrap().at_ms, 9);
    assert!(trend.through(8).is_empty());
    assert_eq!(trend.through(10).len(), 2);
    assert_eq!(trend.points().last(), Some(&Sample::new(6.0, 40)));
}

#[test]
fn daily_history_uses_completed_sessions_and_never_substitutes_a_delivery_month() {
    let mut m = contract(4, 3);
    let evening = ms("2027-03-14T22:03Z");
    let key = HistoryKey::for_month(&m, 7, evening).unwrap();
    assert_eq!(key.through, date(2027, 3, 14));
    assert!(!key.expired);
    assert_eq!(key.con_id, 4);
    assert_eq!(key.generation, 7);
    let june = contract(5, 6);
    let through = |stamp| HistoryKey::for_month(&june, 7, ms(stamp)).unwrap().through;
    // The morning pause is within one trading session. Closing for the
    // day and for the weekend both finish that session's bar.
    assert_eq!(through("2027-03-14T14:00Z"), date(2027, 3, 13));
    assert_eq!(through("2027-03-15T13:00Z"), date(2027, 3, 14));
    assert_eq!(through("2027-03-15T21:00Z"), date(2027, 3, 15));
    assert_eq!(through("2027-03-20T16:00Z"), date(2027, 3, 19));
    assert_eq!(through("2027-03-21T20:00Z"), date(2027, 3, 19));
    let point = |day, close| DailyClose {
        day,
        close,
        volume: Some(53),
    };
    let mut bars = (0..40)
        .rev()
        .map(|n| point(key.through.checked_sub(n.days()).unwrap(), 42.0))
        .collect::<Vec<_>>();
    bars.swap(10, 30);
    bars.push(point(date(2027, 3, 15), 99.0));
    bars.push(point(key.through, -2.5));
    bars.push(point(key.through, f64::MAX));
    let history = History::new(key, evening, bars);
    assert_eq!(history.days().len(), 32);
    assert!(history.days().windows(2).all(|w| w[0].day < w[1].day));
    assert_eq!(
        history.days()[0].day,
        key.through.checked_sub(31.days()).unwrap()
    );
    assert_eq!(history.days().last(), Some(&point(key.through, -2.5)));
    m.stops_ms = Some(ms("2027-03-19T13:30Z"));
    let end = ms("2027-03-25T12:00Z");
    let key = HistoryKey::for_month(&m, 7, end).unwrap();
    assert!(key.expired);
    assert_eq!(key.through, date(2027, 3, 19));
    assert_eq!(m.hours.day_end(key.through), Some(ms("2027-03-20T05:00Z")));
    assert!(HistoryKey::for_month(&m, 7, ms("2029-03-20T15:10Z")).is_none());
    // A corrected early close may precede the advertised expiry.
    m.stops_ms = Some(ms("2027-03-18T14:00Z"));
    let today = HistoryKey::for_month(&m, 7, ms("2027-03-18T15:00Z")).unwrap();
    assert_eq!(today.through, date(2027, 3, 18));
    m.hours = Hours::default();
    assert!(HistoryKey::for_month(&m, 7, end).is_none());
}
