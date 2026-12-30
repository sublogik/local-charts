use super::*;
use crate::trading::ibkr::contract::ContractId;
use crate::trading::ibkr::event::Occasion;
use std::time::Instant;

const DAY: i64 = 86_400_000;

fn trade(base: &str, revision: u32, time_ms: i64) -> Trade {
    Trade {
        standing: Standing::Paper,
        account: AccountId::new("DU0000001"),
        base: base.into(),
        revision,
        source: Source::Gateway,
        perm_id: 0,
        contract: Contract {
            id: ContractId {
                conid: 1,
                currency: "USD".into(),
                ..ContractId::default()
            },
            kind: AssetKind::Stock,
            symbol: "AAPL".into(),
            ..Contract::default()
        },
        side: Side::Buy,
        quantity: 100.3,
        price: 200.5,
        time_ms,
        venue: "ARCA".into(),
        commission: Some(1.0),
        commission_currency: "USD".into(),
        realized: None,
        occasion: Occasion::Trade,
        order_kind: "LMT".into(),
        origin: Origin::Ibkr,
    }
}

fn query() -> TradeQuery {
    TradeQuery {
        standing: Some(Standing::Paper),
        accounts: vec![AccountId::new("DU0000001")],
        period: Period {
            from_ms: 0,
            to_ms: i64::MAX,
        },
        ..TradeQuery::default()
    }
}

fn index(store: &Store, query: &TradeQuery) -> TradeIndex {
    store.trade_index(query, |ms| ms.div_euclid(DAY)).unwrap()
}

#[test]
fn the_same_execution_from_both_sources_is_one_row_with_the_reports_figures() {
    for report_first in [true, false] {
        let store = Store::open_in_memory().unwrap();
        let heard = Trade {
            commission: None,
            order_kind: String::new(),
            ..trade("a.b.01", 1, 5_000)
        };
        let reported = Trade {
            source: Source::Flex,
            commission: Some(1.02),
            realized: Some(55.0),
            origin: Origin::Unknown,
            time_ms: 5_999,
            ..trade("a.b.01", 1, 0)
        };
        let both = if report_first {
            [reported.clone(), heard.clone()]
        } else {
            [heard.clone(), reported.clone()]
        };
        for one in &both {
            store.record_trades(std::slice::from_ref(one)).unwrap();
        }
        let rows = store
            .trades_since(&heard.account, Standing::Paper, 0, 0)
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].commission, Some(1.02));
        assert_eq!(rows[0].realized, Some(55.0));
        assert_eq!(rows[0].origin, Origin::Ibkr);
        assert_eq!(rows[0].time_ms, 5_000);
        assert_eq!(rows[0].order_kind, "LMT");
        assert_eq!(rows[0].quantity, 100.3);
        // Hearing both again changes nothing.
        assert_eq!(store.record_trades(&[heard]).unwrap(), Written::default());
    }
}

#[test]
fn a_correction_stands_in_front_and_the_earlier_one_is_kept() {
    let store = Store::open_in_memory().unwrap();
    let corrected = Trade {
        price: 201.0,
        ..trade("a.b.01", 2, 5_000)
    };
    store
        .record_trades(&[corrected, trade("a.b.01", 1, 5_000)])
        .unwrap();
    let rows = store
        .trades_since(&AccountId::new("DU0000001"), Standing::Paper, 0, 0)
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].price, 201.0);
    assert_eq!(index(&store, &query()).totals.trades, 1);
    let kept: i64 = store
        .raw_connection()
        .query_row("SELECT COUNT(*) FROM trade_execution", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 2);
}

#[test]
fn what_was_learnt_since_leaves_out_old_news() {
    let store = Store::open_in_memory().unwrap();
    store.record_trades(&[trade("a", 1, 5_000)]).unwrap();
    let last = store.last_trade().unwrap();
    // A correction of a known trade, a trade from long ago out of a report, and a new one.
    store
        .record_trades(&[
            trade("a", 2, 5_000),
            trade("b", 1, 10),
            trade("c", 1, 6_000),
        ])
        .unwrap();
    let news = store
        .trades_since(&AccountId::new("DU0000001"), Standing::Paper, last, 4_000)
        .unwrap();
    assert_eq!(news.len(), 1);
    assert_eq!(news[0].base, "c");
}

#[test]
fn live_and_paper_are_never_read_together_and_a_changed_answer_moves_the_rows() {
    let store = Store::open_in_memory().unwrap();
    let account = AccountId::new("DU0000001");
    store
        .set_account_standing(&account, Standing::Paper)
        .unwrap();
    store.record_trades(&[trade("a.b.01", 1, 5_000)]).unwrap();
    let live = TradeQuery {
        standing: Some(Standing::Live),
        ..query()
    };
    assert_eq!(index(&store, &live).totals.trades, 0);
    // The same number under the other answer is another trade.
    let other = Trade {
        standing: Standing::Live,
        account: AccountId::new("U0000002"),
        ..trade("a.b.01", 1, 5_000)
    };
    assert_eq!(store.record_trades(&[other]).unwrap().new, 1);
    let neither = TradeQuery {
        standing: None,
        ..query()
    };
    assert_eq!(index(&store, &neither).totals.trades, 0);
    let standings = store
        .set_account_standing(&account, Standing::Live)
        .unwrap();
    assert_eq!(standings.of(&account), Some(Standing::Live));
    assert_eq!(store.account_standings().unwrap(), standings);
    assert_eq!(index(&store, &live).totals.trades, 1);
    assert_eq!(index(&store, &query()).totals.trades, 0);
}

#[test]
fn a_combo_is_one_trade_with_its_legs_costs() {
    let store = Store::open_in_memory().unwrap();
    let mut whole = Trade {
        perm_id: 9,
        commission: None,
        ..trade("a.b.01", 1, 5_000)
    };
    whole.contract.kind = AssetKind::Combo;
    let leg = |n: u32, symbol: &str| {
        let mut leg = Trade {
            perm_id: 9,
            realized: Some(2.0),
            ..trade(&format!("a.b.0{n}"), 1, 5_000)
        };
        leg.contract.symbol = symbol.into();
        leg
    };
    // The same with no line for the whole, as a report has it.
    let mut reported = leg(4, "MSFT");
    reported.perm_id = 10;
    let mut other = leg(5, "NVDA");
    other.perm_id = 10;
    store
        .record_trades(&[whole, leg(2, "AAPL"), leg(3, "SPY"), reported, other])
        .unwrap();
    let index = index(&store, &query());
    assert_eq!(index.totals.trades, 2);
    assert_eq!(index.totals.pending, 0, "the whole never gets a cost");
    assert_eq!(index.totals.commission["USD"], 4.0);
    assert_eq!(index.totals.realized["USD"], 8.0);
    let shapes: Vec<(usize, usize)> = index.days[0]
        .lines
        .iter()
        .map(|line| match line {
            TradeLine::Combo { whole, legs } => (whole.len(), legs.len()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(shapes, [(0, 2), (1, 2)]);
}

#[test]
fn a_search_takes_its_signs_for_letters_and_days_come_newest_first() {
    let store = Store::open_in_memory().unwrap();
    store
        .record_trades(&[
            trade("a", 1, 5_000),
            trade("b", 1, DAY + 1),
            trade("c", 1, DAY + 2),
        ])
        .unwrap();
    let days: Vec<(i64, usize)> = index(&store, &query())
        .days
        .iter()
        .map(|day| (day.day.unwrap(), day.lines.len()))
        .collect();
    assert_eq!(days, [(1, 2), (0, 1)]);
    let sorted = index(
        &store,
        &TradeQuery {
            sort: Some((TradeSort::Time, true)),
            ..query()
        },
    );
    assert_eq!(sorted.days.len(), 1);
    assert_eq!(
        sorted.days[0].lines,
        [TradeLine::One(1), TradeLine::One(2), TradeLine::One(3)]
    );
    let find = |search: &str| {
        index(
            &store,
            &TradeQuery {
                search: search.into(),
                ..query()
            },
        )
        .totals
        .trades
    };
    assert_eq!((find("aap"), find("%"), find("_")), (3, 0, 0));
    let summed = index(
        &store,
        &TradeQuery {
            summed: true,
            ..query()
        },
    );
    assert_eq!(summed.days[0].lines.len(), 1);
}

#[test]
fn covered_days_join_up() {
    let store = Store::open_in_memory().unwrap();
    let account = AccountId::new("DU0000001");
    let standings = store
        .set_account_standing(&account, Standing::Paper)
        .unwrap();
    let part = |from_ms, to_ms| Covered {
        account: account.clone(),
        from_ms,
        to_ms,
    };
    store
        .record_covered(&[part(0, 10), part(20, 30), part(10, 20)], &standings)
        .unwrap();
    let is = |from, to| {
        store
            .is_covered(&account, Standing::Paper, from, to)
            .unwrap()
    };
    assert!(is(5, 30) && !is(5, 31) && !is(-1, 5));
    assert!(!store.is_covered(&account, Standing::Live, 5, 6).unwrap());
}

/// Ten years of busy trading. The numbers are for the page to stay under a frame's time on a
/// worker; run with `--ignored --nocapture` to see them.
#[test]
#[ignore = "a measurement"]
fn fifty_thousand_trades() {
    let store = Store::open_in_memory().unwrap();
    let trades: Vec<Trade> = (0..50_000)
        .map(|n| trade(&format!("a.{n}"), 1, n * 3_600_000))
        .collect();
    let at = Instant::now();
    store.record_trades(&trades).unwrap();
    println!("written in {:?}", at.elapsed());
    let at = Instant::now();
    let index = index(&store, &query());
    println!("indexed in {:?}", at.elapsed());
    let ids: Vec<i64> = (1..=60).collect();
    let at = Instant::now();
    assert_eq!(store.trades_by_id(&ids).unwrap().len(), 60);
    println!("60 rows read in {:?}", at.elapsed());
    assert_eq!(index.totals.trades, 50_000);
}
