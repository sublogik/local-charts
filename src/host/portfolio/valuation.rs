//! What a selection of portfolios is worth, worked out again only when something it depends on
//! changes. A card and the Portfolio tab ask on every frame; replaying the ledger for each of them
//! reads every transaction.
//!
//! Every input is compared:
//! - the ledger, and its projection (converted transactions, prices, daily history), by identity.
//!   Both are immutable once shared, and what was compared is kept, so that another can never
//!   take its place in memory;
//! - the portfolios in scope;
//! - the clock, which makes a price stale and moves a point out of a range: an answer names the
//!   [`Span`] of time it holds for.
//!
//! Text depends on the language and on the privacy switch, so none is kept here: an error is kept
//! as the error, and the caller words it.

use crate::model::portfolio::accounting::{
    ClosedPosition, Positions, net_contributions, positions, stale_from,
};
use crate::model::portfolio::ledger::PortfolioLedger;
use crate::model::portfolio::statistics::PortfolioHistoryRange;
use crate::model::portfolio::{
    PortfolioError, PortfolioHolding, PortfolioSnapshot, PortfolioTransaction,
};
use crate::service::portfolio::quotes::PortfolioProjection;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

/// The stretch of time around a moment in which nothing the clock decides changes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    from: i64,
    /// The first moment after it.
    until: i64,
}

impl Span {
    /// Around `now`, for an answer that is another one from each of `changes` on.
    fn around(now: i64, changes: impl Iterator<Item = i64>) -> Self {
        changes.fold(
            Self {
                from: i64::MIN,
                until: i64::MAX,
            },
            |span, at| {
                if at <= now {
                    Self {
                        from: span.from.max(at),
                        ..span
                    }
                } else {
                    Self {
                        until: span.until.min(at),
                        ..span
                    }
                }
            },
        )
    }

    /// Whether `now` is in it. A clock set back leaves it as one that moved on does.
    fn holds(self, now: i64) -> bool {
        self.from <= now && now < self.until
    }
}

/// What the transactions of a selection add up to before any price.
struct Account {
    transactions: Arc<Vec<PortfolioTransaction>>,
    positions: Result<Positions, PortfolioError>,
    net_contributions: f64,
    first_acquired: OnceLock<HashMap<String, i64>>,
}

/// A selection of portfolios at the prices of one projection.
pub struct Valuation {
    account: Arc<Account>,
    pub holdings: Arc<Vec<PortfolioHolding>>,
    /// The value of the holdings that have a price.
    pub total_value: f64,
}

impl Valuation {
    /// The selection's transactions: in the reporting currency once a projection is there, as they
    /// were entered before.
    pub fn transactions(&self) -> &Arc<Vec<PortfolioTransaction>> {
        &self.account.transactions
    }

    /// The positions closed completely.
    pub fn closed(&self) -> &[ClosedPosition] {
        self.account
            .positions
            .as_ref()
            .map_or(&[], |positions| positions.closed())
    }

    /// Why the ledger cannot be replayed; there are no holdings then.
    pub fn error(&self) -> Option<&PortfolioError> {
        self.account.positions.as_ref().err()
    }

    /// Money put in less money taken out, to today.
    pub fn net_contributions(&self) -> f64 {
        self.account.net_contributions
    }

    /// When each asset was first acquired, by its key.
    pub fn first_acquired(&self) -> &HashMap<String, i64> {
        self.account.first_acquired.get_or_init(|| {
            let mut first: HashMap<String, i64> = HashMap::new();
            for transaction in self
                .transactions()
                .iter()
                .filter(|transaction| transaction.kind.adds_quantity())
            {
                match first.get_mut(&transaction.asset.key) {
                    Some(earliest) => *earliest = (*earliest).min(transaction.timestamp),
                    None => {
                        first.insert(transaction.asset.key.clone(), transaction.timestamp);
                    }
                }
            }
            first
        })
    }
}

/// The last valuation asked for. One per card and per tab, so it holds one ledger at most.
#[derive(Default)]
pub struct ValuationMemo {
    /// The transactions as entered, for the frames before the first projection.
    entered: Option<(Arc<PortfolioLedger>, Arc<Vec<PortfolioTransaction>>)>,
    account: Option<Arc<Account>>,
    scope: HashSet<u64>,
    valued: Option<Valued>,
}

struct Valued {
    projection: Option<Arc<PortfolioProjection>>,
    span: Span,
    valuation: Arc<Valuation>,
}

impl ValuationMemo {
    /// The portfolios `scope` of `ledger` at `now_ms`, at the prices of `projection`, which is of
    /// that ledger and scope.
    pub fn get(
        &mut self,
        ledger: &Arc<PortfolioLedger>,
        projection: Option<&Arc<PortfolioProjection>>,
        scope: &HashSet<u64>,
        now_ms: i64,
    ) -> Arc<Valuation> {
        if self.scope != *scope {
            *self = Self {
                scope: scope.clone(),
                ..Self::default()
            };
        }
        let transactions = match projection {
            Some(projection) => {
                self.entered = None;
                Arc::clone(&projection.transactions)
            }
            None => self.entered(ledger),
        };
        let account = self.account(transactions);
        if let Some(held) = &self.valued
            && Arc::ptr_eq(&held.valuation.account, &account)
            && same(held.projection.as_ref(), projection)
            && held.span.holds(now_ms)
        {
            return Arc::clone(&held.valuation);
        }

        let unpriced = HashMap::new();
        let quotes = projection.map_or(&unpriced, |projection| &projection.quotes);
        let holdings = account
            .positions
            .as_ref()
            .map_or_else(|_| Vec::new(), |held| held.holdings(quotes, now_ms));
        let valuation = Arc::new(Valuation {
            account,
            total_value: holdings
                .iter()
                .filter_map(|holding| holding.current_value)
                .sum(),
            holdings: Arc::new(holdings),
        });
        self.valued = Some(Valued {
            projection: projection.cloned(),
            span: Span::around(now_ms, quotes.values().map(stale_from)),
            valuation: Arc::clone(&valuation),
        });
        valuation
    }

    /// The last answer.
    #[cfg(test)]
    pub(crate) fn last(&self) -> Option<&Valuation> {
        Some(&self.valued.as_ref()?.valuation)
    }

    fn entered(&mut self, ledger: &Arc<PortfolioLedger>) -> Arc<Vec<PortfolioTransaction>> {
        if let Some((of, transactions)) = &self.entered
            && Arc::ptr_eq(of, ledger)
        {
            return Arc::clone(transactions);
        }
        let transactions: Arc<Vec<PortfolioTransaction>> = Arc::new(
            ledger
                .snapshot()
                .transactions
                .iter()
                .filter(|transaction| self.scope.contains(&transaction.portfolio_id))
                .cloned()
                .collect(),
        );
        self.entered = Some((Arc::clone(ledger), Arc::clone(&transactions)));
        transactions
    }

    fn account(&mut self, transactions: Arc<Vec<PortfolioTransaction>>) -> Arc<Account> {
        if let Some(account) = &self.account
            && Arc::ptr_eq(&account.transactions, &transactions)
        {
            return Arc::clone(account);
        }
        let account = Arc::new(Account {
            positions: positions(&transactions, &self.scope, None),
            net_contributions: net_contributions(&transactions, &self.scope, None),
            transactions,
            first_acquired: OnceLock::new(),
        });
        self.account = Some(Arc::clone(&account));
        account
    }
}

/// The daily history of the last projection inside a range.
#[derive(Default)]
pub struct RangeMemo {
    held: Option<Ranged>,
}

struct Ranged {
    projection: Arc<PortfolioProjection>,
    range: PortfolioHistoryRange,
    span: Span,
    points: Arc<Vec<PortfolioSnapshot>>,
}

impl RangeMemo {
    /// The points of `projection` inside `range` at `now_ms`; none before the first projection.
    pub fn get(
        &mut self,
        projection: Option<&Arc<PortfolioProjection>>,
        range: PortfolioHistoryRange,
        now_ms: i64,
    ) -> Arc<Vec<PortfolioSnapshot>> {
        let Some(projection) = projection else {
            self.held = None;
            return Arc::default();
        };
        if let Some(held) = &self.held
            && Arc::ptr_eq(&held.projection, projection)
            && held.range == range
            && held.span.holds(now_ms)
        {
            return Arc::clone(&held.points);
        }
        let points = Arc::new(range.filter(&projection.history, now_ms));
        let leaves = |duration: i64| {
            projection
                .history
                .iter()
                // A point is in the range up to `duration` after it, that moment included.
                .map(move |point| point.timestamp.saturating_add(duration).saturating_add(1))
        };
        self.held = Some(Ranged {
            projection: Arc::clone(projection),
            range,
            span: Span::around(now_ms, range.duration_ms().into_iter().flat_map(leaves)),
            points: Arc::clone(&points),
        });
        points
    }
}

fn same<T>(a: Option<&Arc<T>>, b: Option<&Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}
