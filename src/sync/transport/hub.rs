//! The PC uses the same protocol as every other device. One worker owns its
//! staged batch and position. No database work runs in SyncTransport::send.

use super::{
    AccountStatus, ErrorKind, EventSink, RawRecord, SendFailure, SentDeleted, SentSaved,
    StagedChange, StagedOp, SyncTransport, TransportCommand as Command, TransportEvent as Event,
    TransportFactory,
};
use crate::store::{SharedStore, sync::SyncState};
use crate::sync::hub::{
    Change, Client, Device, Fault, HUB_BYTES, Outcome, PUSH_BYTES, PUSH_ITEMS, Push, Tag, Value,
};
use crate::sync::record::{RecordName, SCHEMA_VERSION};
use local_charts_market_core::lock::lock;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Fault>;

/// The Store is the client's, separate from the hub connection. It is where
/// SyncCore records what actually applied, including across a restart.
pub(crate) fn factory(client: Client, store: SharedStore) -> Result<impl TransportFactory> {
    // A phone sees only previews. Its omissions can never stand for things
    // deleted from a computer's profile.
    if client.kind() != Device::Computer {
        return Err(Fault::Forbidden);
    }
    Ok(Factory { client, store })
}

struct Factory {
    client: Client,
    store: SharedStore,
}

impl TransportFactory for Factory {
    fn environment(&self) -> std::result::Result<String, String> {
        // Enable just the three device-sync categories before the first scan.
        Ok(crate::sync::hub::ENVIRONMENT.to_owned())
    }

    fn create(&self, events: EventSink) -> Box<dyn SyncTransport + Send> {
        let mut session = Session::new(self.client.clone(), self.store.clone());
        let (tx, rx) = mpsc::channel::<(u64, Command)>();
        let epoch = Arc::new(AtomicU64::new(0));
        let worker = Worker {
            tx,
            epoch: epoch.clone(),
            events: events.clone(),
        };
        let _ = std::thread::Builder::new()
            .name("pc-sync".into())
            .spawn(move || {
                while let Ok((serial, command)) = rx.recv() {
                    let active = || epoch.load(Ordering::Acquire) == serial;
                    // SyncCore counts every Start and ignores checkpoints
                    // until each has answered, even one superseded in the queue.
                    if matches!(command, Command::Start { .. }) {
                        for event in session.run(command, &active) {
                            events(event);
                        }
                    } else if active() {
                        // AccountCheck can queue the first fetch and upload
                        // together. Only the worker waits for the host to
                        // commit the initial listing. If the disk write
                        // failed, return the normal refusal and retry later.
                        let started = Instant::now();
                        let mut pause = Duration::from_millis(1);
                        while active()
                            && session.waiting_for_first_save(&command)
                            && started.elapsed() < Duration::from_secs(1)
                        {
                            std::thread::park_timeout(pause);
                            pause = (pause * 2).min(Duration::from_millis(50));
                        }
                        if !active() {
                            continue;
                        }
                        for event in session.run(command, &active) {
                            if active() {
                                events(event);
                            }
                        }
                    }
                }
            });
        Box::new(worker)
    }
}

struct Worker {
    tx: mpsc::Sender<(u64, Command)>,
    epoch: Arc<AtomicU64>,
    events: EventSink,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }
}

impl SyncTransport for Worker {
    fn explicit_deletions_only(&self) -> bool {
        true
    }

    fn send(&mut self, command: Command) {
        let serial = if matches!(command, Command::Stop | Command::Start { .. }) {
            self.epoch.fetch_add(1, Ordering::AcqRel) + 1
        } else {
            self.epoch.load(Ordering::Acquire)
        };
        if let Err(error) = self.tx.send((serial, command)) {
            (self.events)(failure(&error.0.1, Fault::Interrupted));
        }
    }

    fn server_modified(&self, fields: &[u8]) -> Option<i64> {
        Tag::read(fields).map(|t| t.seq)
    }
}

fn kind(fault: Fault) -> ErrorKind {
    match fault {
        Fault::Full => ErrorKind::Quota,
        Fault::PushTooLarge | Fault::TooManyItems | Fault::RecordTooLarge => ErrorKind::TooLarge,
        Fault::Storage => ErrorKind::Storage,
        Fault::Interrupted | Fault::OutOfOrder => ErrorKind::Network,
        Fault::Random => ErrorKind::Unknown,
        _ => ErrorKind::Permission,
    }
}

fn failure(command: &Command, fault: Fault) -> Event {
    let kind = kind(fault);
    let message = format!("direct-sync/{fault:?}");
    match command {
        Command::AccountCheck => Event::Account(AccountStatus::TemporarilyUnavailable),
        Command::Fetch { id } => Event::FetchFailed {
            id: *id,
            kind,
            message,
        },
        Command::Send => Event::SendFailed { kind, message },
        _ => Event::Error { kind, message },
    }
}

pub(super) struct Session {
    client: Client,
    store: SharedStore,
    cursor: Option<Tag>,
    acknowledged: Option<Tag>,
    turn: Option<[u8; 16]>,
    staged: BTreeMap<String, StagedChange>,
    stopped: bool,
    bad_stage: bool,
}

impl Session {
    pub(super) fn new(client: Client, store: SharedStore) -> Self {
        Self {
            client,
            store,
            cursor: None,
            acknowledged: None,
            turn: None,
            staged: BTreeMap::new(),
            stopped: true,
            bad_stage: false,
        }
    }

    #[cfg(test)]
    pub(super) fn simulate(
        &mut self,
        command: Command,
        trouble: super::portable::memory::Trouble,
    ) -> Vec<Event> {
        use super::portable::memory::Trouble;
        if matches!(trouble, Trouble::Offline)
            && matches!(command, Command::Send | Command::Fetch { .. })
        {
            if matches!(command, Command::Send) {
                self.staged.clear();
            }
            return vec![failure(&command, Fault::Interrupted)];
        }
        let events = self.run(command, &|| true);
        if matches!(trouble, Trouble::ReplyLost) {
            return vec![failure(&Command::Send, Fault::Interrupted)];
        }
        events
    }

    pub(super) fn run(&mut self, command: Command, active: &dyn Fn() -> bool) -> Vec<Event> {
        match command {
            Command::Start { engine_state, .. } => {
                self.staged.clear();
                self.bad_stage = false;
                self.turn = None;
                self.acknowledged = None;
                self.cursor = engine_state.as_deref().and_then(Tag::read);
                self.stopped = engine_state.is_some() && self.cursor.is_none();
                vec![Event::Ready]
            }
            Command::AccountCheck => vec![Event::Account(AccountStatus::Available {
                user_hash: self.client.workspace().into(),
            })],
            Command::Stop => {
                self.stopped = true;
                self.staged.clear();
                vec![]
            }
            Command::EnsureZone => vec![],
            Command::DeleteZone => vec![failure(&command, Fault::Forbidden)],
            Command::Stage {
                account_hash,
                changes,
            } => {
                if self.stopped || account_hash != self.client.workspace() {
                    self.bad_stage = true;
                    self.staged.clear();
                } else {
                    for change in changes {
                        self.staged.insert(change.name.render(), change);
                    }
                }
                vec![]
            }
            Command::Fetch { id } => self
                .fetch(id, active)
                .unwrap_or_else(|e| vec![failure(&command, e)]),
            Command::Send => self
                .send(active)
                .unwrap_or_else(|e| vec![failure(&command, e)]),
        }
    }

    fn saved(state: &SyncState) -> Option<Tag> {
        if state.engine_state_account_hash != state.account_hash {
            return None;
        }
        state.engine_state.as_deref().and_then(Tag::read)
    }

    // A first upload has no older approved position it can use. It must
    // follow the application of the first listing, even on an empty PC.
    pub(super) fn waiting_for_first_save(&self, command: &Command) -> bool {
        matches!(command, Command::Send)
            && !self.stopped
            && !self.bad_stage
            && self.acknowledged.is_none()
            && self.cursor.is_some()
            && self.turn.is_some()
            && lock(&self.store)
                .sync_state()
                .ok()
                .flatten()
                .is_some_and(|state| {
                    state.enabled
                        && state.initial_sync_done
                        && state.account_hash.as_deref() == Some(self.client.workspace())
                        && Self::saved(&state) != self.cursor
                })
    }

    /// A lost response or a crash after applying the data but before saving
    /// State leaves this position behind. Never acknowledge on delivery.
    fn checkpoint(&mut self, fetching: bool) -> Result<bool> {
        if self.stopped {
            return Err(Fault::Restored);
        }
        let state = lock(&self.store).sync_state()?.ok_or(Fault::Storage)?;
        if !state.enabled || state.account_hash.as_deref() != Some(self.client.workspace()) {
            return Err(Fault::Unpaired);
        }
        if self.cursor.is_some() && self.acknowledged != self.cursor {
            let saved = Self::saved(&state);
            if self.cursor != saved {
                if !fetching {
                    // The core can send while a fetch is in flight. The hub
                    // still requires an earlier approved checkpoint. Do not
                    // acknowledge the new one on the strength of a send.
                    return Ok(state.initial_sync_done);
                }
                // The next fetch is also how the engine retries a failed
                // checkpoint write. Replay from disk, never skip past it.
                self.cursor = saved;
            }
        }
        if let Some(cursor) = self.cursor
            && self.acknowledged != Some(cursor)
            && state.initial_sync_done
        {
            match self.client.acknowledge(cursor) {
                Ok(()) => self.acknowledged = Some(cursor),
                // Fetch checks the hub receipt again, refuses future positions
                // and requests a full review for an obsolete local checkpoint.
                Err(Fault::Review | Fault::Restored) if fetching => {}
                Err(error) => return Err(error),
            }
        }
        Ok(state.initial_sync_done)
    }

    fn marker(&self) -> RawRecord {
        RawRecord {
            name: "setting.sync.dataset".into(),
            schema_version: SCHEMA_VERSION,
            revision: 1,
            origin_device: self.client.workspace().into(),
            modified_ms: 0,
            server_modified_ms: Some(0),
            payload: serde_json::json!({"id":self.client.workspace()})
                .to_string()
                .into_bytes(),
            system_fields: Vec::new(),
        }
    }

    fn fetch(&mut self, id: u64, active: &dyn Fn() -> bool) -> Result<Vec<Event>> {
        self.checkpoint(true)?;
        let listing = self.client.fetch(self.cursor)?;
        if !active() {
            return Err(Fault::Interrupted);
        }
        let mut records = Vec::new();
        let mut deleted = BTreeSet::new();
        for row in listing.rows {
            if row.value.is_none() {
                deleted.insert(row.name);
            } else if let Some(raw) = row.raw() {
                records.push(raw);
            }
        }
        if listing.full {
            self.full_listing(&records, &mut deleted, listing.review)?;
            records.insert(0, self.marker());
        }
        if !active() {
            return Err(Fault::Interrupted);
        }
        self.turn = Some(listing.turn);
        let moved = self.cursor != Some(listing.cursor);
        self.cursor = Some(listing.cursor);
        let mut events = Vec::new();
        if !records.is_empty() || !deleted.is_empty() {
            events.push(Event::Fetched {
                records,
                deletions: deleted.into_iter().collect(),
            });
        }
        // State asks the host to write its profile. Empty polls with the
        // same durable cursor only have to report completion.
        if moved || listing.full {
            events.push(Event::State(listing.cursor.bytes()));
        }
        events.push(Event::StorageUse {
            percent: (100 * listing.used / HUB_BYTES) as u8,
        });
        events.push(Event::FetchComplete { id });
        Ok(events)
    }

    /// A full listing is authoritative even after compacting marks. Tell the
    /// core about omissions explicitly, including when rejoining a workspace.
    /// During review it holds these deletions with the records until approval.
    fn full_listing(
        &self,
        records: &[RawRecord],
        deleted: &mut BTreeSet<String>,
        review: bool,
    ) -> Result<()> {
        let store = lock(&self.store);
        let present: BTreeSet<_> = records.iter().map(|r| r.name.as_str()).collect();
        store.in_transaction(|| {
            let mut state = store.sync_state()?.ok_or(Fault::Storage)?;
            if state.account_hash.as_deref() != Some(self.client.workspace()) {
                return Err(Fault::Unpaired);
            }
            if review && state.initial_sync_done {
                store.remember_agreed(self.client.workspace())?;
                state.initial_sync_done = false;
                store.save_sync_state(&state)?;
            }
            let mut known = store
                .synced_entities()?
                .into_iter()
                .filter_map(|(kind, id)| RecordName::new(kind, id))
                .map(|n| n.render())
                .collect::<Vec<_>>();
            known.extend(store.inbox()?.into_iter().map(|r| r.record_name));
            if !state.initial_sync_done {
                known.extend(store.agreed_when_left()?.into_keys());
            }
            deleted.extend(
                known
                    .into_iter()
                    .filter(|s| !present.contains(s.as_str()) && crate::sync::hub::allowed(s)),
            );
            Ok(())
        })
    }

    fn send(&mut self, active: &dyn Fn() -> bool) -> Result<Vec<Event>> {
        let staged = std::mem::take(&mut self.staged);
        if std::mem::take(&mut self.bad_stage) {
            return Err(Fault::Forbidden);
        }
        if !self.checkpoint(false)? {
            return Err(Fault::Review);
        }
        let mut sent = Sent::default();
        // One push for all deletions. Never split a layout from its drawings.
        // The engine batches edits by count, so a stage of large images may
        // need several independent pushes even below the item limit.
        let (deletes, edits): (Vec<_>, Vec<_>) = staged
            .into_values()
            .partition(|c| matches!(c.op, StagedOp::Delete { .. }));
        let mut batch = Vec::new();
        let mut bytes = 0;
        for change in deletes.into_iter().chain(edits) {
            let seq = change.outbox_seq;
            if change.name.render() == "setting.sync.dataset" {
                sent.fail(
                    seq,
                    change.name.render(),
                    ErrorKind::ServerRecordChanged,
                    Some(self.marker()),
                );
                continue;
            }
            let edit = matches!(change.op, StagedOp::Save { .. });
            let name = change.name.render();
            let checked = prepare(change).and_then(|item| {
                let size = item.size(Device::Computer)?;
                Ok((item, size))
            });
            let (item, size) = match checked {
                Ok(item) => item,
                Err(fault) if edit => {
                    // Refuse this one before proposing a push. A local edit
                    // that cannot fit must not block all the others forever.
                    sent.fail(seq, name, kind(fault), None);
                    continue;
                }
                Err(fault) => return Err(fault),
            };
            if edit && !batch.is_empty() && (batch.len() >= PUSH_ITEMS || bytes + size > PUSH_BYTES)
            {
                self.commit(std::mem::take(&mut batch), &mut sent, active)?;
                bytes = 0;
            }
            bytes += size;
            batch.push((seq, item));
        }
        if !batch.is_empty() {
            self.commit(batch, &mut sent, active)?;
        }
        Ok(vec![Event::Sent {
            saved: sent.saved,
            deleted: sent.deleted,
            failed: sent.failed,
        }])
    }

    fn commit(
        &mut self,
        batch: Vec<(i64, Change)>,
        sent: &mut Sent,
        active: &dyn Fn() -> bool,
    ) -> Result<()> {
        let (mut seqs, changes): (Vec<_>, Vec<_>) = batch.into_iter().unzip();
        let mut request = Push::new(self.turn.ok_or(Fault::Interrupted)?, changes)?;
        loop {
            if !active() {
                return Err(Fault::Interrupted);
            }
            let answer = self.client.push(&request)?;
            self.turn = Some(answer.turn);
            match answer.outcome {
                Outcome::Full => {
                    // The whole push failed. Let deletions retry while the
                    // saves back off for quota, or the same oversized batch
                    // could permanently prevent reclaiming space.
                    let has_saves = request.changes.iter().any(|c| c.value.is_some());
                    for (seq, change) in seqs.into_iter().zip(request.changes) {
                        let kind = if has_saves && change.value.is_none() {
                            ErrorKind::BatchFailed
                        } else {
                            ErrorKind::Quota
                        };
                        sent.fail(seq, change.name, kind, None);
                    }
                    return Ok(());
                }
                Outcome::Committed(first) => {
                    for (i, change) in request.changes.into_iter().enumerate() {
                        let outbox_seq = seqs[i];
                        let name = change.name;
                        if change.value.is_none() {
                            sent.deleted.push(SentDeleted { outbox_seq, name });
                        } else {
                            sent.save(outbox_seq, name, first.offset(i));
                        }
                    }
                    return Ok(());
                }
                Outcome::Conflict(conflicts) => {
                    // A lost answer requeues its rows behind newer work. A retry can
                    // therefore include both landed and unsent records. Recognize
                    // exact saves (including the author, revision and timestamp)
                    // without rewriting them or blocking the rest of the stage.
                    let mut landed = BTreeMap::new();
                    // The core clears system fields on deletion. A new edit can
                    // replace that tombstone only after it was durably seen.
                    let mut failed = BTreeMap::new();
                    for conflict in conflicts {
                        let change = &mut request.changes[conflict.index];
                        if let Some(row) = &conflict.current
                            && row.value.is_some()
                            && row.value == change.value
                        {
                            landed.insert(conflict.index, row.tag);
                            continue;
                        }
                        if let Some(row) = &conflict.current
                            && row.value.is_none()
                            && change.expected.is_none()
                            && self.acknowledged.is_some_and(|t| row.tag.seq <= t.seq)
                        {
                            change.expected = Some(row.tag);
                            continue;
                        }
                        failed.insert(conflict.index, conflict.current.and_then(|r| r.raw()));
                    }
                    let mut retry = Vec::new();
                    let retry_rest = failed.is_empty();
                    for (i, change) in request.changes.into_iter().enumerate() {
                        let seq = seqs[i];
                        if let Some(tag) = landed.remove(&i) {
                            sent.save(seq, change.name, tag);
                            continue;
                        }
                        if retry_rest {
                            retry.push((seq, change));
                            continue;
                        }
                        let name = change.name;
                        match failed.remove(&i) {
                            Some(Some(record)) if record.schema_version > SCHEMA_VERSION => {
                                sent.fail(seq, name, ErrorKind::Permission, None);
                            }
                            Some(Some(record)) => {
                                sent.fail(seq, name, ErrorKind::ServerRecordChanged, Some(record))
                            }
                            Some(None) if change.value.is_none() => {
                                sent.deleted.push(SentDeleted {
                                    outbox_seq: seq,
                                    name,
                                })
                            }
                            Some(None) => sent.fail(seq, name, ErrorKind::UnknownItem, None),
                            None => sent.fail(seq, name, ErrorKind::BatchFailed, None),
                        }
                    }
                    if retry.is_empty() {
                        return Ok(());
                    }
                    // Keep all outstanding changes together, including every deletion.
                    let (remaining, changes) = retry.into_iter().unzip();
                    seqs = remaining;
                    request = Push::new(answer.turn, changes)?;
                }
            }
        }
    }
}

fn prepare(change: StagedChange) -> Result<Change> {
    let (fields, value) = match change.op {
        StagedOp::Delete { system_fields } => (system_fields, None),
        StagedOp::Save {
            record,
            system_fields,
        } => {
            if record.name != change.name {
                return Err(Fault::Invalid);
            }
            (
                system_fields,
                Some(
                    Value {
                        schema: record.schema_version,
                        revision: record.revision,
                        origin: record.origin_device,
                        modified: record.modified_ms,
                        payload: record.payload,
                    }
                    .compact(),
                ),
            )
        }
    };
    let expected = fields
        .map(|bytes| Tag::read(&bytes).ok_or(Fault::Invalid))
        .transpose()?;
    Ok(Change {
        name: change.name.render(),
        expected,
        value,
    })
}

#[derive(Default)]
struct Sent {
    saved: Vec<SentSaved>,
    deleted: Vec<SentDeleted>,
    failed: Vec<SendFailure>,
}

impl Sent {
    fn save(&mut self, outbox_seq: i64, name: String, tag: Tag) {
        self.saved.push(SentSaved {
            outbox_seq,
            name,
            system_fields: tag.bytes(),
            server_modified_ms: Some(tag.seq),
        });
    }

    fn fail(
        &mut self,
        outbox_seq: i64,
        name: String,
        kind: ErrorKind,
        server_record: Option<RawRecord>,
    ) {
        self.failed.push(SendFailure {
            outbox_seq,
            name,
            kind,
            retry_after_s: None,
            server_record,
            message: format!("direct-sync/{kind:?}"),
        });
    }
}
