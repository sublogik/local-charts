use super::*;
use crate::model::indicators::intervals::{Intervals, Rule};
use crate::model::pine::instance::PineInstance;
use crate::model::{BuiltIn, SavedView};
use crate::store::chart::kept_timeframes::tests::{rewrite_as_an_older_build, view};
use local_charts_market_core::Timeframe;
use serde_json::json;
use std::num::NonZeroU64;

fn layout() -> SavedView {
    let mut view = view(1, true);
    for chart in &mut view.charts {
        let rule = Rule {
            intervals: Intervals::Only([Timeframe::MINUTE_15, Timeframe::DAY_1].into()),
            link: NonZeroU64::new(25),
        };
        BuiltIn::Ema.set_applied(&mut chart.indicators, true);
        BuiltIn::Ema.set_rule(&mut chart.indicators, rule.clone());
        let mut copy = PineInstance::new(1, Some("s".into()), "S", "plot(1)");
        copy.set_rule(Rule {
            link: NonZeroU64::new(26),
            ..rule
        });
        chart.pine_instances.push(copy);
    }
    view
}

fn strip(row: &mut Value) {
    for chart in row["charts"].as_array_mut().unwrap() {
        chart["indicators"]
            .as_object_mut()
            .unwrap()
            .remove("study_rules");
        for script in chart["pine_instances"].as_array_mut().unwrap() {
            script.as_object_mut().unwrap().remove("study_rule");
        }
    }
}

#[test]
fn old_layouts_save_as_before_and_both_kinds_survive_an_older_build_and_sync() {
    let store = Store::open_in_memory().unwrap();
    // Written by the store at 58cc32732. This is independent of today's
    // serializer, including the order and omission of default fields.
    let bytes = include_str!("prior-layout.json").trim_end();
    let untouched: SavedView = serde_json::from_str(bytes).unwrap();
    assert_eq!(serde_json::to_string(&untouched).unwrap(), bytes);
    store
        .replace_saved_views(&[layout(), untouched.clone()])
        .unwrap();
    let saved: String = store
        .connection
        .query_row(
            "SELECT payload FROM saved_view WHERE id = '70'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(saved, bytes);
    rewrite_as_an_older_build(&store, strip);
    let rows = store.raw_rows("saved_view").unwrap();
    assert!(!rows[0].to_string().contains("study_rule"));
    store.write_raw_rows("saved_view", &rows).unwrap();
    assert_eq!(store.saved_view(1), Some(layout()));
    let views = store.documents_strict::<SavedView>("saved_view").unwrap();
    assert_eq!(views, [layout(), untouched]);
    store.replace_saved_views(&views).unwrap();
    assert_eq!(store.saved_views(), views);

    let mut reset = layout();
    for chart in &mut reset.charts {
        chart.pine_instances[0].set_rule(Rule::default());
        BuiltIn::Ema.set_rule(&mut chart.indicators, Rule::default());
    }
    store
        .write_raw_rows("saved_view", &[serde_json::to_value(&reset).unwrap()])
        .unwrap();
    rewrite_as_an_older_build(&store, strip);
    assert_eq!(store.saved_view(1), Some(reset));
}

#[test]
fn do_not_restore_to_a_reused_id_or_removed_study() {
    let store = Store::open_in_memory().unwrap();
    store.replace_saved_views(&[layout()]).unwrap();
    rewrite_as_an_older_build(&store, |row| {
        strip(row);
        row["charts"][0]["pine_instances"][0]["script_id"] = json!("other");
        row["charts"][0]["indicators"]["show_ema"] = json!(false);
    });
    let result = store.saved_view(1).unwrap();
    assert!(result.charts[0].pine_instances[0].rule().is_none());
    assert!(result.charts[0].indicators.study_rules.is_none());
    assert_eq!(result.charts[1], layout().charts[1]);
    rewrite_as_an_older_build(&store, |row| row["created_at_ms"] = json!(987));
    let result = store.saved_view(1).unwrap();
    assert!(result.charts[1].pine_instances[0].rule().is_none());
    assert!(result.charts[1].indicators.study_rules.is_none());
}

#[test]
fn session_and_unsaved_baseline_keep_their_own_choices() {
    let store = Store::open_in_memory().unwrap();
    let view = layout();
    let mut base = view.charts[0].clone();
    base.pine_instances[0].set_rule(Rule {
        intervals: Intervals::Only([Timeframe::WEEK_1].into()),
        link: None,
    });
    let mut tab: crate::workspace::PersistedWorkspace = serde_json::from_value(json!({
        "id":1, "active_view":42, "charts":view.charts, "columns":[], "watchlist_visible":false,
        "timeframe":Timeframe::HOUR_1, "unsaved":{"layout":{"columns":[], "timeframe":Timeframe::HOUR_1,
        "configs":[{"id":base.id, "symbol":base.symbol, "source":base.source,
            "studies":{"indicators":base.indicators,"scripts":base.pine_instances}}]}}})).unwrap();
    // The market as originally opened is the base Autosave uses on the next edit.
    // It can differ both from the current chart and from the dirty-check baseline.
    let unsaved = tab.unsaved.as_mut().unwrap();
    let mut opened = unsaved.layout.clone().unwrap();
    let studies = opened.configs[0].studies.as_mut().unwrap();
    let hourly = Rule {
        intervals: Intervals::Only([Timeframe::HOUR_1].into()),
        link: None,
    };
    BuiltIn::Ema.set_rule(&mut studies.indicators, hourly.clone());
    studies.scripts[0].set_rule(hourly);
    unsaved.opened = Some(opened);
    store
        .replace_documents("tab", std::slice::from_ref(&tab))
        .unwrap();
    let row = serde_json::to_value(tab).unwrap();
    let overwrite = |old: &Value| {
        store
            .connection
            .execute(
                "UPDATE tab SET payload = ?1 WHERE id = '1'",
                [old.to_string()],
            )
            .unwrap();
    };
    let mut old = row.clone();
    strip(&mut old);
    for path in [BASE, "/unsaved/opened/configs"] {
        let studies = &mut old.pointer_mut(path).unwrap()[0]["studies"];
        studies["indicators"]
            .as_object_mut()
            .unwrap()
            .remove("study_rules");
        studies["scripts"][0]
            .as_object_mut()
            .unwrap()
            .remove("study_rule");
    }
    overwrite(&old);
    assert_eq!(store.documents::<Value>("tab"), [row]);
    old["active_view"] = json!(43);
    overwrite(&old);
    assert_eq!(store.documents::<Value>("tab"), [old]);
}

#[test]
fn removed_profiles_stay_removed_when_the_old_build_omits_the_false_flag() {
    let store = Store::open_in_memory().unwrap();
    let mut view = layout();
    let config = &mut view.charts[0].indicators;
    BuiltIn::Vrvp.set_applied(config, true);
    let rule = BuiltIn::Ema.rule(config);
    BuiltIn::Vrvp.set_rule(config, rule);
    store.replace_saved_views(&[view]).unwrap();
    rewrite_as_an_older_build(&store, |row| {
        strip(row);
        row["charts"][0]["indicators"]
            .as_object_mut()
            .unwrap()
            .remove("visible_volume_profile");
    });
    assert_eq!(store.saved_view(1).unwrap(), layout());
}

#[test]
fn damaged_recovery_data_does_not_hide_rows_or_destroy_other_recovery_data() {
    let store = Store::open_in_memory().unwrap();
    let view = view(1, true);
    store
        .replace_saved_views(std::slice::from_ref(&view))
        .unwrap();
    rewrite_as_an_older_build(&store, |_| {});
    store.set_setting(KEY, &"damaged").unwrap();
    assert_eq!(store.saved_views(), std::slice::from_ref(&view));
    assert_eq!(store.saved_view(1), Some(view));
    assert!(store.documents_strict::<SavedView>("saved_view").is_err());
    assert!(store.replace_saved_views(&[]).is_err());
    assert!(store.has_saved_view(1).unwrap());
    assert_eq!(store.setting::<String>(KEY).unwrap(), "damaged");
}

#[test]
fn opening_a_saved_layout_in_another_tab_in_the_old_build_restores_the_right_rules() {
    let store = Store::open_in_memory().unwrap();
    let view = layout();
    store
        .replace_saved_views(std::slice::from_ref(&view))
        .unwrap();
    let mut row = json!({"id":7,"active_view":view.id,"charts":view.charts,
        "timeframe":Timeframe::HOUR_1,"columns":[],"watchlist_visible":false});
    let expected = row.clone();
    strip(&mut row);
    store
        .connection
        .execute(
            "INSERT INTO tab(id, position, payload) VALUES ('7',0,?1)",
            [row.to_string()],
        )
        .unwrap();
    assert_eq!(store.documents::<Value>("tab"), [expected]);
    // A session saved deliberately without filters in the new build wins.
    let tab: crate::workspace::PersistedWorkspace = serde_json::from_value(row).unwrap();
    store
        .replace_documents("tab", std::slice::from_ref(&tab))
        .unwrap();
    assert_eq!(
        store.documents::<Value>("tab"),
        [serde_json::to_value(tab).unwrap()]
    );
}

#[test]
fn changing_another_layout_preserves_the_original_bytes_of_unordered_script_maps() {
    use crate::model::pine::instance::StoredInput;
    let store = Store::open_in_memory().unwrap();
    let mut old = view(7, false);
    let mut script = PineInstance::new(11, Some("saved".into()), "Saved", "plot(1)");
    for i in 0..16 {
        script
            .inputs
            .insert(format!("input_{i}"), StoredInput::Int(i));
        script
            .style_overrides
            .insert(format!("plot.{i}.color"), "#666666".to_owned());
    }
    old.charts[0].pine_instances.push(script);
    store.replace_saved_views(&[old.clone()]).unwrap();
    // Emulate a previous writer with a different object order and indentation.
    let raw = serde_json::to_string_pretty(&serde_json::to_value(&old).unwrap()).unwrap();
    store
        .connection
        .execute("UPDATE saved_view SET payload=?1 WHERE id='7'", [&raw])
        .unwrap();
    let mut older = store.saved_view(7).unwrap();
    assert_eq!(older, old);
    let read = || {
        store
            .connection
            .query_row("SELECT payload FROM saved_view WHERE id='7'", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
    };
    // The raw write invalidated the table cache. Editing a different layout
    // must leave this one alone even on the first write after a cold read.
    store.edit_saved_view(1, |_| Some(layout())).unwrap();
    let cold = read() == raw;
    // After that write the store can take the one-row path. A no-op edit
    // still has to keep the original bytes and therefore the same sync hash.
    store.edit_saved_view(7, |view| view).unwrap();
    let warm = read() == raw;
    assert!(
        cold && warm,
        "unchanged bytes after cold edit {cold}, warm edit {warm}"
    );

    store
        .replace_saved_views(&[layout(), older.clone()])
        .unwrap();
    assert_eq!(read(), raw);
    // Repeat with a recovery record present, then ensure an actual change is written.
    store.replace_saved_views(&[older.clone()]).unwrap();
    assert_eq!(read(), raw);
    older.charts[0].pine_instances[0]
        .inputs
        .insert("input_2".into(), StoredInput::Int(47));
    store.replace_saved_views(&[older.clone()]).unwrap();
    assert_ne!(read(), raw);
    assert_eq!(store.saved_view(7), Some(older));
}

#[test]
fn changing_an_older_template_restores_the_same_studies_but_skips_replacements() {
    use crate::model::study_templates::Studies;
    let store = Store::open_in_memory().unwrap();
    let chart = &layout().charts[0];
    let studies = Studies::from_chart(chart.indicators.clone(), &chart.pine_instances);
    let mut book = Book::default();
    book.save(None, "Saved", studies.clone()).unwrap();
    book.save(None, "Other", studies).unwrap();
    store.set_study_templates(&book).unwrap();
    // The other template's name is changed. The first script is replaced.
    let mut old = serde_json::to_value(&book).unwrap();
    for entry in old["entries"].as_array_mut().unwrap() {
        let study = &mut entry["studies"];
        study["native"]
            .as_object_mut()
            .unwrap()
            .remove("study_rules");
        study["scripts"][0]
            .as_object_mut()
            .unwrap()
            .remove("study_rule");
    }
    old["entries"][0]["studies"]["scripts"][0]["script_id"] = json!("different");
    old["entries"][1]["name"] = json!("Changed");
    store.set_setting(TEMPLATES, &old).unwrap();
    let mut result = store.study_templates().unwrap().unwrap();
    assert_eq!(result.entries[1].name, "Changed");
    assert_eq!(result.entries[1].studies, book.entries[1].studies);
    let first = &result.entries[0].studies;
    assert_eq!(first.native, book.entries[0].studies.native);
    assert!(first.scripts[0].rule().is_none());
    result.entries.clear();
    store.set_study_templates(&result).unwrap();
    store.set_setting(TEMPLATES, &old).unwrap();
    let without = store.study_templates().unwrap().unwrap();
    assert!(
        without.entries.iter().all(
            |e| e.studies.native.study_rules.is_none() && e.studies.scripts[0].rule().is_none()
        )
    );
}
