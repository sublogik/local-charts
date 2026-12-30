//! `sync_inbox`: remote records kept instead of applied (a newer schema, an unknown type, an
//! orphan), to be reconsidered later.

use crate::store::Store;
use crate::sync::record::policy::category_of;
use crate::sync::record::{RecordName, SCHEMA_VERSION};
use rusqlite::params;

/// A remote record kept in `sync_inbox` instead of being applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxRecord {
    pub record_name: String,
    pub entity_type: String,
    pub schema_version: u32,
    /// `newer_schema`, `invalid`, `unknown_type`, `orphan` or `initial_pending`.
    pub reason: String,
    pub payload: Vec<u8>,
    pub system_fields: Option<Vec<u8>>,
    pub revision: u64,
    pub origin_device: String,
    pub modified_ms: i64,
    pub server_modified_ms: Option<i64>,
    pub event_seq: Option<i64>,
}

/// The reason of an entry that stands for a deletion not applied yet: its table holds a row this
/// version cannot read, its category is off, or the merge is not approved. Only the name matters.
pub const DELETE_PENDING: &str = "delete_pending";

/// The reason of a record that waits for its category to be switched on.
pub const CATEGORY_OFF: &str = "category_off";

impl InboxRecord {
    pub fn deletion(name: &RecordName, now_ms: i64, event_seq: i64) -> Self {
        Self {
            record_name: name.render(),
            entity_type: name.kind.prefix().to_string(),
            schema_version: SCHEMA_VERSION,
            reason: DELETE_PENDING.to_string(),
            payload: Vec::new(),
            system_fields: None,
            revision: 0,
            origin_device: String::new(),
            modified_ms: now_ms,
            server_modified_ms: None,
            event_seq: Some(event_seq),
        }
    }
}

impl Store {
    /// Keeps a remote record that is not applied, to be reconsidered later (an update may teach
    /// this version to read it).
    pub fn put_inbox(&self, record: &InboxRecord, now_ms: i64) -> rusqlite::Result<()> {
        self.insert_inbox("REPLACE", record, now_ms)?;
        Ok(())
    }

    /// Keeps this Mac's copy of a record, unless one of it waits already: that is what iCloud
    /// sent, and newer. Whether it was kept.
    pub fn put_inbox_copy(&self, record: &InboxRecord, now_ms: i64) -> rusqlite::Result<bool> {
        Ok(self.insert_inbox("IGNORE", record, now_ms)? > 0)
    }

    fn insert_inbox(
        &self,
        on_conflict: &str,
        record: &InboxRecord,
        now_ms: i64,
    ) -> rusqlite::Result<usize> {
        self.connection.execute(
            &format!(
                "INSERT OR {on_conflict} INTO sync_inbox
                    (record_name, entity_type, schema_version, reason, payload, system_fields,
                     revision, origin_device, modified_ms, server_modified_ms, event_seq, received_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
            ),
            params![
                record.record_name,
                record.entity_type,
                record.schema_version,
                record.reason,
                record.payload,
                record.system_fields,
                record.revision as i64,
                record.origin_device,
                record.modified_ms,
                record.server_modified_ms,
                record.event_seq,
                now_ms
            ],
        )
    }

    /// For the initial merge preview, one row per kind and device. The data
    /// and system fields, which can include images, stay on disk.
    pub(crate) fn inbox_groups(
        &self,
        reason: &str,
    ) -> rusqlite::Result<Vec<(String, String, usize)>> {
        self.connection
            .prepare_cached(
                "SELECT entity_type, origin_device, count(*) FROM sync_inbox
             WHERE reason = ?1 GROUP BY entity_type, origin_device",
            )?
            .query_map([reason], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)? as usize))
            })?
            .collect()
    }

    pub fn inbox(&self) -> rusqlite::Result<Vec<InboxRecord>> {
        let mut statement = self.connection.prepare(
            "SELECT record_name, entity_type, schema_version, reason, payload, system_fields,
                revision, origin_device, modified_ms, server_modified_ms, event_seq
             FROM sync_inbox ORDER BY received_ms, record_name",
        )?;
        statement
            .query_map([], |row| {
                Ok(InboxRecord {
                    record_name: row.get(0)?,
                    entity_type: row.get(1)?,
                    schema_version: row.get(2)?,
                    reason: row.get(3)?,
                    payload: row.get(4)?,
                    system_fields: row.get(5)?,
                    revision: row.get::<_, i64>(6)? as u64,
                    origin_device: row.get(7)?,
                    modified_ms: row.get(8)?,
                    server_modified_ms: row.get(9)?,
                    event_seq: row.get(10)?,
                })
            })?
            .collect()
    }

    /// Whether a record held back while its category was off is still to be applied now that it is
    /// on again.
    pub(crate) fn category_catching_up(&self) -> rusqlite::Result<bool> {
        let off = self.disabled_categories();
        let mut held = self
            .connection
            .prepare_cached("SELECT record_name FROM sync_inbox WHERE reason = ?1")?;
        let mut names = held.query_map([CATEGORY_OFF], |row| row.get::<_, String>(0))?;
        names.try_fold(false, |found, name| {
            Ok(found
                || RecordName::parse(&name?)
                    .is_some_and(|name| !off.contains(&category_of(name.kind, &name.id))))
        })
    }

    /// How many kept records are waiting for one of `reasons`, without reading their payloads.
    pub fn inbox_count(&self, reasons: &[&str]) -> rusqlite::Result<usize> {
        let mut total = 0;
        for reason in reasons {
            total += self.connection.query_row(
                "SELECT COUNT(*) FROM sync_inbox WHERE reason = ?1",
                [reason],
                |row| row.get::<_, i64>(0).map(|count| count as usize),
            )?;
        }
        Ok(total)
    }

    /// Drops the kept records waiting for one of `reasons` that iCloud has moved on from: since
    /// they arrived, this Mac and the cloud have agreed on that entity (a later copy applied, or
    /// an upload accepted over it). Applying one would bring back what was replaced. Revisions
    /// cannot say this: a local edit raises them before anything is sent.
    pub fn remove_superseded_inbox(&self, reasons: &[&str]) -> rusqlite::Result<()> {
        for reason in reasons {
            self.connection.execute(
                "DELETE FROM sync_inbox WHERE reason = ?1 AND EXISTS (
                    SELECT 1 FROM sync_entity AS entity
                    WHERE sync_inbox.record_name = entity.entity_type || '.' || entity.sync_id
                      AND entity.cloud_modified_ms > sync_inbox.received_ms)",
                [reason],
            )?;
        }
        Ok(())
    }

    pub fn remove_inbox(&self, record_name: &str) -> rusqlite::Result<()> {
        self.connection.execute(
            "DELETE FROM sync_inbox WHERE record_name = ?1",
            [record_name],
        )?;
        Ok(())
    }

    /// Removes a set-aside record only if it is waiting for one of `reasons`. Used when the cloud
    /// deletes a record whose name this version cannot parse: the copy it kept must not come back.
    pub fn remove_inbox_if_reason(
        &self,
        record_name: &str,
        reasons: &[&str],
    ) -> rusqlite::Result<usize> {
        let mut removed = 0;
        for reason in reasons {
            removed += self.connection.execute(
                "DELETE FROM sync_inbox WHERE record_name = ?1 AND reason = ?2",
                params![record_name, reason],
            )?;
        }
        Ok(removed)
    }

    /// Persists the delivery time and monotonic sequence of newly-fetched remote deletions for
    /// `batch_id` so even if the host applies them late (after a newer local upload is
    /// acknowledged or across Delete -> Recreate -> Delete), each batch retains its own delivery
    /// ordering.
    pub fn record_delete_delivery(
        &self,
        batch_id: u64,
        names: &[crate::sync::record::RecordName],
        received_ms: i64,
    ) -> rusqlite::Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        self.in_transaction(|| {
            let seq = self.next_sync_event_seq()?;
            let mut statement = self.connection.prepare(
                "INSERT OR REPLACE INTO sync_delete_mark
                    (batch_id, record_name, received_ms, event_seq)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for name in names {
                statement.execute(params![batch_id as i64, name.render(), received_ms, seq])?;
            }
            Ok(())
        })
    }

    /// Every remote deletion's recorded `(received_ms, event_seq)` for `batch_id`.
    pub fn delete_marks_for(
        &self,
        batch_id: u64,
    ) -> rusqlite::Result<std::collections::HashMap<String, (i64, i64)>> {
        let mut statement = self.connection.prepare(
            "SELECT record_name, received_ms, event_seq
             FROM sync_delete_mark WHERE batch_id = ?1",
        )?;
        statement
            .query_map([batch_id as i64], |row| {
                Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
            })?
            .collect()
    }

    pub fn clear_delete_marks_for(&self, batch_id: u64) -> rusqlite::Result<()> {
        self.connection.execute(
            "DELETE FROM sync_delete_mark WHERE batch_id = ?1",
            [batch_id as i64],
        )?;
        Ok(())
    }

    pub fn clear_all_delete_marks(&self) -> rusqlite::Result<()> {
        self.connection
            .execute("DELETE FROM sync_delete_mark", [])?;
        Ok(())
    }

    /// When an accepted upload of a parent (`Portfolio` or `Layout`) supersedes a `DELETE_PENDING`
    /// deletion of that parent, keep its local children whose own deletions were waiting on the
    /// same blocked table and re-queue them so they survive once the table becomes writable again.
    pub fn keep_pending_children_of(
        &self,
        parent: &crate::sync::record::RecordName,
    ) -> rusqlite::Result<()> {
        use crate::sync::engine::apply::DELETE_PENDING;
        use crate::sync::record::RecordName;
        use crate::sync::record::policy::EntityKind;
        use rusqlite::OptionalExtension;
        use serde_json::Value;

        match parent.kind {
            EntityKind::Portfolio => {
                let ids = self.id_space();
                let local_portfolio_str = ids.to_local_string(&parent.id);
                let Ok(local_portfolio) = local_portfolio_str.parse::<u64>() else {
                    return Ok(());
                };
                let mut statement = self.connection.prepare(
                    "SELECT record_name FROM sync_inbox
                     WHERE entity_type = ?1 AND reason = ?2",
                )?;
                let pending: Vec<String> = statement
                    .query_map(
                        params![EntityKind::PortfolioTransaction.prefix(), DELETE_PENDING],
                        |row| row.get(0),
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for record_name in pending {
                    let Some(child) = RecordName::parse(&record_name) else {
                        continue;
                    };
                    let local_tx_id = ids.to_local_string(&child.id);
                    let row: Option<(String, String)> = self
                        .connection
                        .query_row(
                            "SELECT portfolio_id, payload FROM portfolio_transaction WHERE id = ?1",
                            [&local_tx_id],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()?;
                    let Some((portfolio_id_col, payload)) = row else {
                        continue;
                    };
                    let belongs = portfolio_id_col == local_portfolio_str
                        || serde_json::from_str::<Value>(&payload)
                            .ok()
                            .and_then(|value| value.get("portfolio_id").and_then(Value::as_u64))
                            == Some(local_portfolio);
                    if belongs {
                        self.remove_inbox(&record_name)?;
                        self.forget_synced(EntityKind::PortfolioTransaction, &child.id)?;
                        if super::row_decodes("portfolio_transaction", &payload) {
                            self.queue_entity_upsert(
                                EntityKind::PortfolioTransaction,
                                &child.id,
                                &local_tx_id,
                            )?;
                        }
                    }
                }
            }
            EntityKind::Layout => {
                let layout_readable = self
                    .connection
                    .query_row(
                        "SELECT payload FROM saved_view WHERE id = ?1",
                        [&parent.id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()?
                    .is_some_and(|payload| super::row_decodes("saved_view", &payload));
                let drawing_prefix =
                    format!("{}.{}.%", EntityKind::LayoutDrawing.prefix(), parent.id);
                let mut statement = self.connection.prepare(
                    "SELECT record_name FROM sync_inbox
                     WHERE entity_type = ?1 AND reason = ?2 AND record_name LIKE ?3",
                )?;
                let drawings: Vec<String> = statement
                    .query_map(
                        params![
                            EntityKind::LayoutDrawing.prefix(),
                            DELETE_PENDING,
                            drawing_prefix
                        ],
                        |row| row.get(0),
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for record_name in drawings {
                    let Some(child) = RecordName::parse(&record_name) else {
                        continue;
                    };
                    self.remove_inbox(&record_name)?;
                    self.forget_synced(EntityKind::LayoutDrawing, &child.id)?;
                    if layout_readable {
                        self.queue_entity_upsert(EntityKind::LayoutDrawing, &child.id, &child.id)?;
                    }
                }
                if let Ok(layout_id) = parent.id.parse::<u64>() {
                    let mut statement = self.connection.prepare(
                        "SELECT record_name FROM sync_inbox
                         WHERE entity_type = ?1 AND reason = ?2",
                    )?;
                    let synced: Vec<String> = statement
                        .query_map(
                            params![EntityKind::SyncedDrawing.prefix(), DELETE_PENDING],
                            |row| row.get(0),
                        )?
                        .collect::<rusqlite::Result<Vec<_>>>()?;
                    for record_name in synced {
                        let Some(child) = RecordName::parse(&record_name) else {
                            continue;
                        };
                        let Some(payload) = self.synced_payload(&child.id)? else {
                            continue;
                        };
                        let Ok(value) = serde_json::from_str::<Value>(&payload) else {
                            continue;
                        };
                        let decoded = serde_json::from_value::<
                            crate::model::drawings::synced::SyncedDrawing,
                        >(value.clone())
                        .ok();
                        let belongs = decoded.as_ref().is_some_and(|row| {
                            row.scope == crate::model::drawings::synced::Scope::Layout(layout_id)
                        }) || value
                            .get("scope")
                            .and_then(|scope| scope.get("layout"))
                            .and_then(Value::as_u64)
                            == Some(layout_id);
                        if belongs {
                            self.remove_inbox(&record_name)?;
                            self.forget_synced(EntityKind::SyncedDrawing, &child.id)?;
                            if decoded.is_some_and(|row| row.is_sound()) {
                                self.queue_entity_upsert(
                                    EntityKind::SyncedDrawing,
                                    &child.id,
                                    &child.id,
                                )?;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}
