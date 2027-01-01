//! One owner's direct workspace. The PC is a client too. Only the local host can
//! pair or forget a device. A connection can only fetch, acknowledge and push.

mod database;
mod fetch;
mod link;
mod phone;
mod policy;
mod push;
#[cfg(test)]
pub(crate) mod sample;

use crate::model::encoding::hex;
use crate::sync::record::policy::Category;
use crate::sync::transport::RawRecord;
use database::Database;
use local_charts_market_core::lock::lock;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub(crate) use fetch::Listing;
pub(crate) use push::{Answer, Change, Outcome, Push, Value};

/// Preserve the profile discriminator. A legacy setting blocks mounting until
/// its data can be recovered without discarding unacknowledged work.
pub(crate) const ENVIRONMENT: &str = "DeviceSync";
pub(crate) const LEGACY_SETTING: &str = "localCharts.deviceSync";
pub(crate) const RECORD_BYTES: usize = 1024 * 1024;
/// New pairings may share only these reviewed categories.
pub(crate) const CATEGORIES: [Category; 4] = [
    Category::Watchlists,
    Category::Layouts,
    Category::Templates,
    Category::Preferences,
];
pub(crate) const PUSH_BYTES: usize = 8 * RECORD_BYTES;
pub(crate) const PUSH_ITEMS: usize = 10_000;
pub(crate) const HUB_BYTES: usize = 128 * RECORD_BYTES;
const KEEP_MS: i64 = 180 * 86_400_000;

type Id = [u8; 16];
type Result<T> = std::result::Result<T, Fault>;
pub(in crate::sync) fn allowed(name: &str) -> bool {
    policy::name(name).is_ok()
}

fn random() -> Result<Id> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| Fault::Random)?;
    Ok(id)
}

/// Stable codes only. No paths, personal data or SQLite messages go to a peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Fault {
    Unpaired,
    Forbidden,
    Invalid,
    Newer,
    RecordTooLarge,
    PushTooLarge,
    TooManyItems,
    Full,
    ReusedId,
    OutOfOrder,
    Review,
    Restored,
    Storage,
    Random,
    Interrupted,
}

impl From<rusqlite::Error> for Fault {
    fn from(_: rusqlite::Error) -> Self {
        Self::Storage
    }
}

/// A sequence orders records even when the PC's clock runs backwards. The
/// random part also distinguishes two versions at the same position after a restore.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tag {
    pub seq: i64,
    nonce: Id,
}

impl Tag {
    pub fn offset(self, index: usize) -> Self {
        Self {
            seq: self.seq + index as i64,
            ..self
        }
    }

    pub fn bytes(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(24);
        bytes.extend_from_slice(&self.seq.to_be_bytes());
        bytes.extend_from_slice(&self.nonce);
        bytes
    }

    pub fn read(bytes: &[u8]) -> Option<Self> {
        let seq = i64::from_be_bytes(bytes.get(..8)?.try_into().ok()?);
        (seq >= 0).then_some(Self {
            seq,
            nonce: bytes.get(8..)?.try_into().ok()?,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Device {
    Computer,
    Phone,
}

/// A phone must opt into a format it knows how to read. Older preview
/// requests cannot advance past a document they wouldn't know how to store.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PhoneFormat {
    Workspace,
}

#[derive(Clone)]
pub(crate) struct Hub {
    db: Arc<Mutex<Database>>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    workspace: String,
}

/// Bound by the host, never by a device id supplied inside a request.
#[derive(Clone)]
pub(crate) struct Client {
    hub: Hub,
    device: String,
    incarnation: Id,
    kind: Device,
    /// The host takes a fresh snapshot of the owner's choices for each phone request.
    sharing: Option<Vec<Category>>,
    format: Option<PhoneFormat>,
}

impl Hub {
    /// Open on a worker, using a connection of our own. No schema or I/O when off.
    pub fn open(path: &Path) -> Result<Self> {
        Self::with(Database::open(path)?, crate::clock::now_ms)
    }

    fn with(db: Database, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Result<Self> {
        let workspace = hex(&db.identity()?);
        Ok(Self {
            db: Arc::new(Mutex::new(db)),
            clock: Arc::new(clock),
            workspace,
        })
    }

    pub fn workspace(&self) -> &str {
        &self.workspace
    }

    /// A failed first enrollment may leave an empty, initialized file behind.
    /// A profile without a binding can never adopt somebody else's data or grants.
    pub(crate) fn unused(&self) -> Result<bool> {
        Ok(lock(&self.db).main.query_row(
            "SELECT head=0 AND NOT EXISTS(SELECT 1 FROM hub_peer)
             AND NOT EXISTS(SELECT 1 FROM hub_record) FROM hub_state WHERE id=1",
            [],
            |r| r.get(0),
        )?)
    }

    /// Only after the owner allowed this device. Reconnecting preserves its
    /// position. Removing and pairing again invalidates even an old live handle.
    pub fn pair(&self, device: &str, kind: Device) -> Result<Client> {
        if device.is_empty() || device.len() > 64 || device.chars().any(char::is_control) {
            return Err(Fault::Invalid);
        }
        lock(&self.db).write(|db| {
            db.execute(
                "INSERT INTO hub_peer(device,phone,incarnation,turn,seen)
                 VALUES(?1,?2,?3,?4,?5) ON CONFLICT(device) DO NOTHING",
                params![
                    device,
                    kind == Device::Phone,
                    random()?,
                    random()?,
                    (self.clock)()
                ],
            )?;
            self.client_at(db, device, kind)
        })
    }

    fn client_at(&self, db: &Connection, device: &str, kind: Device) -> Result<Client> {
        let incarnation = db
            .query_row(
                "SELECT incarnation FROM hub_peer WHERE device=?1 AND phone=?2",
                params![device, kind == Device::Phone],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(Fault::Unpaired)?;
        Ok(Client {
            hub: self.clone(),
            device: device.into(),
            incarnation,
            kind,
            sharing: None,
            format: None,
        })
    }

    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the host forgets computers when pairing is enabled"
        )
    )]
    pub fn remove(&self, device: &str) -> Result<()> {
        lock(&self.db).write(|db| {
            db.execute("DELETE FROM hub_peer WHERE device=?1", [device])?;
            fetch::compact(db, (self.clock)())
        })
    }
}

impl Client {
    fn permits(&self, name: &crate::sync::record::RecordName) -> bool {
        self.sharing.as_ref().is_none_or(|allowed| {
            allowed.contains(&crate::sync::record::policy::category_of(
                name.kind, &name.id,
            ))
        })
    }

    pub(in crate::sync) fn kind(&self) -> Device {
        self.kind
    }

    pub fn workspace(&self) -> &str {
        self.hub.workspace()
    }

    fn transaction<T>(&self, f: impl FnOnce(&Connection, i64) -> Result<T>) -> Result<T> {
        lock(&self.hub.db).write(|db| {
            let paired = db
                .prepare_cached(
                    "SELECT 1 FROM hub_peer WHERE device=?1 AND incarnation=?2 AND phone=?3",
                )?
                .exists(params![
                    self.device,
                    self.incarnation,
                    self.kind == Device::Phone
                ])?;
            if !paired {
                return Err(Fault::Unpaired);
            }
            f(db, (self.hub.clock)())
        })
    }
}

/// The database uses the same envelope as the merge engine. A null payload
/// means deleted. All other columns of a deletion are empty.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(in crate::sync) struct Row {
    pub name: String,
    pub tag: Tag,
    pub value: Option<Value>,
}

impl Row {
    const COLUMNS: &'static str = "name,seq,nonce,schema,revision,origin,modified,payload";

    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let name = row.get(0)?;
        let tag = Tag {
            seq: row.get(1)?,
            nonce: row.get(2)?,
        };
        let value = match row.get(7)? {
            None => None,
            Some(payload) => Some(Value {
                schema: row.get(3)?,
                revision: {
                    let n: i64 = row.get(4)?;
                    u64::try_from(n).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(4, n))?
                },
                origin: row.get(5)?,
                modified: row.get(6)?,
                payload,
            }),
        };
        Ok(Self { name, tag, value })
    }

    pub fn raw(self) -> Option<RawRecord> {
        let value = self.value?;
        Some(RawRecord {
            name: self.name,
            schema_version: value.schema,
            revision: value.revision,
            origin_device: value.origin,
            modified_ms: value.modified,
            server_modified_ms: Some(self.tag.seq),
            payload: value.payload,
            system_fields: self.tag.bytes(),
        })
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
impl Hub {
    pub fn memory(clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        let mut hub = Self::with(Database::memory().unwrap(), clock).unwrap();
        hub.workspace = "acct".into();
        hub
    }

    pub fn records(&self) -> Vec<RawRecord> {
        let db = lock(&self.db);
        let sql = format!(
            "SELECT {} FROM hub_record WHERE deleted IS NULL ORDER BY name",
            Row::COLUMNS
        );
        db.main
            .prepare_cached(&sql)
            .unwrap()
            .query_map([], Row::read)
            .unwrap()
            .map(|r| r.unwrap().raw().unwrap())
            .collect()
    }
}
