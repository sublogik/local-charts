//! `price_alert_local`: whether this Mac evaluates a synced alert.

use crate::store::Store;
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

impl Store {
    /// Whether this Mac evaluates a synced alert. Absent means yes: an alert made here behaves as
    /// it always did, and only alerts that arrived from another Mac start switched off.
    pub fn set_alert_local(
        &self,
        alert_id: &str,
        evaluate_here: bool,
        origin: &str,
    ) -> rusqlite::Result<()> {
        self.connection.execute(
            "INSERT INTO price_alert_local (alert_id, evaluate_here, origin) VALUES (?1, ?2, ?3)
             ON CONFLICT (alert_id) DO UPDATE SET evaluate_here = excluded.evaluate_here",
            params![alert_id, evaluate_here, origin],
        )?;
        Ok(())
    }

    pub fn alert_local(&self, alert_id: &str) -> rusqlite::Result<Option<(bool, String)>> {
        self.connection
            .query_row(
                "SELECT evaluate_here, origin FROM price_alert_local WHERE alert_id = ?1",
                [alert_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
    }

    pub fn remove_alert_local(&self, alert_id: &str) -> rusqlite::Result<()> {
        self.connection.execute(
            "DELETE FROM price_alert_local WHERE alert_id = ?1",
            [alert_id],
        )?;
        Ok(())
    }

    /// Display-only callers use the last available list. The runtime must stop
    /// on a read error. Otherwise both computers could evaluate a synced alert.
    pub fn muted_alerts(&self) -> HashSet<u64> {
        self.muted_alerts_strict().unwrap_or_default()
    }

    pub(crate) fn muted_alerts_strict(&self) -> rusqlite::Result<HashSet<u64>> {
        self.connection
            .prepare_cached("SELECT alert_id FROM price_alert_local WHERE evaluate_here = 0")?
            .query_map([], |row| {
                row.get::<_, String>(0)?.parse().map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })
            })?
            .collect()
    }
}
