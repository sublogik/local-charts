//! Queues the user's script files for upload: the scan that compares the library with what was
//! last synced. The sink and the record shapes are `sync::record::scripts`.

use crate::store::Store;
use crate::store::sync::Reconciled;
use crate::sync::record::policy::EntityKind;
use crate::sync::record::project::{Projected, ScriptSnapshot, project_script};
use crate::sync::record::scripts::{ScriptCache, ScriptSink};
use std::collections::HashMap;

/// Re-reads the library, refreshes the cache the sync thread uploads from, and queues whatever
/// changed: new scripts, edits, renames, favorites, deletions. Run debounced after a script save,
/// when the app becomes active, and periodically (this also catches edits made in Finder).
/// A library that cannot be listed changes nothing: an I/O error must never read as "deleted".
pub fn scan_scripts(
    store: &Store,
    sink: &mut dyn ScriptSink,
    cache: &ScriptCache,
) -> rusqlite::Result<Reconciled> {
    if store
        .disabled_categories()
        .contains(&crate::sync::record::policy::Category::Scripts)
    {
        return Ok(Reconciled::default());
    }
    let Ok(scripts) = sink.all() else {
        return Ok(Reconciled::default());
    };
    queue_scripts(store, sink, cache, &scripts)
}

/// A scheduled scan reads files before acquiring the shared database handle.
pub(crate) fn queue_scripts(
    store: &Store,
    sink: &dyn ScriptSink,
    cache: &ScriptCache,
    scripts: &[ScriptSnapshot],
) -> rusqlite::Result<Reconciled> {
    let current: HashMap<String, Projected> = scripts
        .iter()
        .map(|script| (script.id.clone(), project_script(script)))
        .collect();
    // Keep the previous snapshot available to the uploader until every
    // corresponding outbox change has succeeded.
    let done = store.in_transaction(|| {
        store.reconcile_kind_with_deletions(EntityKind::Script, &current, |id| {
            sink.can_confirm_deletion(id)
        })
    })?;
    if let Ok(mut shared) = cache.lock() {
        *shared = current;
    }
    Ok(done)
}
