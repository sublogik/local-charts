//! Parsed lookup namespaces backed by atomic JSON files. A cold table
//! reloads as a whole, including before a write. This keeps every key
//! when an evicted table is edited. Frame callers use the memory-only
//! path and can never wait on a disk read or a flush.

use super::disk::{self, DiskCache, Kind};
use local_charts_market::ports::cache::json_bytes;
use local_charts_market_core::{
    cache::{Budget, Class, Resident},
    lock::lock,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

const VERSION: u32 = 1;
const RETENTION: Duration = Duration::from_secs(90 * 86_400);
const FLUSH_DELAY: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize)]
struct StoredFile {
    version: u32,
    entries: BTreeMap<String, Record>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Record {
    at_ms: i64,
    /// Null is a remembered miss, with its own TTL.
    value: Value,
}

#[derive(Clone, Default)]
struct Records {
    entries: BTreeMap<String, Record>,
    bytes: usize,
}

impl Records {
    fn insert(&mut self, key: String, record: Record) {
        let payload = |record: &Record| json_bytes(&record.value);
        self.bytes += payload(&record);
        let key_bytes = key.capacity();
        if let Some(old) = self.entries.insert(key, record) {
            self.bytes -= payload(&old);
        } else {
            self.bytes += key_bytes + size_of::<(String, Record)>();
        }
    }
}

#[derive(Default)]
struct Table {
    cached: Option<Resident<Records>>,
    // The charge stays visible while a write is pending or failed. This
    // second reference prevents eviction until this very version is saved.
    dirty: Option<Arc<Records>>,
    generation: u64,
    flush_scheduled: bool,
}

impl Table {
    fn saved(&mut self, rows: &Arc<Records>) {
        if self
            .dirty
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(pending, rows))
        {
            self.dirty = None;
        }
    }
}

#[derive(Default)]
struct Namespace {
    table: Mutex<Table>,
    // Writes for this file cannot overtake one another.
    flushing: Mutex<()>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit<T> {
    pub value: T,
    pub age: Duration,
    pub fresh: bool,
}

pub struct LookupCache {
    disk: &'static DiskCache,
    now_ms: Box<dyn Fn() -> i64 + Send + Sync>,
    flush_delay: Option<Duration>,
    tables: Mutex<HashMap<String, Arc<Namespace>>>,
    pool: Budget,
}

pub fn shared() -> &'static LookupCache {
    static SHARED: OnceLock<LookupCache> = OnceLock::new();
    SHARED.get_or_init(|| {
        LookupCache::build(disk::global(), Box::new(system_now_ms), Some(FLUSH_DELAY))
    })
}

fn system_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

impl LookupCache {
    fn build(
        disk: &'static DiskCache,
        now_ms: Box<dyn Fn() -> i64 + Send + Sync>,
        flush_delay: Option<Duration>,
    ) -> Self {
        Self {
            disk,
            now_ms,
            flush_delay,
            tables: Mutex::default(),
            pool: super::memory().clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_tests(
        disk: &'static DiskCache,
        now_ms: Box<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self::build(disk, now_ms, None)
    }

    fn namespace(&self, name: &str) -> Arc<Namespace> {
        lock(&self.tables)
            .entry(name.to_owned())
            .or_default()
            .clone()
    }

    /// Worker only. Each namespace has its own lock, never held for
    /// another namespace's read.
    pub fn warm(&self, namespaces: &[&str]) {
        for name in namespaces {
            self.records(name, &mut lock(&self.namespace(name).table));
        }
        self.pool.trim();
    }

    /// A frame may reuse a warm icon URL. A busy, cold or absent table
    /// is checked again by the worker before making a network request.
    pub(crate) fn peek<T: DeserializeOwned>(
        &self,
        name: &str,
        key: &str,
        ttl: Duration,
    ) -> Option<Hit<T>> {
        let namespace = self.tables.try_lock().ok()?.get(name)?.clone();
        let table = namespace.table.try_lock().ok()?;
        let rows = table.cached.as_ref()?.get()?;
        let record = rows.entries.get(key)?.clone();
        drop(table);
        self.hit(record, ttl)
    }

    pub fn get<T: DeserializeOwned>(&self, name: &str, key: &str, ttl: Duration) -> Option<Hit<T>> {
        let record = self.record(name, key)?;
        self.hit(record, ttl)
    }

    fn record(&self, name: &str, key: &str) -> Option<Record> {
        let namespace = self.namespace(name);
        let records = self.records(name, &mut lock(&namespace.table));
        let record = records.entries.get(key).cloned();
        drop(records);
        self.pool.trim();
        record
    }

    fn age(&self, record: &Record) -> Duration {
        Duration::from_millis(
            (self.now_ms)()
                .saturating_sub(record.at_ms)
                .max(0)
                .unsigned_abs(),
        )
    }

    fn hit<T: DeserializeOwned>(&self, record: Record, ttl: Duration) -> Option<Hit<T>> {
        let age = self.age(&record);
        Some(Hit {
            value: serde_json::from_value(record.value).ok()?,
            age,
            fresh: age < ttl,
        })
    }

    pub fn get_value(&self, name: &str, key: &str, ttl: Duration) -> Option<Hit<Value>> {
        let record = self.record(name, key)?;
        let age = self.age(&record);
        Some(Hit {
            value: record.value,
            age,
            fresh: age < ttl,
        })
    }

    pub fn put<T: Serialize>(&self, name: &str, key: &str, value: &T) {
        if let Ok(value) = serde_json::to_value(value) {
            self.put_value(name, key, value);
        }
    }

    pub fn put_value(&self, name: &str, key: &str, value: Value) {
        self.put_if(name, key, value, || true);
    }

    /// Background resolvers may be retired while waiting for this
    /// namespace to load. Check identity after the wait, before editing.
    pub(crate) fn put_if(
        &self,
        name: &str,
        key: &str,
        value: Value,
        current: impl FnOnce() -> bool,
    ) {
        let generation = self.disk.generation();
        let namespace = self.namespace(name);
        let schedule = {
            let mut table = lock(&namespace.table);
            let mut rows = self.records(name, &mut table);
            if !current() {
                return;
            }
            table.dirty = None;
            table.cached = None;
            // Copy only if a reader or the previous flush still holds
            // the old revision. Ordinary batches edit in place.
            Arc::make_mut(&mut rows).insert(
                key.to_owned(),
                Record {
                    at_ms: (self.now_ms)(),
                    value,
                },
            );
            table.cached = Some(self.charge(&rows));
            // A disk-disabled cache never promises persistence.
            if self.disk.is_enabled() {
                table.dirty = Some(rows);
                table.generation = generation;
                !std::mem::replace(&mut table.flush_scheduled, true)
            } else {
                false
            }
        };
        if schedule {
            self.schedule_flush(name);
        }
        self.pool.trim();
    }

    fn charge(&self, rows: &Arc<Records>) -> Resident<Records> {
        self.pool.keep(
            Class::Parsed,
            rows.bytes + size_of::<Records>(),
            rows.clone(),
        )
    }

    pub fn flush(&self, name: &str) {
        let Some(namespace) = lock(&self.tables).get(name).cloned() else {
            return;
        };
        let _writing = lock(&namespace.flushing);
        let (rows, generation) = {
            let mut table = lock(&namespace.table);
            table.flush_scheduled = false;
            let Some(rows) = table.dirty.clone() else {
                return;
            };
            (rows, table.generation)
        };
        #[derive(Serialize)]
        struct Snapshot<'a> {
            version: u32,
            entries: &'a BTreeMap<String, Record>,
        }
        let snapshot = Snapshot {
            version: VERSION,
            entries: &rows.entries,
        };
        if let Ok(bytes) = serde_json::to_vec(&snapshot)
            && self
                .disk
                .write(Kind::Lookups, &file_name(name), &bytes, generation)
        {
            lock(&namespace.table).saved(&rows);
        }
        drop(rows);
        self.pool.trim();
    }

    pub fn clear_memory(&self) {
        lock(&self.tables).clear();
    }

    fn schedule_flush(&self, name: &str) {
        let Some(delay) = self.flush_delay else {
            return;
        };
        let name = name.to_owned();
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            shared().flush(&name);
        });
    }

    fn records(&self, name: &str, table: &mut Table) -> Arc<Records> {
        if let Some(rows) = table.cached.as_ref().and_then(Resident::get) {
            return rows;
        }
        let now = (self.now_ms)();
        let mut records = Records::default();
        if let Some(file) = self
            .disk
            .read(Kind::Lookups, &file_name(name))
            .and_then(|stored| serde_json::from_slice::<StoredFile>(&stored.bytes).ok())
            .filter(|file| file.version == VERSION)
        {
            for (key, record) in file.entries {
                if now.saturating_sub(record.at_ms) <= RETENTION.as_millis() as i64 {
                    records.insert(key, record);
                }
            }
        }
        let rows = Arc::new(records);
        table.cached = Some(self.charge(&rows));
        rows
    }
}

fn file_name(namespace: &str) -> String {
    format!("{namespace}.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::cache::disk::testing::TempCache;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicI64, Ordering};

    const DAY_MS: i64 = 86_400_000;

    struct Fixture {
        temp: TempCache,
        clock: Arc<AtomicI64>,
    }

    impl Fixture {
        fn new() -> Self {
            Self {
                temp: TempCache::new(),
                clock: Arc::new(AtomicI64::new(1_000 * DAY_MS)),
            }
        }

        /// A cache over the same directory, as a relaunch would build one.
        fn open(&self) -> LookupCache {
            let disk: &'static DiskCache = Box::leak(Box::new(DiskCache::at(self.temp.path())));
            let clock = Arc::clone(&self.clock);
            LookupCache::build(disk, Box::new(move || clock.load(Ordering::Relaxed)), None)
        }

        fn advance_days(&self, days: i64) {
            self.clock.fetch_add(days * DAY_MS, Ordering::Relaxed);
        }
    }

    fn ttl(days: u64) -> Duration {
        Duration::from_secs(days * 86_400)
    }

    #[test]
    fn an_answer_is_fresh_until_its_ttl_then_stale() {
        let fixture = Fixture::new();
        let cache = fixture.open();
        assert_eq!(cache.get::<String>("ns", "btc", ttl(1)), None);
        cache.put("ns", "btc", &"https://x/btc.png".to_owned());
        let hit = cache.get::<String>("ns", "btc", ttl(1)).unwrap();
        assert_eq!(hit.value, "https://x/btc.png");
        assert!(hit.fresh);
        fixture.advance_days(2);
        let stale = cache.get::<String>("ns", "btc", ttl(1)).unwrap();
        assert_eq!(stale.value, "https://x/btc.png");
        assert!(!stale.fresh);
        assert!(cache.get::<String>("ns", "btc", ttl(30)).unwrap().fresh);
    }

    #[test]
    fn a_remembered_miss_is_distinct_from_never_asked() {
        let fixture = Fixture::new();
        let cache = fixture.open();
        cache.put("ns", "zzz", &None::<String>);
        let hit = cache.get::<Option<String>>("ns", "zzz", ttl(1)).unwrap();
        assert_eq!(hit.value, None);
        assert!(hit.fresh);
        assert_eq!(cache.get::<Option<String>>("ns", "other", ttl(1)), None);
    }

    #[test]
    fn answers_survive_a_relaunch() {
        let fixture = Fixture::new();
        let first = fixture.open();
        first.put("ns", "a", &1_u32);
        first.put("ns", "b", &2_u32);
        first.flush("ns");

        let second = fixture.open();
        second.warm(&["ns"]);
        assert_eq!(second.get::<u32>("ns", "a", ttl(1)).unwrap().value, 1);
        assert_eq!(second.get::<u32>("ns", "b", ttl(1)).unwrap().value, 2);
        // Another namespace is its own file.
        assert_eq!(second.get::<u32>("other", "a", ttl(1)), None);
    }

    #[test]
    fn an_unwritten_put_is_not_on_disk() {
        let fixture = Fixture::new();
        fixture.open().put("ns", "a", &1_u32);
        assert_eq!(fixture.open().get::<u32>("ns", "a", ttl(1)), None);
    }

    #[test]
    fn a_corrupt_or_foreign_file_is_discarded_not_fatal() {
        let fixture = Fixture::new();
        let disk = DiskCache::at(fixture.temp.path());
        let generation = disk.generation();
        disk.write(Kind::Lookups, "broken.json", b"{not json", generation);
        disk.write(
            Kind::Lookups,
            "future.json",
            br#"{"version":99,"entries":{"a":{"at_ms":1,"value":1}}}"#,
            generation,
        );
        let cache = fixture.open();
        assert_eq!(cache.get::<u32>("broken", "a", ttl(1)), None);
        assert_eq!(cache.get::<u32>("future", "a", ttl(1)), None);
        // And the namespace is usable again afterwards.
        cache.put("broken", "a", &7_u32);
        cache.flush("broken");
        assert_eq!(
            fixture
                .open()
                .get::<u32>("broken", "a", ttl(1))
                .unwrap()
                .value,
            7
        );
    }

    #[test]
    fn entries_past_retention_are_dropped_on_load() {
        let fixture = Fixture::new();
        let first = fixture.open();
        first.put("ns", "old", &1_u32);
        fixture.advance_days(60);
        first.put("ns", "recent", &2_u32);
        first.flush("ns");
        fixture.advance_days(40); // "old" is now 100 days old, "recent" 40.
        let second = fixture.open();
        assert_eq!(second.get::<u32>("ns", "old", ttl(365)), None);
        assert_eq!(
            second.get::<u32>("ns", "recent", ttl(365)).unwrap().value,
            2
        );
    }

    #[test]
    fn a_value_of_the_wrong_shape_is_a_miss() {
        let fixture = Fixture::new();
        let cache = fixture.open();
        cache.put("ns", "a", &"text");
        assert_eq!(cache.get::<u32>("ns", "a", ttl(1)), None);
    }

    #[test]
    fn clearing_memory_forgets_and_a_pending_flush_does_not_resurrect() {
        let fixture = Fixture::new();
        let cache = fixture.open();
        cache.put("ns", "a", &1_u32);
        cache.flush("ns");
        cache.put("ns", "b", &2_u32);
        cache.disk.clear(None);
        cache.clear_memory();
        assert_eq!(cache.get::<u32>("ns", "a", ttl(1)), None);
        // A flush that raced the clear finds no table, and the disk is empty either way.
        cache.flush("ns");
        assert_eq!(fixture.open().get::<u32>("ns", "a", ttl(1)), None);
    }
    #[test]
    fn pressure_reloads_all_keys_and_never_drops_the_unsaved_revision() {
        let fixture = Fixture::new();
        let mut cache = fixture.open();
        cache.pool = Budget::new(100);
        let nested = serde_json::json!({"rows":[{"name":"x".repeat(2048)}]});
        cache.put("ns", "old", &nested);
        cache.pool.trim();
        assert!(cache.pool.bytes() >= 2048);
        assert!(cache.peek::<Value>("ns", "old", ttl(1)).is_some());
        cache.flush("ns");
        assert_eq!(cache.pool.bytes(), 0);
        assert_eq!(
            cache.peek::<Value>("ns", "old", ttl(1)),
            None,
            "a frame never reopens the file"
        );
        cache.put("ns", "new", &9_u32);
        cache.flush("ns");
        let next = fixture.open();
        assert_eq!(next.get_value("ns", "old", ttl(1)).unwrap().value, nested);
        assert_eq!(next.get::<u32>("ns", "new", ttl(1)).unwrap().value, 9);
    }

    #[test]
    fn a_failed_write_stays_pinned_and_a_clear_before_the_flush_wins() {
        let fixture = Fixture::new();
        let mut cache = fixture.open();
        cache.pool = Budget::new(0);
        let path = cache.disk.directory(Kind::Lookups).unwrap();
        std::fs::create_dir_all(&path).unwrap();
        // A directory in the destination file's place makes rename fail
        // without relying on permissions or a particular user account.
        std::fs::create_dir(path.join("ns.json")).unwrap();
        cache.put("ns", "first", &7_u32);
        cache.flush("ns");
        cache.pool.trim();
        assert_eq!(cache.peek::<u32>("ns", "first", ttl(1)).unwrap().value, 7);
        std::fs::remove_dir(path.join("ns.json")).unwrap();
        cache.flush("ns");
        assert_eq!(cache.pool.bytes(), 0);
        assert_eq!(
            fixture
                .open()
                .get::<u32>("ns", "first", ttl(1))
                .unwrap()
                .value,
            7
        );
        cache.put("ns", "second", &3_u32);
        cache.disk.clear(None);
        cache.flush("ns");
        cache.clear_memory();
        assert!(fixture.open().get_value("ns", "second", ttl(1)).is_none());
    }

    #[test]
    fn a_cold_or_busy_namespace_never_blocks_the_frame() {
        let fixture = Fixture::new();
        let cache = fixture.open();
        cache.put("ns", "key", &2_u32);
        let namespace = cache.namespace("ns");
        let _busy = lock(&namespace.table);
        assert!(cache.peek::<u32>("ns", "key", ttl(1)).is_none());
        assert!(cache.peek::<u32>("new", "key", ttl(1)).is_none());
        assert_eq!(lock(&cache.tables).len(), 1);
    }

    #[test]
    fn completing_an_older_write_does_not_unpin_newer_edits() {
        let fixture = Fixture::new();
        let mut cache = fixture.open();
        cache.pool = Budget::new(0);
        cache.put("ns", "first", &1_u32);
        let ns = cache.namespace("ns");
        let saving = lock(&ns.table).dirty.clone().unwrap();
        cache.put("ns", "second", &2_u32);
        lock(&ns.table).saved(&saving);
        drop(saving);
        cache.pool.trim();
        cache.put_if("ns", "second", Value::from(0), || false);
        assert_eq!(cache.peek::<u32>("ns", "second", ttl(1)).unwrap().value, 2);
        cache.flush("ns");
        assert_eq!(cache.pool.bytes(), 0);
        let next = fixture.open();
        assert_eq!(next.get::<u32>("ns", "first", ttl(1)).unwrap().value, 1);
        assert_eq!(next.get::<u32>("ns", "second", ttl(1)).unwrap().value, 2);
    }
}
