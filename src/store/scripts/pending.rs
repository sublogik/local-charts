//! The one rule for whatever changes which file is whose script: creating, taking one over from
//! another device, writing a missing file again, renaming, deleting.
//!
//! Off macOS only the index knows a file's id, and the index and the file cannot change in one step.
//! So the change is noted first (`pending.json`), then the file moves, and that move decides: if it
//! happened the change is done, whatever fails later; if it did not, nothing has changed. The index
//! follows from the note and the folder, now or when the library is next opened
//! ([`ScriptStore::settle`]), and the note goes. The library lock is held throughout, so there is at
//! most one note, and no operation begins before the last one is settled.
//!
//! What cannot be *written* yet waits, since the names are known all the same. A note that cannot be
//! *read* stops whatever asked: without it a moved file would be taken for a new script. Only one
//! that stays unreadable for [`PATIENCE`] is put aside, so that it does not close the library for
//! good.
//!
//! Once the index is written, the metadata of a deleted script is only rubbish. A folder that is in use
//! is marked (`<id>.deleted`) and removed later ([`ScriptStore::clear_leftovers`]), and nothing waits
//! for that.
//!
//! Local Charts 1.10.4 and earlier do not know the note. Its `was` and `over` tell whether the index
//! has moved on without it; then it says nothing.

use super::{Result, ScriptStore, Stored, disk, file_name_of, read_stored};
use crate::model::pine::script::ScriptId;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// How long a note may be unreadable: far longer than a virus scanner or a backup holds a file.
const PATIENCE: Duration = Duration::from_secs(60);

/// Ends the name of the mark for a folder to remove.
const DELETED: &str = ".deleted";

/// The notes that cannot be read, and since when. A library is opened more than once.
static UNREADABLE: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);

/// Notes whether `path` can be read now, and answers for how long it could not.
fn unreadable_for(path: &Path, readable: bool) -> Duration {
    let mut notes = UNREADABLE.lock().unwrap_or_else(PoisonError::into_inner);
    let notes = notes.get_or_insert_default();
    if readable {
        notes.remove(path);
        return Duration::ZERO;
    }
    let since = notes.entry(path.to_owned()).or_insert_with(Instant::now);
    since.elapsed()
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pending {
    pub id: ScriptId,
    /// The script's file name in the index when this began.
    pub was: Option<String>,
    pub change: Change,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(super) enum Change {
    /// A new file `to`. It is claimed empty and then filled, so an empty one is not finished,
    /// unless the script itself is `empty`.
    Add {
        to: String,
        empty: bool,
        /// There was no metadata for this id, so what an unfinished addition left can go.
        fresh: bool,
        /// Scripts without a file that had the name.
        over: Vec<ScriptId>,
    },
    /// The file `was` becomes `to`.
    Rename { to: String, over: Vec<ScriptId> },
    /// The file `was` goes to `trash`, and its metadata with it.
    Delete { trash: PathBuf },
}

impl ScriptStore {
    fn pending_path(&self) -> PathBuf {
        self.meta_root.join("pending.json")
    }

    pub(super) fn begin(&self, id: &str, change: Change) -> Result<()> {
        // Settled when the library was locked, unless its files could not be written.
        self.settle_now()?;
        let pending = Pending {
            id: id.to_owned(),
            was: self.file_names.get(id).cloned(),
            change,
        };
        disk::write_json(&pending, &self.pending_path(), true)?;
        Ok(())
    }

    /// The scripts other than `id` that the index has under this file name.
    pub(super) fn owners(&self, file_name: &str, id: &str) -> Vec<ScriptId> {
        let names = self.file_names.iter();
        names
            .filter(|(other, name)| *name == file_name && *other != id)
            .map(|(other, _)| other.clone())
            .collect()
    }

    /// After the step that decides: what is left cannot fail the operation, since the note brings it
    /// about later.
    pub(super) fn finish(&self) {
        let _ = self.settle_now();
    }

    /// After a step that failed: takes back what was prepared, or leaves that to the note.
    pub(super) fn settled<T>(&self, outcome: Result<T>) -> Result<T> {
        if outcome.is_err() {
            self.finish();
        }
        outcome
    }

    /// Drops the note of a change that turned out to be none of ours to make.
    pub(super) fn withdraw(&self) -> Result<()> {
        disk::remove_file(&self.pending_path())?;
        Ok(())
    }

    fn settle_now(&self) -> Result<()> {
        if !self.pending_path().try_exists()? {
            return Ok(());
        }
        // From the index as it is on the disk: what is in memory may be ahead of it.
        let names = match read_stored(&self.index_path())? {
            Stored::Read(names) => names,
            Stored::Missing | Stored::Damaged => {
                disk::write_json(&self.file_names, &self.index_path(), true)?;
                self.file_names.clone()
            }
        };
        let (names, settled) = self.settle(names)?;
        settled?;
        self.back_up_index(&names);
        Ok(())
    }

    /// The index with the noted change finished or dropped, as the folder shows it. An error means
    /// that the note or the folder cannot be read now, so nothing can be said of the names. The
    /// inner one is what keeps the note open; the names are right all the same.
    pub(super) fn settle(
        &self,
        mut names: HashMap<ScriptId, String>,
    ) -> Result<(HashMap<ScriptId, String>, Result<()>)> {
        let path = self.pending_path();
        let read = read_stored::<Pending>(&path);
        let waited = unreadable_for(&path, read.is_ok());
        let pending = match read {
            Ok(Stored::Read(pending)) => pending,
            Ok(Stored::Missing) => return Ok((names, Ok(()))),
            // Not one of ours: they are written whole.
            Ok(Stored::Damaged) => {
                let removed = disk::remove_file(&path);
                return Ok((names, removed.map_err(Into::into)));
            }
            Err(error) if waited < PATIENCE => return Err(error),
            Err(error) => {
                let mut aside = path.clone().into_os_string();
                aside.push(".damaged");
                let moved = disk::rename(&path, Path::new(&aside));
                return Ok((names, moved.map_err(|_| error)));
            }
        };
        let before = names.clone();
        let outcome = self.apply(&pending, &mut names)?;
        let settled = self.settle_files(&pending, &before, &names, &outcome);
        Ok((names, settled))
    }

    /// Finishes or drops the change in `names`. Only looks at the disk.
    fn apply(&self, pending: &Pending, names: &mut HashMap<ScriptId, String>) -> Result<Outcome> {
        // Names exactly as they are spelt: `exists` ignores case.
        let mut files: HashSet<String> = HashSet::new();
        for entry in fs::read_dir(&self.scripts_dir)? {
            files.extend(file_name_of(&entry?.path()));
        }
        let id = &pending.id;
        let current = names.get(id) == pending.was.as_ref();
        let was_there = pending.was.as_ref().is_some_and(|was| files.contains(was));
        let mut outcome = Outcome::default();
        match &pending.change {
            Change::Add {
                to,
                empty,
                fresh,
                over,
            } => {
                let path = self.scripts_dir.join(to);
                if !empty && files.contains(to) && fs::metadata(&path)?.len() == 0 {
                    outcome.unfinished = Some(path);
                    files.remove(to);
                }
                if files.contains(to) {
                    rename_in(names, id, to, over, current);
                } else {
                    outcome.leftover = *fresh && !names.contains_key(id);
                }
            }
            Change::Rename { to, over } => {
                if files.contains(to) && !was_there {
                    rename_in(names, id, to, over, current);
                }
            }
            Change::Delete { trash } => {
                if !was_there && (current || !names.contains_key(id)) && trash.try_exists()? {
                    names.remove(id);
                    outcome.leftover = true;
                }
            }
        }
        Ok(outcome)
    }

    fn settle_files(
        &self,
        pending: &Pending,
        before: &HashMap<ScriptId, String>,
        names: &HashMap<ScriptId, String>,
        outcome: &Outcome,
    ) -> Result<()> {
        if let Some(file) = &outcome.unfinished {
            disk::remove_file(file)?;
        }
        if names != before {
            disk::write_json(names, &self.index_path(), true)?;
        }
        if outcome.leftover {
            self.clear(&pending.id);
        }
        disk::remove_file(&self.pending_path())?;
        Ok(())
    }

    /// Removes the metadata of a script that is gone, or marks it for later.
    fn clear(&self, id: &str) {
        let mark = self.meta_root.join(format!("{id}{DELETED}"));
        if disk::remove_dir_all(&self.dir(id)).is_err() {
            if !mark.exists() {
                // Unmarked, the folder stays: it is of no script and in nobody's way.
                let _ = disk::write(&mark, b"", false);
            }
        } else if mark.exists() {
            let _ = disk::remove_file(&mark);
        }
    }

    /// Tries again to remove what [`Self::clear`] could not, unless its script came back since.
    pub(super) fn clear_leftovers(&self, names: &HashMap<ScriptId, String>) {
        for entry in fs::read_dir(&self.meta_root)
            .into_iter()
            .flatten()
            .flatten()
        {
            let mark = entry.file_name().to_string_lossy().into_owned();
            match mark.strip_suffix(DELETED) {
                None | Some("") => {}
                Some(id) if names.contains_key(id) => {
                    let _ = disk::remove_file(&entry.path());
                }
                Some(id) => self.clear(id),
            }
        }
    }

    /// As if the note had been unreadable for [`PATIENCE`] already, if it is unreadable.
    #[cfg(test)]
    pub(super) fn lose_patience(&self) {
        let mut notes = UNREADABLE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(since) = notes.get_or_insert_default().get_mut(&self.pending_path()) {
            *since = since.checked_sub(PATIENCE).unwrap();
        }
    }
}

/// What a change that was noted leaves to do in the folders.
#[derive(Default)]
struct Outcome {
    /// The file that was claimed and not filled.
    unfinished: Option<PathBuf>,
    /// The metadata is of no script.
    leftover: bool,
}

/// Gives the file `to` to the script `id`, unless the index has changed since the note was written.
fn rename_in(
    names: &mut HashMap<ScriptId, String>,
    id: &ScriptId,
    to: &String,
    over: &[ScriptId],
    current: bool,
) {
    let free = names
        .iter()
        .all(|(other, name)| name != to || other == id || over.contains(other));
    if current && free {
        names.retain(|_, name| name != to);
        names.insert(id.clone(), to.clone());
    }
}
