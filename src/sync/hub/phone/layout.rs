//! The phone edits the visible part of a saved layout by stable chart id.
//! A layout owns chart structure. Its drawings remain separate versioned rows.
//! Preserve desktop-only chart state even on a rename or interval change.
use super::{Fault, Json, RecordName, Result, Row, chart, columns, decode};
use crate::model::{ChartAppearance, ChartSyncSettings, IndicatorConfig, SavedView};
use crate::sync::record::validate::{MAX_CHARTS_PER_LAYOUT, MAX_NAME_CHARS};
use local_charts_market_core::Timeframe;
use rusqlite::Connection;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use std::collections::{HashMap, HashSet};

fn typed<T: DeserializeOwned + Serialize>(v: &Json) -> Result<Json> {
    let item: T = serde_json::from_value(v.clone()).map_err(|_| Fault::Invalid)?;
    serde_json::to_value(item).map_err(|_| Fault::Invalid)
}

fn option<T: DeserializeOwned + Serialize + Default + PartialEq>(
    out: &mut Json,
    raw: &Json,
    key: &str,
) {
    if let Some(v) = raw.get(key)
        && let Ok(known) = serde_json::from_value::<T>(v.clone())
        && known != T::default()
        && let Ok(safe) = serde_json::to_value(known)
    {
        out[key] = safe;
    }
}

fn slot(raw: &Json) -> Option<Json> {
    let mut card = chart(raw)?;
    for key in [
        "extended_days",
        "dividend_adjusted",
        "scale_inverted",
        "legend_collapsed",
    ] {
        if raw[key] == true {
            card[key] = json!(true);
        }
    }
    // The default appearance is common to every new chart. Never repeat it
    // for every slot in the layout or store it a second time on the phone.
    option::<ChartAppearance>(&mut card, raw, "appearance");
    option::<IndicatorConfig>(&mut card, raw, "indicators");
    Some(card)
}

pub(super) fn project(name: &RecordName, raw: &Json) -> Result<Json> {
    let id = raw["id"].as_u64().ok_or(Fault::Invalid)?;
    if id.to_string() != name.id {
        return Err(Fault::Invalid);
    }
    let mut visible = json!({
        "id":id, "name":raw["name"].as_str().ok_or(Fault::Invalid)?,
        "timeframe":typed::<Timeframe>(&raw["timeframe"]).ok(),
    });
    let charts: Vec<_> = raw["charts"]
        .as_array()
        .ok_or(Fault::Invalid)?
        .iter()
        .filter_map(slot)
        .collect();
    if let Some(grid) = columns(&raw["columns"], &charts) {
        visible["columns"] = Json::Array(grid);
    }
    option::<ChartSyncSettings>(&mut visible, raw, "sync");
    visible["charts"] = Json::Array(charts);
    Ok(visible)
}

fn id(doc: &Json) -> Result<u64> {
    doc["id"].as_u64().ok_or(Fault::Invalid)
}

fn validate_grid(grid: &Json, slots: &HashSet<u64>) -> Result<()> {
    if grid.is_null() {
        return Ok(());
    }
    let groups = grid.as_array().ok_or(Fault::Invalid)?;
    let mut ids = HashSet::new();
    let mut seen = HashSet::new();
    let mut orientation = None;
    for group in groups {
        let horizontal = group["horizontal"].as_bool().ok_or(Fault::Invalid)?;
        if !ids.insert(id(group)?)
            || orientation
                .replace(horizontal)
                .is_some_and(|h| h != horizontal)
        {
            return Err(Fault::Invalid);
        }
        let members = group["chart_ids"].as_array().ok_or(Fault::Invalid)?;
        let heights = group["heights"].as_array().ok_or(Fault::Invalid)?;
        if members.is_empty()
            || members.len() != heights.len()
            || heights
                .iter()
                .chain([&group["width"]])
                .any(|n| n.as_u64().is_none_or(|n| n == 0 || n > u32::MAX as u64))
        {
            return Err(Fault::Invalid);
        }
        for n in members {
            if !seen.insert(n.as_u64().ok_or(Fault::Invalid)?) {
                return Err(Fault::Invalid);
            }
        }
    }
    if seen != *slots {
        return Err(Fault::Invalid);
    }
    Ok(())
}

// Reject a structural change if it would remove unseen charts or resize
// through a desktop-only panel. Renaming and per-chart edits still work.
fn patch(base: &mut Json, original: &Json, next: &Json, fields: &[&str]) -> Result<()> {
    for &key in fields {
        if original.get(key) == next.get(key) {
            continue;
        }
        if matches!(key, "appearance" | "indicators" | "sync")
            && let Some(old) = base.get(key)
        {
            let canonical = match key {
                "appearance" => typed::<ChartAppearance>(old)?,
                "indicators" => typed::<IndicatorConfig>(old)?,
                _ => typed::<ChartSyncSettings>(old)?,
            };
            if &canonical != old {
                return Err(Fault::Newer);
            }
        }
        let map = base.as_object_mut().ok_or(Fault::Invalid)?;
        match next.get(key) {
            None | Some(Json::Null) => {
                if key == "indicators" {
                    map.insert(key.into(), json!(IndicatorConfig::default()));
                } else {
                    map.remove(key);
                }
            }
            Some(v) => {
                map.insert(key.into(), v.clone());
            }
        }
    }
    Ok(())
}

const CHART_FIELDS: &[&str] = &[
    "symbol",
    "source",
    "timeframe",
    "session",
    "extended_days",
    "dividend_adjusted",
    "scale_inverted",
    "legend_collapsed",
    "appearance",
    "indicators",
];

fn new_chart(doc: &Json) -> Result<Json> {
    let mut base = json!({"id":id(doc)?, "y_zoom":1.0, "indicators":IndicatorConfig::default()});
    patch(&mut base, &Json::Null, doc, CHART_FIELDS)?;
    Ok(base)
}

fn unchanged_columns(raw: &Json) -> bool {
    raw.is_null()
        || raw.as_array().is_some_and(|columns| {
            columns.iter().all(|c| {
                c.as_object().is_some_and(|o| {
                    o.keys().all(|k| {
                        matches!(
                            k.as_str(),
                            "id" | "horizontal" | "width" | "heights" | "chart_ids"
                        )
                    })
                })
            })
        })
}

fn clear_to_remove(db: &Connection, name: &RecordName, prev: &Json) -> Result<()> {
    // Deleting a layout must never silently delete a chart the phone didn't
    // see, a desktop study or a drawing made while the layout was offline.
    let shown = project(name, prev)?;
    let charts = prev["charts"].as_array().ok_or(Fault::Invalid)?;
    if charts.len() != shown["charts"].as_array().unwrap().len()
        || !unchanged_columns(&prev["columns"])
        || prev.as_object().unwrap().keys().any(|k| {
            !matches!(
                k.as_str(),
                "id" | "name"
                    | "created_at_ms"
                    | "timeframe"
                    | "charts"
                    | "columns"
                    | "sync"
                    | "candle_count"
            )
        })
    {
        return Err(Fault::Forbidden);
    }
    for (before, visible) in charts.iter().zip(shown["charts"].as_array().unwrap()) {
        let fresh = new_chart(visible)?;
        let original = typed::<crate::model::PersistedChart>(before)?;
        let clean = typed::<crate::model::PersistedChart>(&fresh)?;
        if original != clean
            || before
                .as_object()
                .unwrap()
                .iter()
                .any(|(k, v)| original.get(k) != Some(v))
        {
            return Err(Fault::Forbidden);
        }
    }
    let children: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM hub_record WHERE name GLOB ?1 AND deleted IS NULL)",
        [format!("layoutdrawing.{}.*", name.id)],
        |r| r.get(0),
    )?;
    if children {
        return Err(Fault::Forbidden);
    }
    let mut select = db.prepare_cached(&format!(
        "SELECT {} FROM hub_record WHERE name GLOB 'syncdrawing.*' AND deleted IS NULL",
        Row::COLUMNS
    ))?;
    for row in select.query_map([], Row::read)? {
        let drawing = decode(row?.value.as_ref().ok_or(Fault::Invalid)?)?;
        if drawing["scope"]["layout"] == prev["id"] {
            return Err(Fault::Forbidden);
        }
    }
    Ok(())
}

pub(super) fn edit(
    db: &Connection,
    name: &RecordName,
    previous: Option<Json>,
    record: Option<Json>,
    modified: i64,
) -> Result<Option<Json>> {
    let Some(doc) = record else {
        clear_to_remove(db, name, previous.as_ref().ok_or(Fault::Forbidden)?)?;
        return Ok(None);
    };
    let label = doc["name"].as_str().ok_or(Fault::Invalid)?;
    if label.trim().is_empty()
        || label.chars().count() > MAX_NAME_CHARS
        || label.chars().any(char::is_control)
        || id(&doc)?.to_string() != name.id
    {
        return Err(Fault::Invalid);
    }
    let slots = doc["charts"].as_array().ok_or(Fault::Invalid)?;
    if slots.is_empty() || slots.len() > MAX_CHARTS_PER_LAYOUT {
        return Err(Fault::Invalid);
    }
    let ids = slots.iter().map(id).collect::<Result<HashSet<_>>>()?;
    if ids.len() != slots.len() {
        return Err(Fault::Invalid);
    }
    validate_grid(&doc["columns"], &ids)?;
    let result = if let Some(mut old) = previous {
        let seen = project(name, &old)?;
        let visible = seen["charts"].as_array().ok_or(Fault::Invalid)?;
        let mut edits = HashMap::new();
        for c in slots {
            edits.insert(id(c)?, c);
        }
        let mut original = HashMap::new();
        for c in visible {
            if original.insert(id(c)?, c).is_some() {
                return Err(Fault::Invalid);
            }
        }
        let existing = old["charts"].as_array_mut().ok_or(Fault::Invalid)?;
        let structural = seen["columns"] != doc["columns"];
        if structural && existing.len() != visible.len() {
            return Err(Fault::Forbidden);
        }
        // An explicit reorder uses the grid. Never match charts by their
        // array position, or move drawings onto the neighbour of a hidden card.
        if visible.iter().map(id).collect::<Result<Vec<_>>>()?
            != slots.iter().map(id).collect::<Result<Vec<_>>>()?
        {
            return Err(Fault::Forbidden);
        }
        let mut all = HashSet::new();
        for c in existing {
            let key = id(c)?;
            if !all.insert(key) {
                return Err(Fault::Invalid);
            }
            let Some(changed) = edits.get(&key) else {
                continue;
            };
            let was = original.get(&key).ok_or(Fault::Forbidden)?;
            if changed["symbol"] != was["symbol"] || changed["source"] != was["source"] {
                if c["pm_series"].as_array().is_some_and(|a| !a.is_empty()) || !c["card"].is_null()
                {
                    return Err(Fault::Forbidden);
                }
                for field in ["title", "image_url", "viewport"] {
                    c.as_object_mut().ok_or(Fault::Invalid)?.remove(field);
                }
            }
            patch(c, was, changed, CHART_FIELDS)?;
        }
        if structural && !unchanged_columns(&old["columns"]) {
            return Err(Fault::Newer);
        }
        patch(
            &mut old,
            &seen,
            &doc,
            &["name", "timeframe", "sync", "columns"],
        )?;
        old
    } else {
        let mut fresh = json!({"id":id(&doc)?, "created_at_ms":modified,
            "charts":slots.iter().map(new_chart).collect::<Result<Vec<_>>>()?});
        patch(
            &mut fresh,
            &Json::Null,
            &doc,
            &["name", "timeframe", "sync", "columns"],
        )?;
        fresh
    };
    if project(name, &result)? != doc {
        return Err(Fault::Invalid);
    }
    // The live store must be able to open what we are about to acknowledge.
    serde_json::from_value::<SavedView>(result.clone()).map_err(|_| Fault::Invalid)?;
    Ok(Some(result))
}
