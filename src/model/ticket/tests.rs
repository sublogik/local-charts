use super::{fixtures::*, *};

#[test]
fn prices_follow_the_route_across_band_edges() {
    let bands = [
        Band {
            low: Number::ZERO,
            tick: n("0.01"),
        },
        Band {
            low: n("5"),
            tick: n("0.05"),
        },
    ];
    assert_eq!(step(&bands, n("5"), false), Some(n("4.99")));
    assert_eq!(step(&bands, n("4.99"), true), Some(n("5")));
    assert_eq!(snap(&bands, n("5.026")), Some(n("5.05")));
    assert!(!on_tick(&bands, n("5.01")));
    assert_eq!(snap(&[], n("5")), None);
    let mut bad = bands;
    bad[1].low = Number::ZERO;
    assert!(!valid_bands(&bad));
    bad[1].low = n("5");
    bad[1].tick = Number::ZERO;
    assert_eq!(snap(&bad, n("7")), None);
    for raw in [
        "-1",
        "1,000.01",
        "1e2",
        "NaN",
        "0",
        "1.00000000001",
        "1_000",
    ] {
        assert!(positive(raw).is_none(), "{raw}");
    }
    assert_eq!(positive("1,01"), Some(n("1.01")));
}

#[test]
fn exact_whole_shares_keep_the_usd_remainder() {
    let s = sample();
    let mut d = Draft {
        amount: "1000".into(),
        dollars: true,
        ..draft()
    };
    let r = d.request(&s, false).unwrap();
    assert_eq!(r.quantity, 8);
    assert_eq!(r.conversion.unwrap().left, n("28.80"));
    d.amount = "121.39".into();
    assert_eq!(d.request(&s, false), Err(Issue::Size));
    d.dollars = false;
    assert_eq!(d.request(&s, false), Err(Issue::Size));
    d.dollars = true;
    d.amount = "1000".into();
    d.fields.kind = Kind::Stop;
    d.fields.trigger = "150".into();
    let stop = d.request(&s, false).unwrap();
    assert_eq!(stop.quantity, 8);
    assert_eq!(stop.conversion.as_ref().unwrap().price, n("121.45"));
    assert_eq!(stop.conversion.as_ref().unwrap().left, n("28.40"));
    let mut changed = s.clone();
    Arc::make_mut(&mut changed.quote)
        .ask
        .as_mut()
        .unwrap()
        .price = n("125");
    assert_eq!(stop.current(&changed), Err(Issue::Moved));
    d.fields.kind = Kind::StopLimit;
    d.fields.limit = "160".into();
    let stop = d.request(&s, false).unwrap();
    assert_eq!(stop.quantity, 6);
    assert_eq!(stop.conversion.as_ref().unwrap().left, n("40"));
    assert_eq!(stop.current(&changed), Ok(()));
    let mut contract = s.market.contract.clone();
    contract.currency = "EUR".into();
    d.dollars = true;
    assert_eq!(d.quantity(&contract, n("1")), Err(Issue::Dollars));
}

#[test]
fn both_cuts_are_visible_and_the_largest_slice_stays_covered() {
    let s = sample();
    let mut d = bracket();
    let r = d.request(&s, false).unwrap();
    assert_eq!(r.exits.gap(), 30);
    assert_eq!(r.reward_risk(), Some((n("710"), n("-390"))));
    assert_eq!(gap_percent(1, 3), n("33.34"));
    assert_eq!(gap_percent(1, 2_000_000_000), n("0.01"));
    assert_eq!(r.legs().count(), 7);
    let plan = r
        .legs()
        .map(|l| {
            (
                l.role,
                l.pair,
                l.quantity,
                l.child,
                l.timing != Timing::Initial,
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        plan,
        [
            (Role::Entry, 0, 100, false, false),
            (Role::Stop(1), 1, 100, true, false),
            (Role::Stop(1), 3, 20, false, true),
            (Role::Target(3), 3, 20, false, true),
            (Role::Stop(1), 2, 30, false, true),
            (Role::Target(2), 2, 30, false, true),
            (Role::Target(1), 1, 50, false, true),
        ]
    );
    assert_eq!(r.layout.master.unwrap().retained, 50);
    d.stops = vec![
        step_at(Kind::Stop, "115", "40"),
        step_at(Kind::Stop, "118", "60"),
    ];
    let c = Coverage::new(&d.targets, &d.stops, 100).unwrap();
    assert_eq!(
        c.slices.iter().map(|s| s.quantity).collect::<Vec<_>>(),
        [40, 10, 30, 20]
    );
    let r = d.request(&s, false).unwrap();
    assert!(r.exits.different_stops);
    assert_eq!(r.exits.master.unwrap().trigger, Some(n("118")));
    d.targets.truncate(1);
    d.stops = bracket().stops;
    assert_eq!(d.request(&s, false), Err(Issue::Gap));
    d.method = Method::Alerts;
    let r = d.request(&s, false).unwrap();
    assert_eq!(r.exits.gap(), 0);
    assert_eq!(r.legs().count(), 2);
    assert_eq!(r.legs().last().unwrap().quantity, 100);
    d.stops[0].amount = "99".into();
    assert_eq!(d.request(&s, false), Err(Issue::SingleStop));
    d.method = Method::Master;
    assert_eq!(d.request(&s, false), Err(Issue::SingleStop));
}

#[test]
fn whole_share_rounding_mixed_sizes_and_partial_coverage() {
    let mut d = bracket();
    d.targets[0].percent = false;
    d.targets[0].amount = "5".into();
    let c = Coverage::new(&d.targets, &[], 11).unwrap();
    assert_eq!(c.targets, [5, 3, 2]);
    assert_eq!(c.uncovered, 11);
    d.targets[0].amount = "6".into();
    assert_eq!(Coverage::new(&d.targets, &[], 11), Err(Issue::Excess));
    assert_eq!(
        Coverage::new(&bracket().targets, &[], 2),
        Err(Issue::ZeroStep)
    );
    assert_eq!(
        Coverage::new(&bracket().targets, &[], 101).unwrap().targets,
        [51, 30, 20]
    );
}

#[test]
fn protection_is_never_counted_twice_or_assumed_from_a_label() {
    let mut s = sample();
    let mut d = bracket();
    d.existing = true;
    d.method = Method::Existing;
    let b = Arc::make_mut(&mut s.book);
    b.position.held = n("100.3");
    b.position.reserved = n("20.9");
    b.position.protected = n("20");
    b.unconfirmed = true;
    assert_eq!(draft().request(&s, false), Err(Issue::Unconfirmed));
    assert_eq!(s.available(), Ok(79));
    assert_eq!(d.request(&s, false), Err(Issue::Excess));
    d.amount = "79".into();
    assert!(
        d.request(&s, false)
            .unwrap()
            .legs()
            .all(|l| l.side == Side::Sell)
    );
    let r = d.request(&s, false).unwrap();
    assert_eq!(
        r.position_if_filled(),
        Margin {
            now: Some(n("100.3")),
            change: Some(n("-79")),
            after: Some(n("21.3"))
        }
    );
    d.stops[0].amount = "40".into();
    d.targets.truncate(1);
    let partial = d.request(&s, false).unwrap();
    assert_eq!(partial.position_if_filled().after, Some(n("60.3")));
    let p = accepted(&s, r.clone());
    assert_eq!(p.check(&s, &r), Ok(()));
    let mut partial = s.clone();
    let b = Arc::make_mut(&mut partial.book);
    b.position.protected = n("45");
    assert_eq!(partial.available(), Ok(55));
    assert_eq!(p.check(&partial, &r), Err(Issue::Changed));
    Arc::make_mut(&mut s.book).unconfirmed = false;
    assert_eq!(p.check(&s, &r), Err(Issue::Changed));
    Arc::make_mut(&mut s.book).unconfirmed = true;
    Arc::make_mut(&mut s.book).position.average = Some(n("111"));
    assert_eq!(p.check(&s, &r), Err(Issue::Changed));
    Arc::make_mut(&mut s.book).exercise_conflict = true;
    assert_eq!(d.request(&s, false), Err(Issue::Conflict));
}

#[test]
fn one_contract_may_not_have_more_than_fifteen_orders_on_a_side() {
    let mut s = sample();
    let o = order(&s, 5, Role::Unknown, Kind::Limit, "130");
    Arc::make_mut(&mut s.book).orders = vec![o; 10].into();
    assert_eq!(bracket().request(&s, false), Err(Issue::Capacity));
    let o = Working {
        side: Side::Buy,
        ..order(&s, 6, Role::Entry, Kind::Limit, "120")
    };
    Arc::make_mut(&mut s.book).orders = vec![o; 14].into();
    assert!(draft().request(&s, false).is_ok());
    let o = s.book.orders[0].clone();
    Arc::make_mut(&mut s.book).orders = vec![o; 15].into();
    assert_eq!(draft().request(&s, false), Err(Issue::Capacity));
}

#[test]
fn exchange_and_paper_proof_gates_survive_an_incorrect_country_hint() {
    let mut s = sample();
    for exchange in ["TSX", "VENTURE", "TSE", "MX", "CSE", "Cboe Canada", "XTSE"] {
        Arc::make_mut(&mut s.market).contract.exchange = exchange.into();
        assert_eq!(draft().request(&s, false), Err(Issue::Canadian));
    }
    Arc::make_mut(&mut s.market).contract.exchange = "SMART".into();
    assert_eq!(s.access(), Err(Issue::UnknownListing));
    Arc::make_mut(&mut s.market).contract.listing = Listing::Canadian;
    assert_eq!(s.access(), Err(Issue::Canadian));
    let mut s = sample();
    Arc::make_mut(&mut s.market).proof = Proof::default();
    assert_eq!(bracket().request(&s, false), Err(Issue::Pairs));
    let mut d = draft();
    d.session = Session::EarlyAndDay;
    assert_eq!(d.request(&s, false), Err(Issue::Session));
    d.session = Session::AllWeek;
    assert_eq!(d.request(&s, false), Err(Issue::Weekend));
    d.session = Session::Extended;
    d.fields = step_at(Kind::Stop, "125", "100").fields;
    assert_eq!(d.request(&s, false), Err(Issue::ExtendedStop));
    d.fields.kind = Kind::StopLimit;
    d.fields.limit = "126".into();
    assert!(d.request(&s, false).is_ok());
}

#[test]
fn acceptance_is_bound_to_the_entire_order_and_all_legs() {
    let s = sample();
    let r = bracket().request(&s, false).unwrap();
    let p = accepted(&s, r.clone());
    assert!(p.check(&s, &r).is_ok());
    let mut other = r.clone();
    other.quantity = 99;
    assert_eq!(p.check(&s, &other), Err(Issue::Changed));
    for decision in [
        Decision::WarningOnly("wait".into()),
        Decision::Waiting,
        Decision::Refused {
            code: 201,
            reason: "declined".into(),
        },
        Decision::Incomplete,
    ] {
        assert!(
            Preview {
                decision,
                ..p.clone()
            }
            .check(&s, &r)
            .is_err()
        );
    }
    assert_eq!(
        Preview {
            layout: Layout::default(),
            ..p.clone()
        }
        .check(&s, &r),
        Err(Issue::Incomplete)
    );
    assert_eq!(
        Preview {
            maximum_gap: 0,
            ..p.clone()
        }
        .check(&s, &r),
        Err(Issue::Incomplete)
    );
    assert_eq!(
        Preview {
            requested: 1,
            arrived: s.now - 60_001,
            ..p.clone()
        }
        .check(&s, &r),
        Err(Issue::Stale)
    );
    let mut bad = p.clone();
    bad.regular.initial.after = None;
    assert_eq!(bad.check(&s, &r), Err(Issue::Incomplete));
    assert_eq!(p.regular.available(true).after, Some(n("27798")));
    assert_eq!(p.regular.available(false), Margin::default());
    assert_eq!(p.total(), Some(n("12141.25")));
    let mut d = draft();
    d.session = Session::Extended;
    let ext = d.request(&s, false).unwrap();
    let mut p = accepted(&s, ext.clone());
    assert!(p.check(&s, &ext).is_ok());
    p.extended = None;
    assert_eq!(p.check(&s, &ext), Err(Issue::Incomplete));
}

#[test]
fn quick_limit_is_on_the_seen_side_and_fresh_at_both_ends() {
    let mut s = sample();
    let mut d = draft();
    assert_eq!(d.request(&s, true), Err(Issue::Moved));
    d.fields.limit = "121.45".into();
    let r = d.request(&s, true).unwrap();
    let p = accepted(&s, r.clone());
    assert_eq!(p.check(&s, &r), Ok(()));
    Arc::make_mut(&mut s.quote).ask.as_mut().unwrap().price = n("121.46");
    assert_eq!(p.check(&s, &r), Err(Issue::Moved));
    let mut next = sample();
    next.synthetic = true;
    assert_eq!(d.request(&next, true), Err(Issue::Moved));
    assert_eq!(p.check(&next, &r), Err(Issue::Moved));
    next.synthetic = false;
    next.now += 10_001;
    let b = Arc::make_mut(&mut next.book);
    b.position.at = next.now;
    b.complete_at = next.now;
    let q = Arc::make_mut(&mut next.quote);
    for l in [&mut q.bid, &mut q.ask].into_iter().flatten() {
        l.at = next.now;
        l.received = next.now;
    }
    assert_eq!(next.bbo(), Ok((n("121.42"), n("121.45"))));
    assert_eq!(p.check(&next, &r), Err(Issue::Moved));
    for i in 0..7 {
        let mut s = sample();
        let q = Arc::make_mut(&mut s.quote);
        match i {
            0 => q.delayed = true,
            1 => q.conid += 1,
            2 => q.bid.as_mut().unwrap().received -= 10_000,
            3 => q.ask.as_mut().unwrap().at -= 10_000,
            4 => q.bid.as_mut().unwrap().price = n("125"),
            5 => q.bid.as_mut().unwrap().price = Number::ZERO,
            _ => q.halted = true,
        }
        assert_eq!(s.bbo(), Err(Issue::Quote));
    }
}

#[test]
fn changing_one_live_fact_invalidates_a_previously_valid_preview() {
    let s = sample();
    let r = bracket().request(&s, false).unwrap();
    let p = accepted(&s, r.clone());
    for i in 0..23 {
        let mut next = s.clone();
        let b = Arc::make_mut(&mut next.book);
        match i {
            0 => b.revision += 1,
            1 => b.position.held = n("99.9"),
            2 => b.position.reserved = n("50"),
            3 => b.identity.generation += 1,
            4 => b.identity.endpoint = "new".into(),
            5 => b.journal_ok = false,
            6 => b.complete_at -= 5_001,
            7 => b.position.at -= 5_001,
            8 => next.state = State::Lost("test".into()),
            9 => next.privacy = true,
            10 => next.replay = true,
            11 => next.accounts = Arc::default(),
            12 => next.gap_limit.numerator = 0,
            13 => Arc::make_mut(&mut next.market).proof.single_stop = false,
            14 => next.accounts = vec![b.identity.account.clone(); 2].into(),
            15 => b.conid += 1,
            16 => b.unconfirmed = true,
            17 => b.exercise_conflict = true,
            18 => b.period = TradingPeriod::Early,
            19 => b.position.protected = n("9"),
            20 => b.position.reserved = n("-1"),
            21 => b.position.protected = n("-1"),
            _ => next.state = State::ReadOnly("test".into()),
        }
        if matches!(i, 20 | 21) {
            assert_eq!(next.writable(false), Err(Issue::Position));
        }
        assert!(p.check(&next, &r).is_err(), "fact {i}");
    }
    for i in 0..15 {
        let mut wrong = p.clone();
        match i {
            0 => wrong.id = 0,
            1 => wrong.arrived = s.now + 1,
            2 => wrong.requested = s.now,
            3 => {
                wrong.currency = "JPY".into();
                wrong.rate = None;
            }
            4 => wrong.extended.as_mut().unwrap().maintenance.change = None,
            5 => wrong.rate.as_mut().unwrap().at = s.now + 1,
            6 => wrong.commission.as_mut().unwrap().currency = " ".into(),
            7 => wrong.rate.as_mut().unwrap().from = "EUR".into(),
            8 => wrong.rate.as_mut().unwrap().to = "USD".into(),
            9 => wrong.rate.as_mut().unwrap().at = wrong.arrived + 1,
            10 => wrong.layout.master.as_mut().unwrap().retained += 1,
            11 => wrong.rate.as_mut().unwrap().value = Number::ZERO,
            12 => wrong.requested = 0,
            13 => wrong.rate.as_mut().unwrap().at = 0,
            _ => Arc::make_mut(&mut wrong.layout.legs)[2].quantity += 1,
        }
        assert!(wrong.check(&s, &r).is_err(), "answer {i}");
    }
}

#[test]
fn live_requires_product_proof_and_derivatives_require_a_real_contract() {
    let mut s = sample();
    let a = &mut Arc::make_mut(&mut s.book).identity.account;
    a.environment = Some(Environment::Live);
    s.accounts = vec![a.clone()].into();
    Arc::make_mut(&mut s.market).proof.live = false;
    assert_eq!(s.access(), Err(Issue::Live));
    let m = Arc::make_mut(&mut s.market);
    m.proof.live = true;
    m.contract.product = Product::Future;
    assert_eq!(s.access(), Err(Issue::Contract));
    for expiry in ["CONT", "202713", "20270229", "2027"] {
        Arc::make_mut(&mut s.market).contract.expiry = Some(expiry.into());
        assert_eq!(s.access(), Err(Issue::Contract));
    }
    Arc::make_mut(&mut s.market).contract.expiry = Some("202703".into());
    assert!(s.access().is_ok());
}

#[test]
fn changes_and_cancels_only_name_the_original_working_order() {
    let mut s = sample();
    let mut o = order(&s, 42, Role::Stop(1), Kind::Stop, "117");
    Arc::make_mut(&mut s.book).orders = vec![o.clone()].into();
    assert!(s.owned(&o, true).is_ok());
    for i in 0..5 {
        let mut bad = o.clone();
        match i {
            0 => bad.permanent_id = 0,
            1 => bad.filled = n("-0.1"),
            2 => bad.at = 0,
            3 => bad.at = s.now + 1,
            _ => bad.filled = bad.total,
        }
        Arc::make_mut(&mut s.book).orders = vec![bad.clone()].into();
        assert!(s.owned(&bad, true).is_err());
    }
    Arc::make_mut(&mut s.book).orders = vec![o.clone(), o.clone()].into();
    assert_eq!(s.owned(&o, false), Err(Issue::Changed));
    Arc::make_mut(&mut s.book).orders = vec![o.clone()].into();
    Arc::make_mut(&mut s.book).unconfirmed = true;
    assert!(s.owned(&o, true).is_ok());
    let mut entry = o.clone();
    entry.role = Role::Entry;
    Arc::make_mut(&mut s.book).orders = vec![entry.clone()].into();
    assert_eq!(s.owned(&entry, true), Err(Issue::Unconfirmed));
    Arc::make_mut(&mut s.book).journal_ok = false;
    assert!(s.owned(&entry, false).is_ok());
    s.now += 5_001;
    assert_eq!(s.owned(&entry, false), Err(Issue::Changed));
    s = sample();
    Arc::make_mut(&mut s.book).orders = vec![o.clone()].into();
    o.filled = n("3");
    assert!(s.owned(&o, false).is_err());
    for state in [
        Status::PendingCancel,
        Status::Unconfirmed,
        Status::TriggeredUnfilled,
        Status::PendingChange,
        Status::Held,
    ] {
        o.status = state;
        Arc::make_mut(&mut s.book).orders = vec![o.clone()].into();
        assert!(s.owned(&o, false).is_err());
    }
    o.status = Status::Working;
    o.owner = false;
    Arc::make_mut(&mut s.book).orders = vec![o.clone()].into();
    assert!(s.owned(&o, true).is_err());
    o.owner = true;
    o.total = n("100.3");
    Arc::make_mut(&mut s.book).orders = vec![o.clone()].into();
    assert_eq!(s.owned(&o, true), Err(Issue::Fraction));
    assert!(s.owned(&o, false).is_ok());
}

#[test]
fn trailing_limit_never_loses_its_distance_or_names_two_limits() {
    let s = sample();
    let r = &s.market.routes[0];
    let mut fields = Fields {
        kind: Kind::TrailLimit,
        trigger: "118".into(),
        trail: "2".into(),
        ..Default::default()
    };
    assert_eq!(fields.terms(r), Err(Issue::Trail));
    fields.limit = "117.90".into();
    let current = fields.terms(r).unwrap();
    assert!(current.moved(Side::Sell, n("118"), r).is_none());
    let t = current.moved(Side::Sell, n("119"), r).unwrap();
    assert_eq!(t.limit, Some(n("118.90")));
    assert_eq!(t.trail, Some(n("1")));
    assert!(current.can_change_to(t));
    assert!(current.moved(Side::Sell, n("120"), r).is_none());
    assert!(current.moved(Side::Sell, n("119.005"), r).is_none());
    assert!(current.moved(Side::Sell, n("0.10"), r).is_none());
    let t = current.moved(Side::Buy, n("119"), r).unwrap();
    assert_eq!(t.trail, Some(n("3")));
    let pct = Terms {
        percent: true,
        trigger: Some(n("98")),
        limit: None,
        offset: Some(n("0.25")),
        ..current
    };
    let sell = pct.moved(Side::Sell, n("97"), r).unwrap();
    assert_eq!(sell.trail, Some(n("3")));
    assert!(sell.percent && sell.limit.is_none() && sell.offset == pct.offset);
    let buy = Terms {
        trigger: Some(n("102")),
        ..pct
    }
    .moved(Side::Buy, n("101.5"), r)
    .unwrap();
    assert_eq!(buy.trail, Some(n("1.5")));
    assert!(
        Terms {
            limit: Some(n("97")),
            ..pct
        }
        .moved(Side::Sell, n("97"), r)
        .is_none()
    );
    fields.offset = "0.10".into();
    assert_eq!(fields.terms(r), Err(Issue::Trail));
    fields.limit.clear();
    let mut d = bracket();
    d.stops[0].fields = fields;
    assert_eq!(d.request(&s, false), Err(Issue::Pairs));
}

#[test]
fn short_sale_and_unprotected_methods_stay_explicit() {
    let mut s = sample();
    let mut d = Draft {
        side: Side::Sell,
        ..draft()
    };
    assert!(d.request(&s, false).unwrap().sale());
    d.amount = "101".into();
    assert_eq!(d.request(&s, false), Err(Issue::Reversal));
    Arc::make_mut(&mut s.book).position.held = Number::ZERO;
    assert!(d.request(&s, false).unwrap().short());
    d = bracket();
    Arc::make_mut(&mut s.market).proof.single_stop = false;
    assert_eq!(d.request(&s, false), Err(Issue::SingleStop));
    d.method = Method::Bracket;
    assert_eq!(d.request(&s, false), Err(Issue::Bracket));
    d.method = Method::AfterFill;
    assert!(
        d.request(&s, false)
            .unwrap()
            .legs()
            .skip(1)
            .all(|l| l.timing != Timing::Initial)
    );
    d.method = Method::Naked;
    assert_eq!(d.request(&s, false), Err(Issue::Method));
}
#[test]
fn a_lone_stop_is_a_child_once_and_an_unavailable_duration_is_never_mapped() {
    let mut s = sample();
    let mut d = bracket();
    d.targets.clear();
    let r = d.request(&s, false).unwrap();
    assert_eq!(
        r.legs()
            .map(|l| (l.role, l.timing != Timing::Initial))
            .collect::<Vec<_>>(),
        [(Role::Entry, false), (Role::Stop(1), false)]
    );
    d.exit_tif = Tif::Ioc;
    assert_eq!(d.request(&s, false), Err(Issue::Type));
    d.stops[0].fields.kind = Kind::StopLimit;
    d.stops[0].fields.limit = "116".into();
    assert!(d.request(&s, false).is_ok());
    d.exit_tif = Tif::Gtd(s.now);
    assert_eq!(d.request(&s, false), Err(Issue::Expired));
    let route = s.market.routes[0].clone();
    Arc::make_mut(&mut s.market).routes = vec![route.clone(), route].into();
    assert_eq!(draft().request(&s, false), Err(Issue::Route));
    for name in ["early", "OVERNIGHT", " overnight ", "", " "] {
        let mut route = s.market.routes[0].clone();
        route.name = name.into();
        Arc::make_mut(&mut s.market).routes = vec![route].into();
        assert_eq!(draft().request(&s, false), Err(Issue::Route));
    }
}

#[test]
fn a_manual_sale_never_repeats_an_uncertain_order_or_uses_uncertain_units() {
    let mut s = sample();
    let mut d = draft();
    d.side = Side::Sell;
    let mut unknown = order(&s, 42, Role::Sale, Kind::Limit, "121.40");
    unknown.status = Status::Unconfirmed;
    unknown.tif = Tif::Day;
    unknown.total = n("10");
    let book = Arc::make_mut(&mut s.book);
    book.orders = vec![unknown].into();
    book.position.reserved = n("20");
    book.position.protected = n("10");
    d.amount = "10".into();
    assert_eq!(d.request(&s, false), Err(Issue::Unconfirmed));
    d.amount = "81".into();
    assert_eq!(d.request(&s, false), Err(Issue::Excess));
    d.amount = "80".into();
    let r = d.request(&s, false).unwrap();
    let p = accepted(&s, r.clone());
    assert!(p.check(&s, &r).is_ok());
    Arc::make_mut(&mut s.book).position.at -= 2_001;
    assert_eq!(p.check(&s, &r), Err(Issue::Position));
    Arc::make_mut(&mut s.book).position.at = s.now;
    Arc::make_mut(&mut s.book).complete_at -= 2_001;
    assert_eq!(p.check(&s, &r), Err(Issue::Position));
    let book = Arc::make_mut(&mut s.book);
    book.complete_at = s.now;
    book.orders.update(|rows| rows[0].filled = Number::ONE);
    assert_eq!(p.check(&s, &r), Err(Issue::Changed));
    book_for_short(&mut s);
    d.side = Side::Buy;
    d.amount = "101".into();
    assert_eq!(d.request(&s, false), Err(Issue::Reversal));
}

fn book_for_short(s: &mut Snapshot) {
    let b = Arc::make_mut(&mut s.book);
    b.orders = Orders::default();
    b.position.held = n("-100");
    b.position.reserved = Number::ZERO;
    b.position.protected = Number::ZERO;
}

#[test]
fn the_market_must_still_support_the_quoted_conversion_and_profitable_stop() {
    let mut s = sample();
    let mut d = Draft {
        amount: "1000".into(),
        dollars: true,
        ..draft()
    };
    d.fields.kind = Kind::Market;
    let r = d.request(&s, false).unwrap();
    let p = accepted(&s, r.clone());
    assert!(p.check(&s, &r).is_ok());
    d.dollars = false;
    d.amount = "8".into();
    let exact = d.request(&s, false).unwrap();
    assert!(exact.current(&s).is_ok());
    Arc::make_mut(&mut s.quote).ask.as_mut().unwrap().price = n("125.01");
    assert_eq!(exact.current(&s), Err(Issue::Moved));
    assert_eq!(p.check(&s, &r), Err(Issue::Moved));
    let b = Arc::make_mut(&mut s.book);
    b.position.reserved = Number::ZERO;
    b.position.protected = Number::ZERO;
    d = Draft {
        existing: true,
        method: Method::Existing,
        ..bracket()
    };
    let r = d.request(&s, false).unwrap();
    let p = accepted(&s, r.clone());
    assert!(p.check(&s, &r).is_ok());
    Arc::make_mut(&mut s.quote).bid.as_mut().unwrap().price = n("117.40");
    assert_eq!(p.check(&s, &r), Err(Issue::Moved));
}

#[test]
fn every_quote_in_a_rule_band_agrees_with_the_route_grid() {
    let bad = [
        Band {
            low: Number::ZERO,
            tick: n("0.01"),
        },
        Band {
            low: n("5.01"),
            tick: n("0.05"),
        },
    ];
    assert!(!valid_bands(&bad));
    let mut s = sample();
    for country in [*b"zz", *b"CA", *b"ZZ", *b"US", *b"  "] {
        Arc::make_mut(&mut s.market).contract.listing = Listing::OtherVerified(country);
        assert_eq!(s.access(), Err(Issue::UnknownListing));
    }
    Arc::make_mut(&mut s.market).contract.listing = Listing::OtherVerified(*b"DE");
    assert!(s.access().is_ok());
}

#[test]
fn presets_follow_the_venue_and_cannot_bring_prices_or_switch_the_side() {
    let mut s = sample();
    let mut d = bracket();
    let mut preset = Preset::capture(&d.request(&s, false).unwrap()).unwrap();
    d.side = Side::Sell;
    d.fields.limit = "27.44".into();
    d.amount = "11".into();
    let routes = &mut Arc::make_mut(&mut s.market).routes;
    *routes = vec![
        Route {
            name: "ARCA".into(),
            ..routes[0].clone()
        },
        routes[0].clone(),
    ]
    .into();
    let old = d.clone();
    let mut bad = preset.clone();
    for why in [
        Issue::Preset,
        Issue::Route,
        Issue::Trigger,
        Issue::Size,
        Issue::Dollars,
        Issue::Type,
    ] {
        bad.clone_from(&preset);
        match why {
            Issue::Preset => bad.product = Product::Future,
            Issue::Route => bad.route = "OLD".into(),
            Issue::Trigger => bad.trigger = Trigger::BidAsk,
            Issue::Size => bad.amount = n("1.5"),
            Issue::Dollars => {
                bad.dollars = true;
                Arc::make_mut(&mut s.market).contract.currency = "EUR".into();
            }
            Issue::Type => {
                bad.kind = Kind::Market;
                bad.tif = Tif::Gtc;
            }
            _ => unreachable!(),
        }
        assert_eq!(bad.apply(&mut d, &s), Err(why));
        assert_eq!(d, old);
    }
    preset.apply(&mut d, &s).unwrap();
    assert_eq!(
        d,
        Draft {
            amount: "100".into(),
            route: 1,
            ..old
        }
    );
    d.existing = true;
    assert_eq!(preset.apply(&mut d, &s), Err(Issue::Preset));
    preset.dollars = true;
    assert_eq!(preset.apply(&mut d, &s), Err(Issue::Preset));
}

#[test]
fn exact_bracket_evidence_does_not_authorize_another_price_or_route() {
    let mut s = sample();
    let mut d = bracket();
    d.method = Method::AfterFill;
    let after = d.request(&s, false).unwrap();
    let mut legs = after.layout.legs.to_vec();
    for (i, l) in legs.iter_mut().enumerate() {
        l.child = i != 0;
        l.transmit = false;
        l.timing = Timing::Initial;
    }
    legs.last_mut().unwrap().transmit = true;
    let proof = BracketProof {
        contract: s.market.contract.clone(),
        route: "SMART".into(),
        session: Session::Regular,
        legs: legs.into(),
    };
    Arc::make_mut(&mut s.market).proven_bracket = Some(proof.clone());
    d.method = Method::Bracket;
    let r = d.request(&s, false).unwrap();
    assert_eq!(r.layout.legs, proof.legs);
    assert!(r.layout.master.is_none());
    assert_eq!(r.exits.gap(), 0);
    let mut wrong = d.clone();
    wrong.stops[0].fields.trigger = "116.25".into();
    assert_eq!(wrong.request(&s, false), Err(Issue::Bracket));
    for i in 0..4 {
        let mut proof = proof.clone();
        match i {
            0 => proof.contract.currency = "EUR".into(),
            1 => proof.route = "ARCA".into(),
            2 => proof.session = Session::Extended,
            _ => Arc::make_mut(&mut proof.legs)[1].paired = false,
        }
        Arc::make_mut(&mut s.market).proven_bracket = Some(proof);
        assert_eq!(d.request(&s, false), Err(Issue::Bracket));
    }
}

#[test]
fn master_keeps_the_first_largest_stop_and_never_changes_order_type() {
    let mut s = sample();
    s.gap_limit = GapLimit {
        numerator: 1,
        denominator: 2,
    };
    let mut d = bracket();
    d.targets.clear();
    d.stops = vec![
        step_at(Kind::Stop, "115", "50"),
        step_at(Kind::Stop, "119", "50"),
    ];
    let r = d.request(&s, false).unwrap();
    let m = r.layout.master.unwrap();
    assert_eq!(m.role, Role::Stop(1));
    assert_eq!(m.final_terms.trigger, Some(n("115")));
    assert_eq!(r.layout.legs[1].terms.trigger, Some(n("119")));
    assert_eq!(r.layout.legs[2].role, Role::Stop(2));
    assert!(r.layout.legs[1].child && !r.layout.legs[0].transmit);
    d.stops[1] = step_at(Kind::StopLimit, "119", "50");
    assert_eq!(d.request(&s, false), Err(Issue::Method));
    d = bracket();
    d.method = Method::Alerts;
    d.targets.swap(0, 1);
    let r = d.request(&s, false).unwrap();
    assert_eq!(r.layout.legs[1].pair, 2);
    assert_eq!(
        r.layout
            .alerts
            .iter()
            .map(|a| a.quantity)
            .collect::<Vec<_>>(),
        [30, 50, 20]
    );
    let mut p = accepted(&s, r.clone());
    p.layout.alerts = Arc::default();
    assert_eq!(p.check(&s, &r), Err(Issue::Incomplete));
}

#[test]
fn missing_identity_or_product_evidence_never_authorizes_an_order() {
    for case in 0..8 {
        let mut s = sample();
        let c = &mut Arc::make_mut(&mut s.market).contract;
        let b = Arc::make_mut(&mut s.book);
        match case {
            0 => {
                c.conid = 0;
                b.conid = 0;
            }
            1 => c.magnifier = 0,
            2 => c.multiplier = Number::ZERO,
            3 => c.last_trade = Some(s.now),
            4 => b.identity.generation = 0,
            5 => b.identity.endpoint = " ".into(),
            6 => {
                b.identity.account.environment = None;
                s.accounts = vec![b.identity.account.clone()].into();
            }
            _ => b.identity.account.currency = "USD".into(),
        }
        assert_eq!(
            s.access(),
            Err(if case < 4 {
                Issue::Contract
            } else {
                Issue::Account
            }),
            "case {case}"
        );
    }
}

#[test]
fn only_published_session_windows_routes_and_rules_can_be_previewed() {
    let mut s = sample();
    let mut d = draft();
    for at in [0, s.now + 1] {
        let mut wrong = s.clone();
        Arc::make_mut(&mut wrong.market).as_of = at;
        assert_eq!(d.request(&wrong, false), Err(Issue::Rules));
    }
    let mut wrong = s.clone();
    wrong.now = i64::MAX;
    assert_eq!(wrong.access(), Err(Issue::Rules));
    for window in [
        Window {
            start: 0,
            end: s.now + 1,
        },
        Window {
            start: s.now + 1,
            end: s.now + 1,
        },
        Window {
            start: s.now,
            end: i64::MAX,
        },
    ] {
        let mut wrong = s.clone();
        Arc::make_mut(&mut wrong.market).hours = vec![
            (Session::Regular, window),
            (Session::Regular, s.market.hours[0].1),
        ]
        .into();
        assert_eq!(d.request(&wrong, false), Err(Issue::Session));
    }
    d.stage = true;
    assert_eq!(d.request(&s, false), Err(Issue::Stage));
    Arc::make_mut(&mut s.market).proof.staging = true;
    assert!(d.request(&s, false).unwrap().stage);
    assert_eq!(d.request(&s, true), Err(Issue::Stage));
    d.stage = false;
    let mut route = s.market.routes[0].clone();
    route.choices = Arc::default();
    Arc::make_mut(&mut s.market).routes = vec![route.clone()].into();
    assert_eq!(d.request(&s, false), Err(Issue::Type));
    route.bands = Arc::default();
    assert_eq!(d.fields.terms(&route), Err(Issue::Rules));

    let mut s = sample();
    let mut route = s.market.routes[0].clone();
    let due = Tif::Gtd(s.now + 3_000);
    let past = Tif::Gtd(s.now);
    let mut choices = route.choices.to_vec();
    for kind in [Kind::Limit, Kind::Stop] {
        for tif in [due, past, Tif::Gtd(i64::MAX)] {
            choices.push((kind, tif, Session::Regular));
        }
    }
    route.choices = choices.into();
    Arc::make_mut(&mut s.market).routes = vec![route].into();
    let mut d = bracket();
    d.tif = Tif::Gtd(i64::MAX);
    assert_eq!(d.request(&s, false), Err(Issue::Expired));
    let mut o = order(&s, 123, Role::Stop(1), Kind::Stop, "117");
    o.tif = past;
    Arc::make_mut(&mut s.book).orders = vec![o.clone()].into();
    assert_eq!(s.owned(&o, true), Err(Issue::Expired));
    assert!(s.owned(&o, false).is_ok());
    d.tif = past;
    assert_eq!(d.request(&s, false), Err(Issue::Expired));
    d.tif = due;
    d.exit_tif = due;
    let order = d.request(&s, false).unwrap();
    let mut expired = s.clone();
    expired.now += 3000;
    assert_eq!(order.current(&expired), Err(Issue::Expired));
    Arc::make_mut(&mut Arc::make_mut(&mut s.market).hours)[0]
        .1
        .start = s.now + 5_000;
    d.exit_tif = Tif::Gtc;
    assert_eq!(d.request(&s, false), Err(Issue::Expired));
    d.tif = Tif::Day;
    d.exit_tif = due;
    assert_eq!(d.request(&s, false), Err(Issue::Expired));
    d.exit_tif = Tif::Gtc;
    assert!(d.request(&s, false).is_ok());
}

#[test]
fn trailing_edits_must_change_the_actual_trail_at_broker_precision() {
    let s = sample();
    let route = &s.market.routes[0];
    let mut f = Fields {
        kind: Kind::Trail,
        trigger: "900000000000".into(),
        trail: "100".into(),
        percent: true,
        ..Fields::default()
    };
    assert_eq!(f.terms(route), Err(Issue::Trail));
    f.trail = "5".into();
    f.trigger_method = Trigger::BidAsk;
    assert_eq!(f.terms(route), Err(Issue::Trigger));
    f.trigger_method = Trigger::Default;
    let t = f.terms(route).unwrap();
    assert!(t.moved(Side::Sell, n("900000000000.01"), route).is_none());
    // A change of trailing stop without the distance must not become a valid update.
    let ordinary = Terms {
        trigger: Some(n("100")),
        ..t
    };
    assert!(!ordinary.can_change_to(Terms {
        trigger: Some(n("101")),
        ..ordinary
    }));
    let trailing = Terms {
        trigger: Some(n("100.005")),
        ..t
    };
    assert!(trailing.moved(Side::Sell, n("100.005"), route).is_none());
}

#[test]
fn a_book_indexes_each_unique_id_and_replaces_every_derived_fact_together() {
    let s = sample();
    let template = order(&s, 1, Role::Entry, Kind::Limit, "120");
    let mut rows: Orders = (0..5000)
        .map(|i| Working {
            permanent_id: if i % 5 == 0 { 13 } else { i + 5000 },
            side: if i % 3 == 0 { Side::Buy } else { Side::Sell },
            status: if i == 4091 {
                Status::Unconfirmed
            } else {
                Status::Working
            },
            ..template.clone()
        })
        .collect();
    let before = rows.clone();
    assert!(before.shared(&rows));
    assert!(rows.unconfirmed());
    assert_eq!(rows.on_side(Side::Buy), 1667);
    assert_eq!(rows.on_side(Side::Sell), 3333);
    assert!(rows.unique(13).is_none() && rows.unique(999999).is_none());
    for o in rows.iter().filter(|o| o.permanent_id != 13) {
        assert_eq!(rows.unique(o.permanent_id), Some(o));
    }
    rows.update(|values| {
        values[4091].status = Status::Working;
        values[4091].permanent_id = 10243;
        values[4091].side = Side::Buy;
    });
    assert!(!before.shared(&rows));
    assert!(before.unconfirmed() && !rows.unconfirmed());
    assert_eq!(rows.on_side(Side::Buy), 1668);
    assert!(before.unique(9091).is_some() && rows.unique(9091).is_none());
    assert_eq!(rows.unique(10243), Some(&rows[4091]));
    assert_eq!(rows, Orders::from(rows.to_vec()));
}

#[test]
fn a_gesture_survives_a_heartbeat_but_no_change_to_the_book_it_depends_on() {
    let s = sample();
    let before = &s.book;
    for case in 0..=10 {
        let mut now = (**before).clone();
        now.complete_at += 1;
        now.position.at += 1;
        match case {
            0 => (),
            1 => now.identity.generation += 1,
            2 => now.identity.account.name = "ALTERNATE".into(),
            3 => now.conid += 1,
            4 => now.revision += 1,
            5 => now.period = TradingPeriod::Closed,
            6 => now.position.held += Number::ONE,
            7 => now.position.reserved += Number::ONE,
            8 => now.position.protected += Number::ONE,
            9 => now.orders = vec![order(&s, 1, Role::Entry, Kind::Limit, "121")].into(),
            _ => now.unconfirmed = true,
        }
        assert_eq!(before.same_exposure(&now), case == 0, "case {case}");
    }
}
