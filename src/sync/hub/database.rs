//! The hub owns only the hub_* tables. An older application can continue to
//! read and write its profile. No changes to its user_version or sync tables.
//!
//! A backup can be just one commit behind, including a deletion or a revoked
//! pairing no client has seen yet. Keep one independent receipt beside the DB.
//! While a commit is in doubt either side of that exact commit can reopen.
//! Never acknowledge the commit before retiring the old side of the receipt.

use super::{Fault, Id, Result, random};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS hub_state(
    id INTEGER PRIMARY KEY CHECK(id=1),
    version INTEGER NOT NULL,
    workspace BLOB NOT NULL CHECK(length(workspace)=16),
    stamp BLOB NOT NULL CHECK(length(stamp)=16),
    head INTEGER NOT NULL DEFAULT 0 CHECK(head>=0),
    floor INTEGER NOT NULL DEFAULT 0 CHECK(floor BETWEEN 0 AND head),
    used INTEGER NOT NULL DEFAULT 0 CHECK(used>=0)
) STRICT;
CREATE TABLE IF NOT EXISTS hub_peer(
    device TEXT PRIMARY KEY,
    phone INTEGER NOT NULL CHECK(phone IN (0,1)),
    incarnation BLOB NOT NULL CHECK(length(incarnation)=16),
    seen INTEGER NOT NULL,
    ack INTEGER NOT NULL DEFAULT 0,
    accepted BLOB,
    offered BLOB,
    review INTEGER NOT NULL DEFAULT 0,
    turn BLOB NOT NULL CHECK(length(turn)=16),
    last_id BLOB,
    request_hash BLOB,
    answer BLOB
) STRICT;
CREATE TABLE IF NOT EXISTS hub_record(
    name TEXT PRIMARY KEY,
    seq INTEGER NOT NULL UNIQUE CHECK(seq>0),
    nonce BLOB NOT NULL CHECK(length(nonce)=16),
    schema INTEGER,
    revision INTEGER,
    origin TEXT,
    modified INTEGER,
    payload BLOB,
    deleted INTEGER,
    size INTEGER NOT NULL CHECK(size>0),
    CHECK((payload IS NULL AND deleted IS NOT NULL AND schema IS NULL
           AND revision IS NULL AND origin IS NULL AND modified IS NULL)
       OR (payload IS NOT NULL AND deleted IS NULL AND schema IS NOT NULL
           AND revision IS NOT NULL AND origin IS NOT NULL AND modified IS NOT NULL))
) STRICT;
CREATE INDEX IF NOT EXISTS hub_deleted ON hub_record(deleted) WHERE deleted IS NOT NULL;
CREATE INDEX IF NOT EXISTS hub_marks ON hub_record(seq) WHERE deleted IS NOT NULL;";

pub(super) struct Database {
    pub(super) main: Connection,
    pub(super) receipt: Option<Connection>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        let mut name = path.as_os_str().to_owned();
        name.push(".hub-receipt");
        let main = Connection::open(path)?;
        // A stand-alone hub starts empty. Return freed pages at commit,
        // including after peers acknowledge a large batch of removals.
        // Leave the vacuum strategy of an existing profile alone.
        if main.pragma_query_value(None, "page_count", |row| row.get::<_, i64>(0))? == 0 {
            main.pragma_update(None, "auto_vacuum", "FULL")?;
        }
        let receipt = Connection::open(Path::new(&name))?;
        // Keep the profile's own journal mode. The receipt is a separate
        // database we own. WAL avoids creating two journals for each change.
        // Both sides of the commit must be durable before replying.
        receipt.pragma_update(None, "journal_mode", "WAL")?;
        // Exactly one row changes twice per durable commit. The default WAL
        // checkpoint interval otherwise retains thousands of old receipts.
        // Checkpoint small batches without weakening either durability barrier.
        receipt.pragma_update(None, "wal_autocheckpoint", 32)?;
        receipt.pragma_update(None, "journal_size_limit", 0)?;
        main.pragma_update(None, "synchronous", "FULL")?;
        receipt.pragma_update(None, "synchronous", "FULL")?;
        receipt.execute_batch(
            "CREATE TABLE IF NOT EXISTS receipt(
                id INTEGER PRIMARY KEY CHECK(id=1), prior BLOB, current BLOB NOT NULL
             ) STRICT;",
        )?;
        let mut db = Self {
            main,
            receipt: Some(receipt),
        };
        db.initialize()?;
        Ok(db)
    }

    #[cfg(test)]
    pub fn memory() -> Result<Self> {
        let mut db = Self {
            main: Connection::open_in_memory()?,
            receipt: None,
        };
        db.initialize()?;
        Ok(db)
    }

    fn initialize(&mut self) -> Result<()> {
        let tx = self
            .main
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = tx.table_exists(None, "hub_state")?;
        if existing {
            let version: i64 =
                tx.query_row("SELECT version FROM hub_state WHERE id=1", [], |r| r.get(0))?;
            if version != 1 {
                return Err(Fault::Newer);
            }
            for table in ["hub_peer", "hub_record"] {
                if !tx.table_exists(None, table)? {
                    return Err(Fault::Storage);
                }
            }
        } else {
            if tx.table_exists(None, "hub_peer")? || tx.table_exists(None, "hub_record")? {
                return Err(Fault::Storage);
            }
            tx.execute_batch(SCHEMA)?;
            tx.execute(
                "INSERT INTO hub_state(id,version,workspace,stamp) VALUES(1,1,?1,?2)",
                params![random()?, random()?],
            )?;
        }
        let stamp = Self::stamp(&tx)?;
        if let Some(receipt) = &self.receipt {
            if !existing {
                // A NULL prior is possible only during the very first creation.
                let created = receipt.execute(
                    "INSERT INTO receipt VALUES(1,NULL,?1)
                     ON CONFLICT(id) DO UPDATE SET current=?1 WHERE prior IS NULL",
                    [stamp],
                )?;
                if created != 1 {
                    return Err(Fault::Restored);
                }
            }
            Self::verify(receipt, stamp)?;
        }
        tx.commit()?;
        if let Some(receipt) = &self.receipt {
            Self::finish(receipt, stamp)?;
        }
        Ok(())
    }

    pub fn identity(&self) -> Result<Id> {
        Ok(self
            .main
            .query_row("SELECT workspace FROM hub_state WHERE id=1", [], |r| {
                r.get(0)
            })?)
    }

    fn stamp(db: &Connection) -> Result<Id> {
        let (stamp, version): (Id, i64) = db
            .prepare_cached("SELECT stamp,version FROM hub_state WHERE id=1")?
            .query_row([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        if version != 1 {
            return Err(Fault::Newer);
        }
        Ok(stamp)
    }

    /// True if a process exited between commit and finish. Reads and
    /// idempotent retries on an already open connection can encounter it too.
    fn verify(receipt: &Connection, stamp: Id) -> Result<bool> {
        receipt
            .prepare_cached(
                "SELECT current=?1 AND prior IS NOT ?1 FROM receipt
             WHERE id=1 AND (current=?1 OR prior=?1)",
            )?
            .query_row([stamp], |r| r.get(0))
            .optional()?
            .ok_or(Fault::Restored)
    }

    fn finish(receipt: &Connection, stamp: Id) -> Result<()> {
        // Another writer could already have advanced the receipt since commit.
        receipt.execute(
            "UPDATE receipt SET prior=?1 WHERE id=1 AND current=?1 AND prior IS NOT ?1",
            [stamp],
        )?;
        Ok(())
    }

    /// Take the write lock before reading tags, membership or space. Even two
    /// processes looking at the same profile cannot both win a comparison.
    pub fn write<T>(&mut self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let tx = self
            .main
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old = Self::stamp(&tx)?;
        if let Some(receipt) = &self.receipt
            && Self::verify(receipt, old)?
        {
            Self::finish(receipt, old)?;
        }
        let before = tx.total_changes();
        let result = f(&tx)?;
        if let Some(receipt) = &self.receipt
            && tx.total_changes() != before
        {
            let next = random()?;
            tx.execute("UPDATE hub_state SET stamp=?1 WHERE id=1", [next])?;
            let prepared = receipt.execute(
                "UPDATE receipt SET prior=?1,current=?2 WHERE id=1 AND (current=?1 OR prior=?1)",
                params![old, next],
            )?;
            if prepared != 1 {
                return Err(Fault::Restored);
            }
            tx.commit()?;
            Self::finish(receipt, next)?;
        } else {
            tx.commit()?;
        }
        Ok(result)
    }
}
