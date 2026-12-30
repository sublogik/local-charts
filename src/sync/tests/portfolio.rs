//! Portfolios and their transactions across two Macs, through the real core and apply layer.

use super::core::{Mac, mac};
use crate::model::portfolio::{
    Portfolio, PortfolioAsset, PortfolioCurrency, PortfolioLedgerSnapshot, PortfolioSource,
    PortfolioTransaction, PortfolioTransactionType,
};
use crate::store::Store;
use crate::store::sync::Load;
use crate::sync::engine::core::{RemoteBatch, RemoteRecord};
use crate::sync::record::policy::EntityKind;
use crate::sync::record::{RecordName, SCHEMA_VERSION, SyncRecord};
use crate::sync::transport::TransportEvent;
use crate::sync::transport::mock::MockCloud;
use local_charts_market_core::DataSource;
use std::collections::HashMap;
use std::sync::atomic::Ordering;

fn pair() -> (MockCloud, Mac, Mac) {
    let cloud = MockCloud::new();
    let mut a = mac(&cloud, "Mac A", "acct", Some("acct"));
    let mut b = mac(&cloud, "Mac B", "acct", Some("acct"));
    a.apply = true;
    b.apply = true;
    a.core.start();
    b.core.start();
    (cloud, a, b)
}

#[test]
fn lane_d4_41_late_host_apply_keeps_purchase_accepted_after_delivery() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let id = local_id(&b, "Main");
    let parent = format!("portfolio.{}", ids(&a).to_global(1));
    b.hold_applies = true;
    cloud.delete_from_elsewhere(&parent, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    assert!(b.batches.iter().any(|batch| b.unapplied.contains(&batch.id)
        && batch.deletions.iter().any(|name| name.render() == parent)));
    let mut local = ledger(&b);
    local.transactions.push(tx(NANO, id, BUY, 2.0, 1_000));
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&local)
        .unwrap();
    b.advance(1_000);
    b.run();
    assert!(cloud.record(&format!("portfoliotx.{NANO}")).is_some());
    assert!(b.outbox().is_empty());
    b.advance(60_000);
    b.apply_waiting();
    let after = ledger(&b);
    assert_eq!((after.portfolios.len(), after.transactions.len()), (1, 1));
}

#[test]
fn delete_recreate_delete_batches_keep_purchase_acknowledged_after_second_delete() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let parent = format!("portfolio.{}", ids(&a).to_global(1));
    let original = cloud.record(&parent).unwrap();

    b.hold_applies = true;
    let before = b.batches.len();
    // Batch 1: Delete #1
    cloud.delete_from_elsewhere(&parent, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    // Batch 2: Recreate
    let mut recreated = original.clone();
    recreated.revision += 1;
    recreated.server_modified_ms = Some(original.server_modified_ms.unwrap_or(0) + 2_000);
    cloud.put_from_elsewhere(recreated, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    // Batch 3: Delete #2
    cloud.delete_from_elsewhere(&parent, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();

    let queued: Vec<_> = b.batches[before..]
        .iter()
        .filter(|batch| b.unapplied.contains(&batch.id))
        .cloned()
        .collect();
    assert_eq!(
        queued.len(),
        3,
        "expected Delete #1, Recreate, Delete #2 batches"
    );

    // Apply Batch 1 (Delete #1) and Batch 2 (Recreate).
    for batch in &queued[..2] {
        b.apply_to_store(batch);
        b.unapplied.retain(|id| *id != batch.id);
        b.core.remote_applied(batch.id);
    }
    let id = local_id(&b, "Main");
    // Now add and acknowledge a local purchase AFTER Batch 3 (Delete #2) was already delivered.
    let mut local = ledger(&b);
    local.transactions.push(tx(NANO, id, BUY, 2.0, 1_000));
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&local)
        .unwrap();
    b.advance(2_000);
    b.run();
    assert!(cloud.record(&format!("portfoliotx.{NANO}")).is_some());
    assert!(b.outbox().is_empty());

    // Apply Batch 3 (Delete #2) much later (> 30s).
    b.advance(60_000);
    b.apply_to_store(&queued[2]);
    b.unapplied.retain(|id| *id != queued[2].id);
    b.core.remote_applied(queued[2].id);
    let after = ledger(&b);
    assert_eq!(
        (after.portfolios.len(), after.transactions.len()),
        (1, 1),
        "second deferred delete must keep purchase acknowledged after its delivery"
    );
}

fn settle(a: &mut Mac, b: &mut Mac) {
    for _ in 0..6 {
        a.core.request_sync();
        a.run();
        b.core.request_sync();
        b.run();
    }
}

fn tx(
    id: u64,
    portfolio: u64,
    kind: PortfolioTransactionType,
    quantity: f64,
    timestamp: i64,
) -> PortfolioTransaction {
    PortfolioTransaction {
        id,
        portfolio_id: portfolio,
        asset: PortfolioAsset {
            key: "binance:BTCUSDT".into(),
            symbol: "BTC".into(),
            name: "Bitcoin".into(),
            source: DataSource::Binance,
            quote_currency: PortfolioCurrency::Usd,
            metadata: HashMap::new(),
        },
        kind,
        quantity,
        price: Some(100.0),
        price_currency: PortfolioCurrency::Usd,
        fee: 0.0,
        fee_currency: PortfolioCurrency::Usd,
        timestamp,
        notes: String::new(),
        source: PortfolioSource::Manual,
        external_transaction_id: None,
        created_at: timestamp,
        updated_at: timestamp,
    }
}

const BUY: PortfolioTransactionType = PortfolioTransactionType::Buy;
const SELL: PortfolioTransactionType = PortfolioTransactionType::Sell;

fn save(mac: &Mac, portfolios: &[(u64, &str)], transactions: Vec<PortfolioTransaction>) {
    let snapshot = PortfolioLedgerSnapshot {
        portfolios: portfolios
            .iter()
            .map(|(id, name)| Portfolio::new(*id, *name, 1_000))
            .collect(),
        transactions,
        ..Default::default()
    };
    mac.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&snapshot)
        .unwrap();
}

fn ledger(mac: &Mac) -> PortfolioLedgerSnapshot {
    mac.store.lock().unwrap().portfolio_ledger().unwrap()
}

fn names(snapshot: &PortfolioLedgerSnapshot) -> Vec<String> {
    let mut names: Vec<_> = snapshot.portfolios.iter().map(|p| p.name.clone()).collect();
    names.sort();
    names
}

fn local_id(mac: &Mac, name: &str) -> u64 {
    ledger(mac)
        .portfolios
        .iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no portfolio {name}"))
        .id
}

fn ids(mac: &Mac) -> crate::sync::record::ids::IdSpace {
    mac.store.lock().unwrap().id_space()
}

const NANO: u64 = 1_700_000_000_000_000_000;

#[test]
fn lane_d3_40_an_accepted_rename_keeps_the_pending_child_too() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 2.0, 1_000)]);
    settle(&mut a, &mut b);
    let parent = format!("portfolio.{}", ids(&a).to_global(1));
    let child = format!("portfoliotx.{NANO}");
    let mut edited = ledger(&b);
    edited.portfolios[0].name = "Renamed here".into();
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
         VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();
    // Deleting the whole portfolio sends the transaction delete as well.
    cloud.delete_from_elsewhere(&parent, "Mac A");
    cloud.delete_from_elsewhere(&child, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    assert!(cloud.record(&parent).is_some(), "the rename was accepted");
    assert!(b.outbox().is_empty());
    b.store
        .lock()
        .unwrap()
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    b.apply_to_store(&RemoteBatch {
        id: 0,
        records: vec![],
        deletions: vec![],
    });
    let after = ledger(&b);
    assert_eq!(names(&after), ["Renamed here"]);
    assert_eq!(
        after.transactions.len(),
        1,
        "accepting the rename must keep its purchase"
    );
    assert_eq!(after.transactions[0].id, NANO);
}

#[test]
fn queued_upsert_for_unreadable_portfolio_does_not_overwrite_cloud_record() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 2.0, 1_000)]);
    settle(&mut a, &mut b);
    let parent = format!("portfolio.{}", ids(&a).to_global(1));
    let original = cloud.record(&parent).unwrap();

    let mut edited = ledger(&b);
    edited.portfolios[0].name = "Edited locally".into();
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    assert!(!b.outbox().is_empty());

    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "UPDATE portfolio SET payload = json_set(payload, '$.base_currency', 'future_currency')",
        )
        .unwrap();
    for _ in 0..3 {
        b.advance(1_000);
        b.core.request_sync();
        b.run();
    }

    let current = cloud
        .record(&parent)
        .expect("unreadable local portfolio must not delete cloud record");
    assert_eq!(
        current.payload, original.payload,
        "queued upsert for unreadable portfolio must not overwrite cloud record"
    );
    assert!(
        b.outbox().is_empty(),
        "stale upsert for unreadable portfolio must not remain queued"
    );
}

#[test]
fn a_portfolio_and_its_ledger_appear_on_the_other_mac_without_echoing_back() {
    let (_cloud, mut a, mut b) = pair();
    save(
        &a,
        &[(1, "Main")],
        vec![
            tx(NANO, 1, BUY, 2.0, 1_000),
            tx(NANO + 1, 1, SELL, 1.0, 2_000),
        ],
    );
    settle(&mut a, &mut b);
    let on_b = ledger(&b);
    assert_eq!(names(&on_b), ["Main"]);
    let shared = ids(&a).to_global(1);
    assert_eq!(on_b.portfolios[0].id, shared, "B holds A's shared id");
    assert_eq!(on_b.transactions.len(), 2);
    assert!(on_b.transactions.iter().all(|t| t.portfolio_id == shared));
    assert_eq!(a.outbox().len() + b.outbox().len(), 0, "no echo");
    // A's own data is untouched.
    assert_eq!(ledger(&a).portfolios[0].id, 1);
}

#[test]
fn two_macs_that_both_have_a_portfolio_one_keep_two_portfolios() {
    let (_cloud, mut a, mut b) = pair();
    save(&a, &[(1, "From A")], vec![tx(NANO, 1, BUY, 1.0, 1_000)]);
    save(&b, &[(1, "From B")], vec![tx(NANO + 5, 1, BUY, 3.0, 1_000)]);
    settle(&mut a, &mut b);
    for mac in [&a, &b] {
        let snapshot = ledger(mac);
        assert_eq!(names(&snapshot), ["From A", "From B"]);
        assert_eq!(snapshot.transactions.len(), 2);
        // Each transaction belongs to the right portfolio on both Macs.
        for transaction in &snapshot.transactions {
            let portfolio = snapshot
                .portfolios
                .iter()
                .find(|p| p.id == transaction.portfolio_id)
                .expect("transaction has a portfolio");
            let expected = if transaction.quantity == 1.0 {
                "From A"
            } else {
                "From B"
            };
            assert_eq!(portfolio.name, expected);
        }
    }
    assert_eq!(local_id(&a, "From A"), 1);
    assert_eq!(local_id(&b, "From B"), 1);
    assert_eq!(a.outbox().len() + b.outbox().len(), 0);
}

#[test]
fn an_edit_on_the_other_mac_returns_to_the_original_small_id() {
    let (_cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 1.0, 1_000)]);
    settle(&mut a, &mut b);
    let mut on_b = ledger(&b);
    on_b.portfolios[0].name = "Renamed".into();
    on_b.transactions[0].quantity = 4.0;
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_b)
        .unwrap();
    settle(&mut a, &mut b);
    let on_a = ledger(&a);
    assert_eq!(names(&on_a), ["Renamed"]);
    assert_eq!(on_a.portfolios[0].id, 1, "A still knows it as portfolio 1");
    assert_eq!(on_a.transactions[0].portfolio_id, 1);
    assert_eq!(on_a.transactions[0].quantity, 4.0);
    assert_eq!(a.outbox().len() + b.outbox().len(), 0);
}

#[test]
fn transactions_added_on_both_macs_are_both_kept() {
    let (_cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 5.0, 1_000)]);
    settle(&mut a, &mut b);
    let shared = ids(&a).to_global(1);
    let mut on_a = ledger(&a);
    on_a.transactions.push(tx(NANO + 10, 1, SELL, 1.0, 2_000));
    a.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_a)
        .unwrap();
    let mut on_b = ledger(&b);
    on_b.transactions
        .push(tx(NANO + 20, shared, SELL, 2.0, 3_000));
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_b)
        .unwrap();
    settle(&mut a, &mut b);
    assert_eq!(ledger(&a).transactions.len(), 3);
    assert_eq!(ledger(&b).transactions.len(), 3);
}

#[test]
fn deleting_a_portfolio_removes_it_and_its_transactions_on_the_other_mac() {
    let (_cloud, mut a, mut b) = pair();
    save(
        &a,
        &[(1, "Keep"), (2, "Drop")],
        vec![
            tx(NANO, 1, BUY, 1.0, 1_000),
            tx(NANO + 1, 2, BUY, 1.0, 1_000),
            tx(NANO + 2, 2, BUY, 2.0, 1_500),
        ],
    );
    settle(&mut a, &mut b);
    assert_eq!(ledger(&b).transactions.len(), 3);
    let mut on_a = ledger(&a);
    on_a.portfolios.retain(|p| p.id != 2);
    on_a.transactions.retain(|t| t.portfolio_id != 2);
    a.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_a)
        .unwrap();
    settle(&mut a, &mut b);
    let on_b = ledger(&b);
    assert_eq!(names(&on_b), ["Keep"]);
    assert_eq!(on_b.transactions.len(), 1);
    assert_eq!(a.outbox().len() + b.outbox().len(), 0);
}

#[test]
fn applying_a_change_drops_the_valuation_history_after_it() {
    let (_cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 1.0, 1_000)]);
    settle(&mut a, &mut b);
    let shared = ids(&a).to_global(1);
    // B has valued the portfolio.
    let mut on_b = ledger(&b);
    // Valuing the portfolio clears what the first apply marked stale.
    on_b.invalidated_after.clear();
    on_b.historical_snapshots = vec![
        crate::model::portfolio::PortfolioSnapshot {
            portfolio_id: shared,
            timestamp: 1_500,
            value: 1.0,
            net_contributions: 1.0,
            realized_pnl: 0.0,
            unrealized_pnl: 0.0,
            is_complete: true,
        },
        crate::model::portfolio::PortfolioSnapshot {
            portfolio_id: shared,
            timestamp: 5_000,
            value: 2.0,
            net_contributions: 1.0,
            realized_pnl: 0.0,
            unrealized_pnl: 0.0,
            is_complete: true,
        },
    ];
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_b)
        .unwrap();
    // A adds a transaction at time 4_000.
    let mut on_a = ledger(&a);
    on_a.transactions.push(tx(NANO + 1, 1, BUY, 1.0, 4_000));
    a.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_a)
        .unwrap();
    settle(&mut a, &mut b);
    let on_b = ledger(&b);
    assert_eq!(on_b.transactions.len(), 2);
    let kept: Vec<_> = on_b
        .historical_snapshots
        .iter()
        .map(|s| s.timestamp)
        .collect();
    assert_eq!(kept, [1_500], "the snapshot after the change is gone");
    assert_eq!(on_b.invalidated_after.get(&shared), Some(&4_000));
}

#[test]
fn a_transaction_moved_between_portfolios_drops_the_history_of_both() {
    let (_cloud, mut a, mut b) = pair();
    save(
        &a,
        &[(1, "Main"), (2, "Other")],
        vec![tx(NANO, 1, BUY, 1.0, 1_000)],
    );
    settle(&mut a, &mut b);
    let (main, other) = (local_id(&b, "Main"), local_id(&b, "Other"));
    // B has valued both.
    let mut on_b = ledger(&b);
    on_b.invalidated_after.clear();
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_b)
        .unwrap();
    // A moves the purchase to the other portfolio.
    let mut on_a = ledger(&a);
    on_a.transactions[0].portfolio_id = local_id(&a, "Other");
    a.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_a)
        .unwrap();
    settle(&mut a, &mut b);
    let on_b = ledger(&b);
    assert_eq!(on_b.transactions[0].portfolio_id, other);
    assert_eq!(on_b.invalidated_after.get(&other), Some(&1_000));
    assert_eq!(
        on_b.invalidated_after.get(&main),
        Some(&1_000),
        "the portfolio it left no longer matches its stored history"
    );
}

// MARK: Held ledgers

#[test]
fn lane_d4_41_migrated_delete_cannot_take_a_purchase_uploaded_after_upgrade() {
    let (source, portfolio, _, _) = source();
    let path = std::path::Path::new("file:lane_d4_41_legacy?mode=memory&cache=shared");
    let old = Store::open(path).unwrap();
    let mut state = old.ensure_sync_state("Mac", "hw").unwrap();
    state.enabled = true;
    old.save_sync_state(&state).unwrap();
    apply(
        &old,
        vec![cloud_record(&source, EntityKind::Portfolio, &portfolio, 1)],
        vec![],
    );
    let mut local = old.portfolio_ledger().unwrap();
    local
        .transactions
        .push(tx(NANO, local.portfolios[0].id, BUY, 2.0, 1_000));
    old.save_portfolio_ledger(&local).unwrap();
    // 1.10.8 could persist a pending portfolio deletion without ordering columns.
    old.raw_connection()
        .execute_batch(&format!(
            "ALTER TABLE sync_entity DROP COLUMN ack_seq;
         ALTER TABLE sync_inbox DROP COLUMN event_seq;
         INSERT INTO portfolio (id, position, payload) VALUES ('999', 99, '{{\"future\":true}}');
         INSERT INTO sync_inbox
           (record_name, entity_type, schema_version, reason, payload, modified_ms, received_ms)
         VALUES ('portfolio.{portfolio}', 'portfolio', 1, 'delete_pending', X'', 1000, 1000);"
        ))
        .unwrap();
    let db = Store::open(path).unwrap();
    drop(old);
    assert_eq!(db.inbox().unwrap().len(), 1);
    let row = db
        .outbox()
        .unwrap()
        .into_iter()
        .find(|r| r.kind == EntityKind::PortfolioTransaction)
        .unwrap();
    let Load::Found(sent) = db.load_projected(row.kind, &row.sync_id).unwrap() else {
        panic!("missing purchase");
    };
    db.ack_saved(
        row.seq,
        row.kind,
        &row.sync_id,
        &sent.hash,
        crate::store::sync::CloudVersion {
            system_fields: &[1],
            server_modified_ms: None,
        },
        61_000,
    )
    .unwrap();
    db.execute_raw("DELETE FROM portfolio WHERE id = '999'")
        .unwrap();
    apply_at(&db, 121_000, vec![], vec![]);
    let after = db.portfolio_ledger().unwrap();
    assert_eq!((after.portfolios.len(), after.transactions.len()), (1, 1));
}

#[test]
fn migrated_delete_keeps_pre_upgrade_purchase_uploaded_after_it() {
    let (source, portfolio, _, _) = source();
    let path = std::path::Path::new("file:r5_pre_upgrade_both?mode=memory&cache=shared");
    let old = Store::open(path).unwrap();
    let mut state = old.ensure_sync_state("Mac", "hw").unwrap();
    state.enabled = true;
    old.save_sync_state(&state).unwrap();
    apply(
        &old,
        vec![cloud_record(&source, EntityKind::Portfolio, &portfolio, 1)],
        vec![],
    );
    let mut local = old.portfolio_ledger().unwrap();
    local
        .transactions
        .push(tx(NANO, local.portfolios[0].id, BUY, 2.0, 1_000));
    old.save_portfolio_ledger(&local).unwrap();
    let row = old
        .outbox()
        .unwrap()
        .into_iter()
        .find(|r| r.kind == EntityKind::PortfolioTransaction)
        .unwrap();
    let Load::Found(sent) = old.load_projected(row.kind, &row.sync_id).unwrap() else {
        panic!("missing purchase");
    };
    old.ack_saved(
        row.seq,
        row.kind,
        &row.sync_id,
        &sent.hash,
        crate::store::sync::CloudVersion {
            system_fields: &[1],
            server_modified_ms: None,
        },
        61_000,
    )
    .unwrap();
    // Simulate 1.10.8 state: both ack_seq and event_seq were absent (NULL), while the purchase
    // was acknowledged at t=61_000 after the pending delete arrived at t=1_000.
    old.raw_connection()
        .execute_batch(&format!(
            "ALTER TABLE sync_entity DROP COLUMN ack_seq;
             ALTER TABLE sync_inbox DROP COLUMN event_seq;
             INSERT INTO portfolio (id, position, payload) VALUES ('999', 99, '{{\"future\":true}}');
             INSERT INTO sync_inbox
               (record_name, entity_type, schema_version, reason, payload, modified_ms, received_ms)
             VALUES ('portfolio.{portfolio}', 'portfolio', 1, 'delete_pending', X'', 1000, 1000);"
        ))
        .unwrap();
    let db = Store::open(path).unwrap();
    drop(old);
    db.execute_raw("DELETE FROM portfolio WHERE id = '999'")
        .unwrap();
    apply_at(&db, 121_000, vec![], vec![]);
    let after = db.portfolio_ledger().unwrap();
    assert_eq!(
        (after.portfolios.len(), after.transactions.len()),
        (1, 1),
        "migrated pending delete must not erase a pre-upgrade purchase uploaded after it"
    );
}

fn cloud_record(store: &Store, kind: EntityKind, sync_id: &str, revision: u64) -> RemoteRecord {
    let Load::Found(entity) = store.load_projected(kind, sync_id).unwrap() else {
        panic!("{sync_id} is not stored");
    };
    RemoteRecord {
        record: SyncRecord {
            name: RecordName::new(kind, sync_id).unwrap(),
            schema_version: SCHEMA_VERSION,
            revision,
            origin_device: "other-mac".into(),
            modified_ms: 5,
            server_modified_ms: None,
            payload: entity.payload.clone(),
        },
        value: serde_json::from_slice(&entity.payload).unwrap(),
        system_fields: vec![1],
    }
}

fn apply(store: &Store, records: Vec<RemoteRecord>, deletions: Vec<RecordName>) {
    apply_at(store, 100, records, deletions);
}

fn apply_at(store: &Store, now_ms: i64, records: Vec<RemoteRecord>, deletions: Vec<RecordName>) {
    let state = store.sync_state().unwrap().unwrap();
    let ctx = crate::sync::engine::apply::ApplyCtx {
        device_id: state.device_id,
        device_name: state.device_name,
        now_ms,
        date: "2026-10-20".into(),
    };
    let batch = RemoteBatch {
        id: 1,
        records,
        deletions,
    };
    crate::sync::engine::apply::apply_batch(
        store,
        &mut crate::sync::record::scripts::NoScripts,
        &batch,
        &ctx,
    )
    .unwrap();
}

fn syncing_store() -> Store {
    let store = Store::open_in_memory().unwrap();
    let mut state = store.ensure_sync_state("Mac", "hw").unwrap();
    state.enabled = true;
    store.save_sync_state(&state).unwrap();
    store
}

// A pending delete and a local purchase on opposite sides of a clock jump.
// Keep the real upload hash so the ack represents an accepted purchase.
fn lane_d3_41_delayed_clock_jump(ack_first: bool) -> (usize, usize) {
    let (source, portfolio, _, _) = source();
    let db = syncing_store();
    apply(
        &db,
        vec![cloud_record(&source, EntityKind::Portfolio, &portfolio, 1)],
        vec![],
    );
    let mut local = db.portfolio_ledger().unwrap();
    let id = local.portfolios[0].id;
    local.transactions.push(tx(NANO, id, BUY, 2.0, 1_000));
    db.save_portfolio_ledger(&local).unwrap();
    let row = db
        .outbox()
        .unwrap()
        .into_iter()
        .find(|r| r.kind == EntityKind::PortfolioTransaction)
        .unwrap();
    let Load::Found(sent) = db.load_projected(row.kind, &row.sync_id).unwrap() else {
        panic!("missing purchase");
    };
    let ack = |at| {
        db.ack_saved(
            row.seq,
            row.kind,
            &row.sync_id,
            &sent.hash,
            crate::store::sync::CloudVersion {
                system_fields: &[1],
                server_modified_ms: None,
            },
            at,
        )
        .unwrap()
    };
    if ack_first {
        ack(121_000);
    }
    db.execute_raw(
        "INSERT INTO portfolio (id, position, payload) VALUES ('999', 99, '{\"future\": true}')",
    )
    .unwrap();
    let parent = RecordName::new(EntityKind::Portfolio, portfolio).unwrap();
    let received_ms = if ack_first { 1_000 } else { 3_601_000 };
    apply_at(&db, received_ms, vec![], vec![parent.clone()]);
    assert!(
        db.inbox()
            .unwrap()
            .iter()
            .any(|r| r.record_name == parent.render())
    );
    if !ack_first {
        // Delayed acceptance came after the deletion, while the ledger was blocked.
        ack(1_000);
    }
    db.execute_raw("DELETE FROM portfolio WHERE id = '999'")
        .unwrap();
    apply_at(&db, 181_000, vec![], vec![]);
    let after = db.portfolio_ledger().unwrap();
    (after.portfolios.len(), after.transactions.len())
}

#[test]
fn lane_d3_41_delayed_retry_keeps_purchase_acknowledged_after_backward_jump() {
    assert_eq!(lane_d3_41_delayed_clock_jump(false), (1, 1));
}

#[test]
fn lane_d3_41_delayed_retry_ignores_old_future_upload_after_clock_catches_up() {
    assert_eq!(lane_d3_41_delayed_clock_jump(true), (0, 0));
}

/// A source Mac's store with a portfolio, a purchase and a sale of it.
fn source() -> (Store, String, String, String) {
    let source = syncing_store();
    let snapshot = PortfolioLedgerSnapshot {
        portfolios: vec![Portfolio::new(1, "Main", 1_000)],
        transactions: vec![
            tx(NANO, 1, BUY, 2.0, 1_000),
            tx(NANO + 1, 1, SELL, 2.0, 2_000),
        ],
        ..Default::default()
    };
    source.save_portfolio_ledger(&snapshot).unwrap();
    let ids = source.id_space();
    (
        source,
        ids.to_global(1).to_string(),
        NANO.to_string(),
        (NANO + 1).to_string(),
    )
}

#[test]
fn lane_d4_40_accepted_rename_keeps_the_purchase_that_blocked_deletion() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 2.0, 1_000)]);
    settle(&mut a, &mut b);
    let parent = format!("portfolio.{}", ids(&a).to_global(1));
    let child = format!("portfoliotx.{NANO}");
    let mut edited = ledger(&b);
    edited.portfolios[0].name = "Renamed here".into();
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    // Here the purchase itself, rather than an unrelated row, needs repair.
    b.store.lock().unwrap().execute_raw(
        "UPDATE portfolio_transaction SET payload = json_set(payload, '$.price_currency', 'future_currency')"
    ).unwrap();
    cloud.delete_from_elsewhere(&parent, "Mac A");
    cloud.delete_from_elsewhere(&child, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    assert!(cloud.record(&parent).is_some(), "the rename was accepted");
    b.store.lock().unwrap().execute_raw(
        "UPDATE portfolio_transaction SET payload = json_set(payload, '$.price_currency', 'usd')"
    ).unwrap();
    assert_eq!(ledger(&b).transactions, edited.transactions);
    b.apply_to_store(&RemoteBatch {
        id: 0,
        records: vec![],
        deletions: vec![],
    });
    let after = ledger(&b);
    assert_eq!(names(&after), ["Renamed here"]);
    assert_eq!(
        after.transactions, edited.transactions,
        "the protected purchase was erased"
    );
}

fn held_reasons(store: &Store) -> Vec<(String, String)> {
    store
        .inbox()
        .unwrap()
        .into_iter()
        .map(|e| (e.record_name, e.reason))
        .collect()
}

#[test]
fn lane_d3_40_a_repaired_purchase_edit_survives_pending_parent_and_child_deletion() {
    let (source, portfolio, buy, _) = source();
    let db = syncing_store();
    apply(
        &db,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
        ],
        vec![],
    );
    db.execute_raw(
        "INSERT INTO portfolio (id, position, payload) VALUES ('999', 99, '{\"future\": true}')",
    )
    .unwrap();
    apply_at(
        &db,
        100_000,
        vec![],
        vec![
            RecordName::new(EntityKind::Portfolio, portfolio).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, buy.clone()).unwrap(),
        ],
    );
    db.execute_raw("DELETE FROM portfolio WHERE id = '999'")
        .unwrap();
    // An older build fixes the quantity without a write hook. Reconcile is
    // the only notification of that edit before the deferred deletes retry.
    assert_eq!(db.execute_raw(&format!(
        "UPDATE portfolio_transaction SET payload = json_set(payload, '$.quantity', 4.0) WHERE id = '{buy}'"
    )).unwrap(), 1);
    assert_eq!(db.portfolio_ledger().unwrap().transactions[0].quantity, 4.0);
    db.reconcile_stored().unwrap();
    apply_at(&db, 181_000, vec![], vec![]);
    let after = db.portfolio_ledger().unwrap();
    assert_eq!(
        after.portfolios.len(),
        1,
        "the pending delete erased a local purchase edit"
    );
    assert_eq!(after.transactions.len(), 1);
    assert_eq!(after.transactions[0].quantity, 4.0);
}

#[test]
fn a_sale_that_arrives_before_its_purchase_is_held_then_applied() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    let portfolio_record = cloud_record(&source, EntityKind::Portfolio, &portfolio, 1);
    let sell_record = cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1);
    let buy_record = cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1);

    apply(&receiver, vec![portfolio_record, sell_record], vec![]);
    let held = held_reasons(&receiver);
    assert_eq!(
        held,
        [(format!("portfoliotx.{sell}"), "ledger_invalid".to_string())]
    );
    assert_eq!(receiver.portfolio_ledger().unwrap().transactions.len(), 0);
    assert_eq!(receiver.conflicts().unwrap().len(), 1);
    // Holding a record must not upload anything.
    assert!(receiver.outbox().unwrap().is_empty());

    apply(&receiver, vec![buy_record], vec![]);
    assert!(held_reasons(&receiver).is_empty(), "the sale was released");
    assert_eq!(receiver.portfolio_ledger().unwrap().transactions.len(), 2);
    assert!(receiver.outbox().unwrap().is_empty());
}

#[test]
fn the_order_inside_one_batch_does_not_matter() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    let records = vec![
        cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
        cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
    ];
    apply(&receiver, records, vec![]);
    assert!(held_reasons(&receiver).is_empty());
    assert_eq!(receiver.portfolio_ledger().unwrap().transactions.len(), 2);
}

#[test]
fn a_transaction_that_arrives_before_its_portfolio_waits_for_it() {
    let (source, portfolio, buy, _) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![cloud_record(
            &source,
            EntityKind::PortfolioTransaction,
            &buy,
            1,
        )],
        vec![],
    );
    assert_eq!(
        held_reasons(&receiver),
        [(format!("portfoliotx.{buy}"), "orphan".to_string())]
    );
    apply(
        &receiver,
        vec![cloud_record(&source, EntityKind::Portfolio, &portfolio, 1)],
        vec![],
    );
    assert!(held_reasons(&receiver).is_empty());
    assert_eq!(receiver.portfolio_ledger().unwrap().transactions.len(), 1);
}

#[test]
fn a_remote_delete_of_a_purchase_that_a_sale_needs_is_not_applied() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    assert_eq!(receiver.portfolio_ledger().unwrap().transactions.len(), 2);
    apply(
        &receiver,
        vec![],
        vec![RecordName::new(EntityKind::PortfolioTransaction, buy.clone()).unwrap()],
    );
    let after = receiver.portfolio_ledger().unwrap();
    assert_eq!(after.transactions.len(), 2, "the ledger stays possible");
    // The purchase goes back to iCloud instead of silently diverging.
    let queued: Vec<_> = receiver
        .outbox()
        .unwrap()
        .into_iter()
        .map(|row| row.sync_id)
        .collect();
    assert_eq!(queued, [buy]);
}

#[test]
fn an_edit_beats_a_remote_portfolio_delete_and_keeps_its_transactions() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    // The receiver renames the portfolio, then another Mac's delete arrives.
    let mut ledger = receiver.portfolio_ledger().unwrap();
    ledger.portfolios[0].name = "Renamed here".into();
    receiver.save_portfolio_ledger(&ledger).unwrap();
    apply(
        &receiver,
        vec![],
        vec![
            RecordName::new(EntityKind::Portfolio, portfolio.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, buy.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, sell.clone()).unwrap(),
        ],
    );
    let after = receiver.portfolio_ledger().unwrap();
    assert_eq!(after.portfolios.len(), 1);
    assert_eq!(after.transactions.len(), 2, "its ledger is kept with it");
}

#[test]
fn lane_d2_40_edited_portfolio_keeps_ledger_while_parent_is_unreadable() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    let mut local = receiver.portfolio_ledger().unwrap();
    local.portfolios[0].name = "Renamed here".into();
    receiver.save_portfolio_ledger(&local).unwrap();
    receiver.execute_raw(
        "INSERT INTO portfolio (id, position, payload) VALUES ('999', 99, '{\"future\": true}')"
    ).unwrap();
    apply(
        &receiver,
        vec![],
        vec![
            RecordName::new(EntityKind::Portfolio, portfolio).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, buy).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, sell).unwrap(),
        ],
    );
    receiver
        .execute_raw("DELETE FROM portfolio WHERE id = '999'")
        .unwrap();
    apply(&receiver, vec![], vec![]);
    let after = receiver.portfolio_ledger().unwrap();
    assert_eq!(after.portfolios[0].name, "Renamed here");
    assert_eq!(
        after.transactions.len(),
        2,
        "the saved edit must keep the full ledger"
    );
}

#[test]
fn lane_d2_40_an_accepted_rename_supersedes_a_pending_portfolio_delete() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 2.0, 1_000)]);
    settle(&mut a, &mut b);
    let name = format!("portfolio.{}", ids(&a).to_global(1));
    let mut edited = ledger(&b);
    edited.portfolios[0].name = "Renamed here".into();
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
         VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();
    cloud.delete_from_elsewhere(&name, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    assert!(cloud.record(&name).is_some(), "the edit was accepted");
    assert!(b.outbox().is_empty());
    b.store
        .lock()
        .unwrap()
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    b.apply_to_store(&RemoteBatch {
        id: 0,
        records: vec![],
        deletions: vec![],
    });
    assert_eq!(names(&ledger(&b)), ["Renamed here"]);
    assert_eq!(ledger(&b).transactions.len(), 1);
}
#[test]
fn the_notice_for_a_held_sale_goes_away_once_its_purchase_arrives() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    // The sale arrives in an earlier batch than the purchase it needs.
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    assert_eq!(
        receiver.portfolio_ledger().unwrap().transactions.len(),
        0,
        "held, not applied"
    );
    assert_eq!(receiver.conflicts().unwrap().len(), 1, "with a notice");
    apply(
        &receiver,
        vec![cloud_record(
            &source,
            EntityKind::PortfolioTransaction,
            &buy,
            1,
        )],
        vec![],
    );
    assert_eq!(
        receiver.portfolio_ledger().unwrap().transactions.len(),
        2,
        "both are in once the purchase is here"
    );
    assert!(
        receiver.conflicts().unwrap().is_empty(),
        "nothing is waiting any more, so no notice"
    );
}

#[test]
fn a_transaction_added_here_keeps_a_portfolio_another_mac_deleted() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    // The receiver adds a purchase that has not reached iCloud yet; meanwhile another Mac, which
    // never saw it, deleted the portfolio.
    let mut ledger = receiver.portfolio_ledger().unwrap();
    let local = ledger.portfolios[0].id;
    ledger
        .transactions
        .push(tx(NANO + 2, local, BUY, 5.0, 3_000));
    receiver.save_portfolio_ledger(&ledger).unwrap();
    apply(
        &receiver,
        vec![],
        vec![
            RecordName::new(EntityKind::Portfolio, portfolio.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, buy.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, sell.clone()).unwrap(),
        ],
    );
    let after = receiver.portfolio_ledger().unwrap();
    assert_eq!(after.portfolios.len(), 1, "the portfolio stays");
    assert_eq!(
        after.transactions.len(),
        3,
        "with the purchase made here and the ledger it needs"
    );
    // It goes back to iCloud for the Mac that deleted it.
    let queued: Vec<_> = receiver
        .outbox()
        .unwrap()
        .into_iter()
        .map(|row| row.kind)
        .collect();
    assert!(queued.contains(&EntityKind::Portfolio), "{queued:?}");
}

/// The receiver adds a purchase, iCloud accepts it at `uploaded_at`, and another Mac's delete of the
/// portfolio is applied at `now`. Returns the receiver's portfolio and transaction counts.
fn delete_after_upload(uploaded_at: i64, now: i64) -> (usize, usize) {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    let mut ledger = receiver.portfolio_ledger().unwrap();
    let local = ledger.portfolios[0].id;
    ledger
        .transactions
        .push(tx(NANO + 2, local, BUY, 5.0, 3_000));
    receiver.save_portfolio_ledger(&ledger).unwrap();
    // iCloud accepts the new purchase before the delete is seen here.
    let row = receiver
        .outbox()
        .unwrap()
        .into_iter()
        .find(|row| row.kind == EntityKind::PortfolioTransaction)
        .expect("the purchase is queued");
    let Load::Found(sent) = receiver.load_projected(row.kind, &row.sync_id).unwrap() else {
        panic!("the purchase is stored");
    };
    receiver
        .ack_saved(
            row.seq,
            row.kind,
            &row.sync_id,
            &sent.hash,
            crate::store::sync::CloudVersion {
                system_fields: &[1],
                server_modified_ms: None,
            },
            uploaded_at,
        )
        .unwrap();
    apply_at(
        &receiver,
        now,
        vec![],
        vec![
            RecordName::new(EntityKind::Portfolio, portfolio.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, buy.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, sell.clone()).unwrap(),
        ],
    );
    let after = receiver.portfolio_ledger().unwrap();
    (after.portfolios.len(), after.transactions.len())
}

#[test]
fn a_purchase_uploaded_a_moment_ago_also_keeps_the_portfolio_another_mac_deleted() {
    // Uploaded 10 s before the delete is applied: the other Mac cannot have seen it.
    assert_eq!(delete_after_upload(90_000, 100_000), (1, 3));
}

#[test]
fn lane_d2_41_a_delayed_delete_still_respects_a_recent_purchase() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let id = local_id(&b, "Main");
    let mut edited = ledger(&b);
    edited.transactions.push(tx(NANO, id, BUY, 2.0, 1_000));
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    b.advance(1_000);
    b.run();
    assert!(b.outbox().is_empty());
    assert!(cloud.record(&format!("portfoliotx.{NANO}")).is_some());
    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
         VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();

    // Another Mac deleted the portfolio 10 s after our upload, before seeing the new purchase.
    b.advance(10_000);
    cloud.delete_from_elsewhere(&format!("portfolio.{id}"), "Mac A");
    b.core.poll();
    b.run();
    // By the time our build can read the ledger again, a minute has passed.
    b.advance(60_000);
    b.store
        .lock()
        .unwrap()
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    b.apply_to_store(&RemoteBatch {
        id: 0,
        records: vec![],
        deletions: vec![],
    });
    let kept = ledger(&b);
    assert_eq!((kept.portfolios.len(), kept.transactions.len()), (1, 1));
}

#[test]
fn pending_portfolio_delete_runs_before_cross_batch_and_earlier_child_delete() {
    // (a) Child delete arrives in a later batch after parent became writable again.
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    let mut local = receiver.portfolio_ledger().unwrap();
    local.portfolios[0].name = "Renamed here".into();
    receiver.save_portfolio_ledger(&local).unwrap();
    receiver
        .execute_raw(
            "INSERT INTO portfolio (id, position, payload) VALUES ('999', 99, '{\"future\": true}')",
        )
        .unwrap();
    apply(
        &receiver,
        vec![],
        vec![RecordName::new(EntityKind::Portfolio, portfolio.clone()).unwrap()],
    );
    receiver
        .execute_raw("DELETE FROM portfolio WHERE id = '999'")
        .unwrap();
    apply(
        &receiver,
        vec![],
        vec![
            RecordName::new(EntityKind::PortfolioTransaction, buy.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, sell.clone()).unwrap(),
        ],
    );
    let after = receiver.portfolio_ledger().unwrap();
    assert_eq!(after.portfolios[0].name, "Renamed here");
    assert_eq!(
        after.transactions.len(),
        2,
        "cross-batch child delete ran before pending parent delete"
    );

    // (b) Both pending in inbox with child having an earlier received_ms.
    let (source2, p2, b2, s2) = self::source();
    let r2 = syncing_store();
    apply(
        &r2,
        vec![
            cloud_record(&source2, EntityKind::Portfolio, &p2, 1),
            cloud_record(&source2, EntityKind::PortfolioTransaction, &b2, 1),
            cloud_record(&source2, EntityKind::PortfolioTransaction, &s2, 1),
        ],
        vec![],
    );
    let mut local2 = r2.portfolio_ledger().unwrap();
    local2.portfolios[0].name = "Renamed 2".into();
    r2.save_portfolio_ledger(&local2).unwrap();
    r2.execute_raw(
        "INSERT INTO portfolio (id, position, payload) VALUES ('999', 99, '{\"future\": true}')",
    )
    .unwrap();
    let child_name = RecordName::new(EntityKind::PortfolioTransaction, b2).unwrap();
    let parent_name = RecordName::new(EntityKind::Portfolio, p2).unwrap();
    apply_at(&r2, 1_000, vec![], vec![child_name]);
    apply_at(&r2, 2_000, vec![], vec![parent_name]);
    r2.execute_raw("DELETE FROM portfolio WHERE id = '999'")
        .unwrap();
    apply(&r2, vec![], vec![]);
    let after2 = r2.portfolio_ledger().unwrap();
    assert_eq!(after2.portfolios[0].name, "Renamed 2");
    assert_eq!(
        after2.transactions.len(),
        2,
        "earlier pending child delete ran before pending parent delete"
    );
}

#[test]
fn duplicate_pending_delete_preserves_original_modified_ms() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let id = local_id(&b, "Main");
    let mut edited = ledger(&b);
    edited.transactions.push(tx(NANO, id, BUY, 2.0, 1_000));
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    b.advance(1_000);
    b.run();
    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
             VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();
    b.advance(10_000);
    cloud.delete_from_elsewhere(&format!("portfolio.{id}"), "Mac A");
    b.core.poll();
    b.run();
    // Duplicate/catch-up deletion arrives 100s later while still unreadable.
    b.advance(100_000);
    let name = RecordName::new(
        EntityKind::Portfolio,
        ids(&b).to_global_string(&id.to_string()),
    )
    .unwrap();
    b.apply_to_store(&RemoteBatch {
        id: 99,
        records: vec![],
        deletions: vec![name],
    });
    b.store
        .lock()
        .unwrap()
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    b.apply_to_store(&RemoteBatch {
        id: 100,
        records: vec![],
        deletions: vec![],
    });
    let kept = ledger(&b);
    assert_eq!(
        (kept.portfolios.len(), kept.transactions.len()),
        (1, 1),
        "duplicate pending delete overwrote original modified_ms"
    );
}

#[test]
fn purchase_uploaded_after_backward_clock_jump_keeps_pending_deleted_portfolio() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let id = local_id(&b, "Main");
    let mut edited = ledger(&b);
    edited.transactions.push(tx(NANO, id, BUY, 2.0, 6_400_000));
    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
             VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();
    // Clock is 1h fast when delete arrives.
    b.now
        .store(10_000_000, std::sync::atomic::Ordering::Relaxed);
    cloud.delete_from_elsewhere(&format!("portfolio.{id}"), "Mac A");
    b.core.poll();
    b.run();
    // NTP steps clock backward 1h, then user adds & uploads a purchase.
    b.now.store(6_400_000, std::sync::atomic::Ordering::Relaxed);
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    b.advance(500);
    b.run();
    b.advance(500);
    b.store
        .lock()
        .unwrap()
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    b.apply_to_store(&RemoteBatch {
        id: 101,
        records: vec![],
        deletions: vec![],
    });
    let kept = ledger(&b);
    assert_eq!(
        (kept.portfolios.len(), kept.transactions.len()),
        (1, 1),
        "purchase uploaded after backward clock jump was wiped"
    );
}

#[test]
fn duplicate_delete_after_backward_clock_jump_keeps_original_pending_ms() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let id = local_id(&b, "Main");
    let sync_id = b
        .store
        .lock()
        .unwrap()
        .id_space()
        .to_global_string(&id.to_string());
    let mut edited = ledger(&b);
    edited.transactions.push(tx(NANO, id, BUY, 2.0, 9_990_000));
    b.now.store(9_990_000, std::sync::atomic::Ordering::Relaxed);
    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    b.run();
    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
             VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();
    // Delete arrives while clock is ahead (10_000_000) and table is unreadable.
    b.now
        .store(10_000_000, std::sync::atomic::Ordering::Relaxed);
    cloud.delete_from_elsewhere(&format!("portfolio.{sync_id}"), "Mac A");
    b.core.poll();
    b.run();
    // NTP steps clock back 1h; table clears and duplicate delete arrives in the same batch.
    b.now.store(6_400_000, std::sync::atomic::Ordering::Relaxed);
    b.store
        .lock()
        .unwrap()
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    let name = RecordName::new(EntityKind::Portfolio, sync_id).unwrap();
    b.apply_to_store(&RemoteBatch {
        id: 102,
        records: vec![],
        deletions: vec![name],
    });
    let kept = ledger(&b);
    assert_eq!(
        (kept.portfolios.len(), kept.transactions.len()),
        (1, 1),
        "duplicate delete after backward clock jump overwrote pending modified_ms"
    );
}

#[test]
fn on_conflict_same_hash_clears_pending_delete() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let local = local_id(&b, "Main");
    let sync_id = b
        .store
        .lock()
        .unwrap()
        .id_space()
        .to_global_string(&local.to_string());
    let name = format!("portfolio.{sync_id}");
    let mut edited = ledger(&b);
    edited.portfolios[0].name = "Renamed here".into();
    b.store
        .lock()
        .unwrap()
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
             VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();
    cloud.delete_from_elsewhere(&name, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    assert!(
        b.store.lock().unwrap().inbox().unwrap().iter().any(
            |e| e.record_name == name && e.reason == crate::sync::engine::apply::DELETE_PENDING
        )
    );

    b.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&edited)
        .unwrap();
    let projected = crate::sync::record::project::project_row(
        "portfolio",
        &local.to_string(),
        &serde_json::to_string(&edited.portfolios[0]).unwrap(),
    )
    .pop()
    .unwrap();
    cloud.put_from_elsewhere(
        crate::sync::tests::core::raw(
            &name,
            &serde_json::from_slice(&projected.payload).unwrap(),
            2,
            2_000,
            "Mac B-before-crash",
        ),
        "Mac B",
    );
    b.advance(1_000);
    b.run();
    b.store
        .lock()
        .unwrap()
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    b.apply_to_store(&RemoteBatch {
        id: 50,
        records: vec![],
        deletions: vec![],
    });
    assert_eq!(names(&ledger(&b)), ["Renamed here"]);
    assert!(
        b.store
            .lock()
            .unwrap()
            .inbox()
            .unwrap()
            .iter()
            .all(|e| e.reason != crate::sync::engine::apply::DELETE_PENDING),
        "on_conflict same-hash path left stale DELETE_PENDING"
    );
}

#[test]
fn admit_keeps_same_content_recreation_while_deletion_batch_is_unapplied() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let local = local_id(&b, "Main");
    let sync_id = b
        .store
        .lock()
        .unwrap()
        .id_space()
        .to_global_string(&local.to_string());
    let name = format!("portfolio.{sync_id}");
    let original = cloud.record(&name).unwrap();
    let before = b.batches.len();
    b.hold_applies = true;
    cloud.delete_from_elsewhere(&name, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    assert_eq!(b.batches.len(), before + 1);
    assert_eq!(b.batches.last().unwrap().deletions.len(), 1);

    let mut recreated = original.clone();
    recreated.server_modified_ms = Some(original.server_modified_ms.unwrap_or(0) + 5_000);
    cloud.put_from_elsewhere(recreated, "Mac A");
    b.advance(1_000);
    b.core.poll();
    b.run();
    let saw_recreation = b.batches[before..]
        .iter()
        .flat_map(|batch| &batch.records)
        .any(|rec| rec.record.name.render() == name);
    assert!(
        saw_recreation,
        "admit dropped same-content recreation while deletion batch was unapplied"
    );
}
#[test]
fn a_purchase_uploaded_long_ago_does_not_keep_the_portfolio() {
    // Uploaded two minutes earlier: the other Mac had time to see it and deleted anyway.
    assert_eq!(delete_after_upload(1_000, 121_000), (0, 0));
    // A clock that jumped backward after the upload must not make it look just uploaded forever.
    assert_eq!(delete_after_upload(121_000, 1_000), (0, 0));
}

#[test]
fn a_remote_transaction_deletion_for_an_unreadable_table_is_kept_and_applied_later() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    receiver
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
             VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();
    let sell_name = RecordName::new(EntityKind::PortfolioTransaction, sell.clone()).unwrap();
    apply(&receiver, vec![], vec![sell_name.clone()]);
    let kept = receiver.inbox().unwrap();
    assert!(
        kept.iter().any(|r| r.record_name == sell_name.render()
            && r.reason == crate::sync::engine::apply::DELETE_PENDING),
        "{kept:?}"
    );
    receiver
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    apply(&receiver, vec![], vec![]);
    assert_eq!(receiver.portfolio_ledger().unwrap().transactions.len(), 1);
    assert!(
        receiver
            .inbox()
            .unwrap()
            .iter()
            .all(|r| r.reason != crate::sync::engine::apply::DELETE_PENDING)
    );
}

#[test]
fn a_remote_portfolio_delete_still_takes_transactions_that_icloud_already_has() {
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    apply(
        &receiver,
        vec![],
        vec![
            RecordName::new(EntityKind::Portfolio, portfolio.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, buy.clone()).unwrap(),
            RecordName::new(EntityKind::PortfolioTransaction, sell.clone()).unwrap(),
        ],
    );
    let after = receiver.portfolio_ledger().unwrap();
    assert!(after.portfolios.is_empty());
    assert!(after.transactions.is_empty());
}

/// Nothing is queued while the switch is off, so only the content says that it changed.
#[test]
fn a_purchase_changed_while_the_switch_was_off_keeps_the_portfolio_another_mac_deleted() {
    use crate::sync::record::policy::Category;
    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    let names = [
        (EntityKind::Portfolio, &portfolio),
        (EntityKind::PortfolioTransaction, &buy),
        (EntityKind::PortfolioTransaction, &sell),
    ];
    let records = names.map(|(kind, id)| cloud_record(&source, kind, id, 1));
    apply(&receiver, records.into(), vec![]);
    let switch = |on| receiver.set_category_enabled(Category::Portfolios, on);
    switch(false).unwrap();
    let mut ledger = receiver.portfolio_ledger().unwrap();
    ledger.transactions[0].notes = "Checked".into();
    receiver.save_portfolio_ledger(&ledger).unwrap();
    assert!(receiver.outbox().unwrap().is_empty());
    switch(true).unwrap();
    let gone = names.map(|(kind, id)| RecordName::new(kind, id.clone()).unwrap());
    apply(&receiver, vec![], gone.into());
    let after = receiver.portfolio_ledger().unwrap();
    assert_eq!(after.portfolios.len(), 1);
    assert_eq!(after.transactions.len(), 2);
}

#[test]
fn the_portfolios_switch_holds_records_until_it_is_back_on() {
    let (source, portfolio, buy, _) = source();
    let receiver = syncing_store();
    receiver
        .set_category_enabled(crate::sync::record::policy::Category::Portfolios, false)
        .unwrap();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
        ],
        vec![],
    );
    assert!(receiver.portfolio_ledger().unwrap().portfolios.is_empty());
    assert_eq!(held_reasons(&receiver).len(), 2);
    receiver
        .set_category_enabled(crate::sync::record::policy::Category::Portfolios, true)
        .unwrap();
    apply(&receiver, vec![], vec![]);
    assert_eq!(receiver.portfolio_ledger().unwrap().portfolios.len(), 1);
    assert_eq!(receiver.portfolio_ledger().unwrap().transactions.len(), 1);
}

// MARK: Cards follow the portfolio

#[test]
fn a_portfolio_card_in_a_watchlist_follows_the_portfolio_to_the_other_mac() {
    use crate::model::portfolio::card::{CardKind, PortfolioCard};
    use crate::model::watchlist::{Watchlist, WatchlistEntry, WatchlistInstrument};
    use local_charts_market_core::InstrumentId;

    let (_cloud, mut a, mut b) = pair();
    // B already has its own portfolio 1, which a naive id would collide with.
    save(&b, &[(1, "B's own")], vec![]);
    save(&a, &[(1, "A's main")], vec![]);
    let card = PortfolioCard::new(CardKind::Allocation, Some(1));
    let list = Watchlist {
        id: 10,
        name: "Cards".into(),
        entries: vec![WatchlistEntry::Instrument(WatchlistInstrument {
            id: 1,
            instrument: InstrumentId::new(DataSource::CoinMarketCap, "portfolio:allocation:1"),
            name: "Allocation".into(),
            label: "Allocation".into(),
            display_name: None,
            image_url: None,
            card: Some(card),
            resolved_name: None,
        })],
        display: Default::default(),
        is_favorites: false,
        created_at_ms: 1,
        updated_at_ms: 2,
    };
    a.store
        .lock()
        .unwrap()
        .replace_documents(
            "watchlist",
            &[super::core::Raw(serde_json::to_value(list).unwrap())],
        )
        .unwrap();
    settle(&mut a, &mut b);
    let shared = ids(&a).to_global(1);
    let on_b = b.store.lock().unwrap().raw_rows("watchlist").unwrap();
    let entry = &on_b[0]["entries"][0]["Instrument"];
    assert_eq!(entry["card"]["portfolio_id"], shared);
    assert_eq!(
        entry["instrument"]["symbol"],
        format!("portfolio:allocation:{shared}")
    );
    // The card points at A's portfolio on B, not at B's own portfolio 1.
    assert_eq!(local_id(&b, "A's main"), shared);
    assert_eq!(local_id(&b, "B's own"), 1);
    // And back on A it is the small id again.
    let on_a = a.store.lock().unwrap().raw_rows("watchlist").unwrap();
    assert_eq!(
        on_a[0]["entries"][0]["Instrument"]["card"]["portfolio_id"],
        1
    );
    assert_eq!(a.outbox().len() + b.outbox().len(), 0);
}

#[test]
fn a_portfolio_card_in_a_layout_follows_the_portfolio_to_the_other_mac() {
    use serde_json::json;
    let (_cloud, mut a, mut b) = pair();
    save(&b, &[(1, "B's own")], vec![]);
    save(&a, &[(1, "A's main")], vec![]);
    let indicators = serde_json::to_value(crate::model::IndicatorConfig::default()).unwrap();
    let source = serde_json::to_value(DataSource::CoinMarketCap).unwrap();
    let layout = json!({
        "id": 30, "name": "Dashboard", "timeframe": "Day", "created_at_ms": 1,
        "candle_count": 0,
        "charts": [{
            "id": 1, "symbol": "portfolio:allocation:1", "source": source, "log_scale": false,
            "y_zoom": 1.0, "indicators": indicators, "drawings": [],
            "card": {"kind": "allocation", "portfolio_id": 1, "range": "OneMonth"},
        }],
    });
    assert!(crate::store::sync::row_decodes(
        "saved_view",
        &layout.to_string()
    ));
    a.store
        .lock()
        .unwrap()
        .replace_documents("saved_view", &[super::core::Raw(layout)])
        .unwrap();
    settle(&mut a, &mut b);
    let shared = ids(&a).to_global(1);
    let on_b = b.store.lock().unwrap().raw_rows("saved_view").unwrap();
    assert_eq!(on_b[0]["charts"][0]["card"]["portfolio_id"], shared);
    assert_eq!(
        on_b[0]["charts"][0]["symbol"],
        format!("portfolio:allocation:{shared}")
    );
    let on_a = a.store.lock().unwrap().raw_rows("saved_view").unwrap();
    assert_eq!(on_a[0]["charts"][0]["card"]["portfolio_id"], 1);
    assert_eq!(on_a[0]["charts"][0]["symbol"], "portfolio:allocation:1");
    assert_eq!(a.outbox().len() + b.outbox().len(), 0);
}

#[test]
fn a_portfolio_renamed_elsewhere_comes_back_with_its_transactions_after_a_queued_delete() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 2.0, 1_000)]);
    settle(&mut a, &mut b);
    let mut snapshot = ledger(&a);
    snapshot.portfolios[0].name = "Renamed".into();
    a.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&snapshot)
        .unwrap();
    a.run();
    save(&b, &[], vec![]);
    settle(&mut a, &mut b);
    for mac in [&a, &b] {
        assert_eq!(names(&ledger(mac)), ["Renamed"]);
        assert_eq!(ledger(mac).transactions.len(), 1);
        assert_eq!(mac.outbox().len(), 0);
    }
    assert_eq!(cloud.names().len(), 2, "{:?}", cloud.names());
    assert!(b.store.lock().unwrap().revived_portfolios().is_empty());
}

#[test]
fn quitting_before_a_revived_portfolio_is_fetched_again_does_not_lose_its_transactions() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 2.0, 1_000)]);
    settle(&mut a, &mut b);
    let mut snapshot = ledger(&a);
    snapshot.portfolios[0].name = "Renamed".into();
    a.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&snapshot)
        .unwrap();
    a.run();
    save(&b, &[], vec![]);
    // B quits once the rename is applied, before that fetch reports its end.
    b.core.request_sync();
    for event in b.core.transport_mut().take_events() {
        if matches!(event, TransportEvent::Fetched { .. }) {
            b.deliver(event);
        }
    }
    // Launched, and quit again before the fetch from the start has answered; then launched.
    b.relaunch(&cloud, "Mac B");
    b.core.start();
    b.relaunch(&cloud, "Mac B");
    b.start();
    settle(&mut a, &mut b);
    for mac in [&a, &b] {
        assert_eq!(names(&ledger(mac)), ["Renamed"]);
        assert_eq!(ledger(mac).transactions.len(), 1);
        assert_eq!(mac.outbox().len(), 0);
    }
    assert_eq!(cloud.names().len(), 2, "{:?}", cloud.names());
}

/// The fetch that hands the ledger back runs while the category is off.
#[test]
fn a_ledger_handed_back_while_its_category_is_off_returns_with_its_portfolio() {
    use super::away::switch;
    use crate::sync::record::policy::Category;
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![tx(NANO, 1, BUY, 2.0, 1_000)]);
    settle(&mut a, &mut b);
    switch(&mut b, Category::Portfolios, false);
    let mut snapshot = ledger(&a);
    snapshot.portfolios[0].name = "Renamed".into();
    a.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&snapshot)
        .unwrap();
    settle(&mut a, &mut b);
    save(&b, &[], vec![]);
    b.core.transport_mut().offline = true;
    switch(&mut b, Category::Portfolios, true);
    switch(&mut b, Category::Portfolios, false);
    b.core.transport_mut().offline = false;
    settle(&mut a, &mut b);
    switch(&mut b, Category::Portfolios, true);
    settle(&mut a, &mut b);
    for mac in [&a, &b] {
        assert_eq!(names(&ledger(mac)), ["Renamed"]);
        assert_eq!(ledger(mac).transactions.len(), 1);
        assert_eq!(mac.outbox().len(), 0);
    }
    assert_eq!(cloud.names().len(), 2, "{:?}", cloud.names());
}

/// A transaction the deleting Mac had not placed in the portfolio stays in iCloud. A Mac that
/// dropped its own copy along with the portfolio is never sent that record again, so it has to
/// keep it for when the portfolio comes back.
#[test]
fn a_transaction_dropped_with_a_deleted_portfolio_returns_with_it() {
    let (cloud, mut a, mut b) = pair();
    save(&a, &[(1, "Main")], vec![]);
    settle(&mut a, &mut b);
    let mut c = mac(&cloud, "Mac C", "acct", Some("acct"));
    c.apply = true;
    c.core.start();
    c.run();
    let portfolio = local_id(&b, "Main");
    save(
        &b,
        &[(portfolio, "Main")],
        vec![tx(NANO, portfolio, BUY, 1.0, 1_000)],
    );
    settle(&mut a, &mut b);
    for mac in [&a, &b, &c] {
        mac.now.fetch_add(60_000, Ordering::Relaxed);
    }

    // Mac A renames it while Mac C, which has not seen the transaction, deletes it.
    let mut on_a = ledger(&a);
    on_a.portfolios[0].name = "Renamed".into();
    a.store
        .lock()
        .unwrap()
        .save_portfolio_ledger(&on_a)
        .unwrap();
    save(&c, &[], vec![]);
    c.core.request_sync();
    c.run();
    b.core.request_sync();
    b.run();
    assert!(ledger(&b).portfolios.is_empty());

    for _ in 0..2 {
        settle(&mut a, &mut b);
        c.core.request_sync();
        c.run();
    }
    for mac in [&a, &b, &c] {
        assert_eq!(names(&ledger(mac)), ["Renamed"]);
        assert_eq!(ledger(mac).transactions.len(), 1);
    }
}

/// A delete still unanswered when its portfolio comes back is given a new place in the queue. It
/// is still one of those the return takes back.
#[test]
fn a_transaction_delete_sent_again_is_still_taken_back_with_its_portfolio() {
    let (source, portfolio, buy, sell) = source();
    let renamed = syncing_store();
    let mut record = cloud_record(&source, EntityKind::Portfolio, &portfolio, 1);
    let original = record.clone();
    record.value["name"] = "Renamed".into();
    record.record.payload = serde_json::to_vec(&record.value).unwrap();
    record.record.revision = 2;
    let buy_record = cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1);
    let sell_record = cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1);
    apply(
        &renamed,
        vec![original, buy_record.clone(), sell_record.clone()],
        vec![],
    );
    renamed
        .save_portfolio_ledger(&PortfolioLedgerSnapshot::default())
        .unwrap();
    apply(&renamed, vec![record], vec![]);

    let unanswered: Vec<i64> = renamed
        .outbox()
        .unwrap()
        .iter()
        .filter(|row| row.kind == EntityKind::PortfolioTransaction)
        .map(|row| row.seq)
        .collect();
    assert_eq!(unanswered.len(), 2);
    renamed.renumber_outbox(&unanswered).unwrap();
    apply(&renamed, vec![buy_record, sell_record], vec![]);
    assert_eq!(renamed.portfolio_ledger().unwrap().transactions.len(), 2);
}

/// A portfolio brought back takes back the deletes of its transactions that were queued with it,
/// not one the user makes afterwards, while the fetch from the start is still owed.
#[test]
fn a_transaction_deleted_after_its_portfolio_came_back_stays_deleted() {
    let (source, portfolio, buy, sell) = source();
    let renamed = syncing_store();
    let mut record = cloud_record(&source, EntityKind::Portfolio, &portfolio, 1);
    let original = record.clone();
    record.value["name"] = "Renamed".into();
    record.record.payload = serde_json::to_vec(&record.value).unwrap();
    record.record.revision = 2;
    let buy_record = cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1);
    let sell_record = cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1);
    apply(
        &renamed,
        vec![original, buy_record.clone(), sell_record.clone()],
        vec![],
    );

    // The portfolio is deleted here, and comes back because another Mac renamed it.
    renamed
        .save_portfolio_ledger(&PortfolioLedgerSnapshot::default())
        .unwrap();
    apply(&renamed, vec![record], vec![]);
    apply(&renamed, vec![buy_record.clone(), sell_record], vec![]);
    let mut snapshot = renamed.portfolio_ledger().unwrap();
    assert_eq!(snapshot.transactions.len(), 2);

    // Now one purchase is removed again, and its unchanged record is fetched once more.
    snapshot.transactions.retain(|t| t.id == NANO);
    renamed.save_portfolio_ledger(&snapshot).unwrap();
    let again = cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1);
    apply(&renamed, vec![again], vec![]);
    let kind = EntityKind::PortfolioTransaction;
    assert!(renamed.delete_queued(kind, &sell).unwrap());
    assert_eq!(renamed.portfolio_ledger().unwrap().transactions.len(), 1);
}

#[test]
fn lane_d_40_deleting_a_portfolio_waits_for_its_transaction_table() {
    use crate::sync::engine::apply::DELETE_PENDING;

    let (source, portfolio, buy, sell) = source();
    let receiver = syncing_store();
    apply(
        &receiver,
        vec![
            cloud_record(&source, EntityKind::Portfolio, &portfolio, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &buy, 1),
            cloud_record(&source, EntityKind::PortfolioTransaction, &sell, 1),
        ],
        vec![],
    );
    // A different, unsupported row blocks a rewrite of the whole ledger table.
    receiver
        .execute_raw(
            "INSERT INTO portfolio_transaction (id, portfolio_id, timestamp, position, payload) \
             VALUES ('999', '1', 0, 99, '{\"future\": true}')",
        )
        .unwrap();
    let deletions = [
        RecordName::new(EntityKind::PortfolioTransaction, sell).unwrap(),
        RecordName::new(EntityKind::Portfolio, portfolio).unwrap(),
        RecordName::new(EntityKind::PortfolioTransaction, buy).unwrap(),
    ];
    let before = receiver.raw_rows("portfolio_transaction").unwrap();
    apply(&receiver, vec![], deletions.to_vec());
    apply(&receiver, vec![], vec![]);
    let pending = held_reasons(&receiver);
    for name in &deletions {
        assert!(
            pending.contains(&(name.render(), DELETE_PENDING.to_owned())),
            "{pending:?}"
        );
    }
    assert_eq!(receiver.raw_rows("portfolio").unwrap().len(), 1);
    assert_eq!(receiver.raw_rows("portfolio_transaction").unwrap(), before);
    receiver
        .execute_raw("DELETE FROM portfolio_transaction WHERE id = '999'")
        .unwrap();
    apply(&receiver, vec![], vec![]);
    let after = receiver.portfolio_ledger().unwrap();
    assert!(after.portfolios.is_empty() && after.transactions.is_empty());
    assert!(
        held_reasons(&receiver)
            .iter()
            .all(|(_, reason)| reason != DELETE_PENDING)
    );
}
