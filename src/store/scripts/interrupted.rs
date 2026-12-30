//! Every operation, with each step it takes on the disk failing in turn: alone, as when another
//! program holds a file for a moment, and with all steps after it, as when the app is ended there.
//! Reading is such a step too. And every operation with each file really held open.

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
        let world = self.copy_unread();
        let mut store = world.open();
        store.all_scripts().unwrap();
        (world, store)
    }

    fn copy_unread(&self) -> Self {
        fn copy_folder(from: &Path, to: &Path) {
            fs::create_dir_all(to).unwrap();
            for entry in fs::read_dir(from).unwrap().flatten() {
                if entry.file_name() == "library.lock" {
                    continue;
                }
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
        world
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

/// An operation, with the library before and after it.
struct Trial<'a> {
    original: &'a World,
    operation: &'a Operation,
    before: Library,
    after: Library,
    /// The texts of the versions there were.
    kept: Vec<(ScriptId, Vec<String>)>,
}

impl<'a> Trial<'a> {
    fn new(original: &'a World, operation: &'a Operation) -> Self {
        let (world, mut store) = original.copy();
        let before = world.library(&mut store);
        let kept = [&world.alpha, &world.beta]
            .map(|id| (id.clone(), world.versions(&mut store, id)))
            .into();
        (operation.run)(&world, &mut store).unwrap();
        let after = world.library(&mut world.open());
        assert_eq!(world.library(&mut store), after, "{}", operation.name);
        assert_ne!(before, after);
        Self {
            original,
            operation,
            before,
            after,
            kept,
        }
    }

    /// What must hold once nothing fails any more: the operation `store` tried is done or undone, and
    /// trying again does it, once. `outcome` is `None` if the app was ended in it.
    fn check(&self, case: &str, world: &World, store: ScriptStore, outcome: Option<&Result<()>>) {
        let Self {
            operation,
            before,
            after,
            kept,
            ..
        } = self;
        let mut store = store;
        let found = world.library(&mut world.open());
        if let Some(outcome) = outcome {
            // The running app and one started now have the same library.
            assert_eq!(world.library(&mut store), found, "{case}");
            if !operation.several {
                let expected = if outcome.is_ok() { after } else { before };
                assert!(
                    same(&found, expected),
                    "{case}: {outcome:?} {found:#?} {expected:#?}"
                );
            }
        } else {
            store = world.open();
        }
        if !operation.several {
            assert!(
                same(&found, before) || same(&found, after),
                "{case}: {found:#?}"
            );
        }
        if found != *after {
            let again = (operation.run)(world, &mut store);
            assert!(again.is_ok(), "{case}: {again:?}");
        }
        let mut store = world.open();
        assert_eq!(world.library(&mut store), *after, "{case}");
        for entry in fs::read_dir(&store.meta_root).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let left = name == "pending.json" || name.ends_with(".deleted");
            assert!(!left, "{case}: {name}");
        }
        for (id, texts) in kept {
            let now = world.versions(&mut store, id);
            let deleted = operation.name == "delete" && *id == world.alpha;
            for text in texts {
                assert!(deleted || now.contains(text), "{case}: a version is lost");
            }
            let once: HashSet<&String> = now.iter().collect();
            assert_eq!(once.len(), now.len(), "{case}: a version is there twice");
        }
    }
}

fn files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap().flatten() {
        if entry.path().is_dir() {
            files(&entry.path(), found);
        } else {
            found.push(entry.path());
        }
    }
}

/// Every operation, a few at a time.
fn each_operation(test: impl Fn(Trial) + Sync) {
    let (original, _) = World::new();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(operation) = OPERATIONS.get(next.fetch_add(1, Ordering::Relaxed)) {
                    test(Trial::new(&original, operation));
                }
            });
        }
    });
}

#[test]
fn an_operation_that_fails_or_is_cut_short_anywhere_is_done_or_undone() {
    each_operation(|trial| {
        for fault in [Fault::Once, Fault::Stop] {
            for at in 0.. {
                let case = format!("{}, step {at}, {fault:?}", trial.operation.name);
                assert!(at < 500, "{case}");
                let (world, mut store) = trial.original.copy();
                let (outcome, reached) =
                    during(at, fault, || (trial.operation.run)(&world, &mut store));
                if !reached {
                    outcome.unwrap();
                    break;
                }
                let outcome = (fault == Fault::Once).then_some(&outcome);
                trial.check(&case, &world, store, outcome);
            }
        }
    });
}

/// The app was ended in an operation, and at the next start something cannot be read or written for a
/// moment.
#[test]
fn an_operation_cut_short_is_done_or_undone_though_the_next_start_fails_anywhere() {
    each_operation(|trial| {
        let mut seen = HashSet::new();
        for at in 0.. {
            let (cut, mut store) = trial.original.copy();
            let (_, reached) = during(at, Fault::Stop, || (trial.operation.run)(&cut, &mut store));
            if !reached {
                break;
            }
            if !cut.root.join("ScriptMetadata/pending.json").exists() {
                continue;
            }
            // Ended a reading later, it is the same library, but for ids and times.
            let mut state = Vec::new();
            files(&cut.root, &mut state);
            let mut state: Vec<_> = state
                .iter()
                .filter(|file| file.extension().is_none_or(|end| end != "tmp"))
                .map(|file| (file.as_os_str().len(), fs::metadata(file).unwrap().len()))
                .collect();
            state.sort_unstable();
            if !seen.insert(state) {
                continue;
            }
            for start in 0.. {
                let name = trial.operation.name;
                let case = format!("{name}, ended at step {at}, start fails at {start}");
                assert!(start < 500, "{case}");
                let world = cut.copy_unread();
                let mut store = world.open();
                let (_, reached) = during(start, Fault::Once, || store.all_scripts().map(drop));
                if !reached {
                    break;
                }
                trial.check(&case, &world, store, None);
            }
        }
    });
}

/// Another program has one of the files open: for itself alone, or letting others read it.
#[cfg(windows)]
#[test]
fn an_operation_with_any_file_in_use_is_done_or_undone_and_blocks_nothing_after() {
    use std::os::windows::fs::OpenOptionsExt;
    each_operation(|trial| {
        let mut held = Vec::new();
        files(&trial.original.root, &mut held);
        for path in held {
            let path = path.strip_prefix(&trial.original.root).unwrap();
            for share in [0, 1] {
                let case = format!("{}, {path:?} shared {share}", trial.operation.name);
                let (world, mut store) = trial.original.copy();
                let mut file = fs::OpenOptions::new();
                let file = file.read(true).share_mode(share);
                let file = file.open(world.root.join(path)).unwrap();
                let outcome = (trial.operation.run)(&world, &mut store);
                // Looking does no harm, whoever does.
                let _ = store.all_scripts();
                let _ = world.open().all_scripts();
                // What is in use of one script is in the way of no other.
                if path.parent() != Some(Path::new("ScriptMetadata")) {
                    let made = store.create("Unrelated", ScriptType::Indicator, None, false);
                    let made = made.unwrap_or_else(|error| panic!("{case}: {error}"));
                    store.delete(&made.id).unwrap();
                }
                drop(file);
                trial.check(&case, &world, store, Some(&outcome));
            }
        }
    });
}
