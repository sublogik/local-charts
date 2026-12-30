use super::*;
use Right::{Call, Put};
use math::Strategy;

pub const NOW: i64 = 1_798_640_000_000;
const DAY: i64 = NOW / 86_400_000;

pub fn sample(count: usize) -> Snapshot {
    let underlying = Arc::new(Underlying {
        id: 42,
        symbol: "TEST".into(),
        currency: "USD".into(),
        asset: Asset::Stock,
    });
    let series = Arc::new(Series {
        underlying: underlying.clone(),
        exchange: "SMART".into(),
        class: "TEST".into(),
        multiplier: 100.,
    });
    let mut s = Snapshot::loading(underlying, DAY, NOW, 1);
    s.state = State::Ready;
    s.confirmed_ms = Some(NOW - 300);
    s.catalog_ms = Some(NOW - 6000);
    s.spot = Figure::received(100.15, NOW - 100);
    s.change_pct = Figure::received(1.02, NOW - 100);
    s.spot_feed = Feed::Live;
    s.expiries = [18, 25, 53, 81]
        .map(|t| Expiry {
            series: series.clone(),
            day: DAY + t,
        })
        .to_vec()
        .into();
    for (date, expiry) in s.expiries.iter().enumerate() {
        let mut rows = Vec::new();
        for i in 0..count {
            let strike = 100. + (i as f64 - (count / 2) as f64) * 1.;
            let mut side = |right| {
                let id = (1 + date * 100_000 + 2 * i + usize::from(right == Put)) as i32;
                let contract = Arc::new(Contract {
                    id,
                    right,
                    expiry: expiry.clone(),
                    strike,
                    local_symbol: format!("TEST{id}").into(),
                    listing: "CBOE".into(),
                    magnifier: 1.,
                });
                let mut q = Quote::new(contract.clone(), 1);
                q.feed = Feed::Live;
                let model = math::Model {
                    right,
                    spot: 100.15,
                    strike,
                    years: (expiry.day - DAY) as f64 / 365.,
                    rate: 0.04,
                    yield_rate: 0.,
                };
                let iv = 0.29 + 0.01 * date as f64 + (strike - 100.).abs() * 0.003;
                let g = model.greeks(iv).unwrap();
                // Recorded books are tick prices, unlike the continuous model value.
                let mid = (g.price.max(0.1) * 100.).round() / 100.;
                use Column::*;
                for (col, value) in [
                    (Bid, mid - 0.05),
                    (Ask, mid + 0.05),
                    (Last, mid + 0.01),
                    (Close, mid * 0.98),
                    (Iv, iv),
                    (Delta, g.delta),
                    (Theta, g.theta),
                    (Gamma, g.gamma),
                    (Vega, g.vega),
                    (Volume, 130. + i as f64 * 23.),
                    (OpenInterest, 3000. + i as f64 * 111.),
                ] {
                    q.data[col] = Figure::received(value, NOW - 200);
                }
                s.quotes.insert(id, q);
                s.permission.insert(id, Listing::Cleared);
                Some(contract)
            };
            rows.push(Row {
                strike,
                call: side(Call),
                put: side(Put),
            });
        }
        s.chains.push(Arc::new(Chain {
            expiry: expiry.clone(),
            at_ms: NOW - 5000,
            rows,
        }));
    }
    s.lines = Lines {
        open: 20,
        granted: 40,
        rotating_since_ms: None,
    };
    s
}

#[test]
fn catalog_keeps_the_listed_series_and_day_even_when_the_input_is_shuffled() {
    let mut s = sample(3);
    let day = s.today;
    let mut all = Vec::new();
    let mut series = Vec::new();
    let front = &s.expiries[0].series;
    for exchange in ["SMART", "CBOE", "AMEX", "BOX"] {
        for class in ["TEST", "TEST2"] {
            for multiplier in [10., 100.] {
                let v = Arc::new(Series {
                    exchange: exchange.into(),
                    class: class.into(),
                    multiplier,
                    underlying: front.underlying.clone(),
                });
                for delta in [-1, 0, 8, 20, 8, 365] {
                    all.push(Expiry {
                        series: v.clone(),
                        day: day + delta,
                    });
                }
                series.push(v);
            }
        }
    }
    let mut other = all[1].clone();
    Arc::make_mut(&mut Arc::make_mut(&mut other.series).underlying).id += 1;
    all.push(other.clone());
    let mut invalid = all[1].clone();
    Arc::make_mut(&mut invalid.series).multiplier = 0.;
    all.push(invalid.clone());
    let mut infinite = invalid.clone();
    Arc::make_mut(&mut infinite.series).multiplier = f64::INFINITY;
    all.push(infinite.clone());
    all.reverse();
    s.expiries = all.into();
    assert_eq!(s.available().count(), 16 * 4);
    assert_eq!(
        s.available().next().unwrap().series.exchange.as_ref(),
        "SMART"
    );
    for entry in &series {
        let expected = s
            .available()
            .filter(|e| e.series == *entry)
            .collect::<Vec<_>>();
        let actual = s.dates(entry);
        assert!(actual.iter().eq(expected));
        assert_eq!(
            actual.iter().map(|e| e.day - day).collect::<Vec<_>>(),
            [0, 8, 20, 365]
        );
        assert!(actual.iter().all(|e| s.has_expiry(e)));
        for delta in [-1, 1, 9, 364, 366] {
            assert!(!s.has_expiry(&Expiry {
                series: entry.clone(),
                day: day + delta
            }));
        }
    }
    for bad in [&other, &invalid, &infinite] {
        assert!(!s.has_expiry(bad));
        assert!(s.dates(&bad.series).is_empty());
    }
    let selected = s.dates(series.last().unwrap())[0].clone();
    let mut selection = Selection {
        expiry: Some(selected.clone()),
        ..Selection::default()
    };
    s.today += 1;
    selection.sync(&s);
    assert_eq!(selection.expiry.as_ref(), s.dates(&selected.series).first());
    assert_eq!(selection.expiry.unwrap().day, day + 8);
}

#[test]
fn nearest_visible_contracts_first_only_once_and_only_when_seen() {
    let mut s = sample(13);
    let mut sel = Selection::default();
    sel.sync(&s);
    let mut wants = Demand::default();
    let visible = sel.visible(&s, 4);
    assert_eq!(visible, 4..8);
    sel.demand(&s, &s, visible.clone(), Sides::Calls, true, &mut wants);
    assert_eq!(
        wants.quotes.iter().map(|c| c.id).collect::<Vec<_>>(),
        [13, 15, 11, 9]
    );
    sel.basket.adjust(&wants.quotes[2], 1);
    sel.builder = true;
    sel.demand(&s, &s, visible.clone(), Sides::Both, true, &mut wants);
    assert_eq!(wants.quotes.len(), 8);
    assert_eq!(wants.quotes[0].id, 11);
    assert_eq!(wants.focused, 1);
    sel.first = Some(99);
    assert_eq!(sel.visible(&s, 3), 10..13);
    sel.demand(&s, &s, 10..13, Sides::Puts, true, &mut wants);
    assert_eq!(
        wants.quotes.iter().map(|c| c.id).collect::<Vec<_>>(),
        [11, 22, 24, 26]
    );
    sel.builder = false;
    sel.demand(&s, &s, 10..13, Sides::Puts, true, &mut wants);
    assert_eq!(wants.quotes.len(), 3);
    sel.paused = true;
    sel.demand(&s, &s, visible.clone(), Sides::Both, true, &mut wants);
    assert_eq!(wants, Demand::default());
    sel.paused = false;
    s.state = State::Lost("offline".into());
    sel.demand(&s, &s, visible.clone(), Sides::Both, true, &mut wants);
    assert_eq!(wants, Demand::default());
    s.state = State::Asleep;
    sel.demand(&s, &s, visible.clone(), Sides::Both, true, &mut wants);
    assert_eq!(wants, Demand::default());
    s.state = State::ReadOnly("permission".into());
    sel.demand(&s, &s, visible, Sides::Both, true, &mut wants);
    assert_eq!(wants.quotes.len(), 8);
}

#[test]
fn incoming_listings_limit_requests_even_when_waking_from_a_slice() {
    let mut s = sample(13);
    let mut sel = Selection {
        builder: true,
        ..Selection::default()
    };
    sel.sync(&s);
    let leg = s.quotes[&100001].contract.clone();
    sel.basket.adjust(&leg, -1);
    let frame = Kept::capture(&sel, &s, 3..8, Sides::Calls).frame;
    let mut demand = Demand::default();
    let mut loading = Snapshot::loading(s.underlying.clone(), s.today, NOW, s.generation);
    sel.demand(&loading, &frame, 0..4, Sides::Calls, true, &mut demand);
    assert_eq!(demand.focused, 1);
    assert_eq!(demand.quotes[0], leg);
    sel.demand(&loading, &frame, 0..4, Sides::Calls, false, &mut demand);
    assert_eq!(demand.focused, 0);
    loading.masked = true;
    sel.demand(&loading, &frame, 0..4, Sides::Calls, true, &mut demand);
    assert_eq!(demand.focused, 0);
    loading.masked = false;
    loading.today = s.expiries[0].day + 1;
    sel.demand(&loading, &frame, 0..4, Sides::Calls, true, &mut demand);
    assert!(demand.expiry.is_none() && demand.quotes.is_empty());
    s.chains[1] = Arc::new(Chain {
        expiry: leg.expiry.clone(),
        at_ms: NOW,
        rows: vec![],
    });
    sel.demand(&s, &s, 0..4, Sides::Calls, true, &mut demand);
    assert_eq!(demand.focused, 0);
    s.chains.remove(1);
    s.expiries = vec![s.expiries[0].clone()].into();
    sel.demand(&s, &frame, 0..4, Sides::Calls, true, &mut demand);
    assert_eq!(demand.focused, 0);
    s.masked = true;
    s.positions.insert(7, Position::default());
    let masked = Kept::capture(&sel, &s, 3..8, Sides::Calls);
    assert!(masked.frame.positions.is_empty());
    assert!(!masked.frame.quotes.contains_key(&leg.id));
}

#[test]
fn expiry_roll_symbol_change_and_sleep_do_not_retain_the_wrong_contracts() {
    let mut s = sample(101);
    let mut sel = Selection::default();
    sel.sync(&s);
    sel.basket.adjust(&s.quotes[&1].contract, 1);
    s.today += 19;
    sel.sync(&s);
    assert_eq!(sel.expiry, Some(s.expiries[1].clone()));
    assert_eq!(s.seen(&sel.basket.legs()[0]), Err(Block::Expired));
    let kept = Kept::capture(&sel, &s, 20..24, Sides::Calls);
    assert_eq!(kept.frame.chains[0].rows.len(), 4);
    assert_eq!(kept.frame.quotes.len(), 4);
    assert!(!kept.frame.quotes.contains_key(&1));
    assert_eq!(kept.selection.basket, sel.basket);
    assert!(kept.frame.quotes.values().all(|q| !q.active));
    assert_eq!(kept.frame.state, State::Asleep);
    assert!(kept.frame.permission.is_empty());
    assert!(kept.frame.chains[0].rows[0].put.is_none());
    Arc::make_mut(&mut s.underlying).id += 1;
    sel.sync(&s);
    assert!(sel.expiry.is_none() && sel.basket.legs().is_empty());
}

#[test]
fn drafts_require_exact_current_confirmed_live_quotes_on_cleared_listings() {
    let mut s = sample(1);
    let leg = Leg {
        contract: s.quotes[&1].contract.clone(),
        quantity: 1,
    };
    let buy = s.seen(&leg).unwrap();
    let sell = s
        .seen(&Leg {
            quantity: -1,
            ..leg.clone()
        })
        .unwrap();
    assert!(buy.price.value > sell.price.value);
    for state in [
        State::Loading,
        State::Asleep,
        State::Lost("offline".into()),
        State::ReadOnly("view only".into()),
    ] {
        s.state = state;
        assert_eq!(s.seen(&leg), Err(Block::Inactive));
    }
    s.state = State::Ready;
    s.masked = true;
    assert_eq!(s.seen(&leg), Err(Block::Inactive));
    s.masked = false;
    s.permission.remove(&1);
    assert_eq!(s.seen(&leg), Err(Block::UnknownListing));
    s.permission.insert(1, Listing::Canadian);
    assert_eq!(s.seen(&leg), Err(Block::Canadian));
    s.permission.insert(1, Listing::Cleared);
    let original = s.quotes[&1].clone();
    let mut resumed = s.clone();
    resumed.now_ms += 6_000;
    resumed
        .quotes
        .get_mut(&1)
        .unwrap()
        .drained(NOW, NOW + 6_000);
    assert_eq!(resumed.seen(&leg), Err(Block::Stale));
    resumed.now_ms += 1;
    resumed
        .quotes
        .get_mut(&1)
        .unwrap()
        .drained(NOW + 6_000, NOW + 6_001);
    assert!(buy.unchanged(&resumed.seen(&leg).unwrap()));
    let lines = s.lines;
    for (open, granted) in [(0, 0), (0, 1), (1, 0), (2, 1)] {
        s.lines = Lines {
            open,
            granted,
            rotating_since_ms: None,
        };
        assert_eq!(s.seen(&leg), Err(Block::Feed));
    }
    s.lines = lines;
    for feed in [
        Feed::Unknown,
        Feed::Delayed,
        Feed::Frozen,
        Feed::DelayedFrozen,
    ] {
        s.quotes.get_mut(&1).unwrap().feed = feed;
        assert_eq!(s.seen(&leg), Err(Block::Feed));
    }
    for change in [
        (Column::Bid, Figure::received(12., NOW)),
        (Column::Ask, None),
        (Column::Bid, Figure::received(0., NOW)),
        (Column::Ask, Figure::received(3., NOW + 1)),
        (Column::Bid, Figure::received(1., NOW - 5001)),
    ] {
        let mut q = original.clone();
        q.data[change.0] = change.1;
        s.quotes.insert(1, q);
        assert!(s.seen(&leg).is_err());
    }
    s.quotes.insert(
        1,
        Quote {
            active: false,
            ..original.clone()
        },
    );
    assert_eq!(s.seen(&leg), Err(Block::Feed));
    s.quotes.insert(1, original.clone());
    let mut other = leg.clone();
    Arc::make_mut(&mut Arc::make_mut(&mut other.contract).expiry.series).exchange = "CBOE".into();
    assert_eq!(s.seen(&other), Err(Block::Expired));
    assert_eq!(
        s.seen(&Leg {
            quantity: 0,
            ..leg.clone()
        }),
        Err(Block::Incomplete)
    );
    let mut changed = s.clone();
    changed.chains[0] = Arc::new(Chain {
        expiry: s.expiries[0].clone(),
        at_ms: NOW,
        rows: vec![],
    });
    assert_eq!(changed.seen(&leg), Err(Block::Expired));
    assert!(s.quote(&other.contract).is_none());
    for column in [Column::Bid, Column::Ask] {
        changed = s.clone();
        changed.quotes.get_mut(&1).unwrap().data[column]
            .as_mut()
            .unwrap()
            .estimated = true;
        assert_eq!(changed.seen(&leg), Err(Block::Missing));
    }
    s.generation += 1;
    assert_eq!(s.seen(&leg), Err(Block::Missing));
}

#[test]
fn fallback_is_marked_never_overwrites_ibkr_and_uses_oldest_input_time() {
    use Column::*;
    let mut s = sample(7);
    let expiry = &s.expiries[0];
    let atm = s.atm_iv(expiry).unwrap();
    assert_eq!(atm.value, 0.29);
    assert!(atm.estimated);
    let q = s.quotes.get_mut(&7).unwrap();
    q.data[Bid] = Figure::received(2., NOW - 1200);
    q.data[Ask] = Figure::received(3., NOW - 200);
    q.data[Iv] = None;
    q.data[Delta] = None;
    let data = q.figures(s.spot);
    assert_eq!(data[BreakEven], Figure::received(102.5, NOW - 1200));
    assert_eq!(
        data[Time],
        Figure::received((NOW - 1200) as f64, NOW - 1200)
    );
    assert!((data[TimeValue].unwrap().value - 2.35).abs() < 1e-8);
    assert!(data[Delta].unwrap().estimated);
    assert!(data[Iv].unwrap().estimated);
    assert_eq!(data[Theta], q.data[Theta]);
    assert_eq!(data[Iv].unwrap().at_ms, NOW - 1200);
    q.data[Ask] = Figure::received(1., NOW - 1800);
    let crossed = q.figures(s.spot);
    assert_eq!(crossed[Time].unwrap().at_ms, NOW - 1800);
    assert!(crossed[BreakEven].is_none());
    q.data[Ask] = None;
    assert_eq!(q.figures(s.spot)[Delta], None);
    assert_eq!(q.figures(s.spot)[TimeValue], None);
    s.quotes.remove(&8);
    assert_eq!(s.atm_iv(expiry), None);
}

#[test]
fn index_expiry_iv_does_not_need_a_stock_symbol_or_an_extra_line() {
    let mut s = sample(3);
    let mut q = s.quotes.remove(&3).unwrap();
    let c = Arc::make_mut(&mut q.contract);
    let series = Arc::make_mut(&mut c.expiry.series);
    Arc::make_mut(&mut series.underlying).asset = Asset::Index;
    q.data[Column::Iv] = None;
    let iv = q.figures(s.spot)[Column::Iv].unwrap();
    assert!(iv.estimated && iv.value > 0.);
    assert_eq!(iv.at_ms, NOW - 200);
}

#[test]
fn strategy_presets_use_real_contracts_and_reject_partial_or_stale_reviews() {
    let mut s = sample(7);
    let build =
        |kind| Basket::preset(kind, &s.chains[0], s.spot.unwrap(), Some(&s.chains[1])).unwrap();
    for strategy in Strategy::ALL {
        let basket = build(strategy);
        if strategy == Strategy::Custom {
            assert!(basket.legs().is_empty());
            continue;
        }
        assert!(basket.payoff_legs(&s).is_some());
        assert!(s.review(&basket).is_ok());
    }
    let calendar = build(Strategy::Calendar);
    assert!(calendar.legs()[1].contract.expiry.day > calendar.legs()[0].contract.expiry.day);
    assert!(Basket::preset(Strategy::Calendar, &s.chains[0], s.spot.unwrap(), None).is_none());
    let basket = build(Strategy::Straddle);
    let sum = basket.greek(&s, Column::Delta).unwrap().value;
    assert!((sum - (2. * s.quotes[&7].data[Column::Delta].unwrap().value - 1.)).abs() < 1e-6);
    s.now_ms += 6000;
    assert_eq!(s.review(&basket), Err(Block::Stale));
    s.quotes.remove(&8);
    assert_eq!(basket.price(&s), None);
    assert_eq!(basket.greek(&s, Column::Delta), None);
    assert!(s.review(&basket).is_err());
}

#[test]
fn one_signed_ratio_per_contract_and_no_mixed_classes() {
    let s = sample(7);
    let c = &s.quotes[&1].contract;
    let mut basket = Basket::default();
    assert!(!basket.adjust(c, 0));
    assert!(basket.adjust(c, 1));
    assert_eq!(s.review(&basket), Err(Block::Incomplete));
    assert!(!basket.adjust(c, 999));
    assert!(basket.adjust(c, -1));
    assert!(basket.legs().is_empty());
    assert!(basket.adjust(c, -2));
    assert!(basket.adjust(c, 1));
    assert_eq!(basket.legs()[0].quantity, -1);
    let mut other = s.quotes[&2].contract.clone();
    Arc::make_mut(&mut Arc::make_mut(&mut other).expiry.series).class = "TESTW".into();
    assert!(!basket.adjust(&other, 1));
    for id in 2..=8 {
        assert!(basket.adjust(&s.quotes[&id].contract, 1));
    }
    assert!(!basket.adjust(&s.quotes[&9].contract, 1));
    assert!(!basket.adjust(c, i32::MIN));
}

#[test]
fn even_all_strikes_and_extra_legs_leave_a_bounded_sleeping_view() {
    let mut s = sample(181);
    let mut sel = Selection {
        strikes: None,
        builder: true,
        ..Selection::default()
    };
    sel.sync(&s);
    for c in s.quotes.values() {
        s.positions.insert(
            c.contract.id,
            Position {
                quantity: 1.,
                ..Position::default()
            },
        );
    }
    for id in 1..=MAX_LEGS as i32 {
        assert!(sel.basket.adjust(&s.quotes[&id].contract, 1));
    }
    let range = sel.visible(&s, usize::MAX);
    assert_eq!(range.len(), MAX_ROWS);
    let oversized = Kept::capture(&sel, &s, 0..s.chains[0].rows.len(), Sides::Both);
    assert_eq!(oversized.frame.chains[0].rows.len(), MAX_ROWS);
    drop(oversized);
    let kept = Kept::capture(&sel, &s, range, Sides::Both);
    let f = &kept.frame;
    assert_eq!(f.chains.len(), 1);
    assert_eq!(f.expiries.len(), 1);
    assert_eq!(f.chains[0].rows.len(), MAX_ROWS);
    assert_eq!(f.quotes.len(), 2 * MAX_ROWS + MAX_LEGS);
    assert_eq!(f.positions.len(), f.quotes.len());
    assert!(f.permission.is_empty());
    // Count both hash tables including empty buckets and control bytes. Each
    // contract can have two 96-byte names with Arc headers. Leave another
    // 32 KiB for the small vectors, series, alignment and allocator metadata.
    let map_bytes = |cap: usize, size: usize| cap.next_power_of_two() * (size + 1);
    let bytes = size_of::<Kept>()
        + map_bytes(f.quotes.capacity(), size_of::<(i32, Quote)>())
        + map_bytes(f.positions.capacity(), size_of::<(i32, Position)>())
        + f.chains[0].rows.capacity() * size_of::<Row>()
        + f.quotes.len() * (size_of::<Contract>() + 2 * 96 + 6 * size_of::<usize>())
        + 32 * 1024;
    assert!(bytes <= 256_000, "retained up to {bytes} bytes");
    let weak = Arc::downgrade(&s.chains[0]);
    let offscreen = Arc::downgrade(&s.quotes[&20].contract);
    drop(s);
    assert!(weak.upgrade().is_none());
    assert!(offscreen.upgrade().is_none());
    assert_eq!(f.quotes.len(), 2 * MAX_ROWS + MAX_LEGS);
}

#[test]
fn cropping_a_chain_cannot_turn_a_wing_into_the_expiry_iv() {
    for missing in [false, true] {
        let mut s = sample(31);
        let mut sel = Selection::default();
        sel.sync(&s);
        if missing {
            s.quotes.remove(&31);
            s.quotes.remove(&32);
        }
        let date = &s.expiries[0];
        let original = s.atm_iv(date);
        assert_eq!(original.is_none(), missing);
        let kept = Kept::capture(&sel, &s, 22..26, Sides::Calls);
        assert_eq!(kept.frame.atm_iv(date), original);
        assert_eq!(kept.frame.atm_iv(&s.expiries[1]), None);
        assert_eq!(kept.frame.quotes.len(), 4);
    }
}

#[test]
fn invalid_spot_or_dates_cannot_steer_selection_or_create_estimates() {
    let mut s = sample(7);
    let mut sel = Selection::default();
    sel.sync(&s);
    for bad in [-1., 0., f64::MAX, f64::INFINITY, f64::NAN, 100.] {
        let at = if bad == 100. { NOW + 1 } else { NOW };
        s.spot = Some(Figure {
            value: bad,
            at_ms: at,
            estimated: false,
        });
        assert!(s.spot_price().is_none());
        assert!(s.atm_iv(&s.expiries[0]).is_none());
        assert_eq!(sel.visible(&s, 3), 2..5);
        if bad != 100. {
            assert!(
                Basket::preset(Strategy::Straddle, &s.chains[0], s.spot.unwrap(), None).is_none()
            );
        }
    }
    let leg = Leg {
        contract: s.quotes[&7].contract.clone(),
        quantity: 1,
    };
    s.needs_opra = true;
    assert_eq!(s.seen(&leg), Err(Block::Feed));
    let original = s.expiries.clone();
    for day in [i64::MAX, -1] {
        let mut dates = original.to_vec();
        dates[0].day = day;
        s.expiries = dates.into();
        s.today = i64::MIN;
        assert_eq!(s.available().count(), 3);
    }
}
