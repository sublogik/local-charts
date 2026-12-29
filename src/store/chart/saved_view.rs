//! Persistence for named saved layouts, under the `saved_view` document table.

use super::kept_timeframes;
use crate::model::SavedView;
use crate::store::frame_cache::ChangeStamp;
use crate::store::revision::Revision;
use crate::store::{Document, Records, Store, Writer, restore_kept};
use rusqlite::OptionalExtension;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

pub(in crate::store) const TABLE: &str = "saved_view";

impl Document for SavedView {
    fn document_id(&self) -> String {
        self.id.to_string()
    }
}

/// The layouts the workspace toolbar's menu lists. Reading it must not parse every layout's charts
/// and drawings each time.
#[derive(Debug, Default, PartialEq)]
pub struct LayoutIndex {
    /// `(id, name)` in saved order.
    pub layouts: Vec<(u64, String)>,
}

/// Everything a read of the saved layouts is made from: while it is the same, so are they.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum LayoutsStamp {
    /// The rows, and the setting that puts back what an older build dropped from them.
    Rows {
        revision: Revision,
        kept: Option<String>,
    },
    /// Changes to the rows are not being counted: any write may have been one.
    Database(ChangeStamp),
}

/// The id and name of the layouts last read, by the length and hash of the stored text; `None` for a row
/// this build cannot read, which only decoding all of it tells.
#[derive(Default)]
pub(in crate::store) struct LayoutHeads {
    hasher: RandomState,
    /// The records the rows were read with, which are a part of what they say.
    kept: Option<Records>,
    heads: HashMap<(usize, u64), Option<(u64, String)>>,
}

/// A layout from its stored text, or `None` when this build cannot read it.
fn decode(payload: &str, kept: Option<&Records>) -> Option<SavedView> {
    let Some(kept) = kept else {
        return serde_json::from_str(payload).ok();
    };
    let mut row = serde_json::from_str(payload).ok()?;
    restore_kept(kept, std::slice::from_mut(&mut row));
    serde_json::from_value(row).ok()
}

impl Store {
    pub fn saved_views(&self) -> Vec<SavedView> {
        self.documents("saved_view")
    }

    /// Read just the open layout, even when the library holds many other charts.
    /// Like `saved_views`, restore timeframes stripped by an older build and skip
    /// unreadable rows. A write still needs a strict read of the full collection.
    pub fn saved_view(&self, id: u64) -> Option<SavedView> {
        let payload = self
            .connection
            .prepare_cached("SELECT payload FROM saved_view WHERE id = ?1")
            .ok()?
            .query_row([id.to_string()], |row| row.get::<_, String>(0))
            .ok()?;
        let view = decode(&payload, self.kept_of(TABLE).as_ref())?;
        (view.id == id).then_some(view)
    }

    /// Whether the layout `id` is stored. A row this build cannot read still counts.
    pub fn has_saved_view(&self, id: u64) -> rusqlite::Result<bool> {
        self.connection
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM saved_view WHERE id = ?1)")?
            .query_row([id.to_string()], |row| row.get(0))
    }

    /// The stamp of the saved layouts, for a read of them to be kept by; `None` inside an open
    /// transaction. As cheap to ask every frame as [`Self::change_stamp`]: only a write to the
    /// database has it read again.
    pub(crate) fn layouts_stamp(&self) -> Option<Arc<LayoutsStamp>> {
        let stamp = self.change_stamp()?;
        let read = || {
            self.read_layouts_stamp()
                .unwrap_or(LayoutsStamp::Database(stamp))
        };
        Some(self.frame_caches.layouts_stamp.get(Some(stamp), read))
    }

    fn read_layouts_stamp(&self) -> Option<LayoutsStamp> {
        let revision = self.revision(TABLE)?;
        let kept = self
            .connection
            .prepare_cached("SELECT value FROM setting WHERE key = ?1")
            .ok()?
            .query_row([kept_timeframes::KEY], |row| row.get(0))
            .optional()
            .ok()?;
        Some(LayoutsStamp::Rows { revision, kept })
    }

    /// The saved layouts' index, rebuilt only after a write to them: the open layout menu asks
    /// every frame, and parsing every layout each time would keep the UI thread busy.
    pub fn layout_index(&self) -> Arc<LayoutIndex> {
        self.frame_caches
            .layout_index
            .get(self.layouts_stamp(), || self.read_layout_index())
    }

    /// Lists exactly the layouts [`Self::saved_views`] reads. Only those whose text was not there
    /// the last time are decoded. SQLite does not sort them: it would copy every layout whole to
    /// do so.
    fn read_layout_index(&self) -> LayoutIndex {
        let mut index = LayoutIndex::default();
        let kept = self.kept_of(TABLE);
        let mut known = self.frame_caches.layout_heads.borrow_mut();
        if known.kept != kept {
            known.heads.clear();
        }
        let mut before = std::mem::take(&mut known.heads);
        let Ok(mut statement) = self
            .connection
            .prepare_cached("SELECT payload, position FROM saved_view")
        else {
            return index;
        };
        let Ok(mut rows) = statement.query([]) else {
            return index;
        };
        let mut found = Vec::new();
        while let Ok(Some(row)) = rows.next() {
            let Some(payload) = row.get_ref(0).ok().and_then(|value| value.as_str().ok()) else {
                continue;
            };
            let key = (payload.len(), known.hasher.hash_one(payload));
            known.heads.entry(key).or_insert_with(|| {
                before.remove(&key).unwrap_or_else(|| {
                    decode(payload, kept.as_ref()).map(|view| (view.id, view.name))
                })
            });
            found.push((row.get(1).unwrap_or(i64::MAX), key));
        }
        // Stable: rows of the same position stay in the order they are stored in, as in SQL.
        found.sort_by_key(|(position, _)| *position);
        for (_, key) in found {
            if let Some(Some(head)) = known.heads.get(&key) {
                index.layouts.push(head.clone());
            }
        }
        known.kept = kept;
        index
    }

    /// Replaces the saved layouts. What is shared within a layout that is not among them any more
    /// goes with it.
    pub fn replace_saved_views(&self, views: &[SavedView]) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            let gone = self.replace_reporting(TABLE, views, Writer::App)?;
            self.remove_synced_of_layouts(&layout_ids(&gone))
        })
    }

    /// Edits the saved layout `id` alone: `edit` is given it, or `None` when there is none, and
    /// answers what it is to be, `None` for deleted. A new one goes last. Refused, like every
    /// write of the library, while it holds a layout this build cannot read.
    pub fn edit_saved_view(
        &self,
        id: u64,
        edit: impl FnOnce(Option<SavedView>) -> Option<SavedView>,
    ) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            let gone = self.edit_document(TABLE, &id.to_string(), edit)?;
            self.remove_synced_of_layouts(&layout_ids(&gone))
        })
    }
}

fn layout_ids(rows: &[String]) -> HashSet<u64> {
    rows.iter().filter_map(|id| id.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::Timeframe;

    fn view(id: u64) -> SavedView {
        SavedView {
            id,
            name: "BTC watch".into(),
            timeframe: Timeframe::HOUR_1,
            created_at_ms: 1_000,
            charts: Vec::new(),
            columns: None,
            candle_count: 0,
            last_opened_at_ms: None,
            autosave: None,
            sync: Default::default(),
        }
    }

    const MARKET: &str = "BINANCE:BTCUSDT";

    /// `drawings` as a chart stores them: each names its market and the format that wrote it.
    fn filed(drawings: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
        drawings
            .into_iter()
            .map(|mut drawing| {
                if let Some(body) = drawing
                    .as_object_mut()
                    .and_then(|variant| variant.values_mut().next())
                    .and_then(serde_json::Value::as_object_mut)
                    .filter(|body| body.get("since").is_none())
                {
                    body.insert("market".into(), MARKET.into());
                    body.insert("since".into(), crate::model::drawings::MARKET_FORMAT.into());
                }
                drawing
            })
            .collect()
    }

    /// A layout whose one chart holds `drawings` (as stored JSON).
    fn view_with(drawings: Vec<serde_json::Value>) -> SavedView {
        let mut value = serde_json::to_value(view(3)).unwrap();
        value["charts"] = serde_json::json!([{
            "id": 1,
            "symbol": "BTC",
            "source": local_charts_market_core::DataSource::Binance,
            "log_scale": false,
            "y_zoom": 1.0,
            "indicators": crate::model::IndicatorConfig::default(),
            "drawings": drawings,
        }]);
        serde_json::from_value(value).expect("a layout")
    }

    #[test]
    fn every_line_tool_and_a_future_one_survive_the_database_exactly() {
        use crate::model::{Anchor, Drawing, Placement, Tool};
        let anchors: Vec<Anchor> = (0..4)
            .map(|index| Anchor {
                time_ms: 1_700_000_000_000 + index * 3_600_000,
                price: 100.0 + index as f64 * 7.5,
            })
            .collect();
        let mut stored: Vec<serde_json::Value> = Tool::line_tools()
            .enumerate()
            .map(|(index, tool)| {
                let count = match tool.spec().placement {
                    Placement::Points(count) => usize::from(count),
                    _ => 1,
                };
                let mut style = tool.default_style();
                style.pitchfork_levels[4].line.enabled = true;
                style.regression.lower_dev = -3.5;
                let mut drawing =
                    Drawing::build(tool, index as u64 + 1, &anchors[..count], style).unwrap();
                drawing.set_text("kept");
                serde_json::to_value(&drawing).unwrap()
            })
            .collect();
        // A tool from a build newer than this one rides along untouched.
        stored.push(serde_json::json!({"Shape": {"id": 99, "geometry": {"hologram": {"x": 1}}}}));
        let stored = filed(stored);
        let store = Store::open_in_memory().expect("open");
        store
            .replace_saved_views(&[view_with(stored.clone())])
            .expect("write");
        let loaded = store.saved_views();
        let drawings = loaded[0].charts[0].drawings.get(MARKET);
        assert_eq!(drawings.len(), 18);
        assert!(matches!(drawings[17], Drawing::Unreadable(_)));
        // Written back, the row is what it was: the readable ones re-encode identically and the
        // unreadable one verbatim.
        store.replace_saved_views(&loaded).expect("rewrite");
        let again = store.saved_views();
        let back = serde_json::to_value(&again[0].charts[0].drawings).unwrap();
        assert_eq!(back, serde_json::Value::Array(stored));
    }

    #[test]
    fn every_forecast_volume_and_measurement_tool_survives_the_database_exactly() {
        use crate::model::{Anchor, Drawing, Placement, Tool};
        let anchors: Vec<Anchor> = (0..7)
            .map(|index| Anchor {
                time_ms: 1_700_000_000_000 + index * 3_600_000,
                price: 100.0 + (index % 3) as f64 * 7.5 + index as f64,
            })
            .collect();
        let stored: Vec<serde_json::Value> = Tool::forecast_tools()
            .enumerate()
            .map(|(index, tool)| {
                let count = match tool.spec().placement {
                    Placement::Points(count) => usize::from(count),
                    _ => 1,
                };
                let mut style = tool.default_style();
                style.position.account = 5_000.0;
                style.profile.rows = 12;
                let drawing =
                    Drawing::sample(tool, index as u64 + 1, &anchors[..count], style).unwrap();
                serde_json::to_value(&drawing).unwrap()
            })
            .collect();
        let stored = filed(stored);
        let store = Store::open_in_memory().expect("open");
        store
            .replace_saved_views(&[view_with(stored.clone())])
            .expect("write");
        let loaded = store.saved_views();
        let drawings = loaded[0].charts[0].drawings.get(MARKET);
        assert_eq!(drawings.len(), 12);
        assert!(drawings.iter().all(|drawing| drawing.tool().is_some()));
        store.replace_saved_views(&loaded).expect("rewrite");
        let again = store.saved_views();
        let back = serde_json::to_value(&again[0].charts[0].drawings).unwrap();
        assert_eq!(back, serde_json::Value::Array(stored));
    }

    #[test]
    fn every_pattern_wave_and_cycle_survives_the_database_exactly() {
        use crate::model::pattern::elliott::Degree;
        use crate::model::{Anchor, Drawing, Placement, Tool};
        let anchors: Vec<Anchor> = (0..7)
            .map(|index| Anchor {
                time_ms: 1_700_000_000_000 + index * 3_600_000,
                price: 100.0 + (index % 3) as f64 * 7.5 + index as f64,
            })
            .collect();
        let stored: Vec<serde_json::Value> = Tool::pattern_tools()
            .enumerate()
            .map(|(index, tool)| {
                let count = match tool.spec().placement {
                    Placement::Points(count) => usize::from(count),
                    _ => 1,
                };
                let mut style = tool.default_style();
                style.pattern.degree = Degree::Supercycle;
                style.pattern.precision = 4;
                let drawing =
                    Drawing::build(tool, index as u64 + 1, &anchors[..count], style).unwrap();
                serde_json::to_value(&drawing).unwrap()
            })
            .collect();
        let stored = filed(stored);
        let store = Store::open_in_memory().expect("open");
        store
            .replace_saved_views(&[view_with(stored.clone())])
            .expect("write");
        let loaded = store.saved_views();
        let drawings = loaded[0].charts[0].drawings.get(MARKET);
        assert_eq!(drawings.len(), 14);
        assert!(drawings.iter().all(|drawing| drawing.tool().is_some()));
        store.replace_saved_views(&loaded).expect("rewrite");
        let again = store.saved_views();
        let back = serde_json::to_value(&again[0].charts[0].drawings).unwrap();
        assert_eq!(back, serde_json::Value::Array(stored));
    }

    #[test]
    fn every_fibonacci_and_gann_tool_survives_the_database_exactly() {
        use crate::model::fib::style::FibLevel;
        use crate::model::{Anchor, Drawing, Placement, Tool};
        let anchors: Vec<Anchor> = (0..4)
            .map(|index| Anchor {
                time_ms: 1_700_000_000_000 + index * 3_600_000,
                price: 100.0 + (index % 3) as f64 * 7.5 + index as f64,
            })
            .collect();
        let stored: Vec<serde_json::Value> = Tool::fib_tools()
            .enumerate()
            .map(|(index, tool)| {
                let Placement::Points(count) = tool.spec().placement else {
                    panic!("{tool:?} is placed by points");
                };
                let mut style = tool.default_style();
                let mut fib = style.fib.expect("a Fibonacci tool carries its levels");
                fib.levels.push(FibLevel {
                    ratio: 0.9,
                    color: [9, 8, 7, 255],
                    ..FibLevel::default()
                });
                fib.reverse = true;
                style.fib = Some(fib);
                let drawing = Drawing::build(
                    tool,
                    index as u64 + 1,
                    &anchors[..usize::from(count)],
                    style,
                )
                .unwrap();
                serde_json::to_value(&drawing).unwrap()
            })
            .collect();
        let stored = filed(stored);
        let store = Store::open_in_memory().expect("open");
        store
            .replace_saved_views(&[view_with(stored.clone())])
            .expect("write");
        let loaded = store.saved_views();
        let drawings = loaded[0].charts[0].drawings.get(MARKET);
        assert_eq!(drawings.len(), Tool::fib_tools().count());
        assert!(drawings.iter().all(|drawing| drawing.tool().is_some()));
        store.replace_saved_views(&loaded).expect("rewrite");
        let again = store.saved_views();
        let back = serde_json::to_value(&again[0].charts[0].drawings).unwrap();
        assert_eq!(back, serde_json::Value::Array(stored));
    }

    #[test]
    fn saved_views_round_trip_in_order() {
        let store = Store::open_in_memory().expect("open");
        store
            .replace_saved_views(&[view(7), view(9)])
            .expect("write");
        let loaded = store.saved_views();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].id, 7);
        assert_eq!(loaded[1].id, 9);
        assert_eq!(store.saved_view(9).as_ref(), Some(&loaded[1]));
        assert!(store.saved_view(8).is_none());
    }

    #[test]
    fn layout_index_is_reused_until_the_database_changes() {
        let store = Store::open_in_memory().expect("open");
        store
            .replace_saved_views(&[view(7), view(9)])
            .expect("write");
        let first = store.layout_index();
        assert_eq!(
            first.layouts,
            [(7, "BTC watch".to_string()), (9, "BTC watch".to_string())]
        );
        assert!(Arc::ptr_eq(&first, &store.layout_index()));

        store.replace_saved_views(&[view(7)]).expect("write");
        let after = store.layout_index();
        assert!(!Arc::ptr_eq(&first, &after));
        assert_eq!(after.layouts.len(), 1);
    }

    #[test]
    fn layout_index_sees_a_write_from_another_connection() {
        let path = std::env::temp_dir().join(format!(
            "degenview-layout-index-{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let reader = Store::open(&path).expect("open reader");
        let writer = Store::open(&path).expect("open writer");
        assert!(reader.layout_index().layouts.is_empty());

        writer.replace_saved_views(&[view(3)]).expect("write");
        assert_eq!(reader.layout_index().layouts[0].0, 3);

        drop((reader, writer));
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }
}
