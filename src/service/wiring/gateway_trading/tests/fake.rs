//! A program made of queues: a test puts IBKR's messages in, as `ibapi` hands them over, and reads
//! back what was asked.

use super::super::door::{ApiSettings, Door, Failure, Feed, Heard, Link, Program, Stream};
use ibapi::accounts::{AccountSummaryResult, AccountUpdateMulti, PnL, PnLSingle, PositionUpdate};
use ibapi::contracts::{Contract, SecurityType};
use ibapi::notices::NoticeEvent;
use ibapi::orders::{
    CompletedOrder, ExecutionData, Executions, Order, OrderData, OrderStatusKind, OrderUpdate,
    Orders,
};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

pub(super) const ACCOUNT: &str = "DU0000001";

type Queue<T> = VecDeque<Heard<T>>;

pub(super) struct Wire {
    pub(super) endpoint: Option<String>,
    pub(super) known: Option<String>,
    /// What the next connection fails with.
    pub(super) refuses: Option<Failure>,
    pub(super) opened: Vec<String>,
    /// The connections alive now.
    pub(super) alive: usize,
    pub(super) connected: bool,
    pub(super) accounts: Vec<String>,
    pub(super) settings: Result<ApiSettings, Failure>,
    pub(super) link: Link,
    pub(super) answers: Result<(), Failure>,
    pub(super) asked: Vec<String>,
    /// The test's own clock, and every message with the moment it went out.
    pub(super) ms: u64,
    pub(super) sent: Vec<(u64, String)>,
    pub(super) notices: VecDeque<NoticeEvent>,
    pub(super) events: Queue<OrderUpdate>,
    pub(super) open: Queue<Orders>,
    pub(super) completed: Queue<CompletedOrder>,
    pub(super) positions: Queue<PositionUpdate>,
    pub(super) executions: Queue<Executions>,
    pub(super) values: Queue<AccountUpdateMulti>,
    pub(super) results: Queue<PnLSingle>,
}

#[derive(Clone)]
pub(super) struct Fake(Arc<Mutex<Wire>>);

impl Fake {
    pub(super) fn new() -> Self {
        Self(Arc::new(Mutex::new(Wire {
            endpoint: Some("127.0.0.1:1".into()),
            known: None,
            refuses: None,
            opened: Vec::new(),
            alive: 0,
            connected: true,
            accounts: vec![ACCOUNT.into()],
            settings: Ok(ApiSettings {
                read_only: Some(false),
                resends_orders: Some(false),
            }),
            link: Link::default(),
            answers: Ok(()),
            asked: Vec::new(),
            ms: 0,
            sent: Vec::new(),
            notices: VecDeque::new(),
            events: VecDeque::new(),
            open: VecDeque::new(),
            completed: VecDeque::new(),
            positions: VecDeque::new(),
            executions: VecDeque::new(),
            values: VecDeque::new(),
            results: VecDeque::new(),
        })))
    }

    pub(super) fn wire(&self) -> MutexGuard<'_, Wire> {
        self.0.lock().unwrap()
    }

    /// Answers every list with nothing in it, as often as it is asked.
    pub(super) fn answer_empty(&self) {
        let mut wire = self.wire();
        wire.open.push_back(Heard::End);
        wire.completed.push_back(Heard::End);
        wire.completed.push_back(Heard::End);
        wire.positions.push_back(Heard::Row(PositionUpdate::End));
        wire.executions.push_back(Heard::End);
    }
}

impl Door for Fake {
    fn find(&self) -> Option<String> {
        self.wire().endpoint.clone()
    }

    fn known(&self) -> Option<String> {
        self.wire().known.clone()
    }

    fn open(&self, endpoint: &str) -> Result<Box<dyn Program>, Failure> {
        let mut wire = self.wire();
        wire.opened.push(endpoint.to_owned());
        if let Some(why) = wire.refuses.take() {
            return Err(why);
        }
        wire.alive += 1;
        wire.connected = true;
        Ok(Box::new(Open(self.clone())))
    }
}

struct Open(Fake);

impl Drop for Open {
    fn drop(&mut self) {
        self.0.wire().alive -= 1;
    }
}

struct FromQueue<T> {
    fake: Fake,
    question: String,
    queue: Option<fn(&mut Wire) -> &mut Queue<T>>,
    is_stream: bool,
}

impl<T> Feed<T> for FromQueue<T> {
    fn hear(&mut self) -> Heard<T> {
        self.queue
            .and_then(|queue| queue(&mut self.fake.wire()).pop_front())
            .unwrap_or(Heard::Quiet)
    }
}

impl<T> Drop for FromQueue<T> {
    /// `ibapi` cancels a stream that is dropped, at once, unless its connection is closed.
    fn drop(&mut self) {
        let mut wire = self.fake.wire();
        if self.is_stream && wire.alive > 0 {
            let sent = (wire.ms, format!("close {}", self.question));
            wire.sent.push(sent);
        }
    }
}

impl Open {
    fn ask<T: 'static>(
        &self,
        question: impl Into<String>,
        queue: Option<fn(&mut Wire) -> &mut Queue<T>>,
        is_stream: bool,
    ) -> Stream<T> {
        let question = question.into();
        let mut wire = self.0.wire();
        let sent = (wire.ms, question.clone());
        wire.sent.push(sent);
        wire.asked.push(question.clone());
        drop(wire);
        Ok(Box::new(FromQueue {
            fake: self.0.clone(),
            question,
            queue,
            is_stream,
        }))
    }

    fn feed<T: 'static>(
        &self,
        question: impl Into<String>,
        queue: fn(&mut Wire) -> &mut Queue<T>,
    ) -> Stream<T> {
        self.ask(question, Some(queue), false)
    }

    fn stream<T: 'static>(
        &self,
        question: impl Into<String>,
        queue: fn(&mut Wire) -> &mut Queue<T>,
    ) -> Stream<T> {
        self.ask(question, Some(queue), true)
    }

    fn silent<T: 'static>(&self, question: &str) -> Stream<T> {
        self.ask(question, None, true)
    }
}

impl Program for Open {
    fn accounts(&self) -> Vec<String> {
        self.0.wire().accounts.clone()
    }

    fn is_connected(&self) -> bool {
        self.0.wire().connected
    }

    fn link(&self) -> Link {
        self.0.wire().link
    }

    fn notice(&mut self) -> Option<NoticeEvent> {
        self.0.wire().notices.pop_front()
    }

    fn settings(&self) -> Result<ApiSettings, Failure> {
        self.0.wire().asked.push("settings".into());
        self.0.wire().settings.clone()
    }

    fn is_answering(&self) -> Result<(), Failure> {
        self.0.wire().asked.push("time".into());
        self.0.wire().answers.clone()
    }

    fn order_events(&self) -> Stream<OrderUpdate> {
        self.feed("events", |wire| &mut wire.events)
    }

    fn open_orders(&self) -> Stream<Orders> {
        self.feed("open", |wire| &mut wire.open)
    }

    fn completed_orders(&self) -> Stream<CompletedOrder> {
        self.feed("completed", |wire| &mut wire.completed)
    }

    fn positions(&self) -> Stream<PositionUpdate> {
        self.stream("positions", |wire| &mut wire.positions)
    }

    fn executions(&self, days: Option<i32>) -> Stream<Executions> {
        self.feed(format!("executions {days:?}"), |wire| &mut wire.executions)
    }

    fn values(&self, _: &str, ledger: bool) -> Stream<AccountUpdateMulti> {
        if ledger {
            return self.silent("ledger");
        }
        self.stream("values", |wire| &mut wire.values)
    }

    fn summary(&self) -> Stream<AccountSummaryResult> {
        self.silent("summary")
    }

    fn account_results(&self, _: &str) -> Stream<PnL> {
        self.silent("account results")
    }

    fn position_results(&self, _: &str, conid: i32) -> Stream<PnLSingle> {
        self.stream(format!("results {conid}"), |wire| &mut wire.results)
    }
}

pub(super) fn share(symbol: &str, conid: i32) -> Contract {
    let mut contract = Contract::default();
    contract.contract_id = conid;
    contract.symbol = symbol.into();
    contract.security_type = Some(SecurityType::Stock);
    contract.currency = "USD".into();
    contract.exchange = "SMART".into();
    contract
}

pub(super) fn order_data(perm_id: i64, status: OrderStatusKind) -> OrderData {
    let mut order = Order::default();
    order.account = ACCOUNT.into();
    order.perm_id = perm_id;
    order.total_quantity = 100.0;
    let mut data = OrderData::default();
    data.contract = share("AAPL", 265_598);
    data.order = order;
    data.order_state.status = status;
    data
}

pub(super) fn execution_data(exec_id: &str, perm_id: i64, shares: f64) -> ExecutionData {
    let mut data = ExecutionData::default();
    data.contract = share("AAPL", 265_598);
    data.execution.account = ACCOUNT.into();
    data.execution.execution_id = exec_id.into();
    data.execution.perm_id = perm_id;
    data.execution.shares = shares;
    data.execution.price = 200.5;
    data.execution.time = "20261203 09:21:43 US/Central".into();
    data
}
