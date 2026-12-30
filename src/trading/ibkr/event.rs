//! What the program can say, one piece at a time, already in the app's own words. The adapter makes
//! these from IBKR's messages and [`super::book::Book`] merges them.

use super::contract::Contract;
use super::snapshot::Status;
use super::standing::AccountId;
use super::trade::Side;

/// The id of the reading connection. It is fixed, so an order never has two readers.
pub const READER_CLIENT: i32 = 4321;
/// The id of the connection that will send orders. Nothing connects with it yet, but an order sent
/// by it is Local Charts' own.
pub const TRADING_CLIENT: i32 = 4320;

/// An order as a list or an event describes it whole.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OrderNews {
    pub account: AccountId,
    pub perm_id: i64,
    pub client_id: i32,
    pub order_id: i32,
    pub contract: Contract,
    pub side: Option<Side>,
    /// The whole order: for a finished one, IBKR sends the rest and what was filled apart.
    pub quantity: f64,
    /// `None` where this message does not say.
    pub filled: Option<f64>,
    pub kind: String,
    pub limit: Option<f64>,
    pub stop: Option<f64>,
    pub trail: Option<f64>,
    pub trail_percent: Option<f64>,
    pub tif: String,
    pub good_till: String,
    pub outside_hours: bool,
    pub parent: i64,
    pub oca_group: String,
    pub reference: String,
    pub submitter: String,
    pub status: Status,
    pub average_fill: Option<f64>,
    /// IBKR's reason for refusing or its warning, in its own words.
    pub reason: String,
    pub completed_ms: Option<i64>,
    /// How many legs a combo has.
    pub legs: usize,
}

/// The short message about an order the book knows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusNews {
    pub perm_id: i64,
    pub client_id: i32,
    pub order_id: i32,
    pub status: Status,
    pub filled: f64,
    pub average_fill: Option<f64>,
}

/// How an execution came about, where IBKR says.
#[derive(Clone, Copy, Debug, Default, serde::Deserialize, Eq, PartialEq, serde::Serialize)]
pub enum Occasion {
    #[default]
    Trade,
    Exercised,
    Assigned,
    Expired,
    /// A dividend IBKR bought more shares with.
    DividendReinvested,
}

/// One execution. `exec_id` is IBKR's own, revision included.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExecutionNews {
    pub account: AccountId,
    pub exec_id: String,
    pub perm_id: i64,
    pub client_id: i32,
    pub contract: Contract,
    pub side: Option<Side>,
    pub quantity: f64,
    pub price: f64,
    pub time_ms: i64,
    pub venue: String,
    pub occasion: Occasion,
    pub submitter: String,
}

/// The cost of an execution; it can come before or after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CostNews {
    pub exec_id: String,
    pub commission: f64,
    pub currency: String,
    /// `None` when IBKR gives no result, which is not a result of zero.
    pub realized: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PositionNews {
    pub account: AccountId,
    pub contract: Contract,
    pub quantity: f64,
    pub average_cost: f64,
}

/// One account value under IBKR's own key.
#[derive(Clone, Default, PartialEq)]
pub struct ValueNews {
    pub account: AccountId,
    /// Whether it belongs to one currency's row of the ledger. IBKR uses some names for both an
    /// account's value and a ledger's, so the request tells them apart, not the name.
    pub ledger: bool,
    pub key: String,
    pub currency: String,
    pub value: String,
}

impl std::fmt::Debug for ValueNews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ValueNews({}, hidden)", self.key)
    }
}

/// The results of an account or of one position today. `None` is a figure IBKR left out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Results {
    pub daily: Option<f64>,
    pub unrealized: Option<f64>,
    pub realized: Option<f64>,
    /// The position's worth; for an account always `None`.
    pub value: Option<f64>,
    /// How much was held when these were worked out; for an account always `None`.
    pub quantity: Option<f64>,
}

impl Results {
    /// Whether every figure is zero. The first message of a results stream can be so before IBKR has
    /// worked them out.
    pub fn is_blank(&self) -> bool {
        [self.daily, self.unrealized, self.realized, self.value]
            .into_iter()
            .flatten()
            .all(|figure| figure == 0.0)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Order(Box<OrderNews>),
    Status(StatusNews),
    Execution(Box<ExecutionNews>),
    Cost(CostNews),
    Position(Box<PositionNews>),
    Value(ValueNews),
    AccountResults(AccountId, Results),
    PositionResults(AccountId, i32, Results),
}
