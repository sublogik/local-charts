use super::*;
use crate::model::drawings::synced::FIRST_ID;
use crate::model::panel::slot::{Arrangement, Content, Slot};
use crate::model::panel::{Panel, PanelKind};
use crate::model::{Anchor, Drawing, Tool};
use local_charts_market_core::Timeframe;
use serde_json::json;

fn layout(id: u64) -> SavedView {
    SavedView {
        id,
        name: format!("Layout {id}"),
        timeframe: Timeframe::HOUR_1,
        created_at_ms: 1,
        charts: Vec::new(),
        columns: None,
        candle_count: 0,
        last_opened_at_ms: None,
        autosave: None,
        sync: Default::default(),
        panels: None,
    }
}

fn with_panel(id: u64) -> SavedView {
    SavedView {
        panels: Some(Arrangement {
            slots: vec![Slot::new(
                4,
                Content::Panel(Panel::new(5, PanelKind::Watchlist)),
            )],
            ..Default::default()
        }),
        ..layout(id)
    }
}

fn drawing(offset: u64, scope: Scope) -> SyncedDrawing {
    let id = FIRST_ID + offset;
    let anchors = [(0, 1.0), (10, 2.0)].map(|(time_ms, price)| Anchor { time_ms, price });
    let style = Tool::Rectangle.default_style();
    SyncedDrawing {
        id,
        scope,
        market: "BINANCE:BTCUSDT".into(),
        z: 0,
        drawing: Drawing::build(Tool::Rectangle, id, &anchors, style).unwrap(),
    }
}

fn rows(store: &Store, table: &str) -> Vec<(String, String)> {
    let mut statement = store
        .connection
        .prepare(&format!("SELECT id, payload FROM {table} ORDER BY id"))
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn a_layout_with_panels_is_written_where_older_versions_do_not_look() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    let before = rows(&store, "saved_view");
    store.put_layout(with_panel(2)).unwrap();
    assert_eq!(rows(&store, "saved_view"), before);
    assert_eq!(store.saved_view(2), Some(with_panel(2)));
    let index = store.layout_index();
    assert_eq!(index.layouts.len(), 2);
    assert!(store.has_saved_view(2).unwrap());

    store
        .edit_layout(2, |view| view.name = "Desk".into())
        .unwrap();
    assert_eq!(store.saved_view(2).unwrap().name, "Desk");
    store.delete_layout(2).unwrap();
    assert!(!store.has_saved_view(2).unwrap());
    assert_eq!(rows(&store, "saved_view"), before);
}

#[test]
fn panels_are_never_dropped_into_the_chart_layouts_table() {
    let store = Store::open_in_memory().unwrap();
    assert!(store.replace_saved_views(&[with_panel(2)]).is_err());
    assert!(store.edit_saved_view(2, |_| Some(with_panel(2))).is_err());
    assert!(!store.has_saved_view(2).unwrap());
}

#[test]
fn a_mismatched_panel_payload_id_cannot_redirect_an_edit_to_another_layout() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(1)).unwrap();
    store.put_layout(with_panel(2)).unwrap();
    store
        .connection
        .execute(
            "UPDATE panel_layout SET payload = json_set(payload, '$.id', 2) WHERE id = '1'",
            [],
        )
        .unwrap();
    let before = rows(&store, LAYOUTS);
    let edited = store.edit_layout(1, |view| view.name = "Renamed".into());
    assert_eq!(rows(&store, LAYOUTS), before);
    assert!(edited.is_err());
}

#[test]
fn an_unrelated_storage_key_hides_neither_a_layout_nor_a_template_and_cannot_be_reused() {
    let store = Store::open_in_memory().unwrap();
    for id in [1, 2] {
        store.put_layout(with_panel(id)).unwrap();
        store.put_layout_template(&with_panel(id)).unwrap();
    }
    // Both the embedded and outer id agree. Only the table key is damaged.
    for table in [LAYOUTS, TEMPLATES] {
        store
            .connection
            .execute(&format!("UPDATE {table} SET id = '3' WHERE id = '1'"), [])
            .unwrap();
    }
    assert!(store.saved_view(3).is_none());
    assert!(store.layout_template(3).is_none());
    assert_eq!(store.layouts(), [with_panel(2)]);
    assert_eq!(store.layout_templates(), [with_panel(2)]);
    let index = store.layout_index();
    assert_eq!(index.layouts, [with_panel(2).preview()]);
    assert_eq!(index.templates, index.layouts);

    let before = (rows(&store, LAYOUTS), rows(&store, TEMPLATES));
    assert!(store.put_layout(with_panel(3)).is_err());
    assert!(store.put_layout_template(&with_panel(3)).is_err());
    assert_eq!((rows(&store, LAYOUTS), rows(&store, TEMPLATES)), before);
}

#[test]
fn a_misfiled_drawing_cannot_send_an_edit_to_another_drawing() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(2)).unwrap();
    let target = drawing(2, Scope::Layout(2));
    store
        .put_shared_drawings(&[drawing(1, Scope::Layout(2))])
        .unwrap();
    store
        .connection
        .execute("UPDATE panel_drawing SET id = ?1", [target.id.to_string()])
        .unwrap();
    let before = rows(&store, DRAWINGS);
    assert!(store.shared_drawings().unwrap().is_empty());
    assert!(store.put_shared_drawings(&[target]).is_err());
    assert_eq!(rows(&store, DRAWINGS), before);
}

#[test]
fn a_newer_versions_row_is_neither_listed_nor_written_over_nor_removed() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(2)).unwrap();
    store
        .connection
        .execute(
            "UPDATE panel_layout SET payload = json_set(payload, '$.version', 2)",
            [],
        )
        .unwrap();
    let before = rows(&store, LAYOUTS);
    assert!(store.layouts().is_empty());
    assert!(store.put_layout(with_panel(2)).is_err());
    assert!(store.edit_layout(2, |view| view.name.clear()).is_err());
    assert!(store.delete_layout(2).is_err());
    assert_eq!(rows(&store, LAYOUTS), before);
}

#[test]
fn fields_a_newer_build_added_survive_a_save_here() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(2)).unwrap();
    store
        .connection
        .execute(
            "UPDATE panel_layout SET payload = json_set(payload, '$.layout.mood', 'calm',
             '$.panels.slots[0].tabs[0].panel.settings.zebra', 1)",
            [],
        )
        .unwrap();
    store
        .edit_layout(2, |view| view.name = "Desk".into())
        .unwrap();
    let row: Value = serde_json::from_str(&rows(&store, LAYOUTS)[0].1).unwrap();
    assert_eq!(row["layout"]["mood"], "calm");
    assert_eq!(row["layout"]["name"], "Desk");
    assert_eq!(
        row.pointer("/panels/slots/0/tabs/0/panel/settings/zebra"),
        Some(&json!(1))
    );
}

#[test]
fn conversion_rolls_back_when_the_drawing_key_is_taken_at_insert() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    store
        .put_shared_drawings(&[drawing(1, Scope::Layout(1))])
        .unwrap();
    // Fault injection. The key is free at the preflight check but taken when SQLite inserts.
    store
        .connection
        .execute_batch(
            "CREATE TRIGGER take_key BEFORE INSERT ON panel_drawing
             WHEN json_extract(NEW.payload, '$.version') = 1
             BEGIN
               INSERT INTO panel_drawing (id, position, payload)
               VALUES (NEW.id, NEW.position, json_set(NEW.payload, '$.version', 2));
             END;",
        )
        .unwrap();
    let before = (rows(&store, "saved_view"), rows(&store, "synced_drawing"));
    assert!(store.convert_layout(1).is_err());
    assert_eq!(
        (rows(&store, "saved_view"), rows(&store, "synced_drawing")),
        before
    );
    assert!(rows(&store, LAYOUTS).is_empty() && rows(&store, DRAWINGS).is_empty());
}

#[test]
fn converting_a_layout_keeps_every_field_and_its_drawings_in_one_step() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    store.put_layout(layout(7)).unwrap();
    store
        .connection
        .execute(
            "UPDATE saved_view SET payload = json_set(payload, '$.mood', 'calm') WHERE id = '1'",
            [],
        )
        .unwrap();
    let (global, inside, other) = (
        drawing(1, Scope::Global),
        drawing(2, Scope::Layout(1)),
        drawing(3, Scope::Layout(7)),
    );
    store
        .put_shared_drawings(&[global.clone(), inside.clone(), other.clone()])
        .unwrap();
    let old: Value = serde_json::from_str(&rows(&store, "saved_view")[0].1).unwrap();
    let revision = store.synced_revision().unwrap();

    store.convert_layout(1).unwrap();
    let row: Value = serde_json::from_str(&rows(&store, LAYOUTS)[0].1).unwrap();
    assert_eq!(row["layout"], old);
    assert_eq!(rows(&store, "saved_view").len(), 1);
    assert_eq!(store.synced_drawings().unwrap(), [global, other]);
    assert_eq!(
        store.panel_drawings().unwrap(),
        std::slice::from_ref(&inside)
    );
    assert_eq!(store.shared_drawings().unwrap().len(), 3);
    assert!(store.synced_revision().unwrap() > revision);
    assert!(store.known_synced_ids().unwrap().contains(&inside.id));

    // Again changes nothing, and what is drawn from now on goes along.
    store.convert_layout(1).unwrap();
    store
        .put_shared_drawings(&[drawing(4, Scope::Layout(1))])
        .unwrap();
    assert_eq!(store.panel_drawings().unwrap().len(), 2);
    store.delete_layout(1).unwrap();
    assert!(store.panel_drawings().unwrap().is_empty());
    assert_eq!(store.synced_drawings().unwrap().len(), 2);
}

#[test]
fn conversion_cannot_overwrite_a_drawing_left_by_a_newer_version() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    let inside = drawing(1, Scope::Layout(1));
    store
        .put_shared_drawings(std::slice::from_ref(&inside))
        .unwrap();

    // An older version can bring back a chart layout after its panel layout was removed.
    let mut future = record::encode_drawing(&inside).unwrap();
    future["version"] = json!(record::VERSION + 1);
    future["private"] = json!("unreadable");
    store
        .connection
        .execute(
            "INSERT INTO panel_drawing (id, position, payload) VALUES (?1, 0, ?2)",
            params![inside.id.to_string(), future.to_string()],
        )
        .unwrap();
    let snapshot = || {
        (
            rows(&store, "saved_view"),
            rows(&store, "synced_drawing"),
            rows(&store, LAYOUTS),
            rows(&store, DRAWINGS),
        )
    };
    let before = snapshot();
    assert!(store.convert_layout(1).is_err());
    assert_eq!(snapshot(), before);
}

#[test]
fn stale_edits_cannot_change_or_remove_a_synced_drawing_from_a_newer_build() {
    for (path, version) in [
        ("$.version", record::VERSION + 1),
        ("$.drawing.Shape.since", u32::MAX),
    ] {
        let store = Store::open_in_memory().unwrap();
        store.put_layout(layout(1)).unwrap();
        store.put_layout(with_panel(2)).unwrap();
        let mut item = drawing(1, Scope::Layout(1));
        store
            .put_synced_drawings(std::slice::from_ref(&item))
            .unwrap();
        store
            .connection
            .execute(
                "UPDATE synced_drawing SET payload = json_set(payload, ?1, ?2)",
                params![path, version],
            )
            .unwrap();
        let before = rows(&store, "synced_drawing");

        // A whole-layout conversion carries the original JSON. An ordinary edit has
        // only a stale typed copy and cannot safely rewrite the source.
        item.scope = Scope::Layout(2);
        assert!(
            store
                .put_shared_drawings(std::slice::from_ref(&item))
                .is_err(),
            "{path}"
        );
        item.scope = Scope::Global;
        assert!(
            store
                .put_shared_drawings(std::slice::from_ref(&item))
                .is_err()
        );
        assert!(store.remove_shared_drawings(&[item.id]).is_err());
        assert_eq!(rows(&store, "synced_drawing"), before);
        assert!(rows(&store, DRAWINGS).is_empty());
    }
}

#[test]
fn a_conversion_that_fails_leaves_the_layout_as_it_was() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    store
        .put_shared_drawings(&[drawing(2, Scope::Layout(1))])
        .unwrap();
    store
        .connection
        .execute_batch(
            "CREATE TRIGGER fail BEFORE DELETE ON saved_view BEGIN SELECT RAISE(ABORT, 'no'); END;",
        )
        .unwrap();
    let before = (rows(&store, "saved_view"), rows(&store, "synced_drawing"));
    assert!(store.convert_layout(1).is_err());
    assert_eq!(
        (rows(&store, "saved_view"), rows(&store, "synced_drawing")),
        before
    );
    assert!(rows(&store, LAYOUTS).is_empty() && rows(&store, DRAWINGS).is_empty());
}

#[test]
fn changing_a_panel_drawings_reach_keeps_fields_added_by_a_newer_build() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(2)).unwrap();
    let mut item = drawing(1, Scope::Layout(2));
    store
        .put_shared_drawings(std::slice::from_ref(&item))
        .unwrap();
    store
        .connection
        .execute(
            "UPDATE panel_drawing SET payload = json_set(payload, '$.mood', 'calm')",
            [],
        )
        .unwrap();

    item.scope = Scope::Global;
    store.put_shared_drawings(&[item]).unwrap();
    let moved: Value = serde_json::from_str(&rows(&store, "synced_drawing")[0].1).unwrap();
    assert_eq!(moved["mood"], json!("calm"));
    assert!(rows(&store, DRAWINGS).is_empty());
}

#[test]
fn drawings_keep_extra_fields_as_their_scope_changes_and_they_are_edited_again() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(2)).unwrap();
    let mut item = drawing(1, Scope::Global);
    store
        .put_shared_drawings(std::slice::from_ref(&item))
        .unwrap();
    store
        .connection
        .execute(
            "UPDATE synced_drawing SET payload = json_set(payload, '$.mood', 'calm')",
            [],
        )
        .unwrap();

    for (scope, table) in [
        (Scope::Layout(2), DRAWINGS),
        (Scope::Global, "synced_drawing"),
        (Scope::Global, "synced_drawing"),
    ] {
        item.scope = scope;
        item.z += 1;
        store
            .put_shared_drawings(std::slice::from_ref(&item))
            .unwrap();
        let row: Value = serde_json::from_str(&rows(&store, table)[0].1).unwrap();
        assert_eq!(row["mood"], "calm");
        assert_eq!(row["z"], item.z);
        assert_eq!(row.get("version").is_some(), table == DRAWINGS);
    }
}

#[test]
fn removing_a_drawing_cannot_delete_two_rows_that_now_share_an_id() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(2)).unwrap();
    let panel = drawing(1, Scope::Layout(2));
    store
        .put_shared_drawings(std::slice::from_ref(&panel))
        .unwrap();
    // An older build or a pull can return a synced drawing under the same key.
    let mut other = drawing(1, Scope::Global);
    other.market = "BINANCE:ETHUSDT".into();
    store.put_synced_drawings(&[other]).unwrap();
    let snapshot = || (rows(&store, DRAWINGS), rows(&store, "synced_drawing"));
    let before = snapshot();

    let removed = store.remove_shared_drawings(&[panel.id]);

    assert_eq!(snapshot(), before);
    assert!(removed.is_err());
}

#[test]
fn a_drawing_moves_between_the_tables_with_its_reach() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(2)).unwrap();
    for (scope, counts) in [
        (Scope::Layout(2), (0, 1)),
        (Scope::Global, (1, 0)),
        (Scope::Layout(2), (0, 1)),
    ] {
        store.put_shared_drawings(&[drawing(1, scope)]).unwrap();
        assert_eq!(
            (
                store.synced_drawings().unwrap().len(),
                store.panel_drawings().unwrap().len()
            ),
            counts
        );
    }
    store.remove_shared_drawings(&[FIRST_ID + 1]).unwrap();
    assert!(store.shared_drawings().unwrap().is_empty());
}

#[test]
fn the_cached_menu_tracks_panel_edits_and_templates_but_not_unrelated_writes() {
    use std::sync::Arc;
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    let before = store.layout_index();
    store.convert_layout(1).unwrap();
    store.put_layout(with_panel(1)).unwrap();
    store
        .edit_layout(1, |view| view.autosave = Some(true))
        .unwrap();
    let panels = store.layout_index();
    assert_eq!(before.layouts, [layout(1).preview()]);
    assert_eq!(panels.layouts, [with_panel(1).preview()]);
    assert_eq!(panels.autosave, [1]);
    store.put_layout_template(&with_panel(2)).unwrap();
    let both = store.layout_index();
    assert_eq!(both.templates, [with_panel(2).preview()]);
    store.set_setting("unrelated", &true).unwrap();
    assert!(Arc::ptr_eq(&both, &store.layout_index()));
    store
        .edit_layout(1, |view| view.name = "Renamed".into())
        .unwrap();
    let mut renamed = with_panel(1);
    renamed.name = "Renamed".into();
    assert_eq!(store.layout_index().layouts, [renamed.preview()]);
    store.delete_layout_template(2).unwrap();
    assert!(store.layout_index().templates.is_empty());
    store.delete_layout(1).unwrap();
    assert!(store.layout_index().layouts.is_empty());
}

#[test]
fn templates_are_kept_apart_from_layouts() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout_template(&with_panel(3)).unwrap();
    assert!(store.layouts().is_empty());
    assert_eq!(store.layout_template(3), Some(with_panel(3)));
    assert_eq!(store.layout_index().templates, [with_panel(3).preview()]);
    store.delete_layout_template(3).unwrap();
    assert!(store.layout_templates().is_empty());
}

#[test]
fn a_layout_other_devices_hold_is_not_converted_even_while_sync_is_off() {
    use crate::sync::engine::account::{bind, disable, enable, leave_workspace};
    let store = Store::open_in_memory().unwrap();
    enable(&store, "PC", "hw", "Production").unwrap();
    bind(&store, "vault", 1).unwrap();
    let mut state = store.sync_state().unwrap().unwrap();
    state.initial_sync_done = true;
    store.save_sync_state(&state).unwrap();
    store.put_layout(layout(1)).unwrap();
    store.reconcile_stored().unwrap();
    let before = rows(&store, "saved_view");
    let refused = |store: &Store, when: &str| {
        assert!(!store.can_convert_layout(1).unwrap(), "{when}");
        assert!(store.convert_layout(1).is_err(), "{when}");
        assert_eq!(rows(store, "saved_view"), before, "{when}");
        assert!(!store.is_panel_layout(1).unwrap(), "{when}");
    };
    refused(&store, "sync on");
    disable(&store).unwrap();
    refused(&store, "switched off");
    // Back on, nothing is to be deleted elsewhere.
    assert_eq!(store.reconcile_stored().unwrap().deletes, 0);
    // One made since is nobody else's, and may.
    store.put_layout(layout(2)).unwrap();
    store.convert_layout(2).unwrap();
    leave_workspace(&store, "vault").unwrap();
    refused(&store, "unpaired");
    store.put_layout(layout(3)).unwrap();
    store.convert_layout(3).unwrap();
}

#[test]
fn a_layout_whose_drawings_other_devices_hold_is_not_converted() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    let mut state = store.ensure_sync_state("PC", "hw").unwrap();
    state.enabled = true;
    store.save_sync_state(&state).unwrap();
    store
        .put_shared_drawings(&[drawing(1, Scope::Layout(1))])
        .unwrap();
    state.enabled = false;
    store.save_sync_state(&state).unwrap();
    assert!(!store.can_convert_layout(1).unwrap());
}

#[test]
fn converting_while_offline_must_not_queue_a_chart_drawing_for_deletion() {
    use crate::sync::engine::account::{bind, disable, enable, leave_workspace};
    use crate::sync::record::policy::EntityKind;
    use crate::sync::record::project::project_row;
    let store = Store::open_in_memory().unwrap();
    let mut view = layout(10);
    view.charts.push(
        serde_json::from_value(json!({
            "id": 2, "symbol": "BTCUSDT", "source": local_charts_market_core::DataSource::Binance,
            "y_zoom": 1.0, "indicators": crate::model::IndicatorConfig::default()
        }))
        .unwrap(),
    );
    let inside = drawing(1, Scope::Layout(10));
    view.charts[0]
        .drawings
        .put(&inside.market, vec![inside.drawing.with_id(3)]);
    store.put_layout(view).unwrap();
    store.put_layout(layout(1)).unwrap();
    let before = rows(&store, "saved_view");

    // The drawing is a separate record. Its link can exist without the parent's.
    enable(&store, "PC", "hw", "Production").unwrap();
    bind(&store, "vault", 1).unwrap();
    let mut state = store.sync_state().unwrap().unwrap();
    state.initial_sync_done = true;
    store.save_sync_state(&state).unwrap();
    let kind = EntityKind::LayoutDrawing;
    let reconcile = || {
        let drawings = rows(&store, "saved_view")
            .into_iter()
            .flat_map(|(id, row)| project_row("saved_view", &id, &row))
            .filter(|entity| entity.kind == kind)
            .map(|entity| (entity.sync_id.clone(), entity))
            .collect();
        store.reconcile_kind(kind, &drawings).unwrap()
    };
    assert_eq!(reconcile().upserts, 1);
    disable(&store).unwrap();
    let converted = store.convert_layout(10);
    assert_eq!(reconcile().deletes, 0);
    assert!(converted.is_err());
    assert!(store.can_convert_layout(1).unwrap());
    leave_workspace(&store, "vault").unwrap();
    assert!(!store.can_convert_layout(10).unwrap());
    assert!(store.convert_layout(10).is_err());
    assert!(store.can_convert_layout(1).unwrap());
    assert_eq!(rows(&store, "saved_view"), before);
}

#[test]
fn conversion_stops_when_the_previous_workspace_cannot_be_read() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    let before = rows(&store, "saved_view");
    store
        .set_setting("localCharts.deviceSync.left", &json!({"items": "unknown"}))
        .unwrap();
    assert!(store.convert_layout(1).is_err());
    assert_eq!(rows(&store, "saved_view"), before);
}

#[test]
fn a_deleted_layout_does_not_come_back_as_an_old_copy_of_itself() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    store.convert_layout(1).unwrap();
    // Another device had one of the same id, and joined later.
    store.replace_saved_views(&[layout(1), layout(7)]).unwrap();
    assert_eq!(store.layouts().len(), 2);
    store.delete_layout(1).unwrap();
    let left: Vec<u64> = store.layouts().iter().map(|view| view.id).collect();
    assert_eq!(left, [7]);
}

#[test]
fn a_newer_versions_drawing_is_neither_shown_nor_written_over_nor_removed() {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(with_panel(2)).unwrap();
    let kept = drawing(1, Scope::Layout(2));
    store
        .put_shared_drawings(std::slice::from_ref(&kept))
        .unwrap();
    let set = |what: &str| {
        let sql = format!("UPDATE panel_drawing SET payload = json_set(payload, {what})");
        store.connection.execute(&sql, []).unwrap();
    };
    // A field this version does not know stays through an edit.
    set("'$.mood', 'calm'");
    let mut moved = kept.clone();
    moved.z = 9;
    store.put_shared_drawings(&[moved]).unwrap();
    let row: Value = serde_json::from_str(&rows(&store, DRAWINGS)[0].1).unwrap();
    assert_eq!((&row["mood"], &row["z"]), (&json!("calm"), &json!(9)));
    assert_eq!(row["version"], 1);

    set("'$.version', 2");
    let before = rows(&store, DRAWINGS);
    assert!(store.shared_drawings().unwrap().is_empty());
    assert!(
        store
            .put_shared_drawings(std::slice::from_ref(&kept))
            .is_err()
    );
    assert!(store.remove_shared_drawings(&[kept.id]).is_err());
    store.delete_layout(2).unwrap();
    assert_eq!(rows(&store, DRAWINGS), before);
}

#[test]
fn conversion_and_closing_leave_unknown_drawing_formats_intact() {
    check_unknown_drawing("$.version", record::VERSION + 1);
}

#[test]
fn conversion_and_closing_leave_unknown_drawing_bodies_intact() {
    check_unknown_drawing("$.drawing.Shape.since", u32::MAX);
}

fn check_unknown_drawing(path: &str, version: u32) {
    let store = Store::open_in_memory().unwrap();
    store.put_layout(layout(1)).unwrap();
    let inside = drawing(1, Scope::Layout(1));
    store
        .put_shared_drawings(std::slice::from_ref(&inside))
        .unwrap();
    store
        .connection
        .execute(
            "UPDATE synced_drawing SET payload = json_set(payload, ?1, ?2, '$.extra', 3)",
            params![path, version],
        )
        .unwrap();
    let mut original: Value = serde_json::from_str(&rows(&store, "synced_drawing")[0].1).unwrap();
    store.convert_layout(1).unwrap();
    assert!(store.shared_drawings().unwrap().is_empty(), "{path}");
    assert!(store.known_synced_ids().unwrap().contains(&inside.id));
    assert!(
        store
            .put_shared_drawings(std::slice::from_ref(&inside))
            .is_err()
    );
    assert!(store.remove_shared_drawings(&[inside.id]).is_err());
    store.delete_layout(1).unwrap();
    original
        .as_object_mut()
        .unwrap()
        .entry("version")
        .or_insert(record::VERSION.into());
    let after: Value = serde_json::from_str(&rows(&store, DRAWINGS)[0].1).unwrap();
    assert_eq!(after, original);
}
