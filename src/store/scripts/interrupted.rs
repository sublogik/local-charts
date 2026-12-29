//! Every operation, with each step it takes on the disk failing in turn: alone, as when another
//! program holds a file for a moment, and with all steps after it, as when the app is ended there.

use super::disk::faults::{Fault, during};
use super::*;
use std::collections::BTreeMap;

const ADOPTED: &str = "dddddddddddddddddddddddddddddddd";
const TYPED: &str = "//@version=6\nindicator(\"Typed\")\nplot(low)\n";
const OTHER: &str = "//@version=6\nstrategy(\"Other\")\n";

/// A library with a script of each kind.
struct World {
    root: PathBuf,
    /// Saved twice, starred, then edited outside, with a draft.
    alpha: ScriptId,
    /// Its file is gone; its draft and versions are not.
    beta: ScriptId,
    /// Never saved.
    gamma: ScriptId,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// What a person has of a script.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Held {
    id: ScriptId,
    source: String,
    missing: bool,
    starred: bool,
    draft: Option<String>,
    latest: Option<String>,
    script_type: ScriptType,
}

/// By name.
type Library = BTreeMap<String, Held>;

impl World {
    fn new() -> (Self, ScriptStore) {
        let root = std::env::temp_dir().join(format!("interrupted-{}", new_id()));
        let mut store = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
        let mut make = |name: &str| {
            store
                .create(name, ScriptType::Indicator, None, false)
                .unwrap()
                .id
        };
        let (alpha, beta, gamma) = (make("Alpha"), make("Beta"), make("Gamma"));
        for id in [&alpha, &beta] {
            store.save(id, "plot(open)\n").unwrap();
            store.save(id, "plot(high)\n").unwrap();
            store
                .save_draft(&ScriptDraft {
                    script_id: id.clone(),
                    source: TYPED.into(),
                    modified_at_ms: 5,
                    based_on_revision_id: None,
                    saved_source: Some("plot(close)\n".into()),
                })
                .unwrap();
        }
        store.set_favorite(&alpha, true).unwrap();
        fs::write(root.join("Scripts/Alpha.pine"), "plot(close)\n").unwrap();
        fs::remove_file(root.join("Scripts/Beta.pine")).unwrap();
        fs::write(root.join("Outside.pine"), OTHER).unwrap();
        store.all_scripts().unwrap();
        let world = Self {
            root,
            alpha,
            beta,
            gamma,
        };
        (world, store)
    }

    /// The same library in a folder of its own, read once.
    fn copy(&self) -> (Self, ScriptStore) {
        fn copy_folder(from: &Path, to: &Path) {
            fs::create_dir_all(to).unwrap();
            for entry in fs::read_dir(from).unwrap().flatten() {
                let to = to.join(entry.file_name());
                if entry.path().is_dir() {
                    copy_folder(&entry.path(), &to);
                } else {
                    fs::copy(entry.path(), to).unwrap();
                }
            }
        }
        let world = Self {
            root: std::env::temp_dir().join(format!("interrupted-{}", new_id())),
            alpha: self.alpha.clone(),
            beta: self.beta.clone(),
            gamma: self.gamma.clone(),
        };
        copy_folder(&self.root, &world.root);
        let mut store = world.open();
        store.all_scripts().unwrap();
        (world, store)
    }

    fn open(&self) -> ScriptStore {
        ScriptStore::new(self.root.join("Scripts"), self.root.join("ScriptMetadata"))
    }

    fn library(&self, store: &mut ScriptStore) -> Library {
        let known = [&self.alpha, &self.beta, &self.gamma];
        let mut library = Library::new();
        for script in store.editor_scripts().unwrap() {
            let versions = store.revisions(&script.id).unwrap();
            let latest = script.latest_revision_id.as_ref().map(|latest| {
                let version = versions.iter().find(|version| version.id == *latest);
                version.expect("the latest version is there").source.clone()
            });
            let held = Held {
                missing: store.missing(&script.id),
                starred: script.is_favorite,
                draft: store.draft(&script.id).unwrap().map(|draft| draft.source),
                latest,
                script_type: script.script_type,
                source: script.source,
                id: if known.contains(&&script.id) || script.id == ADOPTED {
                    script.id
                } else {
                    "new".into()
                },
            };
            let twice = library.insert(script.name, held);
            assert!(twice.is_none(), "two scripts of one name");
        }
        library
    }

    /// The texts of a script's versions, each once, though it may have been saved again.
    fn versions(&self, store: &mut ScriptStore, id: &str) -> Vec<String> {
        let versions = store.revisions(id).unwrap();
        let mut texts: Vec<String> = versions.into_iter().map(|version| version.source).collect();
        texts.sort();
        texts
    }
}

/// Whether the library `found` is the one `expected`. A text written outside the app may have become
/// a version before the operation failed: then that is the latest.
fn same(found: &Library, expected: &Library) -> bool {
    let mut found = found.clone();
    for (name, held) in &mut found {
        if held.latest.as_ref() == Some(&held.source)
            && let Some(expected) = expected.get(name)
        {
            held.latest.clone_from(&expected.latest);
        }
    }
    found == *expected
}

struct Operation {
    name: &'static str,
    run: fn(&World, &mut ScriptStore) -> Result<()>,
    /// It is several operations, each of which may have been done when one fails.
    several: bool,
}

const fn one(name: &'static str, run: fn(&World, &mut ScriptStore) -> Result<()>) -> Operation {
    Operation {
        name,
        run,
        several: false,
    }
}

const OPERATIONS: &[Operation] = &[
    one("create", |_, store| {
        store
            .create("New", ScriptType::Indicator, None, false)
            .map(drop)
    }),
    one("create over a numbered name", |_, store| {
        store
            .create("Gamma", ScriptType::Indicator, Some(""), true)
            .map(drop)
    }),
    one("duplicate", |world, store| {
        store.duplicate(&world.alpha).map(drop)
    }),
    one("import", |world, store| {
        store
            .import_file(&world.root.join("Outside.pine"))
            .map(drop)
    }),
    one("adopt", |_, store| {
        store.adopt(ADOPTED, "Gamma", OTHER, true).map(drop)
    }),
    one("adopt a missing one", |world, store| {
        store.adopt(&world.beta, "Beta", OTHER, false).map(drop)
    }),
    one("rename", |world, store| {
        store.rename(&world.alpha, "Omega").map(drop)
    }),
    one("rename by case", |world, store| {
        store.rename(&world.alpha, "ALPHA").map(drop)
    }),
    one("save", |world, store| {
        store.save(&world.alpha, OTHER).map(drop)
    }),
    one("save a new script", |world, store| {
        store.save(&world.gamma, OTHER).map(drop)
    }),
    one("save the typed text", |world, store| {
        store
            .save_editor(&world.alpha, "Alpha", TYPED, "plot(close)\n")
            .map(drop)
    }),
    one("write a missing file again", |world, store| {
        store
            .save_editor(&world.beta, "Beta", TYPED, "plot(close)\n")
            .map(drop)
    }),
    one("save a closed draft", |world, store| {
        store.save_closed_draft(&world.alpha, "Alpha")
    }),
    one("keep a draft", |world, store| {
        store.save_draft(&ScriptDraft {
            script_id: world.alpha.clone(),
            source: OTHER.into(),
            modified_at_ms: 6,
            based_on_revision_id: None,
            saved_source: None,
        })
    }),
    one("discard a draft", |world, store| {
        store.discard_draft(&world.alpha)
    }),
    one("star", |world, store| {
        store.set_favorite(&world.gamma, true)
    }),
    one("delete", |world, store| store.delete(&world.alpha)),
    Operation {
        name: "take a change from another device",
        run: |world, store| store.update_from_remote(&world.alpha, "Gamma", OTHER, false),
        several: true,
    },
];

#[test]
fn an_operation_that_fails_or_is_cut_short_anywhere_is_done_or_undone() {
    let (original, _) = World::new();
    for operation in OPERATIONS {
        let (before, after) = {
            let (world, mut store) = original.copy();
            let before = world.library(&mut store);
            (operation.run)(&world, &mut store).unwrap();
            let after = world.library(&mut world.open());
            assert_eq!(world.library(&mut store), after, "{}", operation.name);
            (before, after)
        };
        assert_ne!(before, after);
        for fault in [Fault::Once, Fault::Stop] {
            for at in 0.. {
                let case = format!("{}, step {at}, {fault:?}", operation.name);
                assert!(at < 200, "{case}");
                let (world, mut store) = original.copy();
                let kept: Vec<_> = [&world.alpha, &world.beta]
                    .map(|id| (id.clone(), world.versions(&mut store, id)))
                    .into();
                let (outcome, reached) = during(at, fault, || (operation.run)(&world, &mut store));
                if !reached {
                    outcome.unwrap();
                    break;
                }
                let found = world.library(&mut world.open());
                if fault == Fault::Once {
                    // The running app and one started now have the same library.
                    assert_eq!(world.library(&mut store), found, "{case}");
                    if !operation.several {
                        let expected = if outcome.is_ok() { &after } else { &before };
                        assert!(same(&found, expected), "{case}: {outcome:?} {found:#?}");
                    }
                }
                if !operation.several {
                    assert!(
                        same(&found, &before) || same(&found, &after),
                        "{case}: {found:#?}"
                    );
                }
                // Trying again does it, once.
                let mut store = if fault == Fault::Once {
                    store
                } else {
                    world.open()
                };
                if found != after {
                    let again = (operation.run)(&world, &mut store);
                    assert!(again.is_ok(), "{case}: {again:?}");
                }
                let mut store = world.open();
                assert_eq!(world.library(&mut store), after, "{case}");
                assert!(!store.meta_root.join("pending.json").exists(), "{case}");
                for (id, texts) in kept {
                    let now = world.versions(&mut store, &id);
                    let deleted = operation.name == "delete" && id == world.alpha;
                    for text in &texts {
                        assert!(deleted || now.contains(text), "{case}: a version is lost");
                    }
                    let once: HashSet<&String> = now.iter().collect();
                    assert_eq!(once.len(), now.len(), "{case}: a version is there twice");
                }
            }
        }
    }
}
