use super::super::convert;
use super::fake::{execution_data, order_data, share};
use crate::trading::ibkr::event::Occasion;
use crate::trading::ibkr::snapshot::Status;
use ibapi::accounts::{AccountMultiValue, Position};
use ibapi::orders::{
    CompletedOrder, OptionExerciseType, OrderStatus, OrderStatusKind, OrderType, Orders,
};

#[test]
fn a_finished_orders_quantity_is_what_was_left_of_it() {
    let data = order_data(7, OrderStatusKind::Cancelled);
    let mut finished = CompletedOrder::default();
    finished.contract = data.contract;
    finished.order = data.order;
    finished.order.total_quantity = 60.0;
    finished.order.filled_quantity = 40.0;
    finished.order_state = data.order_state;
    finished.order_state.completed_time = "20261111-02:17:28".into();
    let news = convert::completed_order(&finished);
    assert_eq!((news.quantity, news.filled), (100.0, Some(40.0)));
    assert_eq!(news.completed_ms, Some(1_794_363_448_000));
}

#[test]
fn the_status_after_an_order_in_the_list_says_what_was_filled() {
    let mut rows = Vec::new();
    convert::listed(
        &Orders::OpenOrder(order_data(7, OrderStatusKind::Submitted)),
        &mut rows,
    );
    let mut status = OrderStatus::default();
    status.perm_id = 7;
    status.filled = 12.5;
    status.status = OrderStatusKind::PreSubmitted;
    convert::listed(&Orders::OrderStatus(status), &mut rows);
    assert_eq!((rows[0].filled, rows[0].status), (Some(12.5), Status::Held));
}

#[test]
fn a_trailing_order_has_a_distance_and_a_stop() {
    let mut data = order_data(7, OrderStatusKind::Submitted);
    data.order.order_type = Some(OrderType::TrailingStop);
    data.order.aux_price = Some(2.5);
    data.order.trail_stop_price = Some(198.0);
    let news = convert::open_order(&data);
    assert_eq!((news.stop, news.trail), (Some(198.0), Some(2.5)));
    data.order.order_type = Some(OrderType::Stop);
    let news = convert::open_order(&data);
    assert_eq!((news.stop, news.trail), (Some(2.5), None));
}

#[test]
fn times_are_read_in_every_form_the_program_can_be_set_to() {
    let at = Some(1_796_311_303_000);
    assert_eq!(convert::moment("20261203 09:21:43 US/Central"), at);
    assert_eq!(convert::moment("20261203-15:21:43"), at);
    assert_eq!(convert::moment("20261203-15:21:43Z"), at);
    for bad in ["", "20261203", "20261203 09:21:43 Nowhere/Land", "äöüäöü"] {
        assert_eq!(convert::moment(bad), None, "{bad}");
    }
    let mut data = execution_data("a.b.01.01", 7, 1.0);
    data.execution.time = String::new();
    assert_eq!(convert::execution(&data), None);
}

#[test]
fn an_option_that_ended_says_how() {
    let mut data = execution_data("a.b.01.01", 7, 1.0);
    data.execution.option_exercise_type = OptionExerciseType::Assigned;
    assert_eq!(
        convert::execution(&data).unwrap().occasion,
        Occasion::Assigned
    );
}

#[test]
fn both_spellings_of_a_ledger_key_are_one() {
    let value = |key: &str| {
        let mut value = AccountMultiValue::default();
        value.key = key.into();
        value
    };
    assert_eq!(
        convert::value(&value("$LEDGER-AccruedCash"), true).key,
        "AccruedCash"
    );
    assert!(convert::is_ledger_key(&value("$LEDGER-AccruedCash")));
    assert!(convert::is_ledger_key(&value("AccruedCash")));
    assert!(!convert::is_ledger_key(&value("AccruedCash-S")));
}

#[test]
fn a_fraction_of_a_share_stays_exact() {
    let mut position = Position::default();
    position.contract = share("AAPL", 265_598);
    position.position = 100.3;
    assert_eq!(convert::position(&position).quantity, 100.3);
}
