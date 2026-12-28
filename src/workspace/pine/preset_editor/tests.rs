use super::*;
use crate::ui::render_tests::Clicker;
use crate::workspace::test_support::empty_workspace;
use local_charts_market_core::DataSource;
use local_charts_pine::compiler::program::InputValue::{Float, Int};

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
    let outcome = Outcome::Apply {
        inputs: Some(InputValues::from([
            ("length".into(), Int(55)),
            ("level".into(), Float(44.)),
        ])),
        style: Some(HashMap::from([("plot.0.color".into(), "#AA33AA".into())])),
    };
    w.apply_preset_targets(&pop, &targets, draft.clone(), &outcome);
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
    w.apply_preset_targets(&pop, &targets, draft, &outcome);
    assert_eq!(w.history.steps(), steps + 1);
    w.undo(&egui::Context::default());
    assert_eq!([a, b, c].map(|id| scripts(&w, id).to_vec()), original);
}

#[test]
fn apply_to_lists_copies_and_sends_one_manual_edit_to_all_only_on_confirmation() {
    let (mut w, [a, b, c]) = setup();
    let extra = NewScript::new(Some("ma".into()), "SMA", SOURCE);
    w.insert_script(c, extra).unwrap();
    let mut screen = Clicker::new(egui::vec2(704., 616.));
    open(&mut w, a);
    w.script_popover
        .as_mut()
        .unwrap()
        .edit_for_test("length", Int(89));
    let steps = w.history.steps();
    {
        let mut draw = |ui: &mut egui::Ui| w.run_script_popover(|p| p.show(ui.ctx()));
        settle(&mut screen, &mut draw);
        screen.click_text("Apply to…", &mut draw);
        screen.click_text("All", &mut draw);
        screen.save("indicator-apply-to", &mut draw);
        screen.click_text("Back", &mut draw);
    }
    assert_eq!(w.history.steps(), steps);
    assert_eq!(scripts(&w, a)[0].input_values()["length"], Int(5));
    {
        let mut draw = |ui: &mut egui::Ui| w.run_script_popover(|p| p.show(ui.ctx()));
        screen.click_text("Apply to…", &mut draw);
        screen.click_text("All", &mut draw);
        screen.click_text("Apply selection", &mut draw);
    }
    assert!(w.script_popover.is_none());
    assert_eq!(w.history.steps(), steps + 1);
    for chart in [a, b, c] {
        for script in scripts(&w, chart) {
            assert_eq!(script.input_values()["length"], Int(89));
        }
    }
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
        let mut draw = |ui: &mut egui::Ui| w.run_script_popover(|p| p.show(ui.ctx()));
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
    let mut draw = |ui: &mut egui::Ui| w.run_script_popover(|p| p.show(ui.ctx()));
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
    w.run_script_popover(|_| panic!("obsolete schema should close before display"));
    assert!(w.script_popover.is_none());
}

#[test]
fn copying_without_an_edit_requires_the_explicit_all_settings_option() {
    let (mut w, [a, b, c]) = setup();
    open(&mut w, a);
    let mut screen = Clicker::new(egui::vec2(704., 728.));
    let mut draw = |ui: &mut egui::Ui| w.run_script_popover(|p| p.show(ui.ctx()));
    settle(&mut screen, &mut draw);
    screen.click_text("Apply to…", &mut draw);
    screen.click_text("All", &mut draw);
    screen.click_text("Apply selection", &mut draw);
    assert!(screen.words().iter().any(|s| s == "All settings"));
    screen.click_text("All settings", &mut draw);
    screen.click_text("Apply selection", &mut draw);
    for id in [b, c] {
        assert_eq!(scripts(&w, id)[0].input_values()["length"], Int(5));
    }
}
