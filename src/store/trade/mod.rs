//! The trades of the person's IBKR accounts, kept from the first day they were seen. Today's come
//! from the signed-in program, older ones from Flex reports, and the same execution from both is one
//! row: the key is live or paper, the account, and the execution id without its revision. A
//! corrected execution comes again with a higher revision; it stands in front and the earlier one is
//! kept behind it.
//!
//! Live and paper rows are never read together: every question names one account and its standing.

mod query;
#[cfg(test)]
mod tests;

pub use query::{Period, Totals, TradeIndex, TradeLine, TradeQuery, TradeSort};

use crate::store::Store;
use crate::trading::ibkr::contract::{AssetKind, Contract};
use crate::trading::ibkr::flex::Covered;
use crate::trading::ibkr::gap::LastLook;
use crate::trading::ibkr::standing::{AccountId, Standing, Standings};
use crate::trading::ibkr::trade::{Origin, Side, Source, Trade};
use rusqlite::{OptionalExtension, Row, params};
use std::collections::BTreeMap;

/// What the person said of each account. On this computer only: an answer belongs to the program
/// it was checked against.
const KEY_STANDINGS: &str = "ibkr.accountStandings";
const KEY_UNWATCHED: &str = "ibkr.unwatched";
const KEY_LAST_LOOKS: &str = "ibkr.lastLooks";

/// How many stored trades changed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Written {
    pub new: usize,
    pub completed: usize,
}

impl Store {
    pub(in crate::store) fn create_trade_schema(&self) -> rusqlite::Result<()> {
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS trade_execution (
                id INTEGER PRIMARY KEY,
                standing TEXT NOT NULL,
                account TEXT NOT NULL,
                base TEXT NOT NULL,
                revision INTEGER NOT NULL,
                is_current INTEGER NOT NULL,
                source TEXT NOT NULL,
                time_ms INTEGER NOT NULL,
                perm_id INTEGER NOT NULL,
                symbol TEXT NOT NULL,
                kind TEXT NOT NULL,
                side TEXT NOT NULL,
                quantity REAL NOT NULL,
                price REAL NOT NULL,
                currency TEXT NOT NULL,
                commission REAL,
                commission_currency TEXT NOT NULL,
                realized REAL,
                occasion TEXT NOT NULL,
                order_kind TEXT NOT NULL,
                venue TEXT NOT NULL,
                origin INTEGER,
                contract TEXT NOT NULL,
                UNIQUE (standing, account, base, revision)
            );
            CREATE INDEX IF NOT EXISTS trade_execution_by_time
                ON trade_execution (standing, account, is_current, time_ms);
            CREATE TABLE IF NOT EXISTS trade_covered (
                standing TEXT NOT NULL,
                account TEXT NOT NULL,
                from_ms INTEGER NOT NULL,
                to_ms INTEGER NOT NULL,
                UNIQUE (standing, account, from_ms, to_ms)
            );",
        )
    }

    /// Writes trades down. One that is there is only completed: a figure that is known is never
    /// replaced by a missing one, and a report never moves the time the program itself gave.
    pub fn record_trades(&self, trades: &[Trade]) -> rusqlite::Result<Written> {
        self.in_transaction(|| {
            let tx = &self.connection;
            let mut written = Written::default();
            for trade in trades {
                let known: Option<(i64, Trade)> = tx
                    .prepare_cached(&format!(
                        "SELECT id, {COLUMNS} FROM trade_execution
                         WHERE standing = ?1 AND account = ?2 AND base = ?3 AND revision = ?4"
                    ))?
                    .query_row(
                        params![
                            trade.standing.key(),
                            trade.account.number(),
                            trade.base,
                            trade.revision
                        ],
                        |row| Ok((row.get(0)?, read(row, 1)?)),
                    )
                    .optional()?;
                match known {
                    Some((id, known)) => {
                        let whole = completed(&known, trade);
                        if whole != known {
                            update(tx, id, &whole)?;
                            written.completed += 1;
                        }
                    }
                    None => {
                        insert(tx, trade)?;
                        written.new += 1;
                        // The newest reading stands in front, whichever came first.
                        tx.prepare_cached(
                            "UPDATE trade_execution SET is_current =
                                revision = (SELECT MAX(revision) FROM trade_execution
                                    WHERE standing = ?1 AND account = ?2 AND base = ?3)
                             WHERE standing = ?1 AND account = ?2 AND base = ?3",
                        )?
                        .execute(params![
                            trade.standing.key(),
                            trade.account.number(),
                            trade.base
                        ])?;
                    }
                }
            }
            Ok(written)
        })
    }

    /// Notes the days a report covered, so that a gap in them is known to be closed.
    pub fn record_covered(
        &self,
        covered: &[Covered],
        standings: &Standings,
    ) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            let tx = &self.connection;
            for part in covered {
                let Some(standing) = standings.of(&part.account) else {
                    continue;
                };
                tx.execute(
                    "INSERT OR IGNORE INTO trade_covered (standing, account, from_ms, to_ms)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![
                        standing.key(),
                        part.account.number(),
                        part.from_ms,
                        part.to_ms
                    ],
                )?;
            }
            Ok(())
        })
    }

    /// Whether Flex reports together cover every moment between the two times.
    pub fn is_covered(
        &self,
        account: &AccountId,
        standing: Standing,
        from_ms: i64,
        to_ms: i64,
    ) -> rusqlite::Result<bool> {
        let mut parts = self.connection.prepare(
            "SELECT from_ms, to_ms FROM trade_covered
             WHERE standing = ?1 AND account = ?2 ORDER BY from_ms",
        )?;
        let mut reached = from_ms;
        for part in parts.query_map(params![standing.key(), account.number()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })? {
            let (from, to) = part?;
            if from <= reached {
                reached = reached.max(to);
            }
        }
        Ok(reached >= to_ms)
    }

    /// The number of the newest trade written down.
    pub fn last_trade(&self) -> rusqlite::Result<i64> {
        self.connection.query_row(
            "SELECT COALESCE(MAX(id), 0) FROM trade_execution",
            [],
            |row| row.get(0),
        )
    }

    /// The trades of one account written down after the trade numbered `after` and done after
    /// `since_ms`, as they stand now. One that was known by then and has only been corrected since
    /// is not among them.
    pub fn trades_since(
        &self,
        account: &AccountId,
        standing: Standing,
        after: i64,
        since_ms: i64,
    ) -> rusqlite::Result<Vec<Trade>> {
        self.connection
            .prepare(&format!(
                "SELECT {COLUMNS} FROM trade_execution AS new
                 WHERE standing = ?1 AND account = ?2 AND is_current AND id > ?3 AND time_ms > ?4
                    AND NOT EXISTS (SELECT 1 FROM trade_execution AS old
                        WHERE old.standing = new.standing AND old.account = new.account
                            AND old.base = new.base AND old.id <= ?3)
                 ORDER BY time_ms"
            ))?
            .query_map(
                params![standing.key(), account.number(), after, since_ms],
                |row| read(row, 0),
            )?
            .collect()
    }

    pub fn account_standings(&self) -> rusqlite::Result<Standings> {
        Ok(self.setting_strict(KEY_STANDINGS)?.unwrap_or_default())
    }

    /// Writes what the person said of `account`. When they had said the other thing before, its
    /// trades and covered days were filed wrong and move with it.
    pub fn set_account_standing(
        &self,
        account: &AccountId,
        standing: Standing,
    ) -> rusqlite::Result<Standings> {
        let mut standings = self.account_standings()?;
        standings.set(account.clone(), standing);
        self.in_transaction::<_, rusqlite::Error>(|| {
            let tx = &self.connection;
            let value = serde_json::to_string(&standings).map_err(crate::store::undecodable)?;
            tx.execute(
                "INSERT INTO setting (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![KEY_STANDINGS, value],
            )?;
            for table in ["trade_execution", "trade_covered"] {
                tx.execute(
                    &format!(
                        "UPDATE OR REPLACE {table} SET standing = ?1
                         WHERE account = ?2 AND standing <> ?1"
                    ),
                    params![standing.key(), account.number()],
                )?;
            }
            Ok(())
        })?;
        Ok(standings)
    }

    /// The stretches of time nobody watched `account` in, and whose trades the program no longer
    /// had: they may be missing until a report covers them.
    pub fn unwatched(&self, account: &AccountId) -> rusqlite::Result<Vec<(i64, i64)>> {
        let all: Option<BTreeMap<AccountId, Vec<(i64, i64)>>> =
            self.setting_strict(KEY_UNWATCHED)?;
        Ok(all
            .and_then(|mut all| all.remove(account))
            .unwrap_or_default())
    }

    pub fn set_unwatched(
        &self,
        account: &AccountId,
        stretches: Vec<(i64, i64)>,
    ) -> rusqlite::Result<()> {
        let mut all: BTreeMap<AccountId, Vec<(i64, i64)>> =
            self.setting_strict(KEY_UNWATCHED)?.unwrap_or_default();
        all.insert(account.clone(), stretches);
        self.set_setting(KEY_UNWATCHED, &all)
    }

    pub fn last_look(&self, account: &AccountId) -> rusqlite::Result<Option<LastLook>> {
        let looks: Option<BTreeMap<AccountId, LastLook>> = self.setting_strict(KEY_LAST_LOOKS)?;
        Ok(looks.and_then(|mut looks| looks.remove(account)))
    }

    pub fn set_last_look(&self, account: &AccountId, look: &LastLook) -> rusqlite::Result<()> {
        let mut looks: BTreeMap<AccountId, LastLook> =
            self.setting_strict(KEY_LAST_LOOKS)?.unwrap_or_default();
        looks.insert(account.clone(), look.clone());
        self.set_setting(KEY_LAST_LOOKS, &looks)
    }
}

const COLUMNS: &str = "standing, account, base, revision, source, time_ms, perm_id, side, \
     quantity, price, commission, commission_currency, realized, occasion, order_kind, venue, \
     origin, contract";

/// Reads [`COLUMNS`] from column `at` on.
fn read(row: &Row, at: usize) -> rusqlite::Result<Trade> {
    let text = |n: usize| row.get::<_, String>(at + n);
    Ok(Trade {
        standing: if text(0)? == Standing::Live.key() {
            Standing::Live
        } else {
            Standing::Paper
        },
        account: AccountId::new(&text(1)?),
        base: text(2)?,
        revision: row.get(at + 3)?,
        source: if text(4)? == "flex" {
            Source::Flex
        } else {
            Source::Gateway
        },
        time_ms: row.get(at + 5)?,
        perm_id: row.get(at + 6)?,
        side: side_of(&text(7)?),
        quantity: row.get(at + 8)?,
        price: row.get(at + 9)?,
        commission: row.get(at + 10)?,
        commission_currency: text(11)?,
        realized: row.get(at + 12)?,
        occasion: serde_json::from_str(&text(13)?).unwrap_or_default(),
        order_kind: text(14)?,
        venue: text(15)?,
        origin: origin_of(row.get(at + 16)?),
        contract: serde_json::from_str::<Contract>(&text(17)?)
            .map_err(crate::store::undecodable)?,
    })
}

fn side_of(text: &str) -> Side {
    if text == "sell" {
        Side::Sell
    } else {
        Side::Buy
    }
}

const fn side_key(side: Side) -> &'static str {
    match side {
        Side::Buy => "buy",
        Side::Sell => "sell",
    }
}

fn origin_of(client: Option<i32>) -> Origin {
    client.map_or(Origin::Unknown, Origin::of)
}

const fn origin_key(origin: Origin) -> Option<i32> {
    match origin {
        Origin::Unknown => None,
        Origin::Ibkr => Some(0),
        Origin::LocalCharts => Some(crate::trading::ibkr::event::TRADING_CLIENT),
        Origin::Program(client) => Some(client),
    }
}

/// `known` with what only `news` says.
fn completed(known: &Trade, news: &Trade) -> Trade {
    let mut whole = known.clone();
    // The program's own word about a cost can still change on the day; a report's is final.
    whole.commission = news.commission.or(known.commission);
    if news.commission.is_some() {
        whole.commission_currency = news.commission_currency.clone();
    }
    whole.realized = news.realized.or(known.realized);
    if whole.order_kind.is_empty() {
        whole.order_kind = news.order_kind.clone();
    }
    if whole.venue.is_empty() {
        whole.venue = news.venue.clone();
    }
    if whole.perm_id == 0 {
        whole.perm_id = news.perm_id;
    }
    if whole.origin == Origin::Unknown {
        whole.origin = news.origin;
    }
    if whole.occasion == Default::default() {
        whole.occasion = news.occasion;
    }
    if whole.contract.kind == AssetKind::Other {
        whole.contract = news.contract.clone();
    }
    // From here on the program's own reading stands, whichever came first.
    if whole.source == Source::Flex && news.source == Source::Gateway {
        whole.source = Source::Gateway;
        whole.time_ms = news.time_ms;
    }
    // A report has the last word on the cost: today's figures do not come again after it.
    if known.source == Source::Flex || news.source == Source::Flex {
        let report = if news.source == Source::Flex {
            news
        } else {
            known
        };
        whole.commission = report.commission.or(whole.commission);
        whole.realized = report.realized.or(whole.realized);
    }
    whole
}

fn write(trade: &Trade) -> rusqlite::Result<(String, String)> {
    Ok((
        serde_json::to_string(&trade.occasion).map_err(crate::store::undecodable)?,
        serde_json::to_string(&trade.contract).map_err(crate::store::undecodable)?,
    ))
}

const fn source_key(source: Source) -> &'static str {
    match source {
        Source::Gateway => "gateway",
        Source::Flex => "flex",
    }
}

fn insert(tx: &rusqlite::Connection, trade: &Trade) -> rusqlite::Result<()> {
    let (occasion, contract) = write(trade)?;
    tx.prepare_cached(
        "INSERT INTO trade_execution (standing, account, base, revision, is_current, source,
            time_ms, perm_id, symbol, kind, side, quantity, price, currency, commission,
            commission_currency, realized, occasion, order_kind, venue, origin, contract)
         VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
            ?18, ?19, ?20, ?21)",
    )?
    .execute(params![
        trade.standing.key(),
        trade.account.number(),
        trade.base,
        trade.revision,
        source_key(trade.source),
        trade.time_ms,
        trade.perm_id,
        trade.contract.name(),
        trade.contract.kind.code(),
        side_key(trade.side),
        trade.quantity,
        trade.price,
        trade.contract.id.currency,
        trade.commission,
        trade.commission_currency,
        trade.realized,
        occasion,
        trade.order_kind,
        trade.venue,
        origin_key(trade.origin),
        contract,
    ])?;
    Ok(())
}

fn update(tx: &rusqlite::Connection, id: i64, trade: &Trade) -> rusqlite::Result<()> {
    let (occasion, contract) = write(trade)?;
    tx.prepare_cached(
        "UPDATE trade_execution SET source = ?2, time_ms = ?3, perm_id = ?4, symbol = ?5,
            kind = ?6, commission = ?7, commission_currency = ?8, realized = ?9, occasion = ?10,
            order_kind = ?11, venue = ?12, origin = ?13, contract = ?14
         WHERE id = ?1",
    )?
    .execute(params![
        id,
        source_key(trade.source),
        trade.time_ms,
        trade.perm_id,
        trade.contract.name(),
        trade.contract.kind.code(),
        trade.commission,
        trade.commission_currency,
        trade.realized,
        occasion,
        trade.order_kind,
        trade.venue,
        origin_key(trade.origin),
        contract,
    ])?;
    Ok(())
}
