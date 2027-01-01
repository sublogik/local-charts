//! Run individually with --ignored --nocapture --test-threads=1 to measure
//! process memory without other tests. Each run starts with a fresh database.

use super::*;
use std::time::Instant;

fn memory() -> String {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .filter(|line| line.starts_with("VmRSS:") || line.starts_with("VmHWM:"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn profile(path: &Path) -> Hub {
    // Like Store::open, without the rest of the app's tables.
    Connection::open(path)
        .unwrap()
        .pragma_update(None, "journal_mode", "WAL")
        .unwrap();
    Hub::open(path).unwrap()
}

fn pages(db: &Connection) -> u64 {
    let (size, count): (i64, i64) = db
        .query_row(
            "SELECT page_size,page_count FROM pragma_page_size,pragma_page_count",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    (size * count) as u64
}

fn measure(count: usize) {
    let dir = disk::Scratch::new();
    let path = dir.path();
    let db = profile(&path);
    let pc = computer(&db, "PC");
    let other = computer(&db, "peer");
    let mut turn = fetch(&pc, None).turn;
    let before = memory();
    let start = Instant::now();
    let mut first = None;
    for batch in 0..count / PUSH_ITEMS {
        let changes = (0..PUSH_ITEMS)
            .map(|n| list((batch * PUSH_ITEMS + n + 1) as u64, "sample", None))
            .collect();
        let answer = pc.push(&Push::new(turn, changes).unwrap()).unwrap();
        first.get_or_insert(committed(&answer));
        turn = answer.turn;
    }
    let uploaded = start.elapsed();
    let read = Instant::now();
    let snapshot = fetch(&other, None);
    let fetched = read.elapsed();
    assert_eq!(snapshot.rows.len(), count);
    let used = snapshot.used;
    let mut cursor = snapshot.cursor;
    drop(snapshot);
    let mut tag = first.unwrap();
    let mut times = Vec::new();
    for i in 0..100 {
        let start = Instant::now();
        let edit = list(1, &format!("change {i}"), Some(tag));
        let answer = pc.push(&Push::new(turn, vec![edit]).unwrap()).unwrap();
        let change = fetch(&other, Some(cursor));
        times.push(start.elapsed());
        assert_eq!(change.rows.len(), 1);
        tag = committed(&answer);
        assert_eq!(change.rows[0].tag, tag);
        cursor = change.cursor;
        turn = answer.turn;
    }
    times.sort();
    let idle = Instant::now();
    for _ in 0..1000 {
        assert!(other.fetch(Some(cursor)).unwrap().rows.is_empty());
    }
    let idle = idle.elapsed() / 1000;
    let after = memory();
    let active: u64 = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|file| file.unwrap().metadata().unwrap().len())
        .sum();
    let logical = pages(&lock(&db.db).main);
    drop((db, pc, other));
    let bytes = std::fs::metadata(&path).unwrap().len();
    assert_eq!(logical, bytes);
    let receipt = std::fs::metadata(path.with_extension("sqlite.hub-receipt"))
        .unwrap()
        .len();
    println!(
        "{count} changes: write {uploaded:?}, fetch + ack {fetched:?}, DB {bytes} B + {receipt} B receipt, {active} B while open including journals, charged {used} B, before {before}, after {after}, edit to peer p50 {:?} p95 {:?}, idle {idle:?}",
        times[50], times[95]
    );
}

#[test]
#[ignore]
fn ten_thousand_changes() {
    measure(10_000);
}

#[test]
#[ignore]
fn hundred_thousand_changes() {
    measure(100_000);
}

#[test]
#[ignore]
fn hundred_thousand_edits_of_the_same_ten_thousand_names() {
    let dir = disk::Scratch::new();
    let path = dir.path();
    let hub = profile(&path);
    let pc = computer(&hub, "PC");
    let other = computer(&hub, "peer");
    let mut turn = fetch(&pc, None).turn;
    let mut first: Option<Tag> = None;
    let start = Instant::now();
    let mut sizes = Vec::new();
    for revision in 0..10 {
        let changes = (0..PUSH_ITEMS)
            .map(|i| {
                list(
                    i as u64 + 1,
                    &format!("sample {revision}"),
                    first.map(|t| t.offset(i)),
                )
            })
            .collect();
        let answer = pc.push(&Push::new(turn, changes).unwrap()).unwrap();
        first = Some(committed(&answer));
        turn = answer.turn;
        sizes.push(pages(&lock(&hub.db).main));
    }
    let uploaded = start.elapsed();
    let listing = fetch(&other, None);
    assert_eq!(listing.rows.len(), PUSH_ITEMS);
    assert_eq!(listing.cursor.seq, 100_000);
    let first = first.unwrap();
    for (i, row) in listing.rows.iter().enumerate() {
        assert_eq!(row.tag, first.offset(i));
        assert_eq!(row.value, list(i as u64 + 1, "sample 9", None).value);
    }
    println!(
        "100000 changes to 10000 names: write {uploaded:?}, DB after each batch {sizes:?} B, charged {} B, {}",
        listing.used,
        memory()
    );
}
