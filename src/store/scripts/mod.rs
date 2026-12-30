//! The persistence authority for user-authored scripts, ported from `ScriptStore.swift`.
//!
//! Each script is a plain `<name>.pine` file in `scripts_dir`, so it can be opened, edited or
//! backed up with any tool. Everything a `.pine` file can't carry — the stable id charts
//! reference, favorite flag, revisions, draft, compile cache — lives beside it in
//! `meta_root/<id>/`. A file finds its id through an extended attribute (which survives Finder
//! renames and moves) and falls back to `index.json` (id → file name) for editors whose atomic
//! saves drop extended attributes. All stores for one library take the same file lock before
//! scanning or changing the index, including imports and other running copies of the app.
//! Each operation has one step that decides it, the move of the `.pine` file; `pending` says how the
//! index follows that move whatever fails or stops around it.
//! A damaged or missing file here costs no more than itself: the index is taken from its backup, or
//! else each file is told by its text, which the metadata of its script has too, a
//! record is made again, and what could not be read is set aside as `<file>.damaged`.

mod disk;
mod looks;
mod pending;
mod recovery;
pub mod registry;
pub mod saved;

use crate::clock::now_ms;
use crate::i18n::tr;
use crate::model::pine::script::{
    CompileStatus, LocalScript, ScriptCompileRecord, ScriptDraft, ScriptId, ScriptType,
    ScriptVersion,
};
use crate::model::pine::script_name::{self, EmptyName, FILE_EXTENSION};
use local_charts_pine::compiler;
use local_charts_pine::syntax::token::Limits;
use looks::{Listed, Look};
use pending::Change;
use registry::LibraryRegistry;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

pub const COMPILER_VERSION: &str = "pine-local-13";
#[cfg(target_os = "macos")]
pub const ID_ATTRIBUTE: &str = "es.nico.degenview.script-id";
const MAX_REVISIONS: usize = 100;
/// Begins the hidden name a file has while only the case of its name changes; its id follows.
const RENAMING: &str = ".renaming-";

#[derive(Debug, thiserror::Error)]
pub enum ScriptStoreError {
    #[error("The script no longer exists.")]
    MissingScript,
    #[error("A script with that name already exists.")]
    NameConflict,
    #[error("The file isn't a readable text file.")]
    UnreadableFile,
    /// The file was edited outside the app since the app last read it, so saving would overwrite
    /// that edit.
    #[error("The file changed outside the app.")]
    ChangedOnDisk,
    #[error(transparent)]
    Name(#[from] EmptyName),
    #[error("{}", tr!("The script’s file would land outside the library."))]
    OutsideLibrary,
    #[error("{0}")]
    Io(String),
}

impl From<std::io::Error> for ScriptStoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

type Result<T> = std::result::Result<T, ScriptStoreError>;

/// Everything about a script except its name and source, which the `.pine` file owns.
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    id: ScriptId,
    #[serde(rename = "type")]
    script_type: ScriptType,
    latest_revision_id: Option<String>,
    created_at_ms: i64,
    modified_at_ms: i64,
    is_favorite: bool,
    compile_record: Option<ScriptCompileRecord>,
}

impl Record {
    fn of(script: &LocalScript) -> Self {
        Self {
            id: script.id.clone(),
            script_type: script.script_type,
            latest_revision_id: script.latest_revision_id.clone(),
            created_at_ms: script.created_at_ms,
            modified_at_ms: script.modified_at_ms,
            is_favorite: script.is_favorite,
            compile_record: script.compile_record.clone(),
        }
    }

    fn script(self, name: String, source: String) -> LocalScript {
        LocalScript {
            id: self.id,
            name,
            script_type: self.script_type,
            source,
            latest_revision_id: self.latest_revision_id,
            created_at_ms: self.created_at_ms,
            modified_at_ms: self.modified_at_ms,
            is_favorite: self.is_favorite,
            compile_record: self.compile_record,
        }
    }
}

/// What tells that a file was rewritten without reading it: when, and how long.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileStamp {
    modified_ms: i64,
    len: u64,
}

#[cfg(test)]
impl FileStamp {
    pub fn for_test(modified_ms: i64, len: u64) -> Self {
        Self { modified_ms, len }
    }
}

pub struct ScriptStore {
    scripts_dir: PathBuf,
    meta_root: PathBuf,
    metadata: HashMap<ScriptId, LocalScript>,
    /// Script id → file name inside `scripts_dir`; persisted as `index.json`.
    file_names: HashMap<ScriptId, String>,
    /// The scripts whose files were there at the last scan and could not be read, the text or the
    /// record.
    unread: HashSet<ScriptId>,
    /// Those of them that this store has never read whole: not listed, or with a record made up
    /// until theirs can be read.
    guessed: HashSet<ScriptId>,
    /// What each script was read from, so a scan reads only what may have changed. A script without
    /// one is read by the next scan.
    looks: HashMap<ScriptId, Look>,
    /// The scripts whose records could not be written after their text was.
    unrecorded: HashSet<ScriptId>,
    loaded: bool,
}

impl ScriptStore {
    pub fn new(scripts_dir: PathBuf, meta_root: PathBuf) -> Self {
        Self {
            scripts_dir,
            meta_root,
            metadata: HashMap::new(),
            file_names: HashMap::new(),
            unread: HashSet::new(),
            guessed: HashSet::new(),
            looks: HashMap::new(),
            unrecorded: HashSet::new(),
            loaded: false,
        }
    }

    /// The store under the app's data directory.
    pub fn default_location() -> Option<Self> {
        let base = crate::paths::data_dir()?;
        Some(Self::new(base.join("Scripts"), base.join("ScriptMetadata")))
    }

    /// Always rescans the folder, so files added, edited or renamed outside the app show up.
    /// Newest first. Only files that may have changed are read again (see `looks`).
    pub fn all_scripts(&mut self) -> Result<Vec<LocalScript>> {
        self.list_scripts(false)
    }

    /// A draft can outlive its file. Only the editor may list that draft as a script.
    /// Charts, library imports and sync must still see only real files.
    pub(crate) fn editor_scripts(&mut self) -> Result<Vec<LocalScript>> {
        self.list_scripts(true)
    }

    fn list_scripts(&mut self, include_drafts: bool) -> Result<Vec<LocalScript>> {
        let _lock = match self.lock_and_rescan() {
            // A file another program holds for a moment: the library stays as last read. What
            // changes a script still fails, so nothing is written from an old reading.
            Err(ScriptStoreError::Io(_)) if self.loaded => None,
            scanned => Some(scanned?),
        };
        let mut scripts: Vec<LocalScript> = self.metadata.values().cloned().collect();
        if include_drafts {
            for (id, name) in &self.file_names {
                if self.missing(id)
                    // One draft that cannot be read must not hide the other scripts.
                    && let Ok(Some(script)) = self.missing_script(id, name)
                {
                    scripts.push(script);
                }
            }
        }
        scripts.sort_by(|a, b| {
            b.modified_at_ms
                .cmp(&a.modified_at_ms)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(scripts)
    }

    pub fn script(&mut self, id: &str) -> Result<Option<LocalScript>> {
        self.lock_and_read(id)?;
        Ok(self.metadata.get(id).cloned())
    }

    /// Whether the last scan could say what every script is. If not, a script it does not list may be
    /// there, and one without a star may have one.
    pub(crate) fn knows_all(&self) -> bool {
        self.guessed.is_empty()
    }

    /// Whether the last scan found a file for this id.
    pub(crate) fn missing(&self, id: &str) -> bool {
        !self.metadata.contains_key(id)
    }

    pub(crate) fn editor_script(&mut self, id: &str) -> Result<Option<LocalScript>> {
        let _lock = self.lock_and_read(id)?;
        if self.missing(id)
            && let Some(name) = self.file_names.get(id)
        {
            return self.missing_script(id, name);
        }
        Ok(self.metadata.get(id).cloned())
    }

    fn missing_script(&self, id: &str, name: &str) -> Result<Option<LocalScript>> {
        let Some(draft) = self.read_draft(id)? else {
            return Ok(None);
        };
        let at = draft.modified_at_ms;
        let record = self.record_or_new(id, &draft.source, at, at)?;
        Ok(Some(record.script(
            stem(name),
            draft.saved_source.unwrap_or_default(),
        )))
    }

    /// Creates a script. With `disambiguating` a taken name becomes "name 2"; without it a taken
    /// name is a `NameConflict`.
    pub fn create(
        &mut self,
        requested: &str,
        script_type: ScriptType,
        source: Option<&str>,
        disambiguating: bool,
    ) -> Result<LocalScript> {
        let _lock = self.lock_index()?;
        let base = script_name::portable(requested)?;
        if !disambiguating && self.is_name_taken(&base, None) {
            return Err(ScriptStoreError::NameConflict);
        }
        let id = new_id();
        let empty = source.is_some_and(str::is_empty);
        let added = self
            .claim(&id, &base, self.taken_names(None), disambiguating, empty)
            .and_then(|file_name| {
                let name = stem(&file_name);
                let now = now_ms();
                let script = LocalScript {
                    id: id.clone(),
                    source: source
                        .map(str::to_owned)
                        .unwrap_or_else(|| template(script_type, &name)),
                    name,
                    script_type,
                    latest_revision_id: None,
                    created_at_ms: now,
                    modified_at_ms: now,
                    is_favorite: false,
                    compile_record: None,
                };
                self.fill(file_name, script, None)
            });
        let script = self.settled(added)?;
        self.publish();
        Ok(script)
    }

    /// Adds a script that already has an identity because it came from another Mac. A taken
    /// name becomes "name 2". The source is compiled and gets a version like any other save.
    pub fn adopt(
        &mut self,
        id: &str,
        requested: &str,
        source: &str,
        favorite: bool,
    ) -> Result<LocalScript> {
        let _lock = self.lock_and_read(id)?;
        self.adopt_locked(id, requested, source, favorite)
    }

    fn adopt_locked(
        &mut self,
        id: &str,
        requested: &str,
        source: &str,
        favorite: bool,
    ) -> Result<LocalScript> {
        if self.metadata.contains_key(id) {
            return Err(ScriptStoreError::NameConflict);
        }
        let base = script_name::portable(requested)?;
        let source = with_trailing_newline(source);
        let taken = self.taken_names(Some(id));
        let added = self
            .claim(id, &base, taken, true, source.is_empty())
            .and_then(|file_name| {
                let now = now_ms();
                let script = LocalScript {
                    id: id.to_owned(),
                    name: stem(&file_name),
                    script_type: ScriptType::Indicator,
                    source: String::new(),
                    latest_revision_id: None,
                    created_at_ms: now,
                    modified_at_ms: now,
                    is_favorite: favorite,
                    compile_record: None,
                };
                self.fill_saved(file_name, script, source)
            });
        let script = self.settled(added)?;
        self.publish();
        saved::note_if_runnable(&script);
        Ok(script)
    }

    /// Writes a script saved with `source` into the empty file claimed for it.
    fn fill_saved(
        &mut self,
        file_name: String,
        mut script: LocalScript,
        source: String,
    ) -> Result<LocalScript> {
        let versions = self.read_revisions(&script.id);
        script.source = source;
        let status = describe(&mut script);
        // An attempt that failed left its version.
        let left = versions
            .first()
            .filter(|version| version.source == script.source);
        let version = left.is_none().then(|| ScriptVersion {
            id: new_id(),
            script_id: script.id.clone(),
            created_at_ms: version_time(&versions),
            source: script.source.clone(),
            compile_status: status,
        });
        script.latest_revision_id = left.or(version.as_ref()).map(|version| version.id.clone());
        self.fill(file_name, script, version)
    }

    /// Brings an existing script in line with another Mac's version: name, source, favorite.
    /// A name that is taken here by a different script becomes "name 2" rather than failing.
    pub fn update_from_remote(
        &mut self,
        id: &str,
        requested: &str,
        source: &str,
        favorite: bool,
    ) -> Result<()> {
        let _lock = self.lock_and_read(id)?;
        let current = self
            .metadata
            .get(id)
            .cloned()
            .ok_or(ScriptStoreError::MissingScript)?;
        // A name the script already has is left alone, whatever it holds.
        let target = if requested == current.name {
            current.name.clone()
        } else {
            let clean = script_name::portable(requested)?;
            if self.is_name_taken(&clean, Some(id)) {
                script_name::numbered(&clean, &self.taken_names(Some(id)))
            } else {
                clean
            }
        };
        if target != current.name {
            self.rename_locked(id, &target)?;
        }
        if with_trailing_newline(source) != current.source {
            self.save_locked(id, source, None)?;
        }
        if favorite != current.is_favorite {
            self.set_favorite_locked(id, favorite)?;
        }
        Ok(())
    }

    /// A fresh script id, like the one a new script gets.
    #[cfg(test)]
    pub fn fresh_id() -> ScriptId {
        new_id()
    }

    /// Saves a copy as "<name> copy" (disambiguated on conflict): a plain script, not a
    /// favorite, no history.
    pub fn duplicate(&mut self, id: &str) -> Result<LocalScript> {
        let original = self.script(id)?.ok_or(ScriptStoreError::MissingScript)?;
        self.create(
            &script_name::with_suffix(&original.name, " copy"),
            original.script_type,
            Some(&original.source),
            true,
        )
    }

    /// Copies an outside `.pine` file into the library. The copy is named after the file
    /// (disambiguated on conflict) and typed by the script's own declaration.
    pub fn import_file(&mut self, path: &Path) -> Result<LocalScript> {
        let source = read_source(path).ok_or(ScriptStoreError::UnreadableFile)?;
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let script_type = declared_type(&source);
        self.create(&stem, script_type, Some(&source), true)
    }

    /// Copies every `.pine` file in `folder` into the library (names disambiguated), returning
    /// how many arrived. Used once to bring the Swift app's scripts across; the originals stay.
    pub fn import_folder(&mut self, folder: &Path) -> Result<usize> {
        let mut files: Vec<PathBuf> = fs::read_dir(folder)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case(FILE_EXTENSION))
                    && !file_name_of(path).is_some_and(|n| n.starts_with('.'))
            })
            .collect();
        files.sort();
        let mut imported = 0;
        for file in files {
            if self.import_file(&file).is_ok() {
                imported += 1;
            }
        }
        Ok(imported)
    }

    /// Where the script's `.pine` file lives inside the library.
    pub fn file_path(&mut self, id: &str) -> Result<Option<PathBuf>> {
        self.lock_index()?;
        Ok(self.path_of(id))
    }

    fn path_of(&self, id: &str) -> Option<PathBuf> {
        self.file_names
            .get(id)
            .map(|name| self.scripts_dir.join(name))
    }

    /// When the script's file was last written and how long it is, from its metadata alone: cheap
    /// enough to ask several times a second. `None` if the file is not there.
    pub fn file_stamp(&mut self, id: &str) -> Option<FileStamp> {
        // The periodic scan follows renames. Poll just this path between scans.
        self.load_if_needed().ok()?;
        let path = self.path_of(id)?;
        let metadata = fs::metadata(path).ok()?;
        Some(FileStamp {
            modified_ms: system_time_ms(metadata.modified().ok()?),
            len: metadata.len(),
        })
    }

    /// `save`, unless the file is no longer what the caller last read (`expected_disk`): then
    /// nothing is written and the answer is `ChangedOnDisk`. An edit made outside the app is never
    /// silently overwritten by an editor that has not seen it.
    pub fn save_if_unchanged(
        &mut self,
        id: &str,
        source: &str,
        expected_disk: &str,
    ) -> Result<LocalScript> {
        let _lock = self.lock_and_read(id)?;
        self.save_locked(id, source, Some(expected_disk))
    }

    /// Save an edited buffer, even if an outside rename or delete took its file away.
    /// A file that came back must pass the usual comparison. Never replace a file
    /// that arrived between scanning the folder and recreating the missing script.
    pub(crate) fn save_editor(
        &mut self,
        id: &str,
        name: &str,
        source: &str,
        expected_disk: &str,
    ) -> Result<LocalScript> {
        let _lock = self.lock_and_read(id)?;
        self.save_editor_locked(id, name, source, expected_disk)
    }

    /// Save All must compare with the file the draft was based on, even when
    /// the person hasn't looked at that script in this session.
    pub(crate) fn save_closed_draft(&mut self, id: &str, name: &str) -> Result<()> {
        let _lock = self.lock_and_read(id)?;
        let Some(draft) = self.read_draft(id)? else {
            return Ok(());
        };
        if self
            .metadata
            .get(id)
            .is_some_and(|file| file.source == draft.source)
        {
            return self.discard_draft_locked(id);
        }
        let expected = draft
            .saved_source
            .as_deref()
            .ok_or(ScriptStoreError::ChangedOnDisk)?;
        self.save_editor_locked(id, name, &draft.source, expected)?;
        Ok(())
    }

    fn save_editor_locked(
        &mut self,
        id: &str,
        name: &str,
        source: &str,
        expected_disk: &str,
    ) -> Result<LocalScript> {
        if !self.missing(id) {
            return self.save_locked(id, source, Some(expected_disk));
        }
        let Some(path) = self.path_of(id) else {
            // An explicit deletion in another app window removed even the metadata.
            return self.adopt_locked(id, name, source, false);
        };
        self.assert_inside_library(&path)?;
        let now = now_ms();
        let record = self.record_or_new(id, source, now, now)?;
        let source = with_trailing_newline(source);
        let file_name = file_name_of(&path).ok_or(ScriptStoreError::MissingScript)?;
        if !self.claim_file(id, &file_name, source.is_empty())? {
            return Err(ScriptStoreError::ChangedOnDisk);
        }
        let mut script = record.script(stem(&file_name), String::new());
        script.modified_at_ms = now;
        let added = self.fill_saved(file_name, script, source);
        let script = self.settled(added)?;
        // The text is in the file. A draft that stays is that same text.
        let _ = self.discard_draft_locked(id);
        self.prune_revisions(id, MAX_REVISIONS);
        self.publish();
        saved::note_if_runnable(&script);
        Ok(script)
    }

    /// Saves new source under the script's current name. The type follows the script's own
    /// declaration; while the source has no single declaration (mid-edit) it keeps the old one.
    pub fn save(&mut self, id: &str, source: &str) -> Result<LocalScript> {
        let _lock = self.lock_and_read(id)?;
        self.save_locked(id, source, None)
    }

    fn save_locked(
        &mut self,
        id: &str,
        source: &str,
        expected_disk: Option<&str>,
    ) -> Result<LocalScript> {
        let source = with_trailing_newline(source);
        let source = source.as_str();
        let mut script = self
            .metadata
            .get(id)
            .cloned()
            .ok_or(ScriptStoreError::MissingScript)?;
        if let Some(expected) = expected_disk
            && with_trailing_newline(&script.source) != with_trailing_newline(expected)
        {
            return Err(ScriptStoreError::ChangedOnDisk);
        }
        let path = self.path_of(id).ok_or(ScriptStoreError::MissingScript)?;
        self.assert_inside_library(&path)?;
        let versions = self.read_revisions(id);
        let at = version_time(&versions);
        let previous = std::mem::replace(&mut script.source, source.to_owned());
        let untouched = template(script.script_type, &script.name);
        // Invalid source saves too; its errors are recorded in the compile record.
        let status = describe(&mut script);
        // Other editors do not take our lock. Check the actual file identified by the scan
        // before writing versions and again after compiling and flushing them.
        let check_file = || {
            if read_source(&path).as_deref() != Some(&previous) {
                return Err(ScriptStoreError::ChangedOnDisk);
            }
            Ok(())
        };
        check_file()?;
        let new_version = source != previous || script.latest_revision_id.is_none();
        let replaced = if previous == untouched {
            None
        } else {
            // Before the version that replaces it.
            self.replaced_version(id, &previous, source, &versions, new_version, at - 1)
        };
        if let Some(replaced) = &replaced {
            self.write_revision(replaced, true)?;
        }
        if new_version {
            // A save that failed after this step left its version.
            let left = versions
                .first()
                .filter(|version| replaced.is_none() && version.source == source);
            script.latest_revision_id = Some(match left {
                Some(version) => version.id.clone(),
                None => {
                    let version = ScriptVersion {
                        id: new_id(),
                        script_id: id.to_owned(),
                        created_at_ms: at,
                        source: source.to_owned(),
                        compile_status: status,
                    };
                    self.write_revision(&version, false)?;
                    version.id
                }
            });
        }
        self.read_again(id);
        check_file()?;
        // This decides: the text is saved, or nothing has changed. What fails after it is made up
        // for by the next scan.
        disk::write(&path, source.as_bytes(), true)?;
        write_id(id, &path);
        self.record_saved(&script);
        // Only a checked save promotes a draft. An import, sync or another
        // writer updating the file must leave the person's draft intact.
        if expected_disk.is_some() {
            let _ = self.discard_draft_locked(id);
        }
        self.metadata.insert(id.to_owned(), script.clone());
        self.prune_revisions(id, MAX_REVISIONS);
        self.publish();
        saved::note_if_runnable(&script);
        Ok(script)
    }

    /// The text a save replaces as a version, if none of the `versions` that stay holds it: written
    /// outside the app, imported, or arrived from another device.
    fn replaced_version(
        &self,
        id: &str,
        replaced: &str,
        source: &str,
        versions: &[ScriptVersion],
        new_version: bool,
        at: i64,
    ) -> Option<ScriptVersion> {
        let text = with_trailing_newline(replaced);
        if text.trim().is_empty()
            || text == source
            || versions
                .iter()
                // Older ones go at the end of this save.
                .take(MAX_REVISIONS - usize::from(new_version))
                .any(|version| with_trailing_newline(&version.source) == text)
        {
            return None;
        }
        let compiled = compiler::compile(&text, Limits::default(), &LibraryRegistry);
        Some(ScriptVersion {
            id: new_id(),
            script_id: id.to_owned(),
            created_at_ms: at,
            source: text,
            compile_status: CompileStatus::of(&compiled.diagnostics),
        })
    }

    /// Renames the script's file and nothing else: source, revisions and draft are untouched.
    pub fn rename(&mut self, id: &str, new_name: &str) -> Result<LocalScript> {
        let _lock = self.lock_and_read(id)?;
        self.rename_locked(id, new_name)
    }

    fn rename_locked(&mut self, id: &str, new_name: &str) -> Result<LocalScript> {
        let mut script = self
            .metadata
            .get(id)
            .cloned()
            .ok_or(ScriptStoreError::MissingScript)?;
        if new_name == script.name {
            return Ok(script);
        }
        let clean = script_name::portable(new_name)?;
        if clean == script.name {
            return Ok(script);
        }
        if self.is_name_taken(&clean, Some(id)) {
            return Err(ScriptStoreError::NameConflict);
        }
        self.read_again(id);
        let renamed = self.rename_file(id, &clean);
        self.settled(renamed)?;
        self.finish();
        script.name = clean;
        script.modified_at_ms = now_ms();
        // It only adds when: the next scan does without.
        let _ = self.write_record(&Record::of(&script), true);
        self.metadata.insert(id.to_owned(), script.clone());
        self.publish();
        Ok(script)
    }

    pub fn set_favorite(&mut self, id: &str, favorite: bool) -> Result<()> {
        let _lock = self.lock_and_read(id)?;
        self.set_favorite_locked(id, favorite)
    }

    fn set_favorite_locked(&mut self, id: &str, favorite: bool) -> Result<()> {
        let script = self
            .metadata
            .get(id)
            .ok_or(ScriptStoreError::MissingScript)?;
        let mut record = Record::of(script);
        record.is_favorite = favorite;
        self.read_again(id);
        self.write_record(&record, true)?;
        if let Some(script) = self.metadata.get_mut(id) {
            script.is_favorite = favorite;
        }
        Ok(())
    }

    pub fn save_draft(&mut self, draft: &ScriptDraft) -> Result<()> {
        let _lock = self.lock_index()?;
        if !self.file_names.contains_key(&draft.script_id) {
            return Err(ScriptStoreError::MissingScript);
        }
        let dir = self.dir(&draft.script_id);
        disk::create_dir_all(&dir)?;
        let path = dir.join("draft.json");
        if matches!(stored_draft(&path, &draft.script_id)?, Stored::Damaged) {
            disk::set_aside(&path);
        }
        disk::write_json(draft, &path, true)?;
        Ok(())
    }

    pub fn draft(&mut self, id: &str) -> Result<Option<ScriptDraft>> {
        self.load_if_needed()?;
        let draft = self.read_draft(id)?;
        // One a save could not remove says what the file says.
        Ok(draft.filter(|draft| {
            self.metadata
                .get(id)
                .is_none_or(|script| with_trailing_newline(&draft.source) != script.source)
        }))
    }

    fn read_draft(&self, id: &str) -> Result<Option<ScriptDraft>> {
        // A damaged draft must not keep the script itself from opening.
        Ok(match stored_draft(&self.dir(id).join("draft.json"), id)? {
            Stored::Read(draft) => Some(draft),
            Stored::Missing | Stored::Damaged => None,
        })
    }

    /// Forgets the unsaved text kept beside a script, so it reopens as saved.
    pub fn discard_draft(&mut self, id: &str) -> Result<()> {
        let _lock = self.lock_index()?;
        self.discard_draft_locked(id)
    }

    fn discard_draft_locked(&self, id: &str) -> Result<()> {
        let path = self.dir(id).join("draft.json");
        stored_draft(&path, id)?;
        disk::remove_file(&path)?;
        Ok(())
    }

    /// Newest first.
    #[cfg(test)]
    pub fn revisions(&mut self, id: &str) -> Result<Vec<ScriptVersion>> {
        self.load_if_needed()?;
        Ok(self.read_revisions(id))
    }

    fn read_revisions(&self, id: &str) -> Vec<ScriptVersion> {
        let mut versions: Vec<ScriptVersion> = disk::list(&self.dir(id).join("Revisions"))
            .into_iter()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .filter_map(|e| read_json(&e.path()))
            .collect();
        versions.sort_by_key(|v| std::cmp::Reverse(v.created_at_ms));
        versions
    }

    /// Moves the script's file to the Trash (so it can be recovered) and drops its metadata.
    pub fn delete(&mut self, id: &str) -> Result<()> {
        let _lock = self.lock_and_read(id)?;
        if !self.metadata.contains_key(id) {
            return Ok(());
        }
        let file = self.path_of(id).ok_or(ScriptStoreError::MissingScript)?;
        let trash = trash_place(&file)?;
        self.begin(
            id,
            Change::Delete {
                trash: trash.clone(),
            },
        )?;
        let moved = disk::rename(&file, &trash).map_err(Into::into);
        self.settled(moved)?;
        self.metadata.remove(id);
        self.file_names.remove(id);
        self.finish();
        saved::forget(id);
        self.publish();
        Ok(())
    }

    /// Writes a copy of the script to `destination`. The id attribute does not travel with it.
    pub fn export(&mut self, id: &str, destination: &Path) -> Result<()> {
        let script = self.script(id)?.ok_or(ScriptStoreError::MissingScript)?;
        disk::write(destination, script.source.as_bytes(), false)?;
        Ok(())
    }

    // MARK: Scanning

    fn load_if_needed(&mut self) -> Result<()> {
        if !self.loaded {
            self.lock_and_rescan()?;
        }
        Ok(())
    }

    /// The index itself is replaced atomically, so lock a separate, stable file.
    fn library_lock(&self) -> Result<fs::File> {
        disk::create_dir_all(&self.scripts_dir)?;
        disk::create_dir_all(&self.meta_root)?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.meta_root.join("library.lock"))?;
        Ok(lock)
    }

    /// Keep the returned file alive through the whole read, edit and publish.
    fn locked_index(&self) -> Result<(fs::File, HashMap<ScriptId, String>)> {
        let lock = self.library_lock()?;
        lock.lock()?;
        Ok((lock, self.read_locked_index()?))
    }

    /// A scheduled sync scan can wait until a later tick. Never mistake a busy
    /// library for an empty one, or publish stale entries as a fresh scan.
    pub(crate) fn try_sync_scripts(&mut self) -> Result<Option<Vec<LocalScript>>> {
        let lock = self.library_lock()?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => return Ok(None),
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
        let names = self.read_locked_index()?;
        self.rescan(names)?;
        Ok(Some(self.metadata.values().cloned().collect()))
    }

    fn read_locked_index(&self) -> Result<HashMap<ScriptId, String>> {
        let names = match read_stored(&self.index_path())? {
            Stored::Read(names) => names,
            lost => self.recover_index(matches!(lost, Stored::Damaged))?,
        };
        // What cannot be written yet is by the next operation. A note that cannot be read is an error:
        // the scan would give the file it tells of to a new script.
        let (names, _) = self.settle(names)?;
        self.clear_leftovers(&names);
        Ok(names)
    }

    /// An older build can have renamed files since this backup. Keep the bindings
    /// that still hold, then try to identify the remaining files by their saved text.
    fn recover_index(&self, damaged: bool) -> Result<HashMap<ScriptId, String>> {
        let mut names: HashMap<ScriptId, String> = match read_stored(&self.index_backup_path())? {
            Stored::Read(names) => names,
            _ => HashMap::new(),
        };
        let taken: HashSet<String> = names.values().cloned().collect();
        for (id, name) in &self.file_names {
            if !taken.contains(name) {
                names.entry(id.clone()).or_insert_with(|| name.clone());
            }
        }
        self.recover_missing_names(&mut names, false)?;
        if damaged {
            disk::set_aside(&self.index_path());
        }
        if damaged || !names.is_empty() {
            // The scan goes on with these names if they cannot be written now.
            let _ = disk::write_json(&names, &self.index_path(), true);
        }
        Ok(names)
    }

    /// Creating many new scripts in a row only needs the names, not a reread of every source.
    fn lock_index(&mut self) -> Result<fs::File> {
        let (lock, names) = self.locked_index()?;
        if !self.loaded || names != self.file_names {
            self.rescan(names)?;
        }
        Ok(lock)
    }

    fn lock_and_rescan(&mut self) -> Result<fs::File> {
        let (lock, names) = self.locked_index()?;
        self.rescan(names)?;
        Ok(lock)
    }

    /// Has the next scan read this script's files, whether or not they look changed.
    pub(crate) fn read_again(&mut self, id: &str) {
        self.looks.remove(id);
    }

    /// For what is about one script: its files are read whatever the listing says. It is an error if
    /// its text cannot be read now, though the library goes on listing it as last read.
    fn lock_and_read(&mut self, id: &str) -> Result<fs::File> {
        self.read_again(id);
        let lock = self.lock_and_rescan()?;
        if self.unread.contains(id) {
            return Err(ScriptStoreError::UnreadableFile);
        }
        Ok(lock)
    }

    /// Rebuilds the catalog against the index read after taking the library lock.
    fn rescan(&mut self, mut index: HashMap<ScriptId, String>) -> Result<()> {
        type Found = (PathBuf, Option<ScriptId>, Option<Listed>);
        let mut entries = disk::list(&self.scripts_dir)?;
        if self.finish_renames(&entries, &index) {
            entries = disk::list(&self.scripts_dir)?;
        }
        let mut files: Vec<Found> = entries
            .into_iter()
            .map(|e| (e.path(), e))
            .filter(|(p, _)| {
                p.extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case(FILE_EXTENSION))
                    && !p
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            })
            .map(|(p, e)| {
                let id = read_id(&p);
                (p, id, Listed::of(&e))
            })
            .collect();
        // A readable index can be older than the files. Before assigning any new id,
        // check for a matching saved script missing from that index. A normal scan
        // still needs only the directory listing to know that no recovery is due.
        let known_names: HashSet<_> = index.values().collect();
        let unlisted = files
            .iter()
            .any(|(path, ..)| file_name_of(path).is_some_and(|name| !known_names.contains(&name)));
        let repaired = if unlisted {
            let before = index.clone();
            self.recover_missing_names(&mut index, true)?;
            index != before
        } else {
            false
        };
        // A Finder duplicate copies the extended attribute too. The file the index already
        // knows under that id keeps it; any other claimant gets a new id.
        let known = |entry: &Found| {
            entry.1.as_ref().is_some_and(|id| {
                index.get(id).map(String::as_str) == file_name_of(&entry.0).as_deref()
            })
        };
        files.sort_by(|a, b| {
            known(b)
                .cmp(&known(a))
                .then_with(|| file_name_of(&a.0).cmp(&file_name_of(&b.0)))
        });
        let by_name = |entries: Vec<(&ScriptId, &String)>| -> HashMap<String, ScriptId> {
            let entries = entries.into_iter();
            entries
                .map(|(id, name)| (name.clone(), id.clone()))
                .collect()
        };
        let mut ids_by_name = by_name(index.iter().collect());
        if ids_by_name.len() != index.len() {
            // Two ids for one file: it is the script last worked on.
            let mut entries: Vec<_> = index.iter().collect();
            entries.sort_by_cached_key(|(id, _)| {
                let record = read_json::<Record>(&self.record_path(id));
                (record.map(|record| record.modified_at_ms), (*id).clone())
            });
            ids_by_name = by_name(entries);
        }

        let present: HashSet<String> = files
            .iter()
            .filter_map(|(path, ..)| file_name_of(path))
            .collect();
        let mut names: HashMap<ScriptId, String> = HashMap::new();
        let mut identified: Vec<(ScriptId, PathBuf, Option<Listed>)> = Vec::new();
        for (path, attribute_id, listed) in files {
            let Some(file_name) = file_name_of(&path) else {
                continue;
            };
            let mut id = attribute_id.clone();
            let indexed = ids_by_name.remove(&file_name).or_else(|| {
                // Renamed outside the app by its case only: still the same script.
                let key = script_name::key(&file_name);
                let respelt = ids_by_name
                    .keys()
                    .filter(|name| !present.contains(*name) && script_name::key(name) == key)
                    .min()
                    .cloned()?;
                ids_by_name.remove(&respelt)
            });
            if id.as_ref().is_none_or(|i| names.contains_key(i)) {
                id = indexed;
            }
            if id.as_ref().is_none_or(|i| names.contains_key(i)) {
                id = Some(new_id());
            }
            let script_id = id.unwrap_or_else(new_id);
            // A copied id may come with the times of the file it was copied from.
            let listed = listed.filter(|_| attribute_id.as_ref().is_none_or(|a| *a == script_id));
            if attribute_id.as_deref() != Some(script_id.as_str()) {
                write_id(&script_id, &path);
            }
            names.insert(script_id.clone(), file_name);
            identified.push((script_id, path, listed));
        }

        let records = looks::listing(&self.meta_root);
        let due = looks::due(&self.looks, Instant::now());
        // Read everything before anything here changes: a failed scan leaves the last one whole.
        let mut found: Vec<(ScriptId, Option<LocalScript>)> = Vec::new();
        let mut looks: HashMap<ScriptId, Look> = HashMap::new();
        let mut unread: HashSet<ScriptId> = HashSet::new();
        let mut guessed: HashSet<ScriptId> = HashSet::new();
        for (script_id, path, listed) in identified {
            let listed = listed.zip(records.get(&script_id).copied());
            // A file by another name, if only by its case, is another file.
            let read_before = self.metadata.contains_key(&script_id)
                && self.file_names.get(&script_id) == names.get(&script_id);
            let last = self.looks.get(&script_id).filter(|_| read_before).copied();
            if let Some(look) = last
                && look.vouches_for(listed)
                && !due.contains(&script_id)
            {
                looks.insert(script_id.clone(), look);
                found.push((script_id, None));
                continue;
            }
            // Before the reading, so that an edit during it is seen as one.
            let look = listed.map(|listed| Look::now(listed, last));
            let read = read_source(&path).map(|source| self.read_script(&script_id, &path, source));
            let mut script = match read {
                Some((script, true)) => script,
                in_part => {
                    // In use by another program, perhaps: it stays as last read, and the next scan
                    // reads it.
                    unread.insert(script_id.clone());
                    if !read_before || self.guessed.contains(&script_id) {
                        guessed.insert(script_id.clone());
                    }
                    let known = read_before && !self.guessed.contains(&script_id);
                    match in_part {
                        // Its text can be shown, at least.
                        Some((script, _)) if !known => found.push((script_id, Some(script))),
                        _ if read_before => found.push((script_id, None)),
                        _ => {}
                    }
                    continue;
                }
            };
            if !read_before {
                self.bound_again(&script_id);
            }
            self.complete_save(&mut script);
            if let Some(look) = look {
                looks.insert(script_id.clone(), look);
            }
            found.push((script_id, Some(script)));
        }

        // A file can disappear between the two steps of an outside editor's save.
        // Keep its identity, but only list scripts we actually read.
        for (name, id) in ids_by_name {
            names.entry(id).or_insert(name);
        }
        if (repaired || names != index)
            && disk::write_json(&names, &self.index_path(), true).is_err()
        {
            // An id that is not kept would be another one next time: files that are new wait until it
            // can be, and the scripts known already do not wait with them.
            names.retain(|id, _| index.contains_key(id));
            found.retain(|(id, _)| index.contains_key(id));
            looks.retain(|id, _| index.contains_key(id));
        }
        if !self.loaded || names != self.file_names {
            self.back_up_index(&names);
        }
        self.metadata = found
            .into_iter()
            .filter_map(|(id, read)| {
                let script = read.or_else(|| self.metadata.remove(&id))?;
                Some((id, script))
            })
            .collect();
        self.looks = looks;
        self.file_names = names;
        self.unread = unread;
        self.guessed = guessed;
        self.loaded = true;
        self.publish();
        Ok(())
    }

    /// Only the case of a name changes in two steps. One that was cut short between them left the
    /// script under a hidden name. `true` if there was one.
    fn finish_renames(&self, entries: &[fs::DirEntry], index: &HashMap<ScriptId, String>) -> bool {
        let mut any = false;
        for entry in entries {
            let hidden = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = hidden.strip_prefix(RENAMING) else {
                continue;
            };
            let name = index
                .get(id)
                .map_or_else(|| id.to_owned(), |name| stem(name));
            // Another file may have the name by now.
            let name = script_name::numbered(&name, &self.taken_names(Some(id)));
            let path = self.file_for_name(&name);
            // One that is in use waits for the next scan, without the others.
            any |= !path.exists() && disk::rename(&entry.path(), &path).is_ok();
        }
        any
    }

    /// The script of the file at `path`, whose text is `source`, with its record; `false` if the
    /// record cannot be read now and one is made up, which is never written.
    fn read_script(&self, id: &str, path: &Path, source: String) -> (LocalScript, bool) {
        let file = fs::metadata(path);
        let time = |at: fn(&fs::Metadata) -> std::io::Result<std::time::SystemTime>| {
            let time = file.as_ref().ok().and_then(|file| at(file).ok());
            time.map(system_time_ms)
        };
        let modified = time(fs::Metadata::modified).unwrap_or_else(now_ms);
        let created = time(fs::Metadata::created).unwrap_or(modified);
        let stored = self.record_or_new(id, &source, created, modified);
        let read = stored.is_ok();
        let mut record = stored.unwrap_or_else(|_| self.new_record(id, &source, created, modified));
        // Edited outside the app: the cached diagnostics describe another source.
        if record
            .compile_record
            .as_ref()
            .is_some_and(|c| c.source_hash != hash_source(&source))
        {
            record.compile_record = None;
        }
        record.modified_at_ms = record.modified_at_ms.max(modified);
        let name = file_name_of(path).map(|name| stem(&name));
        (record.script(name.unwrap_or_default(), source), read)
    }

    /// If the record is not of the text in the file but the newest version is, a save was cut short
    /// between the two. Looked at once for each text, since it reads every version.
    fn complete_save(&mut self, script: &mut LocalScript) {
        let seen = self.metadata.get(&script.id);
        if script.compile_record.is_some()
            || seen.is_some_and(|seen| seen.source == script.source)
                && !self.unrecorded.contains(&script.id)
        {
            return;
        }
        let newest = self.read_revisions(&script.id).into_iter().next();
        if let Some(version) = newest.filter(|version| version.source == script.source) {
            let modified = script.modified_at_ms;
            describe(script);
            script.modified_at_ms = modified;
            script.latest_revision_id = Some(version.id);
            if self.write_record(&Record::of(script), true).is_ok() {
                self.unrecorded.remove(&script.id);
            }
        } else {
            self.unrecorded.remove(&script.id);
        }
    }

    /// The stored record of a script, or a new one if there is none or it is damaged: one bad file
    /// must not hide the library.
    fn record_or_new(
        &self,
        id: &str,
        source: &str,
        created_at_ms: i64,
        modified_at_ms: i64,
    ) -> Result<Record> {
        let path = self.record_path(id);
        match read_stored::<Record>(&path)? {
            Stored::Read(record) if record.id == id => return Ok(record),
            Stored::Missing => {}
            Stored::Read(_) | Stored::Damaged => disk::set_aside(&path),
        }
        let record = self.new_record(id, source, created_at_ms, modified_at_ms);
        // The next scan makes it again if it cannot be written now.
        let _ = self.write_record(&record, false);
        Ok(record)
    }

    fn new_record(
        &self,
        id: &str,
        source: &str,
        created_at_ms: i64,
        modified_at_ms: i64,
    ) -> Record {
        self.metadata
            .get(id)
            .map(Record::of)
            .unwrap_or_else(|| Record {
                id: id.to_owned(),
                script_type: declared_type(source),
                latest_revision_id: self.read_revisions(id).first().map(|v| v.id.clone()),
                created_at_ms,
                modified_at_ms,
                is_favorite: false,
                compile_record: None,
            })
    }

    fn publish(&self) {
        // Libraries first: the other scripts may import them.
        LibraryRegistry::publish(self.metadata.values());
        saved::publish(self.metadata.values());
    }

    // MARK: Files

    fn index_path(&self) -> PathBuf {
        self.meta_root.join("index.json")
    }

    /// The index as this version of the app last wrote or read it.
    fn index_backup_path(&self) -> PathBuf {
        self.meta_root.join("index.backup.json")
    }

    fn back_up_index(&self, names: &HashMap<ScriptId, String>) {
        let path = self.index_backup_path();
        if read_json(&path).as_ref() != Some(names) {
            // After the index itself is on the disk, so one of the two always is.
            let _ = disk::write_json(names, &path, false);
        }
    }

    fn dir(&self, id: &str) -> PathBuf {
        self.meta_root.join(id)
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.dir(id).join("script.json")
    }

    fn file_for_name(&self, name: &str) -> PathBuf {
        self.scripts_dir.join(format!("{name}.{FILE_EXTENSION}"))
    }

    /// Defense in depth behind [`script_name::portable`]: a file must land directly in the library.
    fn assert_inside_library(&self, path: &Path) -> Result<()> {
        if path.parent() == Some(self.scripts_dir.as_path()) {
            Ok(())
        } else {
            Err(ScriptStoreError::OutsideLibrary)
        }
    }

    fn remember_name(&mut self, id: &str, file_name: String) {
        // A new file explicitly created at a missing file's name owns that name now.
        self.file_names.retain(|_, previous| previous != &file_name);
        self.file_names.insert(id.to_owned(), file_name);
    }

    /// Makes the empty file a new script will be written to by [`Self::fill`], and returns its name.
    /// The filesystem has the last word on which names are one file (APFS takes a precomposed and a
    /// decomposed accent for the same), so the file is created only if there is none, and with
    /// `disambiguating` a refused name is numbered further. `taken` are the names known to be in use,
    /// and `empty` tells that the script has no text.
    fn claim(
        &self,
        id: &str,
        base: &str,
        mut taken: HashSet<String>,
        disambiguating: bool,
        empty: bool,
    ) -> Result<String> {
        loop {
            let name = if disambiguating {
                script_name::numbered(base, &taken)
            } else {
                base.to_owned()
            };
            let path = self.file_for_name(&name);
            self.assert_inside_library(&path)?;
            let file_name = file_name_of(&path).ok_or(ScriptStoreError::UnreadableFile)?;
            if self.claim_file(id, &file_name, empty)? {
                return Ok(file_name);
            }
            // A name already in `taken` coming back would never end.
            if !disambiguating || !taken.insert(script_name::key(&name)) {
                return Err(ScriptStoreError::NameConflict);
            }
        }
    }

    /// Makes the empty file `file_name` for this script; `false` if there is a file.
    fn claim_file(&self, id: &str, file_name: &str, empty: bool) -> Result<bool> {
        let path = self.scripts_dir.join(file_name);
        // Before anything is noted: what is there is not ours to take back.
        if path.symlink_metadata().is_ok() {
            return Ok(false);
        }
        self.begin(
            id,
            Change::Add {
                to: file_name.to_owned(),
                empty,
                fresh: !self.dir(id).exists(),
                over: self.owners(file_name, id),
            },
        )?;
        match disk::claim(&path) {
            Ok(()) => Ok(true),
            // Made by another program just now.
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                self.withdraw()?;
                Ok(false)
            }
            Err(error) => self.settled(Err(error.into())),
        }
    }

    /// Writes a script into the file claimed for it. The metadata of a new one comes first: the text
    /// in the file is what makes it a script. A record that is there already changes after that, as
    /// in a save.
    fn fill(
        &mut self,
        file_name: String,
        mut script: LocalScript,
        version: Option<ScriptVersion>,
    ) -> Result<LocalScript> {
        let path = self.scripts_dir.join(&file_name);
        self.read_again(&script.id);
        let recorded = self.record_path(&script.id).exists();
        let filled = version
            .map_or(Ok(()), |version| self.write_revision(&version, true))
            .and_then(|()| match recorded {
                true => Ok(()),
                false => self.write_record(&Record::of(&script), true),
            })
            .and_then(|()| Ok(disk::write(&path, script.source.as_bytes(), true)?));
        if filled.is_err() && script.source.is_empty() {
            // Nothing tells the claimed file from a finished one.
            let _ = disk::remove_file(&path);
        }
        filled?;
        if let Ok(modified) = fs::metadata(&path).and_then(|file| file.modified()) {
            // As the next scan will have it.
            script.modified_at_ms = script.modified_at_ms.max(system_time_ms(modified));
        }
        write_id(&script.id, &path);
        if recorded {
            self.record_saved(&script);
        }
        self.remember_name(&script.id, file_name);
        self.bound_again(&script.id);
        self.metadata.insert(script.id.clone(), script.clone());
        self.finish();
        Ok(script)
    }

    fn rename_file(&mut self, id: &str, name: &str) -> Result<()> {
        let old_name = self
            .file_names
            .get(id)
            .cloned()
            .ok_or(ScriptStoreError::MissingScript)?;
        let source = self.scripts_dir.join(&old_name);
        let destination = self.file_for_name(name);
        self.assert_inside_library(&destination)?;
        let new_file_name = file_name_of(&destination).unwrap_or_default();
        let respelt = script_name::key(&old_name) == script_name::key(&new_file_name);
        if !respelt && destination.exists() {
            return Err(ScriptStoreError::NameConflict);
        }
        self.begin(
            id,
            Change::Rename {
                to: new_file_name.clone(),
                over: self.owners(&new_file_name, id),
            },
        )?;
        if respelt {
            // Only case or the spelling of an accent changes: where the volume takes the two
            // for one file, the destination "exists".
            let temporary = self.scripts_dir.join(format!("{RENAMING}{id}"));
            disk::rename(&source, &temporary)?;
            disk::rename(&temporary, &destination).inspect_err(|_| {
                let _ = disk::rename(&temporary, &source);
            })?;
        } else {
            disk::rename(&source, &destination)?;
        }
        self.remember_name(id, new_file_name);
        Ok(())
    }

    fn write_record(&self, record: &Record, flush: bool) -> Result<()> {
        disk::create_dir_all(&self.dir(&record.id))?;
        disk::write_json(record, &self.record_path(&record.id), flush)?;
        Ok(())
    }

    /// After the text is in the file. A record that cannot be written now is made by a later scan
    /// ([`Self::complete_save`]).
    fn record_saved(&mut self, script: &LocalScript) {
        if self.write_record(&Record::of(script), true).is_err() {
            self.unrecorded.insert(script.id.clone());
        }
    }

    fn write_revision(&self, revision: &ScriptVersion, flush: bool) -> Result<()> {
        let dir = self.dir(&revision.script_id).join("Revisions");
        disk::create_dir_all(&dir)?;
        disk::write_json(revision, &dir.join(format!("{}.json", revision.id)), flush)?;
        Ok(())
    }

    fn prune_revisions(&self, id: &str, keeping: usize) {
        for revision in self.read_revisions(id).into_iter().skip(keeping) {
            let _ =
                disk::remove_file(&self.dir(id).join(format!("Revisions/{}.json", revision.id)));
        }
    }

    // MARK: Names

    /// The names no new script can have, as [`script_name::key`]s: those of the files in the
    /// library, from the folder's listing alone, without reading any of them.
    pub fn names_in_use(&self) -> HashSet<String> {
        self.taken_names(None)
    }

    /// The keys of the names in use: catalog scripts, those the editor lists for their typed text
    /// though their files are gone, and every file on disk (files not yet in the catalog still
    /// occupy their names).
    fn taken_names(&self, excluding: Option<&str>) -> HashSet<String> {
        let mut taken: HashSet<String> = self
            .metadata
            .values()
            .filter(|s| Some(s.id.as_str()) != excluding)
            .map(|s| script_name::key(&s.name))
            .collect();
        // The file of a script with typed text is away, but the script is still there to save.
        taken.extend(
            self.file_names
                .iter()
                .filter(|(id, _)| Some(id.as_str()) != excluding && self.missing(id))
                .filter(|(id, _)| !matches!(self.read_draft(id), Ok(None)))
                .map(|(_, name)| script_name::key(&stem(name))),
        );
        let own = excluding.and_then(|id| self.file_names.get(id));
        for entry in disk::list(&self.scripts_dir).into_iter().flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            if Some(&file) != own {
                taken.insert(script_name::key(&stem(&file)));
            }
        }
        taken
    }

    fn is_name_taken(&self, name: &str, excluding: Option<&str>) -> bool {
        self.taken_names(excluding)
            .contains(&script_name::key(name))
    }
}

/// `source` ending in a newline: saved scripts always do, so files stay POSIX text and diffs
/// stay clean. Empty source stays empty; extra trailing newlines are the author's.
pub fn with_trailing_newline(source: &str) -> String {
    let mut text = source.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// The starter source for a new script of `script_type`.
pub fn template(script_type: ScriptType, title: &str) -> String {
    let safe = title.replace('"', "'");
    match script_type {
        ScriptType::Indicator => {
            format!("//@version=6\nindicator(\"{safe}\", overlay=true)\nplot(close)\n")
        }
        ScriptType::Strategy => format!("//@version=6\nstrategy(\"{safe}\", overlay=true)\n"),
        ScriptType::Library => format!("//@version=6\nlibrary(\"{safe}\")\n"),
    }
}

/// The type a script's own declaration gives (indicator when it has none).
pub fn declared_type(source: &str) -> ScriptType {
    compiler::compile(source, Limits::default(), &LibraryRegistry)
        .declaration
        .script_type
        .into()
}

/// A stable SHA-256 hash of a script's source, shared by compile-cache and alert identity.
pub fn hash_source(source: &str) -> String {
    use sha2::{Digest, Sha256};

    format!("{:x}", Sha256::digest(source.as_bytes()))
}

fn stem(file_name: &str) -> String {
    Path::new(file_name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| file_name.to_owned())
}

fn file_name_of(path: &Path) -> Option<String> {
    path.file_name().map(|n| n.to_string_lossy().into_owned())
}

fn system_time_ms(time: std::time::SystemTime) -> i64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// UTF-8, falling back to ISO Latin-1.
fn read_source(path: &Path) -> Option<String> {
    let data = disk::read(path).ok()?;
    Some(match String::from_utf8(data) {
        Ok(text) => text,
        Err(error) => error.into_bytes().iter().map(|&b| b as char).collect(),
    })
}

/// What a JSON file of the library holds.
enum Stored<T> {
    Missing,
    /// It is there and can be read, but it is not what it should be: a power cut left it empty.
    Damaged,
    Read(T),
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    match read_stored(path) {
        Ok(Stored::Read(value)) => Some(value),
        _ => None,
    }
}

/// Even two scripts with the same saved text cannot share a draft. A misplaced draft
/// still belongs to its authoring script, so do not promote, overwrite or remove it.
fn stored_draft(path: &Path, id: &str) -> Result<Stored<ScriptDraft>> {
    match read_stored::<ScriptDraft>(path)? {
        Stored::Read(draft) if draft.script_id != id => Err(ScriptStoreError::UnreadableFile),
        stored => Ok(stored),
    }
}

/// An error means that the file cannot be read now, which says nothing of what it holds.
fn read_stored<T: DeserializeOwned>(path: &Path) -> Result<Stored<T>> {
    match disk::read(path) {
        Ok(data) => Ok(serde_json::from_slice(&data).map_or(Stored::Damaged, Stored::Read)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Stored::Missing),
        Err(error) => Err(error.into()),
    }
}

/// Compiles the script's text and takes from it what its record holds. The type follows the script's
/// own declaration; without one it stays.
fn describe(script: &mut LocalScript) -> CompileStatus {
    let compiled = compiler::compile(&script.source, Limits::default(), &LibraryRegistry);
    let status = CompileStatus::of(&compiled.diagnostics);
    let now = now_ms();
    // PINE3001: a missing or duplicated declaration, so `script_type` is only a default.
    if !compiled.diagnostics.iter().any(|d| d.code == "PINE3001") {
        script.script_type = compiled.declaration.script_type.into();
    }
    script.modified_at_ms = now;
    script.compile_record = Some(ScriptCompileRecord {
        source_hash: hash_source(&script.source),
        compiler_version: COMPILER_VERSION.to_owned(),
        pine_version: compiled.declaration.pine_version,
        status,
        diagnostics: compiled.diagnostics,
        compiled_at_ms: now,
    });
    status
}

/// When a version made now was made, with room for one before it. After the ones there are, `versions`
/// (newest first), even if the clock was set back since: they are ordered and pruned by this.
fn version_time(versions: &[ScriptVersion]) -> i64 {
    let newest = versions.first().map_or(0, |version| version.created_at_ms);
    now_ms().max(newest.saturating_add(2))
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// 32 random-looking hex digits. `RandomState` is seeded from the OS, so no RNG crate is needed.
fn new_id() -> ScriptId {
    use std::hash::{BuildHasher, Hasher};
    let state = std::collections::hash_map::RandomState::new();
    let mut parts = [0u64; 2];
    for part in &mut parts {
        let mut hasher = state.build_hasher();
        hasher.write_u64(now_ms() as u64);
        hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
        *part = hasher.finish();
    }
    format!("{:016x}{:016x}", parts[0], parts[1])
}

/// Where `file` goes in `~/.Trash` (the app's own `Trash` folder off macOS): under a free name, so it
/// can be recovered.
fn trash_place(file: &Path) -> Result<PathBuf> {
    let trash_dir = if cfg!(test) {
        // Beside the library, which a test removes whole.
        file.ancestors().nth(2).map(|root| root.join("Trash"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".Trash"))
    } else {
        crate::paths::data_dir().map(|dir| dir.join("Trash"))
    }
    .ok_or_else(|| std::io::Error::other("no home directory"))?;
    disk::create_dir_all(&trash_dir)?;
    let base = stem(&file_name_of(file).unwrap_or_default());
    let mut target = trash_dir.join(format!("{base}.{FILE_EXTENSION}"));
    let mut n = 2;
    while target.exists() {
        target = trash_dir.join(format!("{base} {n}.{FILE_EXTENSION}"));
        n += 1;
    }
    Ok(target)
}

#[cfg(target_os = "macos")]
fn read_id(path: &Path) -> Option<ScriptId> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let attribute = CString::new(ID_ATTRIBUTE).ok()?;
    let mut buffer = [0u8; 64];
    // SAFETY: both strings are NUL-terminated and `buffer` is valid for `buffer.len()` bytes.
    let length = unsafe {
        libc::getxattr(
            path.as_ptr(),
            attribute.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            0,
            0,
        )
    };
    if length <= 0 {
        return None;
    }
    let text = std::str::from_utf8(&buffer[..length as usize]).ok()?;
    (text.len() == 32 && text.bytes().all(|b| b.is_ascii_hexdigit())).then(|| text.to_owned())
}

#[cfg(target_os = "macos")]
fn write_id(id: &str, path: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let (Ok(path), Ok(attribute)) = (
        CString::new(path.as_os_str().as_bytes()),
        CString::new(ID_ATTRIBUTE),
    ) else {
        return;
    };
    // SAFETY: both strings are NUL-terminated and `id` is valid for `id.len()` bytes.
    unsafe {
        libc::setxattr(
            path.as_ptr(),
            attribute.as_ptr(),
            id.as_ptr().cast(),
            id.len(),
            0,
            0,
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn read_id(_path: &Path) -> Option<ScriptId> {
    None
}

#[cfg(not(target_os = "macos"))]
fn write_id(_id: &str, _path: &Path) {}

#[cfg(test)]
mod builds;
#[cfg(test)]
mod interrupted;
#[cfg(test)]
mod tests;
