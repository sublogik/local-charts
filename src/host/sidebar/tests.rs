use super::*;
use crate::ui::watchlist::appearance::{Density, Field, Look};

#[test]
fn old_windows_merge_other_lists_but_cannot_clobber_an_edit_or_resurrect_a_name() {
    let store = Store::open_in_memory().unwrap();
    let start = load(&store).unwrap();
    let mut a = start.clone();
    let mut look = Look::preset(Density::Detailed);
    look.list.columns.reverse();
    look.list.columns[0].visible = true;
    look.list.columns[0].width = 72;
    look.company.sections[0].folded = true;
    a.apply(4, look.clone());
    a.named.insert("research".into(), look);
    a.split = Some(620);
    a.folded = true;
    a.order.insert(4, (Field::Pe, false));
    save(&store, &start, &a).unwrap();
    assert_eq!(load(&store).unwrap(), a);
    let mut b = start.clone();
    b.apply(5, Look::preset(Density::Slim));
    b.set_width(Some(5), 317);
    save(&store, &start, &b).unwrap();
    let mix = load(&store).unwrap();
    assert_eq!(mix.panel_width(Some(4)), Density::Detailed.width());
    assert_eq!(mix.panel_width(Some(5)), 317);
    let mut stale_drag = start.clone();
    stale_drag.set_width(Some(5), 385);
    assert!(save(&store, &start, &stale_drag).is_err());
    assert_eq!(load(&store).unwrap(), mix);
    assert_eq!(mix.lists[&4], a.lists[&4]);
    assert_eq!(mix.lists[&5], b.lists[&5]);
    let mut conflict = b.clone();
    conflict.lists.insert(4, Look::preset(Density::Comfortable));
    conflict.set_width(Some(5), 411);
    assert!(save(&store, &b, &conflict).is_err());
    assert_eq!(load(&store).unwrap(), mix);
    let mut removed = mix.clone();
    removed.named.clear();
    save(&store, &mix, &removed).unwrap();
    let mut late = mix.clone();
    late.folded = false;
    save(&store, &mix, &late).unwrap();
    assert!(load(&store).unwrap().named.is_empty());
}

#[test]
fn updating_old_lists_and_presets_preserves_the_old_setting_and_other_choices() {
    let store = Store::open_in_memory().unwrap();
    let list = Look::preset(Density::Compact).list;
    let company = Look::preset(Density::Detailed).company;
    let previous = serde_json::json!({
        "list": {
            "density": list.density, "height": 37, "subtitle": true, "lead": "CompanyName",
            "columns": list.columns, "symbol_width": 128,
        },
        "company": {
            "density": company.density, "sticky": false, "sections": company.sections,
        },
    });
    let legacy = serde_json::json!({
        "lists": { "7": previous }, "named": {"Before": previous },
        "width": 357, "split": 482, "folded": true, "order": {"7":["Pe",true]},
    });
    store.set_setting(OLD_KEY, &legacy).unwrap();
    let before = load(&store).unwrap();
    let look = &before.lists[&7];
    assert_eq!(look, &before.named["Before"]);
    assert!(look.list.identity.both && look.list.identity.subtitle);
    assert_eq!(
        look.list.identity.lead,
        crate::model::watchlist::WatchlistSymbolDisplay::CompanyName
    );
    assert_eq!(look.list.height, 37);
    assert_eq!(look.list.columns, list.columns);
    assert_eq!(look.list.symbol_width, 128);
    assert!(!look.company.sticky);
    assert_eq!(look.company.sections, company.sections);
    assert_eq!(before.order[&7], (Field::Pe, true));
    assert_eq!(
        (before.width, before.split, before.folded),
        (Some(357), Some(482), true)
    );
    let mut after = before.clone();
    let changed = after.lists.get_mut(&7).unwrap();
    changed.list.identity.logo = false;
    changed.list.identity.font_size = 17;
    changed.list.shade_change = true;
    changed.company.identity.logo_size = 26;
    changed.company.chart = true;
    after.named.insert("After".into(), changed.clone());
    assert_eq!(after.panel_width(Some(7)), 357);
    after.set_width(Some(7), 205);
    assert_eq!(after.panel_width(Some(7)), 205);
    assert_eq!(after.panel_width(Some(8)), 357);
    assert_eq!(after.panel_width(None), 357);
    save(&store, &before, &after).unwrap();
    assert_eq!(load(&store).unwrap(), after);
    assert_eq!(store.setting::<serde_json::Value>(OLD_KEY), Some(legacy));
    // A malformed v2 must never fall through to the older value.
    store
        .set_setting(KEY, &serde_json::json!({"future":1}))
        .unwrap();
    assert!(load(&store).is_err());
}

#[test]
fn unreadable_future_or_invalid_choices_survive_a_write_attempt() {
    let store = Store::open_in_memory().unwrap();
    let mut duplicate = Look::preset(Density::Compact);
    duplicate.list.columns[1] = duplicate.list.columns[0];
    let before = Preferences::default();
    let after = Preferences {
        width: Some(236),
        ..Default::default()
    };
    let future = serde_json::json!({"future": true});
    store.set_setting(OLD_KEY, &future).unwrap();
    assert!(save(&store, &before, &after).is_err());
    assert_eq!(
        store.setting::<serde_json::Value>(OLD_KEY),
        Some(future.clone())
    );
    assert!(store.setting::<serde_json::Value>(KEY).is_none());
    for invalid in [
        future,
        serde_json::json!({"split": 0}),
        serde_json::json!({"lists": {"4": duplicate}}),
        serde_json::json!({"order": {"4": ["Future", true]}}),
        serde_json::json!({"named": {"": Look::preset(Density::Compact)}}),
        serde_json::json!({"widths": {"3": 800}}),
    ] {
        store.set_setting(KEY, &invalid).unwrap();
        assert!(save(&store, &before, &after).is_err());
        assert_eq!(store.setting::<serde_json::Value>(KEY), Some(invalid));
    }
}
