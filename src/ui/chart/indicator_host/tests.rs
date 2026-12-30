use super::*;
use crate::ui::chart::scope::{Choice, Selection};

fn chart(id: u64) -> Candidate {
    Candidate {
        id,
        chart: Target {
            config: IndicatorConfig::default(),
            source: DataSource::Binance,
            on_chart: Vec::new(),
        },
        volume: true,
    }
}

fn destinations() -> Destinations {
    let choices = (1..=3)
        .map(|index| Choice {
            market: None,
            id: index as u64,
            index,
            symbol: "SPY".to_owned(),
            interval: "5m".to_owned(),
            detail: String::new(),
        })
        .collect();
    let mut selected = Selection::new(choices, 1);
    selected.select_all();
    Destinations::new(selected)
}

#[test]
fn a_mixed_grid_fills_missing_copies_then_offers_add_another() {
    let catalog = catalog::all(&[]);
    let rsi = catalog
        .iter()
        .find(|entry| entry.key == EntryKey::Bundled("rsi"))
        .unwrap();
    let mut group = [chart(1), chart(2), chart(3)];
    group[1].chart.on_chart.push("builtin:rsi".to_owned());
    let mut destinations = destinations();
    let mut host = ChartHost {
        target: None,
        scoped: Some(Scoped {
            destinations: &mut destinations,
            charts: &group,
        }),
        output: None,
    };
    assert_eq!(host.look(rsi).button, "Add missing");
    assert_eq!(host.activate(rsi, Activation::ShiftReturn), Then::Stay);
    let Some(Output::ApplyTo {
        action: Action::AddBundled(_),
        charts,
    }) = host.output
    else {
        panic!("expected a group add")
    };
    assert_eq!(charts, [1, 3]);
    for i in [0, 2] {
        group[i].chart.on_chart.push("builtin:rsi".to_owned());
    }
    let scoped = Scoped {
        destinations: &mut destinations,
        charts: &group,
    };
    let plan = scoped.plan(rsi);
    assert_eq!(plan.status, Availability::AddAnother);
    assert_eq!(scoped.recipients(rsi, plan.status), [1, 2, 3]);
}

#[test]
fn native_removal_requires_a_click_and_volume_actions_follow_each_interval() {
    let catalog = catalog::all(&[]);
    let volume = catalog
        .iter()
        .find(|entry| entry.key == EntryKey::Native(BuiltIn::Volume))
        .unwrap();
    let mut group = [chart(1), chart(2), chart(3)];
    group[0].volume = false;
    group[1].chart.config.show_volume = true;
    let mut destinations = destinations();
    let scoped = Scoped {
        destinations: &mut destinations,
        charts: &group,
    };
    let plan = scoped.plan(volume);
    assert_eq!(plan.status, Availability::Add);
    assert_eq!(scoped.recipients(volume, plan.status), [3]);
    group[2].chart.config.show_volume = true;
    let mut host = ChartHost {
        target: None,
        scoped: Some(Scoped {
            destinations: &mut destinations,
            charts: &group,
        }),
        output: None,
    };
    assert_eq!(host.activate(volume, Activation::Return), Then::Stay);
    assert!(host.output.is_none());
    assert_eq!(host.activate(volume, Activation::Button), Then::Close);
    let Some(Output::ApplyTo {
        action: Action::Remove(BuiltIn::Volume),
        charts,
    }) = host.output
    else {
        panic!("expected a group removal")
    };
    assert_eq!(charts, [2, 3]);
}

#[test]
fn choosing_targets_can_cancel_without_losing_the_indicator_picker() {
    use crate::store::indicator_picker::PickerPlace;
    use crate::ui::render_tests::Clicker;
    use eframe::egui::{Id, vec2};
    use std::sync::{Arc, Mutex};
    let mut screen = Clicker::new(vec2(1090.0, 740.0));
    let store = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
    let mut picker = IndicatorPicker::new(store, PickerPlace::Chart, Id::unique("scope-test"));
    let mut targets = destinations();
    let group = [chart(1), chart(2), chart(3)];
    picker.open();
    let mut draw = |ui: &mut egui::Ui| {
        assert!(show_selected(&mut picker, ui.ctx(), &mut targets, &group).is_none());
    };
    for _ in 0..5 {
        screen.frame(Vec::new(), &mut draw);
    }
    // One click beside the count takes the current chart alone, and one more all of them.
    screen.click_text("Current only", &mut draw);
    assert!(screen.words().iter().any(|text| text == "Charts (1/3)"));
    screen.save("indicator-picker-destinations", &mut draw);
    screen.click_text("All", &mut draw);
    screen.click_text("Charts (3/3)", &mut draw);
    for _ in 0..3 {
        screen.frame(Vec::new(), &mut draw);
    }
    screen.save("indicator-destination-choice", &mut draw);
    screen.click_top_text("Current only", &mut draw);
    screen.click_text("Cancel", &mut draw);
    for _ in 0..3 {
        screen.frame(Vec::new(), &mut draw);
    }
    assert!(screen.words().iter().any(|text| text == "Charts (3/3)"));
    screen.click_text("Charts (3/3)", &mut draw);
    screen.click_top_text("Current only", &mut draw);
    screen.click_text("Apply", &mut draw);
    for _ in 0..3 {
        screen.frame(Vec::new(), &mut draw);
    }
    assert!(picker.is_open());
    assert_eq!(targets.selected(), [1]);
}

#[test]
fn whole_layout_keeps_previous_script_copies_and_never_turns_into_remove() {
    let catalog = catalog::all(&[]);
    let rsi = catalog
        .iter()
        .find(|entry| entry.key == EntryKey::Bundled("rsi"))
        .unwrap();
    let ema = catalog
        .iter()
        .find(|entry| entry.key == EntryKey::Native(BuiltIn::Ema))
        .unwrap();
    let mut group = [chart(1), chart(2), chart(3)];
    group[0].chart.on_chart.push("builtin:rsi".to_owned());
    for chart in &mut group {
        chart.chart.config.show_ema = true;
    }
    let mut destinations = destinations();
    destinations.whole_layout = true;
    let scoped = Scoped {
        destinations: &mut destinations,
        charts: &group,
    };
    assert_eq!(scoped.plan(rsi).status, Availability::AddAnother);
    assert_eq!(scoped.recipients(rsi, scoped.plan(rsi).status), [1, 2, 3]);
    assert_eq!(scoped.plan(ema).status, Availability::Add);
    assert_eq!(scoped.recipients(ema, scoped.plan(ema).status), [1, 2, 3]);
    scoped.destinations.whole_layout = false;
    assert_eq!(scoped.plan(ema).status, Availability::Remove);
}

#[test]
fn the_picker_can_choose_individual_timeframes_and_cancel_without_changing_the_layout_scope() {
    use crate::model::indicators::intervals::Intervals;
    use crate::store::indicator_picker::PickerPlace;
    use crate::ui::render_tests::Clicker;
    use eframe::egui::{Id, vec2};
    use local_charts_market_core::Timeframe;
    use std::sync::{Arc, Mutex};
    let mut screen = Clicker::new(vec2(1030., 740.));
    let store = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
    let mut picker =
        IndicatorPicker::new(store, PickerPlace::Chart, Id::unique("picker-intervals"));
    let mut targets = destinations();
    let group = [chart(1), chart(2), chart(3)];
    picker.open();
    let mut show = |ui: &mut egui::Ui| {
        assert!(show_selected(&mut picker, ui.ctx(), &mut targets, &group).is_none());
    };
    for _ in 0..5 {
        screen.frame(Vec::new(), &mut show);
    }
    screen.click_text("Current only", &mut show);
    screen.click_text("Layout & timeframes", &mut show);
    for _ in 0..4 {
        screen.frame(Vec::new(), &mut show);
    }
    screen.click("Whole layout", &mut show);
    assert_eq!(screen.chosen("Whole layout"), Some(true));
    for tf in ["15m", "1h", "1D"] {
        screen.click_text(tf, &mut show);
        assert_eq!(screen.chosen(tf), Some(true));
    }
    screen.save("indicator-picker-layout-intervals", &mut show);
    screen.click_text("Apply", &mut show);
    for _ in 0..5 {
        screen.frame(Vec::new(), &mut show);
    }
    screen.save("indicator-picker-whole-layout", &mut show);
    screen.click_text("Whole layout", &mut show);
    for _ in 0..4 {
        screen.frame(Vec::new(), &mut show);
    }
    screen.click("Whole layout", &mut show);
    screen.click_text("5m", &mut show);
    screen.press_key(egui::Key::Escape, &mut show);
    assert!(picker.is_open());
    assert!(targets.whole_layout);
    assert_eq!(targets.selected(), [1, 2, 3]);
    assert_eq!(
        targets.intervals,
        Intervals::Only([Timeframe::MINUTE_15, Timeframe::HOUR_1, Timeframe::DAY_1].into())
    );
}

#[test]
fn groups_and_exact_choices_can_be_replaced_in_a_small_translated_dialog() {
    use crate::i18n::{Locale, tr, with_locale};
    use crate::model::{VisibilityRow, indicators::intervals::Intervals};
    use crate::ui::{render_tests::Clicker, theme};
    use local_charts_market_core::Timeframe;
    let _restore = theme::RestoreDefaultTheme;
    with_locale(Locale::PSEUDO, || {
        let mut screen = Clicker::new(egui::vec2(548., 584.));
        theme::apply(&screen.context(), theme::AppTheme::Light);
        let mut target = Destinations::new(Selection::new(Vec::new(), 1_u64));
        let mut draw = |ui: &mut egui::Ui| {
            if !target.choosing_intervals(ui.ctx()) {
                ui.horizontal(|ui| target.picker_buttons(ui));
            }
        };
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut draw);
        }
        screen.click_text(tr!("Layout & timeframes"), &mut draw);
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut draw);
        }
        screen.save("indicator-small-light", &mut draw);
        screen.click_text(tr!("Groups"), &mut draw);
        let hours = VisibilityRow::Hours.label();
        screen.click(hours, &mut draw);
        assert_eq!(screen.chosen(hours), Some(false));
        screen.save("indicator-groups-light", &mut draw);
        screen.click_text(tr!("Apply"), &mut draw);
        assert!(!target.intervals.shows(Some(Timeframe::HOUR_4)));
        assert!(target.intervals.shows(Some(Timeframe::MINUTE_15)));
        let mut draw = |ui: &mut egui::Ui| {
            if !target.choosing_intervals(ui.ctx()) {
                ui.horizontal(|ui| target.picker_buttons(ui));
            }
        };
        screen.click_text(tr!("Layout & timeframes"), &mut draw);
        for _ in 0..5 {
            screen.frame(Vec::new(), &mut draw);
        }
        screen.click_text(tr!("All timeframes"), &mut draw);
        screen.click_text("15m", &mut draw);
        assert_eq!(screen.chosen("15m"), Some(true));
        screen.click_text("15m", &mut draw);
        screen.click_text(tr!("Apply"), &mut draw);
        assert_eq!(target.intervals, Intervals::default());
    });
}
