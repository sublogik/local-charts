//! Merges what the program says into what is true. Lists and events cross each other on the wire, so
//! the rules are about age: an answer never undoes an event that came after its question, the same
//! news twice changes nothing, what was filled never goes down and a finished order stays finished.
//!
//! One book belongs to one connection. A new connection starts with an empty one.

use super::contract::AssetKind;
use super::event::{CostNews, Event, ExecutionNews, OrderNews, PositionNews, Results, StatusNews};
use super::snapshot::{Figures, Order, Position, Status};
use super::standing::AccountId;
use super::trade::{Fill, Origin};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The moment a list was asked for. What was heard after it is newer than the answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mark(u64);

/// Zeros where there were figures are believed once they have stood this long: right after a stream
/// is opened IBKR can send zeros first and the figures a second later.
const BLANK_STANDS_MS: i64 = 5_000;
/// The day a closed position belongs to ends when the exchanges' day does.
const DAY_ZONE: &str = "America/New_York";

/// What a results stream is of: an account, or one contract in it.
type Of = (AccountId, Option<i32>);

/// Which list a row stands in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Row {
    /// An open order, always described whole: what it leaves out, the order does not have.
    Open,
    /// A finished one, which comes back without some of what was known.
    Completed,
}

#[derive(Clone, Debug)]
struct Held {
    order: Order,
    /// When an event last spoke of it, on the book's own clock.
    touched: u64,
    /// The last list of open orders did not have it.
    unlisted: bool,
    /// It was seen while it was open, when the number of its sender is still true.
    seen_open: bool,
}

/// Which parts changed since the snapshot was last made.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Changed {
    pub orders: bool,
    pub fills: bool,
    pub positions: bool,
    pub figures: bool,
}

impl Changed {
    pub fn any(self) -> bool {
        self != Self::default()
    }
}

#[derive(Debug, Default)]
pub struct Book {
    clock: u64,
    orders: Vec<Held>,
    fills: BTreeMap<(AccountId, String), Fill>,
    /// Costs that came before their execution.
    early_costs: HashMap<String, CostNews>,
    positions: BTreeMap<(AccountId, i32), Position>,
    figures: BTreeMap<AccountId, Figures>,
    /// Zeros that are not believed yet, and since when they stand.
    blanks: BTreeMap<Of, (i64, Results)>,
    changed: Changed,
}

impl Book {
    pub fn mark(&self) -> Mark {
        Mark(self.clock)
    }

    pub fn take_changed(&mut self) -> Changed {
        std::mem::take(&mut self.changed)
    }

    pub fn orders(&self) -> Arc<Vec<Order>> {
        let mut senders: HashMap<i64, i32> = HashMap::new();
        for fill in self.fills.values() {
            senders.insert(fill.news.perm_id, fill.news.client_id);
        }
        Arc::new(
            self.orders
                .iter()
                .map(|held| {
                    let news = &held.order.news;
                    let known = news.client_id != 0 || held.seen_open;
                    let origin = match senders.get(&news.perm_id) {
                        _ if known => Origin::of(news.client_id),
                        Some(client) if news.perm_id != 0 => Origin::of(*client),
                        // A finished order comes back with the number 0 whoever sent it.
                        _ => Origin::Unknown,
                    };
                    Order {
                        origin,
                        ..held.order.clone()
                    }
                })
                .collect(),
        )
    }

    pub fn fills(&self) -> Arc<Vec<Fill>> {
        let mut kinds: HashMap<i64, &str> = HashMap::new();
        for held in &self.orders {
            let news = &held.order.news;
            if news.perm_id != 0 && !news.kind.is_empty() {
                kinds.insert(news.perm_id, &news.kind);
            }
        }
        Arc::new(
            self.fills
                .values()
                .map(|fill| Fill {
                    order_kind: kinds
                        .get(&fill.news.perm_id)
                        .copied()
                        .unwrap_or_default()
                        .to_owned(),
                    ..fill.clone()
                })
                .collect(),
        )
    }

    pub fn positions(&self) -> Arc<Vec<Position>> {
        Arc::new(self.positions.values().cloned().collect())
    }

    pub fn position_keys(&self) -> impl Iterator<Item = (AccountId, i32)> + '_ {
        self.positions.keys().cloned()
    }

    pub fn figures(&self) -> Arc<BTreeMap<AccountId, Figures>> {
        Arc::new(self.figures.clone())
    }

    pub fn hear(&mut self, event: Event, now_ms: i64) {
        self.clock += 1;
        match event {
            Event::Order(news) => self.order(*news, Row::Open, None, now_ms),
            Event::Status(news) => self.status(news, now_ms),
            Event::Execution(news) => self.execution(*news, now_ms),
            Event::Cost(news) => self.cost(news),
            Event::Position(news) => self.position(*news, now_ms),
            Event::Value(news) => {
                let figures = self.figures.entry(news.account).or_default();
                let rows = if news.ledger {
                    &mut figures.ledger
                } else {
                    &mut figures.account
                };
                figures.heard_ms = Some(now_ms);
                rows.insert((news.key, news.currency), news.value);
                self.changed.figures = true;
            }
            Event::AccountResults(account, results) => {
                self.results((account, None), results, now_ms);
            }
            Event::PositionResults(account, conid, results) => {
                self.results((account, Some(conid)), results, now_ms);
            }
        }
    }

    fn results(&mut self, of: Of, results: Results, now_ms: i64) {
        let known = match of.1 {
            None => self.figures.get(&of.0).and_then(|figures| figures.results),
            Some(conid) => self
                .positions
                .get(&(of.0.clone(), conid))
                .and_then(|position| position.results),
        };
        if results.is_blank() && known.is_none_or(|known| !known.is_blank()) {
            self.blanks.entry(of).or_insert((now_ms, results)).1 = results;
            return;
        }
        self.blanks.remove(&of);
        self.set_results(of, results, now_ms);
    }

    fn set_results(&mut self, (account, conid): Of, results: Results, now_ms: i64) {
        let Some(conid) = conid else {
            let figures = self.figures.entry(account).or_default();
            figures.results = Some(results);
            figures.results_ms = Some(now_ms);
            figures.results_ended = false;
            self.changed.figures = true;
            return;
        };
        if let Some(position) = self.positions.get_mut(&(account, conid)) {
            position.results = Some(results);
            position.results_ms = Some(now_ms);
            position.results_ended = false;
            self.changed.positions = true;
        }
    }

    /// Believes the zeros that nothing has come after.
    pub fn believe_blanks(&mut self, now_ms: i64) {
        let stood: Vec<Of> = self
            .blanks
            .iter()
            .filter(|(_, (since, _))| now_ms - since >= BLANK_STANDS_MS)
            .map(|(of, _)| of.clone())
            .collect();
        for of in stood {
            if let Some((_, results)) = self.blanks.remove(&of) {
                self.set_results(of, results, now_ms);
            }
        }
    }

    /// Discard unconfirmed zeros. Until a new result arrives, keep the last one as a snapshot.
    pub fn results_ended(&mut self, account: &AccountId, conid: Option<i32>) {
        self.blanks.remove(&(account.clone(), conid));
        if let Some(conid) = conid {
            if let Some(position) = self.positions.get_mut(&(account.clone(), conid))
                && position.results.is_some()
                && !position.results_ended
            {
                position.results_ended = true;
                self.changed.positions = true;
            }
        } else if let Some(figures) = self.figures.get_mut(account)
            && figures.results.is_some()
            && !figures.results_ended
        {
            figures.results_ended = true;
            self.changed.figures = true;
        }
    }

    /// Lets go of the positions that were closed on a day that is over.
    pub fn forget_closed(&mut self, now_ms: i64) {
        if self.positions.values().all(|held| held.closed_ms.is_none()) {
            return;
        }
        let today = day(now_ms);
        let before = self.positions.len();
        self.positions
            .retain(|_, held| held.closed_ms.is_none_or(|at| day(at) == today));
        self.changed.positions |= self.positions.len() != before;
    }

    /// The whole answer to a question for the open orders, asked at `mark`.
    pub fn open_listed(&mut self, rows: Vec<OrderNews>, mark: Mark, now_ms: i64) {
        for held in &mut self.orders {
            held.unlisted =
                held.order.is_open() && held.touched <= mark.0 && find(&rows, held).is_none();
        }
        for row in rows {
            self.order(row, Row::Open, Some(mark), now_ms);
        }
    }

    /// The whole answer to a question for the completed orders. An open order that is in neither
    /// list is not taken for finished: nobody has said what became of it.
    pub fn completed_listed(&mut self, rows: Vec<OrderNews>, mark: Mark, now_ms: i64) {
        for row in rows {
            self.order(row, Row::Completed, Some(mark), now_ms);
        }
        for held in &mut self.orders {
            let doubt = held.unlisted && held.order.is_open();
            if held.order.in_doubt != doubt {
                held.order.in_doubt = doubt;
                self.changed.orders = true;
            }
        }
    }

    fn order(&mut self, news: OrderNews, row: Row, asked: Option<Mark>, now_ms: i64) {
        let filled = news.filled.unwrap_or(0.0);
        let Some(at) = self
            .orders
            .iter()
            .position(|held| is_same(&held.order.news, &news))
        else {
            let filled = filled.max(self.executed(&news));
            self.orders.push(Held {
                seen_open: news.status.is_open(),
                order: Order {
                    origin: Origin::default(),
                    news,
                    filled,
                    in_doubt: false,
                    heard_ms: now_ms,
                },
                touched: self.clock,
                unlisted: false,
            });
            self.changed.orders = true;
            return;
        };
        let executed = self.executed(&news);
        let held = &mut self.orders[at];
        let before = held.order.clone();
        let old_answer = asked.is_some_and(|mark| held.touched > mark.0);
        held.order.filled = held.order.filled.max(filled).max(executed);
        if old_answer {
            // Newer news stands; an answer can still know what an event left out.
            match row {
                Row::Open => held.order.news.name_from(&news),
                Row::Completed => held.order.news.complete_from(news),
            }
        } else {
            let kept = std::mem::replace(&mut held.order.news, news);
            held.order.news.status = settled(kept.status, held.order.news.status);
            match row {
                Row::Open => held.order.news.name_from(&kept),
                Row::Completed => held.order.news.complete_from(kept),
            }
            held.order.heard_ms = now_ms;
            if asked.is_none() {
                held.touched = self.clock;
            }
        }
        held.order.in_doubt = false;
        held.unlisted = false;
        held.seen_open |= held.order.is_open();
        self.changed.orders |= held.order.news != before.news
            || held.order.filled != before.filled
            || held.order.in_doubt != before.in_doubt;
    }

    fn status(&mut self, news: StatusNews, now_ms: i64) {
        // An order known only by a status has no instrument to show; the next list brings it whole.
        let Some(held) = self.orders.iter_mut().find(|held| {
            let order = &held.order.news;
            if news.perm_id != 0 && order.perm_id != 0 {
                news.perm_id == order.perm_id
            } else {
                news.order_id != 0
                    && news.order_id == order.order_id
                    && news.client_id == order.client_id
            }
        }) else {
            return;
        };
        let order = &mut held.order;
        order.news.status = settled(order.news.status, news.status);
        order.filled = order.filled.max(news.filled);
        if news.average_fill.is_some() {
            order.news.average_fill = news.average_fill;
        }
        if order.news.perm_id == 0 {
            order.news.perm_id = news.perm_id;
        }
        order.heard_ms = now_ms;
        order.in_doubt = false;
        held.touched = self.clock;
        held.unlisted = false;
        self.changed.orders = true;
    }

    fn execution(&mut self, news: ExecutionNews, now_ms: i64) {
        let key = (news.account.clone(), news.base().to_owned());
        let cost = self.early_costs.remove(&news.exec_id);
        if let Some(known) = self.fills.get_mut(&key) {
            // The same execution again, or an older reading of a corrected one.
            if known.news.revision() >= news.revision() {
                if known.cost.is_none() && known.news.exec_id == news.exec_id && cost.is_some() {
                    known.cost = cost;
                    self.changed.fills = true;
                }
                return;
            }
        }
        let perm_id = news.perm_id;
        self.fills.insert(
            key,
            Fill {
                news,
                cost,
                order_kind: String::new(),
            },
        );
        self.changed.fills = true;
        if perm_id == 0 {
            return;
        }
        if let Some(at) = self
            .orders
            .iter()
            .position(|held| held.order.news.perm_id == perm_id)
        {
            let executed = self.executed(&self.orders[at].order.news);
            let order = &mut self.orders[at].order;
            if executed > order.filled {
                order.filled = executed;
                order.heard_ms = now_ms;
                self.changed.orders = true;
            }
        }
    }

    fn cost(&mut self, news: CostNews) {
        match self
            .fills
            .values_mut()
            .find(|fill| fill.news.exec_id == news.exec_id)
        {
            Some(fill) => {
                if fill.cost.as_ref() != Some(&news) {
                    fill.cost = Some(news);
                    self.changed.fills = true;
                }
            }
            None => {
                self.early_costs.insert(news.exec_id.clone(), news);
            }
        }
    }

    fn position(&mut self, news: PositionNews, now_ms: i64) {
        let key = (news.account.clone(), news.contract.id.conid);
        let is_flat = news.quantity == 0.0;
        match self.positions.get_mut(&key) {
            Some(held) => {
                held.closed_ms = is_flat.then(|| held.closed_ms.unwrap_or(now_ms));
                held.news = news;
            }
            // One that was closed before this connection began is not known to be of today.
            None if is_flat => return,
            None => {
                self.positions.insert(key, Position::new(news));
            }
        }
        self.changed.positions = true;
    }

    /// What the executions say was filled of an order. A combo's own line counts, not its legs.
    fn executed(&self, order: &OrderNews) -> f64 {
        if order.perm_id == 0 {
            return 0.0;
        }
        let combo = order.contract.kind == AssetKind::Combo;
        let sum: f64 = self
            .fills
            .values()
            .map(|fill| &fill.news)
            .filter(|news| {
                news.perm_id == order.perm_id
                    && (news.contract.kind == AssetKind::Combo) == combo
                    && (combo || news.contract.id.is_same(&order.contract.id))
            })
            .map(|news| news.quantity)
            .sum();
        // Fractions of a share are summed as decimals are written, not as binary leaves them.
        (sum * 1e9).round() / 1e9
    }
}

fn day(ms: i64) -> Option<Date> {
    let zone = TimeZone::get(DAY_ZONE).ok()?;
    Some(
        zone.to_datetime(Timestamp::from_millisecond(ms).ok()?)
            .date(),
    )
}

/// The status after `news` when `old` was known.
const fn settled(old: Status, news: Status) -> Status {
    match (old, news) {
        // A fill that crosses a cancellation wins; nothing undoes a fill.
        (Status::Filled, _) => Status::Filled,
        (Status::Cancelled, Status::Filled) => Status::Filled,
        (Status::Cancelled, _) => Status::Cancelled,
        (known, Status::Unknown) => known,
        (_, news) => news,
    }
}

/// `perm_id` is IBKR's one number for an order. Before it is given, the number and the connection
/// that sent it tell it apart; a finished order often comes back with the number 0.
fn is_same(a: &OrderNews, b: &OrderNews) -> bool {
    if a.perm_id != 0 && b.perm_id != 0 {
        a.perm_id == b.perm_id
    } else {
        a.order_id != 0 && a.order_id == b.order_id && a.client_id == b.client_id
    }
}

fn find<'a>(rows: &'a [OrderNews], held: &Held) -> Option<&'a OrderNews> {
    rows.iter().find(|row| is_same(row, &held.order.news))
}

impl OrderNews {
    /// Takes from `other` what an open order never loses: its numbers, and what already became of
    /// it. Anything else that is missing here was taken off the order.
    fn name_from(&mut self, other: &Self) {
        if self.perm_id == 0 {
            self.perm_id = other.perm_id;
        }
        if self.order_id == 0 {
            self.order_id = other.order_id;
            // A finished order comes back with both numbers 0.
            if self.client_id == 0 {
                self.client_id = other.client_id;
            }
        }
        if self.quantity == 0.0 {
            self.quantity = other.quantity;
        }
        self.average_fill = self.average_fill.or(other.average_fill);
        self.completed_ms = self.completed_ms.or(other.completed_ms);
    }

    /// Fills in everything this message leaves out from `other`.
    fn complete_from(&mut self, other: Self) {
        self.name_from(&other);
        let text = |mine: &mut String, theirs: String| {
            if mine.is_empty() {
                *mine = theirs;
            }
        };
        if self.account.is_empty() {
            self.account = other.account;
        }
        if self.contract.id.conid == 0 {
            self.contract = other.contract;
        }
        if self.parent == 0 {
            self.parent = other.parent;
        }
        self.legs = self.legs.max(other.legs);
        self.side = self.side.or(other.side);
        text(&mut self.kind, other.kind);
        text(&mut self.tif, other.tif);
        text(&mut self.good_till, other.good_till);
        text(&mut self.oca_group, other.oca_group);
        text(&mut self.reference, other.reference);
        text(&mut self.submitter, other.submitter);
        text(&mut self.reason, other.reason);
    }
}
