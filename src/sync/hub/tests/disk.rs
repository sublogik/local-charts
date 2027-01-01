use super::*;
use crate::store::Store;
use std::fs;
use std::path::PathBuf;

pub(super) struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("hub-{}", hex(&random().unwrap())));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    pub fn path(&self) -> PathBuf {
        self.0.join("profile.sqlite")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn creating_and_reopening_the_hub_keeps_the_existing_store_and_queue_readable() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let before = {
        let store = Store::open(&path).unwrap();
        let mut state = store.ensure_sync_state("fixture", "fixture").unwrap();
        state.enabled = true;
        state.engine_state = Some(vec![3, 2, 1]);
        store.save_sync_state(&state).unwrap();
        store
            .replace_documents(
                "watchlist",
                &[crate::store::sync::RawDoc(
                    json!({"id":1,"name":"existing","entries":[]}),
                )],
            )
            .unwrap();
        store
            .raw_connection()
            .pragma_update(None, "user_version", 17)
            .unwrap();
        assert!(!store.outbox().unwrap().is_empty());
        (
            store.sync_state().unwrap(),
            store.outbox().unwrap(),
            store.raw_rows("watchlist").unwrap(),
        )
    };
    for _ in 0..2 {
        let hub = Hub::open(&path).unwrap();
        let pc = computer(&hub, "PC");
        let rows = fetch(&pc, None).rows;
        if rows.is_empty() {
            save(&pc, vec![list(2, "direct", None)]);
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.sync_state().unwrap(), before.0);
        assert_eq!(store.outbox().unwrap(), before.1);
        assert_eq!(store.raw_rows("watchlist").unwrap(), before.2);
        assert_eq!(
            store
                .raw_connection()
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            17
        );
    }
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE hub_state SET version=2", []).unwrap();
    assert!(matches!(Hub::open(&path), Err(Fault::Newer)));
    assert_eq!(
        db.query_row("SELECT count(*) FROM hub_record", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
}

#[test]
fn an_older_copy_cannot_hide_a_deletion_or_a_removed_pairing() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let backup = path.with_extension("backup");
    let tag = {
        let hub = Hub::open(&path).unwrap();
        let _peer = computer(&hub, "other");
        save(&computer(&hub, "PC"), vec![list(1, "one", None)])
    };
    fs::copy(&path, &backup).unwrap();
    {
        let hub = Hub::open(&path).unwrap();
        hub.remove("other").unwrap();
        save(&computer(&hub, "PC"), vec![delete(1, tag)]);
    }
    fs::copy(&backup, &path).unwrap();
    assert!(matches!(Hub::open(&path), Err(Fault::Restored)));
    assert!(matches!(Hub::open(&path), Err(Fault::Restored)));
}

#[test]
fn a_storage_error_after_writing_a_row_rolls_back_everything_including_the_receipt() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let batch = request(&pc, vec![list(1, "one", None), list(2, "two", None)]);
    lock(&hub.db)
        .main
        .execute_batch(
            "CREATE TEMP TRIGGER fail_after_write BEFORE UPDATE OF answer ON hub_peer
         BEGIN SELECT RAISE(ABORT,'write failed'); END;",
        )
        .unwrap();
    assert_eq!(pc.push(&batch), Err(Fault::Storage));
    let empty = fetch(&pc, None);
    assert_eq!((empty.rows.len(), empty.cursor.seq, empty.used), (0, 0, 0));
    lock(&hub.db)
        .main
        .execute_batch("DROP TRIGGER fail_after_write")
        .unwrap();
    assert_eq!(committed(&pc.push(&batch).unwrap()).seq, 1);
}

/// Fail each durable receipt write separately. Before commit no work
/// landed. After commit the exact answer must be recoverable.
#[test]
fn an_unwritable_receipt_never_confirms_a_push_or_makes_a_retry_apply_twice() {
    for (condition, landed) in [("IS NOT", false), ("IS", true)] {
        let dir = Scratch::new();
        let path = dir.path();
        let hub = Hub::open(&path).unwrap();
        let pc = computer(&hub, "PC");
        let batch = request(&pc, vec![list(1, "one", None)]);
        lock(&hub.db)
            .receipt
            .as_ref()
            .unwrap()
            .execute_batch(&format!(
                "CREATE TEMP TRIGGER fail_receipt BEFORE UPDATE ON receipt
               WHEN NEW.prior {condition} NEW.current
               BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
            ))
            .unwrap();
        assert_eq!(pc.push(&batch), Err(Fault::Storage));
        assert_eq!(hub.records().len(), usize::from(landed));
        drop((pc, hub));
        let hub = Hub::open(&path).unwrap();
        let pc = computer(&hub, "PC");
        let answer = pc.push(&batch).unwrap();
        assert_eq!(committed(&answer).seq, 1);
        assert_eq!(pc.push(&batch).unwrap(), answer);
        assert_eq!(fetch(&pc, None).cursor.seq, 1);
    }
}

/// The subprocess exits without unwinding. SQLite has to recover its own files.
#[test]
fn pc_restart_mid_push() {
    const CHILD: &str = "LC_HUB_CRASH_FIXTURE";
    if let Some(file) = std::env::var_os(CHILD) {
        let path = PathBuf::from(file);
        let (point, push): (u8, Push) =
            serde_json::from_slice(&fs::read(path.with_extension("request")).unwrap()).unwrap();
        let hub = Hub::open(&path).unwrap();
        let pc = computer(&hub, "PC");
        match point {
            0 => lock(&hub.db)
                .main
                .update_hook(Some(|_, _: &str, table: &str, _| {
                    if table == "hub_record" {
                        std::process::exit(31);
                    }
                }))
                .unwrap(),
            1 => lock(&hub.db)
                .main
                .commit_hook(Some(|| -> bool { std::process::exit(31) }))
                .unwrap(),
            // Leave the main transaction committed but kill the PC before
            // the old side of the external receipt has been retired.
            3 => {
                let mut updates = 0;
                lock(&hub.db)
                    .receipt
                    .as_mut()
                    .unwrap()
                    .update_hook(Some(move |_, _: &str, table: &str, _| {
                        if table == "receipt" {
                            updates += 1;
                            if updates == 2 {
                                std::process::exit(33);
                            }
                        }
                    }))
                    .unwrap();
            }
            _ => {}
        }
        pc.push(&push).unwrap();
        std::process::exit(32);
    }
    // The profile uses WAL. A hub on its own may use a rollback journal.
    for (mode, point) in ["WAL", "DELETE"]
        .into_iter()
        .flat_map(|m| (0..4).map(move |p| (m, p)))
    {
        let scratch = Scratch::new();
        let path = scratch.path();
        Connection::open(&path)
            .unwrap()
            .pragma_update(None, "journal_mode", mode)
            .unwrap();
        let hub = Hub::open(&path).unwrap();
        let pc = computer(&hub, "PC");
        let push = request(&pc, vec![list(1, "one", None), list(2, "two", None)]);
        let backup = path.with_extension("backup");
        lock(&hub.db)
            .main
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        fs::copy(&path, &backup).unwrap();
        fs::write(
            path.with_extension("request"),
            serde_json::to_vec(&(point, &push)).unwrap(),
        )
        .unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sync::hub::tests::disk::pc_restart_mid_push"])
            .env(CHILD, &path)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.code(), Some([31, 31, 32, 33][point as usize]));
        if point == 3 {
            // A connection which survived may be first to repeat the answer.
            assert_eq!(committed(&pc.push(&push).unwrap()).seq, 1);
        }
        drop((pc, hub));
        if point == 3 {
            fs::copy(&backup, &path).unwrap();
            assert!(matches!(Hub::open(&path), Err(Fault::Restored)));
            continue;
        }
        {
            let hub = Hub::open(&path).unwrap();
            let pc = computer(&hub, "PC");
            assert_eq!(hub.records().len(), if point < 2 { 0 } else { 2 });
            let reply = pc.push(&push).unwrap();
            assert_eq!(committed(&reply).seq, 1);
            assert_eq!(pc.push(&push), Ok(reply));
            assert_eq!(hub.records().len(), 2);
        }
        fs::copy(&backup, &path).unwrap();
        assert!(matches!(Hub::open(&path), Err(Fault::Restored)));
    }
}

#[test]
fn two_connections_cannot_commit_over_the_same_tag() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let a = computer(&Hub::open(&path).unwrap(), "A");
    let b = computer(&Hub::open(&path).unwrap(), "B");
    let first = save(&a, vec![list(1, "one", None)]);
    let save_a = request(&a, vec![list(1, "left", Some(first))]);
    let save_b = request(&b, vec![list(1, "right", Some(first))]);
    let ready = std::sync::Barrier::new(2);
    let results = std::thread::scope(|scope| {
        let left = scope.spawn(|| {
            ready.wait();
            a.push(&save_a).unwrap()
        });
        ready.wait();
        let right = b.push(&save_b).unwrap();
        [left.join().unwrap(), right]
    });
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r.outcome, Outcome::Conflict(_)))
            .count(),
        1
    );
    assert_eq!(fetch(&a, None).cursor.seq, 2);
    assert_eq!(fetch(&b, None).cursor.seq, 2);
}

#[test]
fn an_open_handle_cannot_write_after_an_upgrade_or_adopt_an_incomplete_database() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let hub = Hub::open(&path).unwrap();
    let pc = computer(&hub, "PC");
    let push = request(&pc, vec![list(1, "one", None)]);
    let db = Connection::open(&path).unwrap();
    db.execute("UPDATE hub_state SET version=2", []).unwrap();
    assert_eq!(pc.push(&push), Err(Fault::Newer));
    assert!(hub.records().is_empty());
    drop((pc, hub));
    db.execute("DROP TABLE hub_state", []).unwrap();
    assert!(matches!(Hub::open(&path), Err(Fault::Storage)));
    assert!(!db.table_exists(None, "hub_state").unwrap());
}

#[test]
fn a_fresh_workspace_returns_pages_after_the_last_peer_confirms_a_bulk_removal() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let hub = Hub::open(&path).unwrap();
    let pc = computer(&hub, "PC");
    let other = computer(&hub, "peer");
    let first = save(
        &pc,
        (1..=1200)
            .map(|i| list(i, &"A".repeat(144), None))
            .collect(),
    );
    let baseline = fetch(&other, None);
    assert_eq!(baseline.rows.len(), 1200);
    let full = fs::metadata(&path).unwrap().len();
    save(
        &pc,
        (1..=1200)
            .map(|i| delete(i, first.offset(i as usize - 1)))
            .collect(),
    );
    fetch(&pc, None);
    let pending = other.fetch(Some(baseline.cursor)).unwrap();
    assert_eq!(pending.rows.len(), 1200);
    assert!(pending.rows.iter().all(|row| row.value.is_none()));
    other.acknowledge(pending.cursor).unwrap();
    assert!(fetch(&pc, None).rows.is_empty());
    let after = fs::metadata(&path).unwrap().len();
    assert!(
        after < full / 2,
        "kept {after} of {full} bytes after collection"
    );
    drop((pc, other, hub));
    let hub = Hub::open(&path).unwrap();
    assert!(fetch(&computer(&hub, "peer"), None).rows.is_empty());
}

#[test]
fn a_quiet_poll_neither_rewrites_the_profile_nor_advances_the_receipt() {
    let scratch = Scratch::new();
    let hub = Hub::open(&scratch.path()).unwrap();
    let pc = computer(&hub, "PC");
    let cursor = fetch(&pc, None).cursor;
    let writes = || {
        let db = lock(&hub.db);
        (
            db.main.total_changes(),
            db.receipt.as_ref().unwrap().total_changes(),
        )
    };
    let before = writes();
    for _ in 0..20 {
        let idle = fetch(&pc, Some(cursor));
        assert!(!idle.full && !idle.review && idle.rows.is_empty());
        assert_eq!(idle.cursor, cursor);
    }
    assert_eq!(writes(), before);
}

#[test]
fn repeated_edits_do_not_leave_a_large_receipt_journal_open() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let hub = Hub::open(&path).unwrap();
    let pc = computer(&hub, "PC");
    let mut turn = fetch(&pc, None).turn;
    let mut expected = None;
    for index in 0..160 {
        let edit = list(1, &format!("title {index}"), expected);
        let push = Push::new(turn, vec![edit]).unwrap();
        let answer = pc.push(&push).unwrap();
        turn = answer.turn;
        expected = Some(committed(&answer));
    }
    let receipt = path.with_extension("sqlite.hub-receipt-wal");
    let bytes = fs::metadata(receipt).unwrap().len();
    let page: u32 = lock(&hub.db)
        .receipt
        .as_ref()
        .unwrap()
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .unwrap();
    assert!(
        bytes <= 64 * u64::from(page),
        "receipt alone held {bytes} bytes"
    );
    drop((pc, hub));
    let reopened = Hub::open(&path).unwrap();
    let listing = fetch(&computer(&reopened, "PC"), None);
    assert_eq!(listing.rows.len(), 1);
    assert_eq!(Some(listing.rows[0].tag), expected);
}

#[test]
fn a_profile_from_before_unanswered_remains_readable_and_writable_by_that_schema() {
    let scratch = Scratch::new();
    let path = scratch.path();
    {
        let store = Store::open(&path).unwrap();
        let mut state = store.ensure_sync_state("legacy", "fixture").unwrap();
        state.enabled = true;
        store.save_sync_state(&state).unwrap();
        store
            .replace_documents(
                "watchlist",
                &[crate::store::sync::RawDoc(
                    json!({"id":7,"name":"existing","entries":[]}),
                )],
            )
            .unwrap();
    }
    // This is the sync schema before the work/sync-base change. Hold the
    // older connection open throughout the addition of the hub.
    let old = Connection::open(&path).unwrap();
    old.execute_batch("ALTER TABLE sync_entity DROP COLUMN unanswered;")
        .unwrap();
    let tables = || {
        old.prepare(
            "SELECT name,sql FROM sqlite_schema
                     WHERE name NOT LIKE 'hub_%' AND sql IS NOT NULL ORDER BY name",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
    };
    let before = tables();
    let read = || {
        old.query_row(
            "SELECT op,seq FROM sync_outbox
                                 WHERE entity_type='watchlist' AND sync_id='7'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .unwrap()
    };
    let queued = read();
    let hub = Hub::open(&path).unwrap();
    let pc = computer(&hub, "PC");
    save(&pc, vec![list(9, "direct", None)]);
    assert_eq!(tables(), before);
    assert_eq!(read(), queued);
    assert_eq!(
        old.execute("UPDATE sync_outbox SET attempts=2 WHERE seq=?1", [queued.1])
            .unwrap(),
        1
    );
    assert_eq!(fetch(&pc, None).rows.len(), 1);
    drop(old);
    let current = Store::open(&path).unwrap();
    assert_eq!(
        current
            .outbox()
            .unwrap()
            .iter()
            .find(|r| r.seq == queued.1)
            .unwrap()
            .attempts,
        2
    );
    assert!(
        current
            .raw_connection()
            .column_exists(None, "sync_entity", "unanswered")
            .unwrap()
    );
    assert_eq!(current.raw_rows("watchlist").unwrap().len(), 1);
    assert_eq!(fetch(&pc, None).rows.len(), 1);
}

#[test]
fn a_missing_receipt_or_a_backup_from_before_setup_does_not_start_an_empty_workspace() {
    let scratch = Scratch::new();
    let path = scratch.path();
    let backup = path.with_extension("old");
    drop(Store::open(&path).unwrap());
    fs::copy(&path, &backup).unwrap();
    {
        let hub = Hub::open(&path).unwrap();
        save(&computer(&hub, "PC"), vec![list(1, "one", None)]);
    }
    let copy = path.with_extension("copy");
    fs::copy(&path, &copy).unwrap();
    assert!(matches!(Hub::open(&copy), Err(Fault::Restored)));
    fs::copy(&backup, &path).unwrap();
    assert!(matches!(Hub::open(&path), Err(Fault::Restored)));
    assert!(
        !Connection::open(&path)
            .unwrap()
            .table_exists(None, "hub_state")
            .unwrap()
    );
}

pub(super) fn joined(profile: &Scratch, name: &str, owner: &str) -> Store {
    let store = Store::open(&profile.path()).unwrap();
    let mut state = store.ensure_sync_state(name, "fixture").unwrap();
    if let Some(bound) = state.account_hash.as_deref() {
        assert_eq!(bound, owner);
        assert_eq!(state.dataset_id.as_deref(), Some(owner));
    } else {
        state.enabled = true;
        state.environment = Some(crate::sync::hub::ENVIRONMENT.into());
        state.initial_sync_done = true;
        state.account_hash = Some(owner.to_owned());
        state.dataset_id = Some(owner.to_owned());
        store.save_sync_state(&state).unwrap();
    }
    store
}

#[test]
fn pc_and_laptop_reopen_their_own_profiles_after_the_pc_loses_its_answer() {
    use crate::sync::tests::{on_store, settle};
    use crate::sync::transport::mock::{Fault as Trouble, MockCloud};
    let pc_dir = Scratch::new();
    let laptop_dir = Scratch::new();
    let boot = |cloud: &MockCloud, profile: &Scratch, name: &str| {
        let owner = cloud.dataset();
        let store = joined(profile, name, owner);
        let mut device = on_store(cloud, name, owner, store);
        device.apply = true;
        device.start();
        device
    };
    let (owner, committed) = {
        let cloud = MockCloud::direct(Hub::open(&pc_dir.path()).unwrap());
        let mut pc = boot(&cloud, &pc_dir, "PC");
        let mut laptop = boot(&cloud, &laptop_dir, "laptop");
        pc.lists(&[(1, "one")]);
        settle(&mut pc, &mut laptop);
        assert_eq!(laptop.lists_len(), 1);
        pc.lists(&[(1, "updated"), (2, "second")]);
        cloud.inject(Trouble::ReplyLost);
        pc.core.request_sync();
        pc.run();
        assert_eq!(cloud.names(), ["watchlist.1", "watchlist.2"]);
        assert!(!pc.outbox().is_empty());
        (cloud.dataset().to_owned(), cloud.records())
    };
    let cloud = MockCloud::direct(Hub::open(&pc_dir.path()).unwrap());
    assert_eq!(cloud.dataset(), owner);
    let mut pc = boot(&cloud, &pc_dir, "PC");
    let mut laptop = boot(&cloud, &laptop_dir, "laptop");
    pc.advance(3_600_000);
    settle(&mut pc, &mut laptop);
    assert_eq!(cloud.records(), committed);
    for device in [&pc, &laptop] {
        assert!(device.outbox().is_empty());
        let rows = device.store.lock().unwrap().raw_rows("watchlist").unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|r| r["name"] == "updated"));
        assert!(rows.iter().any(|r| r["name"] == "second"));
    }
    // The other computer can change it after both applications restart.
    laptop.lists(&[(2, "second")]);
    settle(&mut laptop, &mut pc);
    assert_eq!(pc.lists_len(), 1);
    assert_eq!(cloud.names(), ["watchlist.2"]);
}
