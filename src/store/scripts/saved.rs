//! The user's scripts as charts are to run them. A chart keeps its own copy of a script's source,
//! so the saved one has to be carried to it: a save to the open charts ([`take`]), and to charts
//! loaded later from a layout or a session ([`current`]). Every way of saving (Pine Studio, MCP,
//! iCloud Sync) ends in [`note_if_runnable`].

use super::hash_source;
use super::registry::LibraryRegistry;
use crate::model::pine::script::{CompileStatus, LocalScript, SavedScript, ScriptType};
use local_charts_market_core::lock::lock;
use local_charts_pine::compiler;
use local_charts_pine::syntax::token::Limits;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// A script of the library as the store last read it.
struct Entry {
    read: String,
    // An external edit can reach the library before the user presses Reload.
    // Remember only the fingerprint of the last runnable file it superseded.
    previous: Option<String>,
    /// The newest text of it that compiled, under its name then. `None` if none has.
    runnable: Option<SavedScript>,
}

static SAVED: Mutex<Vec<SavedScript>> = Mutex::new(Vec::new());
static CURRENT: LazyLock<Mutex<HashMap<String, Entry>>> = LazyLock::new(Default::default);

/// Records what the store has read. Scripts it does not hold are left alone.
pub(super) fn publish<'a>(scripts: impl IntoIterator<Item = &'a LocalScript>) {
    let mut current = lock(&CURRENT);
    for script in scripts {
        if script.script_type == ScriptType::Library {
            continue;
        }
        let entry = current.get(&script.id);
        if entry.is_some_and(|entry| {
            entry.read == script.source
                && entry
                    .runnable
                    .as_ref()
                    .is_none_or(|runnable| runnable.name == script.name)
        }) {
            continue;
        }
        let runnable = runs(script)
            .then(|| SavedScript {
                id: script.id.clone(),
                name: script.name.clone(),
                source: script.source.clone(),
            })
            .or_else(|| entry.and_then(|entry| entry.runnable.clone()));
        let previous = entry.and_then(|old| match (&old.runnable, &runnable) {
            (Some(a), Some(b)) if a.source != b.source => Some(hash_source(&a.source)),
            _ => old.previous.clone(),
        });
        current.insert(
            script.id.clone(),
            Entry {
                read: script.source.clone(),
                previous,
                runnable,
            },
        );
    }
}

/// Whether the script compiles. The record of its last save answers, unless the file was changed
/// since.
fn runs(script: &LocalScript) -> bool {
    let status = match &script.compile_record {
        Some(record) if record.source_hash == hash_source(&script.source) => record.status,
        _ => CompileStatus::of(
            &compiler::compile(&script.source, Limits::default(), &LibraryRegistry).diagnostics,
        ),
    };
    status != CompileStatus::Error
}

/// Drops a deleted script: charts keep the copy they have.
pub(super) fn forget(id: &str) {
    lock(&CURRENT).remove(id);
}

/// The script a chart loaded now should run, if the library has one that compiles.
pub fn current(id: &str) -> Option<SavedScript> {
    lock(&CURRENT).get(id)?.runnable.clone()
}

/// A refresh follows the file only from its last known saved version. Studio
/// can apply different text under the same id without saving it.
pub(crate) fn replacement(id: &str, source: &str) -> Option<SavedScript> {
    let current = lock(&CURRENT);
    let entry = current.get(id)?;
    let saved = entry.runnable.as_ref()?;
    (saved.source != source
        && saved.source == entry.read
        && entry.previous.as_ref()? == &hash_source(source))
        .then(|| saved.clone())
}

/// Check only attached script ids and let the caller adopt stable, compilable
/// edits. Keep directory locks, file I/O and compilation off the drawing thread.
pub(crate) fn refresh_files(
    mut store: super::ScriptStore,
    ids: std::collections::HashSet<String>,
) -> Vec<SavedScript> {
    let mut scan = || {
        for id in &ids {
            store.read_again(id);
        }
        let scripts = store.try_sync_scripts().ok()??;
        Some(
            scripts
                .into_iter()
                .filter(|s| ids.contains(&s.id) && s.script_type != ScriptType::Library)
                .map(|s| (s.id, s.source))
                .collect::<HashMap<_, _>>(),
        )
    };
    let Some(before) = scan() else {
        return Vec::new();
    };
    if before.is_empty() {
        return Vec::new();
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    let Some(after) = scan() else {
        return Vec::new();
    };
    after
        .into_iter()
        .filter_map(|(id, source)| {
            if before.get(&id)? != &source {
                return None;
            }
            let saved = current(&id)?;
            if saved.source != source {
                return None;
            }
            let program = compiler::compile(&source, Limits::default(), &LibraryRegistry);
            (program.is_valid()
                && program.declaration.script_type != compiler::program::ScriptType::Library)
                .then_some(saved)
        })
        .collect()
}

/// Notes a script just saved. A chart goes on running what it has while the saved source cannot run.
pub(super) fn note_if_runnable(script: &LocalScript) {
    if runs(script) {
        note(SavedScript {
            id: script.id.clone(),
            name: script.name.clone(),
            source: script.source.clone(),
        });
    }
}

/// Only the latest save of a script is kept.
fn note(script: SavedScript) {
    let mut saved = lock(&SAVED);
    saved.retain(|earlier| earlier.id != script.id);
    saved.push(script);
}

/// Whether a save is waiting to reach the open charts.
pub fn pending() -> bool {
    !lock(&SAVED).is_empty()
}

/// Takes the saves noted since the last call.
pub fn take() -> Vec<SavedScript> {
    std::mem::take(&mut *lock(&SAVED))
}
