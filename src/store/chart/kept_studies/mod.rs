//! Older builds rewrite every layout on saving one, including fields nested
//! in study settings. Keep just the rules beside the rows in the same transaction.
//! This key must be separate from keptTimeframes, which those builds rewrite.
use crate::model::study_templates::Book;
use crate::store::{Store, Writer};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) const KEY: &str = "chart.keptIndicatorRules.v1";
type Tables = BTreeMap<String, Records>;
type Records = BTreeMap<String, Record>;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Record {
    created: Option<i64>,
    layout: Option<u64>,
    charts: BTreeMap<u64, ChartRules>,
    baseline: BTreeMap<u64, ChartRules>,
    // Opening a different market in the last layout creates a separate autosave
    // base. Its filters need not match the live chart or the dirty-check base.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    opened: BTreeMap<u64, ChartRules>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct ChartRules {
    native: Option<Value>,
    scripts: BTreeMap<u64, ScriptRule>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct ScriptRule {
    script: Option<String>,
    rule: Value,
}

fn identity(script: &Value) -> Option<String> {
    if let Some(id) = script.get("script_id").and_then(Value::as_str) {
        return Some(format!("id:{id}"));
    }
    let source = script.get("source")?.as_str()?;
    Some(crate::store::scripts::hash_source(source))
}

/// The same layout can be open in another tab after a trip through an
/// older build. Prefer the tab's own choices, even an explicit empty set.
#[derive(Default, PartialEq)]
pub(in crate::store) struct Lookup {
    rows: Records,
    layouts: Records,
}

impl Lookup {
    pub(in crate::store) fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.layouts.is_empty()
    }

    pub(in crate::store) fn restore(&self, id: &str, row: &mut Value) {
        if let Some(record) = self.rows.get(id).filter(|record| record.matches(row)) {
            record.restore(row);
        } else if let Some(layout) = row["active_view"].as_u64()
            && let Some(saved) = self.layouts.get(&layout.to_string())
        {
            restore_charts(row.get_mut("charts"), &saved.charts, CHART);
            restore_charts(row.pointer_mut(BASE), &saved.charts, BASELINE);
            restore_charts(row.pointer_mut(OPENED), &saved.charts, BASELINE);
        }
    }
}

const BASE: &str = "/unsaved/layout/configs";
const OPENED: &str = "/unsaved/opened/configs";

// The same studies have three envelopes in existing documents.
struct Fields {
    native: &'static str,
    scripts: &'static str,
}
const CHART: Fields = Fields {
    native: "/indicators",
    scripts: "/pine_instances",
};
const BASELINE: Fields = Fields {
    native: "/studies/indicators",
    scripts: "/studies/scripts",
};
const TEMPLATE: Fields = Fields {
    native: "/studies/native",
    scripts: "/studies/scripts",
};

fn capture(list: Option<&Value>, fields: Fields) -> BTreeMap<u64, ChartRules> {
    let mut result = BTreeMap::new();
    for chart in list.and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = chart.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let native = chart
            .pointer(fields.native)
            .and_then(|config| config.get("study_rules"))
            .cloned();
        let scripts: BTreeMap<_, _> = chart
            .pointer(fields.scripts)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|script| {
                let rule = script.get("study_rule")?.clone();
                Some((
                    script.get("id")?.as_u64()?,
                    ScriptRule {
                        script: identity(script),
                        rule,
                    },
                ))
            })
            .collect();
        if native.is_some() || !scripts.is_empty() {
            result.insert(id, ChartRules { native, scripts });
        }
    }
    result
}

impl Record {
    fn of(row: &Value) -> Option<Self> {
        let charts = capture(row.get("charts"), CHART);
        let baseline = capture(row.pointer(BASE), BASELINE);
        let opened = capture(row.pointer(OPENED), BASELINE);
        // A named tab records its own unrestricted choice even before the layout
        // gains any rules. Saving an unchanged session never revisits this tab.
        let layout = row["active_view"].as_u64();
        let has_rules = !charts.is_empty() || !baseline.is_empty() || !opened.is_empty();
        (layout.is_some() || has_rules).then(|| Self {
            created: row["created_at_ms"].as_i64(),
            layout,
            charts,
            baseline,
            opened,
        })
    }

    fn matches(&self, row: &Value) -> bool {
        self.created == row["created_at_ms"].as_i64() && self.layout == row["active_view"].as_u64()
    }

    fn restore(&self, row: &mut Value) {
        restore_charts(row.get_mut("charts"), &self.charts, CHART);
        restore_charts(row.pointer_mut(BASE), &self.baseline, BASELINE);
        restore_charts(row.pointer_mut(OPENED), &self.opened, BASELINE);
    }
}

fn restore_charts(list: Option<&mut Value>, records: &BTreeMap<u64, ChartRules>, fields: Fields) {
    for chart in list.and_then(Value::as_array_mut).into_iter().flatten() {
        let Some(kept) = chart["id"].as_u64().and_then(|id| records.get(&id)) else {
            continue;
        };
        if let Some(native) = &kept.native
            && let Some(config) = chart
                .pointer_mut(fields.native)
                .and_then(Value::as_object_mut)
            && !config.contains_key("study_rules")
        {
            // A study taken off in the old version must stay removed.
            let mut rules = native.clone();
            if let Some(rules) = rules.as_object_mut() {
                rules.retain(|kind, _| {
                    let flag = match kind.as_str() {
                        "vrvp" => "visible_volume_profile".to_owned(),
                        _ => format!("show_{kind}"),
                    };
                    // A false volume-profile flag is omitted when saving.
                    config
                        .get(&flag)
                        .and_then(Value::as_bool)
                        .unwrap_or(kind != "vrvp")
                });
                if !rules.is_empty() {
                    config.insert("study_rules".into(), Value::Object(std::mem::take(rules)));
                }
            } else {
                config.insert("study_rules".into(), rules);
            }
        }
        for script in chart
            .pointer_mut(fields.scripts)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if script.get("study_rule").is_none()
                && let Some(rule) = script["id"].as_u64().and_then(|id| kept.scripts.get(&id))
                && rule.script.is_some()
                && rule.script == identity(script)
            {
                script["study_rule"] = rule.rule.clone();
            }
        }
    }
}

pub(in crate::store) fn read(store: &Store, table: &str) -> rusqlite::Result<Lookup> {
    let mut tables = store.setting_strict::<Tables>(KEY)?.unwrap_or_default();
    Ok(Lookup {
        rows: tables.remove(table).unwrap_or_default(),
        layouts: tables.remove("saved_view").unwrap_or_default(),
    })
}

/// A whole rewrite supplies all rows. A single-document edit supplies only
/// the written rows and a list of retired ids. Keep every other record.
pub(in crate::store) fn save<'a>(
    store: &Store,
    table: &str,
    rows: impl Iterator<Item = &'a (String, i64, String)>,
    removed: Option<&[String]>,
    writer: Writer,
) -> rusqlite::Result<()> {
    let mut tables = store.setting_strict::<Tables>(KEY)?.unwrap_or_default();
    let old = tables.remove(table);
    let mut records = Records::new();
    if let Some(removed) = removed {
        records = old.clone().unwrap_or_default();
        records.retain(|id, _| !removed.contains(id));
    }
    for (id, _, payload) in rows {
        records.remove(id);
        let from_elsewhere = old
            .as_ref()
            .and_then(|old| old.get(id))
            .filter(|_| writer == Writer::Elsewhere);
        if from_elsewhere.is_none() && table != "tab" && !payload.contains("\"study_rule") {
            continue;
        }
        let mut row = serde_json::from_str(payload).map_err(crate::store::undecodable)?;
        if let Some(record) = from_elsewhere.filter(|old| old.matches(&row)) {
            record.restore(&mut row);
        }
        if let Some(record) = Record::of(&row) {
            records.insert(id.clone(), record);
        }
    }
    if old.as_ref().is_some_and(|old| *old == records) || old.is_none() && records.is_empty() {
        return Ok(());
    }
    if !records.is_empty() {
        tables.insert(table.to_owned(), records);
    }
    store.set_setting(KEY, &tables)
}

const TEMPLATES: &str = "stock.studyTemplates.v1";
const TEMPLATE_RULES: &str = "stock.keptIndicatorRules.v1";

impl Store {
    /// An older template editor also rewrites the whole book. Its entries
    /// have stable ids and each owns a separate set of script instance ids.
    pub(crate) fn study_templates(&self) -> rusqlite::Result<Option<Book>> {
        let Some(kept) = self.setting_strict::<BTreeMap<u64, ChartRules>>(TEMPLATE_RULES)? else {
            return self.setting_strict(TEMPLATES);
        };
        let Some(mut row) = self.setting_strict::<Value>(TEMPLATES)? else {
            return Ok(None);
        };
        restore_charts(row.get_mut("entries"), &kept, TEMPLATE);
        serde_json::from_value(row)
            .map(Some)
            .map_err(crate::store::undecodable)
    }

    pub(crate) fn set_study_templates(&self, book: &Book) -> rusqlite::Result<()> {
        let entries = serde_json::to_value(&book.entries).map_err(crate::store::undecodable)?;
        let kept = capture(Some(&entries), TEMPLATE);
        self.in_transaction(|| {
            let previous = self.setting_strict::<BTreeMap<u64, ChartRules>>(TEMPLATE_RULES)?;
            self.set_setting(TEMPLATES, book)?;
            if previous.as_ref() != Some(&kept) && (previous.is_some() || !kept.is_empty()) {
                self.set_setting(TEMPLATE_RULES, &kept)?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests;
