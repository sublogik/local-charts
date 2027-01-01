use super::*;
use crate::sync::record::policy::EntityKind;

#[test]
fn opening_a_book_of_drawings_borrows_plain_rows_and_grows_only_as_needed() {
    use std::borrow::Cow;
    let (drawings, _) = super::sample::drawings();
    let mut compressed = 0;
    let mut old = 0;
    let mut reserved = 0;
    let mut largest = 0;
    for drawing in drawings {
        let raw = value(json!(drawing));
        assert!(matches!(policy::unpack(&raw).unwrap(), Cow::Borrowed(_)));
        let packed = raw.clone().compact();
        let opened = policy::unpack(&packed).unwrap();
        assert_eq!(opened.as_ref(), raw.payload.as_slice());
        if let Cow::Owned(buffer) = opened {
            compressed += 1;
            old += RECORD_BYTES + 1;
            reserved += buffer.capacity();
            largest = largest.max(buffer.capacity());
        }
    }
    assert!(compressed > 0 && reserved < old);
    println!(
        "{compressed} compressed rows, sum of decode buffer capacities {reserved} bytes, previously {old}, largest {largest}"
    );
}

#[test]
fn compressing_local_documents_preserves_bytes_and_limits_after_expansion() {
    let name = policy::name("watchlist.1").unwrap();
    let raw = value(json!({"id":1,"name":"list","entries":[],"extra":"abcd".repeat(10_000)}));
    let packed = raw.clone().compact();
    assert!(packed.payload.len() < raw.payload.len());
    assert_eq!(policy::unpack(&packed).unwrap(), raw.payload);
    assert_eq!(
        policy::size(&name, Some(&packed)).unwrap(),
        policy::size(&name, Some(&raw)).unwrap()
    );
    assert_eq!(packed.clone().compact(), packed);
    let mut future = raw.clone();
    future.schema += 1;
    assert_eq!(future.clone().compact(), future);
    let mut too_big = raw;
    too_big.payload.resize(RECORD_BYTES + 1, b' ');
    assert_eq!(
        policy::size(&name, Some(&too_big.compact())),
        Err(Fault::RecordTooLarge)
    );
}

#[test]
fn direct_names_are_closed_in_both_directions() {
    for kind in EntityKind::ALL {
        let id = match kind {
            EntityKind::LayoutDrawing => "1.2.3".to_string(),
            EntityKind::DrawingAsset => "a".repeat(64),
            EntityKind::Setting => "watchlist.flags".into(),
            EntityKind::ChartTemplate | EntityKind::AppTheme | EntityKind::EditorTheme => {
                "1000".into()
            }
            _ => "1".into(),
        };
        let allowed = matches!(
            kind,
            EntityKind::Layout
                | EntityKind::LayoutDrawing
                | EntityKind::SyncedDrawing
                | EntityKind::DrawingAsset
                | EntityKind::Watchlist
                | EntityKind::ChartTemplate
                | EntityKind::DrawingTemplate
                | EntityKind::EditorTheme
                | EntityKind::AppTheme
                | EntityKind::Setting
        );
        assert_eq!(
            super::super::allowed(&format!("{}.{id}", kind.prefix())),
            allowed
        );
    }
    let (hub, _) = desk();
    let a = computer(&hub, "PC");
    for text in [
        "portfolio.1",
        "chart_template.999",
        "editor_theme.1",
        "app_theme.1",
        "script.1",
        "paperaccount.1",
        "alert.1",
        "setting.sync.dataset",
        "setting.mcp",
        "setting.localCharts.pairedWorkspace",
        "setting.appTheme.future",
        "watchlist.01",
        "layoutdrawing.1.01.2",
        "layoutdrawing.1.2",
        "layout.1.2",
        "drawingasset.abc",
        "future.2",
        "watchlist.K",
        "watchlist.1\0",
    ] {
        for body in [None, list(1, "one", None).value] {
            let change = Change {
                name: text.into(),
                expected: None,
                value: body,
            };
            let bad = request(&a, vec![list(2, "two", None), change]);
            assert_eq!(a.push(&bad), Err(Fault::Forbidden), "{text:?}");
        }
    }
    // Simulate a database from a later build containing a new kind.
    let tag = save(&a, vec![list(1, "one", None)]);
    lock(&hub.db)
        .main
        .execute("UPDATE hub_record SET name='portfolio.1'", [])
        .unwrap();
    assert!(matches!(a.fetch(None), Err(Fault::Forbidden)));
    assert_eq!(tag.seq, 1);
}

#[test]
fn bad_input_is_never_a_partial_batch_or_a_second_name_for_the_same_row() {
    let (hub, _) = desk();
    let a = computer(&hub, "PC");
    let mut bad = vec![list(2, "two", None)];
    for change in [
        ("watchlist.3", json!({"id":2,"name":"one","entries":[]})),
        (
            "watchlist.favorites",
            json!({"id":2,"name":"one","entries":[],"is_favorites":true}),
        ),
        (
            "layoutdrawing.1.2.3",
            json!({"drawing":{"TrendLine":{"id":9}}}),
        ),
        (
            "watchlist.1",
            json!({"id":1,"name":"one","entries":[{"new":true}]}),
        ),
    ] {
        bad.push(Change {
            name: change.0.into(),
            expected: None,
            value: Some(value(change.1)),
        });
    }
    for n in 0..9 {
        let mut item = list(1, "one", None);
        let v = item.value.as_mut().unwrap();
        match n {
            0 => v.revision = u64::MAX,
            1 => v.schema = 0,
            2 => v.origin.clear(),
            3 => v.origin = "x".repeat(65),
            4 => v.payload = b"DVZ1broken".to_vec(),
            5 => v.payload = b"invalid".to_vec(),
            6 => v.revision = 0,
            7 => v.origin = "not\na device".into(),
            _ => v.revision = i64::MAX as u64,
        }
        bad.push(item);
    }
    bad.push(list(
        1,
        "item",
        Some(Tag {
            seq: 0,
            nonce: [0; 16],
        }),
    ));
    for change in bad {
        let push = request(&a, vec![list(2, "two", None), change]);
        assert_eq!(a.push(&push), Err(Fault::Invalid));
        assert!(hub.records().is_empty());
    }
    let push = request(&a, vec![]);
    assert_eq!(a.push(&push), Err(Fault::Invalid));
    let favorites = Change {
        name: "watchlist.favorites".into(),
        expected: None,
        value: None,
    };
    let push = request(&a, vec![favorites]);
    assert_eq!(a.push(&push), Err(Fault::Forbidden));
    let mut asset = Change {
        name: format!("drawingasset.{}", "f".repeat(64)),
        expected: None,
        value: None,
    };
    let push = request(&a, vec![asset.clone()]);
    assert_eq!(a.push(&push), Err(Fault::Forbidden));
    asset.value = Some(value(json!({"id":"not a picture"})));
    let push = request(&a, vec![asset]);
    assert_eq!(a.push(&push), Err(Fault::Invalid));
}

fn padded(id: u64, bytes: usize) -> Change {
    let mut item = list(id, "fixture", None);
    item.value.as_mut().unwrap().payload.resize(bytes, b' ');
    item
}

#[test]
fn a_compressed_record_must_end_exactly_at_its_document_boundary() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let mut item = padded(1, RECORD_BYTES);
    let data = item.value.as_mut().unwrap();
    let whole = crate::sync::record::to_wire(&data.payload).unwrap();
    let mut trailing = whole.clone();
    trailing.push(1);
    for bytes in [trailing, whole[..whole.len() - 1].to_vec()] {
        let mut bad = item.clone();
        bad.value.as_mut().unwrap().payload = bytes;
        let batch = request(&pc, vec![list(2, "other", None), bad]);
        assert_eq!(pc.push(&batch), Err(Fault::Invalid));
        assert!(hub.records().is_empty());
    }
    item.value.as_mut().unwrap().payload = whole;
    save(&pc, vec![item.clone()]);
    assert_eq!(hub.records()[0].payload, item.value.unwrap().payload);
}

#[test]
fn record_batch_bytes_and_count_have_separate_limits() {
    let (hub, _) = desk();
    let a = computer(&hub, "PC");
    let too_big = request(&a, vec![padded(1, RECORD_BYTES + 1)]);
    assert_eq!(a.push(&too_big), Err(Fault::RecordTooLarge));
    // Reject an overlong envelope before trying to decode compressed bytes.
    let mut bad_wire = too_big.clone();
    bad_wire.changes[0].value.as_mut().unwrap().payload[..4].copy_from_slice(b"DVZ1");
    assert_eq!(a.push(&bad_wire), Err(Fault::RecordTooLarge));
    let mut packed = too_big.clone();
    let large = packed.changes[0].value.as_mut().unwrap();
    large.payload = crate::sync::record::to_wire(&large.payload).unwrap();
    assert!(large.payload.len() < RECORD_BYTES);
    assert_eq!(a.push(&packed), Err(Fault::RecordTooLarge));
    let mut full: Vec<_> = (1..=8).map(|id| padded(id, RECORD_BYTES)).collect();
    let excess = full
        .iter()
        .map(|c| c.size(Device::Computer).unwrap())
        .sum::<usize>()
        - PUSH_BYTES;
    let over = request(&a, full.clone());
    assert_eq!(a.push(&over), Err(Fault::PushTooLarge));
    let mut compressed = over.clone();
    for change in &mut compressed.changes {
        let v = change.value.as_mut().unwrap();
        v.payload = crate::sync::record::to_wire(&v.payload).unwrap();
    }
    assert_eq!(a.push(&compressed), Err(Fault::PushTooLarge));
    full[7] = padded(8, RECORD_BYTES - excess);
    let pushed = save(&a, full);
    assert_eq!(pushed.seq, 1);
    let batch: Vec<_> = (10..=10 + PUSH_ITEMS as u64)
        .map(|id| list(id, "item", None))
        .collect();
    let mut push = request(&a, batch);
    assert_eq!(a.push(&push), Err(Fault::TooManyItems));
    push.changes.pop();
    assert_eq!(committed(&a.push(&push).unwrap()).seq, 9);
    assert_eq!(hub.records().len(), 8 + PUSH_ITEMS);
}

#[test]
fn a_full_hub_can_still_delete_and_reclaim_space() {
    let (hub, _) = desk();
    let pc = computer(&hub, "PC");
    let mut turn = fetch(&pc, None).turn;
    let mut first = None;
    // The charge includes expanded data, so a small deflated record cannot
    // cause an unbounded allocation when a device asks for everything.
    let per_batch = PUSH_BYTES / RECORD_BYTES;
    for batch in 0..HUB_BYTES / PUSH_BYTES {
        let mut changes = Vec::new();
        for i in 0..per_batch {
            let id = (batch * per_batch + i + 1) as u64;
            let mut item = padded(id, RECORD_BYTES - 70 - format!("watchlist.{id}").len());
            let value = item.value.as_mut().unwrap();
            value.payload = crate::sync::record::to_wire(&value.payload).unwrap();
            changes.push(item);
        }
        let push = Push::new(turn, changes).unwrap();
        let result = pc.push(&push).unwrap();
        first.get_or_insert(committed(&result));
        turn = result.turn;
    }
    assert_eq!(fetch(&pc, None).used, HUB_BYTES);
    let over = Push::new(turn, vec![list(200, "too much", None)]).unwrap();
    let rejected = pc.push(&over).unwrap();
    assert_eq!(rejected.outcome, Outcome::Full);
    assert_eq!(pc.push(&over), Ok(rejected));
    assert_eq!(hub.records().len(), HUB_BYTES / RECORD_BYTES);
    reclaim_space_with_a_save_still_queued(&hub, &pc, first.unwrap());
    fetch(&pc, None);
    save(&pc, vec![list(200, "now fits", None)]);
    assert!(fetch(&pc, None).used < HUB_BYTES);
}

/// A large addition would still exceed the limit even after the deletion.
/// Both must fail together, but the deletion must be able to retry first.
fn reclaim_space_with_a_save_still_queued(hub: &Hub, pc: &Client, tag: Tag) {
    use crate::store::Store;
    use crate::sync::record::{RecordName, SyncRecord};
    use crate::sync::transport::{
        ErrorKind, StagedChange, StagedOp, SyncTransport, TransportCommand as Command,
        TransportEvent as Event,
        mock::{MockCloud, MockTransport},
    };
    let store = Store::open_in_memory().unwrap();
    let mut state = store.ensure_sync_state("PC", "fixture").unwrap();
    state.enabled = true;
    state.account_hash = Some("acct".into());
    state.initial_sync_done = true;
    store.save_sync_state(&state).unwrap();
    let cursor = fetch(pc, None).cursor.bytes();
    store
        .save_engine_state(Some(&cursor), Some("acct"), 1)
        .unwrap();
    let mut line = MockTransport::for_store(
        &MockCloud::direct(hub.clone()),
        "PC",
        "acct",
        Arc::new(Mutex::new(store)),
    );
    line.send(Command::Start {
        zone: "fixture".into(),
        engine_state: Some(cursor),
    });
    line.send(Command::Fetch { id: 1 });
    assert!(
        line.take_events()
            .contains(&Event::StorageUse { percent: 100 })
    );
    let remove = StagedChange {
        name: RecordName::parse("watchlist.1").unwrap(),
        op: StagedOp::Delete {
            system_fields: Some(tag.bytes()),
        },
        outbox_seq: 1,
    };
    let name = RecordName::parse("watchlist.200").unwrap();
    let edit = StagedChange {
        name: name.clone(),
        op: StagedOp::Save {
            system_fields: None,
            record: SyncRecord {
                name,
                schema_version: 1,
                origin_device: "PC".into(),
                revision: 1,
                modified_ms: 1,
                server_modified_ms: None,
                payload: padded(200, RECORD_BYTES).value.unwrap().payload,
            },
        },
        outbox_seq: 2,
    };
    let mut send = |changes| {
        line.send(Command::Stage {
            account_hash: "acct".into(),
            changes,
        });
        line.send(Command::Send);
        let Event::Sent {
            saved,
            deleted,
            failed,
        } = line.take_event().unwrap()
        else {
            panic!("missing per-item outcome")
        };
        assert!(saved.is_empty());
        (deleted, failed)
    };
    let (deleted, failed) = send(vec![edit, remove.clone()]);
    assert!(deleted.is_empty());
    assert_eq!(failed.len(), 2);
    assert!(
        failed
            .iter()
            .any(|e| e.outbox_seq == 1 && e.kind == ErrorKind::BatchFailed)
    );
    assert!(
        failed
            .iter()
            .any(|e| e.outbox_seq == 2 && e.kind == ErrorKind::Quota)
    );
    assert_eq!(pc.fetch(None).unwrap().used, HUB_BYTES);
    let (deleted, failed) = send(vec![remove]);
    assert!(failed.is_empty());
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].outbox_seq, 1);
}
