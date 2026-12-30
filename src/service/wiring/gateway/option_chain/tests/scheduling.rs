use super::*;

fn quote<'a>(pool: &'a Pool<Recorded>, s: &Snapshot, id: i32) -> &'a Quote {
    pool.quote(&s.quotes[&id].contract).unwrap()
}

#[test]
fn grants_rotate_without_starvation_and_never_exceed_peak_or_leak_leases() {
    let s = sample(3);
    let mut wanted = (1..=6)
        .map(|i| s.quotes[&i].contract.clone())
        .collect::<Vec<_>>();
    wanted.push(wanted[0].clone());
    let mut pool = Pool::new(Recorded::default());
    let first = pool.refresh(&wanted, 0, 40, 1, NOW).unwrap();
    assert_eq!(first.open, 2);
    assert_eq!(first.rotating_since_ms, Some(NOW));
    assert!(quote(&pool, &s, 1).active && quote(&pool, &s, 2).active);
    wanted.reverse();
    for i in 1..=10 {
        pool.refresh(&wanted, 0, 40, 1, NOW + i * 1000).unwrap();
        wanted.rotate_left(1);
    }
    assert_eq!(pool.quotes().len(), 6);
    assert_eq!(pool.quotes().filter(|q| q.active).count(), 2);
    assert_eq!(pool.source.peak.load(Relaxed), 2);
    assert_eq!(
        quote(&pool, &s, 1).data[Column::Ask].unwrap().at_ms,
        NOW + 3000
    );
    assert_eq!(
        pool.refresh(&wanted[..2], 0, 1, 1, NOW + 11000)
            .unwrap()
            .open,
        1
    );
    assert_eq!(pool.source.active.load(Relaxed), 1);
    assert_eq!(pool.refresh(&wanted, 0, 0, 1, NOW + 12000).unwrap().open, 0);
    assert_eq!(pool.source.active.load(Relaxed), 0);
    pool.refresh(&wanted, 0, 1, 1, NOW + 13000).unwrap();
    pool.refresh(&[], 0, 2, 1, NOW + 14000).unwrap();
    assert_eq!(pool.source.active.load(Relaxed), 0);
    assert_eq!(pool.quotes().len(), 0);
}

#[test]
fn stable_subscriptions_refresh_oi_and_discard_old_generations_gaps_and_refusals() {
    let s = sample(1);
    let c = &s.quotes[&1].contract;
    let wanted = [c.clone(), c.clone()];
    let mut pool = Pool::new(Recorded::default());
    let status = pool.refresh(&wanted, 0, 2, 1, NOW).unwrap();
    assert_eq!((status.open, status.rotating_since_ms), (1, None));
    pool.refresh(&wanted, 0, 2, 1, NOW + 1000).unwrap();
    assert_eq!(pool.source.opened.load(Relaxed), 1);
    pool.refresh(&wanted, 0, 2, 1, NOW + 301_000).unwrap();
    assert_eq!(pool.source.opened.load(Relaxed), 2);
    pool.refresh(&wanted, 0, 2, 2, NOW + 302_000).unwrap();
    assert_eq!(pool.source.opened.load(Relaxed), 3);
    assert_eq!(quote(&pool, &s, 1).generation, 2);
    pool.source.gap = true;
    assert_eq!(
        pool.refresh(&wanted, 0, 2, 2, NOW + 303_000),
        Err(Error::ConnectionLost)
    );
    assert_eq!(pool.source.active.load(Relaxed), 0);
    assert!(!quote(&pool, &s, 1).active);
    pool.source.gap = false;
    pool.source.refused = true;
    assert!(matches!(
        pool.refresh(&wanted, 0, 2, 2, NOW + 304_000),
        Err(Error::Refused { code: 101, .. })
    ));
    assert_eq!(pool.source.active.load(Relaxed), 0);
    let mut routed = c.clone();
    Arc::make_mut(&mut routed).strike += 1.;
    assert!(matches!(
        pool.refresh(&[c.clone(), routed], 0, 2, 2, NOW + 305_000),
        Err(Error::Malformed(_))
    ));
}

#[test]
fn the_planners_grant_cannot_spend_the_reserve_or_other_readers_lines() {
    assert_eq!(pool::free_lines(15, 90, 10), 5);
    assert_eq!(pool::free_lines(0, 120, 10), 0);
    assert_eq!(pool::free_lines(100, 0, 200), 0);
    assert_eq!(pool::free_lines(0, 0, 20), 100);
    let s = sample(60);
    let visible = s.chains[0]
        .rows
        .iter()
        .flat_map(|r| r.call.iter().chain(&r.put))
        .cloned()
        .collect::<Vec<_>>();
    let mut pool = Pool::new(Recorded {
        limit: Some(500),
        ..Recorded::default()
    });
    assert_eq!(pool.refresh(&visible, 0, 400, 1, NOW).unwrap().open, 100);
    assert_eq!(
        pool.refresh(&visible, 0, 400, 1, NOW + 5_001).unwrap().open,
        100
    );
    assert_eq!(pool.source.peak.load(Relaxed), 100);
    assert_eq!(pool.quotes().len(), 120);
}

#[test]
fn a_selected_spread_stays_live_as_the_rest_take_turns() {
    let s = sample(3);
    let visible = (1..=6)
        .map(|i| s.quotes[&i].contract.clone())
        .collect::<Vec<_>>();
    let mut pool = Pool::new(Recorded {
        limit: Some(4),
        ..Recorded::default()
    });
    for turn in 0..6 {
        pool.refresh(&visible, 2, 4, 1, NOW + turn * 5000).unwrap();
        assert!(quote(&pool, &s, 1).active && quote(&pool, &s, 2).active);
        let wing = 3 + 2 * (turn % 2) as i32;
        assert!(quote(&pool, &s, wing).active && quote(&pool, &s, wing + 1).active);
    }
    assert_eq!(pool.source.opened.load(Relaxed), 14);
    // If no seat can be left over, neither selected nor unselected legs starve.
    let mut seen = std::collections::BTreeSet::new();
    for turn in 0..3 {
        pool.refresh(&visible, 2, 2, 1, NOW + 30_000 + turn * 5000)
            .unwrap();
        seen.extend(pool.quotes().filter(|q| q.active).map(|q| q.contract.id));
    }
    assert_eq!(seen.len(), 6);
    // Changing the focus, even with the same set of ids, changes the priority.
    let reversed = visible.iter().rev().cloned().collect::<Vec<_>>();
    pool.refresh(&visible, 2, 3, 1, NOW + 50_000).unwrap();
    pool.refresh(&reversed, 2, 3, 1, NOW + 51_000).unwrap();
    assert!(quote(&pool, &s, 6).active && quote(&pool, &s, 5).active);
    let n = pool.source.opened.load(Relaxed);
    pool.refresh(&reversed, 2, 3, 1, NOW + 50_999).unwrap();
    assert_eq!(pool.source.opened.load(Relaxed), n + 3);
    assert_eq!(pool.quotes().len(), 3);
    assert!(
        pool.quotes()
            .all(|q| q.data[Column::Ask].unwrap().at_ms == NOW + 50_999)
    );
}

#[test]
fn a_permission_or_listing_refusal_leaves_other_streams_intact_and_retries_bounded() {
    let s = sample(2);
    let visible = (1..=4)
        .map(|i| s.quotes[&i].contract.clone())
        .collect::<Vec<_>>();
    let mut pool = Pool::new(Recorded::default());
    pool.refresh(&visible, 0, 2, 1, NOW).unwrap();
    pool.source.denied = Some(1);
    pool.source.unavailable = Some(3);
    assert_eq!(pool.refresh(&visible, 0, 2, 1, NOW + 10).unwrap().open, 1);
    assert!(matches!(
        pool.refusal(&s.quotes[&1].contract),
        Some(Error::Refused { code: 10089, .. })
    ));
    assert!(!quote(&pool, &s, 1).active);
    assert!(quote(&pool, &s, 2).active);
    pool.refresh(&visible, 0, 2, 1, NOW + 20).unwrap();
    assert!(matches!(
        pool.refusal(&s.quotes[&3].contract),
        Some(Error::Refused { code: 200, .. })
    ));
    assert_eq!(pool.refresh(&visible, 0, 2, 1, NOW + 30).unwrap().open, 2);
    assert!(quote(&pool, &s, 4).active);
    pool.source.denied = None;
    pool.source.unavailable = None;
    pool.refresh(&visible, 0, 2, 1, NOW + 59_000).unwrap();
    assert_eq!(pool.source.opened.load(Relaxed), 3);
    pool.refresh(&visible, 0, 2, 1, NOW + 61_000).unwrap();
    assert!(
        pool.refusal(&s.quotes[&1].contract).is_none()
            && pool.refusal(&s.quotes[&3].contract).is_none()
    );
    assert!(quote(&pool, &s, 1).active);
    assert_eq!(pool.source.peak.load(Relaxed), 2);
    pool.refresh(&[], 0, 2, 1, NOW + 61_010).unwrap();
    assert_eq!(pool.source.active.load(Relaxed), 0);
}

#[test]
fn distinct_venues_share_one_grant_but_do_not_share_prices() {
    let s = sample(1);
    let smart = &s.quotes[&1].contract;
    let mut directed = smart.clone();
    Arc::make_mut(&mut Arc::make_mut(&mut directed).expiry.series).exchange = "CBOE".into();
    let other = &s.quotes[&2].contract;
    let mut pool = Pool::new(Recorded {
        limit: Some(3),
        ..Recorded::default()
    });
    let all = [
        smart.clone(),
        other.clone(),
        smart.clone(),
        directed.clone(),
    ];
    let first = pool.refresh(&all, 0, 3, 1, NOW).unwrap();
    assert_eq!(first.open, 3);
    assert_eq!(pool.source.peak.load(Relaxed), 3);
    assert_eq!(pool.source.opened.load(Relaxed), 3);
    let mut snapshot = Snapshot::loading(s.underlying.clone(), s.today, NOW, 1);
    let mut demand = Demand {
        underlying: Some(s.underlying.clone()),
        quotes: all.to_vec(),
        ..Demand::default()
    };
    // Each publication must select the requested venue even if the merged
    // list contains both conids and the other venue appears first or last.
    for (requested, expected, count) in [(smart, 2., 2), (&directed, 2.25, 1)] {
        demand.expiry = Some(requested.expiry.clone());
        pool.copy_quotes(&demand, &mut snapshot);
        assert_eq!(snapshot.quotes.len(), count);
        assert_eq!(
            snapshot.quote(requested).unwrap().data[Column::Ask],
            Figure::received(expected, NOW)
        );
    }
    snapshot.generation += 1;
    pool.copy_quotes(&demand, &mut snapshot);
    assert!(snapshot.quotes.is_empty());
    snapshot.generation -= 1;
    demand.underlying = None;
    pool.copy_quotes(&demand, &mut snapshot);
    assert!(snapshot.quotes.is_empty());
    demand.underlying = Some(s.underlying.clone());
    let e = demand.expiry.as_mut().unwrap();
    Arc::make_mut(&mut Arc::make_mut(&mut e.series).underlying).id += 1;
    pool.copy_quotes(&demand, &mut snapshot);
    assert!(snapshot.quotes.is_empty());

    // Keep just one venue. A late refusal on the other must not block it.
    pool.source.denied_venue = Some("CBOE");
    assert_eq!(pool.refresh(&all, 0, 3, 1, NOW + 10).unwrap().open, 2);
    assert!(pool.refusal(smart).is_none());
    assert!(pool.refusal(&directed).is_some());
    assert!(pool.quote(smart).unwrap().active);
    assert!(!pool.quote(&directed).unwrap().active);
    pool.refresh(std::slice::from_ref(smart), 0, 3, 1, NOW + 20)
        .unwrap();
    assert!(pool.quote(&directed).is_none());
    assert!(pool.refusal(&directed).is_none());
    assert_eq!(pool.source.active.load(Relaxed), 1);
}

#[test]
fn a_falling_line_limit_takes_effect_during_the_batch() {
    // A reduction on the very last subscription won't be noticed
    // by a check that runs only before opening the next one.
    for (after, left) in [(3, 0), (3, 1), (3, 2), (8, 0), (8, 2)] {
        let s = sample(4);
        let visible = (1..=8)
            .map(|id| s.quotes[&id].contract.clone())
            .collect::<Vec<_>>();
        let mut pool = Pool::new(Recorded {
            limit: Some(8),
            shrink: Some((after, left)),
            ..Recorded::default()
        });
        let lines = pool.refresh(&visible, 1, 8, 1, NOW).unwrap();
        assert_eq!(pool.source.peak.load(Relaxed), after);
        assert_eq!((lines.granted, lines.open), (left, left));
        assert_eq!(lines.rotating_since_ms.is_some(), left > 0);
        for (i, c) in visible.iter().enumerate() {
            assert_eq!(pool.quote(c).is_some_and(|q| q.active), i < left);
        }
        assert_eq!(
            pool.refresh(&visible, 1, 8, 1, NOW + 100).unwrap().open,
            left
        );
        assert_eq!(pool.source.active.load(Relaxed), left);
    }
}

// Both exchanges carry the same conid. With only one spare line an old
// venue must release it before the worker subscribes to the next.
#[test]
fn one_line_alternates_between_two_books_for_the_same_conid() {
    let s = sample(1);
    let mut directed = s.quotes[&1].contract.clone();
    Arc::make_mut(&mut Arc::make_mut(&mut directed).expiry.series).exchange = "CBOE".into();
    let both = [s.quotes[&1].contract.clone(), directed];
    let mut pool = Pool::new(Recorded::default());
    for i in 0..8 {
        let state = pool.refresh(&both, 0, 1, 1, NOW + i * 5000).unwrap();
        assert_eq!(state.open, 1);
        assert_eq!(pool.source.peak.load(Relaxed), 1);
        for (j, c) in both.iter().enumerate() {
            assert_eq!(pool.quote(c).is_some_and(|q| q.active), i as usize % 2 == j);
        }
    }
}

#[test]
fn a_fluctuating_atm_boundary_cannot_starve_visible_wings() {
    let s = sample(4);
    let all = (1..=7)
        .map(|id| s.quotes[&id].contract.clone())
        .collect::<Vec<_>>();
    let mut pool = Pool::new(Recorded::default());
    for seconds in 0..=20 {
        let first = (seconds % 2) as usize;
        pool.refresh(&all[first..first + 6], 0, 2, 1, NOW + seconds * 1000)
            .unwrap();
        assert_eq!(pool.source.active.load(Relaxed), 2);
        let hidden = if first == 0 { 6 } else { 0 };
        assert!(pool.quote(&all[hidden]).is_none());
    }
    for c in &all[1..6] {
        assert!(pool.quote(c).is_some(), "never received {}", c.id);
    }
    assert!(pool.source.opened.load(Relaxed) < 20);
}
#[test]
fn a_new_focus_gets_the_first_turn_even_when_it_uses_the_entire_grant() {
    let s = sample(3);
    let mut order = (1..=6)
        .map(|id| s.quotes[&id].contract.clone())
        .collect::<Vec<_>>();
    let mut pool = Pool::new(Recorded::default());
    pool.refresh(&order, 0, 2, 1, NOW).unwrap();
    order.reverse();
    pool.refresh(&order, 2, 2, 1, NOW + 20).unwrap();
    assert!(quote(&pool, &s, 6).active && quote(&pool, &s, 5).active);
    pool.refresh(&order, 2, 2, 1, NOW + 5100).unwrap();
    assert!(quote(&pool, &s, 4).active && quote(&pool, &s, 3).active);
    order.rotate_left(1);
    pool.refresh(&order, 2, 2, 1, NOW + 5200).unwrap();
    assert!(quote(&pool, &s, 5).active && quote(&pool, &s, 4).active);
}

#[test]
fn other_panels_borrowing_lines_cannot_keep_restarting_a_rotation() {
    let s = sample(4);
    let order = (1..=8)
        .map(|id| s.quotes[&id].contract.clone())
        .collect::<Vec<_>>();
    for cadence in [2, 5] {
        for focus in 0..=3 {
            let mut pool = Pool::new(Recorded {
                limit: Some(4),
                ..Recorded::default()
            });
            for second in 0..=65 {
                let grant = if second % cadence == 0 { 2 } else { 3 };
                let lines = pool
                    .refresh(&order, focus, grant, 1, NOW + second * 1000)
                    .unwrap();
                assert_eq!(lines.open, grant);
                assert_eq!(pool.source.active.load(Relaxed), grant);
                if focus < grant {
                    for c in &order[..focus] {
                        assert!(pool.quote(c).unwrap().active);
                    }
                }
            }
            assert_eq!(
                pool.quotes().len(),
                order.len(),
                "focus {focus} cadence {cadence}"
            );
        }
    }
}

#[test]
fn a_connection_change_between_streams_rejects_the_batch_and_releases_every_lease() {
    let s = sample(2);
    let wanted = (1..=4)
        .map(|id| s.quotes[&id].contract.clone())
        .collect::<Vec<_>>();
    for reset in [false, true] {
        let mut pool = Pool::new(Recorded::default());
        pool.refresh(&wanted, 0, 2, 1, NOW).unwrap();
        if reset {
            pool.source.reset_on = Some(2);
        } else {
            pool.source.retire_first_on = Some(2);
        }
        assert!(matches!(
            pool.refresh(&wanted, 0, 2, 1, NOW + 1),
            Err(Error::ConnectionLost)
        ));
        assert_eq!(pool.source.active.load(Relaxed), 0);
        assert_eq!(pool.quotes().len(), 0);
        assert!(pool.model_spot(&s.underlying).is_none());
        pool.source.retired.set(false);
        pool.source.reset_on = None;
        pool.source.retire_first_on = None;
        assert_eq!(pool.refresh(&wanted, 0, 2, 1, NOW + 2).unwrap().open, 2);
        assert_eq!(pool.source.opened.load(Relaxed), 4);
    }
}

#[test]
fn a_new_connection_forgets_even_inactive_quotes_and_permission_refusals() {
    let s = sample(2);
    let wanted = (1..=4)
        .map(|id| s.quotes[&id].contract.clone())
        .collect::<Vec<_>>();
    let mut pool = Pool::new(Recorded {
        denied: Some(2),
        ..Recorded::default()
    });
    pool.refresh(&wanted, 0, 2, 1, NOW).unwrap();
    pool.refresh(&wanted, 0, 0, 1, NOW + 1).unwrap();
    assert!(pool.refusal(&wanted[1]).is_some());
    assert!(!pool.quote(&wanted[0]).unwrap().active);
    pool.source.connection.fetch_add(1, Relaxed);
    pool.source.denied = None;
    pool.refresh(&wanted, 0, 0, 1, NOW + 2).unwrap();
    assert!(pool.refusal(&wanted[1]).is_none());
    assert!(pool.quote(&wanted[0]).is_none());
    pool.refresh(&wanted, 0, 2, 1, NOW + 3).unwrap();
    assert!(pool.quote(&wanted[1]).unwrap().active);
}

#[test]
fn a_competing_session_does_not_reopen_the_option_grant_every_turn() {
    let s = sample(1);
    let wanted = [s.quotes[&1].contract.clone(), s.quotes[&2].contract.clone()];
    let mut pool = Pool::new(Recorded::default());
    pool.refresh(&wanted, 0, 2, 1, NOW).unwrap();
    pool.source.competing_on = Some(2);
    let _ = pool.refresh(&wanted, 0, 2, 1, NOW + 100);
    assert!(!pool.quotes().any(|q| q.active));
    let _ = pool.refresh(&wanted, 0, 2, 1, NOW + 200);
    assert_eq!(pool.source.opened.load(Relaxed), 2);
    pool.source.competing_on = None;
    assert_eq!(
        pool.refresh(&wanted, 0, 2, 1, NOW + 120_000).unwrap().open,
        2
    );
}

#[test]
fn a_quiet_option_quote_stays_live_only_while_its_reader_keeps_up() {
    let mut s = sample(1);
    let leg = Leg {
        contract: s.quotes[&1].contract.clone(),
        quantity: 1,
    };
    let mut pool = Pool::new(Recorded::default());
    let update = |s: &mut Snapshot, pool: &mut Pool<Recorded>| {
        let wanted = std::slice::from_ref(&leg.contract);
        s.lines = pool.refresh(wanted, 0, 1, s.generation, s.now_ms).unwrap();
        s.quotes
            .insert(1, pool.quote(&leg.contract).unwrap().clone());
    };
    update(&mut s, &mut pool);
    let initial = s.seen(&leg).unwrap().price;
    pool.source.quiet = true;
    for _ in 1..=10 {
        s.now_ms += 1000;
        update(&mut s, &mut pool);
    }
    assert_eq!(s.seen(&leg).unwrap().price, initial);
    s.now_ms += 6000;
    assert_eq!(s.seen(&leg), Err(Block::Stale));
}

#[test]
fn losing_a_stream_cannot_hide_a_connection_wide_pacing_refusal() {
    let s = sample(1);
    let wanted = [s.quotes[&1].contract.clone(), s.quotes[&2].contract.clone()];
    let mut pool = Pool::new(Recorded {
        retire_first_on: Some(2),
        pace_refused_on: Some(2),
        ..Default::default()
    });
    assert!(matches!(
        pool.refresh(&wanted, 0, 2, 1, NOW),
        Err(Error::Refused { code: 100, .. })
    ));
    assert_eq!(pool.source.active.load(Relaxed), 0);
    assert_eq!(pool.quotes().len(), 0);
}

#[test]
fn a_panel_can_prepare_only_the_books_still_live_in_its_grant() {
    let mut s = sample(1);
    let mut pool = Pool::new(Recorded::default());
    s.expiries = pool.source.catalog(&s.underlying, s.today).unwrap();
    let mut selection = Selection::default();
    selection.sync(&s);
    let date = selection.expiry.clone().unwrap();
    s.chains = vec![Arc::new(pool.source.contracts(&date).unwrap())];
    let mut wanted = Demand::default();
    let publish = |pool: &mut Pool<Recorded>, s: &mut Snapshot, demand: &Demand, grant| {
        s.lines = pool
            .refresh(
                &demand.quotes,
                demand.focused,
                grant,
                s.generation,
                s.now_ms,
            )
            .unwrap();
        pool.copy_quotes(demand, s);
    };
    let range = selection.visible(&s, 2);
    selection.demand(&s, &s, range.clone(), Sides::Both, false, &mut wanted);
    assert_eq!(wanted.quotes.len(), 3);
    let leg = Leg {
        contract: wanted.quotes[0].clone(),
        quantity: 1,
    };
    publish(&mut pool, &mut s, &wanted, 1);
    let seen = s.seen(&leg).unwrap();
    assert_eq!(seen.price, Figure::received(2., NOW).unwrap());
    s.now_ms += 5_000;
    publish(&mut pool, &mut s, &wanted, 1);
    assert_eq!(s.seen(&leg), Err(Block::Feed));
    assert!(s.quote(&leg.contract).unwrap().data[Column::Ask].is_some());

    // The drawer prioritizes the two legs ahead of the rest of the table.
    selection.builder = true;
    selection.basket = Basket::preset(
        math::Strategy::Straddle,
        s.chain(&date).unwrap(),
        s.spot_price().unwrap(),
        None,
    )
    .unwrap();
    selection.demand(&s, &s, range.clone(), Sides::Both, true, &mut wanted);
    assert_eq!(wanted.focused, 2);
    publish(&mut pool, &mut s, &wanted, 2);
    let Action::ReviewCombo { legs, net } = s.review(&selection.basket).unwrap() else {
        panic!("expected one review")
    };
    assert_eq!((legs.len(), net.bid, net.ask), (2, 3.75, 4.));
    assert!(!seen.unchanged(&legs[0]));
    selection.paused = true;
    selection.demand(&s, &s, range, Sides::Both, true, &mut wanted);
    publish(&mut pool, &mut s, &wanted, 2);
    assert_eq!(pool.source.active.load(Relaxed), 0);
    assert!(s.quotes.is_empty());
    assert_eq!(s.review(&selection.basket), Err(Block::Missing));
}
