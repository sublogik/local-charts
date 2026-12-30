//! How a layout, a template and a tab with panels or stacked contents are written.
//!
//! Rows of their own, never a new field on the rows charts alone have: an older version rewrites
//! all of those when it saves one, and drops what it does not know. Every row says its version. One
//! of a newer version is neither read nor written over.

use super::slot::Arrangement;
use crate::model::SavedView;
use crate::model::drawings::synced::SyncedDrawing;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The version this build writes, and the newest it reads.
pub const VERSION: u32 = 1;

/// The tables of these rows, which are also the names of their kinds for sync. Older versions know
/// none of them.
pub const LAYOUTS: &str = "panel_layout";
pub const TEMPLATES: &str = "panel_template";
pub const DRAWINGS: &str = "panel_drawing";

/// Whether sync carries these kinds. Until it does, a layout that other devices hold is not
/// converted here: they would be told to delete it and never get what took its place.
pub const SYNCED: bool = false;

/// What a tab's row says beside its workspace.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct TabPanels {
    #[serde(default, rename = "panels")]
    pub slots: Arrangement,
    /// The tab is one slot that left its layout, or was made on its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alone: bool,
    /// The tab it left, whose link groups it is still in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<u64>,
    /// The saved layout it left there, whose shared drawings it still shows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home_layout: Option<u64>,
}

#[derive(Deserialize, Serialize)]
struct LayoutRow {
    id: u64,
    version: u32,
    layout: SavedView,
    panels: Arrangement,
}

/// The JSON of a layout (or template) with its panels.
pub fn encode(view: &SavedView) -> serde_json::Result<Value> {
    serde_json::to_value(LayoutRow {
        id: view.id,
        version: VERSION,
        layout: view.clone(),
        panels: view.panels.clone().unwrap_or_default(),
    })
}

/// A chart layout's stored JSON as a row of this kind, with everything in it as it was.
pub fn converted(id: u64, layout: Value) -> Value {
    serde_json::json!({
        "id": id,
        "version": VERSION,
        "layout": layout,
        "panels": Arrangement::default(),
    })
}

/// Reads a row back. `None` for one of a newer version, or one that is damaged.
pub fn decode(row: &Value) -> Option<SavedView> {
    readable(row).then_some(())?;
    let row = LayoutRow::deserialize(row).ok()?;
    if row.id != row.layout.id {
        return None;
    }
    let mut view = row.layout;
    view.panels = Some(row.panels);
    Some(view)
}

/// The JSON of a drawing shared within a layout with panels: what one within a chart layout says,
/// and the version.
pub fn encode_drawing(drawing: &SyncedDrawing) -> serde_json::Result<Value> {
    serde_json::to_value(drawing).map(converted_drawing)
}

/// A drawing's stored JSON as a row of this kind, with everything in it as it was.
pub fn converted_drawing(mut drawing: Value) -> Value {
    if let Some(row) = drawing.as_object_mut() {
        // A source row can already carry a version. Never downgrade it during a move.
        row.entry("version").or_insert(VERSION.into());
    }
    drawing
}

/// Reads a drawing's row back. `None` for one of a newer version, or one that is damaged.
pub fn decode_drawing(row: &Value) -> Option<SyncedDrawing> {
    row.get("version")?;
    editable_drawing(row)
}

/// A synced source need not have the panel format version yet. If it does have
/// a version, a typed edit must understand it as well as the drawing itself.
pub(crate) fn editable_drawing(row: &Value) -> Option<SyncedDrawing> {
    if row.get("version").is_some() && !readable(row) {
        return None;
    }
    SyncedDrawing::deserialize(row)
        .ok()
        // A sound wrapper can still hold an opaque drawing from a newer build.
        .filter(|row| row.is_sound() && row.drawing.tool().is_some())
}

/// Whether the row is of a version this build may write over.
pub fn readable(row: &Value) -> bool {
    row.get("version")
        .and_then(Value::as_u64)
        .is_some_and(|version| version <= u64::from(VERSION))
}

/// Carries over to `new` what the stored row `old` says that this version cannot read. `known` is
/// `old` as this version reads and writes it: a key missing there was never understood, so it is
/// kept, while one that is there was understood and `new` decides. Parts of a list are matched by
/// their `id`.
pub fn carry_unknown(old: &Value, known: &Value, new: &mut Value) {
    match (old, known, new) {
        (Value::Object(old), Value::Object(known), Value::Object(new)) => {
            carry_fields(old, known, new);
        }
        (Value::Array(old), Value::Array(known), Value::Array(new)) => {
            for item in new {
                let Some(id) = part_id(item) else { continue };
                if let (Some(old), Some(known)) = (part(old, id), part(known, id)) {
                    carry_unknown(old, known, item);
                }
            }
        }
        _ => {}
    }
}

fn carry_fields(
    old: &Map<String, Value>,
    known: &Map<String, Value>,
    new: &mut Map<String, Value>,
) {
    for (key, value) in old {
        match (known.get(key), new.get_mut(key)) {
            (None, None) => {
                new.insert(key.clone(), value.clone());
            }
            (Some(known), Some(new)) => carry_unknown(value, known, new),
            (None, Some(_)) | (Some(_), None) => {}
        }
    }
}

fn part_id(item: &Value) -> Option<u64> {
    // A content is written as `{ "panel": { "id": .. } }`.
    item.get("id")
        .or_else(|| item.get("panel")?.get("id"))
        .and_then(Value::as_u64)
}

fn part(list: &[Value], id: u64) -> Option<&Value> {
    list.iter().find(|item| part_id(item) == Some(id))
}
