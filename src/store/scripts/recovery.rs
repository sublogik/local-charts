//! Recovery when the script index is lost. A file we cannot read today may be
//! the one that identifies a script, so read all the evidence before writing.

use super::*;

/// A script's record and versions are still here, but we could not tell which
/// file is theirs. Keep this with its metadata so another process or a restart
/// cannot turn the missing binding into a deletion on another device.
const UNMATCHED: &str = "unmatched";

/// Read each saved text at most once, even if several files need checking.
struct ScriptEvidence {
    id: ScriptId,
    modified: Option<i64>,
    compiled: Option<String>,
    saved: Option<String>,
}

impl ScriptEvidence {
    fn matches(&self, hash: &str) -> bool {
        self.compiled.as_deref() == Some(hash) || self.saved.as_deref() == Some(hash)
    }

    fn matching_file(&self, files: &[(String, String)], need_unique: bool) -> Option<usize> {
        let mut matches = files
            .iter()
            .enumerate()
            .filter_map(|(at, (_, hash))| self.matches(hash).then_some(at));
        let at = matches.next()?;
        (!need_unique || matches.next().is_none()).then_some(at)
    }
}

impl ScriptStore {
    pub(crate) fn can_confirm_deletion(&self, id: &str) -> bool {
        matches!(self.dir(id).join(UNMATCHED).try_exists(), Ok(false))
    }

    pub(super) fn bound_again(&self, id: &str) {
        let mark = self.dir(id).join(UNMATCHED);
        if mark.exists() {
            let _ = disk::remove_file(&mark);
        }
    }

    pub(super) fn recover_missing_names(
        &self,
        names: &mut HashMap<ScriptId, String>,
        partial: bool,
    ) -> Result<()> {
        let mut paths = Vec::new();
        let mut present = HashSet::new();
        for entry in disk::list(&self.scripts_dir)? {
            let path = entry.path();
            let Some(name) = file_name_of(&path) else {
                continue;
            };
            if name.starts_with('.')
                || !path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case(FILE_EXTENSION))
            {
                continue;
            }
            present.insert(script_name::key(&name));
            paths.push((name, path));
        }
        // A rename by case alone is still the indexed file. Reserve both sides
        // before matching by text, since several scripts may have identical text.
        let mut reserved: HashSet<_> = names.values().map(|name| script_name::key(name)).collect();
        if partial
            && let Stored::Read(backup) =
                read_stored::<HashMap<ScriptId, String>>(&self.index_backup_path())?
        {
            for (id, name) in backup {
                // Deleted scripts can still be in an older backup. Only take an omitted
                // binding with a real file, its metadata and no pending deletion.
                let key = script_name::key(&name);
                if !names.contains_key(&id)
                    && present.contains(&key)
                    && !reserved.contains(&key)
                    && self.record_path(&id).try_exists()?
                    && !self
                        .meta_root
                        .join(format!("{id}{}", pending::DELETED))
                        .try_exists()?
                    && self.can_confirm_deletion(&id)
                {
                    names.insert(id, name);
                    reserved.insert(key);
                }
            }
        }
        let mut bound: HashSet<_> = names
            .iter()
            // A known file removed outside the app is still a normal deletion.
            .filter(|(_, name)| partial || present.contains(&script_name::key(name)))
            .map(|(id, _)| id.clone())
            .collect();
        paths.sort();
        let mut unclaimed = Vec::new();
        let mut indexed = Vec::new();
        for (name, path) in paths {
            if reserved.contains(&script_name::key(&name)) {
                indexed.push((name, path));
                continue;
            }
            if let Some(id) = read_id(&path)
                && bound.insert(id.clone())
            {
                names.insert(id, name);
            } else {
                unclaimed.push((name, path));
            }
        }
        let mut records = Vec::new();
        for entry in disk::list(&self.meta_root)? {
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(id) = file_name_of(&entry.path()) else {
                continue;
            };
            if bound.contains(&id) || (partial && !self.can_confirm_deletion(&id)) {
                continue;
            }
            // A pending cleanup after an explicit deletion is not a lost script.
            if self
                .meta_root
                .join(format!("{id}{}", pending::DELETED))
                .try_exists()?
            {
                continue;
            }
            if let Some(saved) = self.script_evidence(id)? {
                records.push(saved);
            }
        }
        if records.is_empty() {
            return Ok(());
        }
        // Of two scripts with one text, the one last worked on has the first file.
        records.sort_by(|a, b| (b.modified, &b.id).cmp(&(a.modified, &a.id)));
        let mut files = Vec::new();
        let mut taken: HashSet<_> = names
            .values()
            .map(|name| script_name::key(&stem(name)))
            .collect();
        for (name, path) in unclaimed {
            taken.insert(script_name::key(&stem(&name)));
            let source = read_source(&path).ok_or(ScriptStoreError::UnreadableFile)?;
            files.push((name, hash_source(&with_trailing_newline(&source))));
        }
        if !files.is_empty() {
            self.check_reused_names(names, indexed, &records, &mut files)?;
        }
        let mut unmatched = Vec::new();
        for record in records {
            // A revision without a record needs a unique match.
            let at = record.matching_file(&files, record.modified.is_none());
            let id = record.id;
            if let Some(at) = at {
                names.insert(id, files.remove(at).0);
                continue;
            }
            // Do not guess which outside edit goes with the draft. Offer it under a
            // free, portable name. The .pine file is made only on an explicit save.
            if !names.contains_key(&id) && self.read_draft(&id)?.is_some() {
                let base = script_name::portable(tr!("Script"))?;
                let name = script_name::numbered(&base, &taken);
                taken.insert(script_name::key(&name));
                names.insert(id.clone(), format!("{name}.{FILE_EXTENSION}"));
            }
            unmatched.push(id);
        }
        for id in unmatched {
            disk::write(&self.dir(&id).join(UNMATCHED), b"", true)?;
        }
        Ok(())
    }

    /// An old backup may say Foo even after a rename to Bar and a new script named
    /// Foo. Don't move a binding for an ordinary outside edit or copy. Both texts
    /// must identify the change, and the original needs exactly one free file.
    fn check_reused_names(
        &self,
        names: &mut HashMap<ScriptId, String>,
        indexed: Vec<(String, PathBuf)>,
        records: &[ScriptEvidence],
        files: &mut [(String, String)],
    ) -> Result<()> {
        let by_name: HashMap<_, _> = names
            .iter()
            .map(|(id, name)| (script_name::key(name), id.clone()))
            .collect();
        for (name, path) in indexed {
            let Some(id) = by_name.get(&script_name::key(&name)) else {
                continue;
            };
            if read_id(&path).as_ref() == Some(id) {
                continue;
            }
            let Some(original) = self.script_evidence(id.clone())? else {
                continue;
            };
            let Some(at) = original.matching_file(files, true) else {
                continue;
            };
            let source = read_source(&path).ok_or(ScriptStoreError::UnreadableFile)?;
            let hash = hash_source(&with_trailing_newline(&source));
            if !original.matches(&hash) && records.iter().any(|other| other.matches(&hash)) {
                let (renamed, _) = std::mem::replace(&mut files[at], (name, hash));
                names.insert(original.id, renamed);
            }
        }
        Ok(())
    }

    /// A missing record need not cost a script its identity. Only trust a newest version
    /// of this script with an intact id. A locked file must abort recovery, not be skipped.
    fn revision_without_record(&self, id: &str) -> Result<Option<ScriptVersion>> {
        let folder = self.dir(id).join("Revisions");
        if !folder.try_exists()? {
            return Ok(None);
        }
        let mut latest: Option<ScriptVersion> = None;
        for entry in disk::list(&folder)? {
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "json") {
                continue;
            }
            let Stored::Read(version) = read_stored::<ScriptVersion>(&path)? else {
                return Ok(None);
            };
            if version.script_id != id
                || path.file_stem().and_then(|s| s.to_str()) != Some(version.id.as_str())
            {
                return Ok(None);
            }
            if latest
                .as_ref()
                .is_none_or(|v| v.created_at_ms < version.created_at_ms)
            {
                latest = Some(version);
            }
        }
        Ok(latest)
    }

    fn script_evidence(&self, id: ScriptId) -> Result<Option<ScriptEvidence>> {
        let record = match read_stored::<Record>(&self.record_path(&id))? {
            Stored::Read(record) if record.id == id => Some(record),
            Stored::Missing
                if !self.dir(&id).join("Revisions").try_exists()?
                    && self.read_draft(&id)?.is_none() =>
            {
                return Ok(None);
            }
            _ => None,
        };
        let version = if let Some(record) = &record {
            if let Some(latest) = &record.latest_revision_id {
                let path = self
                    .dir(&id)
                    .join("Revisions")
                    .join(format!("{latest}.json"));
                match read_stored::<ScriptVersion>(&path)? {
                    Stored::Read(v) if v.script_id == id && v.id == *latest => Some(v),
                    _ => None,
                }
            } else {
                None
            }
        } else {
            self.revision_without_record(&id)?
        };
        Ok(Some(ScriptEvidence {
            id,
            modified: record.as_ref().map(|r| r.modified_at_ms),
            compiled: record.and_then(|r| r.compile_record).map(|c| c.source_hash),
            saved: version.map(|v| hash_source(&with_trailing_newline(&v.source))),
        }))
    }
}
