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

#[test]
fn layout_studies_follow_each_charts_timeframe_and_undo_restores_previous_copies() {
    use local_charts_market_core::Timeframe;
    let ctx = egui::Context::default();
    let (mut tab, ids) = workspace(&ctx);
    let add = Action::AddBundled(bundled::find("rsi").unwrap());
    tab.apply_picker_choice(&ids[..1], &add);
    let original = tab.charts[0].chart.pine_instances()[0].clone();
    let intervals =
        Intervals::Only([Timeframe::MINUTE_15, Timeframe::HOUR_1, Timeframe::DAY_1].into());
    let rule = Rule {
        intervals: intervals.clone(),
        link: Some(tab.fresh_study_link()),
    };
    let steps = tab.history.steps();
    tab.apply_scoped_choice(&ids, &add, rule.clone());
    assert_eq!(tab.history.steps(), steps + 1);
    tab.set_sync(
        crate::model::ChartSyncSettings {
            timeframe: false,
            ..Default::default()
        },
        &ctx,
    );
    for (id, tf) in ids
        .into_iter()
        .zip([Timeframe::MINUTE_5, Timeframe::HOUR_1, Timeframe::DAY_1])
    {
        tab.focus_chart(id);
        tab.pick_timeframe(tf, &ctx);
    }
    let shown = |tab: &ChartWorkspace| {
        tab.charts
            .iter()
            .map(|chart| {
                let tf = chart.timeframe_in(tab.shared_timeframe);
                let copy = chart.chart.pine_instances().last().unwrap();
                assert_eq!(copy.rule(), Some(&rule));
                copy.runs_on(Some(tf))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&tab), [false, true, true]);
    assert_eq!(
        tab.chart_summaries()[0].bundled_shown,
        ["rsi"],
        "only the original is showing"
    );
    tab.focus_chart(ids[0]);
    let focused = tab.focused_pine_target().unwrap();
    assert_eq!(
        focused.instances.len(),
        2,
        "a hidden copy can still be used to create an alert"
    );
    assert_eq!(focused.instances[1].link(), rule.link);
    let alert_feed = tab.legacy_alert_charts();
    let first = alert_feed.iter().find(|c| c.on.chart_id == ids[0]).unwrap();
    assert_eq!(first.instances.len(), 2);
    assert_eq!(
        first.instances[1].link(),
        rule.link,
        "alert migration can still find the hidden copy"
    );
    tab.pick_timeframe(Timeframe::MINUTE_15, &ctx);
    assert_eq!(shown(&tab), [true; 3]);
    assert_eq!(tab.charts[0].chart.pine_instances()[0], original);
    tab.undo(&ctx);
    assert_eq!(tab.charts[0].chart.pine_instances(), [original]);
    assert!(
        tab.charts[1..]
            .iter()
            .all(|c| c.chart.pine_instances().is_empty())
    );
    tab.redo(&ctx);
    assert_eq!(shown(&tab), [true; 3]);
    let native = Rule {
        intervals,
        link: Some(tab.fresh_study_link()),
    };
    assert_ne!(native.link, rule.link);
    let kind = BuiltIn::Ema;
    tab.charts[0].indicators.ema_period = 37;
    kind.set_applied(&mut tab.charts[0].indicators, true);
    let before = tab.charts[0].indicators.clone();
    tab.apply_scoped_choice(&ids, &Action::Add(kind), native.clone());
    for chart in &tab.charts {
        assert_eq!(kind.rule(&chart.indicators), native);
        assert_eq!(chart.indicators.ema_period, 37);
    }
    // An idempotent MCP operation must describe what this chart draws,
    // including its own interval when the layout has mixed timeframes.
    tab.focus_chart(ids[1]);
    tab.pick_timeframe(Timeframe::MINUTE_5, &ctx);
    for (id, visible) in [(ids[1], false), (ids[2], true)] {
        let result = crate::host::mcp::chart::apply_indicator(
            &mut tab,
            id,
            crate::mcp::tools::McpIndicator::Ema,
            None,
        )
        .unwrap();
        assert_eq!(result.indicators.ema, visible);
        assert_eq!(result.indicators.rsi, visible);
    }
    tab.undo(&ctx);
    assert_eq!(tab.charts[0].indicators, before);
    assert!(
        tab.charts[1..]
            .iter()
            .all(|chart| !kind.applied(&chart.indicators))
    );
}

#[test]
fn charts_joining_later_follow_undo_and_redo_without_copying_the_eyes() {
    use crate::model::pine::command::{ScriptChange, ScriptCommand};
    use local_charts_market_core::Timeframe;
    let ctx = egui::Context::default();
    let (mut tab, ids) = workspace(&ctx);
    let script = Rule {
        intervals: Intervals::Only([Timeframe::MINUTE_15].into()),
        link: Some(tab.fresh_study_link()),
    };
    let native = Rule {
        link: Some(tab.fresh_study_link()),
        ..script.clone()
    };
    let kind = BuiltIn::Ema;
    tab.apply_scoped_choice(&ids, &Action::Add(kind), native.clone());
    tab.apply_scoped_choice(
        &ids,
        &Action::AddBundled(bundled::find("rsi").unwrap()),
        script.clone(),
    );
    let instance = tab.charts[0].chart.pine_instances()[0].id;
    tab.apply_indicator_action(ids[0], &Action::EmaPeriod(50));
    let updated = Rule {
        intervals: Intervals::Only([Timeframe::HOUR_4].into()),
        ..script.clone()
    };
    tab.edit_script(
        ids[0],
        &ScriptCommand::Change(
            instance,
            ScriptChange {
                rule: Some(updated.clone()),
                ..Default::default()
            },
        ),
    );
    tab.edit_script(ids[0], &ScriptCommand::show(instance, false));
    let steps = tab.history.steps();
    tab.add_chart_for(&InstrumentId::new(DataSource::Binance, "ADAUSDT"), &ctx);
    tab.duplicate_chart(ids[1], &ctx);
    let check = |tab: &ChartWorkspace, period, rule: &Rule| {
        assert_eq!(tab.charts.len(), 5);
        for chart in &tab.charts {
            assert_eq!(kind.rule(&chart.indicators), native);
            assert_eq!(chart.indicators.ema_period, period);
            assert_eq!(chart.chart.pine_instances().len(), 1);
            assert_eq!(chart.chart.pine_instances()[0].rule(), Some(rule));
            if chart.id != ids[0] {
                assert!(chart.chart.pine_instances()[0].visible);
            }
        }
    };
    assert_eq!(tab.history.steps(), steps);
    check(&tab, 50, &updated);
    tab.undo(&ctx);
    tab.undo(&ctx);
    check(&tab, 50, &script);
    tab.undo(&ctx);
    check(&tab, 20, &script);
    tab.undo(&ctx);
    tab.undo(&ctx);
    assert!(
        tab.charts.iter().all(
            |chart| !kind.applied(&chart.indicators) && chart.chart.pine_instances().is_empty()
        )
    );
    for _ in 0..5 {
        tab.redo(&ctx);
    }
    check(&tab, 50, &updated);
}

#[test]
fn undoing_a_local_rejoin_leaves_the_layout_group_on_later_charts() {
    use crate::model::pine::command::ScriptCommand;
    use local_charts_market_core::Timeframe;
    let ctx = egui::Context::default();
    for native in [true, false] {
        let (mut tab, ids) = workspace(&ctx);
        let rule = Rule {
            intervals: Intervals::Only([Timeframe::MINUTE_15].into()),
            link: Some(tab.fresh_study_link()),
        };
        let kind = BuiltIn::Ema;
        let action = if native {
            Action::Add(kind)
        } else {
            Action::AddBundled(bundled::find("rsi").unwrap())
        };
        tab.apply_scoped_choice(&ids, &action, rule.clone());

        // Only the first chart leaves and rejoins. The link lives on
        // throughout the two edits, including on any chart that joins later.
        if native {
            tab.apply_native_to(&ids[..1], kind, false);
            tab.apply_scoped_choice(&ids, &action, rule.clone());
        } else {
            let first = tab.charts[0].chart.pine_instances()[0].id;
            let second = tab.charts[1].chart.pine_instances()[0].id;
            tab.edit_script(ids[0], &ScriptCommand::Remove(first));
            tab.add_script_copies(ids[1], second, &ids[..1]);
        }
        // A template takes the other two copies out in one mixed step.
        use crate::ui::workspace::studies::Target;
        tab.apply_studies(Target::Custom(Box::default()), &ids[1..]);
        let added = tab
            .add_chart_for(&InstrumentId::new(DataSource::Binance, "ADAUSDT"), &ctx)
            .chart_id;
        let joined = |tab: &ChartWorkspace| {
            tab.charts
                .iter()
                .map(|chart| {
                    if native {
                        kind.applied(&chart.indicators) && kind.rule(&chart.indicators) == rule
                    } else {
                        chart
                            .chart
                            .pine_instances()
                            .iter()
                            .any(|s| s.rule() == Some(&rule))
                    }
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(joined(&tab), [true, false, false, true]);
        tab.undo(&ctx);
        assert_eq!(joined(&tab), [true; 4]);
        tab.undo(&ctx);
        assert_eq!(joined(&tab), [false, true, true, true], "native={native}");
        tab.undo(&ctx);
        assert_eq!(joined(&tab), [true; 4]);
        tab.undo(&ctx);
        assert_eq!(joined(&tab), [false; 4]);
        tab.redo(&ctx);
        assert_eq!(joined(&tab), [true; 4]);
        tab.redo(&ctx);
        assert_eq!(joined(&tab), [false, true, true, true]);
        tab.redo(&ctx);
        assert_eq!(joined(&tab), [true; 4]);
        tab.redo(&ctx);
        assert_eq!(joined(&tab), [true, false, false, true]);

        // Redoing a local removal, even of the last original copy,
        // cannot remove the indicator from a chart added in the meantime.
        tab.remove_chart(added);
        if native {
            tab.apply_native_to(&ids[..1], kind, false);
        } else {
            let first = tab.charts[0].chart.pine_instances()[0].id;
            tab.edit_script(ids[0], &ScriptCommand::Remove(first));
        }
        tab.undo(&ctx);
        tab.add_chart_for(&InstrumentId::new(DataSource::Binance, "DOTUSDT"), &ctx);
        assert_eq!(joined(&tab), [true, false, false, true]);
        tab.redo(&ctx);
        assert_eq!(joined(&tab), [false, false, false, true]);
    }
}

#[test]
fn picker_adds_to_the_live_grid_and_honours_a_custom_interval() {
    use crate::ui::render_tests::Clicker;
    use local_charts_market_core::Timeframe;
    let ctx = egui::Context::default();
    let (mut tab, _) = workspace(&ctx);
    let odd = Timeframe::parse("17m").unwrap();
    tab.pick_timeframe(odd, &ctx);
    tab.indicator_picker.open();
    let mut screen = Clicker::new(egui::vec2(1030., 740.));
    let mut draw = |ui: &mut egui::Ui| {
        tab.show_indicator_picker(ui.ctx());
    };
    for _ in 0..5 {
        screen.frame(Vec::new(), &mut draw);
    }
    screen.save("indicator-picker-start", &mut draw);
    screen.click_text("Layout & timeframes", &mut draw);
    for _ in 0..4 {
        screen.frame(Vec::new(), &mut draw);
    }
    screen.click_text("Whole layout", &mut draw);
    screen.click_text("17m", &mut draw);
    screen.click_text("Apply", &mut draw);
    tab.add_chart_for(&InstrumentId::new(DataSource::Binance, "ADAUSDT"), &ctx);
    let mut draw = |ui: &mut egui::Ui| {
        tab.show_indicator_picker(ui.ctx());
    };
    for _ in 0..5 {
        screen.frame(Vec::new(), &mut draw);
    }
    screen.click_text("Add to layout", &mut draw);
    assert!(!tab.indicator_picker.is_open());
    assert_eq!(tab.charts.len(), 4);
    let first = &tab.charts[0].chart.pine_instances()[0];
    let link = first.link().expect("one linked picker action");
    for chart in &tab.charts {
        let [copy] = chart.chart.pine_instances() else {
            panic!("one instance per chart")
        };
        assert_eq!(copy.link(), Some(link));
        assert_eq!(
            copy.rule().unwrap().intervals,
            Intervals::Only([odd].into())
        );
        assert!(copy.runs_on(Some(odd)));
        assert!(!copy.runs_on(Some(Timeframe::MINUTE_15)));
    }
    tab.undo(&ctx);
    assert!(
        tab.charts
            .iter()
            .all(|c| c.chart.pine_instances().is_empty())
    );
}

#[test]
fn reopening_a_layout_keeps_identical_additions_in_distinct_groups() {
    use crate::model::pine::command::{ScriptChange, ScriptCommand};
    use crate::model::pine::instance::VisualOrder;
    use local_charts_market_core::Timeframe;
    let ctx = egui::Context::default();
    let (mut tab, ids) = workspace(&ctx);
    let add = Action::AddBundled(bundled::find("rsi").unwrap());
    let a = Rule {
        intervals: Intervals::Only([Timeframe::MINUTE_15].into()),
        link: Some(tab.fresh_study_link()),
    };
    let b = Rule {
        link: Some(tab.fresh_study_link()),
        ..a.clone()
    };
    for group in [&a, &b] {
        tab.apply_scoped_choice(&ids, &add, group.clone());
    }
    tab.pick_timeframe(Timeframe::MINUTE_15, &ctx);
    assert!(tab.save_named("Independent studies".into(), None));
    let layout = tab.load_saved_views()[0].id;
    tab.request_new_layout(&ctx);
    tab.request_open_saved_view(layout, &ctx);
    assert!(!tab.is_dirty());
    assert_eq!(tab.charts.len(), 3);
    for chart in &tab.charts {
        assert!(chart.chart.runs_here(&chart.chart.pine_instances()[0]));
    }
    // The allocator in another tab reserves chart and slot ids only.
    tab.next_id = a.link.unwrap().get();
    let fresh = tab.fresh_study_link();
    assert_ne!(Some(fresh), a.link);
    assert_ne!(Some(fresh), b.link);
    let state = |tab: &ChartWorkspace| {
        tab.charts
            .iter()
            .map(|c| c.chart.pine_instances().to_vec())
            .collect::<Vec<_>>()
    };
    let saved = state(&tab);
    let id = saved[0][1].id;
    let mut changed = b.clone();
    changed.intervals = Intervals::Only([Timeframe::DAY_1].into());
    let style =
        std::collections::HashMap::from([("plot.0.color".to_owned(), "#666666".to_owned())]);
    let change = ScriptChange {
        style: Some(style.clone()),
        order: Some(VisualOrder::Front),
        rule: Some(changed.clone()),
        ..Default::default()
    };
    assert_eq!(
        tab.edit_script(ids[0], &ScriptCommand::Change(id, change)),
        Some(true)
    );
    assert!(tab.is_dirty());
    let after = state(&tab);
    for (studies, was) in after.iter().zip(&saved) {
        assert_eq!(studies.len(), 2);
        assert_eq!(studies[0], was[0]);
        assert_eq!(studies[0].rule(), Some(&a));
        assert_eq!(studies[1].rule(), Some(&changed));
        assert_eq!(studies[1].style_overrides, style);
        assert_eq!(studies[1].visual_order, VisualOrder::Front);
    }
    tab.undo(&ctx);
    assert!(!tab.is_dirty());
    assert_eq!(state(&tab), saved);
    tab.redo(&ctx);
    assert_eq!(state(&tab), after);
    assert!(tab.save_active(crate::workspace::layout::SaveMode::Manual));
    tab.request_open_saved_view(layout, &ctx);
    assert_eq!(state(&tab), after);
}

#[test]
fn a_table_below_the_grid_follows_the_indicator_without_losing_its_destination() {
    use crate::ui::render_tests::Clicker;
    use local_charts_market_core::Timeframe;
    let ctx = egui::Context::default();
    let (mut tab, ids) = workspace(&ctx);
    let link = Some(tab.fresh_study_link());
    let table = NewScript::new(
        None,
        "Report",
        "//@version=6\nindicator(\"Report\")\nvar t = table.new(position.top_right, 1, 1)\ntable.cell(t, 0, 0, \"Price\")",
    );
    tab.add_script_with_rule(
        &ids,
        table,
        Rule {
            intervals: Intervals::Only([Timeframe::HOUR_1].into()),
            link,
        },
    );
    let id = tab.charts[0].chart.pine_instances()[0].id;
    tab.set_tables_below(&ctx, ids[0], id, true);
    let mut screen = Clicker::new(egui::vec2(1024., 720.));
    for (tf, expected) in [
        (Timeframe::HOUR_1, true),
        (Timeframe::MINUTE_5, false),
        (Timeframe::HOUR_1, true),
    ] {
        tab.pick_timeframe(tf, &ctx);
        for _ in 0..3 {
            screen.frame(Vec::new(), &mut |ui| tab.show_pine_tables(ui));
        }
        assert_eq!(
            screen
                .words()
                .iter()
                .any(|word| word == "Move tables to chart"),
            expected
        );
        assert!(tab.charts[0].chart.pine_instances()[0].tables_below);
        assert!(!tab.charts[1].chart.pine_instances()[0].tables_below);
    }
}

#[test]
fn a_daily_chart_with_intraday_volume_takes_a_layout_profile_for_fifteen_minutes() {
    use local_charts_market_core::Timeframe;
    let ctx = egui::Context::default();
    let mut tab = empty_workspace(5);
    let ids = ["^NDX", "^RUT"].map(|symbol| {
        tab.add_chart_for(&InstrumentId::new(DataSource::Yahoo, symbol), &ctx)
            .chart_id
    });
    tab.pick_timeframe(Timeframe::DAY_1, &ctx);
    let kind = BuiltIn::Vrvp;
    let action = Action::Add(kind);
    let choice = Intervals::Only([Timeframe::MINUTE_15].into());
    assert!(!tab.charts[0].volume_for_choice(false, &Intervals::default()));
    assert!(tab.charts[0].volume_for_choice(false, &choice));
    assert!(!tab.charts[1].volume_for_choice(true, &choice));
    tab.apply_picker_choice(&ids, &action);
    assert!(
        tab.charts
            .iter()
            .all(|chart| !kind.applied(&chart.indicators))
    );

    let rule = Rule {
        intervals: choice,
        link: Some(tab.fresh_study_link()),
    };
    tab.apply_scoped_choice(&ids, &action, rule.clone());
    tab.add_chart_for(&InstrumentId::new(DataSource::Yahoo, "^SP600"), &ctx);
    for (tf, expected) in [(Timeframe::DAY_1, false), (Timeframe::MINUTE_15, true)] {
        tab.pick_timeframe(tf, &ctx);
        for index in [0, 2] {
            let chart = &tab.charts[index];
            assert_eq!(kind.rule(&chart.indicators), rule);
            assert_eq!(kind.applied(&chart.indicators.drawn_on(Some(tf))), expected);
            assert_eq!(chart.chart.has_volume(chart.source), expected);
        }
        assert!(!kind.applied(&tab.charts[1].indicators));
    }
    tab.undo(&ctx);
    assert!(
        tab.charts
            .iter()
            .all(|chart| !kind.applied(&chart.indicators))
    );

    // The native settings' Whole layout switch must offer the same set.
    tab.pick_timeframe(Timeframe::DAY_1, &ctx);
    let lead = tab
        .add_chart_for(&InstrumentId::new(DataSource::Yahoo, "^GSPC"), &ctx)
        .chart_id;
    tab.apply_picker_choice(&[lead], &action);
    tab.open_native_settings(lead, kind, None);
    let (_, strip) = tab.context.native_settings_for_test().unwrap();
    strip.changing_link = true;
    let targets = strip.targets();
    use crate::ui::chart::scope::strip::Destination;
    assert!(targets.contains(&Destination::Add { chart: ids[0] }));
    assert!(!targets.contains(&Destination::Add { chart: ids[1] }));
    assert_eq!(targets.len(), 3);
}
