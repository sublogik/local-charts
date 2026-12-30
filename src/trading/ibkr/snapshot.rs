//! What the reader knows at one moment. A snapshot is never changed: the reader makes a new one.

use super::event::{ExecutionNews, OrderNews, PositionNews, Results};
use super::standing::AccountId;
use super::trade::{Fill, Origin};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Where an order stands.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub enum Status {
    /// Not said, or a word the app does not know.
    #[default]
    Unknown,
    Sending,
    /// Held at IBKR until its trigger or its parent lets it go.
    Held,
    Working,
    Cancelling,
    Cancelled,
    Filled,
    /// IBKR's `Inactive`: refused, or not working for now.
    Inactive,
}

impl Status {
    pub const fn is_open(self) -> bool {
        matches!(
            self,
            Self::Unknown | Self::Sending | Self::Held | Self::Working | Self::Cancelling
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub news: OrderNews,
    /// The most that any message or the executions together have said. It never goes down.
    pub filled: f64,
    /// It was open, and IBKR's lists no longer have it, without a word of what became of it.
    pub in_doubt: bool,
    /// When the program last spoke of it.
    pub heard_ms: i64,
    /// Where it was placed, as far as IBKR says.
    pub origin: Origin,
}

impl Order {
    pub fn is_open(&self) -> bool {
        self.news.status.is_open()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Position {
    pub news: PositionNews,
    pub results: Option<Results>,
    pub results_ms: Option<i64>,
    /// The stream stopped after these results. Keep their original observation time.
    pub results_ended: bool,
    /// When it was sold off. The row stays that day for what it brought.
    pub closed_ms: Option<i64>,
}

impl Position {
    pub fn new(news: PositionNews) -> Self {
        Self {
            news,
            results: None,
            results_ms: None,
            results_ended: false,
            closed_ms: None,
        }
    }

    /// The results, where they are of what is held now. Position and results come on two streams,
    /// so after a trade one of them is behind for a moment, or for as long as the results are not
    /// followed.
    pub fn results_now(&self) -> Option<&Results> {
        self.results.as_ref().filter(|results| {
            results
                .quantity
                .is_none_or(|quantity| (quantity - self.news.quantity).abs() < 1e-9)
        })
    }

    /// How much the results are of.
    fn results_quantity(&self) -> f64 {
        self.results
            .and_then(|results| results.quantity)
            .unwrap_or(self.news.quantity)
    }

    /// What was paid for it, in its own currency. IBKR's average cost has the multiplier in it.
    pub fn cost_basis(&self) -> f64 {
        self.news.average_cost * self.news.quantity
    }

    /// The average price of one unit, as a price of the instrument.
    pub fn average_price(&self) -> f64 {
        self.news.average_cost / self.news.contract.multiplier()
    }

    /// The result still open, in percent of what was paid. Both are taken from one message, so
    /// their currency does not matter.
    pub fn unrealized_percent(&self) -> Option<f64> {
        let results = self.results_now()?;
        let open = results.unrealized?;
        let paid = results
            .value
            .map_or_else(|| self.cost_basis(), |value| value - open)
            .abs();
        (paid > 0.0).then(|| open / paid * 100.0)
    }

    /// Which currency the results are in. IBKR's pages do not say, so it is worked out: what the
    /// position is worth less its open result is what was paid, and what was paid is known in the
    /// position's own currency. `rate` is what one unit of that is worth in the account's. `None`
    /// where the two cannot be told apart, so that no amount is ever shown under a wrong currency.
    pub fn results_in(&self, base: Option<&str>, rate: Option<f64>) -> Option<ResultsIn> {
        let own = self.news.contract.id.currency.as_str();
        if base == Some(own) {
            return Some(ResultsIn::Own);
        }
        let results = self.results.as_ref()?;
        let paid = results.value? - results.unrealized?;
        let ratio = (paid / (self.news.average_cost * self.results_quantity())).ln();
        let rate = rate.filter(|rate| *rate > 0.0)?.ln();
        let (from_own, from_base) = (ratio.abs(), (ratio - rate).abs());
        // The rate has moved since the purchase, so the nearer one must be so by far.
        if !ratio.is_finite() || rate.abs() < 0.05 {
            None
        } else if from_own * 3.0 < from_base {
            Some(ResultsIn::Own)
        } else if from_base * 3.0 < from_own {
            Some(ResultsIn::Base)
        } else {
            None
        }
    }

    /// The price IBKR values it at, in the currency of the results.
    pub fn price(&self) -> Option<f64> {
        let value = self.results.as_ref()?.value?;
        let units = self.results_quantity() * self.news.contract.multiplier();
        (units != 0.0 && value != 0.0).then(|| value / units)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResultsIn {
    /// The currency the position trades in.
    Own,
    /// The account's.
    Base,
}

/// One account's values, as IBKR names them.
#[derive(Clone, Default, PartialEq)]
pub struct Figures {
    /// Key and currency to what was sent. A currency is empty where the value is no money.
    pub account: BTreeMap<(String, String), String>,
    /// The same for the rows per currency; `BASE` is all of them in the account's own currency.
    pub ledger: BTreeMap<(String, String), String>,
    pub heard_ms: Option<i64>,
    pub results: Option<Results>,
    pub results_ms: Option<i64>,
    /// A later confirmation of the account lists cannot renew an ended results stream.
    pub results_ended: bool,
}

impl std::fmt::Debug for Figures {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Figures({} + {} hidden)",
            self.account.len(),
            self.ledger.len()
        )
    }
}

/// Why nothing may be changed although everything can be read.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum ReadOnlyReason {
    /// The program's own Read-Only API setting is on.
    ReadOnlyApi,
    /// The program keeps and resends orders after an outage.
    ResendsOrders,
    /// The program did not say how it is set.
    SettingsUnknown,
    /// The program would not hand over its orders, so what is open is not known.
    OrdersRefused,
    /// The person has not said yet whether an account is live or paper.
    UnconfirmedAccount,
    /// Something changed while nobody was looking and no list explains it.
    Gap,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum LostReason {
    /// Nothing listens where the program was.
    NotRunning,
    /// It runs but refuses this app.
    NotAllowed,
    /// The program itself lost its link to Interactive Brokers.
    LinkDown,
    /// Another copy of Local Charts reads the account already.
    IdTaken,
    /// A stream failed or skipped something.
    Broken,
    /// It stopped answering.
    Silent,
    /// The program for market data is now at another address. The person decides whether to follow.
    Moved,
    /// The program lists no account.
    NoAccounts,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum State {
    #[default]
    Off,
    Connecting,
    /// Connected, and still reading the lists that say what is there.
    Confirming,
    Ready,
    ReadOnly(ReadOnlyReason),
    Lost(LostReason),
}

impl State {
    /// The lists have been read and are being kept current.
    pub const fn is_confirmed(self) -> bool {
        matches!(self, Self::Ready | Self::ReadOnly(_))
    }
}

/// A program that runs and could be asked.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Presence {
    /// Not looked for yet.
    #[default]
    Unknown,
    Absent,
    Found,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Goes up with every change; equal numbers are equal snapshots.
    pub revision: u64,
    /// Goes up with every new connection. Nothing of an older one is ever mixed in.
    pub generation: u64,
    pub state: State,
    pub presence: Presence,
    /// Where the program listens. Kept for the whole run once found.
    pub endpoint: Option<String>,
    /// Where market data found the program instead, while the state is [`LostReason::Moved`].
    pub elsewhere: Option<String>,
    pub accounts: Vec<AccountId>,
    pub positions: Arc<Vec<Position>>,
    pub orders: Arc<Vec<Order>>,
    /// The program would not say which orders there are, so an empty list means nothing.
    pub orders_refused: bool,
    /// Today's executions, corrected ones included as the newest revision of each.
    pub fills: Arc<Vec<Fill>>,
    /// Goes up when `fills` changes, for whoever writes them down.
    pub fills_revision: u64,
    pub figures: Arc<BTreeMap<AccountId, Figures>>,
    /// When the lists were last read through to their end.
    pub confirmed_ms: Option<i64>,
    /// A question the program has not answered yet, and since when.
    pub asking_since_ms: Option<i64>,
}

/// An answer that takes this long is a reason to doubt what is shown.
pub const DOUBT_AFTER_MS: i64 = 5_000;

impl Snapshot {
    pub fn in_doubt(&self, now_ms: i64) -> bool {
        self.asking_since_ms
            .is_some_and(|since| now_ms - since >= DOUBT_AFTER_MS)
    }
}

/// An execution id without its revision, and the revision. A corrected execution comes again under
/// the same id with another last part.
pub fn split_exec_id(exec_id: &str) -> (&str, u32) {
    match exec_id.rsplit_once('.') {
        Some((base, last))
            if !base.is_empty()
                && !last.is_empty()
                && last.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            (base, last.parse().unwrap_or(0))
        }
        _ => (exec_id, 0),
    }
}

impl ExecutionNews {
    pub fn base(&self) -> &str {
        split_exec_id(&self.exec_id).0
    }

    pub fn revision(&self) -> u32 {
        split_exec_id(&self.exec_id).1
    }
}
