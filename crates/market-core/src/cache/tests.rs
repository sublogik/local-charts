use super::*;
use Class::*;

fn keep(pool: &Budget, class: Class, bytes: usize) -> Resident<Vec<u8>> {
    pool.keep(class, bytes, Arc::new(vec![1; bytes]))
}

#[test]
fn saved_history_leaves_first_and_readers_keep_it_alive() {
    let pool = Budget::new(100);
    let other = keep(&pool, Pictures, 60);
    let a = keep(&pool, SavedHistory, 20);
    let mut b = keep(&pool, Candles, 20);
    let pending = b.get().unwrap();
    assert!(b.contains(&pending) && b.is_pinned());
    assert!(!b.contains(&Arc::new((*pending).clone())));
    b.mark_saved();
    b.mark_saved();
    assert_eq!(pool.bytes(), 100);
    drop(pending);
    assert!(!b.is_pinned());
    let showing = a.get().unwrap();
    let c = keep(&pool, Text, 30);
    assert!(b.get().is_none());
    assert!(other.is_resident() && a.is_resident() && c.is_resident());
    drop(showing);
    let _next = keep(&pool, Candles, 10);
    assert!(!a.is_resident());
    assert_eq!(pool.bytes(), 100);
}

#[test]
fn the_largest_class_lends_room_and_its_recent_hits_survive() {
    let pool = Budget::new(100);
    let name = keep(&pool, Text, 10);
    let first = keep(&pool, Pictures, 30);
    let second = keep(&pool, Pictures, 30);
    let _parsed = keep(&pool, Parsed, 30);
    assert!(first.get().is_some());
    let _new = keep(&pool, Candles, 20);
    assert!(name.is_resident());
    assert!(first.is_resident());
    assert!(second.get().is_none());
    assert_eq!(pool.bytes(), 90);
}

#[test]
fn pins_beat_the_limit_and_releasing_them_allows_trimming() {
    let pool = Budget::new(10);
    let live = Arc::new(vec![1; 20]);
    let entry = pool.keep(Candles, 20, live.clone());
    let second = entry.get().unwrap();
    // A working set over the limit by itself leaves the idle copies their room.
    let idle = keep(&pool, Parsed, 5);
    pool.trim();
    assert!(idle.get().is_some());
    drop(live);
    pool.trim();
    assert_eq!(entry.get().unwrap(), second);
    drop(second);
    pool.trim();
    assert_eq!(pool.bytes(), 5);
    assert!(entry.get().is_none() && idle.get().is_some());
}

#[test]
fn replacement_and_dropping_an_evicted_key_never_remove_the_new_answer() {
    let pool = Budget::new(10);
    let old = keep(&pool, Parsed, 7);
    let replacement = pool.keep(Parsed, 8, Arc::new(vec![2; 8]));
    assert!(old.get().is_none());
    drop(old);
    assert_eq!(pool.bytes(), 8);
    assert_eq!(*replacement.get().unwrap(), vec![2; 8]);
    drop(replacement);
    assert_eq!(pool.bytes(), 0);
}

#[test]
fn a_single_oversized_idle_item_does_not_flush_the_cache() {
    let pool = Budget::new(12);
    let a = keep(&pool, SavedHistory, 12);
    let b = keep(&pool, Parsed, 13);
    assert!(a.get().is_some() && b.get().is_none());
    let live = Arc::new(42);
    let c = pool.keep(Text, usize::MAX, live.clone());
    let d = pool.keep(Text, usize::MAX, live.clone());
    assert_eq!(pool.bytes(), usize::MAX);
    drop(c);
    assert_eq!(pool.bytes(), usize::MAX);
    drop(live);
    pool.trim();
    assert!(d.get().is_none());
    assert_eq!(pool.bytes(), 0);
}

#[test]
fn a_reader_can_cross_an_eviction_and_reenter_the_cache_on_drop() {
    struct OnDrop(Budget);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            let _bytes = self.0.bytes();
        }
    }
    let pool = Budget::new(20);
    let key = pool.keep(SavedHistory, 16, Arc::new(OnDrop(pool.clone())));
    let lease = key.get().unwrap();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..100 {
                    let _other = keep(&pool, Candles, 12);
                    assert!(Arc::ptr_eq(&key.get().unwrap(), &lease));
                }
            });
        }
    });
    drop(lease);
    let other = keep(&pool, Text, 10);
    assert!(other.is_resident() && key.get().is_none());
}

/// A first day of browsing names and thumbnails followed by a large
/// read. Charge realistic payload sizes and time just the eviction.
#[test]
#[ignore = "offline cache pressure benchmark, run with --nocapture"]
fn light_bench_trim() {
    use std::time::Instant;
    let limit = 8 * 1024 * 1024;
    let mut times = [0; 9];
    for elapsed in &mut times {
        let pool = Budget::new(limit);
        let mut held = Vec::new();
        // 60 watchlist rows with an image, texture and name each.
        let mut pins = Vec::new();
        for _ in 0..60 {
            for (class, bytes) in [(Pictures, 2304), (Pictures, 2304), (Text, 128)] {
                let entry = keep(&pool, class, bytes);
                pins.push(entry.get().unwrap());
                held.push(entry);
            }
        }
        for _ in 0..1_500 {
            held.push(keep(&pool, Pictures, 2304));
            held.push(keep(&pool, Text, 128));
        }
        for _ in 0..10 {
            held.push(keep(&pool, Candles, 5_000 * 56));
        }
        assert!(held.iter().all(Resident::is_resident));
        // An active search temporarily needs a large parsed directory.
        let list = Arc::new(vec![1_u8; limit]);
        let start = Instant::now();
        let answer = pool.keep(Parsed, limit, list.clone());
        *elapsed = start.elapsed().as_micros();
        assert!(answer.is_resident());
        assert_eq!(held.iter().filter(|e| e.is_resident()).count(), pins.len());
        drop(list);
        pool.trim();
        assert!(pool.bytes() <= limit);
        assert_eq!(held.iter().filter(|e| e.is_resident()).count(), pins.len());
    }
    times.sort_unstable();
    eprintln!(
        "reclaiming idle entries behind 180 pins: median {} µs",
        times[4]
    );
}
