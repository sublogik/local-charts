//! Exercise the same blocking ibapi client as the app. No Gateway discovery.
use super::trading::{Holding, LateJoin, OcaFill, PartialEntry, Preview, Step};
use super::*;
use ibapi::accounts::{
    AccountSummaryResult, AccountUpdateMulti, LedgerOnly, PositionUpdate, PositionUpdateMulti,
};
use ibapi::client::blocking::Client;
use ibapi::subscriptions::{Subscription, SubscriptionItem};

const WAIT: Duration = Duration::from_secs(4);
fn server() -> FakeTws {
    FakeTws::start("127.0.0.1:0").unwrap()
}
fn connect(fake: &FakeTws, id: i32) -> Client {
    Client::builder()
        .address(fake.address().to_string())
        .client_id(id)
        .max_reconnect_attempts(0)
        .one_shot_timeout(WAIT)
        .connect()
        .unwrap()
}
// ibapi keeps the decoder trait private, so use the concrete subscription.
macro_rules! data {
    ($stream:expr) => {{
        ($stream)
            .timeout_iter_data(WAIT)
            .next()
            .expect("missing reply")
            .unwrap()
    }};
}

#[test]
fn login_settings_and_exclusive_client_id() {
    let fake = server();
    let a = connect(&fake, 4320);
    assert_eq!(a.managed_accounts().unwrap(), ["DU0000000"]);
    let err = Client::connect(&fake.address().to_string(), 4320)
        .err()
        .unwrap();
    assert!(matches!(
        err,
        ibapi::Error::ClientIdInUse { client_id: 4320 }
    ));
    assert_eq!(a.next_valid_order_id().unwrap(), 1);
    fake.restart(&["ONE", "TWO"]);
    fake.configure_trading(|s| {
        s.read_only = Some(true);
        s.resubmit = None;
        s.first_id = 0
    });
    let b = connect(&fake, 4320);
    assert_eq!(b.handshake_managed_accounts(), ["ONE", "TWO"]);
    assert_eq!(b.managed_accounts().unwrap(), ["ONE", "TWO"]);
    let settings = b.config().unwrap().api.unwrap().settings.unwrap();
    assert_eq!(settings.read_only_api, Some(true));
    assert_eq!(settings.maintain_and_resubmit_orders_on_reconnect, None);
    assert_eq!(b.next_valid_order_id().unwrap(), 0);
}

#[test]
fn account_streams_scope_the_dump_and_keep_flat_rows_after_end() {
    let fake = server();
    fake.restart(&["A", "B"]);
    fake.configure_trading(|s| s.zero_pnl_first = true);
    let holding = Holding {
        contract: contract_of(&STOCKS[0]),
        quantity: -1.5,
        cost: 12.,
        price: 10.,
        daily: Some(3.),
        realized: None,
    };
    let id = holding.contract.con_id.unwrap();
    fake.position("B", holding.clone());
    fake.pnl("B", Some(3.), Some(3.), None);
    let c = connect(&fake, 4321);
    let all = c.positions().unwrap();
    let PositionUpdate::Position(p) = data!(all) else {
        panic!()
    };
    assert_eq!((p.account.as_str(), p.position), ("B", -1.5));
    assert_eq!(data!(all), PositionUpdate::End);
    let a = c.positions_multi().account("A").subscribe().unwrap();
    assert_eq!(data!(a), PositionUpdateMulti::End);
    let pnl = c.pnl("B").subscribe().unwrap();
    assert_eq!(data!(pnl).daily_pnl, Some(0.));
    assert_eq!(data!(pnl).daily_pnl, Some(3.));
    let one = c.pnl_single("B", id).subscribe().unwrap();
    let p = data!(one);
    assert_eq!(
        (p.unrealized_pnl, p.realized_pnl, p.value),
        (Some(3.), None, Some(-15.))
    );
    fake.position(
        "B",
        Holding {
            quantity: 0.,
            realized: Some(3.),
            ..holding
        },
    );
    let PositionUpdate::Position(p) = data!(all) else {
        panic!()
    };
    assert_eq!((p.position, p.average_cost), (0., 0.));
    let p = data!(one);
    assert_eq!(
        (p.unrealized_pnl, p.realized_pnl, p.value),
        (None, Some(3.), Some(0.))
    );
    assert!(a.next_timeout(Duration::from_millis(50)).is_none());
}

#[test]
fn ledger_only_keeps_currency_and_summary_matches_exact_tags() {
    let fake = server();
    fake.restart(&["A", "B"]);
    fake.configure_trading(|s| s.ledger_prefix = true);
    fake.account_value("A", "RegTEquity", "USD", "50", false);
    fake.account_value("B", "RegTEquity", "USD", "60", false);
    fake.account_value("A", "ExchangeRate", "CAD", "0.75", true);
    let c = connect(&fake, 4321);
    let s = c
        .account_summary("All", &["ReqTEquity", "RegTEquity"])
        .unwrap();
    for value in ["50", "60"] {
        let AccountSummaryResult::Summary(row) = data!(s) else {
            panic!()
        };
        assert_eq!(row.value, value);
    }
    assert_eq!(data!(s), AccountSummaryResult::End);
    let ledger = c
        .account_updates_multi(LedgerOnly::Yes)
        .account("A")
        .subscribe()
        .unwrap();
    let AccountUpdateMulti::AccountMultiValue(row) = data!(ledger) else {
        panic!()
    };
    assert_eq!(
        (row.key.as_str(), row.currency.as_str()),
        ("$LEDGER-ExchangeRate", "CAD")
    );
    assert_eq!(data!(ledger), AccountUpdateMulti::End);
    fake.account_value("A", "ExchangeRate", "CAD", "0.8", true);
    let AccountUpdateMulti::AccountMultiValue(row) = data!(ledger) else {
        panic!()
    };
    assert_eq!(row.value, "0.8");
}

use ibapi::contracts::Contract;
use ibapi::orders::{
    Action, ApiOnly, Order, OrderData, OrderStatusKind as Status, OrderUpdate, Orders,
    order_builder,
};
fn stock() -> Contract {
    Contract::stock("AAPL").build()
}
fn limit(q: f64) -> Order {
    order_builder::limit_order(Action::Buy, q, 100.)
}

fn open(c: &Client, all: bool) -> Vec<OrderData> {
    let sub = if all {
        c.all_open_orders()
    } else {
        c.open_orders()
    }
    .unwrap();
    let rows = sub.collect_to_end_within(WAIT).unwrap();
    rows.into_iter()
        .filter_map(|r| match r {
            Orders::OpenOrder(o) => Some(o),
            _ => None,
        })
        .collect()
}
fn completed(c: &Client) -> Vec<ibapi::orders::CompletedOrder> {
    c.completed_orders(ApiOnly::No)
        .unwrap()
        .collect_to_end_within(WAIT)
        .unwrap()
}
fn notice(stream: &Subscription<OrderUpdate>, id: i32, code: i32) {
    let deadline = Instant::now() + WAIT;
    loop {
        match stream
            .next_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
            .unwrap()
        {
            SubscriptionItem::Notice(n) => {
                assert_eq!((n.request_id, n.code), (Some(id), code), "{n:?}");
                return;
            }
            SubscriptionItem::Data(_) => {}
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn ids_are_per_client_and_listing_a_foreign_order_spends_the_gap() {
    let fake = server();
    let a = connect(&fake, 4320);
    let b = connect(&fake, 4321);
    let reader = connect(&fake, 30);
    for c in [&a, &b] {
        c.submit_order(2, &stock(), &limit(5.)).unwrap();
        assert_eq!(c.next_valid_order_id().unwrap(), 3)
    }
    let rows = open(&reader, true);
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].order.perm_id, rows[1].order.perm_id);
    let perm = rows
        .iter()
        .find(|o| o.order.client_id == 4320)
        .unwrap()
        .order
        .perm_id;
    a.submit_order(2, &stock(), &limit(7.)).unwrap();
    a.submit_order(500001, &stock(), &limit(2.)).unwrap();
    assert_eq!(a.next_valid_order_id().unwrap(), 500002);
    assert!(open(&reader, false).is_empty());
    assert_eq!(reader.next_valid_order_id().unwrap(), 3);
    let rows = open(&reader, true);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter()
            .find(|o| o.order.perm_id == perm)
            .unwrap()
            .order
            .total_quantity,
        7.
    );
    assert_eq!(b.next_valid_order_id().unwrap(), 3);
    let s = reader.order_update_stream().unwrap();
    reader.submit_order(4, &stock(), &limit(1.)).unwrap();
    notice(&s, 4, 103);
    fake.disconnect_all();
    assert_eq!(connect(&fake, 30).next_valid_order_id().unwrap(), 500002);
}

#[test]
fn what_if_warns_then_prices_and_spends_the_id_without_leaving_an_order() {
    let fake = server();
    let c = connect(&fake, 4321);
    let s = c.order_update_stream().unwrap();
    let result = c.analyze_order(17, &stock(), &limit(10.)).unwrap();
    assert_eq!(result.initial_margin_after, Some(1100.));
    assert_eq!(result.maintenance_margin_after_outside_rth, Some(990.));
    for fee in [0., 1.00003] {
        let OrderUpdate::OpenOrder(o) = data!(s) else {
            panic!()
        };
        assert!(o.order.what_if);
        assert_eq!(o.order.order_id, 17);
        assert_eq!(o.order_state.commission_and_fees, Some(fee));
        assert_eq!(o.order_state.warning_text.is_empty(), fee != 0.);
    }
    assert_eq!(c.next_valid_order_id().unwrap(), 18);
    c.submit_order(17, &stock(), &limit(1.)).unwrap();
    notice(&s, 17, 103);
    assert!(open(&c, true).is_empty() && completed(&c).is_empty());
    fake.configure_trading(|s| s.behavior.preview = Preview::Reject);
    assert!(c.analyze_order(18, &stock(), &limit(1.)).is_err());
}

#[test]
fn refused_change_under_zero_and_read_only_cancel_leave_original_working() {
    let fake = server();
    let c = connect(&fake, 1);
    let s = c.order_update_stream().unwrap();
    c.submit_order(1, &stock(), &limit(5.)).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 2);
    fake.refuse_next(1, 1, 355, true);
    c.submit_order(1, &stock(), &limit(9.)).unwrap();
    notice(&s, 0, 355);
    fake.configure_trading(|s| s.read_only = Some(true));
    let _cancel = c.cancel_order(1).unwrap();
    c.submit_order(2, &stock(), &limit(9.)).unwrap();
    notice(&s, 1, 321);
    notice(&s, 2, 321);
    let rows = open(&connect(&fake, 2), true);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].order.total_quantity, 5.);
}

#[test]
fn held_survives_socket_loss_but_restart_keeps_only_transmitted_orders() {
    let fake = server();
    let c = connect(&fake, 1);
    let held = Order {
        transmit: false,
        ..limit(2.)
    };
    for id in [1, 2] {
        c.submit_order(id, &stock(), &held).unwrap()
    }
    c.submit_order(3, &stock(), &limit(2.)).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 4);
    fake.disconnect_all();
    let c = connect(&fake, 1);
    assert_eq!(open(&c, false).len(), 1);
    let s = c.order_update_stream().unwrap();
    let _cancel = c.cancel_order(1).unwrap();
    notice(&s, 1, 202);
    notice(&s, 1, 161);
    assert!(completed(&c).is_empty());
    fake.restart(&["DU0000000"]);
    let c = connect(&fake, 1);
    assert_eq!(open(&c, true)[0].order.order_id, 3);
    let s = c.order_update_stream().unwrap();
    let _cancel = c.cancel_order(2).unwrap();
    notice(&s, 2, 10147);
}

use ibapi::orders::{ExecutionFilter, Executions, OcaType};

fn fills(c: &Client) -> Vec<Executions> {
    c.executions(ExecutionFilter::default())
        .unwrap()
        .collect_to_end_within(WAIT)
        .unwrap()
}
fn fill(id: i32, quantity: f64, price: f64) -> Step {
    Step::Fill {
        id,
        quantity,
        price,
    }
}
fn pair(group: &str, oca_type: OcaType) -> [Order; 2] {
    [
        order_builder::stop(Action::Sell, 100., 90.),
        order_builder::limit_order(Action::Sell, 100., 120.),
    ]
    .map(|o| Order {
        oca_group: group.into(),
        oca_type,
        ..o
    })
}

#[test]
fn mid_batch_cut_after_partial_fill_preserves_the_fill_and_only_received_orders() {
    let fake = server();
    let c = connect(&fake, 4320);
    let r = connect(&fake, 4321);
    let order = limit(100.);
    let contract = stock();
    fake.after_place(4320, 2, [fill(2, 40., 101.), Step::Cut]);
    let _ = c.submit_orders((1..=3).map(|id| (id, &contract, &order)));
    assert_eq!(fake.wait_for("place", 2).len(), 2);
    let rows = open(&r, true);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].order.filled_quantity, 40.);
    let c = connect(&fake, 4320);
    let _cancel = c.cancel_order(2).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 3);
    fake.configure_trading(|s| s.behavior.zero_completed_ids = true);
    let done = completed(&r);
    assert_eq!(done.len(), 1);
    let t = &done[0].order;
    assert_eq!(
        (t.order_id, t.client_id, t.total_quantity, t.filled_quantity),
        (0, 0, 60., 40.)
    );
    assert_eq!(t.perm_id, rows[0].order.perm_id);
    assert_eq!(fills(&r).len(), 2);
    let PositionUpdate::Position(pos) = data!(r.positions().unwrap()) else {
        panic!()
    };
    assert_eq!(pos.position, 40.);
}

#[test]
fn partial_then_corrected_execution_replaces_price_and_links_late_report() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.delay_commissions = true);
    let c = connect(&fake, 2);
    let r = connect(&fake, 3);
    let stream = c.order_update_stream().unwrap();
    fake.after_place(2, 6, [fill(6, 1., 100.), fill(6, 3., 104.)]);
    c.submit_order(6, &stock(), &limit(4.)).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 7);
    let rows = fills(&r);
    let [Executions::ExecutionData(a), Executions::ExecutionData(b)] = rows.as_slice() else {
        panic!("{rows:?}")
    };
    assert!(a.request_id > 0);
    assert_eq!(
        (b.execution.average_price, b.execution.cumulative_quantity),
        (103., 4.)
    );
    let first = &a.execution.execution_id;
    let live = loop {
        if let OrderUpdate::ExecutionData(e) = data!(stream) {
            break e;
        }
    };
    assert_eq!(live.request_id, -1);
    assert_eq!(&live.execution.execution_id, first);
    fake.script(
        2,
        [
            Step::Commissions,
            Step::Correct {
                execution: first.clone(),
                price: 96.,
                fee: 1.5,
            },
            Step::StaleCancel(6),
        ],
    );
    let rows = fills(&r);
    let [
        Executions::ExecutionData(a),
        Executions::ExecutionData(b),
        Executions::CommissionAndFeesReport(fee),
        _,
    ] = rows.as_slice()
    else {
        panic!("{rows:?}")
    };
    assert_eq!(
        a.execution.execution_id,
        format!("{}.02", first.rsplit_once('.').unwrap().0)
    );
    assert_eq!(fee.execution_id, a.execution.execution_id);
    assert_eq!(fee.commission_and_fees, 1.5);
    assert_eq!(b.execution.average_price, 102.);
    assert_eq!(completed(&r)[0].order.filled_quantity, 4.);
    assert_eq!(r.next_valid_order_id().unwrap(), 1);
    fake.set_now(fake.now() + 86400);
    assert!(fills(&r).is_empty());
}

#[test]
fn combo_replay_links_summary_and_ratio_legs_and_charges_only_the_legs() {
    let fake = server();
    let mut combo = Contract::spread("AAPL")
        .long_calendar(100, 200)
        .build()
        .unwrap();
    combo.combo_legs[0].ratio = 2;
    let c = connect(&fake, 2);
    fake.after_place(2, 1, [fill(1, 3., 5.)]);
    c.submit_order(1, &combo, &limit(3.)).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 2);
    let rows = fills(&connect(&fake, 3));
    let [
        Executions::ExecutionData(a),
        Executions::ExecutionData(b),
        Executions::ExecutionData(d),
        Executions::CommissionAndFeesReport(x),
        Executions::CommissionAndFeesReport(y),
    ] = rows.as_slice()
    else {
        panic!("{rows:?}")
    };
    assert_eq!(a.contract.contract_id, 28812380);
    assert!(a.contract.combo_legs.is_empty());
    assert_eq!((b.contract.contract_id, d.contract.contract_id), (200, 100));
    assert_eq!((b.execution.shares, d.execution.shares), (3., 6.));
    assert_ne!(b.execution.side, d.execution.side);
    assert_eq!(a.execution.perm_id, d.execution.perm_id);
    assert_eq!(x.execution_id, b.execution.execution_id);
    assert_eq!(y.execution_id, d.execution.execution_id);
    // A corrected summary price changes the order, never the leg holdings.
    fake.script(
        2,
        [Step::Correct {
            execution: a.execution.execution_id.clone(),
            price: 6.,
            fee: 0.,
        }],
    );
    let positions = c.positions().unwrap();
    let mut ids = Vec::new();
    while let PositionUpdate::Position(p) = data!(positions) {
        ids.push(p.contract.contract_id)
    }
    ids.sort();
    assert_eq!(ids, [100, 200]);
}

#[test]
fn oca_partial_fill_reduces_or_cancels_then_full_fill_cancels_partner() {
    for (kind, expected) in [
        (OcaType::CancelWithBlock, None),
        (OcaType::ReduceWithBlock, Some(60.)),
        (OcaType::ReduceWithoutBlock, Some(60.)),
    ] {
        let fake = server();
        let c = connect(&fake, 1);
        let r = connect(&fake, 2);
        let [stop, target] = pair("pair", kind);
        c.submit_order(1, &stock(), &stop).unwrap();
        c.submit_order(2, &stock(), &target).unwrap();
        assert_eq!(c.next_valid_order_id().unwrap(), 3);
        let s = c.order_update_stream().unwrap();
        fake.script(1, [fill(2, 40., 120.)]);
        let rows = open(&r, true);
        assert_eq!(
            rows.iter()
                .find(|o| o.order.order_id == 1)
                .map(|o| o.order.total_quantity),
            expected
        );
        fake.script(1, [fill(2, 60., 121.)]);
        assert!(open(&r, true).is_empty());
        notice(&s, 1, 202);
        c.submit_order(3, &stock(), &stop).unwrap();
        notice(&s, 3, 201);
        assert_eq!(completed(&r).len(), 3);
    }
}

#[test]
fn bracket_waits_for_transmit_rewrites_groups_and_scales_to_partial_entry() {
    for preserve in [false, true] {
        let fake = server();
        fake.configure_trading(|s| s.behavior.preserve_child_groups = preserve);
        let c = connect(&fake, 1);
        let r = connect(&fake, 2);
        let [mut stop, mut target] = pair("mine", OcaType::ReduceWithBlock);
        stop.parent_id = 1;
        stop.transmit = false;
        target.parent_id = 1;
        c.submit_order(
            1,
            &stock(),
            &Order {
                transmit: false,
                ..limit(80.)
            },
        )
        .unwrap();
        c.submit_order(2, &stock(), &stop).unwrap();
        assert_eq!(c.next_valid_order_id().unwrap(), 3);
        assert!(open(&r, true).is_empty());
        c.submit_order(3, &stock(), &target).unwrap();
        assert_eq!(c.next_valid_order_id().unwrap(), 4);
        let rows = open(&r, true);
        assert_eq!(rows.len(), 3);
        let child = &rows[1].order;
        assert_eq!(child.total_quantity, 80.);
        if preserve {
            assert_eq!(child.oca_group, "mine");
            assert_eq!(child.oca_type, OcaType::ReduceWithBlock);
        } else {
            assert_eq!(child.oca_group, rows[2].order.perm_id.to_string());
            assert_eq!(child.oca_type, OcaType::ReduceWithoutBlock);
        }
        let status = c.order_status_stream(2).unwrap();
        assert_eq!(data!(status).why_held, "child,trigger");
        fake.script(1, [fill(1, 40., 100.)]);
        assert_eq!(data!(status).why_held, "trigger");
        assert_eq!(open(&r, true)[1].order.total_quantity, 40.);
        let _cancel = c.cancel_order(1).unwrap();
        assert_eq!(c.next_valid_order_id().unwrap(), 4);
        assert!(open(&r, true).is_empty());
    }
}

use ibapi::notices::{NoticeEvent, NoticeStream};
fn link_notice(stream: &NoticeStream, code: i32) {
    let deadline = Instant::now() + WAIT;
    loop {
        let event = stream
            .next_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap();
        let NoticeEvent::Notice(n) = event else {
            panic!("{event:?}")
        };
        if matches!(n.code, 1100..=1102 | 2110) {
            assert_eq!(n.code, code);
            break;
        }
    }
}

#[test]
fn outage_holds_open_and_execution_answers_but_returns_empty_completed_and_2151() {
    let fake = server();
    let c = connect(&fake, 1);
    let reader = connect(&fake, 2);
    let notices = reader.notice_stream();
    fake.after_place(1, 1, [fill(1, 1., 100.)]);
    c.submit_order(1, &stock(), &limit(1.)).unwrap();
    c.submit_order(2, &stock(), &limit(2.)).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 3);
    assert_eq!(completed(&reader).len(), 1);
    // ibapi refuses to write open lists after receiving 1100. Put one
    // in flight during the interval before the notice.
    fake.lose_upstream();
    let list = reader.all_open_orders().unwrap();
    assert_eq!(fake.wait_for("open", 1).len(), 1);
    fake.signal(1100);
    link_notice(&notices, 1100);
    assert!(matches!(
        reader.open_orders(),
        Err(ibapi::Error::TwsLinkLost)
    ));
    let history = reader.executions(ExecutionFilter::default()).unwrap();
    assert!(completed(&reader).is_empty());
    // accounts.md, A positions request during an internet outage. A real
    // 2151 takes about 30s. ibapi ignores one during the request write
    // because it could belong to the previous request. Release it after
    // positions() has returned, without a wall-clock delay.
    fake.script(2, [Step::HoldReplies]);
    let positions = reader.positions().unwrap();
    assert_eq!(fake.wait_for("account-request", 1).len(), 1);
    assert!(positions.next_timeout(Duration::from_millis(30)).is_none());
    fake.script(2, [Step::ReleaseReplies]);
    assert!(
        matches!(positions.next_timeout(WAIT),Some(Err(ibapi::Error::Notice(n))) if n.code==2151)
    );
    assert!(list.next_timeout(Duration::from_millis(30)).is_none());
    assert!(history.next_timeout(Duration::from_millis(30)).is_none());
    fake.signal(1102);
    assert_eq!(list.collect_to_end_within(WAIT).unwrap().len(), 2);
    assert_eq!(history.collect_to_end_within(WAIT).unwrap().len(), 2);
    assert_eq!(completed(&reader).len(), 1);
    assert!(reader.is_connected());
}

#[test]
fn connecting_in_a_cut_gets_2110_and_restore_can_lose_or_create_a_named_order() {
    for resend in [false, true] {
        let fake = server();
        fake.configure_trading(|s| s.resubmit = Some(resend));
        fake.signal(1100);
        let (c, notices) = Client::builder()
            .address(fake.address().to_string())
            .client_id(1)
            .max_reconnect_attempts(0)
            .connect_with_notice_stream()
            .unwrap();
        assert!(matches!(notices.next_timeout(WAIT),Some(NoticeEvent::Notice(n)) if n.code==2110));
        let s = c.order_update_stream().unwrap();
        c.submit_order(1, &stock(), &limit(5.)).unwrap();
        let OrderUpdate::OrderStatus(status) = data!(s) else {
            panic!()
        };
        assert_eq!(status.status, Status::ApiPending);
        let SubscriptionItem::Notice(n) = s.next_timeout(WAIT).unwrap().unwrap() else {
            panic!()
        };
        assert_eq!(n.pending_order_ids(), Some(vec![1]));
        fake.signal(1101);
        link_notice(&notices, 1101);
        assert_eq!(open(&connect(&fake, 2), true).len(), usize::from(resend));
    }
}

#[test]
fn a_cut_before_1100_can_leave_an_order_missing_even_with_resubmit_on() {
    let fake = server();
    fake.configure_trading(|s| s.resubmit = Some(true));
    let c = connect(&fake, 1);
    let s = c.order_update_stream().unwrap();
    fake.lose_upstream();
    c.submit_order(1, &stock(), &limit(10.)).unwrap();
    assert!(matches!(data!(s),OrderUpdate::OrderStatus(o) if o.status==Status::ApiPending));
    fake.signal(1100);
    let SubscriptionItem::Notice(n) = s.next_timeout(WAIT).unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(n.pending_order_ids(), Some(vec![1]));
    let notices = c.notice_stream();
    fake.signal(1102);
    link_notice(&notices, 1102);
    assert!(open(&c, true).is_empty());
    let _cancel = c.cancel_order(1).unwrap();
    notice(&s, 1, 10147);
}

#[test]
fn rate_is_shared_between_clients_and_third_breach_cuts_only_the_offender() {
    let fake = server();
    let a = connect(&fake, 1);
    let b = connect(&fake, 2);
    let notices = b.notice_stream();
    fake.configure_trading(|s| s.max_rate = Some(1));
    assert_eq!(a.next_valid_order_id().unwrap(), 1);
    for id in 1..=3 {
        b.submit_order(id, &stock(), &limit(1.)).unwrap();
        assert!(matches!(notices.next_timeout(WAIT),Some(NoticeEvent::Notice(n)) if n.code==100));
    }
    fake.configure_trading(|s| s.max_rate = None);
    assert!(open(&a, true).is_empty());
    assert_eq!(connect(&fake, 2).next_valid_order_id().unwrap(), 1);
}

#[test]
fn held_parent_replaced_by_id_releases_only_its_children() {
    let fake = server();
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    let s = c.order_update_stream().unwrap();
    let held = Order {
        transmit: false,
        ..limit(1.)
    };
    c.submit_order(1, &stock(), &held).unwrap();
    c.submit_order(
        2,
        &stock(),
        &Order {
            parent_id: 1,
            transmit: false,
            ..order_builder::stop(Action::Sell, 1., 90.)
        },
    )
    .unwrap();
    c.submit_order(3, &stock(), &held).unwrap();
    c.submit_order(1, &stock(), &limit(2.)).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 4);
    let rows = open(&r, true);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (rows[1].order.order_id, rows[1].order.total_quantity),
        (1, 2.)
    );
    assert_eq!(rows[0].order.parent_id, 1);
    c.submit_order(1, &stock(), &limit(1.5)).unwrap();
    notice(&s, 0, 10242);
    c.submit_order(
        1,
        &stock(),
        &order_builder::limit_order(Action::Sell, 2., 1.),
    )
    .unwrap();
    notice(&s, 1, 105);
    // ibapi itself refuses 0 before writing. Other negative ids reach TWS.
    assert!(matches!(
        c.submit_order(0, &stock(), &limit(1.)),
        Err(ibapi::Error::Validation(_))
    ));
    c.submit_order(-5, &stock(), &limit(1.)).unwrap();
    notice(&s, -5, 103);
    assert_eq!(open(&r, true)[1].order.total_quantity, 2.);
}

#[test]
fn pending_exercise_stays_out_of_lists_but_can_be_cancelled_by_its_owner() {
    use ibapi::contracts::{ExpirationDate, OptionRight};
    let fake = server();
    let c = connect(&fake, 1);
    let option = Contract::option(
        "AAPL",
        ExpirationDate::new(2027, 1, 15).unwrap(),
        150.,
        OptionRight::Call,
    );
    let _sub = c
        .exercise_options(&option)
        .exercise(1)
        .account("DU0000000")
        .place()
        .unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 2);
    fake.disconnect_all();
    let c = connect(&fake, 1);
    assert!(open(&c, true).is_empty() && open(&c, false).is_empty() && completed(&c).is_empty());
    let s = c.order_update_stream().unwrap();
    let _cancel = c.cancel_order(1).unwrap();
    notice(&s, 1, 202);
    let _cancel = c.cancel_order(1).unwrap();
    notice(&s, 1, 10148);
}

#[test]
fn another_client_cannot_cancel_and_a_fill_can_overtake_pending_cancel() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.pending_cancel = true);
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    c.submit_order(5, &stock(), &limit(5.)).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 6);
    let s = r.order_update_stream().unwrap();
    let _denied = r.cancel_order(5).unwrap();
    notice(&s, 5, 10147);
    let sub = c.cancel_order(5).unwrap();
    let ibapi::orders::CancelOrder::OrderStatus(status) = data!(sub);
    assert_eq!(status.status, Status::PendingCancel);
    assert_eq!(open(&r, true)[0].order_state.status, Status::PendingCancel);
    assert!(completed(&r).is_empty());
    fake.script(1, [fill(5, 5., 100.)]);
    assert_eq!(completed(&r)[0].order_state.status, Status::Filled);
    assert!(open(&r, true).is_empty());
}

#[test]
fn partial_fill_policies_and_cancel_cascade_work_without_a_connected_sender() {
    for (policy, left) in [
        (OcaFill::Cancel, None),
        (OcaFill::LeaveWorking, Some(100.)),
        (OcaFill::Reduce, Some(75.)),
    ] {
        let fake = server();
        fake.configure_trading(|s| s.behavior.type_two = policy);
        let c = connect(&fake, 1);
        let [a, b] = pair("oco", OcaType::ReduceWithBlock);
        c.submit_order(1, &stock(), &a).unwrap();
        c.submit_order(2, &stock(), &b).unwrap();
        assert_eq!(c.next_valid_order_id().unwrap(), 3);
        fake.script(1, [Step::Cut, fill(2, 25., 110.)]);
        let r = connect(&fake, 2);
        assert_eq!(
            open(&r, true)
                .iter()
                .find(|o| o.order.order_id == 1)
                .map(|o| o.order.total_quantity),
            left
        );
        let c = connect(&fake, 1);
        let _cancel = c.cancel_order(2).unwrap();
        assert_eq!(c.next_valid_order_id().unwrap(), 3);
        assert!(open(&r, true).is_empty());
    }
}

#[test]
fn contract_request_waits_for_link_and_classic_account_stream_keeps_a_zero_row() {
    use ibapi::accounts::AccountUpdate;
    let fake = server();
    fake.restart(&["ONE"]);
    let c = connect(&fake, 1);
    fake.account_value("ONE", "BuyingPower", "USD", "8000", false);
    let sub = c.account_updates("ONE").unwrap();
    assert!(matches!(data!(sub),AccountUpdate::AccountValue(v) if v.value=="8000"));
    assert!(matches!(data!(sub), AccountUpdate::UpdateTime(_)));
    assert!(matches!(data!(sub), AccountUpdate::End));
    fake.after_place(1, 1, [fill(1, 2., 95.)]);
    fake.after_place(1, 2, [fill(2, 2., 100.)]);
    c.submit_order(1, &stock(), &limit(2.)).unwrap();
    c.submit_order(
        2,
        &stock(),
        &order_builder::limit_order(Action::Sell, 2., 99.),
    )
    .unwrap();
    assert!(matches!(data!(sub),AccountUpdate::PortfolioValue(v) if v.position==2.));
    assert!(
        matches!(data!(sub),AccountUpdate::PortfolioValue(v) if v.position==0.&&v.realized_pnl==10.)
    );
    fake.signal(1100);
    let details = c.contract_details(&stock()).subscribe().unwrap();
    assert_eq!(fake.wait_for("contract", 1).len(), 1);
    assert!(details.next_timeout(Duration::from_millis(50)).is_none());
    fake.signal(1102);
    assert!(!details.collect_to_end_within(WAIT).unwrap().is_empty());
}

#[test]
fn unprobed_response_fields_are_switchable_without_changing_the_order() {
    let fake = server();
    fake.configure_trading(|s| {
        s.behavior.replies = Some(|id, body| {
            if id != 5 {
                return vec![(id, body)];
            }
            let mut o = wire::Open::decode(body.as_slice()).unwrap();
            o.order.as_mut().unwrap().reference.truncate(3);
            vec![(id, o.encode_to_vec())]
        })
    });
    let c = connect(&fake, 1);
    c.submit_order(
        1,
        &stock(),
        &Order {
            order_ref: "LC1-example".into(),
            ..limit(5.)
        },
    )
    .unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 2);
    assert_eq!(open(&c, false)[0].order.order_ref, "LC1");
    fake.configure_trading(|s| s.behavior.replies = None);
    assert_eq!(
        open(&connect(&fake, 2), true)[0].order.order_ref,
        "LC1-example"
    );
}

#[test]
fn resubmission_is_a_gateway_decision_even_after_the_sender_disconnects() {
    let fake = server();
    fake.configure_trading(|s| s.resubmit = Some(true));
    fake.signal(1100);
    let c = connect(&fake, 1);
    c.submit_order(5, &stock(), &limit(10.)).unwrap();
    assert_eq!(fake.wait_for("place", 1).len(), 1);
    fake.script(1, [Step::Cut]);
    fake.signal(1102);
    let reader = connect(&fake, 2);
    assert_eq!(open(&reader, true)[0].order.order_id, 5);
    assert_eq!(connect(&fake, 1).next_valid_order_id().unwrap(), 6);
}

#[test]
fn partial_entry_can_leave_a_child_waiting_or_activate_its_entire_quantity() {
    for policy in [PartialEntry::Wait, PartialEntry::FullSize] {
        let fake = server();
        fake.configure_trading(|s| s.behavior.partial_entry = policy);
        let c = connect(&fake, 1);
        c.submit_order(
            1,
            &stock(),
            &Order {
                transmit: false,
                ..limit(100.)
            },
        )
        .unwrap();
        c.submit_order(
            2,
            &stock(),
            &Order {
                parent_id: 1,
                ..order_builder::stop(Action::Sell, 75., 10.)
            },
        )
        .unwrap();
        assert_eq!(c.next_valid_order_id().unwrap(), 3);
        fake.script(1, [fill(1, 40., 95.)]);
        let r = connect(&fake, 2);
        let rows = r
            .all_open_orders()
            .unwrap()
            .collect_to_end_within(WAIT)
            .unwrap();
        let Orders::OrderStatus(child) = &rows[1] else {
            panic!()
        };
        assert_eq!(child.remaining, 75.);
        assert_eq!(
            child.why_held.contains("child"),
            policy == PartialEntry::Wait
        );
        fake.script(1, [fill(1, 60., 95.)]);
        let rows = r
            .all_open_orders()
            .unwrap()
            .collect_to_end_within(WAIT)
            .unwrap();
        let Orders::OrderStatus(child) = &rows[1] else {
            panic!()
        };
        assert_eq!(child.why_held, "trigger");
    }
}

#[test]
fn login_change_drops_old_orders_positions_executions_and_balances() {
    let fake = server();
    fake.restart(&["A", "B"]);
    let c = connect(&fake, 1);
    fake.account_value("A", "BuyingPower", "USD", "20", false);
    fake.after_place(1, 20, [fill(20, 1., 100.)]);
    c.submit_order(
        20,
        &stock(),
        &Order {
            account: "B".into(),
            ..limit(2.)
        },
    )
    .unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 21);
    let PositionUpdate::Position(p) = data!(c.positions().unwrap()) else {
        panic!()
    };
    assert_eq!(p.account, "B");
    assert_eq!(fills(&c).len(), 2);
    fake.restart(&["C"]);
    let c = connect(&fake, 1);
    assert_eq!(c.next_valid_order_id().unwrap(), 1);
    assert_eq!(data!(c.positions().unwrap()), PositionUpdate::End);
    assert!(open(&c, true).is_empty() && fills(&c).is_empty());
    assert_eq!(
        data!(c.account_summary("All", &["BuyingPower"]).unwrap()),
        AccountSummaryResult::End
    );
}

#[test]
fn completed_and_execution_id_raise_can_be_session_only() {
    let fake = server();
    let c = connect(&fake, 1);
    fake.after_place(1, 20, [fill(20, 1., 100.)]);
    c.submit_order(20, &stock(), &limit(1.)).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 21);
    fake.configure_trading(|s| s.behavior.history_raises_session_id = true);
    let a = connect(&fake, 2);
    let b = connect(&fake, 3);
    assert_eq!(completed(&a).len(), 1);
    assert_eq!(fills(&b).len(), 2);
    for c in [&a, &b] {
        assert_eq!(c.next_valid_order_id().unwrap(), 21)
    }
    fake.disconnect_all();
    for id in [2, 3] {
        assert_eq!(connect(&fake, id).next_valid_order_id().unwrap(), 1)
    }
}

#[test]
fn a_later_entry_fill_keeps_the_reduction_from_a_partial_exit() {
    let fake = server();
    let c = connect(&fake, 1);
    let reader = connect(&fake, 2);
    let [mut stop, mut target] = pair("exits", OcaType::ReduceWithoutBlock);
    stop.parent_id = 1;
    stop.transmit = false;
    target.parent_id = 1;
    c.submit_order(
        1,
        &stock(),
        &Order {
            transmit: false,
            ..limit(100.)
        },
    )
    .unwrap();
    c.submit_order(2, &stock(), &stop).unwrap();
    c.submit_order(3, &stock(), &target).unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 4);
    fake.script(
        1,
        [
            fill(1, 40., 100.),
            fill(3, 10., 120.),
            Step::Cut,
            fill(1, 60., 101.),
            Step::Trigger(2),
        ],
    );
    let rows = reader
        .all_open_orders()
        .unwrap()
        .collect_to_end_within(WAIT)
        .unwrap();
    let [_, Orders::OrderStatus(target), _, Orders::OrderStatus(stop)] = rows.as_slice() else {
        panic!("{rows:?}")
    };
    assert_eq!((target.remaining, stop.remaining), (90., 90.));
    assert_eq!(stop.order_id, 2);
    assert!(stop.why_held.is_empty());
}

/// Everything the order stream received so far, one short line per frame. The
/// next-id reply is a barrier: the Gateway answers it after all earlier frames.
fn frames(c: &Client, stream: &Subscription<OrderUpdate>) -> Vec<String> {
    c.next_valid_order_id().unwrap();
    std::iter::from_fn(|| stream.try_next())
        .map(|item| match item.unwrap() {
            SubscriptionItem::Notice(n) => {
                format!("{} code {}", n.request_id.unwrap_or(-1), n.code)
            }
            SubscriptionItem::Data(OrderUpdate::OpenOrder(o)) => format!(
                "{} open {:?} {}",
                o.order.order_id, o.order_state.status, o.order.total_quantity
            ),
            SubscriptionItem::Data(OrderUpdate::OrderStatus(s)) => {
                format!("{} {:?} {}/{}", s.order_id, s.status, s.filled, s.remaining)
            }
            SubscriptionItem::Data(other) => format!("{other:?}")
                .split(['(', ' '])
                .next()
                .unwrap()
                .to_owned(),
            other => panic!("{other:?}"),
        })
        .collect()
}
/// The working orders any client sees: id, status, total quantity, filled quantity.
fn working(c: &Client) -> Vec<(i32, Status, f64, f64)> {
    // Frames pushed to this client earlier must not pass for rows of the list.
    c.next_valid_order_id().unwrap();
    let mut rows = open(c, true)
        .into_iter()
        .map(|o| {
            (
                o.order.order_id,
                o.order_state.status,
                o.order.total_quantity,
                o.order.filled_quantity,
            )
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| row.0);
    rows
}
fn sell_stop(quantity: f64, price: f64) -> Order {
    order_builder::stop(Action::Sell, quantity, price)
}
fn child_of(parent_id: i32, order: Order) -> Order {
    Order { parent_id, ..order }
}
fn held(order: Order) -> Order {
    Order {
        transmit: false,
        ..order
    }
}

// orders.md, Order rejected with 201: Child orders.
#[test]
fn a_child_of_a_finished_parent_is_refused_and_protects_nothing() {
    let fake = server();
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    fake.after_place(1, 1, [fill(1, 100., 100.)]);
    c.submit_order(1, &stock(), &limit(100.)).unwrap();
    c.submit_order(2, &stock(), &limit(100.)).unwrap();
    let _cancel = c.cancel_order(2).unwrap();
    // A leg held while its entry was still working meets the same refusal when released.
    c.submit_order(3, &stock(), &limit(100.)).unwrap();
    c.submit_order(4, &stock(), &held(child_of(3, sell_stop(100., 90.))))
        .unwrap();
    c.next_valid_order_id().unwrap();
    fake.script(1, [fill(3, 100., 100.)]);
    let s = c.order_update_stream().unwrap();
    c.submit_order(4, &stock(), &child_of(3, sell_stop(100., 90.)))
        .unwrap();
    c.submit_order(5, &stock(), &child_of(1, sell_stop(100., 90.)))
        .unwrap();
    c.submit_order(6, &stock(), &child_of(2, sell_stop(100., 90.)))
        .unwrap();
    let seen = frames(&c, &s);
    for id in [4, 5, 6] {
        let own = seen
            .iter()
            .filter_map(|line| line.strip_prefix(&format!("{id} ")))
            .collect::<Vec<_>>();
        assert_eq!(
            own,
            [
                "open Inactive 100",
                "Inactive 0/100",
                "code 201",
                "open Inactive 100",
                "Inactive 0/100"
            ],
            "order {id}: {seen:?}"
        );
    }
    assert!(working(&r).is_empty());
    // A stop whose entry fills later is still changed as usual.
    c.submit_order(7, &stock(), &held(limit(100.))).unwrap();
    c.submit_order(8, &stock(), &child_of(7, sell_stop(100., 90.)))
        .unwrap();
    c.next_valid_order_id().unwrap();
    fake.script(1, [fill(7, 100., 100.)]);
    c.submit_order(8, &stock(), &child_of(7, sell_stop(100., 91.)))
        .unwrap();
    assert_eq!(c.next_valid_order_id().unwrap(), 9);
    assert_eq!(working(&r), [(8, Status::PreSubmitted, 100., 0.)]);
}

// orders.md, Order rejected with 201 and Refused modifies leave the order working.
#[test]
fn a_201_comes_between_frames_that_look_like_acceptance() {
    let fake = server();
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    let s = c.order_update_stream().unwrap();
    fake.refuse_next(1, 1, 201, false);
    c.submit_order(1, &stock(), &limit(5.)).unwrap();
    assert_eq!(
        frames(&c, &s),
        [
            "1 open Inactive 5",
            "1 Inactive 0/5",
            "1 code 201",
            "1 open Inactive 5",
            "1 Inactive 0/5"
        ]
    );
    assert!(working(&r).is_empty());
    let done = completed(&r);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].order_state.status, Status::Cancelled);
    assert_eq!(c.next_valid_order_id().unwrap(), 2);
    c.submit_order(1, &stock(), &limit(5.)).unwrap();
    assert_eq!(frames(&c, &s), ["1 code 104"]);
    // A refused change shows the old terms before and after.
    c.submit_order(2, &stock(), &limit(5.)).unwrap();
    frames(&c, &s);
    fake.refuse_next(1, 2, 201, false);
    c.submit_order(2, &stock(), &limit(9.)).unwrap();
    let echo = ["2 open Submitted 5", "2 Submitted 0/5"];
    assert_eq!(
        frames(&c, &s),
        [&echo[..], &["2 code 201"], &echo[..], &echo[..],].concat()
    );
    assert_eq!(working(&r), [(2, Status::Submitted, 5., 0.)]);
    // The other codes come alone, and an id refused once is spent.
    fake.refuse_next(1, 3, 110, false);
    c.submit_order(3, &stock(), &limit(5.)).unwrap();
    assert_eq!(frames(&c, &s), ["3 code 110"]);
    c.submit_order(3, &stock(), &limit(5.)).unwrap();
    assert_eq!(frames(&c, &s), ["3 code 103"]);
}

#[test]
fn a_held_leg_meets_its_refusal_only_when_the_batch_is_released() {
    let fake = server();
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    let s = c.order_update_stream().unwrap();
    fake.refuse_next(1, 2, 201, false);
    c.submit_order(1, &stock(), &held(limit(10.))).unwrap();
    c.submit_order(2, &stock(), &held(child_of(1, sell_stop(10., 90.))))
        .unwrap();
    assert!(frames(&c, &s).is_empty());
    c.submit_order(
        3,
        &stock(),
        &child_of(1, order_builder::limit_order(Action::Sell, 10., 120.)),
    )
    .unwrap();
    assert!(frames(&c, &s).contains(&"2 code 201".to_owned()));
    // The entry goes on without the stop that was promised.
    assert_eq!(
        working(&r).iter().map(|row| row.0).collect::<Vec<_>>(),
        [1, 3]
    );
    // A refused entry takes its waiting legs with it.
    fake.refuse_next(1, 4, 201, false);
    c.submit_order(4, &stock(), &held(limit(10.))).unwrap();
    c.submit_order(5, &stock(), &child_of(4, sell_stop(10., 90.)))
        .unwrap();
    let seen = frames(&c, &s);
    assert!(
        ["4 code 201", "5 code 201"]
            .iter()
            .all(|line| seen.iter().any(|l| l == line)),
        "{seen:?}"
    );
    assert_eq!(working(&r).len(), 2);
}

// orders.md, Refused modifies leave the order working (Valid modify after a
// cancel) and 161 after a discard, and a cancel while one is in flight.
#[test]
fn a_cancel_in_flight_outlives_fills_and_refuses_changes() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.pending_cancel = true);
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    c.submit_order(1, &stock(), &limit(5.)).unwrap();
    let _first = c.cancel_order(1).unwrap();
    c.next_valid_order_id().unwrap();
    let s = c.order_update_stream().unwrap();
    c.submit_order(1, &stock(), &limit(7.)).unwrap();
    assert_eq!(frames(&c, &s), ["1 code 104"]);
    let second = c.cancel_order(1).unwrap();
    c.next_valid_order_id().unwrap();
    let text = std::iter::from_fn(|| second.try_next())
        .find_map(|item| match item {
            Err(ibapi::Error::Notice(n)) => Some(n),
            Ok(SubscriptionItem::Notice(n)) => Some(n),
            _ => None,
        })
        .unwrap();
    assert_eq!(text.code, 10148);
    assert!(text.message.contains("state: PendingCancel"), "{text:?}");
    fake.script(1, [fill(1, 2., 100.)]);
    assert_eq!(working(&r), [(1, Status::PendingCancel, 5., 2.)]);
    fake.script(1, [Step::FinishCancel(1)]);
    assert!(working(&r).is_empty());
    assert_eq!(completed(&r)[0].order.filled_quantity, 2.);
}

#[test]
fn an_entry_fill_does_not_revive_a_stop_whose_cancel_is_in_flight() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.pending_cancel = true);
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    c.submit_order(1, &stock(), &held(limit(100.))).unwrap();
    c.submit_order(2, &stock(), &child_of(1, sell_stop(100., 90.)))
        .unwrap();
    let _cancel = c.cancel_order(2).unwrap();
    c.next_valid_order_id().unwrap();
    fake.script(1, [fill(1, 40., 100.), Step::Trigger(2)]);
    let rows = working(&r);
    assert_eq!((rows[1].0, rows[1].1.clone()), (2, Status::PendingCancel));
    // A fill that completes the order beats its cancel, which then says nothing.
    let _cancel = c.cancel_order(1).unwrap();
    c.next_valid_order_id().unwrap();
    let s = c.order_update_stream().unwrap();
    fake.script(1, [fill(1, 60., 100.)]);
    frames(&c, &s);
    fake.script(1, [Step::FinishCancel(1)]);
    assert!(frames(&c, &s).is_empty());
    fake.script(1, [Step::FinishCancel(2)]);
    assert!(working(&r).is_empty());
}

#[test]
fn shares_sold_elsewhere_stay_sold_at_the_next_fill() {
    let fake = server();
    let c = connect(&fake, 1);
    fake.after_place(1, 1, [fill(1, 100., 100.)]);
    c.submit_order(1, &stock(), &limit(100.)).unwrap();
    c.submit_order(2, &stock(), &sell_stop(100., 90.)).unwrap();
    c.next_valid_order_id().unwrap();
    let PositionUpdate::Position(p) = data!(c.positions().unwrap()) else {
        panic!()
    };
    assert_eq!(p.position, 100.);
    let share = STOCKS
        .iter()
        .find(|s| s.con_id == p.contract.contract_id)
        .unwrap();
    // Sixty shares went on the phone. The stop still sells a hundred.
    fake.position(
        "DU0000000",
        Holding {
            contract: contract_of(share),
            quantity: 40.,
            cost: 100.,
            price: 100.,
            ..Default::default()
        },
    );
    fake.script(1, [Step::Trigger(2), fill(2, 100., 90.)]);
    let PositionUpdate::Position(p) = data!(c.positions().unwrap()) else {
        panic!()
    };
    assert_eq!((p.position, p.average_cost), (-60., 90.));
    // A later correction of the first purchase must not bring them back either.
    let Executions::ExecutionData(first) = &fills(&c)[0] else {
        panic!()
    };
    fake.script(
        1,
        [Step::Correct {
            execution: first.execution.execution_id.clone(),
            price: 101.,
            fee: 1.,
        }],
    );
    let PositionUpdate::Position(p) = data!(c.positions().unwrap()) else {
        panic!()
    };
    assert_eq!(p.position, -60.);
}

// orders.md, Order and execution lists during an internet cut (run E): the
// cancel drew no reply, and no open order remained afterwards.
#[test]
fn a_cancel_sent_during_an_outage_survives_its_client() {
    let fake = server();
    let c = connect(&fake, 1);
    c.submit_order(1, &stock(), &limit(5.)).unwrap();
    c.next_valid_order_id().unwrap();
    fake.lose_upstream();
    let _cancel = c.cancel_order(1).unwrap();
    assert_eq!(fake.wait_for("cancel", 1).len(), 1);
    fake.signal(1100);
    fake.script(1, [Step::Cut]);
    fake.signal(1102);
    let r = connect(&fake, 2);
    assert!(working(&r).is_empty());
    assert_eq!(completed(&r).len(), 1);
}

#[test]
fn a_stop_covers_exactly_the_bought_shares_after_a_change_or_a_late_arrival() {
    // The change names the whole plan, or the quantity the Gateway echoed.
    for quantity in [100., 40.] {
        let fake = server();
        let c = connect(&fake, 1);
        let r = connect(&fake, 2);
        c.submit_order(1, &stock(), &held(limit(100.))).unwrap();
        c.submit_order(2, &stock(), &child_of(1, sell_stop(100., 90.)))
            .unwrap();
        c.next_valid_order_id().unwrap();
        fake.script(1, [fill(1, 40., 100.)]);
        c.submit_order(2, &stock(), &child_of(1, sell_stop(quantity, 91.)))
            .unwrap();
        c.submit_order(3, &stock(), &child_of(1, sell_stop(100., 80.)))
            .unwrap();
        c.next_valid_order_id().unwrap();
        let sizes = |c: &Client| {
            working(c)
                .iter()
                .filter(|row| row.0 != 1)
                .map(|row| row.2)
                .collect::<Vec<_>>()
        };
        assert_eq!(sizes(&r), [40., 40.], "changed to {quantity}");
        fake.script(1, [fill(1, 60., 100.)]);
        assert_eq!(sizes(&r), [100., 100.], "changed to {quantity}");
    }
}

// orders.md, Refused modifies leave the order working: BAC, F and MSFT.
#[test]
fn shrinking_an_exit_to_or_below_its_fill_draws_the_captured_refusals() {
    let fake = server();
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    c.submit_order(1, &stock(), &sell_stop(100., 90.)).unwrap();
    c.next_valid_order_id().unwrap();
    fake.script(1, [Step::Trigger(1), fill(1, 40., 90.)]);
    c.next_valid_order_id().unwrap();
    let s = c.order_update_stream().unwrap();
    c.submit_order(1, &stock(), &sell_stop(30., 90.)).unwrap();
    assert_eq!(frames(&c, &s), ["0 code 355"]);
    c.submit_order(1, &stock(), &sell_stop(40., 90.)).unwrap();
    assert_eq!(frames(&c, &s), ["1 code 434"]);
    assert_eq!(working(&r), [(1, Status::Submitted, 100., 40.)]);
}

// orders.md, Order rejected with 201 ("OCA handling method mismatch.").
// IBKR-FACTS: at most 15 working orders per contract and side.
#[test]
fn mixed_group_types_and_a_sixteenth_exit_are_refused() {
    let fake = server();
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    let s = c.order_update_stream().unwrap();
    let [stop, _] = pair("pair", OcaType::ReduceWithBlock);
    let [_, target] = pair("pair", OcaType::ReduceWithoutBlock);
    c.submit_order(1, &stock(), &stop).unwrap();
    c.submit_order(2, &stock(), &target).unwrap();
    assert!(frames(&c, &s).contains(&"2 code 201".to_owned()));
    assert_eq!(working(&r).len(), 1);
    // Another client's orders count, the other side does not.
    for id in 2..=15 {
        r.submit_order(id, &stock(), &sell_stop(1., 50.)).unwrap();
    }
    r.next_valid_order_id().unwrap();
    c.submit_order(3, &stock(), &sell_stop(1., 50.)).unwrap();
    c.submit_order(4, &stock(), &limit(1.)).unwrap();
    let seen = frames(&c, &s);
    assert!(seen.contains(&"3 code 201".to_owned()), "{seen:?}");
    assert_eq!(working(&r).len(), 16);
}

#[test]
fn a_partner_cancelled_by_a_fill_can_still_race_its_own_fill() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.pending_cancel = true);
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    for (id, order) in (1..).zip(pair("pair", OcaType::ReduceWithBlock)) {
        c.submit_order(id, &stock(), &order).unwrap();
    }
    c.next_valid_order_id().unwrap();
    fake.script(1, [fill(2, 100., 120.)]);
    assert_eq!(working(&r), [(1, Status::PendingCancel, 100., 0.)]);
    // Both sides sell: the short that a group without block allows.
    fake.script(1, [fill(1, 100., 90.)]);
    let PositionUpdate::Position(p) = data!(r.positions().unwrap()) else {
        panic!()
    };
    assert_eq!(p.position, -200.);
}

#[test]
fn a_cancel_after_a_change_sent_in_an_outage_ends_the_real_order() {
    let fake = server();
    fake.configure_trading(|s| s.resubmit = Some(true));
    let c = connect(&fake, 1);
    c.submit_order(5, &stock(), &limit(5.)).unwrap();
    c.next_valid_order_id().unwrap();
    fake.signal(1100);
    c.submit_order(5, &stock(), &limit(9.)).unwrap();
    let s = c.order_update_stream().unwrap();
    let _cancel = c.cancel_order(5).unwrap();
    assert_eq!(fake.wait_for("cancel", 1).len(), 1);
    assert!(
        !frames(&c, &s)
            .iter()
            .any(|line| line.contains("ApiCancelled"))
    );
    fake.signal(1102);
    let r = connect(&fake, 2);
    assert!(working(&r).is_empty());
    let done = completed(&r);
    assert_eq!((done.len(), done[0].order.total_quantity), (1, 5.));
}

#[test]
fn an_exercise_kept_through_an_outage_stays_out_of_every_list() {
    use ibapi::contracts::{ExpirationDate, OptionRight};
    let fake = server();
    fake.configure_trading(|s| s.resubmit = Some(true));
    let c = connect(&fake, 1);
    fake.signal(1100);
    let option = Contract::option(
        "AAPL",
        ExpirationDate::new(2027, 1, 15).unwrap(),
        150.,
        OptionRight::Call,
    );
    let _sub = c
        .exercise_options(&option)
        .exercise(1)
        .account("DU0000000")
        .place()
        .unwrap();
    assert_eq!(fake.wait_for("place", 1).len(), 1);
    fake.signal(1102);
    let (r, notices) = Client::builder()
        .address(fake.address().to_string())
        .client_id(2)
        .max_reconnect_attempts(0)
        .connect_with_notice_stream()
        .unwrap();
    assert!(matches!(notices.next_timeout(WAIT),Some(NoticeEvent::Notice(n)) if n.code==2133));
    assert!(open(&r, true).is_empty());
}

#[test]
fn a_leg_can_be_acknowledged_first_and_refused_afterwards() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.accept_before_refusal = true);
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    let s = c.order_update_stream().unwrap();
    fake.refuse_next(1, 1, 201, false);
    c.submit_order(1, &stock(), &limit(5.)).unwrap();
    let seen = frames(&c, &s);
    assert_eq!(
        seen[..4],
        [
            "1 open PreSubmitted 5",
            "1 PreSubmitted 0/5",
            "1 open Inactive 5",
            "1 Inactive 0/5"
        ]
    );
    assert_eq!(seen[4], "1 code 201");
    // The refusal arrives after the next leg has already been sent.
    let [stop, target] = pair("pair", OcaType::ReduceWithBlock);
    c.submit_order(2, &stock(), &stop).unwrap();
    c.submit_order(3, &stock(), &target).unwrap();
    frames(&c, &s);
    fake.script(1, [Step::Reject(2)]);
    assert_eq!(
        frames(&c, &s),
        [
            "2 open Inactive 100",
            "2 Inactive 0/100",
            "2 code 201",
            "2 open Inactive 100",
            "2 Inactive 0/100"
        ]
    );
    // The target stays, with no stop beside it.
    assert_eq!(working(&r), [(3, Status::Submitted, 100., 0.)]);
    c.submit_order(4, &stock(), &held(limit(5.))).unwrap();
    c.submit_order(5, &stock(), &child_of(4, sell_stop(5., 90.)))
        .unwrap();
    c.next_valid_order_id().unwrap();
    fake.script(1, [Step::Reject(4)]);
    assert_eq!(working(&r).len(), 1);
}

// orders.md, Orders TWS never acknowledges.
#[test]
fn an_unanswered_order_shows_only_to_the_connection_that_sent_it() {
    let fake = server();
    let c = connect(&fake, 1);
    let r = connect(&fake, 2);
    let s = c.order_update_stream().unwrap();
    for id in [1, 2] {
        fake.ignore_next(1, id);
        c.submit_order(id, &stock(), &limit(5.)).unwrap();
    }
    assert!(frames(&c, &s).is_empty());
    let rows = |client: &Client, all| {
        let list = if all {
            client.all_open_orders()
        } else {
            client.open_orders()
        };
        list.unwrap().collect_to_end_within(WAIT).unwrap()
    };
    for all in [false, true] {
        let list = rows(&c, all);
        assert_eq!(list.len(), 2, "{list:?}");
        assert!(list.iter().all(|row| matches!(row,
            Orders::OrderStatus(o) if o.status == Status::ApiPending && o.perm_id == 0 && o.remaining == 5.)));
        assert!(rows(&r, all).is_empty());
    }
    assert!(completed(&r).is_empty());
    frames(&c, &s);
    c.submit_order(1, &stock(), &limit(6.)).unwrap();
    assert_eq!(frames(&c, &s), ["1 code 103"]);
    let _cancel = c.cancel_order(1).unwrap();
    assert_eq!(frames(&c, &s), ["1 ApiCancelled 0/5"]);
    let _cancel = c.cancel_order(1).unwrap();
    assert_eq!(frames(&c, &s), ["1 code 10147"]);
    // The other one is missing from every list after a reconnect, and still
    // comes to life.
    fake.disconnect_all();
    let c = connect(&fake, 1);
    assert!(rows(&c, false).is_empty());
    fake.script(1, [Step::Acknowledge(2)]);
    assert_eq!(working(&c), [(2, Status::Submitted, 5., 0.)]);
}

// orders.md, Orders TWS names in 1104: one run each way.
#[test]
fn an_order_sent_after_1100_can_appear_or_vanish_against_the_setting() {
    for resubmit in [None, Some(false), Some(true)] {
        for created in [false, true] {
            let fake = server();
            fake.configure_trading(|s| {
                s.resubmit = resubmit;
                s.behavior.create_after_notice = Some(created);
            });
            let c = connect(&fake, 1);
            let s = c.order_update_stream().unwrap();
            fake.signal(1100);
            c.submit_order(1, &stock(), &limit(5.)).unwrap();
            assert_eq!(fake.wait_for("place", 1).len(), 1);
            let refused = frames(&c, &s).contains(&"1 code 200".to_owned());
            assert_eq!(refused, !created);
            fake.signal(1102);
            assert_eq!(working(&connect(&fake, 2)).len(), usize::from(created));
        }
    }
}

#[test]
fn a_cancel_sent_into_an_outage_can_also_be_lost_with_its_client() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.lose_cancel_with_client = true);
    let c = connect(&fake, 1);
    c.submit_order(1, &stock(), &limit(5.)).unwrap();
    c.next_valid_order_id().unwrap();
    fake.signal(1100);
    let _cancel = c.cancel_order(1).unwrap();
    assert_eq!(fake.wait_for("cancel", 1).len(), 1);
    fake.disconnect_all();
    fake.signal(1102);
    assert_eq!(working(&connect(&fake, 2)).len(), 1);
}

#[test]
fn a_size_equal_to_the_fill_can_be_refused_without_naming_the_order() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.equal_size_unnamed = true);
    let c = connect(&fake, 1);
    c.submit_order(1, &stock(), &limit(100.)).unwrap();
    c.next_valid_order_id().unwrap();
    fake.script(1, [fill(1, 40., 90.)]);
    c.next_valid_order_id().unwrap();
    let s = c.order_update_stream().unwrap();
    c.submit_order(1, &stock(), &limit(40.)).unwrap();
    assert_eq!(frames(&c, &s), ["0 code 355"]);
}

// orders.md, TWS-side cancels: IOC and GTD expiry.
#[test]
fn an_entry_that_ends_partly_filled_keeps_or_loses_its_stop() {
    let policies = [
        PartialEntry::Scale,
        PartialEntry::Wait,
        PartialEntry::FullSize,
    ];
    for (policy, size) in policies.into_iter().zip([40., 40., 100.]) {
        for keep in [false, true] {
            for expire in [false, true] {
                let fake = server();
                fake.configure_trading(|s| {
                    s.behavior.partial_entry = policy;
                    s.behavior.keep_exits_of_partial_entry = keep;
                });
                let c = connect(&fake, 1);
                let r = connect(&fake, 2);
                c.submit_order(1, &stock(), &held(limit(100.))).unwrap();
                c.submit_order(2, &stock(), &child_of(1, sell_stop(100., 90.)))
                    .unwrap();
                c.next_valid_order_id().unwrap();
                // All of it happens with the sender away.
                fake.script(1, [Step::Cut, fill(1, 40., 100.)]);
                let c = connect(&fake, 1);
                let s = c.order_update_stream().unwrap();
                if expire {
                    fake.script(1, [Step::Expire(1)]);
                    let seen = frames(&c, &s);
                    assert_eq!(
                        seen[..4],
                        [
                            "1 open PendingCancel 100",
                            "1 PendingCancel 40/60",
                            "1 Cancelled 40/60",
                            "1 code 202"
                        ]
                    );
                } else {
                    let _cancel = c.cancel_order(1).unwrap();
                    c.next_valid_order_id().unwrap();
                }
                let left = working(&r);
                if keep {
                    assert_eq!(left, [(2, Status::PreSubmitted, size, 0.)]);
                } else {
                    assert!(left.is_empty());
                }
                let entry = completed(&r)
                    .into_iter()
                    .find(|o| o.order.order_id == 1)
                    .unwrap();
                assert_eq!(
                    entry.order_state.completed_status == "Cancelled by Trader",
                    !expire
                );
            }
        }
    }
    // With nothing bought there is nothing to keep.
    let fake = server();
    fake.configure_trading(|s| s.behavior.keep_exits_of_partial_entry = true);
    let c = connect(&fake, 1);
    c.submit_order(1, &stock(), &held(limit(100.))).unwrap();
    c.submit_order(2, &stock(), &child_of(1, sell_stop(100., 90.)))
        .unwrap();
    let _cancel = c.cancel_order(1).unwrap();
    assert!(working(&c).is_empty());
}

// ARCHITECTURE section 13, P3: a target that arrives after its stop began to fill.
#[test]
fn a_target_joining_a_stop_that_began_to_fill_has_three_outcomes() {
    for (join, size) in [
        (LateJoin::FullSize, Some(100.)),
        (LateJoin::Reduce, Some(60.)),
        (LateJoin::Refuse, None),
    ] {
        let fake = server();
        fake.configure_trading(|s| s.behavior.late_join = join);
        let c = connect(&fake, 1);
        let r = connect(&fake, 2);
        let [stop, target] = pair("pair", OcaType::ReduceWithBlock);
        c.submit_order(1, &stock(), &stop).unwrap();
        c.next_valid_order_id().unwrap();
        fake.script(1, [Step::Trigger(1), fill(1, 40., 90.)]);
        c.submit_order(2, &stock(), &target).unwrap();
        c.next_valid_order_id().unwrap();
        let rows = working(&r);
        assert_eq!((rows[0].2, rows[0].3), (100., 40.), "the stop is untouched");
        assert_eq!(rows.get(1).map(|row| row.2), size);
    }
}

#[test]
fn a_changed_group_type_is_refused_and_the_order_limit_can_be_lifted() {
    let fake = server();
    fake.configure_trading(|s| s.behavior.order_limit = None);
    let c = connect(&fake, 1);
    let [stop, _] = pair("pair", OcaType::ReduceWithBlock);
    c.submit_order(1, &stock(), &stop).unwrap();
    c.next_valid_order_id().unwrap();
    let s = c.order_update_stream().unwrap();
    let [stop, _] = pair("pair", OcaType::CancelWithBlock);
    c.submit_order(1, &stock(), &stop).unwrap();
    assert_eq!(frames(&c, &s), ["1 code 10327"]);
    for id in 2..=20 {
        c.submit_order(id, &stock(), &sell_stop(1., 50.)).unwrap();
    }
    assert_eq!(working(&c).len(), 20);
}

#[test]
fn the_example_never_stands_where_a_real_program_is_looked_for() {
    assert!(![7496, 7497, 4001, 4002].contains(&trading::EXAMPLE_PORT));
}
