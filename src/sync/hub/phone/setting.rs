//! Preferences shared over a phone link. A portable desktop setting can
//! contain additional data, e.g. an upload service. Only the typed subset
//! below is visible, even in a conflict. A phone never sends a raw setting.
use super::{Fault, Json, Result, symbol_ok};
use crate::model::{
    CursorMode, DrawingStyle, Tool,
    app_theme::{AppTheme, AppThemeSlots},
    bottom_bar,
    chart::{
        alert_look::AlertLook,
        snapshot::{SnapshotScale, studio::StudioPrefs},
    },
    editor_theme::EditorPrefs,
    indicators::catalog::EntryKey,
    watchlist::{WatchlistFlag, WatchlistSymbolDisplay},
};
use crate::store::drawing_template::DrawingPrefs;
use crate::sync::record::FAVORITES_ID;
use local_charts_market_core::{InstrumentId, Timeframe};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use std::collections::{HashMap, HashSet};

pub(in crate::sync::hub) const KEYS: &[&str] = &[
    "watchlist.flags",
    "watchlist.symbolDisplay",
    "appTheme",
    "app.themeSlots",
    "drawing.defaults",
    "drawing.prefs",
    "drawing.favorites",
    "indicatorPicker.favorites",
    "timeframePicker.pinned",
    "timeframePicker.favorites",
    "timeframePicker.hidden",
    "editor.prefs",
    "workspace.bottomBar.v1",
    "chart.defaultTemplate",
    "chart.alertLook",
    "snapshot.prefs",
];

fn read<T: DeserializeOwned>(raw: Json) -> Result<T> {
    serde_json::from_value(raw).map_err(|_| Fault::Invalid)
}

fn write(value: impl Serialize) -> Result<Json> {
    serde_json::to_value(value).map_err(|_| Fault::Invalid)
}

fn typed<T: DeserializeOwned + Serialize>(raw: Json) -> Result<Json> {
    write(read::<T>(raw)?)
}

fn known_favorites() -> &'static HashSet<String> {
    static TOOLS: std::sync::OnceLock<HashSet<String>> = std::sync::OnceLock::new();
    TOOLS.get_or_init(|| {
        Tool::GROUPED
            .iter()
            .map(|tool| format!("{tool:?}"))
            .chain(
                CursorMode::ALL
                    .iter()
                    .map(|cursor| format!("cursor:{cursor:?}")),
            )
            .collect()
    })
}

fn names(raw: Json, keep: impl Fn(&str) -> bool) -> Result<Json> {
    let mut items: Vec<String> = read(raw)?;
    items.retain(|name| keep(name));
    write(items)
}

fn value(key: &str, raw: Json) -> Result<Json> {
    match key {
        "watchlist.flags" => {
            let mut rows: HashMap<String, WatchlistFlag> = read(raw)?;
            rows.retain(|name, _| {
                name.split_once(':')
                    .is_some_and(|(_, symbol)| symbol_ok(symbol))
                    && InstrumentId::rekey(name).is_some()
            });
            write(rows)
        }
        "watchlist.symbolDisplay" => {
            let mut rows: HashMap<String, WatchlistSymbolDisplay> = read(raw)?;
            rows.retain(|id, _| {
                id == FAVORITES_ID || id.parse::<u64>().is_ok_and(|n| n.to_string() == *id)
            });
            write(rows)
        }
        "appTheme" => typed::<AppTheme>(raw),
        "app.themeSlots" => {
            let mut slots: AppThemeSlots = read(raw)?;
            slots.extra.clear();
            write(slots)
        }
        "drawing.defaults" => typed::<HashMap<Tool, DrawingStyle>>(raw),
        "drawing.prefs" => typed::<DrawingPrefs>(raw),
        "drawing.favorites" => names(raw, |name| known_favorites().contains(name)),
        "indicatorPicker.favorites" => names(raw, |id| {
            matches!(
                EntryKey::parse(id),
                Some(EntryKey::Native(_) | EntryKey::Bundled(_))
            )
        }),
        "timeframePicker.pinned" | "timeframePicker.favorites" | "timeframePicker.hidden" => {
            names(raw, |name| Timeframe::parse(name).is_ok())
        }
        "editor.prefs" => {
            let mut prefs: EditorPrefs = read(raw)?;
            if prefs.version != 1 {
                return Err(Fault::Newer);
            }
            prefs.extra.clear();
            write(prefs.sanitized())
        }
        "workspace.bottomBar.v1" => {
            let library = read::<bottom_bar::Library>(raw)?;
            let settings = bottom_bar::Settings {
                library,
                ..Default::default()
            };
            if !settings.valid() {
                return Err(Fault::Invalid);
            }
            let lib = &settings.library;
            if std::iter::once(&lib.shared)
                .chain(lib.layouts.values())
                .chain(lib.sets.values())
                .flat_map(|bar| &bar.blocks)
                .flat_map(|block| &block.picks)
                .any(|market| !symbol_ok(&market.symbol))
            {
                return Err(Fault::Forbidden);
            }
            write(lib)
        }
        "chart.defaultTemplate" => typed::<u64>(raw),
        "chart.alertLook" => typed::<AlertLook>(raw),
        "snapshot.prefs" => {
            let mut safe = json!({});
            let mut obj = match raw {
                Json::Object(obj) => obj,
                _ => return Err(Fault::Invalid),
            };
            if let Some(scale) = obj.remove("scale") {
                safe["scale"] = typed::<SnapshotScale>(scale)?;
            }
            if let Some(studio) = obj.remove("studio") {
                safe["studio"] = typed::<StudioPrefs>(studio)?;
            }
            Ok(safe)
        }
        _ => Err(Fault::Forbidden),
    }
}

pub(super) fn project(key: &str, raw: Json) -> Result<Json> {
    Ok(json!({"value":value(key, raw)?}))
}

/// Change only fields the phone saw. In particular it cannot reset a saved
/// upload destination, change consent or drop a newer nested option.
pub(super) fn edit(key: &str, mut old: Option<Json>, record: Option<Json>) -> Result<Option<Json>> {
    let before = old
        .as_ref()
        .map(|raw| value(key, raw.clone()))
        .transpose()?;
    let Some(mut doc) = record else {
        if old.is_none() || before != old {
            return Err(Fault::Forbidden);
        }
        return Ok(None);
    };
    if doc
        .as_object()
        .is_none_or(|o| o.len() != 1 || !o.contains_key("value"))
    {
        return Err(Fault::Invalid);
    }
    let next = doc["value"].take();
    if value(key, next.clone())? != next {
        return Err(Fault::Invalid);
    }
    if let (Some(Json::Object(base)), Some(Json::Object(visible)), Json::Object(changed)) =
        (&mut old, &before, &next)
    {
        for (field, current) in visible {
            if base.get(field).is_some_and(|v| v != current) && changed.get(field) != Some(current)
            {
                return Err(Fault::Newer);
            }
            if !changed.contains_key(field) {
                base.remove(field);
            }
        }
        for (field, item) in changed {
            if visible.get(field) == Some(item) {
                continue;
            }
            if base.contains_key(field) && !visible.contains_key(field) {
                return Err(Fault::Newer);
            }
            base.insert(field.clone(), item.clone());
        }
        // A skipped field must read back exactly as acknowledged.
        if value(key, old.clone().ok_or(Fault::Invalid)?)? != next {
            return Err(Fault::Newer);
        }
        return Ok(old);
    }
    if before != old {
        return Err(Fault::Newer);
    }
    Ok(Some(next))
}

#[test]
fn phones_cannot_discard_unknown_settings_or_copy_private_script_ids() {
    let key = "indicatorPicker.favorites";
    let old = json!(["bundled:rsi", "script:private"]);
    let safe = project(key, old.clone()).unwrap();
    assert_eq!(safe, json!({"value":["bundled:rsi"]}));
    assert_eq!(edit(key, Some(old.clone()), Some(safe)), Err(Fault::Newer));
    assert_eq!(
        edit(key, None, Some(json!({"value":old}))),
        Err(Fault::Invalid)
    );
    let key = "app.themeSlots";
    let old = json!({"future":"private"});
    let safe = project(key, old.clone()).unwrap();
    assert!(!safe.to_string().contains("private"));
    assert_eq!(edit(key, Some(old.clone()), Some(safe)), Ok(Some(old)));
    assert_eq!(
        edit("appTheme", None, Some(json!({"value":"unknown"}))),
        Err(Fault::Invalid)
    );
    assert_eq!(
        edit("chart.defaultTemplate", None, Some(json!({"value":"-1"}))),
        Err(Fault::Invalid)
    );
}
