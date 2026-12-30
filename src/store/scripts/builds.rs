//! Whether two builds of the app read one library the same. Charts name a script by its id, so an
//! update must find every script under the id, text, star, versions and draft it had. One build makes
//! random libraries and writes down what it reads in them; the other then has to read the same:
//! `LIBRARIES=<empty folder> LIBRARIES_STEP=make <old test program> two_builds --ignored`, then the
//! same with `check` and the new one. The other way round it shows whether going back is safe, and
//! `use` checks, works on and writes down libraries that the other build made.
use super::*;
use std::fmt::Write;

const LIBRARIES: u64 = 40;

fn random(state: &mut u64, below: usize) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state % below as u64) as usize
}

fn open(root: &Path) -> ScriptStore {
    ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"))
}

/// Everything a library holds, as `store` reads it.
fn told(store: &mut ScriptStore) -> String {
    let mut scripts = store.all_scripts().unwrap();
    scripts.sort_by(|a, b| a.id.cmp(&b.id));
    let mut text = String::new();
    for script in scripts {
        let mut versions = store.revisions(&script.id).unwrap();
        versions.sort_by(|a, b| a.id.cmp(&b.id));
        writeln!(text, "{script:#?}\n{versions:#?}").unwrap();
        // Not all of a draft: one build may note more in it than the other knows. Nor one that says
        // what the file says, which newer builds do not count as one.
        if let Some(draft) = store.draft(&script.id).unwrap()
            && with_trailing_newline(&draft.source) != script.source
        {
            let ScriptDraft {
                source,
                modified_at_ms,
                based_on_revision_id,
                ..
            } = draft;
            writeln!(text, "{source:?} {modified_at_ms} {based_on_revision_id:?}").unwrap();
        }
    }
    text
}

/// The bytes of every script file.
fn files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files: Vec<_> = fs::read_dir(root.join("Scripts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect();
    files.sort();
    files
}

/// Work in the app and outside it, by steps `from` on.
fn work(root: &Path, seed: u64, from: i64) {
    let mut state = 0x9e37_79b9_7f4a_7c15 ^ (seed + 1) ^ (from as u64) << 32;
    let mut store = open(root);
    for step in from..from + 60 {
        let all = store.all_scripts().unwrap();
        let picked = (!all.is_empty()).then(|| all[random(&mut state, all.len())].clone());
        let letter = char::from(b'a' + random(&mut state, 26) as u8);
        let good = format!("//@version=6\nindicator(\"S\")\nplot(close) // {letter}\n");
        match (random(&mut state, 14), picked) {
            (0, _) => drop(store.create("Template", ScriptType::Strategy, None, true)),
            (1, _) => drop(store.create("Café ø", ScriptType::Indicator, Some(&good), true)),
            (2, _) => drop(store.adopt(&new_id(), "Adopted", &good, true).unwrap()),
            (3, _) => {
                let outside = root.join(format!("Outside {step}.pine"));
                fs::write(&outside, "//@version=6\nlibrary(\"L\")\n").unwrap();
                store.import_file(&outside).unwrap();
            }
            (4, _) => {
                let path = root.join(format!("Scripts/Latin {step}.pine"));
                fs::write(path, b"// caf\xe9\nindicator(\"x\"").unwrap();
            }
            (5 | 6, Some(script)) => drop(store.save(&script.id, &good).unwrap()),
            (7, Some(script)) => drop(store.save(&script.id, "plot(\n").unwrap()),
            (8, Some(script)) => store.set_favorite(&script.id, true).unwrap(),
            (9, Some(script)) => drop(store.rename(&script.id, &format!("R {step}")).unwrap()),
            (10, Some(script)) => store
                .save_draft(
                    // As it is stored, whatever this build's drafts hold.
                    &serde_json::from_value(serde_json::json!({
                        "scriptId": script.id,
                        "source": good,
                        "modifiedAtMs": step,
                        "basedOnRevisionId": script.latest_revision_id,
                        "basedOnText": hash_source(&script.source),
                    }))
                    .unwrap(),
                )
                .unwrap(),
            (11, Some(script)) if all.len() > 6 => store.delete(&script.id).unwrap(),
            // Gone, and seen to be gone.
            (12, Some(script)) if all.len() > 6 => {
                fs::remove_file(root.join(format!("Scripts/{}.pine", script.name))).unwrap();
                store.all_scripts().unwrap();
            }
            (_, Some(script)) => {
                fs::write(root.join(format!("Scripts/{}.pine", script.name)), good).unwrap();
            }
            _ => {}
        }
    }
    let told = told(&mut open(root));
    fs::write(root.join("told.txt"), told).unwrap();
}

#[test]
#[ignore = "needs two builds"]
fn two_builds_read_one_library_the_same() {
    let folder = PathBuf::from(std::env::var_os("LIBRARIES").expect("LIBRARIES names a folder"));
    let step = std::env::var("LIBRARIES_STEP").unwrap();
    let mut scripts = 0;
    for seed in 0..LIBRARIES {
        let root = folder.join(seed.to_string());
        if step == "make" {
            work(&root, seed, 0);
            continue;
        }
        let expected = fs::read_to_string(root.join("told.txt")).unwrap();
        let before = files(&root);
        let mut store = open(&root);
        for scan in 0..3 {
            assert_eq!(told(&mut store), expected, "library {seed}, scan {scan}");
        }
        assert_eq!(
            files(&root),
            before,
            "library {seed}: the files are as they were"
        );
        scripts += before.len();
        if step == "use" {
            let from: i64 = std::env::var("LIBRARIES_FROM").unwrap().parse().unwrap();
            work(&root, seed, from);
        }
    }
    println!("{step}: {LIBRARIES} libraries, {scripts} scripts read the same");
}
