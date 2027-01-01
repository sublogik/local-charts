//! A device has one outstanding push. Its answer and the new records commit
//! together. Presenting the next turn retires the previous answer. This bounds
//! the receipts even for a PC left running for years.

use super::{
    Client, Connection, Device, Fault, HUB_BYTES, Id, PUSH_BYTES, PUSH_ITEMS, Result, Row, Tag,
    fetch, params, phone, policy, random,
};
use crate::sync::record::SCHEMA_VERSION;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Value {
    pub schema: u32,
    pub revision: u64,
    pub origin: String,
    pub modified: i64,
    #[serde(with = "encoded")]
    pub payload: Vec<u8>,
}

mod encoded {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        STANDARD
            .decode(String::deserialize(d)?)
            .map_err(D::Error::custom)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    pub name: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub expected: Option<Tag>,
    // An explicit null deletes. A missing field is a malformed save.
    #[serde(deserialize_with = "Option::deserialize")]
    pub value: Option<Value>,
}

impl Change {
    /// Used when forming local batches as well as when checking the request.
    pub(in crate::sync) fn size(&self, device: Device) -> Result<usize> {
        self.size_for(device, None)
    }

    fn size_for(&self, device: Device, format: Option<super::PhoneFormat>) -> Result<usize> {
        if self.expected.is_some_and(|tag| tag.seq <= 0) {
            return Err(Fault::Invalid);
        }
        let name = policy::name(&self.name)?;
        policy::writable(device, format, &name, self.value.as_ref())?;
        if device == Device::Phone {
            // The phone sends an edit, not a desktop document. Size and
            // validate the resulting document again inside the transaction.
            let v = self.value.as_ref().ok_or(Fault::Invalid)?;
            let body = policy::unpack(v)?;
            return Ok(64 + self.name.len() + v.origin.len() + v.payload.len().max(body.len()));
        }
        policy::size(&name, self.value.as_ref())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Push {
    pub turn: Id,
    pub id: Id,
    pub changes: Vec<Change>,
}

impl Push {
    pub fn new(turn: Id, changes: Vec<Change>) -> Result<Self> {
        Ok(Self {
            turn,
            id: random()?,
            changes,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Conflict {
    pub index: usize,
    pub(in crate::sync) current: Option<Row>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    /// Tags have consecutive positions and one random nonce for this commit.
    Committed(Tag),
    Conflict(Vec<Conflict>),
    Full,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub turn: Id,
    pub outcome: Outcome,
}

impl Client {
    fn validate(&self, push: &Push) -> Result<Vec<usize>> {
        if push.changes.len() > PUSH_ITEMS {
            return Err(Fault::TooManyItems);
        }
        if push.changes.is_empty() {
            return Err(Fault::Invalid);
        }
        let mut names = HashSet::new();
        let mut layouts = false;
        let mut dependents = false;
        let mut bytes = 0;
        let mut sizes = Vec::with_capacity(push.changes.len());
        for change in &push.changes {
            // Parent edits need their own receipt. A drawing's expected
            // parent must be the committed version throughout its batch.
            if self.kind == Device::Phone {
                layouts |= change.name.starts_with("layout.");
                dependents |= change.name.starts_with("layoutdrawing.")
                    || change.name.starts_with("syncdrawing.");
                if layouts && dependents {
                    return Err(Fault::OutOfOrder);
                }
            }
            // Check before looking up a saved answer. Even a conflict receipt
            // can contain a copy of a record the owner has since stopped sharing.
            if self.sharing.is_some() && !self.permits(&policy::name(&change.name)?) {
                return Err(Fault::Forbidden);
            }
            if !names.insert(&change.name) {
                return Err(Fault::Invalid);
            }
            let size = change.size_for(self.kind, self.format)?;
            bytes += size;
            if bytes > PUSH_BYTES {
                return Err(Fault::PushTooLarge);
            }
            sizes.push(size);
        }
        Ok(sizes)
    }

    pub fn push(&self, push: &Push) -> Result<Answer> {
        let sizes = self.validate(push)?;
        // Hash the canonical envelope as it is written. The whole base64
        // document need not sit beside the request throughout the transaction.
        let mut digest = Sha256::new();
        // An older client must never replay a receipt with a richer projection.
        if self.format.is_some() {
            digest.update(b"workspace-edit-v1");
        }
        serde_json::to_writer(&mut digest, push).map_err(|_| Fault::Invalid)?;
        let hash: [u8; 32] = digest.finalize().into();
        self.transaction(|db, now| {
            let last: Option<Id> = db
                .prepare_cached("SELECT last_id FROM hub_peer WHERE device=?1")?
                .query_row([&self.device], |r| r.get(0))?;
            if last == Some(push.id) {
                let bytes: Vec<u8> = db
                    .query_row(
                        "SELECT answer FROM hub_peer WHERE device=?1 AND request_hash=?2",
                        params![self.device, hash],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(Fault::ReusedId)?;
                return serde_json::from_slice(&bytes).map_err(|_| Fault::Storage);
            }
            fetch::compact(db, now)?;
            let pos = self.position(db)?;
            if !pos.can_push(now) {
                return Err(Fault::Review);
            }
            if pos.turn != push.turn {
                return Err(Fault::OutOfOrder);
            }
            let outcome = if self.kind == Device::Phone {
                self.mobile_edits(db, now, push)?
            } else {
                self.apply(db, now, push, &sizes)?
            };
            let answer = Answer {
                turn: random()?,
                outcome,
            };
            let bytes = serde_json::to_vec(&answer).map_err(|_| Fault::Storage)?;
            db.prepare_cached(
                "UPDATE hub_peer SET last_id=?1, request_hash=?2, answer=?3, turn=?4
                 WHERE device=?5",
            )?
            .execute(params![push.id, hash, bytes, answer.turn, self.device])?;
            Ok(answer)
        })
    }

    fn mobile_edits(&self, db: &Connection, now: i64, request: &Push) -> Result<Outcome> {
        // Small deltas can expand into large desktop documents. Bound the
        // materialized batch, including unchanged fields the phone never saw.
        let mut push = request.clone();
        let mut bytes = 0;
        let mut sizes = Vec::with_capacity(push.changes.len());
        let mut select = db.prepare_cached(&format!(
            "SELECT {} FROM hub_record WHERE name=?1",
            Row::COLUMNS
        ))?;
        for (index, change) in push.changes.iter_mut().enumerate() {
            let old = select.query_row([&change.name], Row::read).optional()?;
            let name = policy::name(&change.name)?;
            if old.as_ref().map(|row| row.tag) != change.expected {
                return Ok(Outcome::Conflict(vec![Conflict {
                    index,
                    current: match old {
                        Some(row) => self.readable(row, &name)?,
                        None => None,
                    },
                }]));
            }
            let edit = change.value.as_ref().ok_or(Fault::Invalid)?;
            let mut value = if name.kind == crate::sync::record::policy::EntityKind::Watchlist {
                Some(phone::edit(&name, edit, old.as_ref())?)
            } else {
                phone::document::edit(db, &name, edit, old.as_ref())?
            };
            if let Some(doc) = &mut value {
                doc.origin.clone_from(&self.device);
            }
            let size = policy::size(&name, value.as_ref())?;
            bytes += size;
            if bytes > PUSH_BYTES {
                return Err(Fault::PushTooLarge);
            }
            sizes.push(size);
            change.value = value;
        }
        self.apply(db, now, &push, &sizes)
    }

    fn apply(&self, db: &Connection, now: i64, push: &Push, sizes: &[usize]) -> Result<Outcome> {
        let (head, mut used): (i64, i64) =
            db.query_row("SELECT head,used FROM hub_state WHERE id=1", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?;
        let mut select =
            db.prepare_cached("SELECT seq,nonce,size,schema FROM hub_record WHERE name=?1")?;
        let mut conflicts = Vec::new();
        let mut reply_bytes = 0;
        for (index, (change, size)) in push.changes.iter().zip(sizes).enumerate() {
            let current = select
                .query_row([&change.name], |r| {
                    Ok((
                        Tag {
                            seq: r.get(0)?,
                            nonce: r.get(1)?,
                        },
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<u32>>(3)?,
                    ))
                })
                .optional()?;
            if current.map(|(t, ..)| t) != change.expected {
                let row = self.current(db, &change.name)?;
                reply_bytes += row
                    .as_ref()
                    .and_then(|r| r.value.as_ref())
                    .map_or(64, |v| v.payload.len() + 128);
                conflicts.push(Conflict {
                    index,
                    current: row,
                });
                // An old request can name thousands of now very large values.
                // The remaining changes are batch failures and will be retried.
                if reply_bytes >= PUSH_BYTES {
                    break;
                }
                continue;
            }
            if let Some((_, old_size, schema)) = current {
                if schema
                    .is_some_and(|s| s > change.value.as_ref().map_or(SCHEMA_VERSION, |v| v.schema))
                {
                    return Err(Fault::Newer);
                }
                used -= old_size;
            }
            used += *size as i64;
        }
        if !conflicts.is_empty() {
            return Ok(Outcome::Conflict(conflicts));
        }
        if used > HUB_BYTES as i64 {
            return Ok(Outcome::Full);
        }
        let end = head
            .checked_add(push.changes.len() as i64)
            .ok_or(Fault::Full)?;
        let first = Tag {
            seq: head + 1,
            nonce: random()?,
        };
        let mut write = db.prepare_cached(
            "INSERT INTO hub_record(name,seq,nonce,schema,revision,origin,modified,payload,deleted,size)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(name) DO UPDATE SET seq=excluded.seq,nonce=excluded.nonce,
                schema=excluded.schema,revision=excluded.revision,origin=excluded.origin,
                modified=excluded.modified,payload=excluded.payload,
                deleted=excluded.deleted,size=excluded.size",
        )?;
        for (i, (change, size)) in push.changes.iter().zip(sizes).enumerate() {
            let value = change.value.as_ref();
            write.execute(params![
                change.name,
                first.seq + i as i64,
                first.nonce,
                value.map(|v| v.schema),
                value
                    .map(|v| i64::try_from(v.revision))
                    .transpose()
                    .map_err(|_| Fault::Invalid)?,
                value.map(|v| &v.origin),
                value.map(|v| v.modified),
                value.map(|v| &v.payload),
                value.is_none().then_some(now),
                *size as i64
            ])?;
        }
        db.execute(
            "UPDATE hub_state SET head=?1,used=?2 WHERE id=1",
            params![end, used],
        )?;
        Ok(Outcome::Committed(first))
    }

    fn current(&self, db: &Connection, text: &str) -> Result<Option<Row>> {
        let sql = format!("SELECT {} FROM hub_record WHERE name=?1", Row::COLUMNS);
        let row = db
            .prepare_cached(&sql)?
            .query_row([text], Row::read)
            .optional()?;
        match row {
            Some(row) => self.readable(row, &policy::name(text)?),
            None => Ok(None),
        }
    }
}
