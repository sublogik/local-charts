use super::*;
use crate::trading::ibkr::book::Book;
use crate::trading::ibkr::event::{Results, StatusNews, TRADING_CLIENT};
use crate::trading::ibkr::snapshot::{Position, ResultsIn};
use crate::trading::ibkr::trade::Origin;

fn status(perm_id: i64, status: Status, filled: f64) -> Event {
    Event::Status(StatusNews {
        perm_id,
        status,
        filled,
        ..StatusNews::default()
    })
}

#[test]
fn an_older_answer_does_not_undo_a_newer_event() {
    let mut book = Book::default();
    book.hear(Event::Order(Box::new(order(7, Status::Working))), 1);
    let asked = book.mark();
    book.hear(status(7, Status::Cancelled, 0.0), 2);
    book.open_listed(vec![order(7, Status::Working)], asked, 3);
    book.completed_listed(Vec::new(), asked, 3);
    let orders = book.orders();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].news.status, Status::Cancelled);
    assert!(!orders[0].in_doubt);

    // The same for an order that goes on: the limit moved after the list was asked for.
    book.hear(Event::Order(Box::new(order(8, Status::Working))), 4);
    let asked = book.mark();
    let mut moved = order(8, Status::Working);
    moved.limit = Some(9.5);
    book.hear(Event::Order(Box::new(moved)), 5);
    book.open_listed(vec![order(8, Status::Working)], asked, 6);
    assert_eq!(book.orders()[1].news.limit, Some(9.5));
}

#[test]
fn a_newer_answer_replaces_what_was_known_and_nothing_goes_back_to_work() {
    let mut book = Book::default();
    book.hear(Event::Order(Box::new(order(7, Status::Working))), 1);
    let mut moved = order(7, Status::Working);
    moved.limit = Some(9.5);
    let mark = book.mark();
    book.open_listed(vec![moved], mark, 2);
    assert_eq!(book.orders()[0].news.limit, Some(9.5));
    book.hear(status(7, Status::Filled, 100.0), 3);
    let mark = book.mark();
    book.open_listed(vec![order(7, Status::Working)], mark, 4);
    assert_eq!(book.orders()[0].news.status, Status::Filled);
}

#[test]
fn what_was_filled_never_goes_down() {
    let mut book = Book::default();
    book.hear(Event::Order(Box::new(order(7, Status::Working))), 1);
    book.hear(status(7, Status::Working, 40.0), 2);
    // Seen live: a cancellation that says 0 after the fills.
    book.hear(status(7, Status::Cancelled, 0.0), 3);
    assert_eq!(book.orders()[0].filled, 40.0);
    let mut less = order(7, Status::Cancelled);
    less.filled = Some(10.0);
    book.hear(Event::Order(Box::new(less)), 3);
    assert_eq!(book.orders()[0].filled, 40.0);
    book.hear(
        Event::Execution(Box::new(execution("a.b.01.01", 7, 40.0))),
        4,
    );
    book.hear(
        Event::Execution(Box::new(execution("a.c.01.01", 7, 0.3))),
        4,
    );
    assert_eq!(book.orders()[0].filled, 40.3);
}

#[test]
fn the_same_news_twice_changes_nothing() {
    let mut book = Book::default();
    for _ in 0..2 {
        book.hear(Event::Order(Box::new(order(7, Status::Working))), 1);
        book.hear(
            Event::Execution(Box::new(execution("a.b.01.01", 7, 10.0))),
            1,
        );
        book.hear(Event::Cost(cost("a.b.01.01", 1.0, None)), 1);
    }
    assert_eq!((book.orders().len(), book.fills().len()), (1, 1));
    book.take_changed();
    book.hear(
        Event::Execution(Box::new(execution("a.b.01.01", 7, 10.0))),
        2,
    );
    book.hear(Event::Cost(cost("a.b.01.01", 1.0, None)), 2);
    assert!(!book.take_changed().fills);
}

#[test]
fn a_cost_can_come_before_its_execution_and_a_correction_replaces_it() {
    let mut book = Book::default();
    book.hear(Event::Cost(cost("a.b.01.01", 1.0, Some(5.0))), 1);
    book.hear(
        Event::Execution(Box::new(execution("a.b.01.01", 7, 10.0))),
        1,
    );
    assert_eq!(
        book.fills()[0].cost.as_ref().map(|c| c.commission),
        Some(1.0)
    );
    let mut corrected = execution("a.b.01.02", 7, 10.0);
    corrected.price = 201.0;
    book.hear(Event::Execution(Box::new(corrected)), 2);
    book.hear(
        Event::Execution(Box::new(execution("a.b.01.01", 7, 10.0))),
        3,
    );
    let fills = book.fills();
    assert_eq!(fills.len(), 1);
    assert_eq!((fills[0].news.price, fills[0].news.revision()), (201.0, 2));
    assert_eq!(fills[0].cost, None, "the cost was the earlier one's");
}

#[test]
fn an_open_order_in_neither_list_is_doubted_not_removed() {
    let mut book = Book::default();
    book.hear(Event::Order(Box::new(order(7, Status::Working))), 1);
    let mark = book.mark();
    book.open_listed(Vec::new(), mark, 2);
    book.completed_listed(Vec::new(), mark, 2);
    assert!(book.orders()[0].in_doubt);
    // The completed list says it later, with the numbers of its sender left out.
    let mark = book.mark();
    book.completed_listed(vec![order(7, Status::Cancelled)], mark, 3);
    assert!(!book.orders()[0].in_doubt);
    assert_eq!(book.orders()[0].news.status, Status::Cancelled);
}

#[test]
fn an_order_says_where_it_was_placed_only_when_ibkr_does() {
    let mut book = Book::default();
    let from = |perm, client, status| OrderNews {
        client_id: client,
        ..order(perm, status)
    };
    let mark = book.mark();
    book.open_listed(
        vec![
            from(1, 0, Status::Working),
            from(2, TRADING_CLIENT, Status::Working),
            from(3, 77, Status::Held),
        ],
        mark,
        1,
    );
    book.completed_listed(
        vec![from(4, 0, Status::Cancelled), from(5, 0, Status::Filled)],
        mark,
        1,
    );
    book.hear(
        Event::Execution(Box::new(ExecutionNews {
            client_id: TRADING_CLIENT,
            ..execution("a.b.01.01", 5, 100.0)
        })),
        1,
    );
    let origins: Vec<Origin> = book.orders().iter().map(|order| order.origin).collect();
    assert_eq!(
        origins,
        [
            Origin::Ibkr,
            Origin::LocalCharts,
            Origin::Program(77),
            Origin::Unknown,
            Origin::LocalCharts
        ]
    );
}

#[test]
fn a_blank_first_result_is_not_one() {
    let mut book = Book::default();
    book.hear(held("AAPL", 265_598, 100.3), 1);
    let blank = Results {
        daily: Some(0.0),
        value: Some(0.0),
        ..Results::default()
    };
    let news = |results| Event::PositionResults(account(), 265_598, results);
    book.hear(news(blank), 2);
    assert_eq!(book.positions()[0].results, None);
    let real = Results {
        unrealized: Some(300.9),
        value: Some(15_345.9),
        ..Results::default()
    };
    book.hear(news(real), 3);
    let positions = book.positions();
    assert_eq!(positions[0].news.quantity, 100.3);
    assert_eq!(positions[0].price().map(f64::round), Some(153.0));
    assert_eq!(positions[0].unrealized_percent().map(f64::round), Some(2.0));
    // One that was closed before anyone looked is not known to be of today.
    book.hear(held("MSFT", 272_093, 0.0), 4);
    assert_eq!(book.positions().len(), 1);
}

#[test]
fn a_combos_own_line_counts_as_filled_and_not_its_legs() {
    let mut book = Book::default();
    let mut combo = order(9, Status::Working);
    combo.contract.kind = AssetKind::Combo;
    book.hear(Event::Order(Box::new(combo.clone())), 1);
    let mut whole = execution("a.b.01.01", 9, 2.0);
    whole.contract = combo.contract;
    book.hear(Event::Execution(Box::new(whole)), 1);
    book.hear(
        Event::Execution(Box::new(execution("a.b.02.01", 9, 2.0))),
        1,
    );
    book.hear(
        Event::Execution(Box::new(execution("a.b.03.01", 9, 4.0))),
        1,
    );
    assert_eq!(book.orders()[0].filled, 2.0);
}

#[test]
fn the_currency_of_results_is_worked_out_and_never_guessed() {
    let held = |value: f64, unrealized: f64| {
        let mut position = Position::new(PositionNews {
            account: account(),
            contract: share("AAPL", 1),
            quantity: 10.0,
            average_cost: 100.0,
        });
        position.results = Some(Results {
            value: Some(value),
            unrealized: Some(unrealized),
            ..Results::default()
        });
        position
    };
    let of = |position: &Position, rate| position.results_in(Some("CAD"), rate);
    assert_eq!(of(&held(1_200.0, 200.0), Some(1.38)), Some(ResultsIn::Own));
    // Bought when the rate was a little lower.
    assert_eq!(of(&held(1_650.0, 300.0), Some(1.38)), Some(ResultsIn::Base));
    assert_eq!(of(&held(1_350.0, 180.0), Some(1.38)), None, "in between");
    assert_eq!(of(&held(1_200.0, 200.0), Some(1.01)), None, "too alike");
    assert_eq!(of(&held(1_200.0, 200.0), None), None);
    assert_eq!(
        held(1_200.0, 200.0).results_in(Some("USD"), None),
        Some(ResultsIn::Own)
    );
    assert_eq!(held(1_200.0, 200.0).unrealized_percent(), Some(20.0));
}

fn results(daily: f64, unrealized: f64, value: f64) -> Results {
    Results {
        daily: Some(daily),
        unrealized: Some(unrealized),
        realized: Some(0.0),
        value: Some(value),
        quantity: None,
    }
}

#[test]
fn a_blank_first_result_does_not_undo_a_real_one() {
    let mut book = Book::default();
    book.hear(held("AAPL", 265_598, 100.0), 1);
    let single = |figures| Event::PositionResults(account(), 265_598, figures);
    let whole = |figures| Event::AccountResults(account(), figures);
    let real = results(1_000.0, 500.0, 15_000.0);
    book.hear(single(real), 2);
    book.hear(whole(real), 2);
    // The page went and came back: a new stream starts with zeros.
    let blank = results(0.0, 0.0, 0.0);
    book.hear(single(blank), 60_000);
    book.hear(whole(blank), 60_000);
    let position = &book.positions()[0];
    assert_eq!(
        (position.results, position.results_ms),
        (Some(real), Some(2))
    );
    let figures = &book.figures()[&account()];
    assert_eq!((figures.results, figures.results_ms), (Some(real), Some(2)));
    // The figures come a second later, or the stream ends first.
    let later = results(900.0, 400.0, 14_900.0);
    book.hear(single(later), 61_000);
    book.results_ended(&account(), None);
    book.believe_blanks(66_000);
    assert_eq!(book.positions()[0].results, Some(later));
    assert_eq!(book.figures()[&account()].results, Some(real));
    // Zeros that stay are the truth: nothing is held any more.
    book.hear(whole(blank), 70_000);
    book.hear(whole(blank), 74_000);
    book.believe_blanks(74_900);
    assert_eq!(book.figures()[&account()].results, Some(real));
    book.believe_blanks(75_000);
    assert_eq!(book.figures()[&account()].results, Some(blank));
}

#[test]
fn a_price_is_never_an_old_value_over_a_new_quantity() {
    let mut book = Book::default();
    book.hear(held("AAPL", 265_598, 100.0), 1);
    let of = |quantity, unrealized, value| {
        let news = Results {
            quantity: Some(quantity),
            ..results(0.0, unrealized, value)
        };
        Event::PositionResults(account(), 265_598, news)
    };
    book.hear(of(100.0, 300.0, 15_000.0), 2);
    assert_eq!(book.positions()[0].price(), Some(150.0));
    assert!(book.positions()[0].results_now().is_some());
    book.hear(held("AAPL", 265_598, 50.0), 3);
    let position = &book.positions()[0];
    assert_eq!(position.price(), Some(150.0));
    // Its worth and open result are the larger position's.
    assert_eq!(
        (position.results_now(), position.unrealized_percent()),
        (None, None)
    );
    book.hear(of(50.0, 150.0, 7_500.0), 4);
    assert!(book.positions()[0].results_now().is_some());
}

#[test]
fn a_changed_order_loses_what_was_taken_off_it() {
    let mut book = Book::default();
    let mut before = order(7, Status::Working);
    before.order_id = 12;
    before.client_id = 5;
    before.tif = "GTD".into();
    before.good_till = "20261231".into();
    before.oca_group = "pair".into();
    before.parent = 6;
    before.reason = "It will wait.".into();
    let mark = book.mark();
    book.open_listed(vec![before.clone()], mark, 1);
    let asked = book.mark();
    let mut after = order(7, Status::Working);
    after.tif = "GTC".into();
    book.hear(Event::Order(Box::new(after)), 2);
    let check = |book: &Book| {
        let news = &book.orders()[0].news;
        assert_eq!((news.tif.as_str(), news.good_till.as_str()), ("GTC", ""));
        assert_eq!((news.oca_group.as_str(), news.parent), ("", 0));
        assert_eq!(news.reason, "");
        assert_eq!(news.order_id, 12, "its number is no detail");
    };
    check(&book);
    // Nor does an answer from before the change bring it back.
    book.open_listed(vec![before], asked, 3);
    check(&book);
    // The list of finished orders leaves things out, and those are filled in.
    let mut done = order(7, Status::Cancelled);
    done.tif = String::new();
    let mark = book.mark();
    book.completed_listed(vec![done], mark, 4);
    assert_eq!(book.orders()[0].news.tif, "GTC");
}

#[test]
fn a_position_closed_today_stays_with_its_result() {
    let mut book = Book::default();
    book.hear(held("AAPL", 265_598, 100.0), 1);
    book.hear(held("AAPL", 265_598, 0.0), 2);
    let news = Results {
        realized: Some(420.0),
        daily: Some(15.0),
        value: Some(0.0),
        ..Results::default()
    };
    book.hear(Event::PositionResults(account(), 265_598, news), 3);
    let positions = book.positions();
    assert_eq!(positions.len(), 1);
    assert_eq!(positions[0].results.and_then(|r| r.realized), Some(420.0));
    // The next day it is history, and one still held is not touched.
    book.hear(held("MSFT", 272_093, 1.0), 3);
    book.forget_closed(3);
    assert_eq!(book.positions().len(), 2);
    book.forget_closed(86_400_000);
    assert_eq!(book.positions().len(), 1);
    // Bought again, it is a position like any other.
    book.hear(held("MSFT", 272_093, 0.0), 86_400_000);
    book.hear(held("MSFT", 272_093, 2.0), 86_400_001);
    book.forget_closed(3 * 86_400_000);
    assert_eq!(book.positions()[0].closed_ms, None);
}
