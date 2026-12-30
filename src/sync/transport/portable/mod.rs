//! Optional, end-to-end encrypted workspace sync. A transport worker exchanges
//! immutable changes. The existing sync host owns backups, merging, validation,
//! local database writes and reloading. No GUI thread waits for storage or HTTP.

mod cache;
mod config;
mod folder;
mod http;
mod journal;
mod key;
#[cfg(test)]
pub(super) mod memory;
mod session;
mod worker;
pub(crate) use worker::Factory;
#[cfg(test)]
pub(crate) mod tests;

pub(crate) use config::{Destination, Location, SETTING};
pub(crate) use key::Key;

use crate::sync::record::policy::Category;
use std::collections::BTreeMap;

pub(crate) const CATEGORIES: [Category; 3] =
    [Category::Watchlists, Category::Layouts, Category::Templates];
pub(crate) const ENVIRONMENT: &str = "DeviceSync";
const MAX_PACKET: usize = 1_500_000;
const MAX_COUNT: usize = 10_000;
const MAX_BYTES: usize = 128 * 1024 * 1024;
const MAX_HEADS: usize = 64;
const MAX_CHANGES: usize = 100_000;
/// As many deletions as fit in one packet, so that a layout goes with all that is on it.
const MAX_BATCH: usize = 10_000;
type Result<T> = std::result::Result<T, Fault>;

/// No filenames, URIs, credentials or personal data in errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    Code,
    Address,
    Secret,
    Unpaired,
    /// The storage holds another pairing code's workspace.
    Occupied,
    Random,
    Full,
    Invalid,
    Incomplete,
    Unavailable,
    Permission,
    Network,
    RateLimited,
    Newer,
    Stopped,
}

impl Fault {
    const ALL: [Self; 15] = [
        Self::Code,
        Self::Address,
        Self::Secret,
        Self::Unpaired,
        Self::Occupied,
        Self::Random,
        Self::Full,
        Self::Invalid,
        Self::Incomplete,
        Self::Unavailable,
        Self::Permission,
        Self::Network,
        Self::RateLimited,
        Self::Newer,
        Self::Stopped,
    ];

    /// How it travels through the sync core, which only knows message texts.
    fn message(self) -> String {
        format!("device-sync/{self:?}")
    }

    /// The fault a status message came from.
    pub(crate) fn of_message(message: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.message() == message)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_vault(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The workspace and packet a file belongs to, or `None` for a file that is not a packet. Cloud
/// clients add copies of their own, such as "… (1).lcj" or one named after a computer. The
/// original stays under its exact name, and a missing one is still noticed through the packets
/// that refer to it.
fn packet_file(name: &str) -> Option<(&str, &str)> {
    let (vault, id) = name
        .strip_prefix("lc-")?
        .strip_suffix(".lcj")?
        .split_once('-')?;
    (valid_vault(vault) && valid_id(id)).then_some((vault, id))
}

#[derive(Default)]
struct Listing {
    sizes: BTreeMap<String, usize>,
    bytes: usize,
    /// Whether the packets of another workspace are here too.
    shared: bool,
}

impl Listing {
    fn add(&mut self, id: String, size: usize) -> Result<()> {
        if !valid_id(&id) || !(32..=MAX_PACKET).contains(&size) || self.sizes.contains_key(&id) {
            return Err(Fault::Invalid);
        }
        if self.sizes.len() >= MAX_COUNT || self.bytes + size > MAX_BYTES {
            return Err(Fault::Full);
        }
        self.bytes += size;
        self.sizes.insert(id, size);
        Ok(())
    }
}

/// Implementations are scoped to the paired workspace, never the entire drive.
/// There is deliberately no operation to overwrite or delete a packet.
trait Exchange: Send {
    fn list(&self) -> Result<Listing>;
    fn get(&self, id: &str) -> Result<Vec<u8>>;
    fn put(&self, id: &str, bytes: &[u8]) -> Result<()>;
}

pub(super) fn generation(fields: &[u8]) -> Option<i64> {
    if fields.len() != 72 {
        return None;
    }
    let n = i64::from_be_bytes(fields.get(..8)?.try_into().ok()?);
    (0..=MAX_COUNT as i64).contains(&n).then_some(n)
}
