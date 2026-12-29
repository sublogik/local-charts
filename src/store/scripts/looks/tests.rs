//! What a scan may skip and what it must still find, over real folders. Time is let pass by making
//! the readings older, so nothing here waits.

use super::super::*;
use super::*;
use std::fs::File;

struct Library {
    root: PathBuf,
    store: ScriptStore,
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn text(name: &str, letter: char) -> String {
    format!("//@version=6\nindicator(\"{name}\")\nplot(close) // {letter}\n")
}

impl Library {
    fn new(tag: &str, count: usize) -> Self {
        let root = std::env::temp_dir().join(format!("looks-{tag}-{}", new_id()));
        let mut store = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
        for index in 0..count {
            let name = format!("S{index}");
            store
                .create(&name, ScriptType::Indicator, Some(&text(&name, 'a')), true)
                .unwrap();
        }
        Self { root, store }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.join(format!("Scripts/{name}.pine"))
    }

    fn pass(&mut self, time: Duration) {
        for look in self.store.looks.values_mut() {
            look.age(time);
        }
    }

    /// Scans until every script has been read after its times were settled.
    fn settle(&mut self) {
        self.store.all_scripts().unwrap();
        self.store.all_scripts().unwrap();
        self.pass(SETTLED);
        self.store.all_scripts().unwrap();
    }

    fn source(&mut self, name: &str) -> Option<String> {
        self.store
            .all_scripts()
            .unwrap()
            .into_iter()
            .find(|script| script.name == name)
            .map(|script| script.source)
    }

    /// The scripts whose text a scan now answers with `letter`.
    fn showing(&mut self, letter: char) -> usize {
        let ending = format!("// {letter}\n");
        self.store
            .all_scripts()
            .unwrap()
            .iter()
            .filter(|script| script.source.ends_with(&ending))
            .count()
    }

    /// Writes text of the same length and puts the file's times back.
    fn edit_unseen(&self, name: &str, letter: char) {
        let path = self.file(name);
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        fs::write(&path, text(name, letter)).unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(modified).unwrap();
    }
}

#[test]
fn a_scan_reads_a_few_of_the_files_that_look_as_they_did() {
    let mut library = Library::new("few", 60);
    library.settle();
    // Edits only a reading finds, so what shows is what was read.
    for index in 0..60 {
        library.edit_unseen(&format!("S{index}"), 'b');
    }
    for scan in 1..=SCANS_PER_ROUND {
        assert_eq!(library.showing('b'), scan * 60 / SCANS_PER_ROUND);
    }
}

#[test]
fn an_edit_with_its_old_time_and_length_is_found_within_the_minute() {
    let mut library = Library::new("minute", 60);
    library.settle();
    library.edit_unseen("S7", 'b');
    library.edit_unseen("S42", 'b');
    // However seldom the folder is scanned.
    library.pass(TRUSTED_FOR);
    assert_eq!(library.showing('b'), 2);
}

#[test]
fn a_script_asked_for_by_its_id_is_read() {
    let mut library = Library::new("by-id", 60);
    library.settle();
    let id = library
        .store
        .all_scripts()
        .unwrap()
        .into_iter()
        .find(|script| script.name == "S42")
        .unwrap()
        .id;
    library.edit_unseen("S42", 'b');
    let script = library.store.script(&id).unwrap().unwrap();
    assert_eq!(script.source, text("S42", 'b'));
}

#[test]
fn a_second_edit_in_the_same_tick_of_the_clock_is_found_by_the_next_scan() {
    let mut library = Library::new("tick", 60);
    library.settle();
    // A new time, seen once.
    fs::write(library.file("S42"), text("S42", 'b')).unwrap();
    assert_eq!(library.source("S42"), Some(text("S42", 'b')));
    // The next write leaves that very time.
    library.edit_unseen("S42", 'c');
    assert_eq!(library.source("S42"), Some(text("S42", 'c')));
}

#[test]
fn an_edit_that_brings_an_older_time_is_found_by_the_next_scan() {
    let mut library = Library::new("older", 60);
    library.settle();
    let path = library.file("S42");
    fs::write(&path, text("S42", 'b')).unwrap();
    let file = File::options().write(true).open(&path).unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    file.set_modified(old).unwrap();
    drop(file);
    assert_eq!(library.source("S42"), Some(text("S42", 'b')));
}

#[test]
fn names_that_change_outside_are_found_by_the_next_scan() {
    let mut library = Library::new("names", 60);
    library.settle();
    fs::rename(library.file("S1"), library.file("Renamed")).unwrap();
    fs::rename(library.file("S2"), library.file("s2")).unwrap();
    fs::remove_file(library.file("S3")).unwrap();
    fs::remove_file(library.file("S4")).unwrap();
    fs::write(library.file("S4"), text("S4", 'b')).unwrap();
    // Two files trade names.
    fs::rename(library.file("S5"), library.file("swap")).unwrap();
    fs::rename(library.file("S6"), library.file("S5")).unwrap();
    fs::rename(library.file("swap"), library.file("S6")).unwrap();

    assert_eq!(library.source("Renamed"), Some(text("S1", 'a')));
    assert_eq!(library.source("S1"), None);
    assert_eq!(library.source("s2"), Some(text("S2", 'a')));
    assert_eq!(library.source("S2"), None);
    assert_eq!(library.source("S3"), None);
    assert_eq!(library.source("S4"), Some(text("S4", 'b')));
    assert_eq!(library.source("S5"), Some(text("S6", 'a')));
    assert_eq!(library.source("S6"), Some(text("S5", 'a')));
    assert_eq!(library.store.all_scripts().unwrap().len(), 59);
}

/// The indicator picker stars a script through a store of its own.
#[test]
fn a_star_set_through_another_store_is_found_by_the_next_scan() {
    let mut library = Library::new("star", 60);
    library.settle();
    let id = library.store.all_scripts().unwrap()[30].id.clone();
    ScriptStore::new(
        library.root.join("Scripts"),
        library.root.join("ScriptMetadata"),
    )
    .set_favorite(&id, true)
    .unwrap();
    let starred: Vec<_> = library
        .store
        .all_scripts()
        .unwrap()
        .into_iter()
        .filter(|script| script.is_favorite)
        .map(|script| script.id)
        .collect();
    assert_eq!(starred, [id]);
}

#[cfg(windows)]
#[test]
fn a_file_in_use_shows_its_edit_as_soon_as_it_can_be_read() {
    use std::os::windows::fs::OpenOptionsExt;
    let mut library = Library::new("in-use", 60);
    library.settle();
    let hold = |path: PathBuf| File::options().read(true).share_mode(0).open(path).unwrap();
    // Read last by the settling, so not due.
    let newest = library
        .store
        .looks
        .iter()
        .max_by_key(|(_, look)| look.read_at)
        .map(|(id, _)| library.store.file_names[id].clone())
        .unwrap();
    let held = hold(library.root.join("Scripts").join(&newest));
    assert_eq!(library.store.all_scripts().unwrap().len(), 60);
    drop(held);

    let path = library.root.join("Scripts").join(&newest);
    fs::write(&path, "plot(open)\n").unwrap();
    let edited = |library: &mut Library| {
        let all = library.store.all_scripts().unwrap();
        assert_eq!(all.len(), 60);
        all.iter().any(|script| script.source == "plot(open)\n")
    };
    let held = hold(path);
    assert!(!edited(&mut library), "as last read");
    drop(held);
    assert!(edited(&mut library));
}

/// Links list their own times, not those of the files they lead to.
#[cfg(unix)]
#[test]
fn a_linked_script_is_always_read() {
    let mut library = Library::new("linked", 60);
    let elsewhere = library.root.join("elsewhere.pine");
    fs::write(&elsewhere, text("Linked", 'a')).unwrap();
    std::os::unix::fs::symlink(&elsewhere, library.file("Linked")).unwrap();
    library.settle();
    fs::write(&elsewhere, text("Linked", 'b')).unwrap();
    assert_eq!(library.source("Linked"), Some(text("Linked", 'b')));
}

/// Random work on one library by this store, another store and other programs: after every step the
/// store that skips files answers as one that reads them all.
#[test]
fn a_scan_that_skips_files_answers_as_one_that_reads_them_all() {
    let mut library = Library::new("random", 12);
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut random = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below as u64) as usize
    };
    let mut skipped = 0;
    for step in 0..150 {
        let all = library.store.all_scripts().unwrap();
        let picked = (!all.is_empty()).then(|| all[random(all.len())].clone());
        let letter = char::from(b'a' + random(26) as u8);
        let mut other = ScriptStore::new(
            library.root.join("Scripts"),
            library.root.join("ScriptMetadata"),
        );
        let own = random(2) == 0;
        let store = if own { &mut library.store } else { &mut other };
        match (random(12), &picked) {
            (0..3, Some(script)) => {
                let path = library.root.join(format!("Scripts/{}.pine", script.name));
                fs::write(path, text(&script.name, letter)).unwrap();
            }
            (3, Some(script)) => drop(store.save(&script.id, &text("Saved", letter)).unwrap()),
            (4, Some(script)) => store.set_favorite(&script.id, !script.is_favorite).unwrap(),
            (5, Some(script)) => drop(store.rename(&script.id, &format!("R{step}")).unwrap()),
            (6, Some(script)) => {
                let folder = library.root.join("Scripts");
                let from = folder.join(format!("{}.pine", script.name));
                fs::rename(from, folder.join(format!("Moved {step}.pine"))).unwrap();
            }
            (7, Some(script)) if all.len() > 6 => {
                fs::remove_file(library.root.join(format!("Scripts/{}.pine", script.name)))
                    .unwrap();
            }
            (8, Some(script)) => {
                let folder = library.root.join("ScriptMetadata").join(&script.id);
                // As a store writes: beside it, then over it.
                fs::write(folder.join("new"), "{ half").unwrap();
                fs::rename(folder.join("new"), folder.join("script.json")).unwrap();
            }
            (9, _) => {
                let name = format!("New {step}");
                store
                    .create(&name, ScriptType::Indicator, None, true)
                    .unwrap();
            }
            (10, _) => {
                let path = library.root.join(format!("Scripts/Outside {step}.pine"));
                fs::write(path, text("Outside", letter)).unwrap();
            }
            _ => {
                // Past the clock tick of the last write, as the time that passes would be.
                std::thread::sleep(Duration::from_millis(20));
                library.pass(SETTLED);
            }
        }
        let before = library.store.looks.clone();
        let quick = library.store.all_scripts().unwrap();
        skipped += library
            .store
            .looks
            .iter()
            .filter(|(id, look)| before.get(*id).is_some_and(|b| b.read_at == look.read_at))
            .count();
        let full = ScriptStore::new(
            library.root.join("Scripts"),
            library.root.join("ScriptMetadata"),
        )
        .all_scripts()
        .unwrap();
        assert_eq!(quick, full, "step {step}");
    }
    assert!(skipped > 300, "only {skipped} readings were skipped");
}
