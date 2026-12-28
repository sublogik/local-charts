use super::*;
use crate::model::pine::bundled;
use crate::workspace::pine::setup::AddOutcome;
use crate::workspace::test_support::empty_workspace;
use local_charts_market_core::{DataSource, InstrumentId};

fn workspace(ctx: &egui::Context) -> (ChartWorkspace, [u64; 3]) {
    let mut tab = empty_workspace(43);
    let ids = ["BTCUSDT", "ETHUSDT", "SOLUSDT"].map(|symbol| {
        tab.add_chart_for(&InstrumentId::new(DataSource::Binance, symbol), ctx)
            .chart_id
    });
    tab.focus_chart(ids[0]);
    (tab, ids)
}

#[test]
fn one_undo_per_picker_choice_skips_unselected_charts_and_unavailable_volume() {
    let ctx = egui::Context::default();
    let (mut tab, ids) = workspace(&ctx);
    let steps = tab.history.steps();
    let group = &ids[1..];
    tab.apply_picker_choice(group, &Action::Add(BuiltIn::Ema));
    assert_eq!(tab.history.steps(), steps + 1);
    assert!(!tab.charts[0].indicators.show_ema);
    assert!(tab.charts[1..].iter().all(|c| c.indicators.show_ema));
    tab.apply_picker_choice(group, &Action::Add(BuiltIn::Ema));
    assert_eq!(tab.history.steps(), steps + 1, "no redundant history");
    tab.apply_picker_choice(group, &Action::AddBundled(bundled::find("rsi").unwrap()));
    assert_eq!(tab.history.steps(), steps + 2);
    assert!(tab.charts[0].chart.pine_instances().is_empty());
    assert!(
        tab.charts[1..]
            .iter()
            .all(|c| c.chart.pine_instances().len() == 1)
    );
    tab.undo(&ctx);
    assert!(
        tab.charts
            .iter()
            .all(|c| c.chart.pine_instances().is_empty())
    );
    assert!(tab.charts[1..].iter().all(|c| c.indicators.show_ema));
    tab.undo(&ctx);
    assert!(tab.charts.iter().all(|c| !c.indicators.show_ema));
    tab.redo(&ctx);
    assert!(tab.charts[1..].iter().all(|c| c.indicators.show_ema));
    tab.charts[1].chart.set_market_volume(false);
    tab.charts[2].chart.set_market_volume(true);
    for kind in [BuiltIn::Volume, BuiltIn::Vrvp] {
        tab.apply_picker_choice(group, &Action::Add(kind));
        assert!(!kind.applied(&tab.charts[0].indicators));
        assert!(!kind.applied(&tab.charts[1].indicators));
        assert!(kind.applied(&tab.charts[2].indicators));
    }
}

#[test]
fn interactive_adds_wait_separately_and_advance_focus_in_grid_order() {
    let ctx = egui::Context::default();
    let (mut tab, ids) = workspace(&ctx);
    tab.solo_chart = true;
    let script = NewScript::new(
        None,
        "Mark",
        r#"//@version=6
indicator("Mark", overlay=true)
point = input.price(0, "Price", confirm=true)
plot(point)"#,
    );
    let steps = tab.history.steps();
    let result = tab.add_script_to(&[ids[1], ids[1], ids[2]], script);
    assert!(matches!(result, AddOutcome::AwaitingInputs(_)));
    assert_eq!(tab.script_setups.asking_chart(), Some(ids[1]));
    assert_eq!(tab.resolved_focused_id(), Some(ids[1]));
    assert!(tab.cancel_setup());
    assert_eq!(tab.script_setups.asking_chart(), Some(ids[2]));
    assert_eq!(tab.resolved_focused_id(), Some(ids[2]));
    assert!(tab.cancel_setup());
    assert_eq!(tab.script_setups.asking_chart(), None);
    assert!(
        tab.charts
            .iter()
            .all(|c| c.chart.pine_instances().is_empty())
    );
    assert_eq!(tab.history.steps(), steps);
}
