use super::*;

#[test]
fn a_level_and_market_button_return_exact_decisions() {
    let f = Fixture::new();
    let s = f.view();
    for size in [SMALL_SLOT, MEDIUM, LARGE] {
        let mut r = Rig::new(Page::BookTrader, size);
        for (name, side, kind, price) in [
            ("300", Side::Bid, OrderKind::Limit, "273.04"),
            ("400", Side::Ask, OrderKind::Limit, "273.07"),
            ("Buy Market", Side::Bid, OrderKind::Market, "273.07"),
            ("Sell Market", Side::Ask, OrderKind::Market, "273.04"),
        ] {
            let got = if kind == OrderKind::Limit {
                let size = r.find(&s, name);
                let level = r.find(&s, price);
                r.click(&s, pos2(size.x, level.y))
            } else {
                r.text(&s, name)
            };
            assert_eq!(
                got,
                [Action::Review(Intent {
                    side,
                    price: p(price),
                    quantity: 100,
                    kind,
                    instant: false,
                    level: (kind != OrderKind::Market).then(|| DisplayedLevel {
                        feed: DepthFeed::Level2,
                        ticks: 1,
                        size: Some(Timed {
                            value: if side == Side::Bid { 300. } else { 400. },
                            at: NOW - 150
                        })
                    }),
                    seen: s.seen().unwrap()
                })],
                "{name} @ {size:?}"
            );
        }
    }
}

#[test]
fn stale_press_cannot_turn_into_an_order_or_a_different_decision() {
    let f = Fixture::new();
    for n in 0..11 {
        let mut r = Rig::new(Page::BookTrader, MEDIUM);
        let s = f.view();
        let pos = r.find(&s, "300");
        r.down(&s, pos);
        let mut v = f.view();
        let mut next = f.market.clone();
        match n {
            0 => v.revision += 1,
            1 => v.account = Some(LIVE),
            2 => v.generation += 1,
            3 => v.state = State::Lost("Offline"),
            4 => next.quotes.ask.size = Some(at(401.)),
            5 => next.contract.conid += 1,
            6 => next.quotes.bid.price = Some(at(p("273.03"))),
            7 => v.now += 5001,
            8 => v.position = None,
            9 => {
                let mut l = next.book.rows(Side::Bid)[0].clone();
                l.size += 10.;
                next.book.apply(Side::Bid, 0, Change::Update(l)).unwrap();
                next.revision += 1;
            }
            _ => {
                next.quotes.ask.price = Some(at(p("273.21")));
            }
        }
        v.market = &next;
        assert!(r.up(&v, pos).is_empty(), "case {n}");
    }
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let s = f.view();
    let start = r.find(&s, "300");
    let across = pos2(start.x + MEDIUM.x * 0.37, start.y);
    r.down(&s, start);
    assert!(r.up(&s, across).is_empty());
}

#[test]
fn missing_terms_crossed_quotes_and_transient_states_block_entry() {
    let f = Fixture::new();
    let s = f.view();
    let limit = |s: &Snapshot<'_>| s.intent(Side::Bid, OrderKind::Limit, p("273.04"), 100, true);
    assert!(limit(&s).is_some());
    for n in 0..34 {
        let mut m = f.market.clone();
        let mut v = f.view();
        match n {
            0 => v.state = State::Loading,
            1 => v.state = State::ReadOnly("View only"),
            2 => v.state = State::Asleep,
            3 => v.state = State::Lost("Link"),
            4 => v.listing = Listing::Canadian,
            5 => v.listing = Listing::Unknown,
            6 => v.account = None,
            7 => v.accounts = &[],
            8 => v.generation = 0,
            9 => v.confirmed_at = 0,
            10 => v.confirmed_at = NOW + 1,
            11 => v.confirmed_at = NOW - 5001,
            12 => v.unconfirmed = true,
            13 => v.grid = None,
            14 => m.depth_feed = DepthFeed::Resetting,
            15 => m.depth_feed = DepthFeed::Interrupted,
            16 => m.quote_error = Some(FeedError::Refused(354)),
            17 => m.quotes.mode = Mode::Delayed,
            18 => m.quotes.mode = Mode::Unknown,
            19 => m.quotes.mode = Mode::Frozen,
            20 => m.quotes.ask.price = None,
            21 => m.quotes.bid.price.as_mut().unwrap().at = NOW - 5001,
            22 => m.quotes.bid.price.as_mut().unwrap().at = NOW + 1,
            23 => m.quotes.ask.price = m.quotes.bid.price,
            24 => m.quotes.bid.price = Some(at(p("273.041"))),
            25 => m.quotes.ask.price = Some(at(p("273.075"))),
            26 => m.contract.conid = 0,
            27 => m
                .book
                .apply(
                    Side::Ask,
                    0,
                    Change::Update(quote("273.03", 1.).level().unwrap()),
                )
                .unwrap(),
            28 => m.depth_at = None,
            29 => m.depth_at = Some(NOW + 1),
            30 => m.depth_at = Some(NOW - 5001),
            31 => {
                let mut bad = m.book.rows(Side::Bid)[0].clone();
                bad.at = NOW + 1;
                m.book.apply(Side::Bid, 0, Change::Update(bad)).unwrap();
            }
            32 => m.catching_up = true,
            _ => m.quotes.ask.price = Some(at(p("273.03"))),
        }
        v.market = &m;
        assert!(limit(&v).is_none(), "case {n}");
    }
    assert!(
        s.intent(Side::Ask, OrderKind::Stop, p("273.04"), 100, false)
            .is_some()
    );
    for (kind, price, q) in [
        (OrderKind::Market, "273.04", 1),
        (OrderKind::Limit, "273.045", 1),
        (OrderKind::Stop, "273.04", 0),
    ] {
        assert!(s.intent(Side::Bid, kind, p(price), q, false).is_none());
    }
}

#[test]
fn only_our_confirmed_orders_are_in_a_cancel_review_even_during_a_warning() {
    let mut f = Fixture::new();
    f.orders[0].client = 9;
    f.orders[1].confirmed = false;
    f.orders[2].permanent_id = 0;
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    assert_eq!(r.text(&s, "Check"), [Action::Check]);
    assert!(r.text(&s, "Buy Market").is_empty());
    assert!(r.text(&s, "300").is_empty());
    assert_eq!(
        r.text(&s, "Cancel all"),
        [Action::ReviewCancel {
            seen: s.seen().unwrap(),
            orders: vec![f.orders[3]]
        }]
    );
    let mut hidden = f.view();
    hidden.private = true;
    assert!(r.text(&hidden, "Cancel all").is_empty());
    let words = Screen::words(&r.still(&hidden));
    assert!(
        !words
            .iter()
            .any(|w| w.contains("Demo") || w.contains("TP1") || w.contains("Pos "))
    );
    let mut blocked = f.view();
    blocked.listing = Listing::Canadian;
    assert!(r.text(&blocked, "Cancel all").is_empty());
    let at = r.find(&s, "Cancel all");
    r.down(&s, at);
    let mut newer = f.view();
    newer.revision += 1;
    assert!(r.up(&newer, at).is_empty());
}

#[test]
fn ambiguous_or_malformed_working_orders_are_never_actionable() {
    let f = Fixture::new();
    let mut orders = f.orders.clone();
    orders.push(orders[0]);
    let mut s = f.view();
    s.orders = &orders;
    assert!(!s.owned(&orders[0]));
    assert!(s.owned(&orders[1]));
    for n in 0..8 {
        let mut bad = f.orders[0];
        match n {
            0 => bad.at = NOW + 1,
            1 => bad.at = 0,
            2 => bad.remaining = -1.,
            3 => bad.price = Price::ZERO,
            4 => bad.client = 0,
            5 => bad.confirmed = false,
            6 => bad.permanent_id = 0,
            _ => bad.remaining = 0.,
        }
        let mut s = f.view();
        s.orders = std::slice::from_ref(&bad);
        assert!(!s.owned(&bad));
        assert!(!s.owned(&f.orders[1]));
    }
}

#[test]
fn drag_and_order_menu_propose_the_specific_working_order() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let start = r.find(&s, "L 75");
    let end = r.find(&s, "273.01");
    let end = pos2(start.x, end.y);
    for escape in [true, false] {
        r.down(&s, start);
        r.frame(&s, vec![Event::PointerMoved(end)]);
        if escape {
            r.frame(&s, stroke(Key::Escape));
        }
        let got = r.up(&s, end);
        if escape {
            assert!(got.is_empty());
        } else {
            assert_eq!(
                got,
                [Action::Edit {
                    seen: s.seen().unwrap(),
                    order: f.orders[0],
                    to: Some(p("273.01"))
                }]
            );
        }
    }
    r.right_click(&s, start);
    assert_eq!(
        r.text(&s, "Cancel order"),
        [Action::ReviewCancel {
            seen: s.seen().unwrap(),
            orders: vec![f.orders[0]]
        }]
    );
}

#[test]
fn selectors_return_actions_and_rebinding_clears_quantity() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    assert!(r.text(&s, "SMART").is_empty());
    assert_eq!(r.text(&s, "IEX"), [Action::Exchange("IEX".into())]);
    assert!(r.text(&s, "50").is_empty());
    assert!(matches!(
        r.text(&s, "Buy Market").as_slice(),
        [Action::Review(Intent { quantity: 50, .. })]
    ));
    assert!(r.text(&s, "Demo").is_empty());
    assert_eq!(r.text(&s, "Sample"), [Action::Account(LIVE)]);
    let mut v = f.view();
    v.account = Some(LIVE);
    assert!(r.text(&v, "Buy Market").is_empty());
}

#[test]
fn depth_and_tape_only_prefill_the_linked_ticket() {
    let f = Fixture::new();
    for (page, name, time) in [
        (Page::Depth, "273.04", NOW - 150),
        (
            Page::TimeAndSales,
            "273.05",
            f.market.tape.iter().next_back().unwrap().trade.at,
        ),
    ] {
        let mut r = Rig::new(page, MEDIUM);
        let mut s = f.view();
        assert_eq!(
            r.text(&s, name),
            [Action::FillTicket {
                contract: f.market.contract.clone(),
                price: p(name),
                at: time
            }]
        );
        for state in [
            State::ReadOnly("View"),
            State::Lost("Offline"),
            State::Asleep,
            State::Loading,
            State::Ready,
        ] {
            s.state = state;
            if state == State::Ready {
                s.listing = Listing::Canadian;
            }
            assert!(s.fill(p(name), time).is_none());
            assert!(r.text(&s, name).is_empty());
            // A very fast click can deliver both edges in the same frame.
            let at = r.find(&s, name);
            r.frame(&s, vec![Event::PointerMoved(at)]);
            let both = [true, false].map(|down| press(at, PointerButton::Primary, down));
            assert!(r.frame(&s, both.into()).1.is_empty());
        }
    }
}
