use super::*;
use crate::model::drawings::synced::{FIRST_ID, Scope, SyncedDrawing};
use crate::model::{Anchor, Drawing, SavedView, Tool};
use crate::store::other_writer::{database, while_another_writes};
use local_charts_market_core::{DataSource, Timeframe};
use serde_json::{Value, json};
use std::path::Path;

const TABLES: [&str; 2] = ["saved_view", "tab"];

/// The write this module replaced: every row decoded, deleted and inserted again. What the new
/// one leaves behind is compared with what this leaves.
mod whole_table {
    use super::*;
    use crate::store::chart::kept_timeframes::{KEY, Says, keeps, says};

    pub fn replace<T: Serialize + DeserializeOwned + Document>(
        store: &Store,
        table: &str,
        items: &[T],
        writer: Writer,
    ) -> rusqlite::Result<()> {
        let mut rows = all_encoded(items)?;
        store.in_transaction(|| {
            store.documents_strict::<T>(table)?;
            // The 2.0 whole-table writer preserves the sync hash of unchanged
            // charts even when a previous build serialized maps in a different order.
            if writer == Writer::App && keeps(table) {
                for (id, _, text) in &mut rows {
                    let original: Option<String> = store
                        .connection
                        .query_row(
                            &format!("SELECT payload FROM {table} WHERE id = ?1"),
                            [id.as_str()],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if let Some(raw) = original
                        && raw != *text
                        && serde_json::from_str::<Value>(&raw).unwrap()
                            == serde_json::from_str::<Value>(text).unwrap()
                    {
                        *text = raw;
                    }
                }
            }
            let old = store.tracked_old_rows(table)?;
            store
                .connection
                .execute(&format!("DELETE FROM {table}"), [])?;
            for (id, position, payload) in &rows {
                store.connection.execute(
                    &format!("INSERT INTO {table} (id, position, payload) VALUES (?1, ?2, ?3)"),
                    params![id, position, payload],
                )?;
            }
            if let Some(old) = old {
                store.track_documents(table, &old, &rows)?;
            }
            if keeps(table) {
                keep(store, table, &rows, writer)?;
            }
            Ok(())
        })
    }

    fn keep(store: &Store, table: &str, rows: &[Row], writer: Writer) -> rusqlite::Result<()> {
        let previous = store.kept_timeframes(table);
        let mut records = Records::new();
        for (id, _, payload) in rows {
            let json = serde_json::from_str(payload).unwrap();
            let record = match says(&json) {
                Says::Unlinked(record) => Some(record),
                Says::Linked => None,
                Says::Nothing if writer == Writer::Elsewhere => previous
                    .as_ref()
                    .and_then(|previous| previous.get(id).cloned()),
                Says::Nothing => None,
            };
            if let Some(record) = record {
                records.insert(id.clone(), record);
            }
        }
        let mut kept: Records = store.setting(KEY).unwrap_or_default();
        if records.is_empty() {
            if kept.remove(table).is_none() {
                return Ok(());
            }
        } else {
            kept.insert(table.to_owned(), records.into());
        }
        store.set_setting(KEY, &kept)
    }

    pub fn replace_views(store: &Store, views: &[SavedView]) -> rusqlite::Result<()> {
        store.in_transaction(|| {
            let mut gone: HashSet<u64> = ids(store, "saved_view")
                .iter()
                .filter_map(|id| id.parse().ok())
                .collect();
            for view in views {
                gone.remove(&view.id);
            }
            replace(store, "saved_view", views, Writer::App)?;
            store.remove_synced_of_layouts(&gone)
        })
    }

    pub fn edit_view(
        store: &Store,
        id: u64,
        edit: impl FnOnce(Option<SavedView>) -> Option<SavedView>,
    ) -> rusqlite::Result<()> {
        store.in_transaction(|| {
            let mut views = store.documents_strict::<SavedView>("saved_view")?;
            let at = views.iter().position(|view| view.id == id);
            match edit(at.map(|at| views.remove(at))) {
                Some(view) => views.insert(at.unwrap_or(views.len()), view),
                None if at.is_none() => return Ok(()),
                None => {}
            }
            replace_views(store, &views)
        })
    }
}

fn ids(store: &Store, table: &str) -> Vec<String> {
    store
        .connection
        .prepare(&format!("SELECT id FROM {table} ORDER BY position"))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

const MARKET: &str = "BINANCE:BTCUSDT";

fn rectangle(id: u64, left: i64) -> Drawing {
    let anchors = [(left, 1.5), (left + 9, 2.1)].map(|(time_ms, price)| Anchor { time_ms, price });
    Drawing::build(
        Tool::Rectangle,
        id,
        &anchors,
        Tool::Rectangle.default_style(),
    )
    .expect("a rectangle")
}

fn view(id: u64, unlinked: bool, drawings: u64, left: i64) -> SavedView {
    let chart = |id: u64| {
        json!({
            "id": id,
            "symbol": "BTCUSDT",
            "source": DataSource::Binance,
            "y_zoom": 1.0,
            "indicators": crate::model::IndicatorConfig::default(),
            "timeframe": unlinked.then_some(Timeframe::DAY_1),
        })
    };
    let mut view: SavedView = serde_json::from_value(json!({
        "id": id,
        "name": format!("Layout {id}"),
        "timeframe": Timeframe::HOUR_1,
        "created_at_ms": 1,
        "charts": [chart(1), chart(2)],
    }))
    .expect("a layout");
    view.sync.timeframe = !unlinked;
    let drawings = (1..=drawings).map(|n| rectangle(n, left)).collect();
    view.charts[0].drawings.put(MARKET, drawings);
    view
}

fn shared(n: u64, layout: u64) -> SyncedDrawing {
    let id = FIRST_ID + n;
    SyncedDrawing {
        id,
        scope: Scope::Layout(layout),
        market: MARKET.into(),
        z: 0,
        drawing: rectangle(id, 5),
    }
}

/// Every table either way of writing touches, but for the times rows were queued.
fn dump(store: &Store) -> Vec<String> {
    let mut all = Vec::new();
    for query in [
        "SELECT 'layout', id, position, payload FROM saved_view ORDER BY id",
        "SELECT 'tab', id, position, payload FROM tab ORDER BY id",
        "SELECT 'shared', id, position, payload FROM synced_drawing ORDER BY id",
        "SELECT 'setting', key, 0, value FROM setting ORDER BY key",
        "SELECT 'outbox', entity_type || ' ' || sync_id, seq, op || ' ' || state || attempts
            FROM sync_outbox ORDER BY seq",
        "SELECT 'entity', entity_type || ' ' || sync_id, logical_revision,
            local_id || ' ' || origin_device || ' ' || deleted || ' ' || coalesce(synced_hash, '')
            FROM sync_entity ORDER BY entity_type, sync_id",
    ] {
        let mut statement = store.connection.prepare(query).unwrap();
        let rows = statement
            .query_map([], |row| {
                Ok(format!(
                    "{} {} {} {}",
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?
                ))
            })
            .unwrap();
        all.extend(rows.map(Result::unwrap));
    }
    all
}

fn enable_sync(store: &Store) {
    let mut state = store.ensure_sync_state("PC", "hw").unwrap();
    state.enabled = true;
    state.initial_sync_done = true;
    store.save_sync_state(&state).unwrap();
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        // xorshift64*: the same runs on every machine.
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) % limit
    }
}

/// Two databases that start as the same file: one written by the store, one by [`whole_table`].
struct Pair {
    paths: [std::path::PathBuf; 2],
    new: Store,
    old: Store,
}

impl Pair {
    fn new(tag: &str, sync: bool) -> Self {
        let first = database(&format!("{tag}-new"));
        let second = database(&format!("{tag}-old"));
        let store = Store::open(&first).unwrap();
        if sync {
            enable_sync(&store);
        }
        store
            .connection
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        drop(store);
        std::fs::copy(&first, &second).unwrap();
        Self {
            new: Store::open(&first).unwrap(),
            old: Store::open(&second).unwrap(),
            paths: [first, second],
        }
    }

    fn restart(&mut self) {
        self.new = Store::open(&self.paths[0]).unwrap();
        self.old = Store::open(&self.paths[1]).unwrap();
    }

    fn on_both(&self, f: impl Fn(&Store)) {
        f(&self.new);
        f(&self.old);
    }
}

/// One step of what a person, sync, an older build or another process may do.
fn step(pair: &mut Pair, random: &mut Random, next_id: &mut u64, at: i64) -> String {
    let stored = pair.old.documents::<SavedView>("saved_view");
    let some_id = |random: &mut Random| match stored.len() as u64 {
        0 => 1,
        count => stored[random.below(count) as usize].id,
    };
    let edit = |pair: &Pair, id: u64, edit: &dyn Fn(Option<SavedView>) -> Option<SavedView>| {
        let new = pair.new.edit_saved_view(id, edit);
        let old = whole_table::edit_view(&pair.old, id, edit);
        assert_eq!(new.is_ok(), old.is_ok(), "{new:?} and {old:?}");
        new.is_ok()
    };
    match random.below(20) {
        0..=5 => {
            let id = some_id(random);
            let unlinked = random.below(3) == 0;
            let saved = view(id, unlinked, 1 + random.below(3), at);
            format!("save {id}: {}", edit(pair, id, &|_| Some(saved.clone())))
        }
        6..=7 => {
            *next_id += 1;
            let saved = view(*next_id, random.below(2) == 0, 1, at);
            let done = edit(pair, *next_id, &|_| Some(saved.clone()));
            format!("new {next_id}: {done}")
        }
        8..=9 => {
            // An unknown one now and then.
            let id = some_id(random) + random.below(5) / 4 * 1_000;
            let done = edit(pair, id, &|view| {
                view.map(|mut view| {
                    view.last_opened_at_ms = Some(at);
                    view
                })
            });
            format!("open {id}: {done}")
        }
        10 => {
            let id = some_id(random);
            let done = edit(pair, id, &|view| {
                view.map(|mut view| {
                    view.name = format!("Renamed {}", at % 3);
                    view.sync.relinked = !view.sync.relinked;
                    view
                })
            });
            format!("rename {id}: {done}")
        }
        11 => {
            let id = some_id(random);
            format!("delete {id}: {}", edit(pair, id, &|_| None))
        }
        12 => {
            // A new order, sometimes with most of them gone (a delete that is held).
            let mut views = stored.clone();
            let count = views.len() as u64;
            for index in (1..count).rev() {
                views.swap(index as usize, random.below(index + 1) as usize);
            }
            if random.below(3) == 0 {
                views.truncate(1);
            }
            let new = pair.new.replace_saved_views(&views);
            let old = whole_table::replace_views(&pair.old, &views);
            assert_eq!(new.is_ok(), old.is_ok());
            format!("reorder to {}: {}", views.len(), new.is_ok())
        }
        13 => {
            let id = some_id(random);
            let row = shared(at as u64, id);
            pair.on_both(|store| {
                store
                    .put_synced_drawings(std::slice::from_ref(&row))
                    .unwrap();
            });
            format!("share {at} within {id}")
        }
        14 => {
            // iCloud Sync, passing on rows an older build may have stripped.
            let mut rows: Vec<Value> = pair.old.raw_rows("saved_view").unwrap_or_default();
            if rows.is_empty() {
                return "sync nothing".into();
            }
            let index = random.below(rows.len() as u64) as usize;
            rows[index]["name"] = json!(format!("Remote {at}"));
            if random.below(2) == 0 {
                rows[index]["sync"] = json!({});
            }
            let docs: Vec<_> = rows.into_iter().map(crate::store::sync::RawDoc).collect();
            let new = pair
                .new
                .replace_written_by("saved_view", &docs, Writer::Elsewhere);
            let old = whole_table::replace(&pair.old, "saved_view", &docs, Writer::Elsewhere);
            assert_eq!(new.is_ok(), old.is_ok());
            format!("sync {index}: {}", new.is_ok())
        }
        15 => {
            // An older build in another process: no timeframes, and defaults it writes out.
            let id = some_id(random).to_string();
            for path in &pair.paths {
                let other = rusqlite::Connection::open(path).unwrap();
                other
                    .execute(
                        "UPDATE saved_view SET payload = json_remove(payload, '$.sync.timeframe',
                            '$.charts[0].timeframe', '$.charts[1].timeframe') WHERE id = ?1",
                        [&id],
                    )
                    .unwrap();
            }
            format!("older build strips {id}")
        }
        16 => {
            // A row a newer build wrote stops every write until it is gone.
            let gone = random.below(3) > 0;
            pair.on_both(|store| {
                let sql = if gone {
                    "DELETE FROM saved_view WHERE id = '9999'"
                } else {
                    "INSERT OR IGNORE INTO saved_view VALUES ('9999', 500, '{\"id\":9999}')"
                };
                store.connection.execute(sql, []).unwrap();
            });
            format!("unreadable row, gone {gone}")
        }
        17 => {
            // The cloud has everything: an edit that is undone queues nothing.
            pair.on_both(|store| {
                store
                    .connection
                    .execute_batch("DELETE FROM sync_outbox")
                    .unwrap();
            });
            "uploaded".into()
        }
        18 => {
            pair.restart();
            "restart".into()
        }
        _ => {
            // The session: some tabs changed, closed, opened and moved in one write.
            let mut tabs = pair.old.documents::<SavedView>("tab");
            if !tabs.is_empty() {
                let index = random.below(tabs.len() as u64) as usize;
                tabs[index] = view(tabs[index].id, random.below(2) == 0, 2, at);
                let to = random.below(tabs.len() as u64) as usize;
                tabs.swap(index, to);
                if random.below(4) == 0 {
                    tabs.remove(to);
                }
            }
            if tabs.len() < 6 {
                tabs.push(view(at as u64, random.below(2) == 0, 1, at));
            }
            pair.new.replace_documents("tab", &tabs).unwrap();
            whole_table::replace(&pair.old, "tab", &tabs, Writer::App).unwrap();
            format!("session of {}", tabs.len())
        }
    }
}

#[test]
fn any_order_of_writes_leaves_the_tables_and_the_outbox_the_whole_rewrite_left() {
    for sync in [false, true] {
        for seed in 1..=6u64 {
            let mut pair = Pair::new(&format!("differential-{sync}-{seed}"), sync);
            let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            let mut next_id = 10;
            let mut done = Vec::new();
            for at in 1..=150 {
                done.push(step(&mut pair, &mut random, &mut next_id, at));
                assert_eq!(
                    dump(&pair.new),
                    dump(&pair.old),
                    "seed {seed}, sync {sync}, after {done:#?}"
                );
            }
            assert!(done.iter().any(|step| step.ends_with("false")));
        }
    }
}

fn seeded(count: u64) -> Store {
    let store = Store::open_in_memory().unwrap();
    let views: Vec<_> = (1..=count).map(|id| view(id, false, 1, 0)).collect();
    store.replace_saved_views(&views).unwrap();
    store
}

fn move_drawing(store: &Store, id: u64, left: i64) -> rusqlite::Result<()> {
    store.edit_saved_view(id, |_| Some(view(id, false, 1, left)))
}

/// How many rows a write inserted, updated or deleted, whatever the table.
fn rows_written(store: &Store, table: &str, f: impl FnOnce()) -> i64 {
    let before = store.document_revision(table).unwrap().unwrap();
    f();
    store.document_revision(table).unwrap().unwrap() - before
}

#[test]
fn a_write_touches_the_rows_it_changes_and_no_other() {
    let store = seeded(20);
    let written = |f: &dyn Fn()| rows_written(&store, "saved_view", f);
    assert_eq!(written(&|| move_drawing(&store, 7, 5).unwrap()), 1);
    assert_eq!(written(&|| move_drawing(&store, 7, 5).unwrap()), 0);
    assert_eq!(written(&|| move_drawing(&store, 21, 5).unwrap()), 1);
    // The last but one goes: the one after it takes its place.
    let delete = || store.edit_saved_view(20, |_| None).unwrap();
    assert_eq!(written(&delete), 2);
    let views = store.saved_views();
    assert_eq!(written(&|| store.replace_saved_views(&views).unwrap()), 0);

    let mut tabs = views;
    store.replace_documents("tab", &tabs).unwrap();
    tabs[3] = view(tabs[3].id, true, 2, 9);
    let save = || store.replace_documents("tab", &tabs).unwrap();
    assert_eq!(rows_written(&store, "tab", save), 1);
}

#[test]
fn a_cold_layout_edit_preserves_another_layouts_unknown_fields() {
    let store = seeded(2);
    let second = || {
        store
            .connection
            .query_row("SELECT payload FROM saved_view WHERE id='2'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
    };
    // A newer writer invalidates our cached revision. Its setting is readable but
    // absent from this build's model, so a typed round trip would discard it.
    let mut newer: Value = serde_json::from_str(&second()).unwrap();
    newer["charts"][0]["appearance"]["future_option"] = json!(77);
    let raw = serde_json::to_string_pretty(&newer).unwrap();
    let external_write = || {
        store
            .connection
            .execute("UPDATE saved_view SET payload=?1 WHERE id='2'", [&raw])
            .unwrap();
    };
    external_write();
    assert!(store.saved_view(2).is_some());
    let written = rows_written(&store, "saved_view", || {
        store
            .edit_saved_view(1, |mut first| {
                first.as_mut().unwrap().name = "Renamed".into();
                first
            })
            .unwrap();
    });
    assert_eq!(store.saved_view(1).unwrap().name, "Renamed");
    assert!(second() == raw, "renaming layout 1 rewrote layout 2");
    assert_eq!(written, 1);

    // Removing the first layout moves the second without replacing its payload.
    external_write();
    store.edit_saved_view(1, |_| None).unwrap();
    assert_eq!(ids(&store, "saved_view"), ["2"]);
    assert!(second() == raw, "reordering discarded the unknown setting");
}

#[test]
fn restoring_another_layouts_timeframes_leaves_its_newer_settings_intact() {
    let store = Store::open_in_memory().unwrap();
    store
        .replace_saved_views(&[view(1, false, 0, 0), view(2, true, 0, 0)])
        .unwrap();
    let mut expected = store.raw_rows("saved_view").unwrap().remove(1);
    expected["charts"][0]["appearance"]["future_option"] = json!(77);
    let mut stripped = expected.clone();
    stripped["sync"] = json!({});
    for chart in stripped["charts"].as_array_mut().unwrap() {
        chart.as_object_mut().unwrap().remove("timeframe");
    }
    store
        .connection
        .execute(
            "UPDATE saved_view SET payload=?1 WHERE id='2'",
            [stripped.to_string()],
        )
        .unwrap();

    store
        .edit_layout(1, |view| view.name = "Renamed".into())
        .unwrap();
    let rows = store.raw_rows("saved_view").unwrap();
    assert_eq!(rows[0]["name"], "Renamed");
    assert_eq!(rows[1], expected);
}

#[test]
fn an_edit_cannot_redirect_a_chart_layout_to_another_storage_key() {
    let store = seeded(2);
    let before = dump(&store);
    assert!(store.edit_layout(1, |view| view.id = 2).is_err());
    assert_eq!(dump(&store), before);
}

#[test]
fn a_mismatched_chart_payload_cannot_redirect_an_edit_to_another_layout() {
    let store = seeded(2);
    store
        .connection
        .execute(
            "UPDATE saved_view SET payload = json_set(payload, '$.id', 2) WHERE id = '1'",
            [],
        )
        .unwrap();
    let before = dump(&store);
    assert!(
        store
            .edit_layout(1, |view| view.name = "Renamed".into())
            .is_err()
    );
    assert_eq!(dump(&store), before);
}

#[test]
fn replacing_known_charts_decodes_only_the_rows_written_since_the_last_read() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static READS: AtomicUsize = AtomicUsize::new(0);
    #[derive(Serialize)]
    #[serde(transparent)]
    struct Counted(SavedView);
    impl<'de> serde::Deserialize<'de> for Counted {
        fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
            READS.fetch_add(1, Ordering::Relaxed);
            SavedView::deserialize(from).map(Self)
        }
    }
    impl Document for Counted {
        fn document_id(&self) -> String {
            self.0.id.to_string()
        }
    }

    let store = Store::open_in_memory().unwrap();
    for table in TABLES {
        let mut charts: Vec<_> = (1..=20).map(|id| Counted(view(id, false, 1, 0))).collect();
        store.replace_documents(table, &charts).unwrap();
        // Read back the new rows under the write lock and change just one.
        charts[6].0.name.push('!');
        store.replace_documents(table, &charts).unwrap();
        READS.store(0, Ordering::Relaxed);
        store.replace_documents(table, &charts).unwrap();
        assert_eq!(
            READS.swap(0, Ordering::Relaxed),
            1,
            "{table}, one changed row"
        );
        store.replace_documents(table, &charts).unwrap();
        assert_eq!(READS.load(Ordering::Relaxed), 0, "{table}, unchanged rows");
    }
}

#[test]
fn a_row_nobody_can_read_stops_a_write_to_any_other() {
    let store = seeded(3);
    move_drawing(&store, 1, 5).unwrap();
    let before = dump(&store);
    // By another process, by this connection, and for each way of writing.
    let spoil = "UPDATE saved_view SET payload = '{\"id\":2}' WHERE id = '2'";
    store.connection.execute(spoil, []).unwrap();
    let spoiled = dump(&store);
    assert_ne!(before, spoiled);
    for _ in 0..2 {
        assert!(move_drawing(&store, 1, 6).is_err());
        assert!(move_drawing(&store, 2, 6).is_err(), "the row itself");
        assert!(store.edit_saved_view(3, |_| None).is_err());
        assert!(store.edit_saved_view(99, |view| view).is_err());
        assert!(store.replace_saved_views(&[]).is_err());
        assert_eq!(dump(&store), spoiled);
    }
}

#[test]
fn a_row_this_build_wrote_and_cannot_read_back_stops_the_next_write() {
    let store = seeded(3);
    // JSON has no infinity: it is written as null, which is no price.
    let mut broken = serde_json::to_value(view(2, false, 1, 0)).unwrap();
    broken["name"] = Value::Null;
    #[derive(Clone)]
    struct Doc(Value);
    impl Serialize for Doc {
        fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
            self.0.serialize(to)
        }
    }
    impl<'de> serde::Deserialize<'de> for Doc {
        fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
            let value = Value::deserialize(from)?;
            if value["name"].is_null() {
                return Err(serde::de::Error::custom("no name"));
            }
            Ok(Self(value))
        }
    }
    impl Document for Doc {
        fn document_id(&self) -> String {
            self.0["id"].to_string()
        }
    }
    let mut docs: Vec<Doc> = store.documents_strict("saved_view").unwrap();
    store.replace_documents("saved_view", &docs).unwrap();
    let put = |id: &str, value: &Value| {
        store.edit_document("saved_view", id, |_| Ok(Some(Doc(value.clone()))))
    };
    put("2", &broken).expect("written, as ever");
    let written = dump(&store);
    assert!(put("1", &docs[0].0).is_err(), "a sibling");
    assert!(put("2", &docs[1].0).is_err(), "the row itself");
    docs.pop();
    assert!(store.replace_documents("saved_view", &docs).is_err());
    assert_eq!(dump(&store), written);
}

#[test]
fn an_undone_write_is_not_remembered() {
    let store = seeded(3);
    // The count of changes goes back to 3 with the rows, then reaches 4 again by another hand.
    let undone: rusqlite::Result<()> = store.in_transaction(|| {
        move_drawing(&store, 1, 5)?;
        Err(rusqlite::Error::QueryReturnedNoRows)
    });
    assert!(undone.is_err());
    let spoil = "UPDATE saved_view SET payload = '{}' WHERE id = '3'";
    store.connection.execute(spoil, []).unwrap();
    assert!(move_drawing(&store, 1, 6).is_err());
}

#[test]
fn a_part_that_is_undone_is_not_remembered_either() {
    let store = seeded(3);
    store
        .in_transaction(|| -> rusqlite::Result<()> {
            let part: rusqlite::Result<()> = store.in_transaction(|| {
                move_drawing(&store, 1, 5)?;
                Err(rusqlite::Error::QueryReturnedNoRows)
            });
            assert!(part.is_err());
            store
                .connection
                .execute("UPDATE saved_view SET payload = '{}' WHERE id = '3'", [])?;
            Ok(())
        })
        .unwrap();
    assert!(move_drawing(&store, 1, 6).is_err());
}

#[test]
fn what_another_process_wrote_while_the_save_waited_is_kept() {
    let path = database("changed-rows-late");
    let store = Store::open(&path).unwrap();
    let views: Vec<_> = (1..=3).map(|id| view(id, false, 1, 0)).collect();
    store.replace_saved_views(&views).unwrap();
    let rename = "UPDATE saved_view SET payload = json_set(payload, '$.name', 'Theirs')
        WHERE id IN ('1', '2')";
    while_another_writes(&path, rename, || {
        store.edit_saved_view(2, |view| {
            view.map(|mut view| {
                view.last_opened_at_ms = Some(9);
                view
            })
        })
    })
    .unwrap();
    let names: Vec<_> = store
        .saved_views()
        .into_iter()
        .map(|view| (view.name, view.last_opened_at_ms))
        .collect();
    assert_eq!(names[0], ("Theirs".to_owned(), None));
    assert_eq!(names[1], ("Theirs".to_owned(), Some(9)));

    // A row it cannot read, or one more of its own, committed at the last moment.
    let late = "INSERT INTO saved_view VALUES ('late', 3, '{}')";
    assert!(while_another_writes(&path, late, || move_drawing(&store, 1, 5)).is_err());
    let gone = "DELETE FROM saved_view WHERE id = 'late'";
    while_another_writes(&path, gone, || move_drawing(&store, 4, 5)).unwrap();
    assert_eq!(ids(&store, "saved_view"), ["1", "2", "3", "4"]);
}

/// A later build changed the scope after this tab read the drawing. The
/// current build cannot display it, but the tab still holds the old id.
fn stale_shared_edit(delete: bool) {
    let store = Store::open_in_memory().unwrap();
    enable_sync(&store);
    let mut first = shared(1, 7);
    let mut stale = shared(2, 7);
    store
        .put_synced_drawings(&[first.clone(), stale.clone()])
        .unwrap();
    let mut newer = serde_json::to_value(&stale).unwrap();
    newer["scope"] = json!({"folder": 3});
    store
        .connection
        .execute(
            "UPDATE synced_drawing SET payload = ?1 WHERE id = ?2",
            params![newer.to_string(), stale.id.to_string()],
        )
        .unwrap();
    assert_eq!(store.synced_drawings().unwrap(), [first.clone()]);
    let before = dump(&store);
    first.z += 1;
    stale.z += 1;
    let result = if delete {
        store.remove_synced_drawings(&[first.id, stale.id])
    } else {
        store.put_synced_drawings(&[first.clone(), stale])
    };
    assert!(
        result.is_err(),
        "a stale batch may not replace or erase an unreadable row"
    );
    assert_eq!(
        dump(&store),
        before,
        "the earlier write and sync queue roll back too"
    );

    // Only the row with an unknown scope is protected.
    store
        .put_synced_drawings(std::slice::from_ref(&first))
        .unwrap();
    assert_eq!(store.synced_drawings().unwrap(), [first]);
}

#[test]
fn a_stale_edit_preserves_a_shared_drawing_with_a_newer_scope() {
    stale_shared_edit(false);
}

#[test]
fn a_stale_delete_preserves_a_shared_drawing_with_a_newer_scope() {
    stale_shared_edit(true);
}

/// The scope is still known, but a newer build changed the tool after the tab opened.
fn changed_tool(store: &Store) -> SyncedDrawing {
    enable_sync(store);
    let mut stale = shared(2, 7);
    stale.scope = Scope::Global;
    store
        .put_synced_drawings(std::slice::from_ref(&stale))
        .unwrap();
    let mut newer = serde_json::to_value(&stale).unwrap();
    newer["drawing"] = json!({"NewTool": {"id": stale.id, "points": [1, 2, 3]}});
    store
        .connection
        .execute(
            "UPDATE synced_drawing SET payload = ?1 WHERE id = ?2",
            params![newer.to_string(), stale.id.to_string()],
        )
        .unwrap();
    let opaque = store.synced_drawings().unwrap().pop().unwrap();
    assert!(matches!(opaque.drawing, Drawing::Unreadable(_)));
    stale.drawing = rectangle(stale.id, 900);
    stale
}

#[test]
fn a_stale_shared_edit_preserves_a_newer_tool() {
    let store = Store::open_in_memory().unwrap();
    let stale = changed_tool(&store);
    let before = dump(&store);
    assert!(
        store
            .put_shared_drawings(std::slice::from_ref(&stale))
            .is_err()
    );
    assert!(store.remove_shared_drawings(&[stale.id]).is_err());
    assert_eq!(dump(&store), before);
}

#[test]
fn a_stale_synced_edit_preserves_a_newer_tool() {
    let store = Store::open_in_memory().unwrap();
    let stale = changed_tool(&store);
    let mut opaque = store.synced_drawings().unwrap().pop().unwrap();
    opaque.z += 1;
    store
        .put_synced_drawings(std::slice::from_ref(&opaque))
        .unwrap();
    assert_eq!(store.synced_drawings().unwrap(), [opaque]);
    let before = dump(&store);
    assert!(store.put_synced_drawings(&[stale]).is_err());
    assert_eq!(dump(&store), before);
}

#[test]
fn a_stale_synced_delete_preserves_a_newer_tool() {
    let store = Store::open_in_memory().unwrap();
    let stale = changed_tool(&store);
    let before = dump(&store);
    assert!(store.remove_synced_drawings(&[stale.id]).is_err());
    assert_eq!(dump(&store), before);
}

#[test]
fn a_document_given_twice_is_refused_and_changes_nothing() {
    let store = seeded(3);
    let before = dump(&store);
    let twice = [
        view(1, false, 1, 0),
        view(2, false, 1, 7),
        view(1, true, 1, 0),
    ];
    assert!(store.replace_saved_views(&twice).is_err());
    assert_eq!(dump(&store), before);
}

fn copy_as_left(from: &Path, tag: &str) -> Store {
    let to = database(tag);
    for suffix in ["", "-wal"] {
        let name = |path: &Path| format!("{}{suffix}", path.display());
        if Path::new(&name(from)).exists() {
            std::fs::copy(name(from), name(&to)).unwrap();
        }
    }
    Store::open(&to).unwrap()
}

#[test]
fn a_process_that_dies_half_way_leaves_what_was_there_or_all_of_the_write() {
    let path = database("changed-rows-crash");
    let store = Store::open(&path).unwrap();
    enable_sync(&store);
    // Nothing kept in memory: every page is written out before the commit.
    store
        .connection
        .execute_batch("PRAGMA cache_size = 1; PRAGMA cache_spill = 1")
        .unwrap();
    let views: Vec<_> = (1..=8).map(|id| view(id, false, 40, 0)).collect();
    store.replace_saved_views(&views).unwrap();
    store.put_synced_drawings(&[shared(1, 3)]).unwrap();
    let before = dump(&store);
    store
        .in_transaction(|| -> rusqlite::Result<()> {
            store.edit_saved_view(3, |_| None)?;
            move_drawing(&store, 1, 5)?;
            let left = copy_as_left(&path, "changed-rows-crash-during");
            assert_eq!(dump(&left), before);
            move_drawing(&left, 2, 5).expect("and it can be saved to");
            Ok(())
        })
        .unwrap();
    let after = dump(&store);
    assert_ne!(after, before);
    assert_eq!(
        dump(&copy_as_left(&path, "changed-rows-crash-after")),
        after
    );
}

#[test]
fn a_write_that_fails_part_way_is_undone_and_can_be_tried_again() {
    for table in TABLES {
        let store = Store::open_in_memory().unwrap();
        enable_sync(&store);
        let views: Vec<_> = (1..=3).map(|id| view(id, true, 1, 0)).collect();
        store.replace_documents(table, &views).unwrap();
        let before = dump(&store);
        store
            .connection
            .execute_batch(&format!(
                "CREATE TRIGGER full BEFORE INSERT ON {table}
                 WHEN NEW.id = '5' BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
            ))
            .unwrap();
        let next = [
            view(3, false, 1, 9),
            view(4, true, 1, 0),
            view(5, true, 1, 0),
        ];
        assert!(store.replace_documents(table, &next).is_err());
        assert_eq!(dump(&store), before);
        store.connection.execute_batch("DROP TRIGGER full").unwrap();
        store.replace_documents(table, &next).unwrap();
        assert_eq!(ids(&store, table), ["3", "4", "5"]);
    }
}
