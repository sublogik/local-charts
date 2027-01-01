//! A device that comes back to a workspace it was out of: a category switched off for a while, or
//! the pairing removed and made again. Whatever changed here meanwhile stays, and what was only
//! deleted meanwhile, on either side, goes.

use super::apply::{
    drawings_of, layout, outbox_len, put, put_layouts, rows, settle, symbols, watchlist,
};
use super::core::{Mac, Raw, mac};
use super::synced::{held, put as put_shared, shared};
use crate::model::drawings::synced::Scope;
use crate::store::sync::OutboxState;
use crate::sync::engine::account::{bind, leave_workspace};
use crate::sync::engine::apply::{ApplyCtx, DELETE_PENDING};
use crate::sync::engine::core::{Phase, RemoteBatch};
use crate::sync::engine::initial::{JoinMode, finish_join};
use crate::sync::record::policy::Category;
use crate::sync::transport::mock::{Fault, MockCloud};
use serde_json::json;

/// Switches a category as the settings page does: turned on again, changes made meanwhile are
/// queued and what was held back is applied, before the core runs again.
pub(super) fn switch(mac: &mut Mac, category: Category, on: bool) {
    {
        let store = mac.store.lock().unwrap();
        store.set_category_enabled(category, on).unwrap();
        if on {
            store.reconcile_stored().unwrap();
        }
    }
    if on {
        apply_waiting(mac);
    }
}

fn apply_waiting(mac: &mut Mac) {
    mac.apply_to_store(&RemoteBatch {
        id: 0,
        records: Vec::new(),
        deletions: Vec::new(),
    });
}

/// Removes the pairing.
pub(super) fn unpair(mac: &mut Mac) {
    mac.core.stop();
    leave_workspace(&mac.store.lock().unwrap(), "acct").unwrap();
}

/// Pairs with the workspace again, as far as the merge review.
pub(super) fn pair_again(mac: &mut Mac, cloud: &MockCloud, name: &str) {
    {
        let store = mac.store.lock().unwrap();
        let mut state = store.sync_state().unwrap().unwrap();
        state.enabled = true;
        state.dataset_id = Some(cloud.dataset().into());
        store.save_sync_state(&state).unwrap();
        bind(&store, "acct", 1).unwrap();
    }
    mac.relaunch(cloud, name);
    mac.core.start();
}

/// Approves the merge.
pub(super) fn approve(mac: &mut Mac) {
    let store = mac.store.lock().unwrap();
    let state = store.sync_state().unwrap().unwrap();
    let ctx = ApplyCtx {
        device_id: state.device_id,
        device_name: state.device_name,
        now_ms: mac.now.load(std::sync::atomic::Ordering::Relaxed),
        date: "2026-10-20".into(),
    };
    let dir = std::env::temp_dir();
    let cache = &mac.script_cache;
    finish_join(&store, &mut mac.library, cache, JoinMode::Merge, &dir, &ctx).unwrap();
}

fn rejoin(mac: &mut Mac, cloud: &MockCloud, name: &str) {
    pair_again(mac, cloud, name);
    mac.run();
    assert_eq!(mac.phase(), Phase::AwaitingJoin);
    approve(mac);
    mac.run();
}

const LINES: &[(u64, f64)] = &[(1, 1.0), (2, 2.0)];

fn desk(drawings: &[(u64, f64)]) -> Raw {
    layout(10, "Desk", &[(1, "BTC", drawings)])
}

/// Two devices that agree on `layouts`.
fn agreed(layouts: &[Raw]) -> (MockCloud, Mac, Mac) {
    agreed_over(MockCloud::new(), layouts)
}

fn agreed_over(cloud: MockCloud, layouts: &[Raw]) -> (MockCloud, Mac, Mac) {
    let [mut a, mut b] = ["Mac A", "Mac B"].map(|name| {
        let mut mac = mac(&cloud, name, "acct", Some("acct"));
        mac.apply = true;
        mac
    });
    a.core.start();
    b.core.start();
    put_layouts(&a, layouts);
    settle(&mut a, &mut b);
    assert_eq!(rows(&b, "saved_view").len(), layouts.len());
    (cloud, a, b)
}

/// Every device shows the layout "Desk" alone, with these drawings.
fn assert_desk(macs: [&Mac; 2], drawings: &[(u64, f64)]) {
    for mac in macs {
        let layouts = rows(mac, "saved_view");
        assert_eq!(layouts.len(), 1, "{layouts:?}");
        assert_eq!(layouts[0]["name"], "Desk");
        let mut shown = drawings_of(&layouts[0], 1);
        shown.sort_by_key(|(id, _)| *id);
        assert_eq!(shown, drawings);
        assert_eq!(outbox_len(mac), 0);
    }
}

fn assert_no_layouts(cloud: &MockCloud, macs: [&Mac; 2]) {
    for mac in macs {
        assert!(rows(mac, "saved_view").is_empty());
        assert_eq!(outbox_len(mac), 0);
    }
    assert!(cloud.names().is_empty(), "{:?}", cloud.names());
}

// MARK: Drawings nobody else has seen

#[test]
fn drawing_on_a_layout_while_its_category_is_off_beats_its_deletion_elsewhere() {
    // A new line, a moved line, and one shared between the layout's charts.
    let new: &[(u64, f64)] = &[(1, 1.0), (2, 2.0), (3, 3.0)];
    let moved: &[(u64, f64)] = &[(1, 1.0), (2, 9.0)];
    for (drawn, sharing) in [(new, false), (moved, false), (LINES, true)] {
        let (_cloud, mut a, mut b) = agreed(&[desk(LINES)]);
        switch(&mut b, Category::Layouts, false);
        put_layouts(&b, &[desk(drawn)]);
        if sharing {
            put_shared(&b, &[shared(1, Scope::Layout(10), 5.0)]);
        }
        put_layouts(&a, &[]);
        settle(&mut a, &mut b);
        assert!(rows(&a, "saved_view").is_empty());

        switch(&mut b, Category::Layouts, true);
        settle(&mut a, &mut b);
        assert_desk([&a, &b], drawn);
        for mac in [&a, &b] {
            assert_eq!(held(mac).len(), usize::from(sharing));
        }
    }
}

#[test]
fn a_layout_left_alone_while_its_category_was_off_goes_when_it_returns() {
    let (cloud, mut a, mut b) = agreed(&[desk(LINES)]);
    switch(&mut b, Category::Layouts, false);
    put_layouts(&a, &[]);
    settle(&mut a, &mut b);
    switch(&mut b, Category::Layouts, true);
    settle(&mut a, &mut b);
    assert_no_layouts(&cloud, [&a, &b]);
}

#[test]
fn a_line_still_waiting_to_upload_beats_the_deletion_of_its_layout() {
    let (_cloud, mut a, mut b) = agreed(&[desk(LINES)]);
    put_layouts(&a, &[]);
    a.core.request_sync();
    a.run();
    put_layouts(&b, &[desk(&[(1, 1.0), (2, 2.0), (3, 3.0)])]);
    settle(&mut a, &mut b);
    assert_desk([&a, &b], &[(1, 1.0), (2, 2.0), (3, 3.0)]);
}

/// The layout itself was only renamed elsewhere: bringing it back for its drawings must not make
/// the two names into two layouts.
#[test]
fn a_layout_brought_back_on_two_devices_stays_one() {
    let (cloud, mut a, mut b) = agreed(&[desk(LINES)]);
    for name in ["layout.10", "layoutdrawing.10.1.1", "layoutdrawing.10.1.2"] {
        cloud.delete_from_elsewhere(name, "Mac C");
    }
    put_layouts(&a, &[layout(10, "Renamed", &[(1, "BTC", LINES)])]);
    put_layouts(&b, &[desk(&[(1, 1.0), (2, 2.0), (3, 3.0)])]);
    for _ in 0..2 {
        b.core.request_sync();
        b.run();
    }
    settle(&mut a, &mut b);
    for mac in [&a, &b] {
        let layouts = rows(mac, "saved_view");
        assert_eq!(layouts.len(), 1, "{layouts:?}");
        assert_eq!(layouts[0]["name"], "Renamed");
        assert_eq!(drawings_of(&layouts[0], 1).len(), 3);
    }
}

/// The other device removes a chart that holds a line it has never seen.
#[test]
fn a_line_on_a_chart_removed_elsewhere_is_kept_in_a_copy_of_the_layout() {
    let two = |second: &[(u64, f64)]| layout(10, "Desk", &[(1, "BTC", LINES), (2, "ETH", second)]);
    let (_cloud, mut a, mut b) = agreed(&[two(&[(5, 5.0)])]);
    put_layouts(&a, &[desk(LINES)]);
    a.core.request_sync();
    a.run();
    put_layouts(&b, &[two(&[(5, 5.0), (6, 6.0)])]);
    settle(&mut a, &mut b);
    for mac in [&a, &b] {
        let layouts = rows(mac, "saved_view");
        assert_eq!(layouts.len(), 2, "{layouts:?}");
        let original = layouts.iter().find(|l| l["name"] == "Desk").unwrap();
        assert_eq!(original["charts"].as_array().unwrap().len(), 1);
        let copy = layouts.iter().find(|l| l["name"] != "Desk").unwrap();
        assert_eq!(drawings_of(copy, 2).len(), 2);
        assert_eq!(outbox_len(mac), 0);
    }
}

// MARK: Unreadable tables

#[test]
fn the_deletion_of_a_layout_or_a_line_waits_for_a_table_that_cannot_be_rewritten() {
    for left in [vec![], vec![desk(&[(1, 1.0)])]] {
        let (_cloud, mut a, mut b) = agreed(&[desk(LINES)]);
        let raw = |sql: &str| b.store.lock().unwrap().execute_raw(sql).unwrap();
        raw(
            "INSERT INTO saved_view (id, position, payload) VALUES ('999', 1, '{\"future\": true}')",
        );
        put_layouts(&a, &left);
        a.core.request_sync();
        a.run();
        b.core.request_sync();
        b.run();
        assert_eq!(rows(&b, "saved_view").len(), 2);
        let kept = b.store.lock().unwrap().inbox().unwrap();
        assert!(!kept.is_empty() && kept.iter().all(|r| r.reason == DELETE_PENDING));

        let raw = |sql: &str| b.store.lock().unwrap().execute_raw(sql).unwrap();
        raw("DELETE FROM saved_view WHERE id = '999'");
        apply_waiting(&mut b);
        settle(&mut a, &mut b);
        for mac in [&a, &b] {
            let layouts = rows(mac, "saved_view");
            assert_eq!(layouts.len(), left.len());
            assert!(layouts.iter().all(|l| drawings_of(l, 1) == [(1, 1.0)]));
        }
        assert!(b.store.lock().unwrap().inbox().unwrap().is_empty());
    }
}

// MARK: Joining again

#[test]
fn a_layout_deleted_elsewhere_while_unpaired_goes_unless_it_was_drawn_on() {
    for drawn in [false, true] {
        let (cloud, mut a, mut b) = agreed(&[desk(LINES)]);
        unpair(&mut b);
        put_layouts(&a, &[]);
        settle_one(&mut a);
        let mine: &[(u64, f64)] = &[(1, 1.0), (2, 2.0), (3, 3.0)];
        if drawn {
            put_layouts(&b, &[desk(mine)]);
        }
        rejoin(&mut b, &cloud, "Mac B");
        settle(&mut a, &mut b);
        if drawn {
            assert_desk([&a, &b], mine);
        } else {
            assert_no_layouts(&cloud, [&a, &b]);
        }
    }
}

#[test]
fn a_layout_deleted_here_while_unpaired_goes_unless_it_was_changed_elsewhere() {
    for changed in [false, true] {
        let (cloud, mut a, mut b) = agreed(&[desk(LINES)]);
        unpair(&mut b);
        put_layouts(&b, &[]);
        if changed {
            put_layouts(&a, &[layout(10, "Desk", &[(1, "ETH", LINES)])]);
            settle_one(&mut a);
        }
        rejoin(&mut b, &cloud, "Mac B");
        settle(&mut a, &mut b);
        if changed {
            assert_desk([&a, &b], LINES);
        } else {
            assert_no_layouts(&cloud, [&a, &b]);
        }
    }
}

#[test]
fn a_line_deleted_on_either_side_while_unpaired_does_not_return() {
    for here in [false, true] {
        let (cloud, mut a, mut b) = agreed(&[desk(LINES)]);
        unpair(&mut b);
        put_layouts(if here { &b } else { &a }, &[desk(&[(1, 1.0)])]);
        settle_one(&mut a);
        rejoin(&mut b, &cloud, "Mac B");
        settle(&mut a, &mut b);
        assert_desk([&a, &b], &[(1, 1.0)]);
    }
}

/// Most layouts gone at once is asked about, as when paired, and what was drawn on them with it.
#[test]
fn many_layouts_deleted_while_unpaired_wait_to_be_confirmed_with_their_drawings() {
    let many: Vec<Raw> = (10..16)
        .map(|id| layout(id, "Desk", &[(1, "BTC", LINES)]))
        .collect();
    let (cloud, mut a, mut b) = agreed(&many);
    unpair(&mut b);
    put_layouts(&b, &[]);
    let names = cloud.names();
    rejoin(&mut b, &cloud, "Mac B");
    settle(&mut a, &mut b);
    assert_eq!(cloud.names(), names);
    assert_eq!(rows(&a, "saved_view").len(), 6);
    let queued = b.outbox();
    assert_eq!(queued.len(), 18);
    assert!(queued.iter().all(|row| row.state == OutboxState::Held));
}

/// Pairing again and leaving at the merge review agrees on nothing new.
#[test]
fn leaving_at_the_merge_review_keeps_what_was_agreed_before() {
    let (cloud, mut a, mut b) = agreed(&[desk(LINES)]);
    unpair(&mut b);
    put_layouts(&a, &[layout(10, "Desk", &[(1, "ETH", LINES)])]);
    settle_one(&mut a);
    pair_again(&mut b, &cloud, "Mac B");
    b.run();
    unpair(&mut b);
    rejoin(&mut b, &cloud, "Mac B");
    settle(&mut a, &mut b);
    assert_desk([&a, &b], LINES);
}

fn settle_one(mac: &mut Mac) {
    for _ in 0..3 {
        mac.core.request_sync();
        mac.run();
    }
}

// MARK: What was already queued

#[test]
fn what_is_queued_waits_while_its_category_is_off_and_goes_when_it_returns() {
    let (cloud, mut a, mut b) = agreed(&[desk(LINES)]);
    let before = cloud.record("layout.10").unwrap().payload;
    a.core.transport_mut().offline = true;
    put_layouts(&a, &[layout(10, "Private", &[(1, "BTC", &[(1, 1.0)])])]);
    switch(&mut a, Category::Layouts, false);
    a.core.transport_mut().offline = false;
    a.advance(3_600_000);
    a.store
        .lock()
        .unwrap()
        .set_setting("appTheme", &"dark")
        .unwrap();
    settle(&mut a, &mut b);
    assert!(cloud.names().contains(&"setting.appTheme".to_string()));
    assert_eq!(cloud.record("layout.10").unwrap().payload, before);
    assert_eq!(drawings_of(&rows(&b, "saved_view")[0], 1), LINES);
    // Nothing here is waiting for the network, so nothing is said to be.
    assert_eq!(a.core.status().pending, 0);
    assert_eq!(a.store.lock().unwrap().outbox_counts().unwrap().0, 0);
    assert_eq!(a.phase(), Phase::UpToDate);

    switch(&mut a, Category::Layouts, true);
    settle(&mut a, &mut b);
    for mac in [&a, &b] {
        let layouts = rows(mac, "saved_view");
        assert_eq!(layouts[0]["name"], json!("Private"));
        assert_eq!(drawings_of(&layouts[0], 1), [(1, 1.0)]);
        assert_eq!(outbox_len(mac), 0);
    }
}

/// Run the same rejoin, loss and recovery cases over all three transports.
fn clouds() -> [MockCloud; 3] {
    [
        MockCloud::new(),
        MockCloud::journal(),
        MockCloud::direct(crate::sync::hub::Hub::memory(crate::clock::now_ms)),
    ]
}

#[test]
fn removing_and_readding_a_study_syncs_all_intervals_before_one_save() {
    use crate::model::indicators::intervals::{Intervals, Rule};
    use crate::model::{BuiltIn, SavedView};
    use local_charts_market_core::Timeframe;
    use std::num::NonZeroU64;

    let ema = BuiltIn::Ema;
    let read = |mac: &Mac| mac.store.lock().unwrap().saved_view(10).unwrap();
    for cloud in clouds() {
        let mut view: SavedView = serde_json::from_value(desk(&[]).0).unwrap();
        let config = &mut view.charts[0].indicators;
        ema.set_applied(config, true);
        ema.set_rule(
            config,
            Rule {
                intervals: Intervals::Only([Timeframe::MINUTE_15].into()),
                link: NonZeroU64::new(7),
            },
        );
        let saved = Raw(serde_json::to_value(&view).unwrap());
        let (_, mut a, mut b) = agreed_over(cloud, &[saved]);
        assert!(
            !read(&b).charts[0]
                .indicators
                .drawn_on(Some(Timeframe::DAY_1))
                .show_ema
        );

        let mut changed = read(&a);
        let config = &mut changed.charts[0].indicators;
        ema.set_applied(config, false);
        ema.set_applied(config, true);
        ema.set_rule(config, Rule::default());
        a.store
            .lock()
            .unwrap()
            .replace_saved_views(&[changed])
            .unwrap();
        settle(&mut a, &mut b);
        for mac in [&a, &b] {
            assert_eq!(outbox_len(mac), 0);
            let config = &read(mac).charts[0].indicators;
            assert!(
                config.drawn_on(Some(Timeframe::DAY_1)).show_ema,
                "the old interval filter returned after sync"
            );
            assert_eq!(ema.link(config), None);
        }
    }
}

/// The app deletes what is shared on a layout with it.
fn delete_layout_with(mac: &Mac, drawings: &[u64]) {
    let store = mac.store.lock().unwrap();
    store
        .in_transaction(|| {
            store.replace_documents::<Raw>("saved_view", &[])?;
            store.remove_synced_drawings(drawings)
        })
        .unwrap();
}

#[test]
fn a_layout_renamed_and_sent_before_its_deletion_is_heard_of_keeps_its_drawings() {
    for cloud in clouds() {
        let many: Vec<(u64, f64)> = (1..=150).map(|id| (id, 1.0)).collect();
        let (_cloud, mut a, mut b) = agreed_over(cloud, &[desk(&many)]);
        put_layouts(&a, &[]);
        a.core.request_sync();
        a.run();
        put_layouts(&b, &[layout(10, "Renamed", &[(1, "BTC", &many)])]);
        // Uploads at once, and hears that there is nothing to save over.
        b.run();
        b.advance(60_000);
        settle(&mut a, &mut b);
        for mac in [&a, &b] {
            let layouts = rows(mac, "saved_view");
            assert_eq!(layouts.len(), 1);
            assert_eq!(layouts[0]["name"], "Renamed");
            assert_eq!(drawings_of(&layouts[0], 1).len(), 150);
        }
    }
}

#[test]
fn the_deletion_of_a_layout_with_many_drawings_is_never_seen_in_part() {
    for cloud in clouds() {
        for events in 0..10 {
            let many: Vec<(u64, f64)> = (1..=250).map(|id| (id, 1.0)).collect();
            let kept = layout(11, "Kept", &[(1, "BTC", &[])]);
            let (cloud, mut a, mut b) = agreed_over(cloud.clone(), &[]);
            // Drawn by the one that hears of the deletion.
            put_layouts(&b, &[desk(&many), kept.clone()]);
            settle(&mut a, &mut b);
            settle(&mut a, &mut b);
            put_layouts(&a, std::slice::from_ref(&kept));
            a.sync_until_killed(events);
            b.core.request_sync();
            b.run();
            a.relaunch(&cloud, "Mac A");
            a.start();
            settle(&mut a, &mut b);
            for mac in [&a, &b] {
                let layouts = rows(mac, "saved_view");
                assert_eq!(layouts.len(), 1, "after {events}: {}", layouts[0]["name"]);
            }
            put_layouts(&a, &[]);
            settle(&mut a, &mut b);
        }
    }
}

#[test]
fn a_shared_drawing_stays_on_a_layout_that_outlives_its_deletion() {
    for cloud in clouds() {
        let (_cloud, mut a, mut b) = agreed_over(cloud, &[desk(LINES)]);
        let line = shared(1, Scope::Layout(10), 5.0);
        put_shared(&a, std::slice::from_ref(&line));
        settle(&mut a, &mut b);
        for change in [
            layout(10, "Renamed", &[(1, "BTC", LINES)]),
            layout(10, "Renamed", &[(1, "BTC", &[(1, 1.0), (2, 9.0)])]),
        ] {
            for off in [false, true] {
                if off {
                    switch(&mut a, Category::Layouts, false);
                }
                put_layouts(&b, std::slice::from_ref(&change));
                b.run();
                delete_layout_with(&a, &[line.id]);
                if off {
                    switch(&mut a, Category::Layouts, true);
                }
                settle(&mut a, &mut b);
                settle(&mut a, &mut b);
                for mac in [&a, &b] {
                    let layouts = rows(mac, "saved_view");
                    assert_eq!(layouts.len(), 1);
                    assert_eq!(drawings_of(&layouts[0], 1).len(), 2);
                    assert_eq!(held(mac), std::slice::from_ref(&line));
                }
                put_layouts(&b, &[layout(10, "Again", &[(1, "BTC", LINES)])]);
                settle(&mut a, &mut b);
                settle(&mut a, &mut b);
            }
        }
    }
}

#[test]
fn a_journal_layout_copy_keeps_its_own_shared_drawings_on_all_devices() {
    let (cloud, mut a, mut b) = agreed_over(MockCloud::journal(), &[desk(LINES)]);
    let mut local = shared(1, Scope::Layout(10), 5.0);
    let global = shared(2, Scope::Global, 10.0);
    put_shared(&a, &[local.clone(), global.clone()]);
    settle(&mut a, &mut b);

    for (device, symbol) in [(&a, "AAA"), (&b, "BBB")] {
        put_layouts(
            device,
            &[layout(10, "Desk", &[(1, "BTC", LINES), (2, symbol, &[])])],
        );
    }
    cloud.separate_mirrors(|| settle_one(&mut a), || settle_one(&mut b));
    settle(&mut a, &mut b);

    let mut c = third(&cloud);
    settle_three([&mut a, &mut b, &mut c]);
    for device in [&a, &b, &c] {
        let layouts = rows(device, "saved_view");
        assert_eq!(layouts.len(), 2);
        for view in &layouts {
            assert_eq!(drawings_of(view, 1), LINES);
        }
        let copy = layouts
            .iter()
            .map(|view| view["id"].as_u64().unwrap())
            .find(|id| *id != 10)
            .unwrap();
        let drawings = held(device);
        assert_eq!(drawings.len(), 3, "one global rectangle and one per layout");
        assert!(drawings.contains(&local) && drawings.contains(&global));
        let fork = drawings
            .iter()
            .find(|row| row.scope == Scope::Layout(copy))
            .unwrap();
        assert_ne!(fork.id, local.id);
        assert!(fork.is_sound());
        assert_eq!(fork.drawing.clone().with_id(local.id), local.drawing);
        assert_eq!(drawings, held(&a));
        assert_eq!(outbox_len(device), 0);
    }

    // Editing the original does not change the copy.
    let before = held(&c);
    local.z += 10;
    put_shared(&b, std::slice::from_ref(&local));
    settle_three([&mut a, &mut b, &mut c]);
    for device in [&a, &b, &c] {
        let drawings = held(device);
        assert_eq!(drawings.len(), 3);
        assert!(drawings.contains(&local));
        assert!(
            before
                .iter()
                .filter(|row| row.id != local.id)
                .all(|row| drawings.contains(row))
        );
    }
}

#[test]
fn joining_again_after_a_chart_was_removed_elsewhere_makes_no_copy() {
    for cloud in clouds() {
        let two = |name, second: &[(u64, f64)]| {
            layout(10, name, &[(1, "BTC", LINES), (2, "ETH", second)])
        };
        let (cloud, mut a, mut b) = agreed_over(cloud, &[]);
        // The one that stays drew it, and the one that leaves has seen it.
        put_layouts(&b, &[two("Desk", &[(3, 3.0)])]);
        settle(&mut a, &mut b);
        settle(&mut a, &mut b);
        unpair(&mut a);
        put_layouts(&b, &[desk(LINES)]);
        settle_one(&mut b);
        rejoin(&mut a, &cloud, "Mac A");
        settle(&mut a, &mut b);
        assert_desk([&a, &b], LINES);
    }
}

#[test]
fn two_devices_holding_the_losing_layout_copy_each_shared_drawing_once() {
    let (cloud, mut a, mut b) = agreed_over(MockCloud::journal(), &[desk(LINES)]);
    let local = shared(1, Scope::Layout(10), 5.0);
    put_shared(&a, std::slice::from_ref(&local));
    settle(&mut a, &mut b);
    let mut c = third(&cloud);

    let change = |device: &Mac, symbol: &str| {
        put_layouts(
            device,
            &[layout(10, "Desk", &[(1, "BTC", LINES), (2, symbol, &[])])],
        );
    };
    cloud.separate_mirrors(
        || {
            change(&a, "AAA");
            settle(&mut a, &mut b);
            assert_eq!(rows(&b, "saved_view")[0]["charts"][1]["symbol"], "AAA");
        },
        || {
            // A higher revision on the other mirror wins the original layout.
            change(&c, "BBB");
            settle_one(&mut c);
            change(&c, "CCC");
            settle_one(&mut c);
        },
    );
    // Both readers receive the same conflict before hearing from each other.
    cloud.separate_mirrors(|| settle_one(&mut a), || settle_one(&mut b));
    settle_three([&mut a, &mut b, &mut c]);

    for device in [&a, &b, &c] {
        let layouts = rows(device, "saved_view");
        assert_eq!(layouts.len(), 2);
        let original = layouts.iter().find(|row| row["id"] == 10).unwrap();
        assert_eq!(original["charts"][1]["symbol"], "CCC");
        let drawings = held(device);
        assert_eq!(drawings.len(), 2, "only one copy of the shared drawing");
        assert!(drawings.contains(&local));
        assert_eq!(drawings, held(&a));
        assert_eq!(outbox_len(device), 0);
    }
}

#[test]
fn a_deletion_that_was_never_sent_still_holds_after_joining_again() {
    for cloud in clouds() {
        let (cloud, mut a, mut b) = agreed_over(cloud, &[desk(LINES)]);
        a.core.transport_mut().offline = true;
        put_layouts(&a, &[]);
        a.core.request_sync();
        a.run();
        unpair(&mut a);
        rejoin(&mut a, &cloud, "Mac A");
        settle(&mut a, &mut b);
        for mac in [&a, &b] {
            assert!(rows(mac, "saved_view").is_empty());
        }
    }
}

#[test]
fn repeated_offline_merges_respect_removals_from_the_last_shared_list() {
    for favorites in [false, true] {
        let (cloud, mut a, mut b) = agreed_over(MockCloud::journal(), &[]);
        put(&a, &[watchlist(20, "Tech", &[(1, "AAA")], favorites)]);
        settle(&mut a, &mut b);

        let mut round = |left: &[(u64, &str)], right: &[(u64, &str)], expected: &[&str]| {
            put(&a, &[watchlist(20, "Tech", left, favorites)]);
            put(&b, &[watchlist(20, "Tech", right, favorites)]);
            cloud.separate_mirrors(|| settle_one(&mut a), || settle_one(&mut b));
            settle(&mut a, &mut b);
            for mac in [&a, &b] {
                let mut shown = symbols(&rows(mac, "watchlist")[0]);
                shown.sort();
                assert_eq!(shown, expected, "favorites: {favorites}");
                assert_eq!(outbox_len(mac), 0);
            }
        };
        round(
            &[(1, "AAA"), (2, "BBB")],
            &[(1, "AAA"), (3, "CCC")],
            &["AAA", "BBB", "CCC"],
        );
        // Both removals are relative to the merged list the devices saw,
        // though neither individual packet contains both removed markets.
        round(
            &[(1, "AAA"), (4, "DDD")],
            &[(1, "AAA"), (2, "BBB"), (3, "CCC"), (5, "EEE")],
            &["AAA", "DDD", "EEE"],
        );
        round(
            &[(1, "AAA"), (4, "DDD"), (6, "FFF")],
            &[(1, "AAA"), (5, "EEE"), (7, "GGG")],
            &["AAA", "FFF", "GGG"],
        );
    }
}

#[test]
fn a_device_that_wins_the_stamp_still_accepts_the_other_mirrors_offline_additions() {
    for favorites in [false, true] {
        for (edit_again, leaves) in [(false, false), (true, false), (false, true), (true, true)] {
            let list = |markets| watchlist(20, "Tech", markets, favorites);
            let (cloud, mut a, mut b) = agreed_over(MockCloud::journal(), &[]);
            put(&a, &[list(&[(1, "AAA")])]);
            settle(&mut a, &mut b);
            assert_eq!(symbols(&rows(&b, "watchlist")[0]), ["AAA"]);

            // Two edits give A the higher revision regardless of clock or device id.
            // Both uploads are acknowledged against the same original list.
            put(&a, &[list(&[(1, "AAA"), (2, "BBB")])]);
            put(&a, &[list(&[(1, "AAA"), (2, "BBB"), (3, "CCC")])]);
            put(&b, &[list(&[(1, "AAA"), (4, "DDD")])]);
            cloud.separate_mirrors(|| settle_one(&mut a), || settle_one(&mut b));
            assert_eq!(outbox_len(&a) + outbox_len(&b), 0);
            assert_eq!(symbols(&rows(&a, "watchlist")[0]), ["AAA", "BBB", "CCC"]);
            assert_eq!(symbols(&rows(&b, "watchlist")[0]), ["AAA", "DDD"]);

            // A sees the merged record first. It is not an echo of A's upload.
            let mut expected = vec!["AAA", "BBB", "CCC", "DDD"];
            if leaves {
                unpair(&mut a);
            }
            if edit_again {
                put(
                    &a,
                    &[list(&[(1, "AAA"), (2, "BBB"), (3, "CCC"), (5, "EEE")])],
                );
                expected.push("EEE");
            }
            if leaves {
                rejoin(&mut a, &cloud, "Mac A");
            }
            settle(&mut a, &mut b);
            for mac in [&a, &b] {
                let mut shown = symbols(&rows(mac, "watchlist")[0]);
                shown.sort();
                assert_eq!(
                    shown, expected,
                    "favorites {favorites}, edited again {edit_again}, rejoined {leaves}"
                );
                assert_eq!(outbox_len(mac), 0);
            }
        }
    }
}

#[test]
fn lists_changed_on_both_sides_while_unpaired_are_merged_as_after_a_time_offline() {
    for cloud in clouds() {
        for favorites in [false, true] {
            let list = |markets| watchlist(20, "Tech", markets, favorites);
            let (cloud, mut a, mut b) = agreed_over(cloud.clone(), &[]);
            put(&a, &[list(&[(1, "AAA"), (2, "BBB")])]);
            settle(&mut a, &mut b);
            settle(&mut a, &mut b);
            unpair(&mut a);
            put(&a, &[list(&[(1, "AAA"), (3, "CCC")])]);
            put(&b, &[list(&[(1, "AAA"), (2, "BBB"), (4, "DDD")])]);
            settle_one(&mut b);
            rejoin(&mut a, &cloud, "Mac A");
            settle(&mut a, &mut b);
            for mac in [&a, &b] {
                let mut shown = symbols(&rows(mac, "watchlist")[0]);
                shown.sort();
                assert_eq!(shown, ["AAA", "CCC", "DDD"], "favorites: {favorites}");
            }
            put(&a, &[]);
            settle(&mut a, &mut b);
        }
    }
}

#[test]
fn an_upload_whose_confirmation_was_lost_is_known_as_ones_own() {
    for cloud in clouds() {
        for (leaves, deletes) in [(false, false), (false, true), (true, false), (true, true)] {
            let (cloud, mut a, mut b) = agreed_over(cloud.clone(), &[desk(LINES)]);
            put_layouts(&a, &[desk(&[(1, 1.0), (2, 2.0), (3, 3.0)])]);
            cloud.inject(Fault::ReplyLost);
            a.core.request_sync();
            a.run();
            settle_one(&mut b);
            assert_desk([&b, &b], &[(1, 1.0), (2, 2.0), (3, 3.0)]);
            let now: &[(u64, f64)] = match deletes {
                true => LINES,
                false => &[(1, 1.0), (2, 2.0), (3, 9.0)],
            };
            if leaves {
                unpair(&mut a);
                put_layouts(&a, &[desk(now)]);
                rejoin(&mut a, &cloud, "Mac A");
            } else {
                put_layouts(&a, &[desk(now)]);
            }
            a.advance(3_600_000);
            settle(&mut a, &mut b);
            assert_desk([&a, &b], now);
            put_layouts(&a, &[]);
            settle(&mut a, &mut b);
        }
    }
}

#[test]
fn what_is_only_looked_at_while_joining_again_is_not_a_change() {
    for cloud in clouds() {
        let (cloud, mut a, mut b) = agreed_over(cloud, &[desk(LINES)]);
        unpair(&mut a);
        put_layouts(&b, &[desk(&LINES[..1])]);
        settle_one(&mut b);
        pair_again(&mut a, &cloud, "Mac A");
        a.run();
        // Another layout is saved while the merge is being looked at, and this one with it.
        put_layouts(&a, &[desk(LINES), layout(11, "New", &[(1, "ETH", &[])])]);
        a.run();
        approve(&mut a);
        settle(&mut a, &mut b);
        for mac in [&a, &b] {
            let layouts = rows(mac, "saved_view");
            assert_eq!(layouts.len(), 2);
            assert_eq!(drawings_of(&layouts[0], 1), &LINES[..1]);
        }
    }
}

#[test]
fn what_was_deleted_with_the_category_off_stays_deleted_though_its_upload_was_not_confirmed() {
    for cloud in clouds() {
        let (cloud, mut a, mut b) = agreed_over(cloud, &[layout(11, "Kept", &[(1, "ETH", &[])])]);
        let kept = rows(&a, "saved_view").remove(0);
        put_layouts(&a, &[Raw(kept.clone()), desk(LINES)]);
        cloud.inject(Fault::ReplyLost);
        a.core.request_sync();
        a.run();
        switch(&mut a, Category::Layouts, false);
        a.advance(3_600_000);
        settle_one(&mut a);
        put_layouts(&a, &[Raw(kept)]);
        settle_one(&mut a);
        switch(&mut a, Category::Layouts, true);
        settle(&mut a, &mut b);
        settle(&mut a, &mut b);
        for mac in [&a, &b] {
            assert_eq!(rows(mac, "saved_view").len(), 1);
        }
    }
}

#[test]
fn a_change_undone_before_its_confirmation_was_lost_is_undone_everywhere() {
    for cloud in clouds() {
        let (cloud, mut a, mut b) = agreed_over(cloud, &[desk(LINES)]);
        put_layouts(&a, &[layout(10, "Renamed", &[(1, "BTC", LINES)])]);
        cloud.inject(Fault::ReplyLost);
        a.core.request_sync();
        a.run();
        settle_one(&mut b);
        put_layouts(&a, &[desk(LINES)]);
        a.advance(3_600_000);
        settle(&mut a, &mut b);
        assert_desk([&a, &b], LINES);
    }
}

#[test]
fn an_edit_that_lost_is_not_sent_again_as_a_new_version() {
    for cloud in clouds() {
        let (_cloud, mut a, mut b) = agreed_over(cloud, &[desk(LINES)]);
        a.core.transport_mut().offline = true;
        put_layouts(&a, &[layout(10, "Lost", &[(1, "BTC", LINES)])]);
        a.core.request_sync();
        a.run();
        switch(&mut a, Category::Layouts, false);
        a.core.transport_mut().offline = false;
        std::thread::sleep(std::time::Duration::from_millis(5));
        put_layouts(&b, &[layout(10, "Won", &[(1, "BTC", LINES)])]);
        settle_one(&mut b);
        settle_one(&mut a);
        switch(&mut a, Category::Layouts, true);
        assert!(a.outbox().iter().all(|row| row.sync_id != "10"));
    }
}

// MARK: Uploads that arrived without an answer

/// What was taken off a list again is known by what was sent, though somebody has changed the list
/// since and the upload itself is not seen any more.
#[test]
fn a_market_removed_again_after_an_unanswered_upload_stays_removed() {
    for cloud in clouds() {
        for leaves in [false, true] {
            let list = |markets| watchlist(20, "Tech", markets, false);
            let (cloud, mut a, mut b) = agreed_over(cloud.clone(), &[]);
            put(&a, &[list(&[(1, "AAA")])]);
            settle(&mut a, &mut b);
            put(&a, &[list(&[(1, "AAA"), (2, "BBB")])]);
            cloud.inject(Fault::ReplyLost);
            a.core.request_sync();
            a.run();
            settle_one(&mut b);
            put(&b, &[list(&[(1, "AAA"), (2, "BBB"), (3, "CCC")])]);
            settle_one(&mut b);
            if leaves {
                unpair(&mut a);
            }
            put(&a, &[list(&[(1, "AAA")])]);
            if leaves {
                rejoin(&mut a, &cloud, "Mac A");
            }
            a.advance(3_600_000);
            settle(&mut a, &mut b);
            for mac in [&a, &b] {
                assert_eq!(symbols(&rows(mac, "watchlist")[0]), ["AAA", "CCC"]);
                assert_eq!(outbox_len(mac), 0);
            }
            put(&a, &[]);
            settle(&mut a, &mut b);
        }
    }
}

/// The pairing is removed when only a part of what was brought back has been sent.
#[test]
fn a_layout_half_brought_back_when_the_pairing_was_removed_has_all_its_drawings() {
    for cloud in clouds() {
        let (cloud, mut a, mut b) = agreed_over(cloud, &[desk(LINES)]);
        switch(&mut b, Category::Layouts, false);
        put_layouts(&a, &[]);
        settle_one(&mut a);
        settle_one(&mut b);
        let mut many = LINES.to_vec();
        many.extend((100..250).map(|id| (id, 3.0)));
        put_layouts(&b, &[desk(&many)]);
        switch(&mut b, Category::Layouts, true);
        // Of the uploads the first hundred arrive.
        cloud.inject(Fault::ReplyLost);
        b.run();
        unpair(&mut b);
        rejoin(&mut b, &cloud, "Mac B");
        b.advance(3_600_000);
        settle(&mut a, &mut b);
        assert_desk([&a, &b], &many);
    }
}

fn third(cloud: &MockCloud) -> Mac {
    let mut mac = mac(cloud, "Mac C", "acct", Some("acct"));
    mac.apply = true;
    mac.core.start();
    settle_one(&mut mac);
    mac
}

fn settle_three(macs: [&mut Mac; 3]) {
    let [a, b, c] = macs;
    for _ in 0..4 {
        settle_one(a);
        settle_one(b);
        settle_one(c);
    }
}

/// The line comes from one device, the deletion of the layout from two, and the one that keeps the
/// layout hears of the line last.
#[test]
fn a_line_that_arrives_on_a_layout_being_brought_back_stays_on_it() {
    for cloud in clouds() {
        let (cloud, mut a, mut b) = agreed_over(cloud, &[desk(LINES)]);
        let mut c = third(&cloud);
        put_layouts(&c, &[]);
        settle_one(&mut c);
        // Uploads at once, and has not heard of the deletion.
        put_layouts(&a, &[desk(&[(1, 1.0), (2, 2.0), (3, 3.0)])]);
        a.run();
        switch(&mut b, Category::Layouts, false);
        settle_one(&mut b);
        put_layouts(&b, &[desk(&[(1, 1.0), (2, 2.0), (4, 4.0)])]);
        put_layouts(&a, &[]);
        settle_one(&mut a);
        switch(&mut b, Category::Layouts, true);
        settle_three([&mut a, &mut b, &mut c]);
        let all = [(1, 1.0), (2, 2.0), (3, 3.0), (4, 4.0)];
        assert_desk([&a, &b], &all);
        assert_desk([&c, &c], &all);
    }
}

/// The journal says which deletions went together. The one that keeps the layout never had one of
/// its lines, and took another off itself.
#[test]
fn a_layout_kept_by_a_device_that_lacks_a_line_has_that_line_but_none_it_deleted() {
    for twice in [false, true] {
        let (cloud, mut a, mut b) = agreed_over(MockCloud::journal(), &[desk(LINES)]);
        let line = shared(1, Scope::Layout(10), 5.0);
        put_shared(&a, std::slice::from_ref(&line));
        settle_one(&mut a);
        let mut c = third(&cloud);
        put_layouts(&a, &[desk(&[(1, 1.0), (2, 2.0), (3, 3.0)])]);
        if twice {
            // Another has deleted the layout already.
            delete_layout_with(&c, &[line.id]);
            settle_one(&mut c);
            a.run();
        } else {
            settle_one(&mut a);
        }
        delete_layout_with(&a, &[line.id]);
        settle_one(&mut a);
        put_layouts(&b, &[desk(&[(2, 2.0), (4, 4.0)])]);
        settle_three([&mut b, &mut a, &mut c]);
        assert_desk([&a, &b], &[(2, 2.0), (3, 3.0), (4, 4.0)]);
        assert_desk([&c, &c], &[(2, 2.0), (3, 3.0), (4, 4.0)]);
        for mac in [&a, &b, &c] {
            assert_eq!(held(mac), std::slice::from_ref(&line));
        }
    }
}

/// The deletion arrived, and the device that made it has yet to hear so when it learns that the
/// layout is back, before the drawing shared on it is.
#[test]
fn a_shared_drawing_brought_back_after_its_layout_is_not_deleted_again() {
    for cloud in clouds() {
        let many: Vec<(u64, f64)> = (1..=150).map(|id| (id, 1.0)).collect();
        let (cloud, mut a, mut b) = agreed_over(cloud, &[desk(&many)]);
        let line = shared(1, Scope::Layout(10), 5.0);
        put_shared(&a, std::slice::from_ref(&line));
        settle(&mut a, &mut b);
        switch(&mut b, Category::Layouts, false);
        delete_layout_with(&a, &[line.id]);
        for _ in 0..3 {
            cloud.inject(Fault::ReplyLost);
        }
        a.core.request_sync();
        a.run();
        settle_one(&mut b);
        put_layouts(&b, &[layout(10, "Renamed", &[(1, "BTC", &many)])]);
        switch(&mut b, Category::Layouts, true);
        // Of the uploads the first hundred arrive.
        cloud.inject(Fault::ReplyLost);
        b.run();
        a.advance(3_600_000);
        settle_one(&mut a);
        b.advance(3_600_000);
        settle(&mut a, &mut b);
        settle(&mut a, &mut b);
        for mac in [&a, &b] {
            assert_eq!(drawings_of(&rows(mac, "saved_view")[0], 1).len(), 150);
            assert_eq!(held(mac), std::slice::from_ref(&line));
        }
    }
}

/// The fetch that hands back what was deleted along with the layout runs while the category is off.
#[test]
fn a_shared_drawing_handed_back_while_its_category_is_off_returns_with_its_layout() {
    for cloud in clouds() {
        let (cloud, mut a, mut b) = agreed_over(cloud, &[desk(LINES)]);
        let line = shared(1, Scope::Layout(10), 5.0);
        put_shared(&a, std::slice::from_ref(&line));
        settle(&mut a, &mut b);
        switch(&mut b, Category::Layouts, false);
        let drawn = [(1, 1.0), (2, 2.0), (3, 3.0)];
        put_layouts(&a, &[desk(&drawn)]);
        settle(&mut a, &mut b);
        delete_layout_with(&b, &[line.id]);
        b.core.transport_mut().offline = true;
        switch(&mut b, Category::Layouts, true);
        switch(&mut b, Category::Layouts, false);
        b.core.transport_mut().offline = false;
        settle_one(&mut b);
        switch(&mut b, Category::Layouts, true);
        settle(&mut a, &mut b);
        assert_desk([&a, &b], &drawn);
        for mac in [&a, &b] {
            assert_eq!(held(mac), std::slice::from_ref(&line));
        }
        // Deleted now, it is a deletion like any other.
        super::synced::remove(&b, std::slice::from_ref(&line));
        settle(&mut a, &mut b);
        assert!(held(&a).is_empty() && held(&b).is_empty());
        drop(cloud);
    }
}
