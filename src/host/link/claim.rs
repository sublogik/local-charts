//! Which open copy of the app has the phone link. Each copy keeps the phones in memory and writes the whole
//! list, so two that did would undo each other's changes: a phone removed in one would be let in, and
//! written back, by the other.

use crate::i18n::tr;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

const LOCK_FILE: &str = "phone-link.lock";

/// The link is this copy's while it holds this. The system takes it back when the process ends, however
/// it does.
pub(super) struct Claim(#[expect(dead_code, reason = "held for its lock")] Option<File>);

impl Claim {
    /// `None` while another copy has it. Never waits. Without a data folder there is nothing to share.
    pub(super) fn take(dir: Option<&Path>) -> Result<Option<Self>, String> {
        let Some(dir) = dir else {
            return Ok(Some(Self(None)));
        };
        let path = dir.join(LOCK_FILE);
        let could_not = |error: std::io::Error| {
            let path = path.display();
            tr!("Could not lock {path}: {error}", path = path, error = error)
        };
        std::fs::create_dir_all(dir).map_err(could_not)?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(could_not)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self(Some(file)))),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(could_not(error)),
        }
    }
}
