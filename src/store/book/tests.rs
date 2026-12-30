use super::*;
use crate::model::book::{Mode, Product, Quotes, Tape, TapeCode};

#[test]
fn history_pages_keep_identical_prints_separate_across_reopen_and_reject_collisions() {
    let mut h = History::memory().unwrap();
    let c = Contract {
        conid: 7,
        exchange: "SMART".into(),
        currency: "USD".into(),
        symbol: "XYZ".into(),
        product: Product::Stock(TapeCode::Nyse),
        price_magnifier: 1,
        multiplier: Price::parse("1").unwrap(),
    };
    let mut q = Quotes {
        mode: Mode::Live,
        volume: Some(Timed { value: 35., at: 50 }),
        ..Default::default()
    };
    q.bid.price = Some(Timed {
        value: Price::parse("10").unwrap(),
        at: 50,
    });
    q.ask.price = Some(Timed {
        value: Price::parse("11").unwrap(),
        at: 50,
    });
    let trade = Trade {
        at: 100,
        price: Price::parse("10.000000000001").unwrap(),
        size: 2.5,
        venue: "EX".into(),
        conditions: "IF".into(),
        source: Source::AllLast,
        past_limit: true,
        unreported: false,
    };
    let mut tape = Tape::default();
    for _ in 0..300 {
        tape.push(trade.clone(), &q, 100).unwrap();
    }
    h.append(&c, tape.iter()).unwrap();
    let mut h = History::with(h.0).unwrap();
    let mut other = c.clone();
    other.exchange = "EX".into();
    assert_eq!(h.newest(&other).unwrap(), 0);
    assert!(h.older(&other, 1).unwrap().is_empty());
    assert!(h.older(&other, 301).is_err());
    assert!(h.older(&c, 0).is_err());
    let a = h.older(&c, 301).unwrap();
    let b = h.older(&c, a.last().unwrap().id).unwrap();
    assert_eq!(a.len(), PAGE);
    assert!(a.iter().chain(&b).eq(tape.iter().rev()));
    let mut next = Tape::resume_after(h.newest(&c).unwrap());
    next.push(trade, &q, 100).unwrap();
    assert_eq!(next.get(301), next.iter().next());
    assert!(h.append(&c, next.iter().chain(tape.iter())).is_err());
    assert_eq!(h.newest(&c).unwrap(), 300);
    h.0.execute("UPDATE prints SET price='?' WHERE id=200", [])
        .unwrap();
    assert!(h.older(&c, 301).is_err());
}

#[test]
fn a_newer_archive_is_refused_before_writes() {
    let db = Connection::open_in_memory().unwrap();
    db.pragma_update(None, "user_version", VERSION + 1).unwrap();
    assert!(History::with(db).is_err());
}
#[test]
fn corrupt_time_flags_or_missing_rows_cannot_be_displayed_or_reused() {
    let c = Contract {
        conid: 7,
        exchange: "SMART".into(),
        currency: "USD".into(),
        symbol: "XYZ".into(),
        product: Product::Stock(TapeCode::Nyse),
        price_magnifier: 1,
        multiplier: Price::parse("1").unwrap(),
    };
    let mut t = Tape::default();
    let trade = Trade {
        at: 10_000,
        price: Price::parse("10").unwrap(),
        size: 7.,
        venue: "EX".into(),
        conditions: "".into(),
        source: Source::AllLast,
        past_limit: false,
        unreported: false,
    };
    for _ in 0..3 {
        t.push(trade.clone(), &Quotes::default(), 10000).unwrap();
    }
    for query in [
        "UPDATE prints SET unreported=7 WHERE id=2",
        "UPDATE prints SET past_limit=-1 WHERE id=2",
        "UPDATE prints SET direction=3 WHERE id=2",
        "UPDATE prints SET estimated=1 WHERE id=2",
        "UPDATE prints SET source=99 WHERE id=2",
        "UPDATE prints SET volume=12,volume_at=0 WHERE id=2",
        "UPDATE prints SET bid='1' WHERE id=2",
        "UPDATE prints SET bid='1',ask='2',bid_at=11000,ask_at=11000 WHERE id=2",
        "UPDATE prints SET bid='1',ask='2',bid_at=1000,ask_at=1000 WHERE id=2",
        "UPDATE prints SET bid='2',ask='1',bid_at=10000,ask_at=10000 WHERE id=2",
        "DELETE FROM prints WHERE id=2",
        "DELETE FROM prints WHERE id=1",
    ] {
        let mut db = History::memory().unwrap();
        db.append(&c, t.iter()).unwrap();
        db.0.execute(query, []).unwrap();
        assert!(db.older(&c, 4).is_err(), "{query}");
    }
    let mut db = History::memory().unwrap();
    assert!(db.append(&c, t.iter().skip(1)).is_err());
    for n in 0..4 {
        let mut row = t.get(1).unwrap().clone();
        match n {
            0 => {
                row.day_volume = Some(Timed {
                    value: f64::NAN,
                    at: 1,
                })
            }
            1 => row.estimated = true,
            2 => {
                row.quote = Some(Pair {
                    bid: Timed {
                        value: trade.price,
                        at: 1,
                    },
                    ask: Timed {
                        value: trade.price,
                        at: 1,
                    },
                })
            }
            _ => {
                row.trade.source = Source::Historical;
                row.day_volume = Some(Timed {
                    value: 1.,
                    at: 10000,
                });
            }
        }
        assert!(db.append(&c, std::iter::once(&row)).is_err());
        assert!(Tape::restore(vec![row]).is_none());
    }
    assert_eq!(db.newest(&c).unwrap(), 0);
}
