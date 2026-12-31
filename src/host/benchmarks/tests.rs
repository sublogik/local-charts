use super::*;
use crate::model::panel::benchmarks::{DataPoint, Horizon};
use crate::store::Store;
use local_charts_market_core::calendar::days_from_civil;
use std::sync::{Arc, Mutex};

fn memory_store() -> SharedStore {
    Arc::new(Mutex::new(Store::open_in_memory().expect("in-memory store")))
}

#[test]
fn hide_show_persists_across_host_instances_in_sqlite() {
    let store = memory_store();
    {
        let mut host = BenchmarksHost::new(store.clone());
        assert_eq!(host.prefs().hidden_series_count(CATALOG), 0);

        host.hide_series("comm_wti");
        host.hide_category(Industry::Metals, "Precious Metals");
        host.hide_industry(Industry::Crypto);
        assert!(host.prefs().is_series_hidden(series_by_id("comm_wti").unwrap()));
        assert!(host.prefs().is_series_hidden(series_by_id("comm_gold").unwrap()));
        assert!(host.prefs().is_series_hidden(series_by_id("defillama_stables").unwrap()));
    }

    // Reopen fresh host on the same SQLite store: all hide rules survive.
    let mut restored = BenchmarksHost::new(store.clone());
    assert!(restored.prefs().is_series_hidden(series_by_id("comm_wti").unwrap()));
    assert!(restored.prefs().is_series_hidden(series_by_id("comm_gold").unwrap()));
    assert!(
        restored
            .prefs()
            .is_series_hidden(series_by_id("defillama_stables").unwrap())
    );

    restored.show_series("comm_wti");
    restored.show_category(Industry::Metals, "Precious Metals");
    restored.show_industry(Industry::Crypto);
    assert_eq!(restored.prefs().hidden_series_count(CATALOG), 0);
}

#[test]
fn optional_key_gates_tier_b_rows_fail_closed_and_activates_on_local_save() {
    let store = memory_store();
    let _ = benchmarks::save_optional_key(OptionalProvider::MemoryIndex, "");
    let mut host = BenchmarksHost::new(store);
    let ddr5 = host.snapshot().row("mem_ddr5_16g").unwrap();
    assert_eq!(
        ddr5.state,
        RowState::KeyRequired(OptionalProvider::MemoryIndex)
    );

    // Entering a local key unlocks MemoryIndex rows immediately.
    let active = host
        .set_optional_key(OptionalProvider::MemoryIndex, "test-local-key-123")
        .unwrap();
    assert!(active);
    assert!(host.snapshot().keys.memory_index);
    let ddr5_after = host.snapshot().row("mem_ddr5_16g").unwrap();
    assert_eq!(ddr5_after.state, RowState::Idle);

    // Removing the key re-gates fail-closed.
    let removed = host
        .set_optional_key(OptionalProvider::MemoryIndex, "")
        .unwrap();
    assert!(!removed);
    assert!(!host.snapshot().keys.memory_index);
    let ddr5_reg = host.snapshot().row("mem_ddr5_16g").unwrap();
    assert_eq!(
        ddr5_reg.state,
        RowState::KeyRequired(OptionalProvider::MemoryIndex)
    );
}

#[test]
fn disk_cache_loads_on_first_poll_and_populates_evolution() {
    let dir = std::env::temp_dir().join(format!(
        "lc-bench-host-test-{}",
        std::process::id()
    ));
    let cache_path = dir.join("cache.json");
    let end_day = days_from_civil(2026, 12, 30);
    let now_ms = end_day * 86_400_000;
    let pts: Vec<DataPoint> = ((end_day - 400)..=end_day)
        .map(|d| DataPoint {
            day: d,
            value: 60.0 + (d - (end_day - 400)) as f64 * 0.05,
        })
        .collect();
    let mut cache = DiskCache::default();
    cache
        .series
        .insert("comm_wti".into(), SeriesHistory::from_unsorted(pts, now_ms));
    cache.save_to(&cache_path).unwrap();

    let store = memory_store();
    let mut host = BenchmarksHost::with_cache_path(store, cache_path.clone());
    let ctx = egui::Context::default();
    // Initial cache & key status load run on background workers (`work_queue`); poll until ready.
    crate::service::work_queue::wait_until("benchmarks disk cache load", || {
        host.poll(&ctx, &["comm_wti"], now_ms + 60_000);
        host.snapshot()
            .row("comm_wti")
            .is_some_and(|r| r.state == RowState::Ready)
    });
    let row = host.snapshot().row("comm_wti").unwrap();
    assert_eq!(row.state, RowState::Ready);
    assert!(row.from_cache);
    assert!(row.evolution.get(Horizon::Y1).is_some());
    assert!(row.evolution.get(Horizon::D7).is_some());
    assert_eq!(host.snapshot().loading_count, 0);

    // Removing a Tier B key purges its entries from the disk cache too.
    let _ = benchmarks::save_optional_key(OptionalProvider::MemoryIndex, "temp-key");
    let mut with_tier_b = DiskCache::load_from(&cache_path);
    with_tier_b.series.insert(
        "mem_ddr5_16g".into(),
        SeriesHistory::from_unsorted([DataPoint { day: end_day, value: 5.5 }], now_ms),
    );
    with_tier_b.save_to(&cache_path).unwrap();
    host.set_optional_key(OptionalProvider::MemoryIndex, "")
        .unwrap();
    crate::service::work_queue::wait_until("benchmarks Tier B cache purge", || {
        !DiskCache::load_from(&cache_path)
            .series
            .contains_key("mem_ddr5_16g")
    });
    assert!(DiskCache::load_from(&cache_path).series.contains_key("comm_wti"));

    let _ = std::fs::remove_dir_all(&dir);
}
