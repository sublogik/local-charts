use super::*;

// A large index quote at an off-cent increment. Update the actual contracts
// alongside their prices so all the ordinary listing checks still apply.
fn index() -> Snapshot {
    let mut s = fixture();
    s.spot = Figure::price(10015.375, NOW - 500);
    let underlying = Arc::make_mut(&mut s.underlying);
    underlying.symbol = "INDEX-MAR".into();
    underlying.asset = Asset::Index;
    let mut dates = s.expiries.to_vec();
    for e in &mut dates {
        Arc::make_mut(&mut e.series).underlying = s.underlying.clone();
    }
    s.expiries = dates.into();
    for (c, e) in s.chains.iter_mut().zip(s.expiries.iter()) {
        let mut rows = c.rows.clone();
        for row in &mut rows {
            row.strike = row.strike * 100. + 0.375;
            for (contract, right) in [(&mut row.call, Right::Call), (&mut row.put, Right::Put)] {
                let quote = s.quotes.get_mut(&contract.as_ref().unwrap().id).unwrap();
                let updated = Arc::make_mut(&mut quote.contract);
                updated.strike = row.strike;
                updated.expiry = e.clone();
                updated.local_symbol = format!("INDEX{}{:?}", row.strike, right).into();
                *contract = Some(quote.contract.clone());
                for col in [Column::Bid, Column::Ask, Column::Last, Column::Close] {
                    let v = &mut quote.data[col].as_mut().unwrap().value;
                    *v = (*v * 100.).round() + 0.125;
                }
                quote.data[Column::OpenInterest] = Figure::received(1823100., NOW - 120000);
            }
        }
        *c = Arc::new(Chain {
            expiry: e.clone(),
            rows,
            at_ms: c.at_ms,
        });
    }
    s
}

#[test]
fn losing_lines_shows_the_book_time_and_cannot_leave_a_draft_price() {
    for grant in [0, 2] {
        let mut s = fixture();
        s.lines = Lines {
            open: grant,
            granted: grant,
            rotating_since_ms: (grant > 0).then_some(NOW - 2000),
        };
        for q in s.quotes.values_mut() {
            q.active = false;
        }
        let q = s.quotes.get_mut(&31).unwrap();
        q.data[Column::Bid].as_mut().unwrap().at_ms -= 3000;
        let ask = price(q.data[Column::Ask].unwrap().value);
        let mut page = OptionChain::default();
        let mut view = viewer(vec2(320., 220.));
        let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
        view.frame(vec![], &mut frame);
        assert!(view.words().contains(&clock(Some(NOW - 3200))));
        view.click_text(&ask, &mut frame);
        view.click_text(tr!("Filters"), &mut frame);
        view.click_top_text(tr!("Columns"), &mut frame);
        scroll_columns(&mut view, &mut frame);
        view.click_top_text(words::column(Column::Time), &mut frame);
        view.press_key(Key::Escape, &mut frame);
        assert!(view.words().contains(&clock(Some(NOW - 3200))));
        assert!(page.selection.columns.is_empty());
        s.lines = Lines {
            open: 6,
            granted: 6,
            rotating_since_ms: None,
        };
        for q in s.quotes.values_mut() {
            q.active = true;
        }
        view.frame(vec![], &mut |ui| assert!(page.show(ui, &s).is_empty()));
        assert!(!view.words().contains(&clock(Some(NOW - 3200))));
    }
}

#[test]
fn missing_data_and_account_restrictions_are_both_explained() {
    let mut s = fixture();
    s.needs_opra = true;
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(320., 220.));
    for reason in [
        "Read-Only API",
        "A very long explanation from the active broker account that would otherwise hide the separate market data notice.",
    ] {
        s.state = State::ReadOnly(reason.into());
        view.frame(vec![], &mut |ui| assert!(page.show(ui, &s).is_empty()));
        let words = view.words().join(" ");
        assert!(
            words.contains(tr!("Read only")) && words.contains("OPRA"),
            "{words}"
        );
        if reason == "Read-Only API" {
            assert!(words.contains(reason));
        } else {
            assert!(!words.contains(reason));
        }
    }
}

#[test]
fn option_feeds_report_only_visible_contracts_and_drawer_legs() {
    let mut s = fixture();
    let mut page = OptionChain::default();
    let mut view = viewer(vec2(320., 220.));
    let ask = price(s.quotes[&31].data[Column::Ask].unwrap().value);
    for feed in [
        Feed::Delayed,
        Feed::Frozen,
        Feed::DelayedFrozen,
        Feed::Unknown,
    ] {
        s.quotes.get_mut(&31).unwrap().feed = feed;
        let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
        view.frame(vec![], &mut frame);
        let warning = words::feed(feed).to_string();
        assert!(view.words().contains(&warning), "{feed:?}");
        view.click_text(&ask, &mut frame);
        view.click_text(tr!("Puts"), &mut frame);
        assert!(!view.words().contains(&warning));
        view.click_text(tr!("Calls"), &mut frame);
        assert!(view.words().contains(&warning));
    }
    // An offscreen strike in the drawer still contributes to its net price.
    let mut page = strategy(&s, Strategy::Vertical);
    page.selection.first = Some(0);
    view.frame(vec![], &mut |ui| assert!(page.show(ui, &s).is_empty()));
    assert!(
        view.words()
            .contains(&words::feed(Feed::Unknown).to_owned())
    );
    page.selection.builder = false;
    view.frame(vec![], &mut |ui| assert!(page.show(ui, &s).is_empty()));
    assert!(
        !view
            .words()
            .contains(&words::feed(Feed::Unknown).to_owned())
    );
}

#[test]
#[ignore = "writes combinations of limits, prices and view sizes"]
fn combinations_gallery() {
    for (tier, w, h) in [
        ("small", 320., 220.),
        ("medium", 420., 310.),
        ("large", 860., 525.),
    ] {
        let mut screen = Screen::new(vec2(w, h));
        screen.run(vec![], |_| {});
        for case in [
            "index",
            "index-calendar",
            "no-lines",
            "readonly-opra",
            "long-readonly-opra",
            "loading-rows",
            "masked",
            "readonly-legs",
            "stale-legs",
            "estimated",
            "long-lost",
            "option-delayed",
            "option-frozen",
            "combo-partial",
            "legs-rotating",
        ] {
            let mut s = if case.starts_with("index") {
                index()
            } else {
                fixture()
            };
            let mut page = match case {
                "index-calendar" => strategy(&s, Strategy::Calendar),
                "masked" | "readonly-legs" | "stale-legs" | "combo-partial" | "legs-rotating" => {
                    strategy(&s, Strategy::IronCondor)
                }
                _ => OptionChain::default(),
            };
            match case {
                "loading-rows" => {
                    s.state = State::Loading;
                    s.lines = Lines::default();
                    s.quotes.clear();
                }
                "readonly-legs" => {
                    s.state = State::ReadOnly("Read-Only API".into());
                }
                "stale-legs" => {
                    s.now_ms += 22000;
                }
                "combo-partial" | "readonly-opra" | "long-readonly-opra" => {
                    s.needs_opra = true;
                    for q in s.quotes.values_mut() {
                        q.feed = Feed::Delayed;
                    }
                    if case == "long-readonly-opra" {
                        s.state = State::ReadOnly("This account does not have permission to place trades on this trading platform.".into());
                    } else if case == "readonly-opra" {
                        s.state = State::ReadOnly("Read-Only API".into());
                    }
                }
                "option-delayed" | "option-frozen" => {
                    s.quotes.get_mut(&31).unwrap().feed = if case == "option-delayed" {
                        Feed::Delayed
                    } else {
                        Feed::Frozen
                    };
                }
                "long-lost" => {
                    s.state = State::Lost(
                        "IB Gateway lost the connection to the market data farm.".into(),
                    )
                }
                "masked" => s.masked = true,
                "estimated" => {
                    for q in s.quotes.values_mut() {
                        for col in [
                            Column::Iv,
                            Column::Delta,
                            Column::Gamma,
                            Column::Vega,
                            Column::Theta,
                        ] {
                            q.data[col] = None;
                        }
                    }
                }
                "index" | "no-lines" | "legs-rotating" => {
                    let n = if case == "no-lines" { 0 } else { 2 };
                    s.lines = Lines {
                        open: n,
                        granted: n,
                        rotating_since_ms: (n > 0).then_some(NOW - 2000),
                    };
                    for (&id, q) in &mut s.quotes {
                        q.active = n > 0 && (id == 31 || id == 32);
                    }
                }
                _ => {}
            }
            show(&mut page, &mut screen, &s);
            let out = show(&mut page, &mut screen, &s);
            screen.save(&format!("mix-{tier}-{case}"), out);
        }
    }
}
