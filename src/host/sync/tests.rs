//! The host end to end: real worker threads, the real core and apply layer, a mock cloud.

use super::*;
use crate::service::work_queue::JOB_DEADLINE;
use crate::store::Store;
use crate::sync::transport::TransportCommand;
use crate::sync::transport::mock::{MockCloud, MockTransport};
use serde_json::{Value, json};

/// A transport that delivers the mock's events as soon as a command produces them, the way the
/// native bridge's callback would.
struct AutoTransport {
    inner: MockTransport,
    sink: EventSink,
}

impl SyncTransport for AutoTransport {
    fn send(&mut self, command: TransportCommand) {
        self.inner.send(command);
        for event in self.inner.take_events() {
            (self.sink)(event);
        }
    }

    fn server_modified(&self, system_fields: &[u8]) -> Option<i64> {
        self.inner.server_modified(system_fields)
    }
}

struct MockFactory {
    cloud: MockCloud,
    device: String,
    environment: Result<String, String>,
}

impl TransportFactory for MockFactory {
    fn environment(&self) -> Result<String, String> {
        self.environment.clone()
    }
    fn create(&self, events: EventSink) -> Box<dyn SyncTransport + Send> {
        Box::new(AutoTransport {
            inner: MockTransport::new(&self.cloud, &self.device, "acct"),
            sink: events,
        })
    }
}

struct Rig {
    host: SyncHost,
    store: SharedStore,
    scripts_dir: PathBuf,
}

fn scratch(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "degenview-synchost-{tag}-{}-{}",
        std::process::id(),
        crate::store::sync::new_device_id()
    ))
}

fn rig(cloud: &MockCloud, device: &str) -> Rig {
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let root = scratch(device);
    let scripts = ScriptStore::new(root.join("Scripts"), root.join("ScriptMetadata"));
    let factory: Arc<dyn TransportFactory> = Arc::new(MockFactory {
        cloud: cloud.clone(),
        device: device.to_string(),
        environment: Ok("Development".into()),
    });
    let host = SyncHost::new(
        store.clone(),
        Some(factory),
        Some(scripts),
        root.join("Backups"),
        Arc::new(|| {}),
    );
    Rig {
        host,
        store,
        scripts_dir: root,
    }
}

impl Rig {
    /// Ticks the app side until `condition` holds, or fails after [`JOB_DEADLINE`].
    fn wait(&self, what: &str, condition: impl Fn(&SyncView) -> bool) {
        let deadline = Instant::now() + JOB_DEADLINE;
        loop {
            self.host.tick();
            let view = self.host.view();
            if condition(&view) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {what}; phase {:?}, prompt {:?}, error {:?}",
                view.phase,
                view.prompt,
                view.last_error
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn rows(&self, table: &str) -> Vec<Value> {
        self.store.lock().unwrap().raw_rows(table).unwrap()
    }

    fn put_watchlist(&self, id: u64, name: &str) {
        let list = json!({"id": id, "name": name, "entries": [], "display": {}, "is_favorites": false,
            "created_at_ms": 1, "updated_at_ms": 2});
        assert!(crate::store::sync::row_decodes(
            "watchlist",
            &list.to_string()
        ));
        self.store
            .lock()
            .unwrap()
            .replace_documents("watchlist", &[crate::store::sync::RawDoc(list)])
            .unwrap();
    }

    /// Enables sync, agrees to the account, and finishes the first-time merge.
    fn set_up(&self, mode: JoinMode) {
        self.host.act(SyncAction::Enable);
        self.wait("the account prompt", |v| {
            v.prompt == Some(SyncPrompt::ConfirmAccount)
        });
        self.host.act(SyncAction::ConfirmAccount);
        self.wait("the join prompt", |v| {
            matches!(v.prompt, Some(SyncPrompt::Join(_)))
        });
        self.host.act(SyncAction::ChooseJoin(mode));
        self.wait("up to date", |v| {
            v.phase == Phase::UpToDate && v.pending == 0
        });
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.host.shutdown();
        let _ = std::fs::remove_dir_all(&self.scripts_dir);
    }
}

#[test]
fn a_build_without_icloud_says_so_and_does_nothing() {
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let host = SyncHost::new(store.clone(), None, None, scratch("none"), Arc::new(|| {}));
    assert!(host.view().unavailable.is_some());
    host.act(SyncAction::Enable);
    host.tick();
    assert!(!store.lock().unwrap().sync_enabled());
    assert_eq!(host.view().phase, Phase::Off);
}

#[test]
fn an_unsigned_build_reports_why_icloud_cannot_work() {
    let cloud = MockCloud::new();
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let factory: Arc<dyn TransportFactory> = Arc::new(MockFactory {
        cloud,
        device: "A".into(),
        environment: Err("This copy of Local Charts is not signed for iCloud.".into()),
    });
    let host = SyncHost::new(
        store.clone(),
        Some(factory),
        None,
        scratch("unsigned"),
        Arc::new(|| {}),
    );
    assert_eq!(
        host.view().unavailable.as_deref(),
        Some("This copy of Local Charts is not signed for iCloud.")
    );
    host.act(SyncAction::Enable);
    host.tick();
    assert!(
        !store.lock().unwrap().sync_enabled(),
        "never enabled without the entitlement"
    );
}

#[test]
fn turning_sync_on_asks_before_using_the_account_and_before_merging() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.put_watchlist(10, "Mine");
    a.host.act(SyncAction::Enable);
    a.wait("the account prompt", |v| {
        v.prompt == Some(SyncPrompt::ConfirmAccount)
    });
    assert!(
        cloud.names().is_empty(),
        "nothing is read or sent before the user agrees"
    );
    a.host.act(SyncAction::ConfirmAccount);
    a.wait("the join prompt", |v| {
        matches!(v.prompt, Some(SyncPrompt::Join(_)))
    });
    assert!(
        cloud.names().is_empty(),
        "nothing is sent before the merge is chosen"
    );
    let Some(SyncPrompt::Join(summary)) = a.host.view().prompt else {
        unreachable!()
    };
    assert!(summary.cloud_is_empty());
    assert_eq!(summary.local.watchlists, 1);
    a.host.act(SyncAction::ChooseJoin(JoinMode::Merge));
    a.wait("up to date", |v| {
        v.phase == Phase::UpToDate && v.pending == 0
    });
    assert_eq!(cloud.names(), ["watchlist.10"]);
    assert_eq!(a.host.view().environment.as_deref(), Some("Development"));
}

#[test]
fn a_due_script_scan_defers_while_the_library_is_locked_and_keeps_its_last_snapshot() {
    use crate::model::pine::script::ScriptType;

    let a = rig(&MockCloud::new(), "locked-scripts");
    let metadata = a.scripts_dir.join("ScriptMetadata");
    let mut library = ScriptStore::new(a.scripts_dir.join("Scripts"), metadata.clone());
    let first = library
        .create("First", ScriptType::Indicator, Some("plot(close)"), false)
        .unwrap();
    a.set_up(JoinMode::Merge);
    let cache = || lock(&a.host.script_cache).clone();
    let before = cache();
    assert!(before.contains_key(&first.id));
    let second = library
        .create("Second", ScriptType::Indicator, Some("plot(high)"), false)
        .unwrap();
    let file = std::fs::File::options()
        .read(true)
        .write(true)
        .open(metadata.join("library.lock"))
        .unwrap();
    file.lock().unwrap();
    lock(&a.host.shared).last_script_scan = None;
    let (done, signals) = mpsc::channel();
    let returned = std::thread::scope(|scope| {
        let holder = scope.spawn(move || {
            let early = signals.recv_timeout(Duration::from_secs(2)).is_ok();
            drop(file);
            early
        });
        a.host.tick();
        let _ = done.send(());
        holder.join().unwrap()
    });
    assert!(returned, "the app tick waited for the script library");
    assert_eq!(cache(), before);
    a.wait("the deferred script scan", |_| {
        cache().contains_key(&second.id)
    });
    assert!(cache().contains_key(&first.id));
}

#[test]
fn a_due_script_scan_defers_while_sqlite_is_busy_and_retries_the_current_files() {
    use crate::model::pine::script::ScriptType;

    let path = crate::store::other_writer::database("sync-script-writer");
    let a = rig(&MockCloud::new(), "script-writer");
    *lock(&a.store) = Store::open(&path).unwrap();
    a.set_up(JoinMode::Merge);
    let before = lock(&a.host.script_cache).clone();
    let mut library = ScriptStore::new(
        a.scripts_dir.join("Scripts"),
        a.scripts_dir.join("ScriptMetadata"),
    );
    let script = library
        .create("New", ScriptType::Indicator, Some("plot(high)"), false)
        .unwrap();
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    lock(&a.host.shared).last_script_scan = None;
    let (done, signals) = mpsc::channel();
    let returned = std::thread::scope(|scope| {
        let holder = scope.spawn(move || {
            let early = signals.recv_timeout(Duration::from_secs(2)).is_ok();
            writer.execute_batch("ROLLBACK").unwrap();
            early
        });
        a.host.tick();
        let _ = done.send(());
        holder.join().unwrap()
    });
    assert!(returned, "the scan waited for a database writer");
    assert_eq!(*lock(&a.host.script_cache), before);

    // Read the files again on retry, since the user kept editing meanwhile.
    library.delete(&script.id).unwrap();
    let last = library
        .create("Last", ScriptType::Indicator, Some("plot(low)"), false)
        .unwrap();
    a.wait("the deferred script scan", |_| {
        lock(&a.host.script_cache).contains_key(&last.id)
    });
    assert!(!lock(&a.host.script_cache).contains_key(&script.id));
}

#[test]
fn a_second_mac_receives_the_first_macs_data_through_the_app_thread() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.put_watchlist(10, "From A");
    a.set_up(JoinMode::Merge);

    let b = rig(&cloud, "Mac B");
    b.put_watchlist(20, "From B");
    b.host.act(SyncAction::Enable);
    b.wait("the account prompt", |v| {
        v.prompt == Some(SyncPrompt::ConfirmAccount)
    });
    b.host.act(SyncAction::ConfirmAccount);
    b.wait("the join prompt", |v| {
        matches!(v.prompt, Some(SyncPrompt::Join(_)))
    });
    let Some(SyncPrompt::Join(summary)) = b.host.view().prompt else {
        unreachable!()
    };
    assert_eq!(summary.cloud.watchlists, 1);
    b.host.act(SyncAction::ChooseJoin(JoinMode::Merge));
    b.wait("B up to date", |v| {
        v.phase == Phase::UpToDate && v.pending == 0
    });

    // A hears about B's list.
    a.host.act(SyncAction::SyncNow);
    a.wait("A has both lists", |_| a.rows("watchlist").len() == 2);
    assert_eq!(b.rows("watchlist").len(), 2);
}

#[test]
fn applying_reports_what_changed_so_the_app_can_reload_what_it_holds() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.set_up(JoinMode::Merge);
    let b = rig(&cloud, "Mac B");
    b.set_up(JoinMode::Merge);
    a.put_watchlist(30, "Later");
    a.host.act(SyncAction::SyncNow);
    let deadline = Instant::now() + JOB_DEADLINE;
    let mut tables = std::collections::BTreeSet::new();
    b.host.act(SyncAction::SyncNow);
    while tables.is_empty() && Instant::now() < deadline {
        a.host.tick();
        for report in b.host.tick() {
            tables.extend(report.tables);
        }
        b.host.act(SyncAction::SyncNow);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(tables.contains("watchlist"), "{tables:?}");
}

#[test]
fn a_covered_window_still_receives_changes_and_reports_them_on_its_first_frame_back() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.set_up(JoinMode::Merge);
    let b = rig(&cloud, "Mac B");
    b.set_up(JoinMode::Merge);

    // B's window is covered: its app thread stops ticking. A keeps working.
    a.put_watchlist(40, "Made while B was covered");
    a.host.act(SyncAction::SyncNow);
    let deadline = Instant::now() + JOB_DEADLINE;
    while b.rows("watchlist").is_empty() && Instant::now() < deadline {
        a.host.tick();
        b.host.act(SyncAction::SyncNow);
        // Only A's thread ticks; B's pending action is run by B's next tick, so poll the worker
        // through the host's own poll instead.
        b.host.tell(WorkerMsg::SyncNow);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        b.rows("watchlist").len(),
        1,
        "the database received it with no frame on B's app thread"
    );

    // The first frame back hands over what changed so the app reloads what it holds.
    let tables: std::collections::BTreeSet<String> = b
        .host
        .tick()
        .into_iter()
        .flat_map(|report| report.tables)
        .collect();
    assert!(tables.contains("watchlist"), "{tables:?}");
}

#[test]
fn turning_sync_off_keeps_local_data_and_stops_the_worker() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.put_watchlist(10, "Mine");
    a.set_up(JoinMode::Merge);
    a.host.act(SyncAction::Disable);
    a.wait("off", |v| !v.enabled && v.phase == Phase::Off);
    assert_eq!(a.rows("watchlist").len(), 1);
    assert_eq!(
        cloud.names(),
        ["watchlist.10"],
        "nothing was deleted from iCloud"
    );
    a.put_watchlist(11, "While off");
    for _ in 0..20 {
        a.host.tick();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        cloud.names(),
        ["watchlist.10"],
        "edits made while off are not sent"
    );
}

#[test]
fn a_category_switch_is_remembered_and_shown() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.set_up(JoinMode::Merge);
    a.host
        .act(SyncAction::SetCategory(Category::Scripts, false));
    a.wait("the switch", |v| {
        v.categories.contains(&(Category::Scripts, false))
    });
    assert!(
        a.host
            .view()
            .categories
            .contains(&(Category::Watchlists, true))
    );
}

#[test]
fn large_deletes_wait_for_confirmation_and_can_be_kept_in_icloud() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    let lists: Vec<_> = (1..=6u64)
        .map(|id| {
            crate::store::sync::RawDoc(json!({"id": id, "name": "x", "entries": [], "display": {},
                "is_favorites": false, "created_at_ms": 1, "updated_at_ms": 2}))
        })
        .collect();
    a.store
        .lock()
        .unwrap()
        .replace_documents("watchlist", &lists)
        .unwrap();
    a.set_up(JoinMode::Merge);
    assert_eq!(cloud.names().len(), 6);
    a.store
        .lock()
        .unwrap()
        .replace_documents::<crate::store::sync::RawDoc>("watchlist", &[])
        .unwrap();
    a.wait("held deletes", |v| v.held == 6);
    assert_eq!(cloud.names().len(), 6, "nothing was deleted yet");
    a.host.act(SyncAction::KeepHeldDeletes);
    a.wait("none held", |v| v.held == 0);
    assert_eq!(cloud.names().len(), 6, "kept in iCloud");

    let b = rig(&cloud, "Mac B");
    b.store
        .lock()
        .unwrap()
        .replace_documents("watchlist", &lists[..1])
        .unwrap();
    b.set_up(JoinMode::Merge);
    assert_eq!(b.rows("watchlist").len(), 6, "the other Mac still has them");
}

#[test]
fn deleting_icloud_data_unbinds_after_icloud_confirms_and_keeps_local_data() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.put_watchlist(10, "Mine");
    a.set_up(JoinMode::Merge);
    assert_eq!(cloud.names(), ["watchlist.10"]);
    a.host.act(SyncAction::DeleteCloudData);
    a.wait("sync off", |v| !v.enabled);
    assert!(cloud.names().is_empty(), "iCloud's copy is gone");
    assert_eq!(a.rows("watchlist").len(), 1, "this Mac's copy is kept");
    let state = a.store.lock().unwrap().sync_state().unwrap().unwrap();
    assert!(
        state.account_hash.is_none(),
        "forgotten, so turning sync on starts afresh"
    );
    assert!(!state.initial_sync_done);
    // The page keeps saying so until it is dismissed.
    assert_eq!(a.host.view().notice, Some(SyncNotice::CloudDeleted));
    a.host.act(SyncAction::DismissNotice);
    a.wait("dismissed", |v| v.notice.is_none());
}

#[test]
fn icloud_data_is_not_reported_deleted_until_this_mac_has_forgotten_the_binding() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.put_watchlist(10, "Mine");
    a.set_up(JoinMode::Merge);
    a.store
        .lock()
        .unwrap()
        .execute_raw(
            "CREATE TRIGGER no_unbind BEFORE UPDATE OF account_hash ON sync_state
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
    a.host.act(SyncAction::DeleteCloudData);
    a.wait("the failure to be shown", |v| {
        v.last_error
            .as_deref()
            .is_some_and(|e| e.contains("finish deleting iCloud data"))
    });
    assert!(cloud.names().is_empty(), "iCloud's copy is gone");
    assert_eq!(
        a.host.view().notice,
        None,
        "said it was done while the binding was still here"
    );
    assert!(a.store.lock().unwrap().sync_enabled());

    // The disk recovers: the next frame finishes the job.
    a.store
        .lock()
        .unwrap()
        .execute_raw("DROP TRIGGER no_unbind")
        .unwrap();
    a.wait("sync off", |v| !v.enabled);
    assert_eq!(a.host.view().notice, Some(SyncNotice::CloudDeleted));
    let state = a.store.lock().unwrap().sync_state().unwrap().unwrap();
    assert!(state.account_hash.is_none());
}

#[test]
fn turning_sync_off_that_cannot_be_saved_says_so_and_leaves_it_on() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.set_up(JoinMode::Merge);
    a.store
        .lock()
        .unwrap()
        .execute_raw(
            "CREATE TRIGGER no_disable BEFORE UPDATE OF enabled ON sync_state
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
    a.host.act(SyncAction::Disable);
    a.wait("the failure to be shown", |v| {
        v.last_error
            .as_deref()
            .is_some_and(|e| e.contains("turn iCloud Sync off"))
    });
    assert!(
        a.store.lock().unwrap().sync_enabled(),
        "still on, and the page agrees"
    );
    assert!(a.host.view().enabled);
}

#[test]
fn a_failed_deletion_leaves_sync_on_and_reports_why() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.put_watchlist(10, "Mine");
    a.set_up(JoinMode::Merge);
    cloud.inject(crate::sync::transport::mock::Fault::DeleteZone(
        crate::sync::transport::ErrorKind::Network,
    ));
    a.host.act(SyncAction::DeleteCloudData);
    a.wait("the failure", |v| v.delete_error.is_some() && !v.deleting);
    let view = a.host.view();
    assert!(view.enabled, "sync stays on when nothing was deleted");
    assert_eq!(view.notice, None);
    assert_eq!(cloud.names(), ["watchlist.10"]);
    a.host.act(SyncAction::DeleteCloudData);
    a.wait("sync off after the retry", |v| !v.enabled);
    assert!(cloud.names().is_empty());
}

#[test]
fn another_macs_deletion_offers_to_upload_again_and_does_so() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.put_watchlist(10, "Mine");
    a.set_up(JoinMode::Merge);
    // Another Mac wipes iCloud; this Mac is told.
    cloud.delete_zone_contents();
    a.store
        .lock()
        .unwrap()
        .execute_raw("UPDATE sync_state SET enabled = enabled")
        .unwrap();
    a.host.tell(WorkerMsg::Event(TransportEvent::Zone(
        crate::sync::transport::ZoneEvent::Deleted,
    )));
    a.wait("the prompt", |v| {
        v.prompt == Some(SyncPrompt::RemoteDataDeleted)
    });
    assert_eq!(a.rows("watchlist").len(), 1);
    a.host
        .act(SyncAction::ResolveRemoteDeletion { reupload: true });
    a.wait("the join prompt", |v| {
        matches!(v.prompt, Some(SyncPrompt::Join(_)))
    });
    a.host.act(SyncAction::ChooseJoin(JoinMode::Merge));
    a.wait("up to date", |v| {
        v.phase == Phase::UpToDate && v.pending == 0
    });
    assert_eq!(
        cloud.names(),
        ["watchlist.10"],
        "uploaded again from this Mac"
    );
}

/// An enabled database as the first Mac left it, then opened on `hardware`.
fn enabled_database() -> (SharedStore, String) {
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let device = {
        let guard = store.lock().unwrap();
        let mut state = guard.ensure_sync_state("Mac A", "hw-a").unwrap();
        state.enabled = true;
        state.engine_state = Some(vec![1, 2, 3]);
        state.initial_sync_done = true;
        guard.save_sync_state(&state).unwrap();
        state.device_id
    };
    (store, device)
}

fn host_on(store: &SharedStore, cloud: &MockCloud, hardware: Option<&'static str>) -> SyncHost {
    let factory: Arc<dyn TransportFactory> = Arc::new(MockFactory {
        cloud: cloud.clone(),
        device: "Mac B".into(),
        environment: Ok("Development".into()),
    });
    SyncHost::with_hardware(
        store.clone(),
        Some(factory),
        None,
        scratch("identity"),
        Arc::new(|| {}),
        Arc::new(move || hardware.map(str::to_string)),
    )
}

#[test]
fn an_enabled_database_on_other_hardware_becomes_a_new_device_before_it_syncs() {
    let cloud = MockCloud::new();
    let (store, original) = enabled_database();
    let host = host_on(&store, &cloud, Some("hw-b"));

    let state = store.lock().unwrap().sync_state().unwrap().unwrap();
    assert_ne!(
        state.device_id, original,
        "kept the original Mac's identity"
    );
    assert_eq!(state.hardware_hash, "hw-b");
    assert!(
        state.engine_state.is_none(),
        "kept the original Mac's checkpoint"
    );
    // It asks the user how to combine iCloud's data with this Mac's, as for any Mac joining.
    let deadline = Instant::now() + JOB_DEADLINE;
    while !matches!(
        host.view().prompt,
        Some(SyncPrompt::Join(_)) | Some(SyncPrompt::ConfirmAccount)
    ) {
        host.tick();
        assert!(Instant::now() < deadline, "never asked: {:?}", host.view());
        std::thread::sleep(Duration::from_millis(5));
    }
    host.shutdown();
}

#[test]
fn the_same_hardware_or_an_unreadable_identifier_changes_nothing() {
    let cloud = MockCloud::new();
    for hardware in [Some("hw-a"), None] {
        let (store, original) = enabled_database();
        let host = host_on(&store, &cloud, hardware);
        let state = store.lock().unwrap().sync_state().unwrap().unwrap();
        assert_eq!(state.device_id, original);
        assert_eq!(state.engine_state, Some(vec![1, 2, 3]));
        host.shutdown();
    }
}

#[test]
fn when_the_move_cannot_be_saved_sync_waits_and_says_so() {
    let cloud = MockCloud::new();
    let (store, original) = enabled_database();
    store
        .lock()
        .unwrap()
        .execute_raw(
            "CREATE TRIGGER stop BEFORE UPDATE OF hardware_hash ON sync_state
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
    let host = host_on(&store, &cloud, Some("hw-b"));
    assert!(
        host.view()
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("did not start"))
    );
    assert!(
        host.sender().is_none(),
        "the original identity must not sync"
    );
    let state = store.lock().unwrap().sync_state().unwrap().unwrap();
    assert_eq!(state.device_id, original);
    assert_eq!(state.engine_state, Some(vec![1, 2, 3]));
}

impl Rig {
    fn engine_state(&self) -> Option<Vec<u8>> {
        self.store
            .lock()
            .unwrap()
            .sync_state()
            .unwrap()
            .and_then(|state| state.engine_state)
    }

    /// Makes saving a watchlist named "Blocked" fail, the way a full disk or a damaged table would.
    fn break_saving_watchlists(&self) {
        self.store
            .lock()
            .unwrap()
            .execute_raw(
                "CREATE TRIGGER fail_save BEFORE INSERT ON watchlist
                 WHEN NEW.payload LIKE '%Blocked%'
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            )
            .unwrap();
    }

    fn fix_saving_watchlists(&self) {
        self.store
            .lock()
            .unwrap()
            .execute_raw("DROP TRIGGER fail_save")
            .unwrap();
    }

    /// Adds a list to the ones already there (`put_watchlist` replaces them all).
    fn add_watchlist(&self, id: u64, name: &str) {
        let mut lists: Vec<crate::store::sync::RawDoc> = self
            .rows("watchlist")
            .into_iter()
            .map(crate::store::sync::RawDoc)
            .collect();
        lists.push(crate::store::sync::RawDoc(json!({"id": id, "name": name,
            "entries": [], "display": {}, "is_favorites": false,
            "created_at_ms": 1, "updated_at_ms": 2})));
        self.store
            .lock()
            .unwrap()
            .replace_documents("watchlist", &lists)
            .unwrap();
    }

    fn watchlist_names(&self) -> Vec<String> {
        self.rows("watchlist")
            .iter()
            .filter_map(|row| row["name"].as_str().map(str::to_string))
            .collect()
    }
}

/// Uploads a new watchlist from `a` and has `b` ask for it, without ticking `b`.
fn publish(a: &Rig, b: &Rig, id: u64, name: &str) {
    a.add_watchlist(id, name);
    a.host.act(SyncAction::SyncNow);
    a.wait("the upload", |v| v.pending == 0);
    b.host.tell(WorkerMsg::SyncNow);
}

#[test]
fn a_batch_that_cannot_be_saved_is_not_acknowledged_and_is_applied_once_it_can() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.set_up(JoinMode::Merge);
    let b = rig(&cloud, "Mac B");
    b.set_up(JoinMode::Merge);
    let checkpoint = b.engine_state();
    b.break_saving_watchlists();

    publish(&a, &b, 50, "Blocked");
    b.wait("the failure to be reported", |v| {
        v.last_error
            .as_deref()
            .is_some_and(|e| e.contains("disk full"))
    });
    assert!(b.rows("watchlist").is_empty());
    assert_eq!(b.engine_state(), checkpoint, "the checkpoint stays put");

    // A later batch that would save fine waits behind the one that did not, and the checkpoint
    // still does not move past the first.
    publish(&a, &b, 51, "Fine");
    let until = Instant::now() + Duration::from_millis(600);
    while Instant::now() < until {
        b.host.tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(b.rows("watchlist").is_empty(), "applied out of order");
    assert_eq!(
        b.engine_state(),
        checkpoint,
        "a later batch moved the checkpoint"
    );

    b.fix_saving_watchlists();
    b.wait("both lists", |_| b.rows("watchlist").len() == 2);
    b.wait("the error to clear", |v| v.last_error.is_none());
    assert_eq!(b.watchlist_names(), ["Blocked", "Fine"]);
    // The rows are saved on the caller's thread, but the checkpoint is written when the worker
    // thread handles the acknowledgement that follows, so it moves a moment later.
    b.wait("the checkpoint to move", |_| b.engine_state() != checkpoint);
}

#[test]
fn the_worker_applying_for_a_covered_window_does_not_acknowledge_a_failed_batch_either() {
    let cloud = MockCloud::new();
    let a = rig(&cloud, "Mac A");
    a.set_up(JoinMode::Merge);
    let b = rig(&cloud, "Mac B");
    b.set_up(JoinMode::Merge);
    let checkpoint = b.engine_state();
    b.break_saving_watchlists();

    // B's window is covered: nothing ticks it from here on.
    publish(&a, &b, 60, "Blocked");
    let deadline = Instant::now() + JOB_DEADLINE;
    while lock(&b.host.shared).apply_error.is_none() {
        assert!(Instant::now() < deadline, "the failure was never seen");
        b.host.tell(WorkerMsg::SyncNow);
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(400));
    assert!(b.rows("watchlist").is_empty());
    assert_eq!(b.engine_state(), checkpoint);

    b.fix_saving_watchlists();
    let deadline = Instant::now() + JOB_DEADLINE;
    while b.rows("watchlist").is_empty() {
        assert!(Instant::now() < deadline, "never retried");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(b.watchlist_names(), ["Blocked"]);
    let deadline = Instant::now() + JOB_DEADLINE;
    while b.engine_state() == checkpoint {
        assert!(Instant::now() < deadline, "checkpoint never moved");
        b.host.tell(WorkerMsg::SyncNow);
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn device_pairing_actions_return_while_settings_still_holds_the_store() {
    use crate::sync::transport::portable::{Destination, Fault, Location};

    let mut blocked = Vec::new();
    for (button, create) in [
        ("create", Some(true)),
        ("check", Some(false)),
        ("remove", None),
    ] {
        let mut rig = rig(&MockCloud::new(), button);
        let expected = if create.is_some() {
            rig.host.device = Some(Arc::default());
            // An invalid code stops the job before it can open any storage.
            Fault::Code
        } else {
            rig.host.test_device(Destination {
                location: Location::Folder,
                address: "fixture".into(),
                vault: "test".into(),
            });
            // Test builds disable the credential store.
            Fault::Secret
        };

        // Settings holds this lock while it runs the button handler. Let a
        // second thread hold it so a regression releases the lock on timeout.
        let returned = std::thread::scope(|scope| {
            let (ready, started) = mpsc::sync_channel(0);
            let (done, returned) = mpsc::channel();
            let store = rig.store.clone();
            let settings = scope.spawn(move || {
                let _guard = lock(&store);
                ready.send(()).unwrap();
                returned.recv_timeout(Duration::from_secs(2)).is_ok()
            });
            started.recv_timeout(JOB_DEADLINE).unwrap();
            if let Some(create) = create {
                rig.host.pair(
                    Location::Folder,
                    String::new(),
                    Default::default(),
                    Default::default(),
                    create,
                );
            } else {
                rig.host.unpair();
            }
            let _ = done.send(());
            settings.join().unwrap()
        });
        if !returned {
            blocked.push(button);
        }
        // The action must be processed after Settings releases the lock.
        rig.wait("pairing result", |_| rig.host.device_job().1.is_some());
        assert_eq!(rig.host.device_job().1, Some(expected));
    }
    assert!(
        blocked.is_empty(),
        "waited for Settings to release the store: {blocked:?}"
    );
}

#[test]
fn two_independent_databases_merge_through_a_mirror_while_the_first_device_is_off() {
    use crate::sync::transport::portable::{Key, tests::folder_factory};
    let key = Key::generate().unwrap();
    let path = scratch("portable");
    std::fs::create_dir(&path).unwrap();
    let factory = folder_factory(path.clone(), &key);
    let make = |device: &str, store: SharedStore| {
        let root = scratch(device);
        let host = SyncHost::new(
            store.clone(),
            Some(factory.clone()),
            None,
            root.join("Backups"),
            Arc::new(|| {}),
        );
        Rig {
            host,
            store,
            scripts_dir: root,
        }
    };
    let db = || Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let first = db();
    {
        let a = make("desktop", first.clone());
        a.put_watchlist(10, "Desktop picks");
        a.store
            .lock()
            .unwrap()
            .set_setting("symbolPicker.feeds", &json!({"private":"choice"}))
            .unwrap();
        a.set_up(JoinMode::Merge);
        let off = a.store.lock().unwrap().disabled_categories();
        assert!(off.contains(&Category::Scripts) && off.contains(&Category::PaperTrading));
        assert!(off.contains(&Category::Preferences) && !off.contains(&Category::Watchlists));
    }
    assert!(std::fs::read_dir(&path).unwrap().next().is_some());
    {
        let b = make("laptop", db());
        b.put_watchlist(20, "Laptop picks");
        b.set_up(JoinMode::Merge);
        assert_eq!(b.rows("watchlist").len(), 2);
        assert!(
            b.store
                .lock()
                .unwrap()
                .setting::<Value>("symbolPicker.feeds")
                .is_none()
        );
        // Recoverable local copy before the first merge.
        assert!(
            std::fs::read_dir(b.scripts_dir.join("Backups"))
                .unwrap()
                .next()
                .is_some()
        );
        b.host.act(SyncAction::SyncNow);
        b.wait("desktop tag", |v| {
            v.phase == Phase::UpToDate && v.pending == 0
        });
    }
    {
        let a = make("desktop", first);
        a.wait("laptop watchlist", |_| a.rows("watchlist").len() == 2);
        a.host.act(SyncAction::Disable);
        a.wait("paused", |v| !v.enabled);
        assert_eq!(a.rows("watchlist").len(), 2);
    }
    for item in std::fs::read_dir(&path).unwrap() {
        let bytes = std::fs::read(item.unwrap().path()).unwrap();
        assert!(bytes.starts_with(b"LCJ1"));
        assert!(!bytes.windows(5).any(|w| w == b"picks"));
    }
    std::fs::remove_dir_all(&path).unwrap();
}

#[test]
#[ignore = "manual timing of idle app frames against a synthetic profile"]
fn profile_workspace_sync_idle_frames() {
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let root = scratch("timing");
    let host = SyncHost::for_app(store, None, None, root, Arc::new(|| {}));
    host.tick();
    for _ in 0..3 {
        let start = Instant::now();
        for _ in 0..10_000 {
            std::hint::black_box(host.tick());
        }
        eprintln!("10000 idle sync ticks {:?}", start.elapsed());
    }

    // Count-only preview, held open while the user is deciding what to sync.
    // No disk cache, network round trips or worker activity in the timing.
    let entries: Vec<_> = (1..=5_000)
        .map(|id| json!({"Instrument":{"id":id,"instrument":{"source":"yahoo","symbol":format!("STK{id}")},"name":"Test","label":"S"}})).collect();
    let list = json!({"id":1,"name":"Research","entries":entries,"display":{},
                    "is_favorites":false,"created_at_ms":1,"updated_at_ms":2});
    {
        let db = lock(&host.store);
        db.write_raw_rows("watchlist", &[list]).unwrap();
        account::enable(
            &db,
            "desktop",
            "hash",
            crate::sync::transport::portable::ENVIRONMENT,
        )
        .unwrap();
    }
    for (phase, n) in [(Phase::AwaitingJoin, 100), (Phase::UpToDate, 10_000)] {
        lock(&host.shared).view.as_mut().unwrap().phase = phase;
        host.refresh_view();
        host.tick();
        for _ in 0..3 {
            let start = Instant::now();
            for _ in 0..n {
                std::hint::black_box(host.tick());
            }
            eprintln!("{n} {phase:?} sync ticks {:?}", start.elapsed());
        }
    }
}

#[test]
fn approving_a_merge_does_not_wait_for_an_unrelated_sqlite_writer() {
    use crate::sync::transport::portable::{self, Destination, Location};

    let path = crate::store::other_writer::database("sync-review-writer");
    let db: SharedStore = Arc::new(Mutex::new(Store::open(&path).unwrap()));
    let mut host = SyncHost::new(db.clone(), None, None, scratch("preview"), Arc::new(|| {}));
    host.test_device(Destination {
        location: Location::Folder,
        address: "fixture".into(),
        vault: "test".into(),
    });
    {
        let store = lock(&db);
        account::enable(&store, "Test", "test", portable::ENVIRONMENT).unwrap();
        account::bind(&store, "test", 1).unwrap();
    }
    lock(&host.shared).view.as_mut().unwrap().phase = Phase::AwaitingJoin;
    host.refresh_view();
    assert!(matches!(host.view().prompt, Some(SyncPrompt::Join(_))));
    host.act(SyncAction::ChooseJoin(JoinMode::Merge));

    let timeout = || -> u32 {
        lock(&db)
            .raw_connection()
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
            .unwrap()
    };
    let original = timeout();
    // The competing writer holds its lock until the frame returns. The deadline
    // is a safety release so the broken implementation fails instead of hanging.
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let (done, signals) = mpsc::channel();
    let (returned, reports) = std::thread::scope(|scope| {
        let holder = scope.spawn(move || {
            let early = signals.recv_timeout(Duration::from_secs(2)).is_ok();
            writer.execute_batch("ROLLBACK").unwrap();
            early
        });
        let reports = host.tick();
        let _ = done.send(());
        (holder.join().unwrap(), reports)
    });
    assert!(returned, "the app tick waited for the database writer");
    assert_eq!(timeout(), original);
    assert!(reports.is_empty());
    assert!(!lock(&db).sync_state().unwrap().unwrap().initial_sync_done);
    assert!(!host.view().joined);
    // Scope changes supersede the waiting decision. Only a fresh choice may
    // approve the new set of categories.
    host.act(SyncAction::SetCategory(Category::Watchlists, false));
    assert!(host.tick().is_empty());
    assert!(lock(&host.shared).merge_retry.is_none());
    assert!(!host.view().joined);
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    host.act(SyncAction::ChooseJoin(JoinMode::Merge));
    assert!(host.tick().is_empty());
    writer.execute_batch("ROLLBACK").unwrap();
    let mut applied = 0;
    crate::service::work_queue::wait_until("the approved merge", || {
        applied += host.tick().len();
        host.view().joined
    });
    assert_eq!(applied, 1);
    assert!(host.tick().is_empty());
    assert!(lock(&db).sync_state().unwrap().unwrap().initial_sync_done);
    assert_eq!(timeout(), original);
}

fn check_stale_merge_retry(expired: bool) {
    let a = rig(&MockCloud::new(), "retry-review");
    let state = {
        let db = lock(&a.store);
        account::enable(&db, "Test", "test", "Development").unwrap();
        account::bind(&db, "acct", 1).unwrap();
        db.sync_state().unwrap().unwrap()
    };
    lock(&a.host.shared).view.as_mut().unwrap().phase = Phase::AwaitingJoin;
    a.host.refresh_view();
    let Some(SyncPrompt::Join(review)) = a.host.view().prompt else {
        panic!("expected a join review");
    };
    assert_eq!(review.local.scripts, 0);
    if !expired {
        // Another process adds a script after the busy tick, before the next frame.
        let mut library = ScriptStore::new(
            a.scripts_dir.join("Scripts"),
            a.scripts_dir.join("ScriptMetadata"),
        );
        library
            .create(
                "Second",
                crate::model::pine::script::ScriptType::Indicator,
                Some("plot(high)"),
                false,
            )
            .unwrap();
    }
    let now = Instant::now();
    lock(&a.host.shared).merge_retry = Some(MergeRetry {
        next: now,
        until: if expired {
            now
        } else {
            now + Duration::from_secs(5)
        },
        state,
        review,
    });

    assert!(a.host.tick().is_empty(), "a stale approval was reused");
    assert!(lock(&a.host.shared).merge_retry.is_none());
    assert!(!a.host.view().joined);
    let Some(SyncPrompt::Join(current)) = a.host.view().prompt else {
        panic!("the user should be able to review the current data");
    };
    assert_eq!(current.local.scripts, usize::from(!expired));
    a.host.act(SyncAction::ChooseJoin(JoinMode::Merge));
    assert_eq!(a.host.tick().len(), 1);
    assert!(a.host.view().joined);
}

#[test]
fn a_deferred_merge_needs_a_fresh_choice_after_expiry() {
    check_stale_merge_retry(true);
}

#[test]
fn a_deferred_merge_needs_a_fresh_choice_after_the_script_count_changes() {
    check_stale_merge_retry(false);
}

#[test]
fn review_tracks_storage_and_phase_changes_and_prevents_approving_a_scope_by_toggling_it() {
    use crate::sync::transport::portable::{self, Destination, Location};
    let db: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let mut host = SyncHost::new(db.clone(), None, None, scratch("preview"), Arc::new(|| {}));
    let dest = Destination {
        location: Location::Folder,
        address: "fixture".to_owned(),
        vault: "test".to_owned(),
    };
    host.test_device(dest);
    {
        let store = lock(&db);
        account::enable(&store, "Test", "test", portable::ENVIRONMENT).unwrap();
        account::bind(&store, "test", 1).unwrap();
    }
    lock(&host.shared).view.as_mut().unwrap().phase = Phase::AwaitingJoin;
    host.refresh_view();
    assert!(matches!(host.view().prompt, Some(SyncPrompt::Join(_))));
    host.act(SyncAction::SetCategory(Category::Watchlists, false));
    host.tick();
    {
        let store = lock(&db);
        assert!(store.disabled_categories().contains(&Category::Watchlists));
        let list = json!({"id":2,"name":"Private","entries":[],"display":{},"is_favorites":false,
            "created_at_ms":1,"updated_at_ms":2});
        store.write_raw_rows("watchlist", &[list]).unwrap();
    }
    host.tick();
    let Some(SyncPrompt::Join(summary)) = host.view().prompt else {
        panic!()
    };
    assert_eq!(summary.local.watchlists, 1);
    host.act(SyncAction::SetCategory(Category::Watchlists, true));
    host.tick();
    assert!(lock(&db).outbox().unwrap().is_empty());
    assert!(!host.view().joined);
    lock(&host.shared).view.as_mut().unwrap().phase = Phase::Ready;
    host.tick();
    assert_eq!(host.view().prompt, None);
}

/// Two computers whose synced folders catch up with each other only when told.
struct Mirrors {
    paths: [PathBuf; 2],
    rigs: [Rig; 2],
}

impl Mirrors {
    /// Both hold the layout "Desk": chart 1 with drawing 11.
    fn new() -> Self {
        use crate::sync::transport::portable::{Key, tests::folder_factory};
        let key = Key::generate().unwrap();
        let paths = ["here", "there"].map(|side| {
            let path = scratch(side);
            std::fs::create_dir(&path).unwrap();
            path
        });
        let rigs = [0, 1].map(|side| {
            let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
            let root = scratch("device");
            let host = SyncHost::new(
                store.clone(),
                Some(folder_factory(paths[side].clone(), &key)),
                None,
                root.join("Backups"),
                Arc::new(|| {}),
            );
            Rig {
                host,
                store,
                scripts_dir: root,
            }
        });
        let both = Self { paths, rigs };
        both.put(0, &[desk("Desk", &[(1, "AMD", &[11])])]);
        both.rigs[0].set_up(JoinMode::Merge);
        both.catch_up();
        both.rigs[1].set_up(JoinMode::Merge);
        both.agree_on(&[vec![("AMD".to_owned(), vec![11])]]);
        both
    }

    fn vault(&self) -> String {
        let state = lock(&self.rigs[0].store).sync_state().unwrap().unwrap();
        state.account_hash.unwrap()
    }

    fn put(&self, side: usize, layouts: &[Value]) {
        let store = self.rigs[side].store.lock().unwrap();
        store.write_raw_rows("saved_view", layouts).unwrap();
    }

    fn catch_up(&self) {
        for (from, to) in [(0, 1), (1, 0)] {
            for file in std::fs::read_dir(&self.paths[from]).unwrap() {
                let file = file.unwrap();
                let copy = self.paths[to].join(file.file_name());
                if !copy.exists() {
                    std::fs::copy(file.path(), copy).unwrap();
                }
            }
        }
    }

    fn sync(&self, side: usize) {
        let rig = &self.rigs[side];
        rig.host.act(SyncAction::SyncNow);
        std::thread::sleep(Duration::from_millis(20));
        rig.wait("a quiet device", |v| {
            v.phase == Phase::UpToDate && v.pending == 0
        });
    }

    fn files(&self, side: usize) -> usize {
        std::fs::read_dir(&self.paths[side]).unwrap().count()
    }

    /// As removing the pairing does: the worker ends with it.
    fn leave(&self, side: usize) {
        let rig = &self.rigs[side];
        rig.host.act(SyncAction::Disable);
        rig.wait("paused", |v| !v.enabled);
        rig.host.shutdown();
        account::leave_workspace(&lock(&rig.store), &self.vault()).unwrap();
    }

    /// Changes the layouts on `side` and waits until its own folder has the change.
    fn change(&self, side: usize, layouts: &[Value]) {
        let before = self.files(side);
        self.put(side, layouts);
        let deadline = Instant::now() + JOB_DEADLINE;
        while self.files(side) == before {
            assert!(Instant::now() < deadline, "the change was never written");
            self.sync(side);
        }
    }

    /// Lets the folders catch up until both computers show `layouts`, and checks that they
    /// still do once nothing is left to say.
    fn agree_on(&self, layouts: &[Vec<(String, Vec<u64>)>]) {
        let deadline = Instant::now() + JOB_DEADLINE;
        let round = || {
            self.catch_up();
            self.sync(0);
            self.sync(1);
        };
        while self.shown(0) != layouts || self.shown(1) != layouts {
            assert!(
                Instant::now() < deadline,
                "expected {layouts:?}, got {:?} and {:?}",
                self.shown(0),
                self.shown(1)
            );
            round();
        }
        let mut quiet = 0;
        while quiet < 20 {
            let before = self.files(0) + self.files(1);
            round();
            quiet = if self.files(0) + self.files(1) == before {
                quiet + 1
            } else {
                0
            };
            assert!(Instant::now() < deadline, "the two never stop answering");
        }
        assert_eq!(self.shown(0), layouts);
        assert_eq!(self.shown(1), layouts);
    }

    /// Every layout on `side`: its symbols and each chart's drawings, sorted.
    fn shown(&self, side: usize) -> Vec<Vec<(String, Vec<u64>)>> {
        let mut layouts: Vec<Vec<_>> = self.rigs[side]
            .rows("saved_view")
            .iter()
            .map(|row| {
                let charts = row["charts"].as_array().unwrap();
                charts
                    .iter()
                    .map(|chart| {
                        let mut ids: Vec<_> = chart["drawings"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|d| d["TrendLine"]["id"].as_u64().unwrap())
                            .collect();
                        ids.sort_unstable();
                        (chart["symbol"].as_str().unwrap().to_owned(), ids)
                    })
                    .collect()
            })
            .collect();
        layouts.sort();
        layouts
    }
}

impl Drop for Mirrors {
    fn drop(&mut self) {
        for rig in &self.rigs {
            rig.host.shutdown();
        }
        for path in &self.paths {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn desk(name: &str, charts: &[(u64, &str, &[u64])]) -> Value {
    let indicators = serde_json::to_value(crate::model::IndicatorConfig::default()).unwrap();
    let charts: Vec<_> = charts
        .iter()
        .map(|(id, symbol, drawings)| {
            let drawings: Vec<_> = drawings
                .iter()
                .map(|id| {
                    let end = |time_ms| json!({"time_ms": time_ms, "price": 10.0});
                    json!({"TrendLine": {"id": id, "a": end(1), "b": end(2)}})
                })
                .collect();
            json!({"id": id, "symbol": symbol, "source": "yahoo", "log_scale": false,
                "y_zoom": 1.0, "indicators": indicators, "drawings": drawings})
        })
        .collect();
    let row = json!({"id": 5, "name": name, "timeframe": "Day", "created_at_ms": 1,
        "charts": charts, "candle_count": 0, "last_opened_at_ms": 5, "autosave": true});
    assert!(crate::store::sync::row_decodes(
        "saved_view",
        &row.to_string()
    ));
    row
}

#[test]
fn a_layout_deleted_on_one_computer_and_edited_on_the_other_keeps_its_drawings_on_both() {
    let both = Mirrors::new();
    both.change(0, &[]);
    both.change(1, &[desk("Desk", &[(1, "NVDA", &[11])])]);
    both.agree_on(&[vec![("NVDA".to_owned(), vec![11])]]);
}

#[test]
fn a_layout_edited_on_two_computers_is_kept_twice_with_all_its_drawings() {
    let both = Mirrors::new();
    // The later of three edits wins; the other computer added a chart and drew on it.
    for symbol in ["AAPL", "MSFT", "NVDA"] {
        both.change(0, &[desk("Desk", &[(1, symbol, &[11])])]);
    }
    both.change(1, &[desk("Desk", &[(1, "AMD", &[11]), (2, "TSLA", &[22])])]);
    both.agree_on(&[
        vec![("AMD".to_owned(), vec![11]), ("TSLA".to_owned(), vec![22])],
        vec![("NVDA".to_owned(), vec![11])],
    ]);
}

fn moved(mut layout: Value, drawing: u64, price: f64) -> Value {
    for line in layout["charts"][0]["drawings"].as_array_mut().unwrap() {
        if line["TrendLine"]["id"] == json!(drawing) {
            line["TrendLine"]["a"]["price"] = json!(price);
        }
    }
    layout
}

#[test]
fn joining_the_same_workspace_again_does_not_double_what_one_side_changed_meanwhile() {
    let both = Mirrors::new();
    let start = desk("Desk", &[(1, "AMD", &[11, 12])]);
    both.change(0, std::slice::from_ref(&start));
    both.agree_on(&[vec![("AMD".to_owned(), vec![11, 12])]]);
    both.leave(1);
    // Each side moves a line of its own, and the one still paired changes the symbol too.
    let there = moved(desk("Desk", &[(1, "NVDA", &[11, 12])]), 11, 20.0);
    both.change(0, &[there]);
    both.put(1, &[moved(start, 12, 30.0)]);
    both.catch_up();
    both.rigs[1].set_up(JoinMode::Merge);
    both.agree_on(&[vec![("NVDA".to_owned(), vec![11, 12])]]);
    for side in [0, 1] {
        let rows = both.rigs[side].rows("saved_view");
        let lines = rows[0]["charts"][0]["drawings"].as_array().unwrap();
        let price = |id: u64| {
            let line = lines.iter().find(|l| l["TrendLine"]["id"] == json!(id));
            line.unwrap()["TrendLine"]["a"]["price"].as_f64().unwrap()
        };
        assert_eq!((price(11), price(12)), (20.0, 30.0));
    }
}

#[test]
fn layouts_deleted_on_either_side_while_unpaired_stay_deleted_after_joining_again() {
    let both = Mirrors::new();
    let numbered = |id: u64, symbol, drawing| {
        let mut row = desk(symbol, &[(1, symbol, &[drawing])]);
        row["id"] = json!(id);
        row
    };
    let there = numbered(5, "AMD", 11);
    let here = numbered(6, "NVDA", 12);
    let kept = numbered(7, "TSLA", 13);
    let one = |symbol: &str, drawing| vec![(symbol.to_owned(), vec![drawing])];
    both.change(0, &[there.clone(), here.clone(), kept.clone()]);
    both.agree_on(&[one("AMD", 11), one("NVDA", 12), one("TSLA", 13)]);
    both.leave(1);
    both.change(0, &[here, kept.clone()]);
    both.put(1, &[there, kept]);
    both.catch_up();
    both.rigs[1].set_up(JoinMode::Merge);
    both.agree_on(&[one("TSLA", 13)]);
}

#[test]
fn an_edit_that_is_being_gathered_is_sent_before_the_app_exits() {
    use crate::sync::transport::portable::{Destination, Location};
    let mut both = Mirrors::new();
    both.change(0, &[desk("Desk", &[(1, "NVDA", &[11])])]);
    // One pass after it, the sync that was asked for there is over.
    std::thread::sleep(Duration::from_millis(1500));
    let before = both.files(0);
    both.put(0, &[desk("Desk", &[(1, "TSLA", &[11])])]);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(both.files(0), before, "a second change waits for more");
    let dest = Destination {
        location: Location::Folder,
        address: both.paths[0].to_string_lossy().into_owned(),
        vault: both.vault(),
    };
    both.rigs[0].host.test_device(dest);
    both.rigs[0].host.flush_before_exit(JOB_DEADLINE);
    assert_eq!(both.files(0), before + 1);
    assert_eq!(lock(&both.rigs[0].store).outbox_counts().unwrap().0, 0);
}
