//! What the reader needs from the program, as traits: the session is written against these, so its
//! rules are tested with recorded answers and no socket. `client` is the one real implementation.
//!
//! Every function here asks or listens. There is none that sends, changes or cancels an order.

use ibapi::accounts::{AccountSummaryResult, AccountUpdateMulti, PnL, PnLSingle, PositionUpdate};
use ibapi::notices::NoticeEvent;
use ibapi::orders::{CompletedOrder, Executions, OrderUpdate, Orders};

/// Why a question has no answer.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Failure {
    /// Nothing listens there.
    NotRunning,
    /// The program closed the door on this app.
    NotAllowed,
    /// Another connection has the reader's number.
    IdTaken,
    /// The program's link to Interactive Brokers is down.
    LinkDown,
    /// IBKR refused this one question, by its number.
    Refused(i32),
    /// The connection is still there but nothing came back in time.
    Silent,
    /// The program is too old for this question.
    Unsupported,
    /// It lets this app in and names no account.
    NoAccounts,
    /// Anything else: a closed socket, a message nobody could read.
    Broken,
}

/// The next thing on a stream.
#[derive(Debug, PartialEq)]
pub(super) enum Heard<T> {
    Row(T),
    /// Nothing now.
    Quiet,
    /// The list is complete.
    End,
    Failed(Failure),
}

pub(super) trait Feed<T> {
    /// Never waits.
    fn hear(&mut self) -> Heard<T>;
}

pub(super) type Stream<T> = Result<Box<dyn Feed<T>>, Failure>;

/// How the program stands to Interactive Brokers, as it last said.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Link {
    pub(super) down: bool,
    /// Changes when the link was lost or came back, however shortly.
    pub(super) epoch: u64,
}

/// The program's own settings that decide what may be done through it. `None` is not said.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct ApiSettings {
    pub(super) read_only: Option<bool>,
    pub(super) resends_orders: Option<bool>,
}

/// One open connection.
pub(super) trait Program {
    fn accounts(&self) -> Vec<String>;
    fn is_connected(&self) -> bool;
    fn link(&self) -> Link;
    fn notice(&mut self) -> Option<NoticeEvent>;
    /// These two wait for their answer, up to the connection's own limit.
    fn settings(&self) -> Result<ApiSettings, Failure>;
    fn is_answering(&self) -> Result<(), Failure>;

    fn order_events(&self) -> Stream<OrderUpdate>;
    fn open_orders(&self) -> Stream<Orders>;
    fn completed_orders(&self) -> Stream<CompletedOrder>;
    fn positions(&self) -> Stream<PositionUpdate>;
    /// `days` back; `None` for the program's own default, which is since midnight.
    fn executions(&self, days: Option<i32>) -> Stream<Executions>;
    fn values(&self, account: &str, ledger: bool) -> Stream<AccountUpdateMulti>;
    fn summary(&self) -> Stream<AccountSummaryResult>;
    fn account_results(&self, account: &str) -> Stream<PnL>;
    fn position_results(&self, account: &str, conid: i32) -> Stream<PnLSingle>;
}

/// The way in.
pub(super) trait Door: Send {
    /// Where the market data connection found the program. May take a few seconds.
    fn find(&self) -> Option<String>;
    /// Where the market data connection is now, without looking.
    fn known(&self) -> Option<String>;
    fn open(&self, endpoint: &str) -> Result<Box<dyn Program>, Failure>;
}
