//! An in-memory CloudKit stand-in for tests: one shared zone with change tags and a change log,
//! plus a per-device transport that behaves like `CKSyncEngine` as far as the core can tell.
//! Faults are injected explicitly so each failure path is deterministic.

use super::portable::memory::{Line, Trouble, Workspace};
use super::{
    AccountChange, AccountStatus, ErrorKind, RawRecord, SendFailure, SentDeleted, SentSaved,
    StagedChange, StagedOp, SyncTransport, TransportCommand, TransportEvent, ZoneEvent,
};
use crate::store::SharedStore;
use crate::sync::hub::{Device, Hub};
use crate::sync::record::RecordName;
use crate::sync::record::policy::EntityKind;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// The next send fails wholesale.
    Send(ErrorKind, Option<u64>),
    /// The next send throws before the engine reports any record: only a `SendFailed` follows.
    SendThrows(ErrorKind),
    /// The next send is carried out, but the connection drops before the answer.
    ReplyLost,
    /// Only these record names fail on the next send.
    Partial(Vec<String>, ErrorKind),
    /// The next request to delete the zone fails.
    DeleteZone(ErrorKind),
    /// The next fetch fails: only an error follows, no completion.
    Fetch(ErrorKind),
}

#[derive(Debug, Clone)]
struct CloudRecord {
    raw: RawRecord,
    tag: u64,
}

#[derive(Debug, Clone)]
enum Change {
    Saved(String, String),
    Deleted(String, String),
    /// A deletion iCloud has since forgotten; keeps every checkpoint's position valid.
    Forgotten,
    ZoneDeleted,
    EncryptedDataReset,
}

#[derive(Default)]
struct Inner {
    records: BTreeMap<String, CloudRecord>,
    log: Vec<Change>,
    next_tag: u64,
    zone_exists: bool,
    faults: VecDeque<Fault>,
    save_attempts: usize,
    delete_attempts: usize,
    fetches: usize,
}

/// The shared cloud. Clone it to give every device a handle.
#[derive(Clone, Default)]
pub struct MockCloud {
    inner: Arc<Mutex<Inner>>,
    /// The devices use the real session and journal, and this holds their packets.
    workspace: Option<Workspace>,
    hub: Option<Hub>,
}

impl MockCloud {
    pub fn new() -> Self {
        let cloud = Self::default();
        cloud.inner.lock().unwrap().zone_exists = true;
        cloud
    }

    /// Devices that share a workspace through the real session and journal instead of this cloud.
    /// Only its faults are used.
    pub fn journal() -> Self {
        Self {
            workspace: Some(Workspace::new()),
            ..Self::new()
        }
    }

    /// Run each device on a separate copy of the journal until both have written.
    pub fn separate_mirrors(&self, first: impl FnOnce(), second: impl FnOnce()) {
        self.workspace
            .as_ref()
            .expect("journal")
            .separate_mirrors(first, second);
    }

    pub fn direct(hub: Hub) -> Self {
        Self {
            hub: Some(hub),
            ..Self::new()
        }
    }

    pub fn dataset(&self) -> &str {
        self.hub.as_ref().map_or("test-dataset", Hub::workspace)
    }

    pub fn records(&self) -> Vec<RawRecord> {
        if let Some(hub) = &self.hub {
            return hub.records();
        }
        self.inner
            .lock()
            .unwrap()
            .records
            .values()
            .filter(|r| r.raw.name != "setting.sync.dataset")
            .map(|r| r.raw.clone())
            .collect()
    }

    pub fn remove_device(&self, device: &str) {
        if let Some(hub) = &self.hub {
            hub.remove(device).unwrap();
        }
    }

    pub fn is_journal(&self) -> bool {
        self.workspace.is_some()
    }

    pub fn inject(&self, fault: Fault) {
        self.inner.lock().unwrap().faults.push_back(fault);
    }

    /// Server-side compaction: forget deletions, as iCloud eventually does. A device whose
    /// checkpoint predates this can no longer be told what was deleted.
    pub fn compact_deletions(&self) {
        let mut inner = self.inner.lock().unwrap();
        let Inner { log, records, .. } = &mut *inner;
        for change in log {
            // Nothing is left of a record that is gone: not even that it was once saved.
            let gone = match change {
                Change::Saved(name, _) => !records.contains_key(name),
                Change::Deleted(..) => true,
                Change::Forgotten | Change::ZoneDeleted | Change::EncryptedDataReset => false,
            };
            if gone {
                *change = Change::Forgotten;
            }
        }
    }

    /// Another Mac deletes all data in iCloud. A fetch says so once per checkpoint, and again to
    /// a device that starts without one, until something is saved there again.
    pub fn delete_zone(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.records.clear();
        inner.log.fill(Change::Forgotten);
        inner.log.push(Change::ZoneDeleted);
        inner.zone_exists = false;
    }

    /// The user reset their encrypted iCloud data: the zone is gone, and a fetch says why.
    pub fn reset_encrypted_data(&self) {
        self.delete_zone();
        let mut inner = self.inner.lock().unwrap();
        if let Some(last) = inner.log.last_mut() {
            *last = Change::EncryptedDataReset;
        }
    }

    /// What a Mac that looks only after the zone was made again is told: nothing of the deletion.
    pub fn delete_zone_silently(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.records.clear();
        inner.log.fill(Change::Forgotten);
        inner.zone_exists = false;
    }

    pub fn delete_zone_contents(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.records.clear();
        inner.log.clear();
        inner.zone_exists = false;
    }

    /// The items in the cloud. The marker that names the data is not one; see `record`.
    pub fn names(&self) -> Vec<String> {
        if let Some(hub) = &self.hub {
            return hub.records().into_iter().map(|r| r.name).collect();
        }
        self.inner
            .lock()
            .unwrap()
            .records
            .keys()
            .filter(|name| *name != "setting.sync.dataset")
            .cloned()
            .collect()
    }

    pub fn record(&self, name: &str) -> Option<RawRecord> {
        if let Some(hub) = &self.hub {
            return hub.records().into_iter().find(|r| r.name == name);
        }
        self.inner
            .lock()
            .unwrap()
            .records
            .get(name)
            .map(|r| r.raw.clone())
    }

    pub fn save_attempts(&self) -> usize {
        self.inner.lock().unwrap().save_attempts
    }

    pub fn delete_attempts(&self) -> usize {
        self.inner.lock().unwrap().delete_attempts
    }

    pub fn fetches(&self) -> usize {
        self.inner.lock().unwrap().fetches
    }

    /// Writes a record as if another Mac had uploaded it.
    pub fn put_from_elsewhere(&self, mut raw: RawRecord, writer: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.next_tag += 1;
        let tag = inner.next_tag;
        raw.system_fields = tag.to_le_bytes().to_vec();
        // The server's clock: it only moves forward, and says nothing about any Mac's.
        raw.server_modified_ms = Some(tag as i64);
        inner
            .log
            .push(Change::Saved(raw.name.clone(), writer.to_string()));
        inner
            .records
            .insert(raw.name.clone(), CloudRecord { raw, tag });
    }

    pub fn delete_from_elsewhere(&self, name: &str, writer: &str) {
        let mut inner = self.inner.lock().unwrap();
        inner.records.remove(name);
        inner
            .log
            .push(Change::Deleted(name.to_string(), writer.to_string()));
    }
}

/// One Mac's connection to the cloud.
pub struct MockTransport {
    cloud: MockCloud,
    pub device: String,
    pub user_hash: Option<String>,
    events: VecDeque<TransportEvent>,
    staged: Vec<StagedChange>,
    token: usize,
    /// Whether this Mac is told about its own uploads when it fetches.
    pub echo_own: bool,
    /// CloudKit sends no state update for a fetch that found nothing new; only "fetch complete".
    pub quiet_empty_fetch: bool,
    pub commands: Vec<TransportCommand>,
    /// Commands wait until [`Self::run_command`] carries them out one at a time, as the bridge
    /// does: a fetch can still be out while the core asks for more.
    pub manual: bool,
    /// Nothing reaches the cloud.
    pub offline: bool,
    pub upload_interval_ms: i64,
    /// A delete is refused when the record was saved again since this Mac last saw it, as by a
    /// shared workspace. iCloud carries it out.
    pub checks_deletes: bool,
    line: Option<Line>,
    direct: Option<super::hub::Session>,
    queued: VecDeque<TransportCommand>,
}

impl MockTransport {
    pub fn new(cloud: &MockCloud, device: &str, user_hash: &str) -> Self {
        Self {
            cloud: cloud.clone(),
            device: device.to_string(),
            user_hash: Some(user_hash.to_string()),
            events: VecDeque::new(),
            staged: Vec::new(),
            token: 0,
            echo_own: false,
            quiet_empty_fetch: false,
            commands: Vec::new(),
            manual: false,
            offline: false,
            upload_interval_ms: 0,
            checks_deletes: false,
            direct: None,
            line: cloud.workspace.as_ref().map(Line::new),
            queued: VecDeque::new(),
        }
    }

    pub fn for_store(cloud: &MockCloud, device: &str, user_hash: &str, store: SharedStore) -> Self {
        let mut transport = Self::new(cloud, device, user_hash);
        if let Some(hub) = &cloud.hub {
            let client = hub.pair(device, Device::Computer).unwrap();
            transport.direct = Some(super::hub::Session::new(client, store));
        }
        transport
    }

    /// Carries out the oldest waiting command; `false` when none waits.
    pub fn run_command(&mut self) -> bool {
        match self.queued.pop_front() {
            Some(command) => {
                self.execute(command);
                true
            }
            None => false,
        }
    }

    pub fn has_queued(&self) -> bool {
        !self.queued.is_empty()
    }

    // The real worker can wait while the host saves the first listing.
    // In the single-threaded rig that means letting the host take its
    // outstanding events before running the next queued command.
    fn resume(&mut self) {
        if self.direct.is_some() && !self.manual {
            while self.events.is_empty() && self.run_command() {}
        }
    }

    /// The oldest event not yet delivered.
    pub fn take_event(&mut self) -> Option<TransportEvent> {
        self.resume();
        self.events.pop_front()
    }

    pub fn take_events(&mut self) -> Vec<TransportEvent> {
        self.resume();
        self.events.drain(..).collect()
    }

    pub fn set_user_hash(&mut self, user_hash: Option<&str>) {
        self.user_hash = user_hash.map(str::to_owned);
    }

    pub fn sign_out(&mut self) {
        self.user_hash = None;
        self.events
            .push_back(TransportEvent::AccountChange(AccountChange::SignOut));
    }

    pub fn sign_in(&mut self, user_hash: &str) {
        self.user_hash = Some(user_hash.to_string());
        self.events
            .push_back(TransportEvent::AccountChange(AccountChange::SignIn {
                user_hash: user_hash.to_string(),
            }));
        self.staged.clear();
    }

    pub fn zone_event(&mut self, event: ZoneEvent) {
        self.events.push_back(TransportEvent::Zone(event));
    }

    fn account_event(&self) -> TransportEvent {
        TransportEvent::Account(match &self.user_hash {
            Some(hash) => AccountStatus::Available {
                user_hash: hash.clone(),
            },
            None => AccountStatus::NoAccount,
        })
    }

    fn fail_all(&mut self, kind: ErrorKind, retry_after_s: Option<u64>) {
        let failed = std::mem::take(&mut self.staged)
            .into_iter()
            .map(|change| SendFailure {
                outbox_seq: change.outbox_seq,
                name: change.name.render(),
                kind,
                retry_after_s,
                message: format!("{kind:?}"),
                server_record: None,
            })
            .collect();
        self.events.push_back(TransportEvent::Sent {
            saved: Vec::new(),
            deleted: Vec::new(),
            failed,
        });
    }

    fn send_staged(&mut self) {
        let fault = self.cloud.inner.lock().unwrap().faults.pop_front();
        let mut partial: Vec<String> = Vec::new();
        let mut partial_kind = ErrorKind::Unknown;
        let mut reply_lost = false;
        match fault {
            Some(Fault::Send(kind, retry)) => return self.fail_all(kind, retry),
            Some(Fault::SendThrows(kind)) => {
                self.staged.clear();
                self.events.push_back(TransportEvent::SendFailed {
                    kind,
                    message: format!("{kind:?}"),
                });
                return;
            }
            Some(Fault::ReplyLost) => reply_lost = true,
            Some(Fault::Partial(names, kind)) => {
                partial = names;
                partial_kind = kind;
            }
            Some(other @ (Fault::DeleteZone(_) | Fault::Fetch(_))) => {
                // Not for a send: leave it for what follows.
                self.cloud.inner.lock().unwrap().faults.push_front(other);
            }
            None => {}
        }
        if !self.cloud.inner.lock().unwrap().zone_exists {
            return self.fail_all(ErrorKind::ZoneNotFound, None);
        }
        let mut saved = Vec::new();
        let mut deleted = Vec::new();
        let mut failed = Vec::new();
        let mut inner = self.cloud.inner.lock().unwrap();
        // Layouts whose deletion is refused, and with it that of all that is on them.
        let mut kept: Vec<String> = Vec::new();
        self.staged
            .sort_by_key(|change| change.name.kind != EntityKind::Layout);
        for change in std::mem::take(&mut self.staged) {
            let name = change.name.render();
            let fail = |kind: ErrorKind, server: Option<RawRecord>| SendFailure {
                outbox_seq: change.outbox_seq,
                name: name.clone(),
                kind,
                retry_after_s: None,
                message: format!("{kind:?}"),
                server_record: server,
            };
            if partial.contains(&name) {
                failed.push(fail(partial_kind, None));
                continue;
            }
            match &change.op {
                StagedOp::Delete { system_fields } => {
                    inner.delete_attempts += 1;
                    if self.checks_deletes
                        && let Some(server) = inner.records.get(&name)
                        && (system_fields.as_ref() != Some(&server.raw.system_fields)
                            || layout_of(&change.name, &server.raw)
                                .is_some_and(|layout| kept.contains(&layout)))
                    {
                        kept.push(name.clone());
                        let server = server.raw.clone();
                        failed.push(fail(ErrorKind::ServerRecordChanged, Some(server)));
                        continue;
                    }
                    inner.records.remove(&name);
                    inner
                        .log
                        .push(Change::Deleted(name.clone(), self.device.clone()));
                    deleted.push(SentDeleted {
                        outbox_seq: change.outbox_seq,
                        name,
                    });
                }
                StagedOp::Save {
                    record,
                    system_fields,
                } => {
                    inner.save_attempts += 1;
                    let known = inner.records.get(&name).cloned();
                    let held_tag = system_fields
                        .as_ref()
                        .and_then(|bytes| bytes.as_slice().try_into().ok())
                        .map(u64::from_le_bytes);
                    match (known, held_tag) {
                        (Some(server), held) if held != Some(server.tag) => {
                            failed.push(fail(ErrorKind::ServerRecordChanged, Some(server.raw)));
                            continue;
                        }
                        (None, Some(_)) => {
                            failed.push(fail(ErrorKind::UnknownItem, None));
                            continue;
                        }
                        _ => {}
                    }
                    inner.next_tag += 1;
                    let tag = inner.next_tag;
                    let fields = tag.to_le_bytes().to_vec();
                    let raw = RawRecord {
                        name: name.clone(),
                        schema_version: record.schema_version,
                        revision: record.revision,
                        origin_device: record.origin_device.clone(),
                        modified_ms: record.modified_ms,
                        server_modified_ms: Some(tag as i64),
                        payload: record.payload.clone(),
                        system_fields: fields.clone(),
                    };
                    inner.records.insert(name.clone(), CloudRecord { raw, tag });
                    inner
                        .log
                        .push(Change::Saved(name.clone(), self.device.clone()));
                    saved.push(SentSaved {
                        outbox_seq: change.outbox_seq,
                        name,
                        system_fields: fields,
                        server_modified_ms: Some(tag as i64),
                    });
                }
            }
        }
        drop(inner);
        if reply_lost {
            self.events.push_back(TransportEvent::SendFailed {
                kind: ErrorKind::Network,
                message: "no answer".into(),
            });
            return;
        }
        self.events.push_back(TransportEvent::Sent {
            saved,
            deleted,
            failed,
        });
    }

    fn fetch(&mut self, id: u64) {
        let failing = {
            let mut inner = self.cloud.inner.lock().unwrap();
            match inner.faults.front() {
                Some(Fault::Fetch(_)) => inner.faults.pop_front(),
                _ => None,
            }
        };
        if let Some(Fault::Fetch(kind)) = failing {
            self.events.push_back(TransportEvent::FetchFailed {
                id,
                kind,
                message: format!("{kind:?}"),
            });
            return;
        }
        let inner = self.cloud.inner.lock().unwrap();
        let mut order: Vec<(String, bool)> = Vec::new();
        for change in &inner.log[self.token.min(inner.log.len())..] {
            let (name, writer, _deleted) = match change {
                Change::Saved(name, writer) => (name, writer, false),
                Change::Deleted(name, writer) => (name, writer, true),
                Change::Forgotten | Change::ZoneDeleted | Change::EncryptedDataReset => continue,
            };
            // A catch-up from no checkpoint lists everything, this Mac's own writes included.
            if writer == &self.device && !self.echo_own && self.token > 0 {
                continue;
            }
            if !order.iter().any(|(n, _)| n == name) {
                order.push((name.clone(), false));
            }
        }
        let mut records = Vec::new();
        let mut deletions = Vec::new();
        for (name, _) in order {
            match inner.records.get(&name) {
                Some(record) => records.push(record.raw.clone()),
                None => deletions.push(name),
            }
        }
        let unseen = &inner.log[self.token.min(inner.log.len())..];
        let gone = unseen
            .iter()
            .rposition(|change| matches!(change, Change::ZoneDeleted | Change::EncryptedDataReset))
            .filter(|&at| {
                !unseen[at..]
                    .iter()
                    .any(|change| matches!(change, Change::Saved(..)))
            });
        if let Some(at) = gone {
            let event = match unseen[at] {
                Change::EncryptedDataReset => ZoneEvent::EncryptedDataReset,
                _ => ZoneEvent::Deleted,
            };
            self.events.push_back(TransportEvent::Zone(event));
        }
        let new_token = inner.log.len();
        drop(inner);
        self.cloud.inner.lock().unwrap().fetches += 1;
        self.token = new_token;
        let found_nothing = records.is_empty() && deletions.is_empty();
        if !found_nothing {
            self.events
                .push_back(TransportEvent::Fetched { records, deletions });
        }
        if !(self.quiet_empty_fetch && found_nothing) {
            self.events.push_back(TransportEvent::State(
                (new_token as u64).to_le_bytes().to_vec(),
            ));
        }
        self.events.push_back(TransportEvent::FetchComplete { id });
    }
}

impl SyncTransport for MockTransport {
    fn explicit_deletions_only(&self) -> bool {
        self.line.is_some() || self.direct.is_some()
    }

    fn upload_interval_ms(&self) -> i64 {
        self.upload_interval_ms
    }

    fn send(&mut self, command: TransportCommand) {
        self.commands.push(command.clone());
        if self.manual {
            self.queued.push_back(command);
            return;
        }
        if let Some(session) = &self.direct {
            if matches!(
                command,
                TransportCommand::Start { .. } | TransportCommand::Stop
            ) {
                self.queued.clear();
            } else if !self.queued.is_empty() || session.waiting_for_first_save(&command) {
                self.queued.push_back(command);
                return;
            }
        }
        self.execute(command);
    }

    /// The mock's tag is its server time.
    fn server_modified(&self, system_fields: &[u8]) -> Option<i64> {
        if self.direct.is_some() {
            return crate::sync::hub::Tag::read(system_fields).map(|t| t.seq);
        }
        if self.line.is_some() {
            return super::portable::generation(system_fields);
        }
        let tag = u64::from_le_bytes(system_fields.try_into().ok()?);
        i64::try_from(tag).ok()
    }
}

impl MockTransport {
    /// What becomes of `command` on the way to the workspace, as [`Fault`] says.
    fn trouble(&self, command: &TransportCommand) -> Trouble {
        if self.offline {
            return Trouble::Offline;
        }
        let mut inner = self.cloud.inner.lock().unwrap();
        let trouble = match (command, inner.faults.front()) {
            (TransportCommand::Send, Some(Fault::ReplyLost)) => Trouble::ReplyLost,
            (TransportCommand::Send, Some(Fault::Send(..) | Fault::SendThrows(_)))
            | (TransportCommand::Fetch { .. }, Some(Fault::Fetch(_))) => Trouble::Offline,
            _ => return Trouble::None,
        };
        inner.faults.pop_front();
        trouble
    }

    fn execute(&mut self, command: TransportCommand) {
        if self.direct.is_some() {
            let trouble = self.trouble(&command);
            if let Some(line) = &mut self.direct {
                self.events.extend(line.simulate(command, trouble));
            }
            return;
        }
        if !matches!(command, TransportCommand::AccountCheck) && self.line.is_some() {
            let trouble = self.trouble(&command);
            if let Some(line) = &mut self.line {
                self.events.extend(line.run(command, trouble));
            }
            return;
        }
        match command {
            TransportCommand::Send if self.offline => self.fail_all(ErrorKind::Network, None),
            TransportCommand::Fetch { id } if self.offline => {
                self.events.push_back(TransportEvent::FetchFailed {
                    id,
                    kind: ErrorKind::Network,
                    message: String::new(),
                });
            }
            TransportCommand::Start { engine_state, .. } => {
                self.token = engine_state
                    .as_deref()
                    .and_then(|bytes| bytes.try_into().ok())
                    .map_or(0, |bytes| u64::from_le_bytes(bytes) as usize);
                self.staged.clear();
                self.events.push_back(TransportEvent::Ready);
            }
            TransportCommand::AccountCheck => {
                let event = self.account_event();
                self.events.push_back(event);
            }
            TransportCommand::EnsureZone => self.cloud.inner.lock().unwrap().zone_exists = true,
            TransportCommand::Stage {
                account_hash,
                changes,
            } => {
                // Never stage data bound to one account for another account's database.
                if self.user_hash.as_deref() != Some(account_hash.as_str()) {
                    return;
                }
                for change in changes {
                    self.staged.retain(|existing| existing.name != change.name);
                    self.staged.push(change);
                }
            }
            TransportCommand::Send => self.send_staged(),
            TransportCommand::Fetch { id } => self.fetch(id),
            TransportCommand::DeleteZone => {
                let failing = {
                    let mut inner = self.cloud.inner.lock().unwrap();
                    match inner.faults.front() {
                        Some(Fault::DeleteZone(_)) => inner.faults.pop_front(),
                        _ => None,
                    }
                };
                if let Some(Fault::DeleteZone(kind)) = failing {
                    self.events.push_back(TransportEvent::Error {
                        kind,
                        message: String::new(),
                    });
                } else {
                    self.cloud.delete_zone();
                    self.events.push_back(TransportEvent::ZoneDeleted);
                }
            }
            TransportCommand::Stop => {}
        }
    }
}

/// The record of the layout a drawing is on.
fn layout_of(name: &RecordName, raw: &RawRecord) -> Option<String> {
    let layout = match name.kind {
        EntityKind::LayoutDrawing => name.layout_drawing_parts()?.0,
        EntityKind::SyncedDrawing => serde_json::from_slice::<serde_json::Value>(&raw.payload)
            .ok()?
            .pointer("/scope/layout")?
            .as_u64()?,
        _ => return None,
    };
    Some(format!("layout.{layout}"))
}

pub fn name_of(kind: crate::sync::record::policy::EntityKind, id: &str) -> String {
    RecordName::new(kind, id).unwrap().render()
}
