//! One session per enabled device. A complete read precedes each write. If a
//! second device raced us, the sync core sees the server value before retrying.
//! Truly concurrent writes are siblings and merge on the next read.

use super::journal::{Change, Journal, Version, allowed};
use super::{Exchange, Fault, Key, MAX_BATCH, MAX_COUNT, MAX_PACKET, Result, valid_id};
use crate::sync::record::SCHEMA_VERSION;
use crate::sync::record::policy::EntityKind;
use crate::sync::transport::{
    AccountStatus, ErrorKind, EventSink, RawRecord, SendFailure, SentDeleted, SentSaved,
    StagedChange, StagedOp, TransportCommand, TransportEvent,
};
use std::collections::{BTreeMap, BTreeSet};

impl Fault {
    fn kind(self) -> ErrorKind {
        match self {
            Self::Network | Self::Incomplete | Self::Unavailable | Self::Stopped => {
                ErrorKind::Network
            }
            Self::Address
            | Self::Secret
            | Self::Unpaired
            | Self::Occupied
            | Self::Permission
            | Self::Code => ErrorKind::Permission,
            Self::RateLimited => ErrorKind::RateLimited,
            Self::Full => ErrorKind::Quota,
            Self::Random | Self::Invalid | Self::Newer => ErrorKind::Unknown,
        }
    }

    pub(super) fn event(self, command: &TransportCommand) -> TransportEvent {
        let kind = self.kind();
        let message = self.message();
        match command {
            TransportCommand::Fetch { id } => TransportEvent::FetchFailed {
                id: *id,
                kind,
                message,
            },
            TransportCommand::Send => TransportEvent::SendFailed { kind, message },
            TransportCommand::AccountCheck => {
                TransportEvent::Account(AccountStatus::TemporarilyUnavailable)
            }
            _ => TransportEvent::Error { kind, message },
        }
    }
}

pub(super) struct Session {
    key: Key,
    store: Box<dyn Exchange>,
    journal: Journal,
    seen: BTreeSet<String>,
    staged: BTreeMap<String, StagedChange>,
    mismatch: bool,
    events: EventSink,
}

struct Pending {
    seq: i64,
    change: Change,
}

#[derive(Default)]
struct Ack {
    saved: Vec<SentSaved>,
    deleted: Vec<SentDeleted>,
    failed: Vec<SendFailure>,
}

impl Session {
    pub(super) fn new(key: Key, store: Box<dyn Exchange>, events: EventSink) -> Self {
        Self {
            key,
            store,
            events,
            journal: Journal::default(),
            seen: BTreeSet::new(),
            staged: BTreeMap::new(),
            mismatch: false,
        }
    }

    fn marker(&self) -> RawRecord {
        RawRecord {
            name: "setting.sync.dataset".into(),
            schema_version: SCHEMA_VERSION,
            revision: 1,
            origin_device: self.key.id(),
            modified_ms: 0,
            server_modified_ms: Some(0),
            payload: serde_json::json!({ "id": self.key.id() })
                .to_string()
                .into_bytes(),
            system_fields: vec![],
        }
    }

    pub(super) fn handle(&mut self, command: TransportCommand, active: &dyn Fn() -> bool) {
        if !active() {
            return;
        }
        match command {
            TransportCommand::Start { engine_state, .. } => {
                self.staged.clear();
                self.seen = engine_state
                    .as_deref()
                    .and_then(|bytes| serde_json::from_slice(bytes).ok())
                    .filter(|ids: &BTreeSet<String>| {
                        ids.len() <= MAX_COUNT && ids.iter().all(|id| valid_id(id))
                    })
                    .unwrap_or_default();
                self.mismatch = false;
                (self.events)(TransportEvent::Ready);
            }
            TransportCommand::AccountCheck => {
                (self.events)(TransportEvent::Account(AccountStatus::Available {
                    user_hash: self.key.id(),
                }))
            }
            TransportCommand::Stage {
                account_hash,
                changes,
            } => {
                if account_hash != self.key.id() {
                    self.mismatch = true;
                    self.staged.clear();
                    return;
                }
                for change in changes {
                    self.staged.insert(change.name.render(), change);
                }
            }
            TransportCommand::Fetch { id } => {
                if let Err(error) = self.fetch(id, active) {
                    (self.events)(error.event(&command));
                }
            }
            TransportCommand::Send => {
                if let Err(error) = self.send(active) {
                    (self.events)(error.event(&command));
                }
            }
            TransportCommand::DeleteZone => (self.events)(Fault::Permission.event(&command)),
            TransportCommand::Stop => self.staged.clear(),
            TransportCommand::EnsureZone => {}
        }
    }

    /// The workspace only grows, so the user has to hear of its limits before one is reached.
    fn report_use(&self) {
        (self.events)(TransportEvent::StorageUse {
            percent: self.journal.percent_full(),
        });
    }

    fn fetch(&mut self, id: u64, active: &dyn Fn() -> bool) -> Result<()> {
        self.journal
            .refresh(&self.key, &*self.store, &self.seen, active)?;
        if !active() {
            return Err(Fault::Stopped);
        }
        // A previously populated journal with missing files failed the
        // checkpoint check above. Only a brand new workspace gets a marker.
        if self.seen.is_empty() && self.journal.is_empty() {
            self.journal.append(&self.key, &*self.store, Vec::new())?;
        }
        let mut update = self.journal.diff(&self.seen)?;
        if self.seen.is_empty() {
            update.records.insert(0, self.marker());
        }
        if !update.records.is_empty() || !update.deletions.is_empty() {
            (self.events)(TransportEvent::Fetched {
                records: update.records,
                deletions: update.deletions,
            });
        }
        if update.cursor != self.seen {
            let cursor = serde_json::to_vec(&update.cursor).map_err(|_| Fault::Invalid)?;
            (self.events)(TransportEvent::State(cursor));
            self.seen = update.cursor;
        }
        self.report_use();
        (self.events)(TransportEvent::FetchComplete { id });
        Ok(())
    }

    fn send(&mut self, active: &dyn Fn() -> bool) -> Result<()> {
        let staged = std::mem::take(&mut self.staged);
        if self.mismatch {
            return Err(Fault::Permission);
        }
        self.journal
            .refresh(&self.key, &*self.store, &self.seen, active)?;
        let mut ack = Ack::default();
        let mut pending = Vec::new();
        let mut size = 0;
        // Deletions first and in one packet: a drawing deleted with its layout is known by sharing
        // its packet (`Journal::standing`).
        let (deletes, saves): (Vec<_>, Vec<_>) = staged
            .into_iter()
            .partition(|(_, change)| matches!(change.op, StagedOp::Delete { .. }));
        // Layouts that someone changed meanwhile, whose deletion is refused with all it covers.
        let mut kept_layouts = BTreeSet::new();
        for (name, change) in deletes.into_iter().chain(saves) {
            let seq = change.outbox_seq;
            let failure = |kind, server_record| SendFailure {
                outbox_seq: seq,
                name: name.clone(),
                kind,
                retry_after_s: None,
                message: String::new(),
                server_record,
            };
            if name == "setting.sync.dataset" {
                ack.failed
                    .push(failure(ErrorKind::ServerRecordChanged, Some(self.marker())));
                continue;
            }
            if !allowed(&change.name) {
                ack.failed.push(failure(ErrorKind::Permission, None));
                continue;
            }
            let (expected, record) = match change.op {
                StagedOp::Save {
                    system_fields,
                    record,
                } => {
                    if record.name != change.name {
                        return Err(Fault::Invalid);
                    }
                    (system_fields, Some(record))
                }
                StagedOp::Delete { system_fields } => (system_fields, None),
            };
            if record.is_none()
                && let Some(layout) = self.journal.layout_of(&change.name)
                && kept_layouts.contains(&layout)
                && let Some(server) = self.journal.current(&change.name)?
            {
                ack.failed
                    .push(failure(ErrorKind::ServerRecordChanged, Some(server)));
                continue;
            }
            let tag = self.journal.tag(&name);
            let virtual_copy = expected.as_ref().is_some_and(Vec::is_empty)
                && change.name.kind == EntityKind::Layout;
            if tag != expected && !(virtual_copy && tag.is_none()) {
                if let Some(server) = self.journal.current(&change.name)? {
                    if record.is_none() {
                        kept_layouts.insert(name.clone());
                    }
                    ack.failed
                        .push(failure(ErrorKind::ServerRecordChanged, Some(server)));
                    continue;
                }
                // A real tombstone has no system fields in the core. An edit
                // revives the item and references the tombstone explicitly.
                // Of a layout and its drawings the deletion is written all the
                // same: which of them went together is known by their packet.
                let has_drawings = matches!(
                    change.name.kind,
                    EntityKind::Layout | EntityKind::LayoutDrawing | EntityKind::SyncedDrawing
                );
                if record.is_none() && !(tag.is_some() && has_drawings) {
                    ack.deleted.push(SentDeleted {
                        name,
                        outbox_seq: seq,
                    });
                    continue;
                }
                if record.is_some() && expected.is_some() {
                    ack.failed.push(failure(ErrorKind::UnknownItem, None));
                    continue;
                }
            }
            let entry = Change {
                parents: self.journal.parents(&name),
                name,
                value: record.as_ref().map(Version::from_record).transpose()?,
            };
            let length = serde_json::to_vec(&entry)
                .map_err(|_| Fault::Invalid)?
                .len()
                + 1;
            if length + 128 > MAX_PACKET {
                ack.failed.push(SendFailure {
                    name: entry.name,
                    outbox_seq: seq,
                    kind: ErrorKind::TooLarge,
                    retry_after_s: None,
                    message: String::new(),
                    server_record: None,
                });
                continue;
            }
            if pending.len() >= MAX_BATCH || size + length + 128 > MAX_PACKET {
                self.commit(std::mem::take(&mut pending), &mut ack, active)?;
                size = 0;
            }
            pending.push(Pending { seq, change: entry });
            size += length;
        }
        if !pending.is_empty() {
            self.commit(pending, &mut ack, active)?;
        }
        self.report_use();
        (self.events)(TransportEvent::Sent {
            saved: ack.saved,
            deleted: ack.deleted,
            failed: ack.failed,
        });
        Ok(())
    }

    fn commit(
        &mut self,
        pending: Vec<Pending>,
        ack: &mut Ack,
        active: &dyn Fn() -> bool,
    ) -> Result<()> {
        if !active() {
            return Err(Fault::Stopped);
        }
        let mut results = Vec::with_capacity(pending.len());
        let changes = pending
            .into_iter()
            .map(|p| {
                results.push((p.seq, p.change.name.clone(), p.change.value.is_some()));
                p.change
            })
            .collect();
        self.journal.append(&self.key, &*self.store, changes)?;
        for (outbox_seq, name, saved) in results {
            if saved {
                let system_fields = self.journal.tag(&name).ok_or(Fault::Invalid)?;
                ack.saved.push(SentSaved {
                    server_modified_ms: super::generation(&system_fields),
                    system_fields,
                    outbox_seq,
                    name,
                });
            } else {
                ack.deleted.push(SentDeleted { outbox_seq, name });
            }
        }
        Ok(())
    }
}
