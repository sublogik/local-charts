//! A content-addressed, append-only journal. Each entity links to the heads seen
//! by the author, even if those heads were written in a multi-entity packet.
//! Arrival time, file modification time and directory order play no role.

use super::{
    CATEGORIES, Exchange, Fault, Key, MAX_BATCH, MAX_BYTES, MAX_CHANGES, MAX_COUNT, MAX_HEADS,
    Result, valid_id,
};
use crate::model::encoding::sha256_hex;
use crate::sync::engine::merge::{Outcome, Side, Stamp, merge};
use crate::sync::record::{
    MAX_PAYLOAD_BYTES, RecordName, SCHEMA_VERSION, SyncRecord, from_wire,
    policy::EntityKind,
    project::canonical_json,
    to_wire,
    validate::{Verdict, validate},
};
use crate::sync::transport::RawRecord;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    v: u8,
    changes: Vec<Change>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    pub name: String,
    pub parents: Vec<String>,
    pub value: Option<Version>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Version {
    schema: u32,
    revision: u64,
    device: String,
    modified: i64,
    data: String,
}

pub(super) fn allowed(name: &RecordName) -> bool {
    CATEGORIES.contains(&crate::sync::record::policy::category_of(
        name.kind, &name.id,
    )) && match name.kind {
        EntityKind::Setting => matches!(
            name.id.as_str(),
            "watchlist.flags" | "watchlist.symbolDisplay"
        ),
        EntityKind::LayoutDrawing => name.layout_drawing_parts().is_some(),
        EntityKind::DrawingAsset => valid_id(&name.id),
        EntityKind::Watchlist if name.id == crate::sync::record::FAVORITES_ID => true,
        _ => name
            .id
            .parse::<u64>()
            .is_ok_and(|id| id.to_string() == name.id),
    }
}

impl Version {
    pub(super) fn from_record(record: &SyncRecord) -> Result<Self> {
        if !allowed(&record.name) || record.payload.len() > MAX_PAYLOAD_BYTES {
            return Err(Fault::Invalid);
        }
        Ok(Self {
            schema: record.schema_version,
            revision: record.revision,
            device: record.origin_device.clone(),
            modified: record.modified_ms,
            data: STANDARD.encode(&record.payload),
        })
    }

    fn stamp(&self) -> Stamp {
        Stamp::new(self.revision, self.modified, &self.device)
    }

    fn raw(&self, name: &str, count: i64, tag: Vec<u8>) -> Result<RawRecord> {
        let payload = STANDARD.decode(&self.data).map_err(|_| Fault::Invalid)?;
        if payload.len() > MAX_PAYLOAD_BYTES
            || self.revision > i64::MAX as u64 - 1
            || self.device.is_empty()
            || self.device.len() > 64
            || self.schema == 0
        {
            return Err(Fault::Invalid);
        }
        Ok(RawRecord {
            name: name.to_owned(),
            schema_version: self.schema,
            revision: self.revision,
            origin_device: self.device.clone(),
            modified_ms: self.modified,
            server_modified_ms: Some(count),
            payload,
            system_fields: tag,
        })
    }

    fn validated(&self, name: &RecordName, budget: &mut usize) -> Result<Value> {
        let raw = self.raw(&name.render(), 0, vec![])?;
        let payload = from_wire(raw.payload).ok_or(Fault::Invalid)?;
        *budget = budget.checked_sub(payload.len()).ok_or(Fault::Full)?;
        let record = SyncRecord {
            name: name.clone(),
            schema_version: self.schema,
            origin_device: self.device.clone(),
            revision: self.revision,
            modified_ms: self.modified,
            server_modified_ms: None,
            payload,
        };
        match validate(&record) {
            Verdict::Accept(value) => Ok(value),
            Verdict::NewerSchema => Err(Fault::Newer),
            Verdict::Reject(_) => Err(Fault::Invalid),
        }
    }
}

#[derive(Default)]
struct History {
    versions: BTreeMap<String, Change>,
    heads: BTreeSet<String>,
}

impl History {
    /// Unknown parents usually mean that the mirror is still downloading.
    /// Do not publish an incomplete view or guess which edit is newer.
    fn index(&mut self) -> Result<()> {
        let mut heads: BTreeSet<_> = self.versions.keys().cloned().collect();
        for version in self.versions.values() {
            for parent in &version.parents {
                if !self.versions.contains_key(parent) {
                    return Err(Fault::Incomplete);
                }
                heads.remove(parent);
            }
        }
        if heads.is_empty() || heads.len() > MAX_HEADS {
            return Err(Fault::Invalid);
        }
        // Iterative visit, even for years of sequential edits.
        let mut visited = BTreeSet::new();
        let mut stack: Vec<_> = heads.iter().map(String::as_str).collect();
        while let Some(id) = stack.pop() {
            if visited.insert(id) {
                stack.extend(self.versions[id].parents.iter().map(String::as_str));
            }
        }
        if visited.len() != self.versions.len() {
            return Err(Fault::Invalid);
        }
        self.heads = heads;
        Ok(())
    }

    /// The deletions this item is still there in spite of.
    fn outlived(&self) -> impl Iterator<Item = &String> {
        let is_there = self
            .heads
            .iter()
            .any(|id| self.versions[id].value.is_some());
        self.versions
            .iter()
            .filter(move |(_, version)| is_there && version.value.is_none())
            .map(|(id, _)| id)
    }

    /// Monotone, per-entity generation, followed by a digest distinguishing
    /// disconnected branches of equal length. Never compared with a wall clock.
    fn tag(&self) -> Vec<u8> {
        let mut tag = (self.versions.len() as i64).to_be_bytes().to_vec();
        tag.extend_from_slice(
            sha256_hex(self.heads.iter().cloned().collect::<String>().as_bytes()).as_bytes(),
        );
        tag
    }

    /// A concurrent edit beats a deletion. Order only the live tips, using
    /// the same deterministic rule for the current and previous shared heads.
    fn tips<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Vec<(&str, &Version)> {
        let mut tips: Vec<_> = ids
            .into_iter()
            .filter_map(|id| {
                let (key, change) = self.versions.get_key_value(id)?;
                Some((key.as_str(), change.value.as_ref()?))
            })
            .collect();
        tips.sort_by_cached_key(|(id, v)| (v.stamp(), *id));
        tips
    }

    fn common_tips<'a>(&'a self, tips: &[(&'a str, &Version)]) -> Vec<(&'a str, &'a Version)> {
        // The usual repeated offline merge: each device edited exactly
        // the same set of heads. Do not walk the entire history per round.
        let parents = &self.versions[tips[0].0].parents;
        if tips
            .iter()
            .all(|(id, _)| &self.versions[*id].parents == parents)
        {
            return self.tips(parents.iter().map(String::as_str));
        }
        let mut common: Option<BTreeSet<&str>> = None;
        for &(id, _) in tips {
            let mut pending = vec![id];
            let mut visited = BTreeSet::new();
            while let Some(item) = pending.pop() {
                if visited.insert(item) {
                    pending.extend(self.versions[item].parents.iter().map(String::as_str));
                }
            }
            match &mut common {
                None => common = Some(visited),
                Some(known) => known.retain(|item| visited.contains(item)),
            }
        }
        let mut common = common.unwrap_or_default();
        // Only maximal common ancestors matter. A deleted base is an empty base.
        for id in common.clone() {
            for parent in &self.versions[id].parents {
                common.remove(parent.as_str());
            }
        }
        self.tips(common)
    }

    fn resolve<'a>(
        &'a self,
        name: &RecordName,
        heads: &BTreeSet<String>,
        budget: &mut usize,
        copies: &mut BTreeMap<String, RawRecord>,
        layout_bases: &mut BTreeMap<Vec<&'a str>, &'a Version>,
    ) -> Result<Option<RawRecord>> {
        let tips = self.tips(heads.iter().map(String::as_str));
        let Some(&(best_id, best)) = tips.last() else {
            return Ok(None);
        };
        let mut raw = best.raw(&name.render(), self.versions.len() as i64, self.tag())?;
        if tips.len() == 1 {
            return Ok(Some(raw));
        }
        // A shared state can be a merge that no single packet contains.
        // Rebuild those states oldest first, without recursing down the history.
        let mut levels = vec![tips];
        let mut base = None;
        while let Some(tips) = levels.last().filter(|tips| tips.len() > 1) {
            let parents = self.common_tips(tips);
            if parents.is_empty() {
                break;
            }
            // A late reader also resolves every historical layout conflict to
            // recover its copy. Reuse the winner for a shared base instead of
            // decoding its entire ancestry against the batch budget again.
            if name.kind == EntityKind::Layout && parents.len() > 1 {
                let key: Vec<_> = parents.iter().map(|&(id, _)| id).collect();
                if let Some(winner) = layout_bases.get(&key) {
                    base = Some(winner.validated(name, budget)?);
                    break;
                }
            }
            if levels.len() >= self.versions.len() {
                return Err(Fault::Invalid);
            }
            levels.push(parents);
        }
        while let Some(tips) = levels.pop() {
            // A layout merge always selects one actual version. Keep only a
            // reference to it, never an extra copy of a decoded layout.
            let key = (name.kind == EntityKind::Layout && tips.len() > 1)
                .then(|| tips.iter().map(|&(id, _)| id).collect());
            let mut selected = tips[0].1;
            let mut current = selected.validated(name, budget)?;
            let mut stamp = tips[0].1.stamp();
            for (id, v) in tips.into_iter().skip(1) {
                let incoming = v.validated(name, budget)?;
                let outcome = merge(
                    name.kind,
                    base.as_ref(),
                    Side {
                        value: &current,
                        stamp,
                    },
                    Side {
                        value: &incoming,
                        stamp: v.stamp(),
                    },
                );
                current = match outcome {
                    Outcome::Resolved(value) => value,
                    Outcome::Conflict { winner, loser } => {
                        // Layouts keep both structures. Derive one identity on every
                        // reader, including a device that joins after a later edit.
                        if levels.is_empty() {
                            let copy = layout_copy(name, loser)?;
                            copies.insert(copy.name.clone(), copy);
                        }
                        winner
                    }
                };
                if key.is_some() && current == incoming {
                    selected = v;
                }
                // The last tip supplied the stamp. Its device may recognise
                // only its actual upload as an acknowledgement. Crediting it
                // with a different value on fetch or a conflict reply replaces
                // the common base and drops another device's edits.
                if id == best_id && current != incoming {
                    raw.origin_device.clear();
                }
                stamp = v.stamp();
            }
            if let Some(key) = key {
                layout_bases.insert(key, selected);
            }
            base = Some(current);
        }
        let current = base.ok_or(Fault::Invalid)?;
        raw.payload = to_wire(&canonical_json(&current)).ok_or(Fault::Full)?;
        Ok(Some(raw))
    }
}

/// The record of the layout that `version` of a drawing is on, or was before it was deleted. One
/// shared between charts names it in its content.
fn layout_named(name: &RecordName, history: &History, version: &str) -> Option<String> {
    let layout = match name.kind {
        EntityKind::LayoutDrawing => name.layout_drawing_parts()?.0,
        EntityKind::SyncedDrawing => {
            let mut version = &history.versions[version];
            // Deleted by several, each after the other.
            while version.value.is_none() {
                version = &history.versions[version.parents.last()?];
            }
            let value = version.value.as_ref()?;
            let value = value.validated(name, &mut MAX_BYTES.clone()).ok()?;
            value.get("scope")?.get("layout")?.as_u64()?
        }
        _ => return None,
    };
    Some(format!("layout.{layout}"))
}

fn layout_copy(name: &RecordName, mut value: Value) -> Result<RawRecord> {
    if name.kind != EntityKind::Layout {
        return Err(Fault::Invalid);
    }
    let hash = sha256_hex(&canonical_json(&value));
    let id = u64::from_str_radix(&hash[..15], 16).map_err(|_| Fault::Invalid)? | (1u64 << 60);
    let title = value["name"].as_str().ok_or(Fault::Invalid)?;
    value["name"] = Value::String(format!(
        "{} · {}",
        title.chars().take(175).collect::<String>(),
        &hash[..8]
    ));
    value["id"] = Value::from(id);
    Ok(RawRecord {
        name: format!("layout.{id}"),
        schema_version: SCHEMA_VERSION,
        revision: 1,
        origin_device: hash,
        modified_ms: 0,
        server_modified_ms: Some(0),
        payload: to_wire(&canonical_json(&value)).ok_or(Fault::Full)?,
        // Virtual until a user edits or removes it. An explicit packet for this
        // identity always wins, including a tombstone.
        system_fields: Vec::new(),
    })
}

/// Cached by packet id. Only encrypted bytes unseen on this device are fetched.
/// The persistent cursor is advanced by the host after the local transaction.
#[derive(Default)]
pub(super) struct Journal {
    packets: BTreeMap<String, (usize, Vec<String>)>,
    histories: BTreeMap<String, History>,
    bytes: usize,
    changes: usize,
    dirty: BTreeSet<String>,
}

#[derive(Default)]
pub(super) struct Update {
    pub records: Vec<RawRecord>,
    pub deletions: Vec<String>,
    pub cursor: BTreeSet<String>,
}

impl Journal {
    pub(super) fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    /// How near the workspace is to the first of its limits.
    pub(super) fn percent_full(&self) -> u8 {
        [
            (self.packets.len(), MAX_COUNT),
            (self.bytes, MAX_BYTES),
            (self.changes, MAX_CHANGES),
        ]
        .into_iter()
        .map(|(used, limit)| (used.saturating_mul(100) / limit).min(100) as u8)
        .max()
        .unwrap_or_default()
    }

    pub(super) fn refresh(
        &mut self,
        key: &Key,
        store: &dyn Exchange,
        seen: &BTreeSet<String>,
        active: &dyn Fn() -> bool,
    ) -> Result<()> {
        let listed = store.list()?;
        if seen
            .iter()
            .chain(self.packets.keys())
            .any(|id| !listed.sizes.contains_key(id))
        {
            return Err(Fault::Incomplete);
        }
        for (id, size) in listed.sizes {
            if !active() {
                return Err(Fault::Stopped);
            }
            if let Some((expected, _)) = self.packets.get(&id) {
                if size != *expected {
                    return Err(Fault::Invalid);
                }
                continue;
            }
            let mut bytes = Zeroizing::new(store.get(&id)?);
            if size != bytes.len() || sha256_hex(&bytes) != id {
                return Err(Fault::Invalid);
            }
            let plain = key.open(&mut bytes)?;
            let packet: Packet = serde_json::from_slice(plain).map_err(|_| Fault::Invalid)?;
            self.check(&packet, size)?;
            self.insert(id, size, packet);
        }
        self.reindex()
    }

    fn check(&self, packet: &Packet, size: usize) -> Result<()> {
        if packet.v != 1 {
            return Err(Fault::Newer);
        }
        if packet.changes.len() > MAX_BATCH {
            return Err(Fault::Invalid);
        }
        if self.packets.len() >= MAX_COUNT
            || self.bytes + size > MAX_BYTES
            || self.changes + packet.changes.len() > MAX_CHANGES
        {
            return Err(Fault::Full);
        }
        let mut names = BTreeSet::new();
        for change in &packet.changes {
            if !names.insert(change.name.as_str())
                || !RecordName::parse(&change.name)
                    .as_ref()
                    .is_some_and(allowed)
                || change.parents.len() > MAX_HEADS
                || !change.parents.iter().all(|parent| valid_id(parent))
                || !change.parents.windows(2).all(|pair| pair[0] < pair[1])
            {
                return Err(Fault::Invalid);
            }
        }
        Ok(())
    }

    fn insert(&mut self, id: String, size: usize, packet: Packet) {
        self.bytes += size;
        self.changes += packet.changes.len();
        let mut names = Vec::with_capacity(packet.changes.len());
        for change in packet.changes {
            self.dirty.insert(change.name.clone());
            names.push(change.name.clone());
            self.histories
                .entry(change.name.clone())
                .or_default()
                .versions
                .insert(id.clone(), change);
        }
        self.packets.insert(id, (size, names));
    }

    fn reindex(&mut self) -> Result<()> {
        for name in &self.dirty {
            self.histories
                .get_mut(name)
                .ok_or(Fault::Invalid)?
                .index()?;
        }
        self.dirty.clear();
        Ok(())
    }

    pub(super) fn parents(&self, name: &str) -> Vec<String> {
        self.histories
            .get(name)
            .map(|h| h.heads.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(super) fn tag(&self, name: &str) -> Option<Vec<u8>> {
        self.histories.get(name).map(History::tag)
    }

    pub(super) fn current(&self, name: &RecordName) -> Result<Option<RawRecord>> {
        let Some(history) = self.histories.get(&name.render()) else {
            return Ok(None);
        };
        let mut budget = MAX_BYTES;
        let heads = self.standing(name, history);
        history.resolve(
            name,
            &heads,
            &mut budget,
            &mut BTreeMap::new(),
            &mut BTreeMap::new(),
        )
    }

    /// The versions `name` is read at: its heads, except that a drawing deleted only because its
    /// layout was is read as before that, where the layout outlived the deletion. Both are told
    /// from the packets, so every device agrees, whichever change reached it first.
    fn standing(&self, name: &RecordName, history: &History) -> BTreeSet<String> {
        let mut heads = history.heads.clone();
        if !matches!(
            name.kind,
            EntityKind::LayoutDrawing | EntityKind::SyncedDrawing
        ) {
            return heads;
        }
        while heads.iter().all(|id| {
            history.versions[id].value.is_none() && self.fell_with_its_layout(name, history, id)
        }) {
            let before: BTreeSet<_> = heads
                .iter()
                .flat_map(|id| history.versions[id].parents.iter().cloned())
                .collect();
            if before.is_empty() {
                break;
            }
            heads = before;
        }
        heads
    }

    /// Whether the packet that deletes the drawing `name` also deletes the layout it is on, and
    /// that layout is still there.
    fn fell_with_its_layout(&self, name: &RecordName, history: &History, packet: &str) -> bool {
        let before = history.versions[packet].parents.last();
        let Some(layout) = before.and_then(|before| layout_named(name, history, before)) else {
            return false;
        };
        self.histories
            .get(&layout)
            .is_some_and(|layout| layout.outlived().any(|id| id == packet))
    }

    /// The record of the layout that the drawing `name` is on.
    pub(super) fn layout_of(&self, name: &RecordName) -> Option<String> {
        let history = self.histories.get(&name.render())?;
        layout_named(name, history, history.heads.last()?)
    }

    pub(super) fn diff(&self, seen: &BTreeSet<String>) -> Result<Update> {
        let mut update = Update::default();
        let mut touched = BTreeSet::new();
        for (id, (_, names)) in &self.packets {
            if !seen.contains(id) {
                touched.extend(names.iter());
            }
            update.cursor.insert(id.clone());
        }
        // The edit that saves a layout is all that is new to a device that saw the deletion first.
        let saved: Vec<_> = touched
            .iter()
            .filter_map(|name| self.histories.get(name.as_str()))
            .flat_map(History::outlived)
            .flat_map(|packet| &self.packets[packet].1)
            .collect();
        touched.extend(saved);
        let mut copies = BTreeMap::new();
        let mut budget = MAX_BYTES;
        for text in touched {
            let name = RecordName::parse(text).ok_or(Fault::Invalid)?;
            let history = &self.histories[text];
            let mut layout_bases = BTreeMap::new();
            if name.kind == EntityKind::Layout {
                let mut seen_forks = BTreeSet::new();
                for change in history.versions.values().filter(|c| c.parents.len() > 1) {
                    if seen_forks.insert(&change.parents) {
                        let tips = change.parents.iter().cloned().collect();
                        history.resolve(
                            &name,
                            &tips,
                            &mut budget,
                            &mut copies,
                            &mut layout_bases,
                        )?;
                    }
                }
            }
            let heads = self.standing(&name, history);
            match history.resolve(&name, &heads, &mut budget, &mut copies, &mut layout_bases)? {
                Some(record) => {
                    // Bound expansion across the complete batch, not just one packet.
                    let size = from_wire(record.payload.clone())
                        .ok_or(Fault::Invalid)?
                        .len();
                    budget = budget.checked_sub(size).ok_or(Fault::Full)?;
                    update.records.push(record);
                }
                None => update.deletions.push(text.to_owned()),
            }
        }
        for (name, copy) in copies {
            if !self.histories.contains_key(&name) {
                update.records.push(copy);
            }
        }
        Ok(update)
    }

    pub(super) fn append(
        &mut self,
        key: &Key,
        store: &dyn Exchange,
        changes: Vec<Change>,
    ) -> Result<()> {
        let packet = Packet { v: 1, changes };
        let plain = Zeroizing::new(serde_json::to_vec(&packet).map_err(|_| Fault::Invalid)?);
        let bytes = key.seal(&plain)?;
        let id = sha256_hex(&bytes);
        self.check(&packet, bytes.len())?;
        store.put(&id, &bytes)?;
        self.insert(id, bytes.len(), packet);
        self.reindex()
    }
}

#[test]
fn repeated_layout_conflicts_fit_the_batch_budget_for_a_late_reader() {
    // Each round edits the same two heads on two separate mirrors. Together the
    // records are only a few MiB, well below both the storage and expansion limits.
    let mut journal = Journal::default();
    let name = RecordName::parse("layout.1").unwrap();
    for revision in 1..=40 {
        let parents = journal.parents("layout.1");
        for device in ["A", "B"] {
            let layout = serde_json::json!({
                "id": 1, "name": "Desk",
                "charts": [{"id": 1, "symbol": format!("{device}{revision}")}],
                "extra": "Z".repeat(45_000)
            });
            let version = Version::from_record(&SyncRecord {
                name: name.clone(),
                schema_version: SCHEMA_VERSION,
                revision,
                origin_device: device.to_owned(),
                modified_ms: revision as i64,
                server_modified_ms: None,
                payload: canonical_json(&layout),
            })
            .unwrap();
            let change = Change {
                name: name.render(),
                parents: parents.clone(),
                value: Some(version),
            };
            let packet = Packet {
                v: 1,
                changes: vec![change],
            };
            let bytes = serde_json::to_vec(&packet).unwrap();
            journal.insert(sha256_hex(&bytes), bytes.len(), packet);
        }
        journal.reindex().unwrap();
    }
    assert!(journal.bytes < MAX_BYTES / 10);
    let update = journal.diff(&BTreeSet::new()).unwrap();
    assert_eq!(
        update.records.len(),
        41,
        "the latest layout and all forty copies"
    );
}
