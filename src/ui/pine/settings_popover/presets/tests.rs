use super::*;
use crate::ui::chart::scope::strip::{Place, Reach};
use crate::ui::chart::scope::{Choice, Offer};
use crate::ui::render_tests::{Clicker, gallery_dir};
use local_charts_pine::compiler::program::InputValue::Int;

fn sample() -> PineSettingsPopover {
    let source = r#"//@version=6
indicator("Simple Moving Average")
length = input.int(20, "Length")
plot(ta.sma(close, length))"#;
    let mut instance = PineInstance::new(11, None, "SMA", source);
    let anchor = Rect::from_min_size(egui::pos2(298., 28.), vec2(64., 20.));
    let mut settings = PineSettingsPopover::open(1, &instance, vec![], anchor);
    let mut book = IndicatorPresets::default();
    for (length, name) in [
        (9, "Intraday"),
        (21, "Swing"),
        (50, "Trend"),
        (200, "Long term"),
    ] {
        instance.set_input_values(&InputValues::from([("length".into(), Int(length))]));
        let id = book.create(&instance, name, &settings.schema).unwrap();
        if length == 21 {
            assert!(book.prefer(&instance, Some(id)));
        }
    }
    instance.inputs.clear();
    settings.enable_presets(&instance, Ok(book));
    settings
}

fn places(rows: &[(u64, u64, &str, &str, u32)]) -> Vec<Place> {
    rows.iter()
        .map(|&(chart, instance, symbol, interval, length)| Place {
            choice: Choice {
                market: None,
                id: Destination::Change { chart, instance },
                index: chart as usize,
                symbol: symbol.into(),
                interval: interval.into(),
                detail: format!("{length}  SMA"),
            },
            offer: if instance == 12 {
                Offer::Extra
            } else {
                Offer::Free
            },
        })
        .collect()
}

fn with_strip(p: &mut PineSettingsPopover, rows: &[(u64, u64, &str, &str, u32)]) {
    let here = Destination::Change {
        chart: 1,
        instance: 11,
    };
    p.set_strip(
        Strip::new(here, places(rows), 0),
        &Memory::default(),
        "script:sma",
    );
}

/// A docked panel has no Apply that would say how many charts an edit reaches.
#[test]
fn settings_that_apply_at_once_open_on_this_chart_whatever_was_chosen_before() {
    let rows = [(1, 11, "SPY", "15m", 20), (2, 14, "AAPL", "1D", 20)];
    let mut p = sample();
    with_strip(&mut p, &rows);
    p.strip_mut().unwrap().set_reach(Reach::All);
    let memory = p.strip().unwrap().remember("script:sma");
    for (docked, reached) in [(false, 2), (true, 1)] {
        let mut p = sample();
        p.set_docked(docked);
        let here = p.targets()[0];
        p.set_strip(Strip::new(here, places(&rows), 0), &memory, "script:sma");
        assert_eq!(p.targets().len(), reached);
    }
}

#[test]
fn failed_preset_write_blocks_batch_and_reload_preserves_unsaved_inputs() {
    let mut p = sample();
    p.edit_for_test("length", Int(72));
    let mut e = p.presets.take().unwrap();
    e.name = "swing".into();
    e.save_name(&p, None);
    assert!(e.invalid);
    e.name = "Breakout".into();
    e.save_name(&p, None);
    assert!(!e.invalid);
    p.presets = Some(e);
    let before = p.pending_presets().unwrap().0.clone();
    assert!(!p.presets_written(Err("Conflict".into())));
    assert!(p.preset_conflict());
    p.reloaded_presets(Ok(before));
    assert!(p.pending_presets().is_none());
    assert!(!p.preset_conflict());
    assert_eq!(p.edits().0.unwrap()["length"], Int(72));
}

#[test]
fn updating_a_saved_preset_requires_confirmation_and_reset_uses_declared_defaults() {
    let mut p = sample();
    let mut e = p.presets.take().unwrap();
    let id = e.book.preferred(&e.source).unwrap();
    e.load(&mut p, Some(id));
    assert_eq!(p.inputs["length"], Int(21));
    p.edit_for_test("length", Int(55));
    e.screen = Screen::Update(id);
    p.presets = Some(e);
    let mut screen = Clicker::new(vec2(680., 535.));
    let mut draw = |ui: &mut Ui| {
        p.show(ui.ctx());
    };
    for _ in 0..4 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text("Back", &mut draw);
    assert!(p.pending_presets().is_none());
    p.presets.as_mut().unwrap().screen = Screen::Update(id);
    let mut draw = |ui: &mut Ui| {
        p.show(ui.ctx());
    };
    for _ in 0..4 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text("Update", &mut draw);
    assert!(p.pending_presets().is_some());
    let mut e = p.presets.take().unwrap();
    e.load(&mut p, None);
    assert!(!p.inputs.contains_key("length"));
    e.load(&mut p, Some(id));
    assert_eq!(p.inputs["length"], Int(55));
}

#[test]
fn indicator_presets_gallery() {
    if gallery_dir().is_none() {
        return;
    }
    for (docked, name) in [
        (false, "indicator-presets"),
        (true, "indicator-presets-docked"),
    ] {
        let mut p = sample();
        p.set_docked(docked);
        let mut screen = Clicker::new(if docked {
            vec2(300., 515.)
        } else {
            vec2(670., 526.)
        });
        let mut draw = |ui: &mut Ui| {
            if docked {
                p.show_docked(ui);
            } else {
                p.show(ui.ctx());
            }
        };
        for _ in 0..4 {
            screen.frame(vec![], &mut draw);
        }
        screen.click_text("Presets", &mut draw);
        screen.frame(vec![egui::Event::PointerGone], &mut draw);
        screen.save(name, &mut draw);

        p.inputs.insert("length".into(), Int(50));
        p.presets.as_mut().unwrap().screen = Screen::Settings;
        with_strip(
            &mut p,
            &[
                (1, 11, "SPY", "15m", 20),
                (1, 12, "SPY", "15m", 200),
                (2, 14, "AAPL", "1D", 20),
                (3, 16, "NVDA", "1W", 20),
            ],
        );
        p.strip_mut().unwrap().set_reach(Reach::All);
        let mut targets = |ui: &mut Ui| {
            if docked {
                p.show_docked(ui);
            } else {
                p.show(ui.ctx());
            }
        };
        for _ in 0..4 {
            screen.frame(vec![], &mut targets);
        }
        let target_name = if docked {
            "indicator-targets-docked"
        } else {
            "indicator-targets"
        };
        screen.save(target_name, &mut targets);
    }
}

#[test]
fn live_preset_and_style_edits_keep_a_session_baseline_and_exclude_external_changes() {
    let mut p = sample();
    p.set_docked(true);
    let mut e = p.presets.take().unwrap();
    let id = e.book.preferred(&e.source).unwrap();
    let mut target = e.source.clone();
    let other = Destination::Change {
        chart: 2,
        instance: 1,
    };
    target.set_input_values(&InputValues::from([("length".into(), Int(200))]));
    let mut applied = e.source.clone();
    e.load(&mut p, Some(id));
    p.presets = Some(e);
    // A saved preset was loaded, then applied immediately in the dock.
    applied.set_input_values(&p.inputs);
    p.follow(&applied);
    assert!(presets::copy_changes(
        p.baseline_for(other).unwrap(),
        &applied,
        &mut target,
        &p.schema
    ));
    assert_eq!(target.input_values()["length"], Int(21));
    // Someone else changed the period. Our next colour edit must not propagate it.
    applied.set_input_values(&InputValues::from([("length".into(), Int(77))]));
    p.follow(&applied);
    p.style.insert("plot.0.color".into(), "#AA2391".into());
    applied.style_overrides.clone_from(&p.style);
    p.follow(&applied);
    assert!(presets::copy_changes(
        p.baseline_for(other).unwrap(),
        &applied,
        &mut target,
        &p.schema
    ));
    assert_eq!(target.input_values()["length"], Int(21));
    assert_eq!(target.style_overrides["plot.0.color"], "#AA2391");
}
