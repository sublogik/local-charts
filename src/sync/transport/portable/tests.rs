use super::journal::{Change, Journal, Version};
use super::session::Session;
use super::*;
use crate::sync::record::{RecordName, SCHEMA_VERSION, SyncRecord, from_wire};
use crate::sync::transport::{ErrorKind, StagedChange, StagedOp, TransportCommand, TransportEvent};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "lc-folder-test-{}",
            crate::store::sync::new_device_id()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn folder(&self, key: &Key) -> folder::Folder {
        folder::Folder::new(&self.0, &key.id()).unwrap()
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const FAVORITES: &str = "watchlist.favorites";
fn record(name: &str, device: &str, revision: u64, body: &Value) -> SyncRecord {
    SyncRecord {
        name: RecordName::parse(name).unwrap(),
        schema_version: SCHEMA_VERSION,
        revision,
        origin_device: device.to_owned(),
        modified_ms: revision as i64,
        server_modified_ms: None,
        payload: serde_json::to_vec(body).unwrap(),
    }
}

fn watch(symbols: &[&str]) -> Value {
    let rows: Vec<_> = symbols.iter().enumerate().map(|(i,s)| json!({
        "Instrument": {"id": i+1, "instrument": {"source":"yahoo", "symbol":s}, "name":s, "label":s}
    })).collect();
    json!({"id": 0, "name":"Favorites", "is_favorites":true, "entries":rows})
}

fn edit(j: &Journal, name: &str, device: &str, revision: u64, body: Option<&Value>) -> Change {
    Change {
        name: name.to_owned(),
        parents: j.parents(name),
        value: body.map(|v| Version::from_record(&record(name, device, revision, v)).unwrap()),
    }
}

fn read(key: &Key, store: &dyn Exchange) -> Journal {
    let mut journal = Journal::default();
    journal
        .refresh(key, store, &BTreeSet::new(), &|| true)
        .unwrap();
    journal
}

fn entries(journal: &Journal) -> Vec<String> {
    let raw = journal
        .current(&RecordName::parse(FAVORITES).unwrap())
        .unwrap()
        .unwrap();
    let value: Value = serde_json::from_slice(&from_wire(raw.payload).unwrap()).unwrap();
    let mut symbols: Vec<_> = value["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v["Instrument"]["instrument"]["symbol"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    symbols.sort();
    symbols
}

#[test]
fn concurrent_devices_keep_additions_and_respect_shared_removals_regardless_of_delivery_order() {
    let key = Key::generate().unwrap();
    let root = Scratch::new();
    let store = root.folder(&key);
    let mut a = read(&key, &store);
    a.append(
        &key,
        &store,
        vec![edit(&a, FAVORITES, "A", 1, Some(&watch(&["AMD", "TSLA"])))],
    )
    .unwrap();
    let mut b = read(&key, &store);
    let cursor = b.diff(&BTreeSet::new()).unwrap().cursor;
    a.append(
        &key,
        &store,
        vec![edit(&a, FAVORITES, "A", 2, Some(&watch(&["AMD", "NVDA"])))],
    )
    .unwrap();
    b.append(
        &key,
        &store,
        vec![edit(
            &b,
            FAVORITES,
            "B",
            2,
            Some(&watch(&["AMD", "TSLA", "META"])),
        )],
    )
    .unwrap();
    assert_ne!(a.tag(FAVORITES), b.tag(FAVORITES));
    for reader in [&mut a, &mut b] {
        reader.refresh(&key, &store, &cursor, &|| true).unwrap();
        assert_eq!(entries(reader), ["AMD", "META", "NVDA"]);
        assert_eq!(reader.parents(FAVORITES).len(), 2);
    }
    assert_eq!(a.tag(FAVORITES), b.tag(FAVORITES));
    let update = a.diff(&cursor).unwrap();
    assert_eq!(update.records.len(), 1);
    assert!(update.records[0].origin_device.is_empty());
    assert!(a.diff(&update.cursor).unwrap().records.is_empty());
    b.append(
        &key,
        &store,
        vec![edit(&b, FAVORITES, "B", 3, Some(&watch(&["MSFT"])))],
    )
    .unwrap();
    let c = read(&key, &store);
    assert_eq!(entries(&c), ["MSFT"]);
    assert_eq!(c.parents(FAVORITES).len(), 1);
    assert_eq!(
        c.diff(&update.cursor).unwrap().records[0].origin_device,
        "B"
    );
}

#[test]
fn an_offline_edit_beats_a_concurrent_delete_but_not_a_later_explicit_removal() {
    let key = Key::generate().unwrap();
    let root = Scratch::new();
    let store = root.folder(&key);
    let mut a = read(&key, &store);
    a.append(
        &key,
        &store,
        vec![edit(&a, FAVORITES, "A", 1, Some(&watch(&["NVDA"])))],
    )
    .unwrap();
    let mut b = read(&key, &store);
    b.append(&key, &store, vec![edit(&b, FAVORITES, "B", 2, None)])
        .unwrap();
    a.append(
        &key,
        &store,
        vec![edit(&a, FAVORITES, "A", 2, Some(&watch(&["META"])))],
    )
    .unwrap();
    let mut c = read(&key, &store);
    assert_eq!(entries(&c), ["META"]);
    c.append(&key, &store, vec![edit(&c, FAVORITES, "C", 3, None)])
        .unwrap();
    assert_eq!(
        read(&key, &store).diff(&BTreeSet::new()).unwrap().deletions,
        [FAVORITES]
    );
}

#[test]
fn interrupted_mirrors_never_infer_deletions_or_send_incomplete_branches() {
    let key = Key::generate().unwrap();
    let root = Scratch::new();
    let store = root.folder(&key);
    let mut j = read(&key, &store);
    fs::write(root.0.join("unrelated.txt"), "no access needed").unwrap();
    fs::write(root.0.join("lc-unsent.tmp"), "partial").unwrap();
    j.append(
        &key,
        &store,
        vec![edit(&j, FAVORITES, "A", 1, Some(&watch(&["ETHUSDT"])))],
    )
    .unwrap();
    let cursor = j.diff(&BTreeSet::new()).unwrap().cursor;
    let parent = store.target(cursor.first().unwrap()).unwrap();
    j.append(
        &key,
        &store,
        vec![edit(&j, FAVORITES, "A", 2, Some(&watch(&["BTCUSDT"])))],
    )
    .unwrap();
    let bytes = fs::read(&parent).unwrap();
    fs::remove_file(&parent).unwrap();
    assert_eq!(
        j.refresh(&key, &store, &cursor, &|| true),
        Err(Fault::Incomplete)
    );
    let mut fresh = Journal::default();
    assert_eq!(
        fresh.refresh(&key, &store, &BTreeSet::new(), &|| true),
        Err(Fault::Incomplete)
    );
    fs::write(&parent, &bytes[..bytes.len() - 2]).unwrap();
    assert_eq!(
        fresh.refresh(&key, &store, &BTreeSet::new(), &|| true),
        Err(Fault::Invalid)
    );
    fs::write(&parent, bytes).unwrap();
    fresh.refresh(&key, &store, &cursor, &|| true).unwrap();
    assert_eq!(entries(&fresh), ["BTCUSDT"]);
    assert!(
        root.folder(&Key::generate().unwrap())
            .list()
            .unwrap()
            .sizes
            .is_empty()
    );
    assert_eq!(store.list().unwrap().sizes.len(), 2);
    assert!(store.get("../other").is_err());
}

#[test]
fn copies_a_cloud_client_makes_are_passed_over_and_another_workspace_is_noticed() {
    let key = Key::generate().unwrap();
    let root = Scratch::new();
    let store = root.folder(&key);
    let mut j = read(&key, &store);
    let change = edit(&j, FAVORITES, "A", 1, Some(&watch(&["AMD"])));
    j.append(&key, &store, vec![change]).unwrap();
    let id = store.list().unwrap().sizes.into_keys().next().unwrap();
    let packet = store.target(&id).unwrap();
    let stem = format!("lc-{}-{id}", key.id());
    for copy in [
        format!("{stem} (1).lcj"),
        format!("{stem}-LAPTOP.lcj"),
        format!("{stem} - Copy.lcj"),
        format!("lc-{}-{}.lcj", key.id(), id.to_uppercase()),
    ] {
        // The last is the same file where names ignore case.
        if !root.0.join(&copy).exists() {
            fs::copy(&packet, root.0.join(copy)).unwrap();
        }
    }
    let listed = store.list().unwrap();
    assert_eq!(listed.sizes.into_keys().collect::<Vec<_>>(), [id]);
    assert!(!listed.shared);
    assert_eq!(entries(&read(&key, &store)), ["AMD"]);
    let other = root.folder(&Key::generate().unwrap()).list().unwrap();
    assert!(other.sizes.is_empty() && other.shared);
    // A file the mirror has only begun is waited for.
    fs::write(&packet, b"LCJ1").unwrap();
    assert_eq!(store.list().err(), Some(Fault::Incomplete));
}

#[test]
fn a_servers_packets_are_downloaded_once_and_checked_when_read_again() {
    struct Counted(folder::Folder, Arc<Mutex<usize>>);
    impl Exchange for Counted {
        fn list(&self) -> Result<Listing> {
            self.0.list()
        }
        fn get(&self, id: &str) -> Result<Vec<u8>> {
            *self.1.lock().unwrap() += 1;
            self.0.get(id)
        }
        fn put(&self, id: &str, bytes: &[u8]) -> Result<()> {
            self.0.put(id, bytes)
        }
    }
    let key = Key::generate().unwrap();
    let (server, kept) = (Scratch::new(), Scratch::new());
    let plain = server.folder(&key);
    let mut j = Journal::default();
    for (revision, symbol) in [(1, "AMD"), (2, "NVDA"), (3, "TSLA")] {
        let change = edit(&j, FAVORITES, "A", revision, Some(&watch(&[symbol])));
        j.append(&key, &plain, vec![change]).unwrap();
    }
    let downloads = Arc::new(Mutex::new(0));
    let start = || {
        cache::Cached::new(
            kept.0.clone(),
            Box::new(Counted(server.folder(&key), downloads.clone())),
        )
    };
    assert_eq!(entries(&read(&key, &start())), ["TSLA"]);
    assert_eq!(*downloads.lock().unwrap(), 3);
    // The next start of the app, and one after it uploaded something itself.
    let mut again = read(&key, &start());
    let change = edit(&again, FAVORITES, "A", 4, Some(&watch(&["META"])));
    again.append(&key, &start(), vec![change]).unwrap();
    assert_eq!(entries(&read(&key, &start())), ["META"]);
    assert_eq!(*downloads.lock().unwrap(), 3);
    // Only ciphertext is kept, and a damaged file is fetched again.
    let file = fs::read_dir(&kept.0).unwrap().next().unwrap().unwrap();
    assert!(fs::read(file.path()).unwrap().starts_with(b"LCJ1"));
    fs::write(file.path(), b"damaged").unwrap();
    assert_eq!(entries(&read(&key, &start())), ["META"]);
    assert_eq!(*downloads.lock().unwrap(), 4);
}

#[test]
fn every_fault_survives_its_trip_through_the_status_text() {
    for fault in Fault::ALL {
        assert_eq!(Fault::of_message(&fault.message()), Some(fault));
    }
    assert_eq!(Fault::of_message("Could not save"), None);
}

#[test]
fn two_layout_branches_preserve_a_stable_copy_even_for_a_later_joiner() {
    let key = Key::generate().unwrap();
    let root = Scratch::new();
    let store = root.folder(&key);
    let mut a = read(&key, &store);
    let mut b = read(&key, &store);
    let layout = |n| json!({"id":1,"name":"Desk","charts":[{"id":n,"symbol":format!("S{n}")}]});
    a.append(
        &key,
        &store,
        vec![edit(&a, "layout.1", "A", 1, Some(&layout(1)))],
    )
    .unwrap();
    b.append(
        &key,
        &store,
        vec![edit(&b, "layout.1", "B", 1, Some(&layout(2)))],
    )
    .unwrap();
    let mut c = read(&key, &store);
    let first = c.diff(&BTreeSet::new()).unwrap();
    assert_eq!(first.records.len(), 2);
    let copy = first.records.iter().find(|r| r.name != "layout.1").unwrap();
    c.append(
        &key,
        &store,
        vec![edit(&c, "layout.1", "B", 2, Some(&layout(3)))],
    )
    .unwrap();
    let later = read(&key, &store).diff(&BTreeSet::new()).unwrap();
    assert!(later.records.contains(copy));
    c.append(&key, &store, vec![edit(&c, &copy.name, "A", 3, None)])
        .unwrap();
    let last = read(&key, &store).diff(&BTreeSet::new()).unwrap();
    assert_eq!(last.records.len(), 1);
    assert_eq!(last.deletions, [copy.name.clone()]);
}

#[test]
fn a_large_initial_upload_acknowledges_every_record_across_size_and_count_boundaries() {
    let key = Key::generate().unwrap();
    let root = Scratch::new();
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let mut session = Session::new(
        Key::parse(&key.code()).unwrap(),
        Box::new(root.folder(&key)),
        Arc::new(move |e| sink.lock().unwrap().push(e)),
    );
    let total = 1_027;
    let changes = (1..=total)
        .map(|i| {
            let mut layout =
                json!({"id":i,"name":"Desk","charts":[{"id":1,"symbol":"AMD","source":"yahoo"}]});
            // Two large changes cannot fit together even though each is legal.
            if i <= 2 {
                layout["extra"] = json!("Z".repeat(700_000));
            }
            let record = record(&format!("layout.{i}"), "desktop", 1, &layout);
            StagedChange {
                name: record.name.clone(),
                outbox_seq: i as i64,
                op: StagedOp::Save {
                    record,
                    system_fields: None,
                },
            }
        })
        .collect();
    session.handle(
        TransportCommand::Stage {
            account_hash: key.id(),
            changes,
        },
        &|| true,
    );
    session.handle(TransportCommand::Send, &|| true);
    let events = events.lock().unwrap();
    let Some(TransportEvent::Sent {
        saved,
        failed,
        deleted,
    }) = events.last()
    else {
        panic!("missing acknowledgement")
    };
    assert!(failed.is_empty() && deleted.is_empty());
    assert_eq!(saved.len(), total);
    assert_eq!(
        saved
            .iter()
            .map(|ack| ack.outbox_seq)
            .collect::<BTreeSet<_>>(),
        (1..=total as i64).collect()
    );
    let store = root.folder(&key);
    let files = store.list().unwrap();
    assert!(files.sizes.len() >= 2);
    assert!(files.sizes.values().all(|&bytes| bytes <= MAX_PACKET));
    let received = read(&key, &store).diff(&BTreeSet::new()).unwrap();
    assert_eq!(received.records.len(), total);
    assert!(received.deletions.is_empty());
}

#[test]
fn journal_rejects_other_sync_categories_and_an_unpaired_stage() {
    let key = Key::generate().unwrap();
    let root = Scratch::new();
    let store = root.folder(&key);
    let mut j = read(&key, &store);
    for name in [
        "setting.secret",
        "script.1",
        "alert.1",
        "portfolio.6",
        "paper_account.1",
        "future.2",
    ] {
        assert_eq!(
            j.append(&key, &store, vec![edit(&j, name, "A", 1, None)]),
            Err(Fault::Invalid)
        );
    }
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = events.clone();
    let mut session = Session::new(
        Key::parse(&key.code()).unwrap(),
        Box::new(store),
        Arc::new(move |e| sink.lock().unwrap().push(e)),
    );
    let r = record(FAVORITES, "A", 1, &watch(&["AMD"]));
    session.handle(
        TransportCommand::Stage {
            account_hash: "another".into(),
            changes: vec![StagedChange {
                name: r.name.clone(),
                outbox_seq: 7,
                op: StagedOp::Save {
                    record: r,
                    system_fields: None,
                },
            }],
        },
        &|| true,
    );
    session.handle(TransportCommand::Send, &|| true);
    assert!(matches!(
        events.lock().unwrap().last(),
        Some(TransportEvent::SendFailed {
            kind: ErrorKind::Permission,
            ..
        })
    ));
    assert!(root.folder(&key).list().unwrap().sizes.is_empty());
}

pub(crate) fn folder_factory(
    path: PathBuf,
    key: &Key,
) -> Arc<dyn crate::sync::transport::TransportFactory> {
    use crate::sync::transport::{EventSink, SyncTransport, TransportFactory};
    use zeroize::Zeroizing;
    struct Fixture(PathBuf, Zeroizing<String>);
    impl TransportFactory for Fixture {
        fn environment(&self) -> std::result::Result<String, String> {
            Ok(ENVIRONMENT.to_owned())
        }
        fn create(&self, sink: EventSink) -> Box<dyn SyncTransport + Send> {
            let code = self.1.clone();
            let path = self.0.clone();
            worker::spawn(Key::parse(&code).unwrap().id(), sink, move || {
                let key = Key::parse(&code)?;
                let store = folder::Folder::new(&path, &key.id())?;
                Ok((key, Box::new(store)))
            })
        }
    }
    Arc::new(Fixture(path, key.code()))
}

/// Only synthetic symbols and a fresh throwaway key. The same sealed files
/// pass through Android instrumentation and back into the desktop decoder.
#[test]
#[ignore = "manual cross-device interoperability with the Android instrumentation test"]
fn android_workspace_fixture() {
    let Some(base) = std::env::var_os("LC_TEST_WORKSPACE").map(PathBuf::from) else {
        return;
    };
    assert!(base.is_absolute());
    if !base.exists() {
        fs::create_dir(&base).unwrap();
        let key = Key::generate().unwrap();
        let db = folder::Folder::new(&base, &key.id()).unwrap();
        let mut journal = Journal::default();
        let mut list = watch(&["AMD", "SPY"]);
        list["entries"][0]["Instrument"]["id"] = json!(1_820_012_345_678_901_023u64);
        list["entries"][1]["Instrument"]["instrument"]["source"] = json!("ibkr");
        list["created_at_ms"] = json!(1);
        list["updated_at_ms"] = json!(2);
        list["display"] = json!({});
        let mut second = watch(&["TSLA"]);
        second["id"] = json!(82);
        second["is_favorites"] = json!(false);
        second["name"] = json!("Research");
        second["created_at_ms"] = json!(1);
        second["updated_at_ms"] = json!(2);
        second["display"] = json!({});
        use local_charts_market_core::{DataSource, Timeframe, market::session::SessionMode};
        let layout = json!({
            "id": 71, "name": "Desk", "timeframe": Timeframe::DAY_1, "created_at_ms": 1,
            "charts": [
                {"id": 12, "symbol": "SPY", "source": DataSource::Ibkr},
                {"id": 13, "symbol": "AMD", "source": DataSource::Yahoo,
                 "timeframe": Timeframe::HOUR_1, "session": SessionMode::Extended},
                {"id": 14, "symbol": "ETHUSDT", "source": DataSource::Binance,
                 "timeframe": "15m"}
            ]
        });
        let changes = vec![
            edit(&journal, "layout.71", "desktop", 1, Some(&layout)),
            edit(&journal, FAVORITES, "desktop", 1, Some(&list)),
            edit(&journal, "watchlist.82", "desktop", 1, Some(&second)),
        ];
        journal.append(&key, &db, changes).unwrap();
        fs::write(base.join("test.code"), key.code().as_bytes()).unwrap();
        return;
    }
    let key = Key::parse(&fs::read_to_string(base.join("test.code")).unwrap()).unwrap();
    let db = folder::Folder::new(&base, &key.id()).unwrap();
    let journal = read(&key, &db);
    let names = entries(&journal);
    assert_eq!(names, vec!["AMD", "ETHUSDT", "SPY"]);
    let layout = journal
        .current(&RecordName::parse("layout.71").unwrap())
        .unwrap()
        .unwrap();
    let layout: Value = serde_json::from_slice(&from_wire(layout.payload).unwrap()).unwrap();
    assert_eq!(layout["charts"][1]["session"], "Extended");
    assert_eq!(layout["charts"][0]["source"], "ibkr");
    let list = journal
        .current(&RecordName::parse(FAVORITES).unwrap())
        .unwrap()
        .unwrap();
    let data = from_wire(list.payload).unwrap();
    assert!(crate::store::sync::row_decodes(
        "watchlist",
        std::str::from_utf8(&data).unwrap()
    ));
    let parsed: Value = serde_json::from_slice(&data).unwrap();
    assert_eq!(
        parsed["entries"][0]["Instrument"]["id"],
        json!(1_820_012_345_678_901_023u64)
    );
    assert_eq!(
        parsed["entries"][1]["Instrument"]["instrument"]["source"],
        "ibkr"
    );
    assert_eq!(
        parsed["entries"][2]["Instrument"]["instrument"]["source"],
        "binance"
    );
    assert_eq!(journal.parents("watchlist.82").len(), 1);
}

/// A layout deleted here while it was edited there comes back with the drawings that went with
/// it, on every device and in any order of arrival, and not with one deleted on purpose.
#[test]
fn a_layout_that_outlives_its_deletion_keeps_its_drawings() {
    let key = Key::generate().unwrap();
    let root = Scratch::new();
    let store = root.folder(&key);
    let layout = |symbol: &str| json!({"id":1,"name":"Desk","charts":[{"id":2,"symbol":symbol}]});
    let line = |price: f64| json!({"TrendLine": {"id": 7, "a": {"time_ms": 1, "price": price}, "b": {"time_ms": 2, "price": price}}});
    let (kept, erased) = ("layoutdrawing.1.2.7", "layoutdrawing.1.2.8");
    let mut a = Journal::default();
    let start = vec![
        edit(&a, "layout.1", "A", 1, Some(&layout("AMD"))),
        edit(&a, kept, "A", 1, Some(&line(10.0))),
        edit(&a, erased, "A", 1, Some(&line(20.0))),
    ];
    a.append(&key, &store, start).unwrap();
    let erase = vec![edit(&a, erased, "A", 2, None)];
    a.append(&key, &store, erase).unwrap();
    let mut b = read(&key, &store);
    let names = |update: &super::journal::Update| {
        let mut names: Vec<_> = update.records.iter().map(|r| r.name.clone()).collect();
        names.sort();
        names
    };

    let gone = vec![
        edit(&a, "layout.1", "A", 2, None),
        edit(&a, kept, "A", 2, None),
    ];
    a.append(&key, &store, gone).unwrap();
    // Deleted by all who know of it, until the edit made meanwhile arrives.
    let deleted = read(&key, &store).diff(&BTreeSet::new()).unwrap();
    assert!(deleted.records.is_empty());
    let change = vec![edit(&b, "layout.1", "B", 2, Some(&layout("NVDA")))];
    b.append(&key, &store, change).unwrap();

    let all = read(&key, &store);
    for seen in [BTreeSet::new(), deleted.cursor] {
        let update = all.diff(&seen).unwrap();
        assert_eq!(names(&update), ["layout.1", kept]);
        assert!(!update.deletions.contains(&kept.to_owned()));
    }
    assert!(
        all.current(&RecordName::parse(erased).unwrap())
            .unwrap()
            .is_none()
    );

    // Deleting it again, now knowing of the edit, removes both.
    let mut c = all;
    let gone = vec![
        edit(&c, "layout.1", "A", 3, None),
        edit(&c, kept, "A", 3, None),
    ];
    c.append(&key, &store, gone).unwrap();
    let last = read(&key, &store).diff(&BTreeSet::new()).unwrap();
    assert!(last.records.is_empty());
}
