//! `sync_entity`: what the cloud is known to hold for each entity (its hash, change tag,
//! revision and agreed base payload), linked after a remote apply and tombstoned after a delete.

use crate::model::encoding::sha256_hex;
use crate::store::Store;
use crate::sync::record::policy::{EntityKind, Merge, merge_of};
use crate::sync::record::project::canonical_json;
use crate::sync::record::{RecordName, SyncRecord};
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

/// What the cloud holds for an entity after a remote record was applied locally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityLink {
    pub kind: EntityKind,
    pub sync_id: String,
    pub local_id: String,
    pub synced_hash: String,
    pub system_fields: Vec<u8>,
    pub server_modified_ms: Option<i64>,
    pub base_payload: Option<Vec<u8>>,
    pub revision: i64,
    pub origin_device: String,
    pub now_ms: i64,
}

/// Sync bookkeeping for one entity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityMeta {
    pub revision: i64,
    pub origin_device: String,
    pub synced_hash: Option<String>,
    pub system_fields: Option<Vec<u8>>,
    pub deleted: bool,
    pub deleted_ms: Option<i64>,
    /// The last payload both sides agreed on, kept for kinds that merge three ways.
    pub base_payload: Option<Vec<u8>>,
    /// When iCloud last accepted or sent this record, as this Mac saw it.
    pub cloud_modified_ms: Option<i64>,
    /// When iCloud saved the version `system_fields` tags, by its own clock.
    pub server_modified_ms: Option<i64>,
    /// Local monotonic sequence allocated when this Mac's upload was acknowledged.
    pub ack_seq: Option<i64>,
}

/// One version of a record as iCloud saved it: the change tag needed to save over it, and when
/// its server saved it. The two are only ever stored together.
#[derive(Debug, Clone, Copy)]
pub struct CloudVersion<'a> {
    pub system_fields: &'a [u8],
    pub server_modified_ms: Option<i64>,
}

/// The setting with what was agreed on in the workspace this device last left. Local only.
const LEFT_WORKSPACE: &str = "localCharts.deviceSync.left";

/// How many versions sent without an answer are kept of one item, the latest.
const MAX_UNANSWERED: usize = 16;

#[derive(serde::Serialize, serde::Deserialize)]
struct LeftWorkspace {
    vault: String,
    items: HashMap<String, Agreed>,
}

/// One item as this device and the workspace had it.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Agreed {
    local: String,
    revision: i64,
    /// `None` for one made here whose upload was not confirmed.
    hash: Option<String>,
    /// The device it came from: a deletion elsewhere may not have known of one made here.
    origin: String,
    /// Its content, for the kinds that merge three ways.
    base: Option<String>,
    /// What was sent since and may have arrived ([`Store::note_sent`]).
    #[serde(default)]
    unanswered: Option<String>,
    /// It was still to be uploaded: changed here, or brought back after a deletion elsewhere.
    #[serde(default)]
    queued: bool,
}

impl EntityMeta {
    /// Whether what is held here is newer than `record`, for a copy nobody has edited since it was
    /// agreed. Server time says so: revisions cannot across a deletion, as a record uploaded again
    /// counts from the start, below what a Mac that missed the deletion holds.
    pub fn holds_newer(&self, record: &SyncRecord) -> bool {
        match record.server_modified_ms {
            // Held without one, iCloud's copy of it was forgotten: nothing from there is older.
            Some(seen) => self.server_modified_ms > Some(seen),
            // No tag to read a time from: the revision is all there is.
            None => u64::try_from(self.revision).is_ok_and(|held| held > record.revision),
        }
    }
}

impl Store {
    /// Entities the cloud is known to hold, as `(kind, sync_id)`: confirmed uploads and applied
    /// remote records, excluding deletions.
    pub fn synced_entities(&self) -> rusqlite::Result<Vec<(EntityKind, String)>> {
        let mut statement = self.connection.prepare(
            "SELECT entity_type, sync_id FROM sync_entity WHERE deleted = 0 AND synced_hash IS NOT NULL",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(kind, id)| Some((EntityKind::from_prefix(&kind)?, id)))
            .collect())
    }

    /// Notes what this device and the workspace `vault` agree on, before the links to it are
    /// forgotten: also what was deleted here and is still to be sent. Not before the merge that
    /// joins it is approved: nothing has been agreed on since it was noted last. Portfolios, whose
    /// ids differ here, are left out; no workspace that is left holds them.
    pub(crate) fn remember_agreed(&self, vault: &str) -> rusqlite::Result<()> {
        if !self.sync_state()?.is_some_and(|s| s.initial_sync_done) {
            return Ok(());
        }
        let mut statement = self.connection.prepare(
            "SELECT entity_type || '.' || sync_id, local_id, logical_revision, synced_hash,
                origin_device, CAST(base_payload AS TEXT), unanswered,
                EXISTS (SELECT 1 FROM sync_outbox o WHERE o.entity_type = e.entity_type
                    AND o.sync_id = e.sync_id AND o.op = 'upsert')
             FROM sync_entity e
             WHERE (synced_hash IS NOT NULL
                    OR origin_device = (SELECT device_id FROM sync_state))
                AND (local_id = sync_id OR entity_type = 'watchlist')
                AND (deleted = 0 OR EXISTS (SELECT 1 FROM sync_outbox o
                    WHERE o.entity_type = e.entity_type AND o.sync_id = e.sync_id
                        AND o.op = 'delete'))",
        )?;
        let items = statement
            .query_map([], |row| {
                let agreed = Agreed {
                    local: row.get(1)?,
                    revision: row.get(2)?,
                    hash: row.get(3)?,
                    origin: row.get(4)?,
                    base: row.get(5)?,
                    unanswered: row.get(6)?,
                    queued: row.get(7)?,
                };
                Ok((row.get(0)?, agreed))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let left = LeftWorkspace {
            vault: vault.to_owned(),
            items,
        };
        self.set_setting(LEFT_WORKSPACE, &left)
    }

    /// Whether moving a layout out of the synced tables could look like a deletion, even
    /// with sync off. Each chart drawing has its own link, named layout.chart.drawing.
    /// A shared drawing's link names only the drawing. Check the last workspace too, as
    /// rejoining restores those links. An unreadable record cannot establish a safe move.
    pub(in crate::store) fn sync_knows_layout(
        &self,
        layout: u64,
        shared: impl Iterator<Item = u64>,
    ) -> rusqlite::Result<bool> {
        let left = self.setting_strict::<LeftWorkspace>(LEFT_WORKSPACE)?;
        if self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_entity
             WHERE entity_type = ?1 AND local_id GLOB ?2 AND deleted = 0)",
            params![EntityKind::LayoutDrawing.prefix(), format!("{layout}.*")],
            |row| row.get::<_, bool>(0),
        )? || left.as_ref().is_some_and(|left| {
            left.items
                .keys()
                .filter_map(|name| RecordName::parse(name))
                .filter_map(|name| name.layout_drawing_parts())
                .any(|(parent, _, _)| parent == layout)
        }) {
            return Ok(true);
        }
        let mut linked = self.connection.prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM sync_entity
             WHERE entity_type = ?1 AND local_id = ?2 AND deleted = 0)",
        )?;
        let rows = std::iter::once((EntityKind::Layout, layout))
            .chain(shared.map(|id| (EntityKind::SyncedDrawing, id)));
        for (kind, id) in rows {
            // remember_agreed keeps these kinds only when local_id equals sync_id.
            let name = RecordName {
                kind,
                id: id.to_string(),
            };
            if linked.query_row(params![kind.prefix(), name.id], |row| row.get::<_, bool>(0))?
                || left
                    .as_ref()
                    .is_some_and(|left| left.items.contains_key(&name.render()))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// What [`remember_agreed`](Self::remember_agreed) noted, when it was for the workspace this
    /// database is bound to now, by record name.
    pub(crate) fn agreed_when_left(&self) -> rusqlite::Result<HashMap<String, Agreed>> {
        let bound = self.sync_state()?.and_then(|s| s.account_hash);
        Ok(self
            .setting::<LeftWorkspace>(LEFT_WORKSPACE)
            .filter(|left| bound.as_ref() == Some(&left.vault))
            .map(|left| left.items)
            .unwrap_or_default())
    }

    /// Links this database again to what it agreed on with the workspace it is joining again, as
    /// if it had only been offline: what was changed or deleted here since is then a change, and
    /// the rest follows the workspace. What was queued for these items while the merge was looked
    /// at was queued without knowing of the link: the caller reconciles, which queues what did
    /// change. Whether there was anything to link.
    pub(crate) fn restore_agreed(&self) -> rusqlite::Result<bool> {
        let items = self.agreed_when_left()?;
        if items.is_empty() {
            return Ok(false);
        }
        let mut insert = self.connection.prepare(
            "INSERT INTO sync_entity
                (entity_type, sync_id, local_id, logical_revision, origin_device, synced_hash,
                 base_payload, unanswered)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, CAST(?7 AS BLOB), ?8)
             ON CONFLICT (entity_type, sync_id) DO UPDATE SET
                logical_revision = excluded.logical_revision,
                origin_device = excluded.origin_device, synced_hash = excluded.synced_hash,
                base_payload = excluded.base_payload, unanswered = excluded.unanswered,
                deleted = 0, deleted_ms = NULL",
        )?;
        let mut forget = self
            .connection
            .prepare("DELETE FROM sync_outbox WHERE entity_type = ?1 AND sync_id = ?2")?;
        for (name, agreed) in items {
            if let Some(name) = RecordName::parse(&name) {
                forget.execute(params![name.kind.prefix(), name.id])?;
                insert.execute(params![
                    name.kind.prefix(),
                    name.id,
                    agreed.local,
                    agreed.revision,
                    agreed.origin,
                    agreed.hash,
                    agreed.base,
                    agreed.unanswered
                ])?;
                if agreed.queued {
                    self.queue_entity_upsert(name.kind, &name.id, &agreed.local)?;
                }
            }
        }
        self.remove_setting(LEFT_WORKSPACE)?;
        Ok(true)
    }

    /// Whether `record` is a version this device made and no longer holds as the latest: it had
    /// arrived, but the confirmation never did. It is then what this device last agreed on with
    /// the cloud, and nobody else's edit.
    pub(crate) fn recognise_own(
        &self,
        record: &SyncRecord,
        value: &serde_json::Value,
        system_fields: &[u8],
    ) -> rusqlite::Result<bool> {
        let (kind, id) = (record.name.kind, record.name.id.as_str());
        let device = self.sync_state()?.map(|state| state.device_id);
        let Some(meta) = self.entity_meta(kind, id)? else {
            return Ok(false);
        };
        let stale = record
            .server_modified_ms
            .is_some_and(|saved| Some(saved) < meta.server_modified_ms);
        let made_here = device.as_ref() == Some(&record.origin_device)
            && u64::try_from(meta.revision).is_ok_and(|held| record.revision <= held);
        let content = canonical_json(value);
        let hash = sha256_hex(&content);
        if stale || !made_here || meta.synced_hash.as_ref() == Some(&hash) {
            return Ok(false);
        }
        let base = (merge_of(kind, id) == Merge::ThreeWay).then_some(content);
        self.connection.execute(
            "UPDATE sync_entity SET synced_hash = ?3, system_fields = ?4, server_modified_ms = ?5,
                base_payload = ?6, unanswered = NULL
             WHERE entity_type = ?1 AND sync_id = ?2",
            params![
                kind.prefix(),
                id,
                hash,
                system_fields,
                record.server_modified_ms,
                base
            ],
        )?;
        Ok(true)
    }

    /// Notes an upload that is on its way, for the kinds that merge three ways. Until it is answered
    /// it may have arrived, and be what a version from elsewhere was made from.
    pub(crate) fn note_sent(
        &self,
        kind: EntityKind,
        sync_id: &str,
        payload: &[u8],
    ) -> rusqlite::Result<()> {
        let mut unanswered = self.unanswered(kind, sync_id)?;
        match serde_json::from_slice(payload) {
            Ok(sent) if unanswered.last() != Some(&sent) => unanswered.push(sent),
            _ => return Ok(()),
        }
        let old = unanswered.len().saturating_sub(MAX_UNANSWERED);
        self.connection.execute(
            "UPDATE sync_entity SET unanswered = ?3 WHERE entity_type = ?1 AND sync_id = ?2",
            params![
                kind.prefix(),
                sync_id,
                serde_json::Value::from(unanswered.split_off(old)).to_string()
            ],
        )?;
        Ok(())
    }

    /// What was sent of an item since the cloud last answered for it, oldest first.
    pub(crate) fn unanswered(
        &self,
        kind: EntityKind,
        sync_id: &str,
    ) -> rusqlite::Result<Vec<serde_json::Value>> {
        let sent: Option<Option<String>> = self
            .connection
            .query_row(
                "SELECT unanswered FROM sync_entity WHERE entity_type = ?1 AND sync_id = ?2",
                params![kind.prefix(), sync_id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(sent
            .flatten()
            .and_then(|sent| serde_json::from_str(&sent).ok())
            .unwrap_or_default())
    }

    /// The cloud holds what this database does, as `record`.
    pub fn hold_version(&self, record: &SyncRecord, system_fields: &[u8]) -> rusqlite::Result<()> {
        let version = CloudVersion {
            system_fields,
            server_modified_ms: record.server_modified_ms,
        };
        self.set_system_fields(record.name.kind, &record.name.id, version)?;
        self.adopt_revision(record.name.kind, &record.name.id, record.revision)
    }

    /// Sync metadata for one entity.
    pub fn entity_meta(
        &self,
        kind: EntityKind,
        sync_id: &str,
    ) -> rusqlite::Result<Option<EntityMeta>> {
        self.connection
            .query_row(
                "SELECT logical_revision, origin_device, synced_hash, system_fields, deleted, deleted_ms,
                    base_payload, cloud_modified_ms, server_modified_ms, ack_seq
                 FROM sync_entity WHERE entity_type = ?1 AND sync_id = ?2",
                params![kind.prefix(), sync_id],
                |row| {
                    Ok(EntityMeta {
                        revision: row.get(0)?,
                        origin_device: row.get(1)?,
                        synced_hash: row.get(2)?,
                        system_fields: row.get(3)?,
                        deleted: row.get(4)?,
                        deleted_ms: row.get(5)?,
                        base_payload: row.get(6)?,
                        cloud_modified_ms: row.get(7)?,
                        server_modified_ms: row.get(8)?,
                        ack_seq: row.get(9)?,
                    })
                },
            )
            .optional()
    }

    /// Whether `record_name` is held, or waits in the inbox, as iCloud saved it after
    /// `server_modified_ms`: what carries that time is then a late copy, and changes nothing.
    pub fn is_late_copy(
        &self,
        record_name: &str,
        server_modified_ms: Option<i64>,
    ) -> rusqlite::Result<bool> {
        let Some(seen) = server_modified_ms else {
            return Ok(false);
        };
        if let Some(name) = RecordName::parse(record_name)
            && self
                .entity_meta(name.kind, &name.id)?
                .is_some_and(|meta| meta.server_modified_ms > Some(seen))
        {
            return Ok(true);
        }
        self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_inbox
             WHERE record_name = ?1 AND server_modified_ms > ?2)",
            params![record_name, seen],
            |row| row.get(0),
        )
    }

    /// Builds before server times were kept stored only a version's change tag, which carries the
    /// time: `server_modified` reads it from there.
    pub fn date_cloud_versions(
        &self,
        server_modified: impl Fn(&[u8]) -> Option<i64>,
    ) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            for table in ["sync_entity", "sync_inbox"] {
                let undated = self
                    .connection
                    .prepare(&format!(
                        "SELECT rowid, system_fields FROM {table}
                         WHERE server_modified_ms IS NULL AND system_fields IS NOT NULL"
                    ))?
                    .query_map([], |row| {
                        Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                for (rowid, system_fields) in undated {
                    if let Some(ms) = server_modified(&system_fields) {
                        self.connection.execute(
                            &format!("UPDATE {table} SET server_modified_ms = ?2 WHERE rowid = ?1"),
                            params![rowid, ms],
                        )?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Records the payload both sides last agreed on, for kinds that merge three ways.
    pub fn set_base_payload(
        &self,
        kind: EntityKind,
        sync_id: &str,
        payload: &[u8],
    ) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE sync_entity SET base_payload = ?3 WHERE entity_type = ?1 AND sync_id = ?2",
            params![kind.prefix(), sync_id, payload],
        )?;
        Ok(())
    }

    /// This Mac and iCloud turn out to hold the same content: counts as iCloud does, unless an
    /// upload is still waiting. See [`Store::link_entity`].
    pub fn adopt_revision(
        &self,
        kind: EntityKind,
        sync_id: &str,
        cloud_revision: u64,
    ) -> rusqlite::Result<()> {
        let revision = i64::try_from(cloud_revision).unwrap_or(i64::MAX - 1);
        self.connection.execute(
            "UPDATE sync_entity SET logical_revision = CASE WHEN EXISTS
                (SELECT 1 FROM sync_outbox
                 WHERE entity_type = ?1 AND sync_id = ?2 AND op = 'upsert')
                THEN MAX(logical_revision, ?3 + 1) ELSE ?3 END
             WHERE entity_type = ?1 AND sync_id = ?2",
            params![kind.prefix(), sync_id, revision],
        )?;
        Ok(())
    }

    /// This Mac is about to save over the cloud's version: takes its change tag and counts on from
    /// its revision, since a Mac with nothing but revisions to go by discards a save older than
    /// the one it holds.
    pub fn save_over(
        &self,
        kind: EntityKind,
        sync_id: &str,
        version: CloudVersion,
        cloud_revision: u64,
    ) -> rusqlite::Result<()> {
        let next = i64::try_from(cloud_revision.saturating_add(1)).unwrap_or(i64::MAX);
        self.connection.execute(
            "UPDATE sync_entity SET system_fields = ?3, logical_revision = MAX(logical_revision, ?4),
                server_modified_ms = ?5
             WHERE entity_type = ?1 AND sync_id = ?2",
            params![
                kind.prefix(),
                sync_id,
                version.system_fields,
                next,
                version.server_modified_ms
            ],
        )?;
        Ok(())
    }

    /// Keeps the cloud's change tag current without touching the outbox.
    pub fn set_system_fields(
        &self,
        kind: EntityKind,
        sync_id: &str,
        version: CloudVersion,
    ) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE sync_entity SET system_fields = ?3, server_modified_ms = ?4
             WHERE entity_type = ?1 AND sync_id = ?2",
            params![
                kind.prefix(),
                sync_id,
                version.system_fields,
                version.server_modified_ms
            ],
        )?;
        Ok(())
    }

    /// Forgets the cloud's change tag for one entity so the next save creates it afresh.
    pub fn clear_system_fields(&self, kind: EntityKind, sync_id: &str) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE sync_entity SET system_fields = NULL, server_modified_ms = NULL
             WHERE entity_type = ?1 AND sync_id = ?2",
            params![kind.prefix(), sync_id],
        )?;
        Ok(())
    }

    /// iCloud lost its keys or the zone was wiped: nothing is known to be in the cloud any more.
    pub fn forget_cloud_state(&self) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE sync_entity SET system_fields = NULL, server_modified_ms = NULL,
                synced_hash = NULL, ack_seq = NULL
             WHERE deleted = 0",
            [],
        )?;
        Ok(())
    }

    /// Records that the cloud holds exactly `link.synced_hash` for this entity, so writing that
    /// content locally is not an edit.
    pub fn link_entity(&self, link: &EntityLink) -> rusqlite::Result<()> {
        self.connection.execute(
            "INSERT INTO sync_entity
                (entity_type, sync_id, local_id, logical_revision, origin_device, synced_hash,
                 base_payload, system_fields, cloud_modified_ms, server_modified_ms, ack_seq,
                 deleted, deleted_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, 0, NULL)
             ON CONFLICT (entity_type, sync_id) DO UPDATE SET
                local_id = excluded.local_id,
                -- With nothing waiting, the cloud's count: edits and deletes it never saw would
                -- make the next edit from elsewhere look stale. A waiting upload will carry this
                -- Mac's count there, so that one is kept, above the cloud's: a late copy of an
                -- older version must not lower it.
                logical_revision = CASE WHEN EXISTS
                    (SELECT 1 FROM sync_outbox
                     WHERE entity_type = ?1 AND sync_id = ?2 AND op = 'upsert')
                    THEN MAX(logical_revision, excluded.logical_revision + 1)
                    ELSE excluded.logical_revision END,
                synced_hash = excluded.synced_hash,
                local_hash = excluded.synced_hash,
                base_payload = excluded.base_payload,
                system_fields = excluded.system_fields,
                cloud_modified_ms = excluded.cloud_modified_ms,
                server_modified_ms = excluded.server_modified_ms,
                unanswered = NULL, ack_seq = NULL, deleted = 0, deleted_ms = NULL",
            params![
                link.kind.prefix(),
                link.sync_id,
                link.local_id,
                link.revision,
                link.origin_device,
                link.synced_hash,
                link.base_payload,
                link.system_fields,
                link.now_ms,
                link.server_modified_ms
            ],
        )?;
        Ok(())
    }

    /// The entity is gone locally and in the cloud.
    pub fn tombstone_entity(
        &self,
        kind: EntityKind,
        sync_id: &str,
        local_id: &str,
        now_ms: i64,
    ) -> rusqlite::Result<()> {
        self.connection.execute(
            "INSERT INTO sync_entity
                (entity_type, sync_id, local_id, logical_revision, origin_device, deleted, deleted_ms)
             VALUES (?1, ?2, ?3, 1, '', 1, ?4)
             ON CONFLICT (entity_type, sync_id) DO UPDATE SET
                synced_hash = NULL, system_fields = NULL, server_modified_ms = NULL,
                base_payload = NULL, local_hash = NULL, unanswered = NULL, ack_seq = NULL,
                deleted = 1, deleted_ms = excluded.deleted_ms",
            params![kind.prefix(), sync_id, local_id, now_ms],
        )?;
        Ok(())
    }

    /// Whether the local row for `(kind, sync_id)` exists on disk but cannot be decoded by this
    /// version. Used so a same-hash remote delivery does not clear a pending delete or drop the
    /// record before the apply layer holds it aside as `local_unreadable`.
    pub fn entity_is_unreadable(&self, kind: EntityKind, sync_id: &str) -> rusqlite::Result<bool> {
        let ids = self.id_space();
        let stored_local_id: Option<String> = self
            .connection
            .query_row(
                "SELECT local_id FROM sync_entity WHERE entity_type = ?1 AND sync_id = ?2",
                params![kind.prefix(), sync_id],
                |row| row.get(0),
            )
            .optional()?;
        let local_id = stored_local_id.unwrap_or_else(|| match kind {
            EntityKind::PaperAccount | EntityKind::Portfolio | EntityKind::PortfolioTransaction => {
                ids.to_local_string(sync_id)
            }
            _ => sync_id.to_owned(),
        });
        match kind {
            EntityKind::PaperAccount => {
                if !self.paper_account_exists(&local_id)? {
                    return Ok(false);
                }
                Ok(!self
                    .paper_parts(&local_id)?
                    .is_some_and(|parts| super::paper_parts_decodes(&parts)))
            }
            EntityKind::SyncedDrawing => {
                let payload = self.synced_payload(&local_id)?;
                Ok(payload
                    .is_some_and(|p| !super::row_decodes(crate::store::synced_drawing::TABLE, &p)))
            }
            EntityKind::LayoutDrawing => {
                let layout = local_id.split('.').next().unwrap_or_default();
                let payload: Option<String> = self
                    .connection
                    .query_row(
                        "SELECT payload FROM saved_view WHERE id = ?1",
                        [layout],
                        |row| row.get(0),
                    )
                    .optional()?;
                Ok(payload.is_some_and(|p| !super::row_decodes("saved_view", &p)))
            }
            EntityKind::PortfolioTransaction => {
                let payload: Option<String> = self
                    .connection
                    .query_row(
                        "SELECT payload FROM portfolio_transaction WHERE id = ?1",
                        [&local_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                Ok(payload.is_some_and(|p| !super::row_decodes("portfolio_transaction", &p)))
            }
            _ => {
                let Some(table) = crate::sync::engine::apply::table_of(kind) else {
                    return Ok(false);
                };
                if table == crate::store::asset_store::TABLE {
                    return Ok(false);
                }
                let payload: Option<String> = self
                    .connection
                    .query_row(
                        &format!("SELECT payload FROM {table} WHERE id = ?1"),
                        [&local_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                Ok(payload.is_some_and(|p| !super::row_decodes(table, &p)))
            }
        }
    }

    /// Forgets what the cloud holds for an entity that must be uploaded again as new.
    pub fn forget_synced(&self, kind: EntityKind, sync_id: &str) -> rusqlite::Result<()> {
        self.connection.execute(
            "UPDATE sync_entity SET synced_hash = NULL, system_fields = NULL, server_modified_ms = NULL,
                base_payload = NULL, local_hash = NULL, unanswered = NULL, ack_seq = NULL, deleted = 0,
                deleted_ms = NULL
             WHERE entity_type = ?1 AND sync_id = ?2",
            params![kind.prefix(), sync_id],
        )?;
        Ok(())
    }
}
