use super::*;

#[test]
fn source_hash_is_sha256() {
    assert_eq!(
        hash_source("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

fn temp_store(tag: &str) -> (ScriptStore, PathBuf) {
    let root = std::env::temp_dir().join(format!("degenview-store-{tag}-{}", new_id()));
    let store = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    (store, root)
}

/// Another store over the same folder, which has read nothing yet.
fn beside(root: &Path) -> ScriptStore {
    ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"))
}

#[test]
fn create_uses_template_and_disambiguates() {
    let (mut store, root) = temp_store("create");
    let first = store
        .create("Alpha", ScriptType::Indicator, None, true)
        .unwrap();
    assert_eq!(
        first.source,
        "//@version=6\nindicator(\"Alpha\", overlay=true)\nplot(close)\n"
    );
    let second = store
        .create("alpha", ScriptType::Strategy, None, true)
        .unwrap();
    assert_eq!(second.name, "alpha 2");
    assert!(matches!(
        store.create("ALPHA", ScriptType::Indicator, None, false),
        Err(ScriptStoreError::NameConflict)
    ));
    assert_eq!(store.all_scripts().unwrap().len(), 2);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn save_updates_type_from_declaration_and_records_revisions() {
    let (mut store, root) = temp_store("save");
    let script = store
        .create("S", ScriptType::Indicator, None, true)
        .unwrap();
    let saved = store
        .save(&script.id, "//@version=6\nstrategy(\"S\")\n")
        .unwrap();
    assert_eq!(saved.script_type, ScriptType::Strategy);
    assert_eq!(
        saved.compile_record.as_ref().unwrap().compiler_version,
        COMPILER_VERSION
    );
    // Mid-edit source with no declaration keeps the old type.
    let kept = store.save(&script.id, "plot(close)\n").unwrap();
    assert_eq!(kept.script_type, ScriptType::Strategy);
    assert_eq!(store.revisions(&script.id).unwrap().len(), 2);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn save_ends_the_file_in_a_newline() {
    let (mut store, root) = temp_store("newline");
    let script = store
        .create("N", ScriptType::Indicator, None, true)
        .unwrap();
    let saved = store
        .save(&script.id, "//@version=6\nindicator(\"N\")\nplot(close)")
        .unwrap();
    assert!(saved.source.ends_with("plot(close)\n"));
    let path = store.file_path(&script.id).unwrap().unwrap();
    assert!(fs::read_to_string(path).unwrap().ends_with("plot(close)\n"));
    // Already terminated, extra blank lines and empty source are left alone.
    assert_eq!(with_trailing_newline("a\n"), "a\n");
    assert_eq!(with_trailing_newline("a\n\n"), "a\n\n");
    assert_eq!(with_trailing_newline(""), "");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn rename_duplicate_favorite_and_draft_round_trip() {
    let (mut store, root) = temp_store("crud");
    let script = store
        .create("One", ScriptType::Indicator, None, true)
        .unwrap();
    let renamed = store.rename(&script.id, "Two").unwrap();
    assert_eq!(renamed.name, "Two");
    assert_eq!(renamed.id, script.id);
    assert!(root.join("Scripts/Two.pine").exists());
    assert!(!root.join("Scripts/One.pine").exists());
    // Case-only rename.
    assert_eq!(store.rename(&script.id, "TWO").unwrap().name, "TWO");

    let copy = store.duplicate(&script.id).unwrap();
    assert_eq!(copy.name, "TWO copy");
    assert!(!copy.is_favorite);
    assert_ne!(copy.id, script.id);

    store.set_favorite(&script.id, true).unwrap();
    let draft = ScriptDraft {
        script_id: script.id.clone(),
        source: "draft".into(),
        modified_at_ms: 5,
        based_on_revision_id: None,
        saved_source: Some(script.source.clone()),
    };
    store.save_draft(&draft).unwrap();
    assert_eq!(store.draft(&script.id).unwrap(), Some(draft));

    // A fresh store over the same folders sees the same ids and the favorite.
    let mut again = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    let all = again.all_scripts().unwrap();
    let loaded = all.iter().find(|s| s.id == script.id).expect("same id");
    assert!(loaded.is_favorite);
    assert_eq!(loaded.name, "TWO");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn external_files_appear_and_stale_compile_records_drop() {
    let (mut store, root) = temp_store("external");
    let script = store
        .create("Ext", ScriptType::Indicator, None, true)
        .unwrap();
    store
        .save(
            &script.id,
            "//@version=6\nindicator(\"Ext\")\nplot(close)\n",
        )
        .unwrap();
    fs::write(
        root.join("Scripts/Ext.pine"),
        "//@version=6\nindicator(\"Ext\")\nplot(open)\n",
    )
    .unwrap();
    fs::write(
        root.join("Scripts/Outside.pine"),
        "//@version=6\nlibrary(\"Outside\")\n",
    )
    .unwrap();
    let all = store.all_scripts().unwrap();
    assert_eq!(all.len(), 2);
    assert!(
        all.iter()
            .find(|s| s.id == script.id)
            .unwrap()
            .compile_record
            .is_none()
    );
    let outside = all.iter().find(|s| s.name == "Outside").unwrap();
    assert_eq!(outside.script_type, ScriptType::Library);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_folder_imports_whole_and_leaves_the_originals() {
    let (mut store, root) = temp_store("folder");
    let source = root.join("swift");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("One.pine"),
        "//@version=6\nindicator(\"One\")\n",
    )
    .unwrap();
    fs::write(source.join("Two.pine"), "//@version=6\nlibrary(\"Two\")\n").unwrap();
    fs::write(source.join("notes.txt"), "ignored").unwrap();
    assert_eq!(store.import_folder(&source).unwrap(), 2);
    let all = store.all_scripts().unwrap();
    assert_eq!(all.len(), 2);
    assert!(source.join("One.pine").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn import_and_delete() {
    let (mut store, root) = temp_store("import");
    let outside = root.join("incoming.pine");
    fs::create_dir_all(&root).unwrap();
    fs::write(&outside, "//@version=6\nstrategy(\"x\")\n").unwrap();
    let imported = store.import_file(&outside).unwrap();
    assert_eq!(imported.name, "incoming");
    assert_eq!(imported.script_type, ScriptType::Strategy);
    let binary = root.join("bad.pine");
    fs::write(&binary, [0xff, 0xfe, 0x41]).unwrap();
    // Latin-1 fallback still reads it.
    assert!(store.import_file(&binary).is_ok());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_save_is_refused_when_the_file_changed_outside_since_it_was_read() {
    let (mut store, dir) = temp_store("checked-save");
    let script = store
        .create("Checked", ScriptType::Indicator, None, false)
        .unwrap();
    let read = store.script(&script.id).unwrap().unwrap().source;
    let path = store.file_path(&script.id).unwrap().unwrap();
    // Unchanged: saves.
    let saved = store
        .save_if_unchanged(&script.id, "//@version=6\nindicator(\"A\")\n", &read)
        .unwrap();
    // Another tool rewrites the file.
    fs::write(&path, "//@version=6\nindicator(\"Outside\")\n").unwrap();
    let refused = store.save_if_unchanged(&script.id, "mine\n", &saved.source);
    assert!(matches!(refused, Err(ScriptStoreError::ChangedOnDisk)));
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "//@version=6\nindicator(\"Outside\")\n",
        "the outside edit is untouched"
    );
    // A plain save still overwrites, as when the person chose to keep their version.
    store.save(&script.id, "mine\n").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "mine\n");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_rewrite_changes_the_files_stamp_and_a_missing_file_has_none() {
    let (mut store, dir) = temp_store("stamp");
    let script = store
        .create("Stamped", ScriptType::Indicator, None, false)
        .unwrap();
    let before = store.file_stamp(&script.id).unwrap();
    assert_eq!(before, store.file_stamp(&script.id).unwrap());
    let path = store.file_path(&script.id).unwrap().unwrap();
    fs::write(
        &path,
        "a much longer text than the template had before\n".repeat(20),
    )
    .unwrap();
    assert_ne!(before, store.file_stamp(&script.id).unwrap());
    assert!(store.file_stamp("no-such-script").is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn every_way_a_name_comes_in_makes_a_file_every_system_accepts() {
    let (mut store, root) = temp_store("portable-names");
    let created = store
        .create("RSI | MACD?", ScriptType::Indicator, None, false)
        .unwrap();
    assert_eq!(created.name, "RSI - MACD-");
    // Another spelling of the same stored name is taken.
    assert!(matches!(
        store.create("RSI : MACD*", ScriptType::Indicator, None, false),
        Err(ScriptStoreError::NameConflict)
    ));
    assert_eq!(store.rename(&created.id, "CON").unwrap().name, "Script CON");

    let id = ScriptStore::fresh_id();
    let adopted = store
        .adopt(&id, "from: elsewhere", "plot(close)\n", false)
        .unwrap();
    assert_eq!(adopted.name, "from- elsewhere");
    // A name that leads out of the library stays inside it.
    let escaped = store
        .adopt(&ScriptStore::fresh_id(), "../evil", "plot(close)\n", false)
        .unwrap();
    assert!(
        root.join(format!("Scripts/{}.pine", escaped.name))
            .is_file()
    );
    assert!(!root.join("evil.pine").exists());
    store
        .update_from_remote(&id, "a/b", "plot(open)\n", false)
        .unwrap();
    assert_eq!(store.script(&id).unwrap().unwrap().name, "a-b");
    assert!(root.join("Scripts/a-b.pine").is_file());
    let _ = std::fs::remove_dir_all(root);
}

/// A file an older version or another tool named stays as it is until it is renamed.
#[cfg(not(windows))]
#[test]
fn a_file_already_named_otherwise_keeps_its_name() {
    let (mut store, root) = temp_store("old-names");
    std::fs::create_dir_all(root.join("Scripts")).unwrap();
    std::fs::write(root.join("Scripts/A | B.pine"), "plot(close)\n").unwrap();
    let found = store.all_scripts().unwrap().remove(0);
    assert_eq!(found.name, "A | B");
    store.save(&found.id, "plot(open)\n").unwrap();
    // Neither an unchanged name nor the same name from another computer renames it.
    store.rename(&found.id, "A | B").unwrap();
    store
        .update_from_remote(&found.id, "A | B", "plot(high)\n", true)
        .unwrap();
    assert!(root.join("Scripts/A | B.pine").is_file());
    // A copy of it is a new file, so it takes a name every system accepts.
    assert_eq!(store.duplicate(&found.id).unwrap().name, "A - B copy");
    let _ = std::fs::remove_dir_all(root);
}

/// Numbering a name that is as long as names get has to make room for the number.
#[test]
fn two_long_names_are_told_apart_by_their_numbers() {
    let (mut store, root) = temp_store("long-names");
    let long = "x".repeat(200);
    let first = store
        .create(&long, ScriptType::Indicator, None, true)
        .unwrap();
    let second = store
        .create("short", ScriptType::Indicator, None, true)
        .unwrap();
    store
        .update_from_remote(&second.id, &long, &first.source, false)
        .unwrap();
    let renamed = store.script(&second.id).unwrap().unwrap().name;
    assert!(renamed.ends_with(" 2") && renamed.len() == 200, "{renamed}");
    let _ = std::fs::remove_dir_all(root);
}

/// The filesystem decides which spellings are one file: APFS takes a precomposed and a decomposed
/// accent for the same, whatever their letters compare as. A new script must not replace either.
#[test]
fn a_new_script_never_replaces_a_file_spelt_another_way() {
    let (mut store, root) = temp_store("spellings");
    let folder = root.join("Scripts");
    std::fs::create_dir_all(&folder).unwrap();
    let existing = folder.join("Cafe\u{301}.pine");
    std::fs::write(&existing, "// mine\n").unwrap();
    let created = store
        .create(
            "Caf\u{e9}",
            ScriptType::Indicator,
            Some("// theirs\n"),
            true,
        )
        .unwrap();
    assert_eq!(std::fs::read_to_string(&existing).unwrap(), "// mine\n");
    assert_eq!(store.all_scripts().unwrap().len(), 2, "{}", created.name);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn claiming_a_name_never_takes_a_file_that_is_there() {
    let (store, root) = temp_store("claim");
    let folder = root.join("Scripts");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&store.meta_root).unwrap();
    std::fs::write(folder.join("Mine.pine"), "// mine\n").unwrap();
    // Even when the list of names in use does not know of it.
    assert!(matches!(
        store.claim("id", "Mine", Default::default(), false, false),
        Err(ScriptStoreError::NameConflict)
    ));
    assert_eq!(
        store
            .claim("id", "Mine", Default::default(), true, false)
            .unwrap(),
        "Mine 2.pine"
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("Mine.pine")).unwrap(),
        "// mine\n"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_rescan_follows_another_stores_creates_and_renames_with_all_their_history() {
    let (mut first, root) = temp_store("shared-index");
    first.all_scripts().unwrap();
    let mut other = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    let id = other
        .create("Second", ScriptType::Indicator, None, false)
        .unwrap()
        .id;
    let saved = other.save(&id, "plot(high)").unwrap();
    other.set_favorite(&id, true).unwrap();
    let draft = ScriptDraft {
        script_id: id.clone(),
        source: "plot(low)".into(),
        modified_at_ms: 5,
        based_on_revision_id: saved.latest_revision_id.clone(),
        saved_source: Some(saved.source.clone()),
    };
    other.save_draft(&draft).unwrap();
    for name in ["Second", "Renamed"] {
        other.rename(&id, name).unwrap();
        let scripts = first.all_scripts().unwrap();
        assert_eq!(scripts.len(), 1);
        let found = &scripts[0];
        assert_eq!(&found.id, &id);
        assert_eq!(found.name, name);
        assert!(found.is_favorite);
        assert_eq!(found.latest_revision_id, saved.latest_revision_id);
        assert_eq!(first.revisions(&found.id).unwrap().len(), 1);
        assert_eq!(first.draft(&found.id).unwrap().as_ref(), Some(&draft));
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_stale_writer_cannot_overwrite_or_delete_the_script_now_using_the_old_name() {
    let (mut stale, root) = temp_store("reused-name");
    let original = stale
        .create("One", ScriptType::Indicator, None, false)
        .unwrap();
    let mut other = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    other.rename(&original.id, "Moved").unwrap();
    let replacement = other
        .create("One", ScriptType::Indicator, Some("other"), false)
        .unwrap();
    stale.save(&original.id, "mine").unwrap();
    assert_eq!(
        fs::read_to_string(root.join("Scripts/One.pine")).unwrap(),
        "other"
    );
    assert_eq!(
        fs::read_to_string(root.join("Scripts/Moved.pine")).unwrap(),
        "mine\n"
    );
    other.rename(&original.id, "Moved again").unwrap();
    let next = other
        .create("Moved", ScriptType::Indicator, None, false)
        .unwrap();
    stale.delete(&original.id).unwrap();
    assert!(other.script(&original.id).unwrap().is_none());
    for id in [replacement.id, next.id] {
        assert!(other.script(&id).unwrap().is_some());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_stores_commit_the_union_of_their_creates() {
    let (mut reader, root) = temp_store("concurrent-index");
    let barrier = std::sync::Barrier::new(8);
    let ids = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|n| {
                let mut store = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
                let barrier = &barrier;
                scope.spawn(move || {
                    store.all_scripts().unwrap();
                    barrier.wait();
                    store
                        .create(&format!("Script {n}"), ScriptType::Indicator, None, false)
                        .unwrap()
                        .id
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<HashSet<_>>()
    });
    let indexed: HashMap<String, String> = read_json(&reader.index_path()).unwrap();
    assert_eq!(indexed.into_keys().collect::<HashSet<_>>(), ids);
    assert_eq!(
        reader
            .all_scripts()
            .unwrap()
            .into_iter()
            .map(|script| script.id)
            .collect::<HashSet<_>>(),
        ids
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn index_recovery_follows_a_rename_that_the_backup_has_not_seen() {
    let (mut store, root) = temp_store("old-backup");
    let source = "plot(open)\n";
    let renamed = store.adopt(&new_id(), "Foo", source, true).unwrap();
    // Only the unclaimed file and id may be matched by text.
    let kept = store.adopt(&new_id(), "Kept", source, false).unwrap();
    let draft = ScriptDraft {
        script_id: renamed.id.clone(),
        source: "plot(low)\n".into(),
        modified_at_ms: 5,
        based_on_revision_id: renamed.latest_revision_id.clone(),
        saved_source: Some(renamed.source.clone()),
    };
    store.save_draft(&draft).unwrap();
    let backup: HashMap<ScriptId, String> = read_json(&store.index_backup_path()).unwrap();
    assert_eq!(backup[&renamed.id], "Foo.pine");
    assert_eq!(backup[&kept.id], "Kept.pine");
    // An older build changed the name without updating the backup. Write a new file
    // so this also exercises recovery on systems that store ids as file attributes.
    fs::remove_file(root.join("Scripts/Foo.pine")).unwrap();
    fs::write(root.join("Scripts/Bar.pine"), source).unwrap();
    fs::write(store.index_path(), [0; 64]).unwrap();
    for _ in 0..2 {
        let mut cold = beside(&root);
        let files = cold.all_scripts().unwrap();
        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|s| s.name == "Kept" && s.id == kept.id));
        let found = files.iter().find(|s| s.name == "Bar").unwrap();
        assert_eq!(found.id, renamed.id);
        assert!(found.is_favorite);
        assert_eq!(found.latest_revision_id, renamed.latest_revision_id);
        assert_eq!(cold.draft(&found.id).unwrap().as_ref(), Some(&draft));
        assert_eq!(cold.editor_scripts().unwrap().len(), 2);
        assert!(cold.knows_all());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn index_recovery_keeps_the_chart_id_when_a_renamed_scripts_name_was_reused() {
    for missing in [None, Some("Foo"), Some("Bar")] {
        check_reused_name(missing);
    }
}

fn check_reused_name(missing: Option<&str>) {
    let (mut store, root) = temp_store("reused-name");
    let original = store.adopt(&new_id(), "Foo", "plot(open)\n", true).unwrap();
    let backup = fs::read(store.index_backup_path()).unwrap();
    store.rename(&original.id, "Bar").unwrap();
    let replacement = store
        .adopt(&new_id(), "Foo", "plot(close)\n", false)
        .unwrap();

    // A restored plain-text library has no extended attributes to tell the files apart.
    for (name, source) in [("Bar", &original.source), ("Foo", &replacement.source)] {
        let file = root.join(format!("Scripts/{name}.pine"));
        fs::remove_file(&file).unwrap();
        fs::write(file, source).unwrap();
    }
    fs::write(store.index_path(), [0; 64]).unwrap();
    fs::write(store.index_backup_path(), backup).unwrap();
    for (name, script) in [("Bar", &original), ("Foo", &replacement)] {
        if missing == Some(name) {
            fs::remove_file(store.record_path(&script.id)).unwrap();
        }
    }
    for _ in 0..2 {
        let mut cold = beside(&root);
        let chart = cold.script(&original.id).unwrap().unwrap();
        assert_eq!(chart.source, original.source);
        assert_eq!(chart.name, "Bar");
        if missing != Some("Bar") {
            assert!(chart.is_favorite);
        }
        assert_eq!(chart.latest_revision_id, original.latest_revision_id);
        let other = cold.script(&replacement.id).unwrap().unwrap();
        assert_eq!(other.name, "Foo");
        assert_eq!(other.source, replacement.source);
        assert!(!other.is_favorite);
        assert_eq!(other.latest_revision_id, replacement.latest_revision_id);
        assert_eq!(cold.all_scripts().unwrap().len(), 2);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_damaged_index_is_never_replaced_with_guesses() {
    let (mut store, root) = temp_store("corrupt-index-create");
    let first = store
        .create("One", ScriptType::Indicator, None, false)
        .unwrap();
    let index = store.index_path();
    fs::write(&index, b"{").unwrap();
    // Creating the next script, without first listing the library, must keep the
    // existing binding and the damaged bytes that had to be replaced.
    let second = store
        .create("Two", ScriptType::Indicator, None, false)
        .unwrap();
    assert_eq!(
        fs::read(index.with_extension("json.damaged")).unwrap(),
        b"{"
    );
    let mut reopened = beside(&root);
    assert_eq!(reopened.all_scripts().unwrap().len(), 2);
    for script in [first, second] {
        let found = reopened.script(&script.id).unwrap().unwrap();
        assert_eq!(found.name, script.name);
        assert_eq!(found.source, script.source);
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_damaged_or_missing_index_costs_no_script_its_id() {
    let (mut store, root) = temp_store("corrupt-index");
    let mut expected = HashSet::new();
    for name in ["One", "Two"] {
        let made = store.create(name, ScriptType::Indicator, None, false);
        expected.insert(made.unwrap().id);
    }
    let ids = |store: &mut ScriptStore| -> HashSet<ScriptId> {
        let scripts = store.all_scripts().unwrap();
        scripts.into_iter().map(|script| script.id).collect()
    };
    let index = store.index_path();
    let backup = store.index_backup_path();
    let damages: [&dyn Fn(&Path); 3] = [
        &|path| fs::write(path, b"{ half").unwrap(),
        &|path| fs::write(path, b"").unwrap(),
        &|path| fs::remove_file(path).unwrap(),
    ];
    for damage in damages {
        // A store that never read the ids has them from the backup.
        damage(&index);
        assert_eq!(ids(&mut beside(&root)), expected);
        // One that has read them needs none.
        damage(&index);
        damage(&backup);
        assert_eq!(ids(&mut store), expected);
        assert_eq!(ids(&mut beside(&root)), expected);
    }
    // Without a backup, as after 1.10.4, a saved script is known by its text.
    let saved = store.all_scripts().unwrap().remove(0);
    let other = store.all_scripts().unwrap().remove(1);
    store.save(&saved.id, "plot(open)\n").unwrap();
    fs::rename(
        root.join(format!("Scripts/{}.pine", saved.name)),
        root.join("Scripts/Moved.pine"),
    )
    .unwrap();
    fs::write(&index, [0; 64]).unwrap();
    fs::remove_file(&backup).unwrap();
    let mut cold = beside(&root);
    let scripts = cold.all_scripts().unwrap();
    assert_eq!(scripts.len(), 2);
    let found = scripts.iter().find(|script| script.name == "Moved");
    assert_eq!(found.unwrap().id, saved.id);
    assert!(scripts.iter().any(|script| script.name == other.name));
    assert!(root.join("ScriptMetadata/index.json.damaged").exists());
    cold.create("Three", ScriptType::Indicator, None, false)
        .unwrap();
    assert_eq!(ids(&mut beside(&root)), ids(&mut cold));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn index_recovery_keeps_unmatched_drafts_in_the_editor_across_restarts() {
    let (mut store, root) = temp_store("recover-drafts");
    let mut drafts = Vec::new();
    for (name, source) in [("Changed", "plot(open)\n"), ("Gone", "plot(high)\n")] {
        let saved = store.adopt(&new_id(), name, source, true).unwrap();
        let draft = ScriptDraft {
            script_id: saved.id,
            source: format!("// draft of {name}\n{source}"),
            modified_at_ms: 5,
            based_on_revision_id: saved.latest_revision_id,
            saved_source: Some(saved.source),
        };
        store.save_draft(&draft).unwrap();
        drafts.push(draft);
    }
    for name in ["Changed", "Gone"] {
        fs::remove_file(root.join(format!("Scripts/{name}.pine"))).unwrap();
    }
    let outside = "plot(low)\n";
    fs::write(root.join("Scripts/Changed.pine"), outside).unwrap();
    fs::write(store.index_path(), [0; 64]).unwrap();
    fs::remove_file(store.index_backup_path()).unwrap();

    for _ in 0..2 {
        let mut cold = beside(&root);
        let files = cold.all_scripts().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].source, outside);
        let editor = cold.editor_scripts().unwrap();
        for draft in &drafts {
            let recovered = editor
                .iter()
                .find(|script| script.id == draft.script_id)
                .expect("the editor must still offer the typed text");
            assert!(recovered.is_favorite);
            assert_eq!(recovered.latest_revision_id, draft.based_on_revision_id);
            assert_eq!(cold.draft(&recovered.id).unwrap().as_ref(), Some(draft));
        }
        assert!(!root.join("Scripts/Gone.pine").exists());
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn index_recovery_waits_for_a_locked_script_or_record_before_binding_ids() {
    use std::os::windows::fs::OpenOptionsExt;
    for lock_source in [true, false] {
        let (mut store, root) = temp_store("recover-locked");
        let saved = store
            .adopt(&new_id(), "Held", "plot(open)\n", true)
            .unwrap();
        let path = if lock_source {
            root.join("Scripts/Held.pine")
        } else {
            store.record_path(&saved.id)
        };
        fs::write(store.index_path(), [0; 64]).unwrap();
        fs::remove_file(store.index_backup_path()).unwrap();
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        let result = beside(&root).all_scripts();
        drop(held);
        assert!(result.is_err(), "recovery read past a lock on {path:?}");
        assert_eq!(fs::read(store.index_path()).unwrap(), [0; 64]);
        assert!(!store.index_backup_path().exists());
        let found = beside(&root).all_scripts().unwrap().remove(0);
        assert_eq!(found.id, saved.id);
        assert_eq!(found.latest_revision_id, saved.latest_revision_id);
        assert!(found.is_favorite);
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn two_ids_for_one_file_are_settled_for_the_script_last_worked_on() {
    let (mut store, root) = temp_store("two-ids");
    let id = store
        .create("One", ScriptType::Indicator, None, false)
        .unwrap()
        .id;
    let mut index: HashMap<ScriptId, String> = read_json(&store.index_path()).unwrap();
    for _ in 0..8 {
        index.insert(new_id(), "One.pine".into());
    }
    fs::write(store.index_path(), serde_json::to_vec(&index).unwrap()).unwrap();
    assert_eq!(beside(&root).all_scripts().unwrap()[0].id, id);
    assert_eq!(store.all_scripts().unwrap()[0].id, id);
    fs::remove_dir_all(root).unwrap();
}

/// A virus scanner, a backup or another editor may hold a file while it is looked at.
#[cfg(windows)]
#[test]
fn a_library_whose_files_are_in_use_for_a_moment_stays_as_it_was() {
    use std::os::windows::fs::OpenOptionsExt;
    let (mut store, root) = temp_store("locked");
    let script = store
        .create("Locked", ScriptType::Indicator, None, true)
        .unwrap();
    store.set_favorite(&script.id, true).unwrap();
    store.save(&script.id, "plot(open)\n").unwrap();
    let script_id = script.id.clone();
    let other = store
        .create("Other", ScriptType::Indicator, None, true)
        .unwrap();
    store.save(&other.id, "plot(low)\n").unwrap();
    store.save(&script.id, "plot(open)\n").unwrap();
    let metadata = root.join("ScriptMetadata");
    for path in [
        root.join("Scripts/Locked.pine"),
        metadata.join("index.json"),
        metadata.join(&script.id).join("script.json"),
    ] {
        let index = path.ends_with("index.json");
        let before = store.all_scripts().unwrap();
        let mut file = fs::OpenOptions::new();
        let held = file.read(true).share_mode(0).open(path).unwrap();
        assert_eq!(store.all_scripts().unwrap(), before);
        assert!(!store.missing(&script.id));
        assert!(store.save(&script.id, "plot(high)\n").is_err());
        assert!(store.set_favorite(&script.id, false).is_err());
        // One that never read it does not give its id away, nor hide the others.
        let mut cold = beside(&root);
        let listed = cold.all_scripts();
        assert_eq!(listed.is_err(), index);
        for script in listed.unwrap_or_default() {
            let same = |known: &LocalScript| known.id == script.id && known.source == script.source;
            assert!(before.iter().any(same));
        }
        assert_eq!(cold.save(&other.id, "plot(low)\n").is_err(), index);
        assert!(!cold.knows_all() || index);
        assert!(cold.save(&script_id, "plot(high)\n").is_err());
        assert!(cold.set_favorite(&script_id, false).is_err());
        drop(held);
        cold.all_scripts().unwrap();
        assert!(cold.knows_all());
        assert_eq!(
            beside(&root).all_scripts().unwrap(),
            store.all_scripts().unwrap()
        );
        assert!(store.script(&script_id).unwrap().unwrap().is_favorite);
    }
    // A file put there while the index cannot be written has no lasting id yet.
    let path = metadata.join("index.json");
    let mut file = fs::OpenOptions::new();
    let held = file.read(true).share_mode(1).open(path).unwrap();
    fs::write(root.join("Scripts/New.pine"), "plot(low)\n").unwrap();
    assert_eq!(beside(&root).all_scripts().unwrap().len(), 2);
    drop(held);
    assert_eq!(beside(&root).all_scripts().unwrap().len(), 3);
    fs::remove_dir_all(root).unwrap();
}

/// A library whose script was renamed from Foo to Bar just as the app ended: only the note tells.
fn renamed_and_ended(tag: &str) -> (ScriptStore, PathBuf, LocalScript) {
    let (mut store, root) = temp_store(tag);
    let script = store
        .create("Foo", ScriptType::Indicator, None, true)
        .unwrap();
    store.set_favorite(&script.id, true).unwrap();
    let script = store.save(&script.id, "plot(open)\n").unwrap();
    let change = Change::Rename {
        to: "Bar.pine".into(),
        over: Vec::new(),
    };
    store.begin(&script.id, change).unwrap();
    let scripts = root.join("Scripts");
    fs::rename(scripts.join("Foo.pine"), scripts.join("Bar.pine")).unwrap();
    (store, root, script)
}

#[cfg(windows)]
#[test]
fn a_note_that_cannot_be_read_for_a_moment_costs_no_script_its_id() {
    use std::os::windows::fs::OpenOptionsExt;
    let (mut store, root, script) = renamed_and_ended("held-note");
    let note = root.join("ScriptMetadata/pending.json");
    let mut file = fs::OpenOptions::new();
    let held = file.read(true).share_mode(0).open(&note).unwrap();
    assert!(beside(&root).all_scripts().is_err());
    assert_eq!(store.all_scripts().unwrap()[0].name, "Foo");
    assert!(
        store
            .create("New", ScriptType::Indicator, None, true)
            .is_err()
    );
    drop(held);
    for mut store in [store, beside(&root)] {
        let listed = store.all_scripts().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!((&listed[0].id, &*listed[0].name), (&script.id, "Bar"));
        assert!(listed[0].is_favorite);
    }
    assert!(!note.exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn a_deleted_scripts_folder_that_is_in_use_blocks_nothing_and_goes_later() {
    use std::os::windows::fs::OpenOptionsExt;
    let (mut store, root) = temp_store("held-folder");
    let mut make = |name| {
        let made = store.create(name, ScriptType::Indicator, None, true);
        made.unwrap().id
    };
    let (gone, back, other) = (make("Gone"), make("Back"), make("Other"));
    let metadata = root.join("ScriptMetadata");
    let hold = |id: &str| {
        let mut file = fs::OpenOptions::new();
        let record = metadata.join(id).join("script.json");
        file.read(true).share_mode(1).open(record).unwrap()
    };
    let held = [hold(&gone), hold(&back)];
    store.delete(&gone).unwrap();
    store.delete(&back).unwrap();
    for (mut store, name) in [(beside(&root), "Cold"), (store, "Warm")] {
        store
            .create(name, ScriptType::Indicator, None, false)
            .unwrap();
        store.rename(&other, &format!("Other {name}")).unwrap();
        assert!(!metadata.join("pending.json").exists());
    }
    // The other device had not heard of the deletion.
    let mut store = beside(&root);
    store.adopt(&back, "Back", "plot(low)\n", false).unwrap();
    drop(held);
    assert_eq!(store.all_scripts().unwrap().len(), 4);
    assert!(!metadata.join(&gone).exists());
    assert_eq!(store.revisions(&back).unwrap().len(), 1);
    let marked = |entry: fs::DirEntry| entry.file_name().to_string_lossy().ends_with(".deleted");
    assert!(!fs::read_dir(&metadata).unwrap().flatten().any(marked));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_note_that_can_never_be_read_does_not_close_the_library() {
    let (store, root, _) = renamed_and_ended("lost-note");
    // Nobody can read a folder as a file.
    let note = root.join("ScriptMetadata/pending.json");
    fs::remove_file(&note).unwrap();
    fs::create_dir(&note).unwrap();
    let mut cold = beside(&root);
    assert!(cold.all_scripts().is_err());
    store.lose_patience();
    assert_eq!(cold.all_scripts().unwrap()[0].name, "Bar");
    cold.create("New", ScriptType::Indicator, None, true)
        .unwrap();
    assert_eq!(beside(&root).all_scripts().unwrap().len(), 2);
    fs::remove_dir_all(root).unwrap();
}

/// Whoever wrote it: an import, another program, another device.
#[test]
fn a_save_keeps_the_text_it_replaces() {
    let (mut store, root) = temp_store("replaced");
    let imported = "//@version=6\nindicator(\"Imported\")\n";
    let script = store
        .create("Kept", ScriptType::Indicator, Some(imported), true)
        .unwrap();
    let texts = |store: &mut ScriptStore| -> Vec<String> {
        let versions = store.revisions(&script.id).unwrap();
        versions.into_iter().map(|version| version.source).collect()
    };
    store.save(&script.id, "plot(open)\n").unwrap();
    assert_eq!(texts(&mut store), ["plot(open)\n", imported]);
    // What a version holds is not kept twice.
    store.save(&script.id, "plot(high)\n").unwrap();
    store.save(&script.id, "plot(high)\n").unwrap();
    assert_eq!(texts(&mut store).len(), 3);
    fs::write(root.join("Scripts/Kept.pine"), "plot(low)").unwrap();
    store.save(&script.id, "plot(high)\n").unwrap();
    assert!(texts(&mut store).contains(&"plot(low)\n".to_owned()));
    // Even if the only version that holds it is the one this save pushes out.
    for index in 0..MAX_REVISIONS {
        store.save(&script.id, &format!("plot({index})\n")).unwrap();
    }
    fs::write(root.join("Scripts/Kept.pine"), "plot(0)\n").unwrap();
    store.save(&script.id, "plot(close)\n").unwrap();
    assert_eq!(texts(&mut store).len(), MAX_REVISIONS);
    assert!(texts(&mut store).contains(&"plot(0)\n".to_owned()));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_rename_cut_short_between_its_two_steps_is_undone() {
    let (mut store, root) = temp_store("half-renamed");
    let script = store
        .create("ema", ScriptType::Indicator, None, false)
        .unwrap();
    fs::rename(
        root.join("Scripts/ema.pine"),
        root.join(format!("Scripts/{RENAMING}{}", script.id)),
    )
    .unwrap();
    assert_eq!(beside(&root).all_scripts().unwrap(), [script]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn replacing_a_file_in_two_steps_does_not_unbind_its_script() {
    let (mut store, root) = temp_store("missing-between-scans");
    let id = store
        .create("Returning", ScriptType::Indicator, None, false)
        .unwrap()
        .id;
    let path = store.file_path(&id).unwrap().unwrap();
    fs::remove_file(&path).unwrap();
    assert!(store.all_scripts().unwrap().is_empty());
    fs::write(&path, "replacement").unwrap();
    let mut reader = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    assert_eq!(reader.script(&id).unwrap().unwrap().source, "replacement");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn typed_text_whose_file_is_away_keeps_its_script_whatever_takes_the_name() {
    let (mut store, root) = temp_store("name-of-a-missing-one");
    let id = store
        .create("Foo", ScriptType::Indicator, None, false)
        .unwrap()
        .id;
    let typed = ScriptDraft {
        script_id: id.clone(),
        source: "typed\n".into(),
        modified_at_ms: 5,
        based_on_revision_id: None,
        saved_source: None,
    };
    store.save_draft(&typed).unwrap();
    fs::remove_file(root.join("Scripts/Foo.pine")).unwrap();
    assert!(matches!(
        store.create("foo", ScriptType::Indicator, None, false),
        Err(ScriptStoreError::NameConflict)
    ));
    let new = store
        .create("Foo", ScriptType::Indicator, None, true)
        .unwrap();
    assert_eq!(new.name, "Foo 2");
    assert!(matches!(
        store.rename(&new.id, "Foo"),
        Err(ScriptStoreError::NameConflict)
    ));
    let adopted = store.adopt(&new_id(), "Foo", "plot(low)\n", false).unwrap();
    assert_eq!(adopted.name, "Foo 3");
    let mut cold = beside(&root);
    assert_eq!(cold.editor_scripts().unwrap().len(), 3);
    assert_eq!(cold.draft(&id).unwrap(), Some(typed));
    // The name is free again with the text gone.
    cold.discard_draft(&id).unwrap();
    assert_eq!(cold.rename(&new.id, "Foo").unwrap().name, "Foo");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_file_renamed_outside_by_its_case_is_the_same_script() {
    let (mut store, root) = temp_store("case-outside");
    let script = store
        .create("Foo", ScriptType::Indicator, Some("plot(open)\n"), false)
        .unwrap();
    store
        .save_draft(&ScriptDraft {
            script_id: script.id.clone(),
            source: "typed\n".into(),
            modified_at_ms: 5,
            based_on_revision_id: None,
            saved_source: Some(script.source.clone()),
        })
        .unwrap();
    let folder = root.join("Scripts");
    fs::rename(folder.join("Foo.pine"), folder.join("foo.pine")).unwrap();
    let listed = store.editor_scripts().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (&listed[0].id, listed[0].name.as_str()),
        (&script.id, "foo")
    );
    store.save_closed_draft(&script.id, "foo").unwrap();
    assert_eq!(
        fs::read_to_string(folder.join("foo.pine")).unwrap(),
        "typed\n"
    );
    assert_eq!(beside(&root).all_scripts().unwrap().len(), 1);
    fs::remove_dir_all(root).unwrap();
}

/// The clock may be set back between two saves.
#[test]
fn a_save_never_prunes_what_it_just_kept() {
    let (mut store, root) = temp_store("clock-set-back");
    let id = store
        .create("Kept", ScriptType::Indicator, None, false)
        .unwrap()
        .id;
    for index in 0..MAX_REVISIONS as i64 {
        let version = ScriptVersion {
            id: new_id(),
            script_id: id.clone(),
            created_at_ms: now_ms() + 86_400_000 + index,
            source: format!("plot({index})\n"),
            compile_status: CompileStatus::Error,
        };
        store.write_revision(&version, false).unwrap();
    }
    fs::write(root.join("Scripts/Kept.pine"), "plot(low)\n").unwrap();
    let saved = store.save(&id, "plot(high)\n").unwrap();
    let versions = store.revisions(&id).unwrap();
    assert_eq!(versions.len(), MAX_REVISIONS);
    assert_eq!(Some(&versions[0].id), saved.latest_revision_id.as_ref());
    assert_eq!(versions[1].source, "plot(low)\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn saving_uses_the_actual_indexed_file_name() {
    let (mut store, root) = temp_store("extension");
    fs::create_dir_all(&store.scripts_dir).unwrap();
    let path = store.scripts_dir.join("Existing.PINE");
    fs::write(&path, "original").unwrap();
    let id = store.all_scripts().unwrap()[0].id.clone();
    store.save_if_unchanged(&id, "new", "original").unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "new\n");
    assert_eq!(store.all_scripts().unwrap().len(), 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_rename_from_an_older_window_keeps_the_latest_revision() {
    let (mut first, root) = temp_store("rename-after-save");
    let script = first
        .create("One", ScriptType::Indicator, None, false)
        .unwrap();
    let mut other = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    let latest = other.save(&script.id, "plot(close)").unwrap();
    let renamed = first.rename(&script.id, "Two").unwrap();
    assert_eq!(renamed.source, latest.source);
    assert_eq!(
        other
            .script(&script.id)
            .unwrap()
            .unwrap()
            .latest_revision_id,
        latest.latest_revision_id
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_checked_saves_cannot_both_replace_the_same_original() {
    let (mut first, root) = temp_store("checked-writers");
    let script = first
        .create("One", ScriptType::Indicator, Some("start"), false)
        .unwrap();
    let mut second = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    second.all_scripts().unwrap();
    let barrier = std::sync::Barrier::new(2);
    let save = |store: &mut ScriptStore, text: &str| {
        barrier.wait();
        store.save_if_unchanged(&script.id, text, "start")
    };
    let (a, b) = std::thread::scope(|scope| {
        let writer = scope.spawn(|| save(&mut first, "plot(high)"));
        let other = save(&mut second, "plot(low)");
        (writer.join().unwrap(), other)
    });
    let (Ok(saved), Err(ScriptStoreError::ChangedOnDisk)) =
        (if a.is_ok() { (a, b) } else { (b, a) })
    else {
        panic!("exactly one writer should see a change");
    };
    assert_eq!(
        first.script(&script.id).unwrap().unwrap().source,
        saved.source
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_bad_script_record_does_not_reset_its_metadata() {
    let (mut store, root) = temp_store("bad-record-warm");
    let script = store
        .create("One", ScriptType::Indicator, None, false)
        .unwrap();
    store.set_favorite(&script.id, true).unwrap();
    let saved = store.save(&script.id, "plot(open)\n").unwrap();
    let path = store.record_path(&script.id);
    fs::write(&path, b"{").unwrap();
    assert!(store.all_scripts().unwrap().remove(0).is_favorite);
    assert_eq!(fs::read(path.with_extension("json.damaged")).unwrap(), b"{");
    let found = beside(&root).script(&script.id).unwrap().unwrap();
    assert!(found.is_favorite);
    assert_eq!(found.latest_revision_id, saved.latest_revision_id);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_misplaced_draft_cannot_be_saved_or_lost_through_another_script() {
    let (mut store, root) = temp_store("draft-owner");
    let first = store
        .create("One", ScriptType::Indicator, None, false)
        .unwrap();
    let other = store
        .create("Two", ScriptType::Indicator, Some(&first.source), false)
        .unwrap();
    let mut draft = ScriptDraft {
        script_id: other.id,
        source: "plot(open)\n".into(),
        modified_at_ms: 5,
        based_on_revision_id: None,
        saved_source: Some(other.source),
    };
    let path = store.dir(&first.id).join("draft.json");
    let bytes = serde_json::to_vec(&draft).unwrap();
    fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        store.draft(&first.id),
        Err(ScriptStoreError::UnreadableFile)
    ));
    assert!(matches!(
        store.save_closed_draft(&first.id, &first.name),
        Err(ScriptStoreError::UnreadableFile)
    ));
    draft.script_id = first.id.clone();
    assert!(matches!(
        store.save_draft(&draft),
        Err(ScriptStoreError::UnreadableFile)
    ));
    assert!(matches!(
        store.discard_draft(&first.id),
        Err(ScriptStoreError::UnreadableFile)
    ));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let found = beside(&root).script(&first.id).unwrap().unwrap();
    assert_eq!(found.source, first.source);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_damaged_record_or_draft_hides_no_script() {
    let (mut store, root) = temp_store("bad-record");
    let script = store
        .create("One", ScriptType::Indicator, None, false)
        .unwrap();
    store
        .create("Two", ScriptType::Indicator, None, false)
        .unwrap();
    store.set_favorite(&script.id, true).unwrap();
    let saved = store.save(&script.id, "plot(open)\n").unwrap();
    let path = store.record_path(&script.id);
    let draft = store.dir(&script.id).join("draft.json");
    fs::write(&draft, b"{ typed").unwrap();
    // A store that never read it has the last version, but not the star.
    fs::write(&path, b"{ half").unwrap();
    let mut cold = beside(&root);
    assert_eq!(cold.all_scripts().unwrap().len(), 2);
    let found = cold.script(&script.id).unwrap().unwrap();
    assert_eq!(found.latest_revision_id, saved.latest_revision_id);
    assert_eq!(
        fs::read(path.with_extension("json.damaged")).unwrap(),
        b"{ half"
    );
    // One that has read it writes it as it was.
    store.set_favorite(&script.id, true).unwrap();
    fs::write(&path, b"").unwrap();
    assert!(store.script(&script.id).unwrap().unwrap().is_favorite);
    assert!(
        beside(&root)
            .script(&script.id)
            .unwrap()
            .unwrap()
            .is_favorite
    );

    assert_eq!(store.draft(&script.id).unwrap(), None);
    let typed = ScriptDraft {
        script_id: script.id.clone(),
        source: "typed".into(),
        modified_at_ms: 5,
        based_on_revision_id: None,
        saved_source: None,
    };
    store.save_draft(&typed).unwrap();
    assert_eq!(store.draft(&script.id).unwrap(), Some(typed));
    assert_eq!(
        fs::read(draft.with_extension("json.damaged")).unwrap(),
        b"{ typed"
    );
    fs::remove_dir_all(root).unwrap();
}

/// Pine Studio keeps one store open while the chart's indicator picker stars through another:
/// saving or renaming from the older one must not take the star back.
#[test]
fn a_store_that_has_not_rescanned_keeps_a_star_set_elsewhere() {
    let (mut studio, root) = temp_store("stale-star");
    let script = studio
        .create("Starred", ScriptType::Indicator, None, true)
        .unwrap();
    let mut picker = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    picker.set_favorite(&script.id, true).unwrap();

    studio
        .save(&script.id, "indicator(\"x\")\nplot(open)\n")
        .unwrap();
    assert!(studio.script(&script.id).unwrap().unwrap().is_favorite);

    picker.set_favorite(&script.id, false).unwrap();
    studio.rename(&script.id, "Renamed").unwrap();
    assert!(!studio.script(&script.id).unwrap().unwrap().is_favorite);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn only_a_save_that_can_run_is_noted_for_the_charts() {
    let (mut store, root) = temp_store("saved");
    let script = store
        .create("Noted", ScriptType::Indicator, None, true)
        .unwrap();
    let good = "//@version=6\nindicator(\"Noted\")\nplot(open)\n";
    store.save(&script.id, good).unwrap();
    store
        .save(&script.id, "//@version=6\nindicator(\"Noted\")\nplot(\n")
        .unwrap();
    // Other tests save too: only this script's note counts.
    let noted: Vec<_> = saved::take()
        .into_iter()
        .filter(|saved| saved.id == script.id)
        .collect();
    assert_eq!(noted.len(), 1);
    assert_eq!(noted[0].source, good);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_loaded_chart_is_offered_the_newest_text_that_compiles() {
    let (mut store, root) = temp_store("current");
    let script = store
        .create("Current", ScriptType::Indicator, None, true)
        .unwrap();
    assert_eq!(saved::current(&script.id).unwrap().source, script.source);
    let good = "//@version=6\nindicator(\"Current\")\nplot(open)\n";
    store.save(&script.id, good).unwrap();
    store
        .save(&script.id, "//@version=6\nindicator(\"Current\")\nplot(\n")
        .unwrap();
    assert_eq!(saved::current(&script.id).unwrap().source, good);

    store.delete(&script.id).unwrap();
    assert_eq!(saved::current(&script.id), None);
    let _ = fs::remove_dir_all(root);
}
