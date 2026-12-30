use super::*;
use crate::trading::ibkr::book::Book;
use crate::trading::ibkr::gap::{Difference, LastLook, unexplained};
use crate::trading::ibkr::standing::Standing;
use crate::trading::ibkr::trade::{Fill, Trade};

fn trade(quantity: f64) -> Trade {
    Trade::of(
        &Fill {
            news: execution("a.b.01.01", 7, quantity),
            ..Fill::default()
        },
        Standing::Paper,
    )
}

#[test]
fn a_position_the_known_trades_explain_is_no_gap() {
    let mut book = Book::default();
    book.hear(held("AAPL", 265_598, 100.0), 1);
    let last = LastLook::of(&account(), 1_000, 0, &book.positions(), &book.orders());
    book.hear(held("AAPL", 265_598, 130.3), 2);
    let now = book.positions();
    let gaps = |trades: &[Trade]| unexplained(&last, &account(), &now, &[], trades);
    assert_eq!(
        gaps(&[]),
        [Difference::Position {
            name: "AAPL".into(),
            expected: 100.0,
            found: 130.3
        }]
    );
    assert_eq!(gaps(&[trade(30.3)]), []);
}

#[test]
fn an_open_order_that_is_nowhere_any_more_is_a_gap() {
    let mut book = Book::default();
    book.hear(Event::Order(Box::new(order(7, Status::Working))), 1);
    let last = LastLook::of(&account(), 1_000, 0, &[], &book.orders());
    let gaps = |orders: &[_], trades: &[Trade]| unexplained(&last, &account(), &[], orders, trades);
    assert_eq!(
        gaps(&[], &[]),
        [Difference::Order {
            name: "AAPL".into()
        }]
    );
    assert_eq!(gaps(&book.orders(), &[]), []);
}
