//! Local market data only. The worker pages older prints by sequence, never by
//! second (many trades can have the same time, exchange, price and size).
use crate::model::book::{Contract, Pair, Price, Print, Source, Timed, Trade, valid_price};
use rusqlite::{Connection, Error, Result, TransactionBehavior, params};
use std::path::Path;
use std::sync::Arc;

#[cfg(test)]
mod tests;

const VERSION: i64 = 1;
pub use crate::model::book::HISTORY_PAGE as PAGE;

pub struct History(Connection);

impl History {
    pub fn open(dir: &Path) -> Result<Self> {
        Self::with(Connection::open(dir.join("ibkr-tape.sqlite"))?)
    }

    #[cfg(test)]
    pub fn memory() -> Result<Self> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(db: Connection) -> Result<Self> {
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if !(0..=VERSION).contains(&version) {
            return Err(Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_SCHEMA),
                None,
            ));
        }
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        if version == 0 {
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS prints (
                conid INTEGER, route TEXT, currency TEXT, id INTEGER,
                at INTEGER NOT NULL, price TEXT NOT NULL, size REAL NOT NULL,
                venue TEXT NOT NULL, conditions TEXT NOT NULL,
                unreported INTEGER, past_limit INTEGER, source INTEGER,
                bid TEXT, bid_at INTEGER, ask TEXT, ask_at INTEGER,
                volume REAL, volume_at INTEGER, estimated INTEGER, direction INTEGER,
                PRIMARY KEY(conid, route, currency, id)
            ) WITHOUT ROWID;
            PRAGMA user_version=1;",
            )?;
        }
        Ok(Self(db))
    }

    pub fn newest(&self, c: &Contract) -> Result<u64> {
        newest(&self.0, c)
    }

    /// Commit an entire drain or none of it. Conflicting writers never overwrite a print.
    pub fn append<'a>(
        &mut self,
        c: &Contract,
        rows: impl Iterator<Item = &'a Print>,
    ) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut last = newest(&tx, c)?;
            let mut stmt = tx.prepare_cached(
                "INSERT INTO prints VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )?;
            for row in rows {
                let t = &row.trade;
                if !row.valid() || last.checked_add(1) != Some(row.id) {
                    return Err(Error::InvalidQuery);
                }
                last = row.id;
                stmt.execute(params![
                    c.conid,
                    &*c.exchange,
                    &*c.currency,
                    i64::try_from(row.id).map_err(|_| Error::InvalidQuery)?,
                    t.at,
                    t.price.units().to_string(),
                    t.size,
                    &*t.venue,
                    &*t.conditions,
                    t.unreported,
                    t.past_limit,
                    match t.source {
                        Source::AllLast => 0,
                        Source::RtVolume => 1,
                        Source::Historical => 2,
                    },
                    row.quote.map(|p| p.bid.value.units().to_string()),
                    row.quote.map(|p| p.bid.at),
                    row.quote.map(|p| p.ask.value.units().to_string()),
                    row.quote.map(|p| p.ask.at),
                    row.day_volume.map(|v| v.value),
                    row.day_volume.map(|v| v.at),
                    row.estimated,
                    row.direction as i8
                ])?;
            }
        }
        tx.commit()
    }

    /// Newest first. The last id is the exclusive cursor for the next read.
    pub fn older(&self, c: &Contract, before: u64) -> Result<Vec<Print>> {
        let mut stmt = self.0.prepare_cached(
            "SELECT id,at,price,size,venue,conditions,unreported,past_limit,source,
            bid,bid_at,ask,ask_at,volume,volume_at,estimated,direction FROM prints
            WHERE conid=? AND route=? AND currency=? AND id < ? ORDER BY id DESC LIMIT ?",
        )?;
        if !c.valid() {
            return Err(Error::InvalidQuery);
        }
        let rows = stmt
            .query_map(
                params![
                    c.conid,
                    &*c.exchange,
                    &*c.currency,
                    i64::try_from(before).map_err(|_| Error::InvalidQuery)?,
                    PAGE as i64
                ],
                read,
            )?
            .collect::<Result<Vec<_>>>()?;
        if !Print::page(&rows, before) {
            return Err(Error::InvalidQuery);
        }
        Ok(rows)
    }
}

fn newest(db: &Connection, c: &Contract) -> Result<u64> {
    if !c.valid() {
        return Err(Error::InvalidQuery);
    }
    db.prepare_cached(
        "SELECT coalesce(max(id),0) FROM prints WHERE conid=? AND route=? AND currency=?",
    )?
    .query_row(params![c.conid, &*c.exchange, &*c.currency], read_id)
}

fn read_id(r: &rusqlite::Row<'_>) -> Result<u64> {
    u64::try_from(r.get::<_, i64>(0)?).map_err(|_| Error::InvalidQuery)
}

fn read(r: &rusqlite::Row<'_>) -> Result<Print> {
    let price = |i: usize| -> Result<Price> {
        r.get::<_, String>(i)?
            .parse()
            .ok()
            .map(Price::from_units)
            .filter(|p| valid_price(*p))
            .ok_or(Error::InvalidQuery)
    };
    let flag = |i: usize| -> Result<bool> {
        match r.get::<_, i64>(i)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::InvalidQuery),
        }
    };
    let trade = Trade {
        at: r.get(1)?,
        price: price(2)?,
        size: r.get(3)?,
        venue: Arc::from(r.get::<_, String>(4)?),
        conditions: Arc::from(r.get::<_, String>(5)?),
        unreported: flag(6)?,
        past_limit: flag(7)?,
        source: match r.get::<_, i32>(8)? {
            0 => Source::AllLast,
            1 => Source::RtVolume,
            2 => Source::Historical,
            _ => return Err(Error::InvalidQuery),
        },
    };
    let quote = match (r.get::<_, Option<i64>>(10)?, r.get::<_, Option<i64>>(12)?) {
        (Some(b), Some(a)) => {
            let bid = Timed {
                value: price(9)?,
                at: b,
            };
            let ask = Timed {
                value: price(11)?,
                at: a,
            };
            Some(Pair { bid, ask })
        }
        (None, None)
            if r.get::<_, Option<String>>(9)?.is_none()
                && r.get::<_, Option<String>>(11)?.is_none() =>
        {
            None
        }
        _ => return Err(Error::InvalidQuery),
    };
    let day_volume = match (r.get::<_, Option<f64>>(13)?, r.get::<_, Option<i64>>(14)?) {
        (Some(value), Some(at)) => Some(Timed { value, at }),
        (None, None) => None,
        _ => return Err(Error::InvalidQuery),
    };
    let direction = match r.get::<_, i8>(16)? {
        n @ -1..=1 => n.cmp(&0),
        _ => return Err(Error::InvalidQuery),
    };
    Ok(Print {
        id: read_id(r)?,
        trade,
        quote,
        day_volume,
        estimated: flag(15)?,
        direction,
    })
}
