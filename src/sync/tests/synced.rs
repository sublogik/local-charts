//! Drawings shared between charts across two Macs: the real core and apply layer.

use super::apply::{layout_of, outbox_len, pair, rows, settle};
use super::core::{Mac, Raw, raw};
use crate::model::drawings::synced::{FIRST_ID, Scope, SyncedDrawing};
use crate::model::{Anchor, Drawing, Tool};
use crate::store::sync::OutboxState;

pub(super) fn shared(n: u64, scope: Scope, price: f64) -> SyncedDrawing {
    let id = FIRST_ID + n;
    let anchors = [(0, price), (10, price + 1.0)].map(|(time_ms, price)| Anchor { time_ms, price });
    SyncedDrawing {
        id,
        scope,
        market: "BINANCE:BTCUSDT".into(),
        z: n as i64,
        drawing: Drawing::build(
            Tool::Rectangle,
            id,
            &anchors,
            Tool::Rectangle.default_style(),
        )
        .expect("rectangle"),
    }
}

pub(super) fn put(mac: &Mac, drawings: &[SyncedDrawing]) {
    mac.store
        .lock()
        .unwrap()
        .put_synced_drawings(drawings)
        .unwrap();
}

pub(super) fn remove(mac: &Mac, drawings: &[SyncedDrawing]) {
    let ids: Vec<u64> = drawings.iter().map(|d| d.id).collect();
    mac.store
        .lock()
        .unwrap()
        .remove_synced_drawings(&ids)
        .unwrap();
}

/// What a Mac holds, in id order.
pub(super) fn held(mac: &Mac) -> Vec<SyncedDrawing> {
    let mut drawings = mac.store.lock().unwrap().synced_drawings().unwrap();
    drawings.sort_by_key(|d| d.id);
    drawings
}

fn put_layouts(mac: &Mac, layouts: &[Raw]) {
    let views: Vec<crate::model::SavedView> = layouts
        .iter()
        .map(|layout| serde_json::from_value(layout.0.clone()).unwrap())
        .collect();
    mac.store
        .lock()
        .unwrap()
        .replace_saved_views(&views)
        .unwrap();
}

fn started() -> (crate::sync::transport::mock::MockCloud, Mac, Mac) {
    let (cloud, mut a, mut b) = pair();
    a.core.start();
    b.core.start();
    (cloud, a, b)
}

#[test]
fn lane_d4_40_accepted_layout_rename_keeps_its_shared_drawing() {
    let (cloud, mut a, mut b) = started();
    put_layouts(&a, &[layout_of(7, "Seven", &[])]);
    let drawing = shared(1, Scope::Layout(7), 10.0);
    put(&a, std::slice::from_ref(&drawing));
    settle(&mut a, &mut b);
    put_layouts(&b, &[layout_of(7, "Renamed here", &[])]);
    assert_eq!(held(&b), std::slice::from_ref(&drawing));
    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "INSERT INTO saved_view (id, position, payload) VALUES ('999', 1, '{\"future\":true}')",
        )
        .unwrap();
    cloud.delete_from_elsewhere("layout.7", "Mac A");
    cloud.delete_from_elsewhere(&format!("syncdrawing.{}", drawing.id), "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    assert!(
        cloud.record("layout.7").is_some(),
        "the rename was accepted"
    );
    b.store
        .lock()
        .unwrap()
        .execute_raw("DELETE FROM saved_view WHERE id = '999'")
        .unwrap();
    b.apply_to_store(&crate::sync::engine::core::RemoteBatch {
        id: 0,
        records: vec![],
        deletions: vec![],
    });
    assert_eq!(rows(&b, "saved_view").len(), 1);
    assert_eq!(held(&b), [drawing]);
}

#[test]
fn shared_drawings_travel_change_and_go() {
    let (_cloud, mut a, mut b) = started();
    let global = shared(1, Scope::Global, 10.0);
    let mut local = shared(2, Scope::Layout(7), 20.0);
    put(&a, &[global.clone(), local.clone()]);
    settle(&mut a, &mut b);
    assert_eq!(held(&b), [global.clone(), local.clone()]);
    assert_eq!(outbox_len(&a) + outbox_len(&b), 0, "nothing echoes back");

    local.drawing = shared(2, Scope::Layout(7), 25.0).drawing;
    put(&b, std::slice::from_ref(&local));
    settle(&mut a, &mut b);
    assert_eq!(held(&a), [global.clone(), local.clone()]);

    remove(&a, std::slice::from_ref(&global));
    settle(&mut a, &mut b);
    assert_eq!(held(&b), [local]);
    assert_eq!(outbox_len(&a) + outbox_len(&b), 0);
}

#[test]
fn an_edit_beats_a_delete() {
    let (_cloud, mut a, mut b) = started();
    let mut drawing = shared(1, Scope::Global, 10.0);
    put(&a, std::slice::from_ref(&drawing));
    settle(&mut a, &mut b);

    remove(&a, std::slice::from_ref(&drawing));
    drawing.z = 9;
    put(&b, std::slice::from_ref(&drawing));
    settle(&mut a, &mut b);

    assert_eq!(held(&a), std::slice::from_ref(&drawing));
    assert_eq!(held(&b), [drawing]);
}

#[test]
fn removing_many_shared_drawings_is_not_held_back() {
    let (cloud, mut a, mut b) = started();
    let drawings: Vec<_> = (1..=20).map(|n| shared(n, Scope::Global, 10.0)).collect();
    put(&a, &drawings);
    settle(&mut a, &mut b);

    remove(&a, &drawings);
    settle(&mut a, &mut b);

    assert!(held(&b).is_empty());
    assert!(cloud.names().is_empty(), "{:?}", cloud.names());
}

#[test]
fn deleting_a_layout_takes_what_was_shared_within_it_and_no_more() {
    let (_cloud, mut a, mut b) = started();
    put_layouts(
        &a,
        &[layout_of(7, "Seven", &[]), layout_of(8, "Eight", &[])],
    );
    let global = shared(1, Scope::Global, 10.0);
    let other = shared(2, Scope::Layout(8), 20.0);
    put(
        &a,
        &[
            global.clone(),
            shared(3, Scope::Layout(7), 30.0),
            other.clone(),
        ],
    );
    settle(&mut a, &mut b);
    assert_eq!(held(&b).len(), 3);

    put_layouts(&a, &[layout_of(8, "Eight", &[])]);
    assert_eq!(held(&a), [global.clone(), other.clone()]);
    settle(&mut a, &mut b);

    assert_eq!(rows(&b, "saved_view").len(), 1);
    assert_eq!(held(&b), [global, other]);
    assert_eq!(outbox_len(&a) + outbox_len(&b), 0);
}

#[test]
fn a_held_mass_delete_of_layouts_holds_their_shared_drawings_too() {
    let (_cloud, mut a, mut b) = started();
    let layouts: Vec<Raw> = (1..=6).map(|id| layout_of(id, "L", &[])).collect();
    put_layouts(&a, &layouts);
    put(&a, &[shared(1, Scope::Layout(3), 10.0)]);
    settle(&mut a, &mut b);

    put_layouts(&a, &[]);

    let outbox = a.outbox();
    assert_eq!(outbox.len(), 7);
    assert!(
        outbox.iter().all(|row| row.state == OutboxState::Held),
        "{outbox:?}"
    );
    settle(&mut a, &mut b);
    assert_eq!(held(&b).len(), 1);
}

#[test]
fn a_conflict_copy_includes_shared_rows_from_the_same_batch_and_rolls_back_with_them() {
    use super::apply::{layout, put_layouts};
    use crate::sync::engine::apply::{ApplyCtx, apply_batch};
    use crate::sync::engine::core::{RemoteBatch, RemoteRecord};
    use crate::sync::record::policy::EntityKind;
    use crate::sync::record::{RecordName, SCHEMA_VERSION, SyncRecord};
    use serde_json::{Value, json};
    let (_cloud, a, _b) = started();
    put_layouts(&a, &[layout(10, "Main", &[(1, "BTC", &[])])]);
    let other = layout(10, "Main", &[(2, "SOL", &[])]);
    let layout =
        crate::sync::record::project::project_row("saved_view", "10", &other.0.to_string())
            .remove(0);
    let row = shared(72, Scope::Layout(10), 52.0);
    let mut future = serde_json::to_value(&row).unwrap();
    future["drawing"]["Shape"]["since"] = json!(9999);
    future["drawing"]["Shape"]["newField"] = json!({"a": 1});
    let remote = |kind, id: &str, value: Value| RemoteRecord {
        record: SyncRecord {
            name: RecordName::new(kind, id).unwrap(),
            schema_version: SCHEMA_VERSION,
            revision: 50,
            origin_device: "Z".into(),
            modified_ms: 9,
            server_modified_ms: None,
            payload: serde_json::to_vec(&value).unwrap(),
        },
        value,
        system_fields: vec![1],
    };
    let batch = RemoteBatch {
        id: 33,
        records: vec![
            remote(
                EntityKind::Layout,
                "10",
                serde_json::from_slice(&layout.payload).unwrap(),
            ),
            remote(
                EntityKind::SyncedDrawing,
                &row.id.to_string(),
                future.clone(),
            ),
        ],
        deletions: Vec::new(),
    };
    let store = a.store.lock().unwrap();
    let state = store.sync_state().unwrap().unwrap();
    let ctx = ApplyCtx {
        device_id: state.device_id,
        device_name: state.device_name,
        now_ms: 10,
        date: "2026-10-20".into(),
    };
    let apply = || {
        apply_batch(
            &store,
            &mut crate::sync::record::scripts::NoScripts,
            &batch,
            &ctx,
        )
    };
    store
        .execute_raw(
            "CREATE TRIGGER fail_copy BEFORE INSERT ON synced_drawing
        WHEN (SELECT count(*) FROM synced_drawing) > 0 BEGIN SELECT RAISE(ABORT,'full'); END",
        )
        .unwrap();
    assert!(
        apply().is_err(),
        "a second drawing must be written with the copy"
    );
    assert!(store.synced_drawings().unwrap().is_empty());
    assert!(store.conflicts().unwrap().is_empty());
    assert_eq!(store.saved_views().len(), 1);
    store.execute_raw("DROP TRIGGER fail_copy").unwrap();
    assert_eq!(apply().unwrap().conflicts, 1);
    let copy = store
        .saved_views()
        .into_iter()
        .find(|v| v.id != 10)
        .unwrap();
    let rows = store.synced_drawings().unwrap();
    assert_eq!(rows.len(), 2);
    let copied = rows
        .iter()
        .find(|d| d.scope == Scope::Layout(copy.id))
        .unwrap();
    assert!(copied.is_sound());
    assert_ne!(copied.id, row.id);
    future["scope"]["layout"] = json!(copy.id);
    future["id"] = json!(copied.id);
    future["drawing"]["Shape"]["id"] = json!(copied.id);
    assert_eq!(serde_json::to_value(copied).unwrap(), future);
    assert!(
        store
            .outbox_entry(EntityKind::SyncedDrawing, &copied.id.to_string())
            .unwrap()
            .is_some()
    );
    assert_eq!(apply().unwrap().conflicts, 0, "replaying is idempotent");
    assert_eq!(store.synced_drawings().unwrap().len(), 2);
}

#[test]
fn a_record_this_version_cannot_show_is_kept_aside() {
    let (cloud, mut a, mut b) = started();
    let row = shared(1, Scope::Global, 10.0);
    let mut value = serde_json::to_value(&row).unwrap();
    value["scope"] = serde_json::json!({"folder": 3});
    let name = format!("syncdrawing.{}", row.id);
    cloud.put_from_elsewhere(raw(&name, &value, 1, 1, "other"), "other");

    settle(&mut a, &mut b);

    assert!(held(&b).is_empty());
    let kept = b.store.lock().unwrap().inbox().unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].record_name, name);
}

#[test]
fn unsound_synced_drawing_cannot_replace_a_recreated_cloud_drawing() {
    let (cloud, mut a, mut b) = started();
    let row = shared(1, Scope::Global, 10.0);
    put(&a, std::slice::from_ref(&row));
    settle(&mut a, &mut b);
    let name = format!("syncdrawing.{}", row.id);
    let original = cloud.record(&name).unwrap();

    b.store
        .lock()
        .unwrap()
        .execute_raw("UPDATE synced_drawing SET payload = json_set(payload, '$.market', '')")
        .unwrap();
    cloud.delete_from_elsewhere(&name, "Mac A");
    b.core.poll();
    b.run();
    assert_eq!(
        b.store.lock().unwrap().inbox().unwrap()[0].reason,
        "delete_pending"
    );

    cloud.put_from_elsewhere(original.clone(), "Mac A");
    b.core.poll();
    b.run();
    assert_eq!(
        b.store.lock().unwrap().inbox().unwrap()[0].reason,
        "local_unreadable",
        "recreated drawing must be held as local_unreadable instead of dropped"
    );

    for _ in 0..3 {
        b.advance(1_000);
        b.core.request_sync();
        b.run();
    }
    let restored = cloud
        .record(&name)
        .expect("Sync Now removed the recreated drawing");
    assert_eq!(
        restored.payload, original.payload,
        "Sync Now overwrote the recreated drawing with an unsound local row"
    );
    assert!(
        b.outbox().is_empty(),
        "unsound drawing must not remain queued"
    );
}

#[test]
fn queued_upsert_for_unsound_synced_drawing_does_not_overwrite_cloud_record() {
    let (cloud, mut a, mut b) = started();
    let mut row = shared(1, Scope::Global, 10.0);
    put(&a, std::slice::from_ref(&row));
    settle(&mut a, &mut b);
    let name = format!("syncdrawing.{}", row.id);
    let original = cloud.record(&name).unwrap();

    row.z = 99;
    put(&b, std::slice::from_ref(&row));
    assert!(!b.outbox().is_empty());

    b.store
        .lock()
        .unwrap()
        .execute_raw("UPDATE synced_drawing SET payload = json_set(payload, '$.market', '')")
        .unwrap();
    for _ in 0..3 {
        b.advance(1_000);
        b.core.request_sync();
        b.run();
    }
    let current = cloud
        .record(&name)
        .expect("unsound local drawing must not delete cloud record");
    assert_eq!(
        current.payload, original.payload,
        "queued upsert for unsound drawing must not overwrite cloud record"
    );
    assert!(
        b.outbox().is_empty(),
        "stale upsert for unsound drawing must not remain queued"
    );
}
