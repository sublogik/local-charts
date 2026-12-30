//! The local order of accepted prices. A same-side move can change which delayed quote
//! counts next. Keep just that observation until the containing alert is checkpointed.
use crate::model::alert::unsaved::{QuotePosition, QuotePositions};
use crate::model::alert::{AlertId, AlertRuntimeHealth};
use crate::store::Store;
use rusqlite::{Result, params};
use std::collections::BTreeSet;

impl Store {
    pub(crate) fn create_alert_quote_schema(&self) -> Result<()> {
        // The table is local to this runtime. A rule document always owns the member
        // ordering. Any replacement (including a list edit) or deletion retires its rows.
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS alert_quote_checkpoint (
                sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                alert_id TEXT NOT NULL,
                member INTEGER NOT NULL CHECK (member >= 0),
                observed INTEGER NOT NULL,
                price REAL NOT NULL,
                fingerprint TEXT NOT NULL,
                UNIQUE (alert_id, member)
            );
            CREATE TRIGGER IF NOT EXISTS alert_quote_updated AFTER UPDATE OF payload ON price_alert
            BEGIN DELETE FROM alert_quote_checkpoint WHERE alert_id = OLD.id; END;
            CREATE TRIGGER IF NOT EXISTS alert_quote_deleted AFTER DELETE ON price_alert
            BEGIN DELETE FROM alert_quote_checkpoint WHERE alert_id = OLD.id; END;
            CREATE TRIGGER IF NOT EXISTS alert_quote_inserted AFTER INSERT ON price_alert
            BEGIN DELETE FROM alert_quote_checkpoint WHERE alert_id = NEW.id; END;",
        )
    }

    /// In the same transaction as the revision check. One row per changed leaf and
    /// worker batch, excluding alerts whose complete documents were just written.
    pub(crate) fn save_alert_quotes(
        &self,
        prices: &QuotePositions,
        deferred: &BTreeSet<AlertId>,
    ) -> Result<()> {
        let mut save = self.connection.prepare_cached(
            "INSERT OR REPLACE INTO alert_quote_checkpoint
                (alert_id, member, observed, price, fingerprint) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        for (&(id, member), quote) in prices {
            if deferred.contains(&id) {
                save.execute(params![
                    id.to_string(),
                    member.map_or(0, |index| index as i64 + 1),
                    quote.at_ms,
                    quote.price,
                    quote.fingerprint,
                ])?;
            }
        }
        Ok(())
    }

    /// A separate sequence keeps fast prices from invalidating the entire alert log.
    /// A document write can retire the newest row and also changes alert.revision.
    pub(super) fn quote_sequence(&self) -> Result<i64> {
        self.connection
            .prepare_cached("SELECT COALESCE(MAX(sequence), 0) FROM alert_quote_checkpoint")?
            .query_row([], |row| row.get(0))
    }

    pub(super) fn alert_prices_after(&self, after: i64) -> Result<QuotePositions> {
        let mut query = self.connection.prepare_cached(
            "SELECT alert_id, member, observed, price, fingerprint
             FROM alert_quote_checkpoint WHERE sequence > ?1",
        )?;
        let mut rows = query.query([after])?;
        let mut positions = QuotePositions::new();
        while let Some(row) = rows.next()? {
            let id = row
                .get::<_, String>(0)?
                .parse()
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            let member = usize::try_from(row.get::<_, i64>(1)?)
                .map_err(|_| rusqlite::Error::InvalidQuery)?
                .checked_sub(1);
            let price = QuotePosition {
                at_ms: row.get(2)?,
                price: row.get(3)?,
                fingerprint: row.get(4)?,
            };
            positions.insert((id, member), price);
        }
        Ok(positions)
    }

    /// Another owner can make progress without editing an alert. Never combine its
    /// prices with a different set of definitions, even across concurrent commits.
    pub(crate) fn alert_progress(
        &self,
        revision: u64,
        since: i64,
    ) -> Result<Option<(AlertRuntimeHealth, i64, QuotePositions)>> {
        self.read_alerts(|| {
            if self.alert_revision()? != Some(revision) {
                return Ok(None);
            }
            let sequence = self.quote_sequence()?;
            if sequence < since {
                return Ok(None);
            }
            let prices = if sequence == since {
                QuotePositions::new()
            } else {
                self.alert_prices_after(since)?
            };
            Ok(Some((self.alert_health()?, sequence, prices)))
        })
    }
}
