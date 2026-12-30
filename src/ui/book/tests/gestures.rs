use super::*;

fn product_review(actions: Vec<Action>) -> Intent {
    let [Action::Review(intent)] = actions.as_slice() else {
        panic!("expected a single review, got {actions:?}");
    };
    intent.clone()
}

#[test]
fn instant_is_local_and_ends_on_escape_loss_and_rebinding() {
    let f = Fixture::new();
    let s = f.view();
    for n in 0..8 {
        let mut r = Rig::new(Page::BookTrader, LARGE);
        assert!(!product_review(r.text(&s, "Buy Market")).instant);
        r.text(&s, "Instant OFF");
        assert!(product_review(r.text(&s, "Buy Market")).instant);
        let mut other = f.view();
        match n {
            0 => {
                r.frame(&s, stroke(Key::Escape));
            }
            1 => {
                r.sleep_wake();
            }
            2 => {
                other.state = State::Lost("Offline");
                r.still(&other);
            }
            3 => {
                other.state = State::ReadOnly("Orders disabled");
                r.still(&other);
            }
            4 => {
                other.account = Some(LIVE);
                r.still(&other);
            }
            6 => {
                other.now += 5001;
                r.still(&other);
            }
            5 => {
                other.generation += 1;
                r.still(&other);
            }
            7 => {
                r.screen.run(Vec::new(), |ui| {
                    let mut collapsed = ui.new_child(UiBuilder::new().max_rect(Rect::ZERO));
                    assert!(r.panel.show(&mut collapsed, &other).is_empty());
                });
            }
            _ => unreachable!(),
        }
        if n == 4 || n == 5 {
            assert!(r.text(&s, "Buy Market").is_empty());
            r.text(&s, "10");
        }
        assert!(
            !product_review(r.text(&s, "Buy Market")).instant,
            "case {n}"
        );
    }
}

#[test]
fn a_stop_needs_the_same_modifier_and_price_on_release() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let at = r.find(&s, "300");
    let button = |pressed, modifiers| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    };
    for modifiers in [Modifiers::CTRL, Modifiers::COMMAND] {
        r.frame(&s, vec![Event::PointerMoved(at)]);
        r.frame(&s, vec![button(true, modifiers)]);
        let intent = product_review(r.frame(&s, vec![button(false, modifiers)]).1);
        assert_eq!(intent.kind, OrderKind::Stop);
        assert_eq!(intent.price, p("273.04"));
        r.frame(&s, vec![button(true, modifiers)]);
        assert!(
            r.frame(&s, vec![button(false, Modifiers::NONE)])
                .1
                .is_empty()
        );
    }
}

#[test]
fn a_moving_market_does_not_disable_cancels_or_unrelated_levels() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let mut m = f.market.clone();
    m.revision += 1;
    m.book.apply(Side::Bid, 23, Change::Delete).unwrap();
    let mut next = f.view();
    next.market = &m;
    let cell = r.find(&s, "300");
    r.down(&s, cell);
    let intent = product_review(r.up(&next, cell));
    assert_eq!(intent.seen, s.seen().unwrap());
    let cancel = r.find(&s, "Cancel all");
    r.down(&s, cancel);
    m.quotes.ask.price = Some(at(p("273.08")));
    let mut next = f.view();
    next.market = &m;
    assert_eq!(
        r.up(&next, cancel),
        [Action::ReviewCancel {
            seen: s.seen().unwrap(),
            orders: f.orders.clone()
        }]
    );
    r.down(&s, cancel);
    let mut changed = f.orders.clone();
    changed[0].remaining = 20.;
    next.orders = &changed;
    assert!(r.up(&next, cancel).is_empty());
}

#[test]
fn same_price_on_another_symbol_cannot_prefill_the_wrong_ticket() {
    let f = Fixture::new();
    let mut m = f.market.clone();
    m.contract.conid += 10;
    for (page, name) in [(Page::Depth, "273.04"), (Page::TimeAndSales, "273.05")] {
        let mut r = Rig::new(page, MEDIUM);
        let s = f.view();
        let mut next = f.view();
        next.market = &m;
        let cell = r.find(&s, name);
        r.down(&s, cell);
        assert!(r.up(&next, cell).is_empty());
    }
}

#[test]
fn arrows_lock_space_follows_and_zoom_does_not_change_the_market_tick() {
    let f = Fixture::new();
    let mut m = f.market.clone();
    m.revision += 1;
    m.quotes.bid = quote("283.04", 60.);
    m.quotes.ask = quote("283.07", 100.);
    let mut next = f.view();
    next.market = &m;
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let cell = r.find(&s, "273.05");
    r.frame(&s, vec![Event::PointerMoved(cell)]);
    r.frame(&s, stroke(Key::ArrowUp));
    let words = Screen::words(&r.still(&next));
    assert!(words.iter().any(|w| w == "273.05"));
    r.frame(&next, stroke(Key::Space));
    let words = Screen::words(&r.still(&next));
    assert!(words.iter().any(|w| w == "283.05"));
    r.frame(&s, stroke(Key::Minus));
    let words = Screen::words(&r.still(&s));
    assert!(words.iter().any(|w| w == "0.02"));
    assert!(!words.iter().any(|w| w == "273.05"));
    r.frame(&s, stroke(Key::Plus));
    assert!(Screen::words(&r.still(&s)).iter().any(|w| w == "273.05"));
}

#[test]
fn keypresses_alone_never_produce_order_intents() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, LARGE);
    let at = r.find(&s, "Buy Market");
    r.frame(&s, vec![Event::PointerMoved(at)]);
    for _ in 0..20 {
        r.frame(&s, stroke(Key::Tab));
        assert!(r.frame(&s, stroke(Key::Enter)).1.is_empty());
        r.frame(&s, stroke(Key::Escape));
    }
}
#[test]
fn an_unknown_owner_or_unusable_position_never_arms_an_order() {
    let f = Fixture::new();
    let mut s = f.view();
    let choices = [
        CHOICES[0],
        Choice {
            account: Account {
                key: PAPER.key,
                live: true,
            },
            label: "Conflicting",
        },
    ];
    s.accounts = &choices;
    assert_eq!(s.seen(), Err(Block::Account));
    for n in 0..4 {
        let mut s = f.view();
        let mut pos = s.position.unwrap();
        match n {
            0 => pos.at = NOW + 1,
            1 => pos.at = 0,
            2 => pos.value.units = f64::NAN,
            _ => pos.value.average = Some(Price::ZERO),
        }
        s.position = Some(pos);
        assert_eq!(s.entry(), Err(Block::Stale));
    }
}

#[test]
fn rapid_clicks_need_an_unambiguous_press_and_release() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let cell = r.find(&s, "300");
    r.frame(&s, vec![Event::PointerMoved(cell)]);
    let down = press(cell, PointerButton::Primary, true);
    let up = press(cell, PointerButton::Primary, false);
    let got = r.frame(&s, vec![down.clone(), up.clone()]).1;
    assert_eq!(product_review(got).price, p("273.04"));
    assert!(
        r.frame(&s, vec![down.clone(), up.clone(), down, up])
            .1
            .is_empty()
    );
}

#[test]
fn a_click_on_a_grouped_order_does_not_move_it_to_the_bucket_price() {
    let mut f = Fixture::new();
    f.orders[0].price = p("273.05");
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let cell = r.find(&s, "273.05");
    r.frame(&s, vec![Event::PointerMoved(cell)]);
    r.frame(&s, stroke(Key::Minus));
    let at = r.find(&s, "L 75");
    assert!(r.click(&s, at).is_empty());
    let away = pos2(at.x, r.find(&s, "273.02").y);
    r.down(&s, at);
    r.frame(&s, vec![Event::PointerMoved(away)]);
    r.frame(&s, vec![Event::PointerMoved(at)]);
    assert!(r.up(&s, at).is_empty());
}

#[test]
fn entry_price_cannot_follow_a_changed_tick_rule() {
    let f = Fixture::new();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let mut s = f.view();
    let cell = r.find(&s, "Buy Market");
    r.down(&s, cell);
    let different = Grid::new(&[Band {
        low: Price::ZERO,
        tick: p("0.005"),
    }])
    .unwrap();
    s.grid = Some(&different);
    assert!(r.up(&s, cell).is_empty());
}

#[test]
fn suspending_the_panel_cannot_carry_a_private_order_to_the_next_account() {
    let f = Fixture::new();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let mut s = f.view();
    r.settle(&s);
    r.sleep_wake();
    s.private = true;
    s.state = State::Loading;
    let empty = Market::new(s.market.contract.clone());
    s.market = &empty;
    let words = Screen::words(&r.still(&s));
    assert!(!words.iter().any(|s| s.contains("75") || s.contains("Demo")));
}
#[test]
fn the_lowest_price_stays_clickable_at_each_zoom_with_a_quote_only() {
    let mut f = Fixture::new();
    f.orders.clear();
    f.market.quotes.bid = quote("0.01", 375.);
    f.market.quotes.ask = quote("0.02", 17.);
    f.market.quotes.last = quote("0.01", 25.);
    f.market.book.reset();
    f.market.depth_feed = DepthFeed::Full;
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    for ticks in [1, 2, 5, 10, 20] {
        let order = product_review(r.text(&s, "375"));
        assert_eq!(order.side, Side::Bid);
        assert_eq!(order.price, p("0.01"));
        assert_eq!(
            order.level,
            Some(DisplayedLevel {
                feed: DepthFeed::Full,
                ticks,
                size: Some(at(375.))
            })
        );
        r.frame(&s, stroke(Key::Minus));
    }
}

#[test]
fn a_menu_press_cannot_change_the_order_being_reviewed() {
    let f = Fixture::new();
    let s = f.view();
    for name in ["Cancel order", "Edit order"] {
        let mut r = Rig::new(Page::BookTrader, MEDIUM);
        let chip = r.find(&s, "L 75");
        r.right_click(&s, chip);
        let at = r.find(&s, name);
        r.down(&s, at);
        let mut orders = f.orders.clone();
        orders[0].remaining = 70.;
        let mut next = f.view();
        next.orders = &orders;
        assert!(r.up(&next, at).is_empty());
    }
}

#[test]
fn keyboard_recentring_under_a_held_badge_is_not_a_drag() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let level = r.find(&s, "273.05");
    r.frame(&s, vec![Event::PointerMoved(level)]);
    r.frame(&s, stroke(Key::ArrowUp));
    let at = r.find(&s, "L 75");
    r.down(&s, at);
    r.frame(&s, stroke(Key::Space));
    assert!(r.up(&s, at).is_empty());
}
#[test]
fn ticket_prefill_is_only_for_valid_prices_times_and_qualified_ready_markets() {
    let f = Fixture::new();
    let mut s = f.view();
    assert!(s.fill(p("1"), NOW).is_some());
    for (price, at) in [(Price::ZERO, NOW), (p("10"), 0), (p("1"), NOW + 1)] {
        assert!(s.fill(price, at).is_none());
    }
    let mut m = f.market.clone();
    m.contract.conid = 0;
    s.market = &m;
    assert!(s.fill(p("1"), NOW).is_none());
}

#[test]
fn a_revision_change_during_cancel_all_requires_a_new_click() {
    let f = Fixture::new();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let mut s = f.view();
    let at = r.find(&s, "Cancel all");
    r.down(&s, at);
    s.revision += 1;
    assert!(r.up(&s, at).is_empty());
    s.confirmed_at = 0;
    assert_eq!(s.seen(), Err(Block::Stale));
    let mut old = f.orders[0];
    old.remaining += 1.;
    assert!(!s.owned(&old));
}

#[test]
fn a_changed_order_or_quote_cancels_a_drag_already_in_progress() {
    let f = Fixture::new();
    let s = f.view();
    for i in 0..3 {
        let mut r = Rig::new(Page::BookTrader, MEDIUM);
        let start = r.find(&s, "L 75");
        let end = pos2(start.x, r.find(&s, "273.01").y);
        r.down(&s, start);
        r.frame(&s, vec![Event::PointerMoved(end)]);
        let mut next = f.view();
        let mut orders = f.orders.clone();
        let mut m = f.market.clone();
        match i {
            0 => orders[0].remaining = 70.,
            1 => m.quotes.ask.size = Some(at(130.)),
            _ => next.revision += 1,
        }
        next.orders = &orders;
        next.market = &m;
        assert!(r.up(&next, end).is_empty());
    }
}

#[test]
fn a_short_crossing_of_a_row_boundary_still_cancels_the_click() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let x = r.find(&s, "300").x;
    let y = (r.find(&s, "273.04").y + r.find(&s, "273.03").y) * 0.5;
    let a = pos2(x, y - 1.5);
    let b = pos2(x, y + 1.5);
    assert_eq!(product_review(r.click(&s, a)).price, p("273.04"));
    assert_eq!(product_review(r.click(&s, b)).price, p("273.03"));
    r.down(&s, a);
    assert!(r.up(&s, b).is_empty());
}

#[test]
fn an_ambiguous_one_frame_modifier_change_is_not_a_limit_order() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let cell = r.find(&s, "300");
    r.frame(&s, vec![Event::PointerMoved(cell)]);
    let mut down = press(cell, PointerButton::Primary, true);
    if let Event::PointerButton { modifiers, .. } = &mut down {
        *modifiers = Modifiers::CTRL;
    }
    let got = r
        .frame(&s, vec![down, press(cell, PointerButton::Primary, false)])
        .1;
    assert!(got.is_empty());
}

#[test]
fn changing_to_an_option_drops_the_odd_lot_request_and_the_old_quantity() {
    let f = Fixture::new();
    let mut r = Rig::new(Page::Depth, MEDIUM);
    let s = f.view();
    r.text(&s, "Odd lots");
    assert!(r.panel.wants().odd_lots);
    let mut m = f.market.clone();
    m.contract.conid += 1;
    m.contract.product = Product::Option { expiry: 20270917 };
    m.contract.multiplier = p("100");
    let mut option = f.view();
    option.market = &m;
    r.still(&option);
    assert!(!r.panel.wants().odd_lots);
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    assert_eq!(product_review(r.text(&s, "Buy Market")).quantity, 100);
    assert!(r.text(&option, "Buy Market").is_empty());
    r.text(&option, "2");
    assert_eq!(product_review(r.text(&option, "Buy Market")).quantity, 2);
    assert_eq!(
        product_review(Rig::new(Page::BookTrader, MEDIUM).text(&option, "Buy Market")).quantity,
        1
    );
}

#[test]
fn every_quantity_change_disarms_and_invalid_edits_remove_the_previous_quantity() {
    let f = Fixture::new();
    let s = f.view();
    for (text, expected) in [
        ("25", Some(25)),
        ("0", None),
        ("+5", None),
        ("-4", None),
        ("1.5", None),
        ("4294967296", None),
    ] {
        let mut r = Rig::new(Page::BookTrader, LARGE);
        r.text(&s, "Instant OFF");
        r.text(&s, "Qty 100 ▾");
        r.text(&s, "Qty");
        assert!(r.frame(&s, vec![Event::Text(text.into())]).1.is_empty());
        if expected.is_none() {
            let words = Screen::words(&r.still(&s));
            assert!(
                words.iter().any(|s| s == "Enter a positive whole number"),
                "{text}: {words:?}"
            );
        }
        r.text(&s, "Price");
        let result = r.text(&s, "Buy Market");
        if let Some(qty) = expected {
            let intent = product_review(result);
            assert_eq!(intent.quantity, qty);
            assert!(!intent.instant);
        } else {
            assert!(result.is_empty(), "{text} returned {result:?}");
        }
    }
    let mut r = Rig::new(Page::BookTrader, LARGE);
    r.text(&s, "Instant OFF");
    r.text(&s, "50");
    let intent = product_review(r.text(&s, "Sell Market"));
    assert_eq!(intent.quantity, 50);
    assert!(!intent.instant);

    let mut small = Rig::new(Page::BookTrader, SMALL_SLOT);
    small.settle(&s);
    small.text(&s, "Instant OFF");
    small.text(&s, "100 ▾");
    small.text(&s, "50");
    let intent = product_review(small.text(&s, "Buy Market"));
    assert_eq!(intent.quantity, 50);
    assert!(!intent.instant);
}

#[test]
fn grouped_badges_require_an_explicit_order_and_exclude_foreign_clients() {
    let mut f = Fixture::new();
    let mut duplicate = f.orders[0];
    duplicate.permanent_id += 5000;
    f.orders.push(duplicate);
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, MEDIUM);
    let start = r.find(&s, "L +1");
    let end = pos2(start.x, r.find(&s, "273.01").y);
    r.down(&s, start);
    r.frame(&s, vec![Event::PointerMoved(end)]);
    assert!(r.up(&s, end).is_empty());
    f.orders[0].client = 2;
    let s = f.view();
    r.right_click(&s, start);
    let words = Screen::words(&r.settle(&s));
    assert!(
        words
            .iter()
            .any(|w| w.contains(&format!("#{}", duplicate.permanent_id))),
        "{words:?}"
    );
    assert!(
        !words
            .iter()
            .any(|w| w.ends_with(&format!("#{}", f.orders[0].permanent_id)))
    );
}

#[test]
fn closing_a_quantity_menu_is_not_a_market_order() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::BookTrader, LARGE);
    r.text(&s, "Qty 100 ▾");
    assert!(r.text(&s, "Buy Market").is_empty());
    assert_eq!(product_review(r.text(&s, "Buy Market")).quantity, 100);
}

#[test]
fn permission_arriving_during_a_press_is_not_a_request_to_arm_or_prefill() {
    let f = Fixture::new();
    let s = f.view();
    let mut disabled = f.view();
    disabled.listing = Listing::Unknown;
    for (page, word) in [(Page::Depth, "273.04"), (Page::TimeAndSales, "273.05")] {
        let mut r = Rig::new(page, MEDIUM);
        let point = r.find(&disabled, word);
        r.down(&disabled, point);
        assert!(r.up(&s, point).is_empty(), "{page:?}");
        r.down(&s, point);
        r.still(&disabled);
        assert!(r.up(&s, point).is_empty(), "{page:?}");
        assert!(matches!(
            r.click(&s, point).as_slice(),
            [Action::FillTicket { .. }]
        ));
    }
    let mut r = Rig::new(Page::BookTrader, LARGE);
    for change in 0..3 {
        let mut from = f.view();
        match change {
            0 => from.unconfirmed = true,
            1 => from.revision += 1,
            _ => from.now += 5001,
        }
        let at = r.find(&from, "Instant OFF");
        r.down(&from, at);
        assert!(r.up(&s, at).is_empty());
        assert!(!product_review(r.text(&s, "Buy Market")).instant);
    }
}

#[test]
fn a_new_sample_at_the_same_depth_price_requires_a_new_press() {
    let f = Fixture::new();
    let s = f.view();
    let mut m = f.market.clone();
    let mut l = m.book.rows(Side::Bid)[0].clone();
    l.at += 25;
    m.book.apply(Side::Bid, 0, Change::Update(l)).unwrap();
    m.revision += 1;
    let mut next = f.view();
    next.market = &m;
    let mut r = Rig::new(Page::Depth, MEDIUM);
    let point = r.find(&s, "273.04");
    r.down(&s, point);
    assert!(r.up(&next, point).is_empty());
    assert!(matches!(
        r.click(&next, point).as_slice(),
        [Action::FillTicket { .. }]
    ));
}

#[test]
fn escape_cancels_both_edges_of_a_fast_click_in_the_same_frame() {
    let f = Fixture::new();
    let s = f.view();
    for (page, name) in [
        (Page::BookTrader, "Buy Market"),
        (Page::BookTrader, "Cancel all"),
        (Page::TimeAndSales, "273.05"),
        (Page::Depth, "273.04"),
    ] {
        let mut r = Rig::new(page, MEDIUM);
        let point = r.find(&s, name);
        r.frame(&s, vec![Event::PointerMoved(point)]);
        let mut events = stroke(Key::Escape);
        events.extend([true, false].map(|down| press(point, PointerButton::Primary, down)));
        assert!(
            r.frame(&s, events).1.is_empty(),
            "{name} handled a cancelled click"
        );
        assert_eq!(r.text(&s, name).len(), 1);
    }
}

#[test]
fn the_spread_is_not_a_price_or_an_order_target() {
    let f = Fixture::new();
    for size in [SMALL_SLOT, MEDIUM, LARGE] {
        let s = f.view();
        let mut r = Rig::new(Page::BookTrader, size);
        let spread = r.find(&s, "Spread 0.03");
        let price = r.find(&s, "300");
        let gap = pos2(price.x, spread.y);
        assert!(r.click(&s, gap).is_empty());
        r.down(&s, price);
        assert!(r.up(&s, gap).is_empty());
        assert_eq!(product_review(r.click(&s, price)).price, p("273.04"));
    }
}
