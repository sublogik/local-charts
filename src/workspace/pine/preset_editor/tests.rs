use super::*;
use crate::ui::chart::scope::strip::Reach;
use crate::ui::render_tests::Clicker;
use crate::workspace::test_support::empty_workspace;
use local_charts_market_core::DataSource;
use local_charts_pine::compiler::program::InputValue::{Float, Int};
use local_charts_pine::inputs::values::InputValues;
use std::collections::HashMap;

const SOURCE: &str = r#"//@version=6
indicator("Moving average")
length = input.int(20, "Length")
level = input.price(0, "Reference price")
plot(ta.sma(close, length))"#;

fn setup() -> (ChartWorkspace, [u64; 3]) {
    let mut w = empty_workspace(7);
    let ctx = egui::Context::default();
    let ids = ["AAPL", "NVDA", "MSFT"].map(|symbol| {
        w.add_chart_for(&InstrumentId::new(DataSource::Alpaca, symbol), &ctx)
            .chart_id
    });
    for (i, id) in ids.iter().enumerate() {
        let mut script = NewScript::new(Some("ma".into()), "SMA", SOURCE);
        script.inputs = InputValues::from([
            ("length".into(), Int(5 + i as i64)),
            ("level".into(), Float(30. + i as f64)),
        ]);
        script.visible = i != 1;
        w.insert_script(*id, script).unwrap();
    }
    (w, ids)
}

fn scripts(w: &ChartWorkspace, id: u64) -> &[PineInstance] {
    w.charts
        .iter()
        .find(|chart| chart.id == id)
        .unwrap()
        .chart
        .pine_instances()
}

fn open(w: &mut ChartWorkspace, id: u64) {
    let source = scripts(w, id)[0].id;
    let anchor = egui::Rect::from_min_size(egui::pos2(305., 36.), egui::vec2(70., 20.));
    w.toggle_script_popover(id, source, anchor);
}

fn settle(screen: &mut Clicker, draw: &mut impl FnMut(&mut egui::Ui)) {
    for _ in 0..4 {
        screen.frame(vec![], draw);
    }
}

#[test]
fn applies_only_selected_copies_preserving_points_visibility_and_one_undo() {
    let (mut w, [a, b, c]) = setup();
    let other = w
        .insert_script(b, NewScript::new(Some("ma".into()), "SMA", SOURCE))
        .unwrap();
    let older = w
        .insert_script(b, NewScript::new(Some("ma".into()), "SMA", "plot(high)"))
        .unwrap();
    let foreign = w
        .insert_script(c, NewScript::new(Some("alt".into()), "SMA", SOURCE))
        .unwrap();
    let original = [a, b, c].map(|id| scripts(&w, id).to_vec());
    let steps = w.history.steps();
    open(&mut w, a);
    let pop = w.script_popover.take().unwrap();
    let draft = original[0][0].clone();
    let targets = [
        (a, draft.id),
        (b, original[1][0].id),
        (b, older),
        (c, foreign),
    ];
    assert_ne!(other, targets[1].1);
    let targets = targets.map(|(chart, instance)| Destination::Change { chart, instance });
    let outcome = Outcome::Apply {
        inputs: Some(InputValues::from([
            ("length".into(), Int(55)),
            ("level".into(), Float(44.)),
        ])),
        style: Some(HashMap::from([("plot.0.color".into(), "#AA33AA".into())])),
    };
    let draft = drafted(&draft, &outcome);
    w.apply_script_settings(&pop, &targets, &draft);
    let source = &scripts(&w, a)[0];
    let matched = &scripts(&w, b)[0];
    assert_eq!(source.input_values()["length"], Int(55));
    assert_eq!(source.input_values()["level"], Float(44.));
    assert_eq!(matched.input_values()["length"], Int(55));
    assert_eq!(matched.input_values()["level"], Float(31.));
    assert_eq!(matched.style_overrides["plot.0.color"], "#AA33AA");
    assert!(!matched.visible);
    assert_eq!(&scripts(&w, b)[1..], &original[1][1..]);
    assert_eq!(scripts(&w, c), original[2]);
    w.apply_script_settings(&pop, &targets, &draft);
    assert_eq!(w.history.steps(), steps + 1);
    w.undo(&egui::Context::default());
    assert_eq!([a, b, c].map(|id| scripts(&w, id).to_vec()), original);
}

/// The copies the strip would change, by chart.
fn reached(w: &ChartWorkspace) -> Vec<Destination> {
    w.script_popover.as_ref().unwrap().targets()
}

/// One frame with the popover up, which is when the strip learns what is on the charts.
fn frame(w: &mut ChartWorkspace) {
    let ctx = egui::Context::default();
    w.run_script_popover(&ctx, |_| Outcome::Open);
}

fn strip(w: &mut ChartWorkspace) -> &mut Strip {
    w.script_popover.as_mut().unwrap().strip_mut().unwrap()
}

#[test]
fn all_charts_takes_one_copy_each_and_the_chooser_reaches_the_rest() {
    let (mut w, [a, b, c]) = setup();
    // The copy on the last chart that is set up like this one, and another beside it.
    let twin = scripts(&w, a)[0].clone();
    let chart = w.charts.iter_mut().find(|chart| chart.id == c).unwrap();
    chart.chart.set_pine_instances(vec![twin]);
    let extra = NewScript::new(Some("ma".into()), "SMA", SOURCE);
    w.insert_script(c, extra).unwrap();
    let mut screen = Clicker::new(egui::vec2(704., 616.));
    open(&mut w, a);
    w.script_popover
        .as_mut()
        .unwrap()
        .edit_for_test("length", Int(89));
    let steps = w.history.steps();
    let mut draw = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
    settle(&mut screen, &mut draw);
    assert_eq!(screen.chosen("This chart"), Some(true));
    assert_eq!(screen.chosen("All 3 charts"), Some(false));
    screen.click_text("All 3 charts", &mut draw);
    assert_eq!(screen.chosen("This chart"), Some(false));
    assert_eq!(screen.chosen("All 3 charts"), Some(true));
    assert_eq!(screen.chosen("Choose…"), Some(false));
    screen.save("indicator-apply-to", &mut draw);
    screen.click_text("Choose…", &mut draw);
    screen.save("indicator-apply-chooser", &mut draw);
    screen.click_text("Back", &mut draw);
    screen.click_text("Choose…", &mut draw);
    screen.press_key(egui::Key::Escape, &mut draw);
    screen.click_text("Apply to 3 charts", &mut draw);
    assert!(w.script_popover.is_none());
    assert_eq!(w.history.steps(), steps + 1);
    let lengths = |w: &ChartWorkspace, chart| -> Vec<_> {
        let scripts = scripts(w, chart).iter();
        scripts
            .map(|script| script.input_values().get("length").cloned())
            .collect()
    };
    assert_eq!(lengths(&w, a), [Some(Int(89))]);
    assert_eq!(lengths(&w, b), [Some(Int(89))]);
    assert_eq!(
        lengths(&w, c),
        [Some(Int(89)), None],
        "the other copy stays"
    );
}

/// Return presses Apply, with the number still being typed in it, and never from the chooser.
#[test]
fn return_applies_the_number_just_typed_to_the_charts_chosen() {
    let (mut w, ids) = setup();
    let steps = w.history.steps();
    let mut screen = Clicker::new(egui::vec2(704., 616.));
    open(&mut w, ids[0]);
    {
        let mut draw = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
        settle(&mut screen, &mut draw);
        screen.click_text("All 3 charts", &mut draw);
        screen.click_text("Choose…", &mut draw);
        screen.press_key(egui::Key::Enter, &mut draw);
        screen.click_text("Back", &mut draw);
    }
    assert!(w.script_popover.is_some(), "the chooser is not applied");
    assert_eq!(w.history.steps(), steps);
    let mut draw = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
    screen.click_text("5", &mut draw);
    for _ in 0..3 {
        screen.press_key(egui::Key::Delete, &mut draw);
        screen.press_key(egui::Key::Backspace, &mut draw);
    }
    screen.frame(vec![egui::Event::Text("34".into())], &mut draw);
    screen.press_key(egui::Key::Enter, &mut draw);
    assert!(w.script_popover.is_none(), "{:?}", screen.words());
    for id in ids {
        assert_eq!(scripts(&w, id)[0].input_values()["length"], Int(34));
    }
    assert_eq!(w.history.steps(), steps + 1);
}

/// The case the strip is for: the same three averages on every chart, each edited apart.
#[test]
fn each_average_goes_with_the_same_one_on_the_other_charts() {
    let (mut w, ids) = setup();
    for id in ids {
        let mut copies = scripts(&w, id)[..1].to_vec();
        for (i, length) in [20, 50, 200].into_iter().enumerate() {
            let mut copy = copies[0].clone();
            copy.id = 100 + i as u64;
            copy.set_input_values(&InputValues::from([("length".into(), Int(length))]));
            copies.push(copy);
        }
        copies.remove(0);
        let chart = w.charts.iter_mut().find(|chart| chart.id == id).unwrap();
        chart.chart.set_pine_instances(copies);
    }
    let anchor = egui::Rect::ZERO;
    w.open_script_popover(ids[0], 101, anchor);
    frame(&mut w);
    strip(&mut w).set_reach(Reach::All);
    let reach = reached(&w);
    assert_eq!(reach.len(), 3);
    for chart in ids {
        assert!(reach.contains(&Destination::Change {
            chart,
            instance: 101
        }));
    }
    let popover = w.script_popover.take().unwrap();
    let mut draft = scripts(&w, ids[0])[1].clone();
    draft.set_input_values(&InputValues::from([("length".into(), Int(55))]));
    w.apply_script_settings(&popover, &popover.targets(), &draft);
    for id in ids {
        let lengths = scripts(&w, id)
            .iter()
            .map(|s| s.input_values()["length"].clone());
        assert_eq!(lengths.collect::<Vec<_>>(), [Int(20), Int(55), Int(200)]);
    }
}

#[test]
fn charts_without_the_script_get_it_only_when_asked_and_undo_takes_all_back() {
    let (mut w, [a, b, c]) = setup();
    let other_version = NewScript::new(Some("ma".into()), "SMA", "plot(high)");
    for id in [b, c] {
        let chart = w.charts.iter_mut().find(|chart| chart.id == id).unwrap();
        chart.chart.set_pine_instances(Vec::new());
    }
    let older = w.insert_script(c, other_version).unwrap();
    open(&mut w, a);
    frame(&mut w);
    let here = reached(&w);
    strip(&mut w).set_reach(Reach::All);
    assert_eq!(reached(&w), here, "adding is off until asked for");
    let blocked = Destination::Change {
        chart: c,
        instance: older,
    };
    let row = strip(&mut w)
        .places()
        .iter()
        .find(|place| place.choice.id == blocked)
        .cloned()
        .expect("the older version is listed");
    assert_eq!(row.offer, Offer::Blocked);
    assert_eq!(row.choice.detail, "Uses a different version of this script");
    let own = &strip(&mut w).current().unwrap().detail;
    assert_eq!(own, "SMA 5 30");

    strip(&mut w).set_add(true);
    let steps = w.history.steps();
    let popover = w.script_popover.take().unwrap();
    let draft = scripts(&w, a)[0].clone();
    let added = w.apply_script_settings(&popover, &popover.targets(), &draft);
    assert_eq!(added.len(), 1);
    let copy = &scripts(&w, b)[0];
    // Every reusable setting, and not the price that belongs to the chart it came from.
    assert_eq!(copy.input_values()["length"], Int(5));
    assert!(!copy.input_values().contains_key("level"));
    assert!(copy.visible);
    assert_eq!(scripts(&w, c).len(), 1);
    assert_eq!(w.history.steps(), steps + 1);
    w.undo(&egui::Context::default());
    assert!(scripts(&w, b).is_empty());
}

#[test]
fn live_edits_reach_every_chosen_chart_as_one_step_with_one_joining_midway() {
    let (mut w, [a, b, c]) = setup();
    let steps = w.history.steps();
    let original = [a, b, c].map(|id| scripts(&w, id).to_vec());
    open(&mut w, a);
    frame(&mut w);
    let edit = |w: &mut ChartWorkspace, length| {
        let mut popover = w.script_popover.take().unwrap();
        popover.set_auto_apply_for_test();
        let applied = scripts(w, a)[0].clone();
        let mut inputs = applied.input_values();
        inputs.insert("length".into(), Int(length));
        let outcome = Outcome::Live {
            inputs: Some(inputs),
            style: None,
        };
        w.apply_live(&mut popover, &applied, &outcome);
        w.script_popover = Some(popover);
    };
    let length = |w: &ChartWorkspace, id| scripts(w, id)[0].input_values()["length"].clone();
    edit(&mut w, 60);
    assert_eq!(length(&w, a), Int(60));
    assert_eq!(length(&w, b), Int(6));
    let copy_on = |w: &ChartWorkspace, chart| Destination::Change {
        chart,
        instance: scripts(w, chart)[0].id,
    };
    let to = copy_on(&w, b);
    strip(&mut w).tick(to, true);
    edit(&mut w, 61);
    assert_eq!(length(&w, b), Int(6), "it waits for the typing to stop");
    let to = copy_on(&w, c);
    strip(&mut w).tick(to, true);
    edit(&mut w, 62);
    // Closing does not wait, and loses nothing.
    w.close_script_popover();
    for id in [a, b, c] {
        assert_eq!(length(&w, id), Int(62));
    }
    assert_eq!(w.history.steps(), steps + 1);
    w.undo(&egui::Context::default());
    assert_eq!([a, b, c].map(|id| scripts(&w, id).to_vec()), original);
}

/// A row of the screener or other trading hours, right after an edit the other charts still wait
/// for: the edit is one step on all of them, older than what came after it.
#[test]
fn a_market_or_hours_picked_right_after_a_live_edit_comes_after_it_in_undo() {
    use local_charts_market_core::market::session::SessionMode;
    let ctx = egui::Context::default();
    for hours in [false, true] {
        let mut w = empty_workspace(7);
        let [a, b] = ["AAPL", "NVDA"].map(|symbol| {
            let market = InstrumentId::new(DataSource::Ibkr, symbol);
            let id = w.add_chart_for(&market, &ctx).chart_id;
            let script = NewScript::new(Some("ma".into()), "SMA", SOURCE);
            w.insert_script(id, script).unwrap();
            id
        });
        let steps = w.history.steps();
        let length =
            |w: &ChartWorkspace, id| scripts(w, id)[0].input_values().get("length").cloned();
        let original = length(&w, a);
        open(&mut w, a);
        frame(&mut w);
        strip(&mut w).set_reach(Reach::All);
        let mut popover = w.script_popover.take().unwrap();
        popover.set_auto_apply_for_test();
        let applied = scripts(&w, a)[0].clone();
        let mut inputs = applied.input_values();
        inputs.insert("length".into(), Int(60));
        let outcome = Outcome::Live {
            inputs: Some(inputs),
            style: None,
        };
        w.apply_live(&mut popover, &applied, &outcome);
        w.script_popover = Some(popover);
        assert_eq!(length(&w, b), original);

        if hours {
            w.set_session(a, SessionMode::ExtendedDays, &ctx);
        } else {
            let item = crate::model::watchlist::WatchlistInstrument::from_market(
                DataSource::Ibkr,
                "MSFT",
                "MSFT",
            );
            w.replace_chart_market(a, &item, None, &ctx);
        }
        w.close_script_popover();
        assert_eq!(
            [a, b].map(|id| length(&w, id)),
            [Some(Int(60)), Some(Int(60))]
        );
        assert_eq!(w.history.steps(), steps + 2, "hours: {hours}");
        w.undo(&ctx);
        assert_eq!(w.charts[0].symbol, "AAPL");
        assert_eq!(w.charts[0].shown_session, SessionMode::Regular);
        assert_eq!(
            [a, b].map(|id| length(&w, id)),
            [Some(Int(60)), Some(Int(60))]
        );
        w.undo(&ctx);
        assert_eq!(
            [a, b].map(|id| length(&w, id)),
            [original.clone(), original]
        );
    }
}

/// Edits waiting for the other charts are older than a template applied meanwhile: they go first.
#[test]
fn a_template_applied_right_after_a_live_edit_is_not_changed_by_it() {
    use crate::model::study_templates::Studies;
    use crate::ui::workspace::studies::Target;
    let (mut w, [a, b, _]) = setup();
    open(&mut w, a);
    frame(&mut w);
    let mut popover = w.script_popover.take().unwrap();
    popover.set_auto_apply_for_test();
    let to = Destination::Change {
        chart: b,
        instance: scripts(&w, b)[0].id,
    };
    popover.strip_mut().unwrap().tick(to, true);
    let applied = scripts(&w, a)[0].clone();
    let mut inputs = applied.input_values();
    inputs.insert("length".into(), Int(60));
    let outcome = Outcome::Live {
        inputs: Some(inputs),
        style: None,
    };
    w.apply_live(&mut popover, &applied, &outcome);
    w.script_popover = Some(popover);
    let steps = w.history.steps();
    let mut script = scripts(&w, b)[0].clone();
    script.set_input_values(&InputValues::from([("length".into(), Int(9))]));
    let template = Studies::from_chart(Default::default(), &[script]);
    w.apply_studies(Target::Custom(Box::new(template)), &[b]);
    let length = |w: &ChartWorkspace, id| scripts(w, id)[0].input_values()["length"].clone();
    assert_eq!(length(&w, b), Int(9));
    assert_eq!(w.history.steps(), steps + 1);
    let ctx = egui::Context::default();
    w.undo(&ctx);
    assert_eq!([a, b].map(|id| length(&w, id)), [Int(60), Int(60)]);
    w.undo(&ctx);
    assert_eq!([a, b].map(|id| length(&w, id)), [Int(5), Int(6)]);
}

/// What went to the other charts is what an edit is measured by from then on: putting a value back
/// is an edit too.
#[test]
fn a_live_edit_put_back_is_put_back_on_the_other_charts() {
    let (mut w, [a, b, _]) = setup();
    let color = "plot.0.color";
    open(&mut w, a);
    frame(&mut w);
    let to = Destination::Change {
        chart: b,
        instance: scripts(&w, b)[0].id,
    };
    strip(&mut w).tick(to, true);
    let edit = |w: &mut ChartWorkspace, length, styled: bool| {
        let mut popover = w.script_popover.take().unwrap();
        popover.set_auto_apply_for_test();
        let applied = scripts(w, a)[0].clone();
        let mut inputs = applied.input_values();
        inputs.insert("length".into(), Int(length));
        let style = styled.then(|| (color.to_owned(), "#AA33AA".to_owned()));
        let outcome = Outcome::Live {
            inputs: Some(inputs),
            style: Some(style.into_iter().collect()),
        };
        w.apply_live(&mut popover, &applied, &outcome);
        // As closing does, without the wait.
        w.follow_live(None, &mut popover);
        w.script_popover = Some(popover);
    };
    let on_b = |w: &ChartWorkspace| {
        let script = &scripts(w, b)[0];
        let styled = script.style_overrides.contains_key(color);
        (script.input_values()["length"].clone(), styled)
    };
    edit(&mut w, 60, true);
    assert_eq!(on_b(&w), (Int(60), true));
    // 5 is what it was opened with.
    edit(&mut w, 5, false);
    assert_eq!(on_b(&w), (Int(5), false));
    edit(&mut w, 61, false);
    assert_eq!(on_b(&w), (Int(61), false));
}

#[test]
fn opening_the_settings_twice_leaves_them_open() {
    let (mut w, [a, ..]) = setup();
    let id = scripts(&w, a)[0].id;
    w.open_script_popover(a, id, egui::Rect::ZERO);
    w.script_popover
        .as_mut()
        .unwrap()
        .edit_for_test("length", Int(33));
    w.open_script_popover(a, id, egui::Rect::ZERO);
    let popover = w.script_popover.as_ref().expect("still open");
    assert!(popover.edits().0.is_some(), "with its edits");
}

#[test]
fn stages_preset_and_preference_until_apply_and_reloads_across_editors() {
    let (mut w, [a, b, _]) = setup();
    let mut screen = Clicker::new(egui::vec2(704., 576.));
    let book = |w: &ChartWorkspace| presets::read(&lock(&w.store)).unwrap();
    for finish in ["Cancel", "Apply"] {
        open(&mut w, a);
        w.script_popover
            .as_mut()
            .unwrap()
            .edit_for_test("length", Int(21));
        let mut draw = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
        settle(&mut screen, &mut draw);
        screen.click_text("Presets", &mut draw);
        screen.click_text("Save as…", &mut draw);
        screen.frame(vec![egui::Event::Text("Swing 21".into())], &mut draw);
        screen.click_text("Save", &mut draw);
        assert!(
            screen.words().iter().any(|s| s == "Swing 21"),
            "{:?}",
            screen.words()
        );
        screen.click("Use for new indicators", &mut draw);
        screen.click_text(finish, &mut draw);
        let saved = book(&w);
        let source = &scripts(&w, a)[0];
        let committed = finish == "Apply";
        assert_eq!(saved.matching(source).len(), usize::from(committed));
        assert_eq!(saved.preferred(source).is_some(), committed);
        assert_eq!(
            source.input_values()["length"],
            Int(if committed { 21 } else { 5 })
        );
    }
    open(&mut w, b);
    let mut draw = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
    settle(&mut screen, &mut draw);
    screen.click_text("Presets", &mut draw);
    screen.click_text("Swing 21", &mut draw);
    screen.click_text("Apply", &mut draw);
    let loaded = &scripts(&w, b)[0];
    assert_eq!(loaded.input_values()["length"], Int(21));
    assert_eq!(loaded.input_values()["level"], Float(31.));
    assert!(!loaded.visible);
}

#[test]
fn closing_stale_settings_never_writes_to_a_replacement_script() {
    let (mut w, [chart, ..]) = setup();
    open(&mut w, chart);
    let mut scripts = scripts(&w, chart).to_vec();
    scripts[0].source = "plot(close)".into();
    w.charts
        .iter_mut()
        .find(|c| c.id == chart)
        .unwrap()
        .chart
        .set_pine_instances(scripts);
    w.run_script_popover(&egui::Context::default(), |_| {
        panic!("obsolete schema should close before display")
    });
    assert!(w.script_popover.is_none());
}

#[test]
fn copying_without_an_edit_requires_the_explicit_all_settings_option() {
    let (mut w, [a, b, c]) = setup();
    open(&mut w, a);
    let mut screen = Clicker::new(egui::vec2(704., 728.));
    let mut draw = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
    settle(&mut screen, &mut draw);
    screen.click_text("All 3 charts", &mut draw);
    screen.click_text("Apply to 3 charts", &mut draw);
    screen.click_text("Only the settings you changed", &mut draw);
    screen.click_text("All settings", &mut draw);
    screen.click_text("Apply to 3 charts", &mut draw);
    assert!(w.script_popover.is_none());
    for id in [b, c] {
        assert_eq!(scripts(&w, id)[0].input_values()["length"], Int(5));
    }
}

#[test]
fn linked_settings_follow_the_copy_across_reordering_and_keep_chart_specific_inputs() {
    use crate::model::indicators::intervals::{Intervals, Rule};
    use local_charts_market_core::Timeframe;
    let (mut w, [a, b, c]) = setup();
    let group = Some(w.fresh_study_link());
    for chart in &mut w.charts {
        chart.chart.update_pine_instances(|script| {
            script.set_rule(Rule {
                link: group,
                ..Default::default()
            });
            true
        });
    }
    let extra = w
        .insert_script(b, NewScript::new(Some("ma".into()), "SMA", SOURCE))
        .unwrap();
    w.edit_script(b, &ScriptCommand::MoveTo(extra, 0));
    let initial = [a, b, c].map(|id| scripts(&w, id).to_vec());
    let steps = w.history.steps();
    let mut screen = Clicker::new(egui::vec2(875., 775.));
    open(&mut w, a);
    w.script_popover
        .as_mut()
        .unwrap()
        .edit_for_test("length", Int(89));
    let mut show = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
    settle(&mut screen, &mut show);
    screen.click_text("Visibility", &mut show);
    screen.click_text("10m", &mut show);
    screen.click_text("4h", &mut show);
    assert_eq!(screen.chosen("10m"), Some(true));
    assert_eq!(screen.chosen("4h"), Some(true));
    assert_eq!(screen.chosen("15m"), Some(false));
    screen.save("indicator-linked-pine-visibility", &mut show);
    screen.click_text("Apply to 3 charts", &mut show);
    assert!(w.script_popover.is_none());
    assert_eq!(w.history.steps(), steps + 1);
    for (i, id) in [a, b, c].into_iter().enumerate() {
        let copy = scripts(&w, id).iter().find(|s| s.link() == group).unwrap();
        assert_eq!(copy.input_values()["length"], Int(89));
        assert_eq!(copy.input_values()["level"], Float(30. + i as f64));
        assert_eq!(copy.visible, id != b);
        assert_eq!(
            copy.rule().unwrap().intervals,
            Intervals::Only([Timeframe::MINUTE_10, Timeframe::HOUR_4].into())
        );
    }
    assert_eq!(scripts(&w, b)[0], initial[1][0]);
    let style = HashMap::from([("plot.0.color".into(), "#AA33AA".into())]);
    w.edit_script(
        c,
        &ScriptCommand::Change(
            scripts(&w, c)[0].id,
            ScriptChange {
                style: Some(style.clone()),
                ..Default::default()
            },
        ),
    );
    for id in [a, b, c] {
        let copy = scripts(&w, id).iter().find(|s| s.link() == group).unwrap();
        assert_eq!(copy.style_overrides, style);
    }
    assert_eq!(scripts(&w, b)[0], initial[1][0]);
    let ctx = egui::Context::default();
    w.undo(&ctx);
    w.undo(&ctx);
    assert_eq!([a, b, c].map(|id| scripts(&w, id).to_vec()), initial);
}

#[test]
fn visibility_can_link_an_existing_script_then_detach_and_undo_live_edits() {
    use local_charts_market_core::Timeframe;
    let (mut w, [a, b, c]) = setup();
    let original = [a, b, c].map(|id| scripts(&w, id).to_vec());
    let steps = w.history.steps();
    open(&mut w, a);
    let mut screen = Clicker::new(egui::vec2(820., 806.));
    let mut draw = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
    settle(&mut screen, &mut draw);
    screen.click_text("Visibility", &mut draw);
    screen.click("Whole layout", &mut draw);
    screen.click_text("10m", &mut draw);
    screen.click_text("Apply to 3 charts", &mut draw);
    assert!(w.script_popover.is_none());
    let group = scripts(&w, a)[0].link().unwrap();
    let linked = [a, b, c].map(|id| scripts(&w, id).to_vec());
    for i in 0..3 {
        let copy = linked[i].last().unwrap();
        assert_eq!(copy.link(), Some(group));
        assert!(copy.shows_on(Some(Timeframe::MINUTE_10)));
        assert!(!copy.shows_on(Some(Timeframe::MINUTE_15)));
        assert_eq!(copy.input_values()["length"], Int(5));
        if i != 0 {
            assert_eq!(linked[i][..1], original[i]);
            assert!(!copy.input_values().contains_key("level"));
        }
    }
    assert_eq!(w.history.steps(), steps + 1);
    open(&mut w, a);
    w.script_popover.as_mut().unwrap().set_docked(true);
    let mut dock =
        |ui: &mut egui::Ui| w.run_script_popover(&ui.ctx().clone(), |p| p.show_docked(ui));
    settle(&mut screen, &mut dock);
    screen.click_text("Visibility", &mut dock);
    screen.click_text("15m", &mut dock);
    screen.click("Whole layout", &mut dock);
    screen.click_text("4h", &mut dock);
    settle(&mut screen, &mut dock);
    w.close_script_popover();
    assert_eq!(w.history.steps(), steps + 2);
    for id in [a, b, c] {
        let current = scripts(&w, id);
        assert_eq!(current.len(), if id == a { 1 } else { 2 });
        let copy = current.last().unwrap();
        assert_eq!(copy.link(), (id != a).then_some(group));
        assert!(copy.shows_on(Some(Timeframe::MINUTE_15)));
        assert_eq!(copy.shows_on(Some(Timeframe::HOUR_4)), id == a);
    }
    let ctx = egui::Context::default();
    w.undo(&ctx);
    assert_eq!([a, b, c].map(|id| scripts(&w, id).to_vec()), linked);
    w.undo(&ctx);
    assert_eq!([a, b, c].map(|id| scripts(&w, id).to_vec()), original);
}

#[test]
fn applying_a_revision_in_studio_keeps_linked_copies_on_the_same_schema() {
    use crate::model::indicators::intervals::Rule;
    let (mut w, [a, b, c]) = setup();
    let link = Some(w.fresh_study_link());
    for chart in w.charts.iter_mut().take(2) {
        chart.chart.update_pine_instances(|s| {
            s.set_rule(Rule {
                link,
                ..Default::default()
            });
            true
        });
    }
    let old = [a, b, c].map(|id| scripts(&w, id).to_vec());
    w.focus_chart(a);
    w.apply_editor_script(NewScript::new(Some("ma".into()), "Revision", "plot(high)"));
    assert_eq!(scripts(&w, a)[0].source.as_ref(), "plot(high)");
    assert_eq!(scripts(&w, b)[0].source.as_ref(), "plot(high)");
    assert_eq!(scripts(&w, b)[0].link(), link);
    assert_eq!(scripts(&w, c), old[2]);
    let ctx = egui::Context::default();
    let joined = w
        .add_chart_for(&InstrumentId::new(DataSource::Alpaca, "AMD"), &ctx)
        .chart_id;
    assert_eq!(scripts(&w, joined)[0].source.as_ref(), "plot(high)");
    w.undo(&ctx);
    assert_eq!([a, b, c].map(|id| scripts(&w, id).to_vec()), old);
    let restored = &scripts(&w, joined)[0];
    assert_eq!(restored.link(), link);
    assert_eq!(restored.source.as_ref(), SOURCE);
    assert_eq!(restored.input_values().get("length"), Some(&Int(5)));
    assert!(!restored.input_values().contains_key("level"));
    w.redo(&ctx);
    assert_eq!(scripts(&w, joined)[0].source.as_ref(), "plot(high)");
}

#[test]
fn a_script_with_no_inputs_or_style_can_still_choose_timeframes() {
    use local_charts_market_core::Timeframe;
    let mut w = empty_workspace(7);
    let ctx = egui::Context::default();
    let id = w
        .add_chart_for(&InstrumentId::new(DataSource::Alpaca, "TEST"), &ctx)
        .chart_id;
    let source =
        "//@version=6\nindicator(\"Plain\")\nalertcondition(close > open, \"Rise\", \"Up\")";
    w.insert_script(id, NewScript::new(None, "Plain", source))
        .unwrap();
    let initial = scripts(&w, id).to_vec();
    let steps = w.history.steps();
    open(&mut w, id);
    let mut screen = Clicker::new(egui::vec2(800., 790.));
    let mut draw = |ui: &mut egui::Ui| w.run_script_popover(ui.ctx(), |p| p.show(ui.ctx()));
    settle(&mut screen, &mut draw);
    assert!(
        screen
            .words()
            .join(" ")
            .contains("Script alerts stay active on hidden timeframes.")
    );
    screen.click_text("4h", &mut draw);
    screen.click_text("Apply", &mut draw);
    assert!(w.script_popover.is_none());
    assert_eq!(w.history.steps(), steps + 1);
    assert!(scripts(&w, id)[0].shows_on(Some(Timeframe::HOUR_4)));
    assert!(!scripts(&w, id)[0].shows_on(Some(Timeframe::MINUTE_10)));
    w.undo(&ctx);
    assert_eq!(scripts(&w, id), initial);
}
