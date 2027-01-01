//! The real engine and three independent client stores, with the PC taking
//! exactly the same path as the others. All clocks and connections are local.

use super::apply::{outbox_len, put, rows, settle, symbols, watchlist};
use super::away::approve;
use super::core::{Mac, mac};
use crate::sync::engine::core::Phase;
use crate::sync::hub::{Device, Hub};
use crate::sync::transport::ErrorKind;
use crate::sync::transport::mock::{Fault, MockCloud};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
use std::time::Instant;

fn computer(cloud: &MockCloud, name: &str) -> Mac {
    let mut device = mac(cloud, name, "acct", Some("acct"));
    device.apply = true;
    device.start();
    device
}

fn sync(device: &mut Mac) {
    device.core.request_sync();
    device.run();
}

#[test]
fn absence_requires_review_in_the_engine_before_applying_or_sending_anything() {
    let time = Arc::new(AtomicI64::new(10_000));
    let clock = time.clone();
    let hub = Hub::memory(move || clock.load(Ordering::Relaxed));
    let cloud = MockCloud::direct(hub);
    let mut pc = computer(&cloud, "PC");
    let mut b = computer(&cloud, "away");
    pc.lists(&[(1, "delete me")]);
    settle(&mut pc, &mut b);
    b.lists(&[(1, "delete me"), (2, "only here")]);
    pc.lists(&[(3, "new since")]);
    sync(&mut pc);
    sync(&mut pc);
    assert_eq!(cloud.names(), ["watchlist.3"]);
    time.fetch_add(181 * 86_400_000, Ordering::Relaxed);
    sync(&mut b);
    assert_eq!(b.phase(), Phase::AwaitingJoin);
    assert_eq!(b.lists_len(), 2);
    assert_eq!(cloud.names(), ["watchlist.3"]);
    for _ in 0..2 {
        b.relaunch(&cloud, "away");
        b.start();
        assert_eq!(b.phase(), Phase::AwaitingJoin);
        let local = rows(&b, "watchlist");
        assert!(local.iter().any(|r| r["id"] == 1));
        assert!(local.iter().any(|r| r["id"] == 2));
        assert_eq!(cloud.names(), ["watchlist.3"]);
    }
    approve(&mut b);
    sync(&mut pc);
    if pc.phase() == Phase::AwaitingJoin {
        approve(&mut pc);
    }
    settle(&mut b, &mut pc);
    for device in [&pc, &b] {
        let docs = rows(device, "watchlist");
        assert_eq!(docs.len(), 2, "{docs:?}");
        assert!(docs.iter().any(|r| r["name"] == "only here"));
        assert!(docs.iter().any(|r| r["name"] == "new since"));
        assert_eq!(outbox_len(device), 0);
    }
    assert_eq!(cloud.names(), ["watchlist.2", "watchlist.3"]);
}

#[test]
fn a_dropped_or_unapplied_listing_never_retires_a_deletion() {
    let hub = Hub::memory(crate::clock::now_ms);
    let cloud = MockCloud::direct(hub.clone());
    let mut pc = computer(&cloud, "PC");
    let mut b = computer(&cloud, "B");
    pc.lists(&[(1, "one")]);
    settle(&mut pc, &mut b);
    pc.lists(&[]);
    for _ in 0..4 {
        sync(&mut pc);
    }
    let before = b
        .store
        .lock()
        .unwrap()
        .sync_state()
        .unwrap()
        .unwrap()
        .engine_state;
    cloud.inject(Fault::Fetch(ErrorKind::Network));
    sync(&mut b);
    b.hold_applies = true;
    sync(&mut b);
    assert!(b.batches.iter().any(|batch| !batch.deletions.is_empty()));
    assert_eq!(b.lists_len(), 1);
    assert_eq!(
        b.store
            .lock()
            .unwrap()
            .sync_state()
            .unwrap()
            .unwrap()
            .engine_state,
        before
    );
    let observer = hub.pair("PC", Device::Computer).unwrap();
    let snapshot = observer.fetch(None).unwrap();
    assert_eq!(snapshot.rows.len(), 1);
    assert!(snapshot.rows[0].value.is_none());
    // Kill before the host applied it. The same deletion has to come again.
    b.hold_applies = false;
    b.relaunch(&cloud, "B");
    b.start();
    settle(&mut pc, &mut b);
    assert_eq!(b.lists_len(), 0);
    assert!(observer.fetch(None).unwrap().rows.is_empty());
}

#[test]
fn every_cut_between_fetch_and_save_notifications_recovers_without_a_second_copy() {
    for cut in 0..=8 {
        let cloud = MockCloud::direct(Hub::memory(crate::clock::now_ms));
        let [mut a, mut b, mut c] = ["PC", "B", "C"].map(|name| computer(&cloud, name));
        let original = watchlist(1, "one", &[(2, "BTC")], false);
        put(&a, &[original]);
        settle(&mut a, &mut b);
        settle(&mut b, &mut c);
        // Each editor's wall clock tells a different story.
        a.advance(4 * 86_400_000);
        b.advance(-2 * 86_400_000);
        put(&a, &[watchlist(1, "one", &[(2, "BTC"), (3, "ETH")], false)]);
        put(
            &b,
            &[watchlist(1, "one", &[(2, "BTC"), (4, "DOGE")], false)],
        );
        cloud.inject(Fault::ReplyLost);
        sync(&mut a);
        b.sync_until_killed(cut);
        b.relaunch(&cloud, "B");
        b.start();
        for _ in 0..3 {
            for device in [&mut a, &mut b, &mut c] {
                device.advance(86_400_000);
                sync(device);
            }
        }
        settle(&mut a, &mut b);
        settle(&mut b, &mut c);
        for device in [&a, &b, &c] {
            let lists = rows(device, "watchlist");
            assert_eq!(lists.len(), 1, "cut {cut}: {lists:?}");
            let mut names = symbols(&lists[0]);
            names.sort();
            assert_eq!(names, ["BTC", "DOGE", "ETH"], "cut {cut}");
            assert_eq!(outbox_len(device), 0, "cut {cut}: {:?}", device.outbox());
        }
    }
}

#[test]
#[ignore]
fn edit_to_applied_on_another_device() {
    let cloud = MockCloud::direct(Hub::memory(crate::clock::now_ms));
    let mut a = computer(&cloud, "PC");
    let mut b = computer(&cloud, "B");
    let mut times = Vec::new();
    for i in 0..100 {
        let name = format!("sample {i}");
        let start = Instant::now();
        a.lists(&[(1, &name)]);
        sync(&mut a);
        sync(&mut b);
        times.push(start.elapsed());
        assert_eq!(rows(&b, "watchlist")[0]["name"], name);
    }
    times.sort();
    println!(
        "100 immediate syncs from edit to applied on peer: p50 {:?}, p95 {:?}",
        times[50], times[95]
    );
}

#[test]
fn the_worker_reports_every_start_and_rejects_bad_changes_without_stalling_good_ones() {
    use crate::sync::record::{RecordName, SyncRecord};
    use crate::sync::transport::{
        StagedChange, StagedOp, TransportCommand as Command, TransportEvent as Event,
        TransportFactory, hub::factory,
    };
    use std::sync::mpsc;
    use std::time::Duration;

    let hub = Hub::memory(crate::clock::now_ms);
    let cloud = MockCloud::direct(hub.clone());
    let a = mac(&cloud, "PC", "acct", Some("acct"));
    let factory = factory(hub.pair("PC", Device::Computer).unwrap(), a.store.clone()).unwrap();
    assert_eq!(
        factory.environment().unwrap(),
        crate::sync::hub::ENVIRONMENT
    );
    let (tx, rx) = mpsc::channel();
    let mut worker = factory.create(Arc::new(move |event| {
        let _ = tx.send(event);
    }));
    let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let start = Command::Start {
        zone: "fixture".into(),
        engine_state: None,
    };
    for _ in 0..20 {
        worker.send(start.clone());
    }
    for _ in 0..20 {
        assert_eq!(next(), Event::Ready);
    }
    worker.send(Command::AccountCheck);
    assert!(matches!(next(), Event::Account(_)));
    worker.send(Command::Fetch { id: 7 });
    assert!(
        matches!(next(),Event::Fetched{records,..} if records.len()==1 && records[0].name=="setting.sync.dataset")
    );
    let Event::State(state) = next() else {
        panic!("missing cursor")
    };
    assert!(matches!(next(), Event::StorageUse { percent: 0 }));
    assert_eq!(next(), Event::FetchComplete { id: 7 });
    let saved = || {
        a.store
            .lock()
            .unwrap()
            .save_engine_state(Some(&state), Some("acct"), 1)
            .unwrap()
    };
    let item = |id: i64| {
        let name = RecordName::parse(&format!("watchlist.{id}")).unwrap();
        StagedChange {
            name: name.clone(),
            outbox_seq: id,
            op: StagedOp::Save {
                record: SyncRecord {
                    name,
                    schema_version: 1,
                    revision: 1,
                    modified_ms: 1,
                    server_modified_ms: None,
                    origin_device: "PC".into(),
                    payload: serde_json::json!({"id":id,"entries":[],"name":"list"})
                        .to_string()
                        .into_bytes(),
                },
                system_fields: None,
            },
        }
    };
    let stage = |account: &str, changes| Command::Stage {
        account_hash: account.into(),
        changes,
    };
    worker.send(stage("different", vec![item(1)]));
    worker.send(Command::Send);
    assert!(matches!(
        next(),
        Event::SendFailed {
            kind: ErrorKind::Permission,
            ..
        }
    ));
    assert!(cloud.records().is_empty());
    worker.send(stage("acct", vec![item(1)]));
    worker.send(Command::Send);
    assert!(matches!(next(), Event::SendFailed { .. }));
    assert!(cloud.records().is_empty());
    // A failed local checkpoint write must not strand this connection.
    // Ask again before saving. The full listing must still be available.
    worker.send(Command::Fetch { id: 10 });
    assert!(matches!(next(), Event::Fetched { .. }));
    assert_eq!(next(), Event::State(state.clone()));
    assert_eq!(next(), Event::StorageUse { percent: 0 });
    assert_eq!(next(), Event::FetchComplete { id: 10 });
    saved();
    worker.send(Command::Fetch { id: 9 });
    assert_eq!(next(), Event::StorageUse { percent: 0 });
    assert_eq!(next(), Event::FetchComplete { id: 9 });
    let mut big = item(2);
    if let StagedOp::Save { record, .. } = &mut big.op {
        record
            .payload
            .resize(crate::sync::hub::RECORD_BYTES + 1, b' ');
    }
    let mut forbidden = item(3);
    forbidden.name = RecordName::parse("portfolio.3").unwrap();
    if let StagedOp::Save { record, .. } = &mut forbidden.op {
        record.name = forbidden.name.clone();
    }
    worker.send(stage("acct", vec![big, item(1), forbidden]));
    worker.send(Command::Send);
    let Event::Sent { saved, failed, .. } = next() else {
        panic!("missing local result")
    };
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].outbox_seq, 1);
    assert_eq!(worker.server_modified(&saved[0].system_fields), Some(1));
    assert_eq!(failed.len(), 2);
    assert!(
        failed
            .iter()
            .any(|e| e.outbox_seq == 2 && e.kind == ErrorKind::TooLarge)
    );
    assert!(
        failed
            .iter()
            .any(|e| e.outbox_seq == 3 && e.kind == ErrorKind::Permission)
    );
    assert_eq!(cloud.names(), ["watchlist.1"]);
    // SyncCore requests a fetch and stages due edits in the same turn.
    // Existing edits can go before the new State event reaches the store.
    worker.send(Command::Fetch { id: 11 });
    assert!(matches!(next(), Event::Fetched { .. }));
    assert!(matches!(next(), Event::State(_)));
    assert!(matches!(next(), Event::StorageUse { .. }));
    assert_eq!(next(), Event::FetchComplete { id: 11 });
    worker.send(stage("acct", vec![item(4)]));
    worker.send(Command::Send);
    assert!(
        matches!(next(), Event::Sent { saved, .. } if saved.len()==1 && saved[0].outbox_seq==4)
    );
    // That send has not confirmed the listing. Both changes arrive again.
    worker.send(Command::Fetch { id: 12 });
    assert!(matches!(next(), Event::Fetched { records, .. } if records.len()==2));
    assert!(matches!(next(), Event::State(_)));
    assert!(matches!(next(), Event::StorageUse { .. }));
    assert_eq!(next(), Event::FetchComplete { id: 12 });
    // An interrupted reply makes the same save reappear alongside a new
    // one, with a new outbox sequence. Neither duplicate advances the head.
    let mut again = item(4);
    again.outbox_seq = 14;
    worker.send(stage("acct", vec![item(1), item(2), again]));
    worker.send(Command::Send);
    let Event::Sent { saved, failed, .. } = next() else {
        panic!()
    };
    assert!(failed.is_empty());
    let mut versions: Vec<_> = saved
        .iter()
        .map(|row| {
            (
                row.outbox_seq,
                worker.server_modified(&row.system_fields).unwrap(),
            )
        })
        .collect();
    versions.sort();
    assert_eq!(versions, [(1, 1), (2, 3), (14, 2)]);
    // Another writer's different revision is still a real conflict.
    let mut different = item(2);
    if let StagedOp::Save { record, .. } = &mut different.op {
        record.revision += 1;
    }
    worker.send(stage("acct", vec![item(1), different, item(3)]));
    worker.send(Command::Send);
    let Event::Sent { saved, failed, .. } = next() else {
        panic!()
    };
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].outbox_seq, 1);
    assert_eq!(failed.len(), 2);
    assert!(
        failed
            .iter()
            .any(|f| f.outbox_seq == 2 && f.kind == ErrorKind::ServerRecordChanged)
    );
    assert!(
        failed
            .iter()
            .any(|f| f.outbox_seq == 3 && f.kind == ErrorKind::BatchFailed)
    );
    worker.send(Command::DeleteZone);
    assert!(matches!(
        next(),
        Event::Error {
            kind: ErrorKind::Permission,
            ..
        }
    ));
    assert_eq!(cloud.names(), ["watchlist.1", "watchlist.2", "watchlist.4"]);
    hub.remove("PC").unwrap();
    worker.send(Command::Fetch { id: 8 });
    assert!(matches!(
        next(),
        Event::FetchFailed {
            id: 8,
            kind: ErrorKind::Permission,
            ..
        }
    ));
}

#[test]
fn a_picture_and_its_content_hash_survive_a_lost_answer_and_restart() {
    let cloud = MockCloud::direct(Hub::memory(crate::clock::now_ms));
    let mut a = computer(&cloud, "PC");
    let mut b = computer(&cloud, "B");
    let picture = super::asset::picture(12);
    assert!(a.store.lock().unwrap().put_asset(&picture).unwrap());
    cloud.inject(Fault::ReplyLost);
    sync(&mut a);
    assert_eq!(cloud.names().len(), 1);
    a.relaunch(&cloud, "PC");
    a.start();
    a.advance(10_000);
    settle(&mut a, &mut b);
    let local = b.store.lock().unwrap().asset(&picture.id).unwrap();
    assert_eq!(local.as_ref(), Some(&picture));
    assert_eq!(cloud.names(), [format!("drawingasset.{}", picture.id)]);
    assert_eq!(outbox_len(&a) + outbox_len(&b), 0);
}

#[test]
fn a_newer_list_survives_an_old_clients_pending_deletion_and_restart() {
    use crate::sync::hub::{Change, Outcome, Push};
    use crate::sync::record::SCHEMA_VERSION;

    let hub = Hub::memory(crate::clock::now_ms);
    let cloud = MockCloud::direct(hub.clone());
    let mut pc = computer(&cloud, "PC");
    let mut laptop = computer(&cloud, "laptop");
    pc.lists(&[(41, "old")]);
    settle(&mut pc, &mut laptop);
    laptop.lists(&[]);
    assert_eq!(outbox_len(&laptop), 1);

    let future = hub.pair("updated", Device::Computer).unwrap();
    let mut listing = future.fetch(None).unwrap();
    future.acknowledge(listing.cursor).unwrap();
    let old = listing.rows.pop().unwrap();
    let mut value = old.value.unwrap();
    value.schema = SCHEMA_VERSION + 1;
    value.origin = "updated".into();
    value.revision += 1;
    value.payload = br#"{ "different_list_format" : [1,2,3] }"#.to_vec();
    let request = Push::new(
        listing.turn,
        vec![Change {
            name: old.name,
            expected: Some(old.tag),
            value: Some(value.clone()),
        }],
    )
    .unwrap();
    let Outcome::Committed(tag) = future.push(&request).unwrap().outcome else {
        panic!("newer edit was refused")
    };

    // The fetch and the stale deletion can meet on the way. This version
    // cannot apply the edit but must keep it, including its original bytes.
    for _ in 0..2 {
        sync(&mut laptop);
        let held = laptop.store.lock().unwrap().inbox().unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].payload, value.payload);
        assert_eq!(held[0].schema_version, value.schema);
        assert_eq!(held[0].system_fields.as_ref(), Some(&tag.bytes()));
        assert_eq!(outbox_len(&laptop), 0);
        laptop.relaunch(&cloud, "laptop");
        laptop.start();
    }
    laptop.lists(&[(42, "another list")]);
    settle(&mut laptop, &mut pc);
    let records = future.fetch(None).unwrap().rows;
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].tag, tag);
    assert_eq!(records[0].value.as_ref(), Some(&value));
    assert_eq!(records[1].name, "watchlist.42");
    assert_eq!(outbox_len(&laptop), 0);
}

#[test]
fn replacing_the_worker_during_delivery_discards_old_checkpoints_but_answers_every_start() {
    use crate::sync::transport::{
        TransportCommand as Command, TransportEvent as Event, TransportFactory, hub::factory,
    };
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    let hub = Hub::memory(crate::clock::now_ms);
    let cloud = MockCloud::direct(hub.clone());
    let pc = mac(&cloud, "PC", "acct", Some("acct"));
    let factory = factory(hub.pair("PC", Device::Computer).unwrap(), pc.store.clone()).unwrap();
    let (tx, events) = mpsc::channel();
    let (go, pause) = mpsc::channel();
    let pause = Mutex::new(Some(pause));
    let timeout = Duration::from_secs(5);
    let mut worker = factory.create(Arc::new(move |event| {
        let first = matches!(event, Event::Fetched { .. });
        let _ = tx.send(event);
        if first && let Some(wait) = pause.lock().unwrap().take() {
            wait.recv_timeout(timeout).unwrap();
        }
    }));
    let next = || events.recv_timeout(timeout).unwrap();
    let start = Command::Start {
        zone: "fixture".into(),
        engine_state: None,
    };
    worker.send(start.clone());
    assert_eq!(next(), Event::Ready);
    worker.send(Command::Fetch { id: 1 });
    assert!(matches!(next(), Event::Fetched { .. }));
    // Stop right between the records and their checkpoint. Queue two
    // starts before the event sink lets the worker run again.
    worker.send(Command::Stop);
    worker.send(start.clone());
    worker.send(Command::Start {
        zone: "fixture".into(),
        engine_state: Some(vec![1, 2, 3]),
    });
    worker.send(Command::Fetch { id: 2 });
    go.send(()).unwrap();
    assert_eq!(next(), Event::Ready);
    assert_eq!(next(), Event::Ready);
    assert!(matches!(
        next(),
        Event::FetchFailed {
            id: 2,
            kind: ErrorKind::Permission,
            ..
        }
    ));
    worker.send(start);
    worker.send(Command::Fetch { id: 3 });
    assert_eq!(next(), Event::Ready);
    assert!(matches!(next(), Event::Fetched { .. }));
    assert!(matches!(next(), Event::State(_)));
    assert!(matches!(next(), Event::StorageUse { .. }));
    assert_eq!(next(), Event::FetchComplete { id: 3 });
}

// Reduced from the three-device run (48010). The first writer has both
// a drawing deletion and a new layout waiting. A lost upload response and
// another writer's deletion arrive between the fetch and the next send.
#[test]
fn a_new_layout_and_an_offline_drawing_deletion_do_not_keep_each_other_queued() {
    use super::apply::{drawings_of, layout, put_layouts};
    use super::synced::{held, put as share, remove, shared};
    use crate::model::drawings::synced::Scope;
    let cloud = MockCloud::direct(Hub::memory(crate::clock::now_ms));
    let [mut a, mut b, mut c] = ["PC", "B", "C"].map(|name| computer(&cloud, name));
    let desk = |id, title, second: bool| {
        let lines = [(id + 3, 1.0)];
        layout(
            id,
            title,
            &[
                (1, "BTC", &[(id + 2, 1.0)]),
                (2, "ETH", if second { &lines } else { &[] }),
            ],
        )
    };
    let converge = |devices: [&mut Mac; 3]| {
        let mut devices = devices;
        for _ in 0..10 {
            for device in &mut devices {
                device.store.lock().unwrap().release_held().unwrap();
                device.advance(3_600_000);
                sync(device);
                sync(device);
            }
        }
    };
    let first = desk(101, "one", true);
    let other = desk(105, "two", true);
    put_layouts(&a, &[first.clone(), other.clone()]);
    converge([&mut a, &mut b, &mut c]);
    let removed = desk(101, "one", false);
    put_layouts(&a, &[removed.clone(), other.clone()]);
    a.core.transport_mut().offline = true;
    cloud.inject(Fault::ReplyLost);
    let line = shared(9, Scope::Layout(105), 2.0);
    share(&b, std::slice::from_ref(&line));
    put_layouts(&a, &[removed, other.clone(), desk(109, "A", true)]);
    a.run();
    remove(&b, &[line]);
    put_layouts(&b, &[first, other, desk(113, "B", true)]);
    a.core.transport_mut().offline = false;
    converge([&mut a, &mut b, &mut c]);
    for device in [&a, &b, &c] {
        assert!(device.outbox().is_empty(), "{:?}", device.core.status());
        assert!(held(device).is_empty());
        let layouts = rows(device, "saved_view");
        assert_eq!(layouts.len(), 4);
        for id in [101, 105, 109, 113] {
            let layout = layouts.iter().find(|l| l["id"] == id).unwrap();
            assert_eq!(drawings_of(layout, 1), [(id + 2, 1.0)]);
            assert_eq!(drawings_of(layout, 2).len(), usize::from(id != 101));
        }
    }
}

#[test]
fn a_phone_listing_cannot_be_used_to_reconcile_a_desktop_profile() {
    let hub = Hub::memory(crate::clock::now_ms);
    let cloud = MockCloud::direct(hub.clone());
    let pc = computer(&cloud, "PC");
    pc.lists(&[(1, "unsent")]);
    let before = pc.outbox();
    assert_eq!(before.len(), 1);
    let phone = hub.pair("mobile", Device::Phone).unwrap();
    assert!(matches!(
        crate::sync::transport::hub::factory(phone, pc.store.clone()),
        Err(crate::sync::hub::Fault::Forbidden)
    ));
    assert_eq!(pc.outbox(), before);
    assert_eq!(rows(&pc, "watchlist")[0]["name"], "unsent");
}
