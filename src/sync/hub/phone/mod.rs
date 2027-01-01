//! Project only the supported fields, including when returning a conflict.
//! Edits to lists preserve unseen rows. Replacements of typed documents
//! require the exact observed version and an intact projection.

use super::{Client, Device, Fault, Result, Row, Value};
use crate::model::watchlist::{
    MAX_ENTRIES_PER_LIST, MAX_NAME_CHARS, Watchlist, WatchlistEntry, WatchlistInstrument,
};
use crate::sync::record::{FAVORITES_ID, RecordName, SCHEMA_VERSION, policy::EntityKind};
use local_charts_chart_core::grid::{ChartColumn, column_shares};
use local_charts_market_core::{DataSource, InstrumentId, Timeframe, market::session::SessionMode};
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::collections::HashSet;

mod artwork;
pub(super) mod document;
mod layout;
pub(super) mod setting;
mod template;

fn decode(value: &Value) -> Result<Json> {
    if value.schema != SCHEMA_VERSION {
        return Err(Fault::Newer);
    }
    let bytes = super::policy::unpack(value)?;
    serde_json::from_slice(&bytes).map_err(|_| Fault::Invalid)
}

fn symbol_ok(symbol: &str) -> bool {
    !symbol.is_empty()
        && symbol.trim() == symbol
        && symbol.len() <= 128
        && !symbol.chars().any(char::is_control)
        && !symbol.starts_with("portfolio:")
}

fn market(entry: &Json) -> Option<(u64, InstrumentId)> {
    let item = entry.get("Instrument")?;
    if !item["card"].is_null() {
        return None;
    }
    let instrument: InstrumentId = serde_json::from_value(item["instrument"].clone()).ok()?;
    symbol_ok(&instrument.symbol).then_some((item["id"].as_u64()?, instrument))
}

fn chart(c: &Json) -> Option<Json> {
    let symbol = c["symbol"].as_str()?;
    if !c["card"].is_null() || !symbol_ok(symbol) {
        return None;
    }
    let source: DataSource = serde_json::from_value(c["source"].clone()).ok()?;
    let timeframe: Option<Timeframe> = serde_json::from_value(c["timeframe"].clone()).ok()?;
    let session: Option<SessionMode> = serde_json::from_value(c["session"].clone()).ok()?;
    Some(json!({
        "id":c["id"].as_u64()?, "symbol":symbol, "source":source,
        "timeframe":timeframe, "session":session,
    }))
}

/// Include only the arrangement of the charts the phone can display. Never
/// copy a column object wholesale, even if a later desktop adds fields to it.
fn columns(saved: &Json, visible: &[Json]) -> Option<Vec<Json>> {
    let columns: Vec<ChartColumn> = serde_json::from_value(saved.clone()).ok()?;
    let mut pending = visible
        .iter()
        .filter_map(|chart| chart["id"].as_u64())
        .collect::<HashSet<_>>();
    let mut grid = Vec::new();
    for (column, width) in columns.iter().zip(column_shares(&columns)) {
        let (ids, heights): (Vec<_>, Vec<_>) = column
            .chart_ids()
            .iter()
            .copied()
            .zip(column.row_shares())
            .filter(|(id, _)| pending.remove(id))
            .unzip();
        if !ids.is_empty() {
            grid.push(
                json!({"id":column.id, "chart_ids":ids, "horizontal":column.horizontal(),
                "width":width, "heights":heights}),
            );
        }
    }
    pending.is_empty().then_some(grid)
}

impl Client {
    pub(super) fn readable(&self, mut row: Row, name: &RecordName) -> Result<Option<Row>> {
        if self.kind == Device::Computer {
            return Ok(Some(row));
        }
        if self.format.is_some() && document::handles(name.kind) {
            if let Some(value) = &mut row.value {
                if value.schema != SCHEMA_VERSION {
                    return Err(Fault::Newer);
                }
                let bytes = super::policy::unpack(value)?;
                let raw = serde_json::from_slice(&bytes).map_err(|_| Fault::Invalid)?;
                let document = document::project(name, raw)?;
                let projected = serde_json::to_vec(&document).map_err(|_| Fault::Invalid)?;
                if projected.len() > super::RECORD_BYTES {
                    return Err(Fault::RecordTooLarge);
                }
                // Only reuse the desktop encoding when its full contents
                // match the authorized projection byte for byte.
                if projected != bytes.as_ref() {
                    value.payload = projected;
                }
                value.origin = "desktop".into();
            }
            row.value = row.value.map(Value::compact);
            return Ok(Some(row));
        }
        if !matches!(name.kind, EntityKind::Watchlist | EntityKind::Layout) {
            return Ok(None);
        }
        if let Some(value) = &mut row.value {
            let body = decode(value)?;
            let mut preview = json!({
                "id":body["id"].as_u64().ok_or(Fault::Invalid)?,
                "name":body["name"].as_str().ok_or(Fault::Invalid)?,
            });
            if name.kind == EntityKind::Layout {
                let timeframe = serde_json::from_value::<Timeframe>(body["timeframe"].clone()).ok();
                preview["timeframe"] = json!(timeframe);
                let charts = body["charts"].as_array().ok_or(Fault::Invalid)?;
                let visible: Vec<_> = charts.iter().filter_map(chart).collect();
                if let Some(grid) = columns(&body["columns"], &visible) {
                    preview["columns"] = Json::Array(grid);
                }
                preview["charts"] = Json::Array(visible);
            } else {
                let entries = body["entries"].as_array().ok_or(Fault::Invalid)?;
                preview["entries"] = Json::Array(
                    entries
                        .iter()
                        .filter_map(|entry| {
                            let (id, instrument) = market(entry)?;
                            let mut row = json!({"id":id,"instrument":instrument});
                            if self.format.is_some() {
                                let item = &entry["Instrument"];
                                if let Some(label) = item["display_name"]
                                    .as_str()
                                    .or_else(|| item["name"].as_str())
                                    .filter(|s| !s.trim().is_empty() && *s != instrument.symbol)
                                {
                                    row["label"] = json!(label);
                                }
                            }
                            Some(row)
                        })
                        .collect(),
                );
            }
            // A desktop's local device identifier is not part of a preview.
            value.origin = "desktop".into();
            value.payload = serde_json::to_vec(&preview).map_err(|_| Fault::Invalid)?;
            if value.payload.len() > super::RECORD_BYTES {
                return Err(Fault::RecordTooLarge);
            }
        }
        if self.format.is_some() {
            row.value = row.value.map(Value::compact);
        }
        Ok(Some(row))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    add: Vec<Addition>,
    remove: Vec<u64>,
    /// Used only to create a list where there isn't one yet.
    name: Option<String>,
    /// Only an explicit rename can change an existing list's title.
    rename: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Addition {
    source: DataSource,
    symbol: String,
}

/// Preserve every field except the membership change, even those a desktop
/// build newer than this one added. Do not deserialize and rewrite the list.
pub(super) fn edit(record: &RecordName, value: &Value, prior: Option<&Row>) -> Result<Value> {
    if record.kind != EntityKind::Watchlist {
        return Err(Fault::Forbidden);
    }
    let favorites = record.id == FAVORITES_ID;
    let previous = prior.and_then(|row| row.value.as_ref());
    if prior.is_some() && previous.is_none() {
        // Even an edit that names the tombstone must not recreate this list.
        return Err(Fault::Forbidden);
    }
    let edit: Edit = serde_json::from_value(decode(value)?).map_err(|_| Fault::Invalid)?;
    if edit.add.len() > MAX_ENTRIES_PER_LIST
        || edit.remove.len() > MAX_ENTRIES_PER_LIST
        || (favorites || previous.is_none()) && edit.rename.is_some()
        || edit.add.is_empty()
            && edit.remove.is_empty()
            && edit.rename.is_none()
            && (favorites || previous.is_some())
    {
        return Err(Fault::Invalid);
    }
    let mut body = match (previous, edit.name) {
        (Some(old), None) => decode(old)?,
        (None, Some(name))
            if !name.trim().is_empty()
                && name.chars().count() <= MAX_NAME_CHARS
                && !name.chars().any(char::is_control) =>
        {
            let id = if favorites {
                0
            } else {
                record
                    .id
                    .parse::<u64>()
                    .ok()
                    .filter(|id| *id > 0 && *id <= i64::MAX as u64)
                    .ok_or(Fault::Invalid)?
            };
            json!({"id":id,"is_favorites":favorites,"name":name,
                "entries":[],"created_at_ms":value.modified})
        }
        _ => return Err(Fault::Invalid),
    };
    if let Some(title) = edit.rename {
        body["name"] = json!(Watchlist::validated(&title).map_err(|_| Fault::Invalid)?);
    }
    let entries = body["entries"].as_array_mut().ok_or(Fault::Invalid)?;
    let mut remove: HashSet<_> = edit.remove.iter().copied().collect();
    if remove.len() != edit.remove.len() {
        return Err(Fault::Invalid);
    }
    let mut keys = HashSet::new();
    entries.retain(|entry| {
        if let Some((id, instrument)) = market(entry) {
            if remove.remove(&id) {
                return false;
            }
            keys.insert(instrument.key());
        }
        true
    });
    if !remove.is_empty() {
        return Err(Fault::Invalid);
    }
    for Addition { source, symbol } in edit.add {
        if !symbol_ok(&symbol) {
            return Err(Fault::Invalid);
        }
        let item = WatchlistInstrument::from_market(source, &symbol, &symbol);
        if !keys.insert(item.instrument.key()) {
            return Err(Fault::Invalid);
        }
        entries.push(json!(WatchlistEntry::Instrument(item)));
    }
    body["updated_at_ms"] = json!(value.modified);
    let revision = previous.map_or(1, |old| old.revision.saturating_add(1));
    Ok(Value {
        revision,
        payload: serde_json::to_vec(&body).map_err(|_| Fault::Invalid)?,
        ..value.clone()
    }
    .compact())
}
