//! Which scripts a scan has to read. The folder's listing gives each file's times and length
//! without opening it, which costs a hundredth of reading it, so a file listed as it was when it was
//! last read is not read again.
//!
//! A listing can miss an edit, so it is not all that is relied on:
//! - Two writes within the clock tick of the file system leave the same time. A file is read until it
//!   has been listed the same for [`SETTLED`], by this computer's clock: the file system's own may
//!   differ.
//! - An edit can put the old time back and keep the length, and Windows lists a file changed through
//!   a hard link, or still held open by its writer, as it was. Every file is read again within
//!   [`TRUSTED_FOR`], a few in each scan.
//! - A link is listed, not the file it leads to: links are always read.

use crate::model::pine::script::ScriptId;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// Longer than the coarsest file times (FAT's two seconds).
pub(super) const SETTLED: Duration = Duration::from_millis(2500);
/// The longest an edit that the listing does not show goes unseen while scans go on.
pub(super) const TRUSTED_FOR: Duration = Duration::from_secs(60);
/// The scans that together read every script once: under [`TRUSTED_FOR`] at one each 1.5 seconds.
const SCANS_PER_ROUND: usize = 30;

/// A file, or a script's folder of metadata, as its parent folder lists it. Records are replaced,
/// never written in place, and that moves the time of the folder they are in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Listed {
    modified: SystemTime,
    created: Option<SystemTime>,
    len: u64,
}

impl Listed {
    /// `None` for what a listing does not tell about.
    pub(super) fn of(entry: &fs::DirEntry) -> Option<Self> {
        if entry.file_type().ok()?.is_symlink() {
            return None;
        }
        let metadata = entry.metadata().ok()?;
        Some(Self {
            modified: metadata.modified().ok()?,
            created: metadata.created().ok(),
            len: metadata.len(),
        })
    }
}

/// The metadata folders under `root`, by script id.
pub(super) fn listing(root: &Path) -> HashMap<ScriptId, Listed> {
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let listed = Listed::of(&entry)?;
            Some((entry.file_name().to_string_lossy().into_owned(), listed))
        })
        .collect()
}

/// A script's file and metadata folder as listed.
type Pair = (Listed, Listed);

/// The last reading of a script.
#[derive(Clone, Copy)]
pub(super) struct Look {
    listed: Pair,
    /// Since when it has been listed so.
    since: Instant,
    read_at: Instant,
}

impl Look {
    /// A reading that starts now, of a script listed as `listed`.
    pub(super) fn now(listed: Pair, last: Option<Self>) -> Self {
        let now = Instant::now();
        let since = last
            .filter(|last| last.listed == listed)
            .map_or(now, |last| last.since);
        Self {
            listed,
            since,
            read_at: now,
        }
    }

    /// Whether a script listed as `listed` is still what was read.
    pub(super) fn vouches_for(&self, listed: Option<Pair>) -> bool {
        listed == Some(self.listed) && self.read_at.duration_since(self.since) >= SETTLED
    }

    /// As if it had been made `by` earlier.
    #[cfg(test)]
    pub(super) fn age(&mut self, by: Duration) {
        // A computer started a moment ago has no earlier times.
        if let (Some(since), Some(read_at)) =
            (self.since.checked_sub(by), self.read_at.checked_sub(by))
        {
            (self.since, self.read_at) = (since, read_at);
        }
    }
}

/// The scripts to read whatever the listing says: the longest unread.
pub(super) fn due(looks: &HashMap<ScriptId, Look>, now: Instant) -> HashSet<ScriptId> {
    let mut oldest: Vec<(Instant, &ScriptId)> =
        looks.iter().map(|(id, look)| (look.read_at, id)).collect();
    oldest.sort_unstable();
    let round = oldest.len().div_ceil(SCANS_PER_ROUND);
    oldest
        .into_iter()
        .enumerate()
        .take_while(|(index, (read_at, _))| {
            *index < round || now.duration_since(*read_at) >= TRUSTED_FOR
        })
        .map(|(_, (_, id))| id.clone())
        .collect()
}

#[cfg(test)]
mod tests;
