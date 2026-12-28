use super::*;
use local_charts_pine::compiler::{self, NoLibraries};
use local_charts_pine::syntax::token::Limits;

const SOURCE: &str = r#"//@version=6
indicator("Example")
length = input.int(14, "Period", minval = 1, maxval = 100)
factor = input.float(1.0, "Factor")
start = input.time(0, "Time")
level = input.price(0, "Level")
symbol = input.symbol("", "Market")
ask = input.int(1, "Confirm", confirm = true)
plot(close)"#;

fn schema() -> InputSchema {
    let program = compiler::compile(SOURCE, Limits::default(), &NoLibraries);
    assert!(program.is_valid(), "{:?}", program.diagnostics);
    program.input_schema
}

fn example() -> PineInstance {
    let mut instance = PineInstance::new(1, Some("mine".into()), "Study", SOURCE);
    instance.inputs = HashMap::from([
        ("length".to_owned(), StoredInput::Int(9)),
        ("start".to_owned(), StoredInput::Int(22)),
        ("level".to_owned(), StoredInput::Float(102.)),
        (
            "symbol".to_owned(),
            StoredInput::String("EXCHANGE:ABC".to_owned()),
        ),
        ("ask".to_owned(), StoredInput::Int(333)),
    ]);
    instance
        .style_overrides
        .insert("plot.0.color".to_owned(), "#123456".to_owned());
    instance
}

#[test]
fn name_and_preference_follow_the_script_across_windows_and_restarts() {
    let mut book = IndicatorPresets::default();
    let schema = schema();
    let mut instance = example();
    let first = book.create(&instance, " Short ", &schema).unwrap();
    assert_eq!(book.create(&instance, "SHORT", &schema), None);
    assert_eq!(book.create(&instance, "", &schema), None);
    assert_eq!(book.create(&instance, &"a".repeat(81), &schema), None);
    assert_eq!(book.create(&instance, "a\nb", &schema), None);
    let second = book.create(&instance, "Long", &schema).unwrap();
    assert_ne!(first, second);
    assert!(!book.rename(second, "short"));
    assert!(book.rename(second, "Swing"));
    instance
        .inputs
        .insert("length".into(), StoredInput::Int(50));
    assert!(book.update(second, &instance, &schema));
    assert!(book.prefer(&instance, Some(second)));
    let encoded = serde_json::to_string(&book).unwrap();
    assert!(!encoded.contains("EXCHANGE:ABC"));
    assert!(!encoded.contains("plot(close)"));
    let mut book: IndicatorPresets = serde_json::from_str(&encoded).unwrap();

    let mut other = PineInstance::new(53, instance.script_id.clone(), "Renamed", SOURCE);
    assert_eq!(book.preferred(&other), Some(second));
    assert_eq!(book.matching(&other)[0].name, "Short");
    assert_eq!(book.matching(&other)[1].name, "Swing");
    assert!(book.apply_preferred(&mut other));
    assert_eq!(other.inputs.len(), 1);
    assert_eq!(other.inputs["length"], StoredInput::Int(50));
    assert_eq!(other.style_overrides, instance.style_overrides);
    assert!(book.apply(first, &mut other, &schema));
    assert_eq!(other.inputs["length"], StoredInput::Int(9));
    assert_eq!(other.id, 53);
    assert_eq!(other.name, "Renamed");
    assert!(book.delete(second));
    assert_eq!(book.preferred(&other), None);
    assert!(!book.apply_preferred(&mut other));
    assert_eq!(book.matching(&other).len(), 1);
    assert!(book.delete(first));
    assert!(book.matching(&other).is_empty());
    assert!(book.create(&instance, "Short", &schema).unwrap() > second);
}

#[test]
fn copy_reset_and_preference_never_replace_local_points_symbols_or_confirmations() {
    let schema = schema();
    let saved = example();
    let mut local = PineInstance::new(77, saved.script_id.clone(), "Other", SOURCE);
    local.inputs = HashMap::from([
        ("start".to_owned(), StoredInput::Int(987)),
        ("level".to_owned(), StoredInput::Float(5.)),
        (
            "symbol".to_owned(),
            StoredInput::String("EXCHANGE:XYZ".to_owned()),
        ),
        ("ask".to_owned(), StoredInput::Int(8)),
    ]);
    local.visible = false;
    local.pane.collapsed = true;
    local.tables_below = true;
    let before = local.clone();
    assert!(copy_settings(&saved, &mut local, &schema));
    assert_eq!(local.inputs["length"], StoredInput::Int(9));
    assert!(!copy_settings(&saved, &mut local, &schema));
    assert!(reset(&mut local, &schema));
    assert_eq!(local, before);
    let mut book = IndicatorPresets::default();
    let id = book.create(&saved, "Safe", &schema).unwrap();
    assert!(book.prefer(&saved, Some(id)));
    assert!(book.apply(id, &mut local, &schema));
    assert!(reset(&mut local, &schema));
    assert!(book.apply_preferred(&mut local));
    assert!(reset(&mut local, &schema));
    assert_eq!(local, before);
    assert!(book.prefer(&saved, None));
    assert!(!book.apply_preferred(&mut local));
}

#[test]
fn a_name_or_chart_id_collision_cannot_target_another_script_or_a_draft() {
    let schema = schema();
    let mut book = IndicatorPresets::default();
    let saved = example();
    let id = book.create(&saved, "Shared", &schema).unwrap();
    let mut other = saved.clone();
    other.script_id = Some("other".into());
    other.inputs.clear();
    assert!(book.matching(&other).is_empty());
    assert!(book.create(&other, "Shared", &schema).is_some());
    assert!(!book.prefer(&other, Some(id)));
    assert!(!book.apply(id, &mut other, &schema));
    assert!(!book.update(id, &other, &schema));
    assert!(!copy_settings(&saved, &mut other, &schema));
    assert!(book.prefer(&saved, Some(id)));
    other.script_id = saved.script_id.clone();
    other.source = SOURCE.replace("maxval = 100", "maxval = 5").into();
    assert!(!book.apply_preferred(&mut other));
    assert!(!copy_settings(&saved, &mut other, &schema));
    let mut revised = schema;
    revised.inputs[0].max_value = Some(5.);
    book.apply(id, &mut other, &revised);
    assert!(!other.inputs.contains_key("length"));

    let mut inline = saved;
    inline.script_id = None;
    let id = book.create(&inline, "Personal", &revised).unwrap();
    other.script_id = None;
    assert!(book.matching(&other).is_empty());
    other.source = SOURCE.replace('\n', "\r\n").into();
    assert_eq!(book.matching(&other)[0].id, id);
}

#[test]
fn applying_changes_keeps_unrelated_local_overrides_and_copies_explicit_resets() {
    let schema = schema();
    let mut baseline = example();
    baseline.inputs.insert("factor".into(), StoredInput::Int(1));
    let mut edited = baseline.clone();
    let mut other = baseline.clone();
    other.inputs.insert("length".into(), StoredInput::Int(50));
    other
        .style_overrides
        .insert("plot.0.color".into(), "#222222".into());
    other
        .style_overrides
        .insert("plot.1.color".into(), "#333333".into());
    let before = other.clone();
    edited.inputs.clear();
    edited
        .inputs
        .insert("factor".into(), StoredInput::Float(1.));
    edited
        .style_overrides
        .insert("plot.0.width".into(), "2".into());
    assert!(copy_changes(&baseline, &edited, &mut other, &schema));
    let mut expected = before;
    expected.inputs.remove("length");
    expected
        .style_overrides
        .insert("plot.0.width".into(), "2".into());
    assert_eq!(other, expected);
    assert!(!copy_changes(&baseline, &edited, &mut other, &schema));

    edited = baseline.clone();
    edited.style_overrides.clear();
    other.inputs.insert("length".into(), StoredInput::Int(20));
    assert!(copy_changes(&baseline, &edited, &mut other, &schema));
    assert_eq!(other.inputs["length"], StoredInput::Int(20));
    assert!(!other.style_overrides.contains_key("plot.0.color"));
    assert_eq!(other.style_overrides["plot.1.color"], "#333333");
    edited
        .inputs
        .insert("length".into(), StoredInput::Int(1000));
    assert!(!copy_changes(&baseline, &edited, &mut other, &schema));
    edited.script_id = Some("other".into());
    assert!(!copy_changes(&baseline, &edited, &mut other, &schema));
}

#[test]
fn named_native_presets_keep_membership_and_other_indicator_preferences_separate() {
    use crate::model::indicators::{VisibleProfile, native::NativeStyle};
    use crate::model::{BuiltIn, IndicatorConfig};
    let mut presets = IndicatorPresets::default();
    let first = NativeStyle::Profile(VisibleProfile {
        rows: 38,
        right: true,
        ..Default::default()
    });
    let second = NativeStyle::Profile(VisibleProfile {
        rows: 94,
        ..Default::default()
    });
    assert!(presets.save_native(first, "Session", None));
    assert!(!presets.save_native(second, "   session ", None));
    assert!(presets.save_native(second, "Daily", None));
    assert!(presets.save_native(NativeStyle::Ema(9), "Daily", None));
    let id = presets.native(BuiltIn::Vrvp).next().unwrap().id;
    presets.prefer_native(BuiltIn::Vrvp, Some(id), false);
    let mut on = IndicatorConfig {
        ema_period: 100,
        visible_volume_profile: true,
        hide_volume_profile: true,
        ..Default::default()
    };
    presets.apply_native(&mut on, true);
    assert_eq!(on.profile, Default::default());
    presets.apply_native(&mut on, false);
    assert_eq!(on.profile.rows, 38);
    assert!(on.profile.right && on.hide_volume_profile && !on.show_ema);
    assert_eq!(on.ema_period, 100);
    presets.prefer_native(BuiltIn::Vrvp, Some(id), true);
    assert!(presets.save_native(second, "Renamed", Some(id)));
    let mut restored: IndicatorPresets =
        serde_json::from_slice(&serde_json::to_vec(&presets).unwrap()).unwrap();
    restored.apply_native(&mut on, true);
    assert_eq!(on.profile.rows, 94);
    restored.remove_native(id);
    assert!(restored.native_default(BuiltIn::Vrvp, false).is_none());
    assert_eq!(restored.native(BuiltIn::Ema).count(), 1);
}
