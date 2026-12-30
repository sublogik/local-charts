//! Reading the trades back. A page of thousands is one light list of row numbers, grouped by day,
//! and the rows themselves are read only as they come into view.

use super::{COLUMNS, read, side_of};
use crate::store::Store;
use crate::trading::ibkr::contract::AssetKind;
use crate::trading::ibkr::standing::{AccountId, Standing};
use crate::trading::ibkr::trade::{Side, Trade};
use rusqlite::types::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

/// A stretch of time, its end not in it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Period {
    pub from_ms: i64,
    pub to_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TradeQuery {
    /// One standing only: live and paper are never read in one go.
    pub standing: Option<Standing>,
    pub accounts: Vec<AccountId>,
    pub period: Period,
    /// Part of an instrument's name.
    pub search: String,
    pub kinds: Vec<AssetKind>,
    /// Only what was no ordinary trade: expiries, exercises, assignments, reinvested dividends.
    pub events: bool,
    /// One line for all trades of an instrument on a day, instead of each.
    pub summed: bool,
    /// One list in this order, with no days, instead of the newest day first. Not with `summed`.
    pub sort: Option<(TradeSort, bool)>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TradeSort {
    Time,
    Instrument,
    Side,
    Account,
    Quantity,
    Price,
    Currency,
    Venue,
    OrderKind,
    Kind,
    Commission,
    Realized,
}

impl TradeSort {
    const fn column(self) -> &'static str {
        match self {
            Self::Time => "time_ms",
            Self::Instrument => "symbol",
            Self::Side => "side",
            Self::Account => "account",
            Self::Quantity => "quantity",
            Self::Price => "price",
            Self::Currency => "currency",
            Self::Venue => "venue",
            Self::OrderKind => "order_kind",
            Self::Kind => "kind",
            Self::Commission => "commission",
            Self::Realized => "realized",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TradeLine {
    One(i64),
    /// An order of several legs: the program's own lines for the whole, and the legs'. A report
    /// has no line for the whole, so the first can be empty.
    Combo {
        whole: Vec<i64>,
        legs: Vec<i64>,
    },
    /// All trades of one instrument in one account on one day.
    Sum(Vec<i64>),
}

/// Amounts are never added across currencies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub trades: usize,
    pub bought: usize,
    pub sold: usize,
    pub realized: BTreeMap<String, f64>,
    pub commission: BTreeMap<String, f64>,
    /// Trades whose cost IBKR has not said yet, so that the sums are not whole.
    pub pending: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TradeDay {
    /// Days since 1970-01-01, in the zone the index was made for; `None` for a sorted list, which
    /// has no days.
    pub day: Option<i64>,
    pub lines: Vec<TradeLine>,
    pub totals: Totals,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TradeIndex {
    /// The newest day first.
    pub days: Vec<TradeDay>,
    pub totals: Totals,
}

struct Light {
    id: i64,
    time_ms: i64,
    perm_id: i64,
    account: String,
    symbol: String,
    whole: bool,
    side: Side,
    currency: String,
    commission: Option<f64>,
    commission_currency: String,
    realized: Option<f64>,
}

impl Store {
    /// The trades `query` asks for, grouped by the day `day_of` puts each time in.
    pub fn trade_index(
        &self,
        query: &TradeQuery,
        day_of: impl Fn(i64) -> i64,
    ) -> rusqlite::Result<TradeIndex> {
        let Some(standing) = query.standing else {
            return Ok(TradeIndex::default());
        };
        if query.accounts.is_empty() {
            return Ok(TradeIndex::default());
        }
        let mut sql = String::from(
            "SELECT id, time_ms, perm_id, account, symbol, kind, side, currency, commission,
                commission_currency, realized
             FROM trade_execution
             WHERE standing = ? AND is_current AND time_ms >= ? AND time_ms < ? AND account IN (",
        );
        let mut values = vec![
            Value::from(standing.key().to_owned()),
            Value::from(query.period.from_ms),
            Value::from(query.period.to_ms),
        ];
        let marks = |count: usize| vec!["?"; count].join(",");
        sql.push_str(&marks(query.accounts.len()));
        sql.push(')');
        values.extend(
            query
                .accounts
                .iter()
                .map(|account| Value::from(account.number().to_owned())),
        );
        if !query.kinds.is_empty() {
            // The lines of a combo belong to it whatever their own kind.
            sql.push_str(&format!(" AND kind IN ({})", marks(query.kinds.len())));
            values.extend(
                query
                    .kinds
                    .iter()
                    .map(|kind| Value::from(kind.code().to_owned())),
            );
        }
        if query.events {
            sql.push_str(" AND occasion <> '\"Trade\"'");
        }
        let search = query.search.trim();
        if !search.is_empty() {
            sql.push_str(" AND symbol LIKE ? ESCAPE '\\'");
            let escaped = search
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            values.push(Value::from(format!("%{escaped}%")));
        }
        let sort = query.sort.filter(|_| !query.summed);
        sql.push_str(" ORDER BY ");
        if let Some((by, ascending)) = sort {
            // What is not known comes last either way.
            let column = by.column();
            let order = if ascending { "ASC" } else { "DESC" };
            sql.push_str(&format!("{column} IS NULL, {column} {order}, "));
        }
        sql.push_str("time_ms DESC, id DESC");
        let mut statement = self.connection.prepare(&sql)?;
        let rows = statement.query_map(rusqlite::params_from_iter(values), |row| {
            Ok(Light {
                id: row.get(0)?,
                time_ms: row.get(1)?,
                perm_id: row.get(2)?,
                account: row.get(3)?,
                symbol: row.get(4)?,
                whole: row.get_ref(5)?.as_str()? == AssetKind::Combo.code(),
                side: side_of(row.get_ref(6)?.as_str()?),
                currency: row.get(7)?,
                commission: row.get(8)?,
                commission_currency: row.get(9)?,
                realized: row.get(10)?,
            })
        })?;
        let mut index = TradeIndex::default();
        let mut day: Vec<Light> = Vec::new();
        let mut current = None;
        for row in rows {
            let row = row?;
            let its = sort.is_none().then(|| day_of(row.time_ms));
            if current != Some(its) {
                close_day(&mut index, current, &mut day, query.summed);
                current = Some(its);
            }
            day.push(row);
        }
        close_day(&mut index, current, &mut day, query.summed);
        Ok(index)
    }

    /// The trades with these row numbers, in no particular order.
    pub fn trades_by_id(&self, ids: &[i64]) -> rusqlite::Result<HashMap<i64, Trade>> {
        let mut found = HashMap::new();
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM trade_execution WHERE id = ?1"
        ))?;
        for id in ids {
            let mut rows = statement.query([id])?;
            if let Some(row) = rows.next()? {
                found.insert(*id, read(row, 0)?);
            }
        }
        Ok(found)
    }
}

fn close_day(
    index: &mut TradeIndex,
    day: Option<Option<i64>>,
    rows: &mut Vec<Light>,
    summed: bool,
) {
    let rows = std::mem::take(rows);
    let Some(day) = day else { return };
    let combos = combos(&rows);
    let mut totals = Totals::default();
    let mut lines: Vec<TradeLine> = Vec::new();
    // Where the line of an order or an instrument is.
    let mut line_of: HashMap<(String, String), usize> = HashMap::new();
    for row in &rows {
        // A combo's own line has neither cost nor result: its legs do.
        if !row.whole {
            if let Some(realized) = row.realized {
                *totals.realized.entry(row.currency.clone()).or_default() += realized;
            }
            match row.commission {
                Some(commission) => {
                    *totals
                        .commission
                        .entry(row.commission_currency.clone())
                        .or_default() += commission;
                }
                None => totals.pending += 1,
            }
        }
        let in_combo = combos.contains(&row.perm_id);
        let key = if in_combo {
            (row.account.clone(), row.perm_id.to_string())
        } else if summed {
            (row.account.clone(), format!("s{}", row.symbol))
        } else {
            (row.account.clone(), format!("i{}", row.id))
        };
        let is_new = !line_of.contains_key(&key);
        // A combo counts once, by the side of its own line where there is one.
        if !in_combo || is_new {
            totals.trades += 1;
            match row.side {
                Side::Buy => totals.bought += 1,
                Side::Sell => totals.sold += 1,
            }
        }
        let at = *line_of.entry(key).or_insert_with(|| {
            lines.push(if in_combo {
                TradeLine::Combo {
                    whole: Vec::new(),
                    legs: Vec::new(),
                }
            } else if summed {
                TradeLine::Sum(Vec::new())
            } else {
                TradeLine::One(row.id)
            });
            lines.len() - 1
        });
        match &mut lines[at] {
            TradeLine::Combo { whole, .. } if row.whole => whole.push(row.id),
            TradeLine::Combo { legs, .. } => legs.push(row.id),
            TradeLine::Sum(ids) => ids.push(row.id),
            TradeLine::One(_) => {}
        }
    }
    index.totals.add(&totals);
    index.days.push(TradeDay { day, lines, totals });
}

/// The orders of several legs among a day's rows: those with a line for the whole, and those whose
/// rows name more than one instrument.
fn combos(rows: &[Light]) -> HashSet<i64> {
    let mut first: HashMap<i64, &str> = HashMap::new();
    let mut found = HashSet::new();
    for row in rows.iter().filter(|row| row.perm_id != 0) {
        if row.whole || *first.entry(row.perm_id).or_insert(&row.symbol) != row.symbol {
            found.insert(row.perm_id);
        }
    }
    found
}

impl Totals {
    fn add(&mut self, other: &Self) {
        self.trades += other.trades;
        self.bought += other.bought;
        self.sold += other.sold;
        self.pending += other.pending;
        for (sums, more) in [
            (&mut self.realized, &other.realized),
            (&mut self.commission, &other.commission),
        ] {
            for (currency, amount) in more {
                *sums.entry(currency.clone()).or_default() += amount;
            }
        }
    }
}
