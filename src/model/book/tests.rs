use super::*;
use Side::*;

fn p(s: &str) -> Price {
    Price::parse(s).unwrap()
}

fn level(price: &str, size: f64, venue: &str) -> Level {
    Level {
        price: p(price),
        size,
        venue: venue.into(),
        at: 1,
    }
}

fn quotes() -> Quotes {
    let quote = |s| Quote {
        price: Some(Timed {
            value: p(s),
            at: 1000,
        }),
        ..Quote::default()
    };
    Quotes {
        bid: quote("5"),
        ask: quote("6"),
        mode: Mode::Live,
        volume: Some(Timed {
            value: 20.,
            at: 1000,
        }),
        ..Quotes::default()
    }
}

fn trade(price: &str) -> Trade {
    Trade {
        at: 1200,
        price: p(price),
        size: 50.,
        venue: "EX".into(),
        conditions: "I".into(),
        unreported: false,
        past_limit: false,
        source: Source::AllLast,
    }
}

#[test]
fn projection_does_not_move_wire_positions_and_size_is_replaced() {
    let mut d = Depth::default();
    for (side, index, price, size, venue) in [
        (Bid, 0, "9", 5., "Z"),
        (Ask, 0, "12", 10., "Y"),
        (Bid, 0, "10", 2., "B"),
        (Bid, 1, "10", 3., "A"),
        (Bid, 2, "10", 6., "B"),
    ] {
        d.apply(side, index, Change::Insert(level(price, size, venue)))
            .unwrap();
    }
    let mut out = vec![];
    d.project(Bid, false, &mut out);
    assert_eq!(
        out.iter()
            .map(|r| (&*r.level.venue, r.level.size, r.cumulative, r.rank))
            .collect::<Vec<_>>(),
        [("A", 3., 3., 1), ("B", 8., 11., 1), ("Z", 5., 16., 2)]
    );
    d.project(Bid, true, &mut out);
    assert_eq!(
        (out.len(), out[0].level.size, out[1].cumulative),
        (2, 11., 16.)
    );
    let old = d.clone();
    d.apply(Bid, 0, Change::Delete).unwrap();
    assert_eq!(old.total(Bid), 16.);
    assert_eq!(old.total(Ask), 10.);
    d.apply(Bid, 1, Change::Update(level("8", 1., "Q")))
        .unwrap();
    assert_eq!(d.rows(Bid)[0].venue.as_ref(), "A");
    assert_eq!(d.bid_share(), Some(9. / 19.));
    d.project(Bid, false, &mut out);
    assert_eq!(out[1].level.price, p("9"));
    assert_eq!(d.rows(Bid)[1].price, p("8"));
    d.reset();
    assert_eq!(d.bid_share(), None);
    assert!(d.rows(Ask).is_empty() && d.rows(Bid).is_empty());
}

#[test]
fn gaps_and_bad_updates_fail_closed_until_reset() {
    for (i, change) in [
        (1, Change::Update(level("5", 3., "X"))),
        (1, Change::Delete),
        (usize::MAX, Change::Insert(level("6", 2., "A"))),
        (0, Change::Update(level("0", 10., "X"))),
        (0, Change::Update(level("5", f64::NAN, "X"))),
        (0, Change::Update(level("5", -1., "X"))),
    ] {
        let mut d = Depth::default();
        let ins = Change::Insert(level("5", 3., "X"));
        d.apply(Ask, 0, ins.clone()).unwrap();
        assert_eq!(d.apply(Ask, i, change), Err(Gap));
        assert!(d.rows(Ask).is_empty());
        assert_eq!(d.apply(Ask, 0, ins.clone()), Err(Gap));
        d.reset();
        d.apply(Ask, 0, ins).unwrap();
    }
}

#[test]
fn each_zoom_row_is_on_the_route_tick_even_across_a_band_boundary() {
    let bands = [
        Band {
            low: Price::ZERO,
            tick: p("0.01"),
        },
        Band {
            low: p("3"),
            tick: p("0.05"),
        },
    ];
    let grid = Grid::new(&bands).unwrap();
    assert_eq!(grid.shift(p("2.99"), 2, 1), Some(p("3.05")));
    assert_eq!(grid.shift(p("3.05"), -2, 1), Some(p("2.99")));
    assert_eq!(grid.bucket(p("3.09"), Bid, 5), Some(p("3")));
    assert_eq!(grid.bucket(p("3.09"), Ask, 5), Some(p("3.25")));
    assert!(!grid.contains(p("3.01")));
    assert_eq!(grid.shift(p("0.01"), -1, 1), None);
    for g in [1, 2, 5, 10, 20] {
        let low = p("0.01");
        assert_eq!(grid.bucket(low, Bid, g), Some(low));
        assert_eq!(grid.bucket(low, Ask, g), Some(low));
        assert_eq!(grid.shift(low, -1, g), None);
        let next = grid.shift(low, 1, g).unwrap();
        assert_ne!(low, next);
        assert_eq!(grid.shift(next, -1, g), Some(low));
        for i in 1..550 {
            let n = Price::from_units(i * p("0.01").units());
            let a = grid.bucket(n, Ask, g).unwrap();
            let b = grid.bucket(n, Bid, g).unwrap();
            assert!(a >= n && b <= n && grid.contains(a) && grid.contains(b));
            assert!(a == b || grid.shift(b, 1, g) == Some(a));
        }
    }
    assert_eq!(grid.shift(p("0.01"), 1, 0), None);
    assert_eq!(grid.shift(Price::from_units(i128::MAX), 1, 1), None);
    assert!(Grid::new(&[bands[0], bands[0]]).is_none());
    assert!(Grid::new(&[bands[0], bands[1], bands[1]]).is_none());
    assert!(
        Grid::new(&[Band {
            low: Price::ZERO,
            tick: Price::ZERO
        }])
        .is_none()
    );
    for i in -299..5000 {
        let price = grid.shift(p("3"), i, 1).unwrap();
        assert!(grid.contains(price));
        assert_eq!(grid.shift(price, -i, 1), Some(p("3")));
    }
}

#[test]
fn tape_rolls_repeated_identical_prints_and_snapshots_stay_immutable() {
    let mut tape = Tape::default();
    let t = trade("5");
    let q = quotes();
    for _ in 0..5000 {
        tape.push(t.clone(), &q, 1200).unwrap();
    }
    let read = tape.clone();
    for i in 5001..=15555 {
        tape.push(t.clone(), &q, 1200).unwrap();
        assert_eq!(tape.len(), 5000);
        assert!(tape.get(i - 5000).is_none());
        assert_eq!(tape.get(i - 4999).unwrap().id, i - 4999);
    }
    assert_eq!(
        tape.iter().map(|r| r.id).collect::<Vec<_>>(),
        (10556..=15555).collect::<Vec<_>>()
    );
    assert_eq!(read.iter().next().unwrap().id, 1);
    assert_eq!(read.iter().next_back().unwrap().id, 5000);
    assert!(read.get(5001).is_none());
    tape.push(trade("6"), &q, 1200).unwrap();
    assert_eq!(tape.volume_between(p("5"), p("5")), 4999. * 50.);
    assert_eq!(tape.volume_between(p("5"), p("6")), 5000. * 50.);
    assert_eq!(read.volume_between(p("5"), p("5")), 5000. * 50.);
    assert_eq!(read.volume_between(p("6"), p("5")), 0.);
    tape.push(Trade { size: 51., ..t }, &q, 1200).unwrap();
    assert_eq!(tape.volume_between(p("5"), p("5")), 4999. * 50. + 1.);
}

#[test]
fn quote_and_volume_at_print_are_never_taken_from_the_future_or_replayed() {
    let mut tape = Tape::default();
    let mut q = quotes();
    for (price, mark) in [
        ("4", Mark::Below),
        ("5", Mark::Bid),
        ("5.01", Mark::Inside),
        ("6", Mark::Ask),
        ("7", Mark::Above),
    ] {
        assert_eq!(tape.push(trade(price), &q, 1200).unwrap().mark(), mark);
    }
    assert_eq!(tape.get(5).unwrap().day_volume.unwrap().value, 270.);
    q.volume = Some(Timed {
        value: 150.,
        at: 1200,
    });
    assert_eq!(
        tape.push(trade("5"), &q, 1200)
            .unwrap()
            .day_volume
            .unwrap()
            .value,
        150.
    );
    let history = Trade {
        source: Source::Historical,
        ..trade("5")
    };
    let old = tape.push(history, &q, 1200).unwrap();
    assert_eq!((old.quote, old.day_volume), (None, None));
    assert!(tape.push(trade("5"), &q, 9900).unwrap().quote.is_none());
    assert_eq!(tape.get(1).unwrap().mark(), Mark::Below);
    for mode in [Mode::Delayed, Mode::Frozen, Mode::Unknown] {
        q.mode = mode;
        assert!(q.live_pair(1200).is_none());
        assert!(
            tape.push(trade("4"), &q, 1200)
                .unwrap()
                .day_volume
                .is_none()
        );
    }
    q.mode = Mode::Live;
    assert!(q.live_pair(999).is_none());
    assert!(q.live_pair(6001).is_none());
    q.drained_at = Some(7_000);
    let old = Trade {
        at: 6_500,
        ..trade("5")
    };
    assert!(tape.push(old, &q, 7_000).unwrap().quote.is_none());
    let current = Trade {
        at: 7_100,
        ..trade("5")
    };
    let print = tape.push(current, &q, 7_100).unwrap();
    assert_eq!(print.mark(), Mark::Bid);
    assert!(print.valid());
    q.drained_at = None;
    q.ask.price = q.bid.price;
    assert!(q.live_pair(1200).is_none());
    assert!(tape.push(trade("4"), &q, 1200).unwrap().quote.is_none());
}

#[test]
fn tape_codes_and_filters_respect_listing_and_contract_multiplier() {
    let t = trade("10");
    let mut f = Filter {
        minimum: 50_000,
        notional: true,
        hide_odd: false,
    };
    let mut c = Contract {
        conid: 11,
        symbol: "XYZ".into(),
        currency: "USD".into(),
        exchange: "EX".into(),
        product: Product::Option { expiry: 20271217 },
        multiplier: p("100"),
        price_magnifier: 1,
    };
    assert!(f.matches(&t, &c));
    c.price_magnifier = 100;
    assert!(!f.matches(&t, &c));
    c.price_magnifier = 1;
    c.product = Product::Stock(TapeCode::Nyse);
    c.multiplier = p("1");
    assert!(!f.matches(&t, &c));
    c.product = Product::Stock(TapeCode::Nasdaq);
    f.minimum = 500;
    assert!(f.matches(&t, &c));
    f.hide_odd = true;
    assert!(!f.matches(&t, &c));
    c.product = Product::Stock(TapeCode::Other);
    f.minimum = 51;
    f.notional = false;
    assert!(!f.matches(&t, &c));
    f.minimum = 50;
    assert!(f.matches(&t, &c));
    assert_eq!(TapeCode::Nyse.condition('B'), Some(Condition::Average));
    assert_eq!(TapeCode::Nasdaq.condition('B'), Some(Condition::Bunched));
    assert_eq!(TapeCode::Nasdaq.condition('W'), Some(Condition::Average));
    assert_eq!(TapeCode::Other.condition('I'), None);
}

#[test]
fn qualified_products_include_fractional_multipliers_and_real_expiries() {
    let mut c = Contract {
        conid: 12,
        symbol: "MICRO".into(),
        currency: "USD".into(),
        exchange: "EX".into(),
        product: Product::Future { expiry: 202702 },
        price_magnifier: 1,
        multiplier: p("0.1"),
    };
    assert!(c.valid());
    assert_eq!(c.notional(p("100"), 50.), 500.);
    for invalid in [0, -1] {
        c.price_magnifier = invalid;
        assert!(!c.valid());
    }
    c.price_magnifier = 1;
    for product in [
        Product::Future { expiry: 202713 },
        Product::Option { expiry: 20270229 },
        Product::Stock(TapeCode::Nyse),
    ] {
        c.product = product;
        assert!(!c.valid());
    }
    c.product = Product::Option { expiry: 20280229 };
    assert!(c.valid());
    c.conid = 0;
    assert!(!c.valid());
}

#[test]
fn malformed_trades_cannot_advance_volume_or_the_cursor() {
    let mut tape = Tape::default();
    let q = quotes();
    for bad in [
        Trade {
            size: f64::INFINITY,
            ..trade("1")
        },
        trade("0"),
        Trade {
            at: 0,
            ..trade("5")
        },
        Trade {
            size: 0.,
            ..trade("5")
        },
        Trade {
            venue: "X".repeat(65).into(),
            ..trade("1")
        },
    ] {
        assert!(tape.push(bad, &q, 1200).is_none());
    }
    let mut late = q;
    late.ask.price.as_mut().unwrap().at = 2000;
    let row = tape.push(trade("6"), &late, 2000).unwrap();
    assert_eq!((row.id, row.quote), (1, None));
}
#[test]
fn volume_follows_exact_ranges_after_heavy_turnover() {
    let mut tape = Tape::default();
    let q = quotes();
    let mut t = trade("1");
    let key = |v: i128| Price::from_units(v * 10_000);
    for i in 0..23_000 {
        let modulus = match i {
            0..=8000 => 7507,
            8001..=15000 => 17,
            _ => 5437,
        };
        t.price = key(1 + (i * 2137) % modulus);
        t.size = (i % 137 + 1) as f64 * 0.125;
        tape.push(t.clone(), &q, 1200).unwrap();
        if i % 271 == 0 {
            for (a, b) in [
                (1, 8000),
                (193, 600),
                (1, 1),
                (3791, 7444),
                (1, 20),
                (9000, 10000),
                (2, 6500),
            ] {
                let range = key(a)..=key(b);
                let expected: f64 = tape
                    .iter()
                    .filter(|p| range.contains(&p.trade.price))
                    .map(|p| p.trade.size)
                    .sum();
                assert_eq!(
                    tape.volume_between(key(a), key(b)),
                    expected,
                    "{i} {a}..{b}"
                );
            }
        }
    }
}

#[test]
fn a_large_eviction_does_not_erase_small_fractional_prints() {
    let mut tape = Tape::default();
    let q = quotes();
    tape.push(
        Trade {
            size: 1e15,
            ..trade("1")
        },
        &q,
        1200,
    )
    .unwrap();
    tape.push(
        Trade {
            size: 0.001,
            ..trade("1")
        },
        &q,
        1200,
    )
    .unwrap();
    for _ in 0..PRINT_LIMIT - 1 {
        tape.push(trade("2"), &q, 1200).unwrap();
    }
    assert_eq!(tape.volume_between(p("1"), p("1")), 0.001);
    tape.push(trade("2"), &q, 1200).unwrap();
    assert_eq!(tape.volume_between(p("1"), p("1")), 0.);
}

#[test]
fn a_volume_or_quote_cannot_arrive_after_its_print() {
    let mut t = Tape::default();
    let mut q = quotes();
    q.volume.as_mut().unwrap().at = 2000;
    let r = t.push(trade("5"), &q, 2100).unwrap();
    assert!(r.day_volume.is_none());
    q.bid.price.as_mut().unwrap().at = 1201;
    let r = t
        .push(
            Trade {
                source: Source::RtVolume,
                ..trade("6")
            },
            &q,
            1300,
        )
        .unwrap();
    assert!(r.quote.is_none());
    let history = t
        .push(
            Trade {
                source: Source::Historical,
                ..trade("5")
            },
            &q,
            2100,
        )
        .unwrap();
    assert!(history.quote.is_none());
    assert!(history.day_volume.is_none());
    assert!(t.iter().all(Print::valid));
}
