//! Exercise the real background workers with the PC and the laptop each
//! writing a disk profile. The PC uses that same file for the hub tables.

use super::{Hub, computer, disk};
use crate::store::{SharedStore, sync::RawDoc};
use crate::sync::engine::apply::{ApplyCtx, apply_batch};
use crate::sync::engine::core::{Effect, SyncCore};
use crate::sync::tests::FakeLibrary;
use crate::sync::transport::{
    SyncTransport, TransportEvent as Event, TransportFactory, hub::factory,
};
use local_charts_market_core::lock::lock;
use serde_json::json;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

struct Device {
    core: SyncCore<Box<dyn SyncTransport + Send>>,
    store: SharedStore,
    events: mpsc::Receiver<Event>,
}

impl Device {
    fn new(hub: &Hub, profile: &disk::Scratch, name: &str) -> Self {
        let store = Arc::new(Mutex::new(disk::joined(profile, name, hub.workspace())));
        let factory = factory(computer(hub, name), store.clone()).unwrap();
        let (tx, events) = mpsc::channel();
        let worker = factory.create(Arc::new(move |event| {
            let _ = tx.send(event);
        }));
        let core = SyncCore::new(store.clone(), worker, Box::new(crate::clock::now_ms));
        Self {
            core,
            store,
            events,
        }
    }

    fn edit(&self, name: &str) {
        lock(&self.store)
            .replace_documents(
                "watchlist",
                &[RawDoc(
                    json!({"id":1, "name":name, "entries":[], "is_favorites":false}),
                )],
            )
            .unwrap();
    }

    fn check(&self, name: &str) {
        let rows = lock(&self.store).raw_rows("watchlist").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["name"], name);
        assert!(lock(&self.store).outbox().unwrap().is_empty());
    }

    fn complete(&mut self, editing: bool) {
        let mut fetched = false;
        let mut sent = !editing;
        while !fetched || !sent {
            let event = self.events.recv_timeout(Duration::from_secs(10)).unwrap();
            match &event {
                Event::FetchComplete { .. } => fetched = true,
                Event::Sent { saved, failed, .. } => {
                    assert_eq!(saved.len(), 1, "{event:?}");
                    assert!(failed.is_empty());
                    sent = true;
                }
                Event::FetchFailed { .. } | Event::SendFailed { .. } | Event::Error { .. } => {
                    panic!("{event:?}")
                }
                _ => {}
            }
            let mut effects = self.core.handle(event);
            while let Some(effect) = effects.pop() {
                let Effect::RemoteChanges(batch) = effect else {
                    panic!("{effect:?}")
                };
                let state = lock(&self.store).sync_state().unwrap().unwrap();
                let ctx = ApplyCtx {
                    device_id: state.device_id,
                    device_name: state.device_name,
                    now_ms: crate::clock::now_ms(),
                    date: "2026-10-20".into(),
                };
                apply_batch(
                    &lock(&self.store),
                    &mut FakeLibrary::default(),
                    &batch,
                    &ctx,
                )
                .unwrap();
                self.core.remote_applied(batch.id);
                effects.extend(self.core.take_effects());
            }
        }
    }

    fn close(self) {
        drop(self.core);
        assert_eq!(
            self.events.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}

fn round_trips(count: usize) -> Vec<Duration> {
    let pc_dir = disk::Scratch::new();
    let laptop_dir = disk::Scratch::new();
    // As on a real PC, open the hub on an existing profile.
    drop(crate::store::Store::open(&pc_dir.path()).unwrap());
    let hub = Hub::open(&pc_dir.path()).unwrap();
    let mut pc = Device::new(&hub, &pc_dir, "PC");
    let mut laptop = Device::new(&hub, &laptop_dir, "laptop");
    pc.edit("before start");
    pc.core.start();
    pc.complete(true);
    laptop.core.start();
    laptop.complete(false);
    laptop.check("before start");

    let mut times = Vec::new();
    for i in 0..count {
        let name = format!("revision {i}");
        let start = Instant::now();
        pc.edit(&name);
        pc.core.request_sync();
        pc.complete(true);
        laptop.core.request_sync();
        laptop.complete(false);
        times.push(start.elapsed());
        laptop.check(&name);
        pc.check(&name);
    }
    laptop.close();
    pc.close();
    times
}

#[test]
fn workers_send_edits_from_before_the_first_listing_and_while_fetching() {
    round_trips(2);
}

#[test]
#[ignore]
fn disk_edit_to_applied_on_another_device() {
    let mut times = round_trips(100);
    times.sort();
    println!(
        "100 disk edits through both workers, edit to applied: p50 {:?}, p95 {:?}",
        times[50], times[95]
    );
}
