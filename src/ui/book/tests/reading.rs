use super::*;

#[test]
fn repeated_frames_reuse_visible_labels_and_sleep_holds_no_live_inputs() {
    let mut f = Fixture::new();
    f.append(PRINT_LIMIT);
    for page in PAGES {
        let mut r = Rig::new(page, MEDIUM);
        let mut s = f.view();
        let before = Screen::words(&r.settle(&s));
        assert_eq!(r.panel.cells.misses, 0, "{page:?}");
        let wants = r.panel.wants();
        assert!(wants.quote);
        assert_eq!(wants.depth, page != Page::TimeAndSales);
        assert_eq!(wants.sales, page != Page::Depth);
        assert!(r.sleep_wake() <= 256 * 1024);
        s.state = State::Loading;
        let empty = Market::new(f.market.contract.clone());
        s.market = &empty;
        let preview = Screen::words(&r.still(&s));
        let sample = if page == Page::TimeAndSales {
            "273.05"
        } else {
            "273.04"
        };
        assert!(before.iter().any(|w| w == sample));
        assert!(preview.iter().any(|w| w == sample));
        assert!(preview.iter().any(|w| w.contains("Snapshot")));
        assert!(r.text(&s, sample).is_empty());
        let mut other = empty.clone();
        other.contract.conid += 1;
        s.market = &other;
        assert!(!Screen::words(&r.still(&s)).contains(&sample.to_string()));
    }
}

#[test]
fn pausing_keeps_the_same_rows_through_full_ring_turnover() {
    let mut f = Fixture::new();
    let mut r = Rig::new(Page::TimeAndSales, SMALL_SLOT);
    r.settle(&f.view());
    r.frame(&f.view(), vec![Event::PointerMoved(pos2(170., 110.))]);
    r.frame(&f.view(), stroke(Key::Space));
    r.frame(&f.view(), vec![Event::PointerGone]);
    let before = Screen::words(&r.settle(&f.view()));
    assert!(before.iter().any(|w| w.starts_with("Paused")));
    f.append(PRINT_LIMIT + 3);
    let after = Screen::words(&r.settle(&f.view()));
    let rows = |words: &Vec<String>| {
        words
            .iter()
            .filter(|w| !w.starts_with("Paused"))
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(&before), rows(&after));
    assert!(r.text(&f.view(), "Paused · +5003 new").is_empty());
    let resumed = Screen::words(&r.settle(&f.view()));
    assert_ne!(rows(&before), rows(&resumed));
    assert!(!resumed.iter().any(|w| w.starts_with("Paused")));
}

#[test]
fn terminal_and_depth_controls_do_not_compete_for_streams() {
    let f = Fixture::new();
    let mut r = Rig::new(Page::Depth, MEDIUM);
    let mut s = f.view();
    r.settle(&s);
    assert!(!r.panel.wants().odd_lots);
    r.text(&s, "Odd lots");
    assert!(r.panel.wants().odd_lots);
    assert!(Screen::words(&r.still(&s)).iter().any(|w| w == "Odd"));
    let mut compact = Rig::new(Page::Depth, SMALL_SLOT);
    compact.text(&s, "Odd lots");
    let target = compact.find(&s, "273.04");
    compact.frame(&s, vec![Event::PointerMoved(target)]);
    compact.frame(&s, stroke(Key::C));
    assert!(matches!(
        compact.text(&s, "273.04").as_slice(),
        [Action::FillTicket { .. }]
    ));
    let mut full = f.market.clone();
    full.revision += 1;
    full.depth_feed = DepthFeed::Full;
    s.market = &full;
    s.depth_used = 3;
    assert_eq!(
        r.text(&s, "Move depth slot here"),
        [Action::MoveDepth(full.contract.clone())]
    );
    s.state = State::Lost("Offline");
    assert_eq!(r.text(&s, "Reconnect"), [Action::Reconnect]);
    let mut r = Rig::new(Page::BookTrader, SMALL_SLOT);
    s.state = State::Ready;
    r.settle(&s);
    assert!(!r.panel.wants().sales);
    assert!(matches!(r.text(&s, "300").as_slice(), [Action::Review(_)]));
}

#[test]
fn sale_filter_and_pause_use_the_visible_contract_only() {
    let mut f = Fixture::new();
    let mut r = Rig::new(Page::TimeAndSales, MEDIUM);
    let s = f.view();
    r.text(&s, "All");
    r.text(&s, "≥1 000");
    let filtered = Screen::words(&r.settle(&s));
    assert!(filtered.iter().any(|w| w == "1800"));
    assert!(!filtered.iter().any(|w| w == "47"));
    f.market.contract.conid += 1;
    f.market.tape = Tape::default();
    f.append(2);
    let output = Screen::words(&r.settle(&f.view()));
    assert!(output.iter().any(|w| w == "No matching trades"));
    assert!(!output.iter().any(|w| w == "1800"));
}

#[test]
fn an_advancing_tape_only_lays_out_the_incoming_print() {
    let mut f = Fixture::new();
    let mut r = Rig::new(Page::TimeAndSales, LARGE);
    r.settle(&f.view());
    for _ in 0..32 {
        f.append(1);
        r.still(&f.view());
        assert!(
            r.panel.cells.misses <= 7,
            "{} new labels for one print",
            r.panel.cells.misses
        );
    }
}
#[test]
fn archive_replies_belong_to_one_cursor_on_one_route_and_can_be_retried() {
    let mut f = Fixture::new();
    let mut r = Rig::new(Page::TimeAndSales, SMALL_SLOT);
    f.market.tape = Tape::resume_after(250);
    f.append(3);
    let mut s = f.view();
    let request = [Action::Earlier {
        contract: s.market.contract.clone(),
        before: 251,
    }];
    assert_eq!(r.text(&s, "Earlier trades"), request);
    let mut archive = Tape::default();
    for _ in 0..250 {
        let mut t = sample(1);
        t.price = p("43.21");
        archive.push(t, &Quotes::default(), NOW).unwrap();
    }
    let rows: Vec<_> = archive.iter().rev().cloned().collect();
    let mut other = s.market.contract.clone();
    other.exchange = "OTHER".into();
    let page = ArchivePage {
        contract: &s.market.contract,
        before: 251,
        rows: Some(&rows),
    };
    for late in [
        ArchivePage {
            contract: &other,
            ..page
        },
        ArchivePage {
            before: 250,
            ..page
        },
    ] {
        s.earlier = Some(late);
        let words = Screen::words(&r.settle(&s));
        assert!(!words.iter().any(|w| w == "43.21"));
    }
    for bad in [None, Some(&rows[1..]), Some(&rows[..249]), Some(&rows[..0])] {
        s.earlier = Some(ArchivePage { rows: bad, ..page });
        assert_eq!(r.text(&s, "Retry"), request);
    }
    s.earlier = Some(page);
    assert_eq!(
        r.text(&s, "43.21"),
        [Action::FillTicket {
            contract: s.market.contract.clone(),
            price: p("43.21"),
            at: rows[0].trade.at
        }]
    );
    r.sleep_wake();
    s.earlier = None;
    r.still(&s); // first-frame saved rows
    assert_eq!(r.frame(&s, vec![]).1, request);
    s.earlier = Some(ArchivePage {
        rows: Some(&[]),
        ..page
    });
    let words = Screen::words(&r.settle(&s));
    assert!(words.iter().any(|w| w == "Retry"));
    assert!(!words.iter().any(|w| w == "Earlier trades" || w == "43.21"));
    assert!(r.text(&s, "Paused · +0 new").is_empty());
    assert!(Screen::words(&r.still(&s)).iter().any(|w| w == "273.04"));
}

fn scroll(amount: f32) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos2(135., 145.)),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            delta: vec2(0., amount),
            modifiers: Modifiers::NONE,
        },
    ]
}

#[test]
fn scrolling_pauses_and_a_sleeping_reader_can_find_its_evicted_row() {
    let mut f = Fixture::new();
    let mut r = Rig::new(Page::TimeAndSales, SMALL_SLOT);
    let old = f.market.tape.clone();
    r.settle(&f.view());
    r.frame(&f.view(), scroll(-130.));
    for _ in 0..25 {
        r.still(&f.view());
    }
    let before = Screen::words(&r.still(&f.view()));
    assert!(before.iter().any(|w| w.starts_with("Paused")));
    r.sleep_wake();
    f.append(PRINT_LIMIT + 15);
    let mut s = f.view();
    r.still(&s); // first-frame saved rows
    let got = r.frame(&s, vec![]).1;
    let [
        Action::Earlier {
            contract,
            before: cursor,
        },
    ] = got.as_slice()
    else {
        panic!("{got:?}")
    };
    assert_eq!(contract, &f.market.contract);
    assert!(*cursor > 1 && *cursor < old.newest() + 1);
    assert!(r.frame(&s, vec![]).1.is_empty());
    let page: Vec<_> = old
        .iter()
        .rev()
        .filter(|p| p.id < *cursor)
        .cloned()
        .collect();
    s.earlier = Some(ArchivePage {
        contract,
        before: *cursor,
        rows: Some(&page),
    });
    let after = Screen::words(&r.settle(&s));
    let rows = |words: Vec<String>| {
        words
            .into_iter()
            .filter(|w| !w.starts_with("Paused"))
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(before), rows(after));
    r.text(&s, "Paused · +5015 new");
    assert!(
        !Screen::words(&r.still(&s))
            .iter()
            .any(|w| w.starts_with("Paused"))
    );
}

#[test]
fn scrolling_after_eviction_requests_the_next_visible_print_from_disk() {
    let mut f = Fixture::new();
    let mut r = Rig::new(Page::TimeAndSales, SMALL_SLOT);
    r.settle(&f.view());
    r.frame(&f.view(), vec![Event::PointerMoved(pos2(140., 160.))]);
    r.frame(&f.view(), stroke(Key::Space));
    let last = f.market.tape.newest();
    f.append(PRINT_LIMIT + 1);
    let s = f.view();
    let mut actions = r.frame(&s, scroll(-120.)).1;
    for _ in 0..8 {
        actions.extend(r.frame(&s, vec![]).1);
    }
    assert!(
        matches!(actions.as_slice(),[Action::Earlier{before,..}] if *before<=last),
        "{actions:?}"
    );
}

#[test]
fn the_midpoint_does_not_round_to_either_side() {
    assert_eq!(depth::midpoint(p("273.04"), p("273.07"), 2), "273.055");
    assert_eq!(
        depth::midpoint(Price::from_units(1), Price::from_units(2), 12),
        "0.0000000000015"
    );
    assert_eq!(depth::midpoint(p("101.99"), p("102.01"), 2), "102.00");
}
#[test]
fn waking_draws_a_disabled_first_frame_even_if_another_window_has_a_live_read() {
    let f = Fixture::new();
    for page in PAGES {
        let mut r = Rig::new(page, MEDIUM);
        let s = f.view();
        r.settle(&s);
        let wants = r.panel.wants();
        assert!(r.sleep_wake() <= 256 * 1024);
        assert_eq!(r.panel.wants(), wants);
        let first = Screen::words(&r.still(&s));
        assert!(first.iter().any(|w| w.contains("Snapshot")));
        assert!(first.iter().any(|w| w == "273.04"));
        let second = Screen::words(&r.still(&s));
        assert!(!second.iter().any(|w| w.contains("Snapshot")));
        if page == Page::BookTrader {
            assert!(matches!(
                r.text(&s, "Buy Market").as_slice(),
                [Action::Review(_)]
            ));
        }
    }
}

#[test]
fn disconnect_with_an_empty_read_keeps_rows_but_never_an_order_target() {
    let f = Fixture::new();
    let empty = Market::new(f.market.contract.clone());
    for page in PAGES {
        let mut r = Rig::new(page, MEDIUM);
        r.settle(&f.view());
        let mut s = f.view();
        s.state = State::Lost("Offline");
        s.market = &empty;
        s.unconfirmed = true;
        let words = Screen::words(&r.settle(&s));
        assert!(words.iter().any(|w| w.contains("Connection lost")));
        if page == Page::BookTrader {
            assert!(words.iter().any(|w| w.contains("Unconfirmed")));
        }
        assert!(r.text(&s, "273.04").is_empty());
        assert_eq!(r.text(&s, "Reconnect"), [Action::Reconnect]);
        s.state = State::Loading;
        let words = Screen::words(&r.settle(&s));
        assert!(words.iter().any(|w| w.contains("Snapshot")));
        if page == Page::BookTrader {
            assert!(words.iter().any(|w| w.contains("Unconfirmed")));
        }
        s.generation += 1;
        let next = Screen::words(&r.settle(&s));
        assert!(!next.iter().any(|w| w == "273.04" || w.contains("Snapshot")));
    }
}

#[test]
fn the_sleep_budget_survives_oversized_metadata() {
    let mut f = Fixture::new();
    f.market.contract.symbol = "X".repeat(300_000).into();
    let mut panel = Panel::new(2, Page::BookTrader);
    panel.binding = Some(Binding::of(&f.view()));
    let kept = panel.sleep();
    assert!(kept.bytes() <= 256 * 1024);
    assert!(kept.binding.is_none());
}

#[test]
fn tape_feed_and_filter_are_usable_before_the_first_trade() {
    let mut f = Fixture::new();
    f.market.tape = Tape::default();
    for (feed, text) in [
        (
            SalesFeed::Cooldown { until: NOW + 11500 },
            "Waiting · 12s IBKR cooldown",
        ),
        (SalesFeed::Options, "Option trades · 15 s"),
        (SalesFeed::Volume, "RTVolume"),
    ] {
        f.market.sales_feed = feed;
        let mut s = f.view();
        s.state = State::Loading;
        let mut r = Rig::new(Page::TimeAndSales, LARGE);
        let words = Screen::words(&r.settle(&s));
        assert!(words.iter().any(|w| w == text), "{words:?}");
    }
    let mut r = Rig::new(Page::TimeAndSales, LARGE);
    let mut s = f.view();
    s.state = State::Loading;
    r.text(&s, "All");
    r.text(&s, "Min size");
    r.frame(&s, vec![Event::Text("1700".into())]);
    r.text(&s, "Time");
    f.append(6);
    let words = Screen::words(&r.settle(&f.view()));
    assert!(words.iter().any(|w| w == "1800"), "{words:?}");
    assert!(!words.iter().any(|w| w == "650" || w == "300"), "{words:?}");
}

#[test]
fn cold_refusals_and_resets_do_not_hide_behind_a_loading_message() {
    let f = Fixture::new();
    let mut m = Market::new(f.market.contract.clone());
    m.depth_feed = DepthFeed::Full;
    let mut s = f.view();
    s.market = &m;
    s.state = State::Loading;
    s.depth_used = 3;
    let mut r = Rig::new(Page::Depth, SMALL_SLOT);
    assert_eq!(
        r.text(&s, "Move depth slot here"),
        [Action::MoveDepth(m.contract.clone())]
    );
    let mut reset = m.clone();
    reset.depth_feed = DepthFeed::Resetting;
    s.market = &reset;
    assert!(
        Screen::words(&r.settle(&s))
            .iter()
            .any(|w| w.contains("Resetting depth"))
    );
    let mut refused = m.clone();
    refused.quote_error = Some(FeedError::Refused(354));
    s.market = &refused;
    s.unconfirmed = true;
    let mut r = Rig::new(Page::BookTrader, SMALL_SLOT);
    let words = Screen::words(&r.settle(&s));
    assert!(words.iter().any(|w| w.contains("354")));
    assert_eq!(
        words
            .iter()
            .filter(|w| w.as_str() == "Unconfirmed order")
            .count(),
        1
    );
    assert!(r.text(&s, "Buy Market").is_empty());
}

#[test]
fn a_reopened_archive_is_not_reported_as_a_new_live_print() {
    let mut f = Fixture::new();
    let mut r = Rig::new(Page::TimeAndSales, MEDIUM);
    f.market.sales_at = None;
    let old = Screen::words(&r.settle(&f.view()));
    assert!(old.iter().any(|w| w.starts_with("Snapshot")));
    assert!(!old.iter().any(|w| w == "Live ticks"));
    f.append(1);
    f.market.sales_at = Some(NOW);
    let current = Screen::words(&r.settle(&f.view()));
    assert!(current.iter().any(|w| w == "Live ticks"));
}

#[test]
fn a_lost_feed_freezes_the_last_read_even_if_a_late_update_reaches_the_host() {
    let f = Fixture::new();
    let mut late = Fixture::new();
    late.market.book.reset();
    late.market.quotes.bid = quote("909.00", 10.);
    late.market.quotes.ask = quote("909.01", 50.);
    late.market.depth_feed = DepthFeed::Full;
    late.market.tape = Tape::default();
    let mut t = sample(1);
    t.price = p("909.00");
    late.market.tape.push(t, &late.market.quotes, NOW).unwrap();
    late.market.revision += 1;
    for page in PAGES {
        let mut r = Rig::new(page, MEDIUM);
        r.settle(&f.view());
        let mut s = late.view();
        s.state = State::Lost("Late");
        let words = Screen::words(&r.settle(&s));
        assert!(words.iter().any(|w| w == "273.04"), "{page:?}: {words:?}");
        assert!(!words.iter().any(|w| w.contains("909")));
        s.state = State::ReadOnly("New connection");
        let words = Screen::words(&r.settle(&s));
        assert!(words.iter().any(|w| w.contains("909")));
    }
}

#[test]
fn tape_size_edits_use_the_entire_input_and_do_not_replace_a_valid_threshold_on_error() {
    let f = Fixture::new();
    let s = f.view();
    let mut r = Rig::new(Page::TimeAndSales, MEDIUM);
    r.text(&s, "All");
    r.text(&s, "Min size");
    r.frame(&s, vec![Event::Paste("00000000001000".into())]);
    let words = Screen::words(&r.still(&s));
    assert!(words.iter().any(|word| word == "≥1000"), "{words:?}");
    assert!(!words.iter().any(|word| word == "47"));
    for _ in 0..14 {
        r.frame(&s, stroke(Key::Backspace));
    }
    assert!(Screen::words(&r.still(&s)).iter().any(|word| word == "47"));
    // A leading zero could clear the filter before the last deletion.
    r.frame(&s, vec![Event::Text("9".into())]);
    assert!(Screen::words(&r.still(&s)).iter().any(|word| word == "≥9"));
    r.frame(&s, stroke(Key::Backspace));
    assert!(!Screen::words(&r.still(&s)).iter().any(|word| word == "≥9"));
    r.frame(&s, vec![Event::Paste("+50".into())]);
    let words = Screen::words(&r.still(&s));
    assert!(
        words.iter().any(|word| word == "Enter a whole number"),
        "{words:?}"
    );
    r.text(&s, "Time");

    r.click(&s, pos2(MEDIUM.x - 13., 14.));
    r.text(&s, "1000");
    r.frame(&s, stroke(Key::End));
    for _ in 0..4 {
        r.frame(&s, stroke(Key::Backspace));
    }
    r.frame(&s, vec![Event::Text("0".into())]);
    let words = Screen::words(&r.still(&s));
    assert!(
        words
            .iter()
            .any(|word| word == "Enter a positive whole number"),
        "{words:?}"
    );
}

#[test]
fn a_rejected_request_or_depth_reset_replaces_a_reconnecting_preview() {
    let f = Fixture::new();
    for page in PAGES {
        let mut r = Rig::new(page, SMALL_SLOT);
        r.settle(&f.view());
        let mut s = f.view();
        let empty = Market::new(f.market.contract.clone());
        s.market = &empty;
        s.state = State::Loading;
        assert!(
            Screen::words(&r.still(&s))
                .iter()
                .any(|w| w.contains("Snapshot"))
        );
        let mut failed = empty.clone();
        if page == Page::TimeAndSales {
            failed.sales_error = Some(FeedError::Refused(354));
        } else {
            failed.depth_feed = DepthFeed::Resetting;
        }
        s.market = &failed;
        let words = Screen::words(&r.still(&s));
        assert!(
            !words
                .iter()
                .any(|w| w.contains("Snapshot") || w == "273.04")
        );
        let reason = if page == Page::TimeAndSales {
            "IBKR 354"
        } else {
            "Resetting depth"
        };
        assert!(
            words.iter().any(|w| w.contains(reason)),
            "{page:?} {words:?}"
        );
        let mut interrupted = empty.clone();
        interrupted.quote_error = Some(FeedError::Interrupted);
        s.market = &interrupted;
        let words = Screen::words(&r.still(&s));
        assert!(words.iter().any(|w| w == "No quote"), "{words:?}");
    }
}
