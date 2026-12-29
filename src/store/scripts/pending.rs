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
//! Local Charts 1.10.4 and earlier do not know the note. Its `was` and `over` tell whether the index
//! has moved on without it; then it says nothing.

use super::{Result, ScriptStore, Stored, disk, file_name_of, read_stored};
use crate::model::pine::script::ScriptId;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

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
        let (names, settled) = self.settle(names);
        settled?;
        self.back_up_index(&names);
        Ok(())
    }

    /// The index with the noted change finished or dropped, as the folder shows it. The error is
    /// what keeps the note open; the names are right all the same.
    pub(super) fn settle(
        &self,
        mut names: HashMap<ScriptId, String>,
    ) -> (HashMap<ScriptId, String>, Result<()>) {
        let pending: Pending = match read_stored(&self.pending_path()) {
            Ok(Stored::Read(pending)) => pending,
            Ok(Stored::Missing) => return (names, Ok(())),
            // Not one of ours: they are written whole.
            Ok(Stored::Damaged) => {
                let removed = disk::remove_file(&self.pending_path());
                return (names, removed.map_err(Into::into));
            }
            Err(error) => return (names, Err(error)),
        };
        let settled = self.apply(&pending, &mut names);
        (names, settled)
    }

    fn apply(&self, pending: &Pending, names: &mut HashMap<ScriptId, String>) -> Result<()> {
        // Names exactly as they are spelt: `exists` ignores case.
        let mut files: HashSet<String> = fs::read_dir(&self.scripts_dir)?
            .flatten()
            .filter_map(|entry| file_name_of(&entry.path()))
            .collect();
        let id = &pending.id;
        let current = names.get(id) == pending.was.as_ref();
        let was_there = pending.was.as_ref().is_some_and(|was| files.contains(was));
        let mut leftover = false;
        let mut unfinished = Ok(());
        let before = names.clone();
        match &pending.change {
            Change::Add {
                to,
                empty,
                fresh,
                over,
            } => {
                let path = self.scripts_dir.join(to);
                if !empty && files.contains(to) && fs::metadata(&path)?.len() == 0 {
                    unfinished = disk::remove_file(&path);
                    files.remove(to);
                }
                if files.contains(to) {
                    rename_in(names, id, to, over, current);
                } else {
                    leftover = *fresh && !names.contains_key(id);
                }
            }
            Change::Rename { to, over } => {
                if files.contains(to) && !was_there {
                    rename_in(names, id, to, over, current);
                }
            }
            Change::Delete { trash } => {
                if trash.exists() && !was_there && (current || !names.contains_key(id)) {
                    names.remove(id);
                    leftover = true;
                }
            }
        }
        unfinished?;
        if *names != before {
            disk::write_json(names, &self.index_path(), true)?;
        }
        if leftover {
            disk::remove_dir_all(&self.dir(id))?;
        }
        disk::remove_file(&self.pending_path())?;
        Ok(())
    }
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
