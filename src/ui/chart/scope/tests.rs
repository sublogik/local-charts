use super::*;
use crate::ui::render_tests::Clicker;

fn choices() -> Vec<Choice> {
    [(16, "MES", "1m"), (21, "MES", "15m"), (8, "SPY", "1D")]
        .into_iter()
        .enumerate()
        .map(|(i, (id, symbol, interval))| Choice {
            market: None,
            id,
            index: i + 1,
            symbol: symbol.into(),
            interval: interval.into(),
            detail: String::new(),
        })
        .collect()
}

#[test]
fn chart_selection_preserves_identity_and_an_already_edited_source() {
    let mut picker = Selection::new(choices(), 21).keep_current();
    picker.select_all();
    picker.set_selected(8, false);
    picker.set_selected(21, false);
    picker.set_selected(1234, true);
    assert_eq!(picker.selected(), [16, 21]);
    picker.pick(Pick::None);
    assert_eq!(picker.selected(), [21]);
    assert!(picker.contains(21));
    let mut absent = Selection::new(choices(), 404);
    assert!(absent.is_empty());
    absent.set_selected(8, true);
    assert_eq!(absent.selected(), [8]);
}

#[test]
fn an_instance_in_a_chart_is_a_destination_of_its_own() {
    let instance = |id| Choice {
        market: None,
        id: (16_u64, id),
        index: 1,
        symbol: "MES".into(),
        interval: "1m".into(),
        detail: format!("EMA {id}"),
    };
    let mut picker = Selection::new(vec![instance(8), instance(21)], (16, 8));
    picker.set_selected((16, 21), true);
    picker.set_selected((16, 8), false);
    assert_eq!(picker.selected(), [(16, 21)]);
}

#[test]
fn a_destructive_confirmation_requires_a_positive_selection() {
    let mut picker = Selection::new(choices(), 21);
    let mut clicker = Clicker::new(vec2(600., 520.));
    let mut result = None;
    let mut show = |ui: &mut Ui| {
        if result.is_none() {
            result = picker.dialog(
                ui.ctx(),
                Id::unique("choose"),
                "Indicators",
                "",
                "Clear",
                true,
            );
        }
    };
    for _ in 0..4 {
        clicker.frame(vec![], &mut show);
    }
    clicker.click_text("All", &mut show);
    clicker.click_text("None", &mut show);
    clicker.click_text("Clear", &mut show);
    clicker.click_text("SPY", &mut show);
    clicker.click_text("Clear", &mut show);
    assert_eq!(result, Some(true));
    assert_eq!(picker.selected(), [8]);
}

fn grid() -> Selection {
    use local_charts_market_core::DataSource::{Ibkr, Yahoo};
    let chart = |index: usize, source, symbol: &str, interval: Timeframe| Choice {
        id: index as u64 + 10,
        index,
        market: Some((InstrumentId::new(source, symbol), interval)),
        symbol: symbol.to_owned(),
        interval: interval.label(),
        detail: source.display_name().to_owned(),
    };
    Selection::new(
        vec![
            chart(1, Ibkr, "NVDA", Timeframe::MINUTE_5),
            chart(2, Yahoo, "NVDA", Timeframe::MINUTE_15),
            chart(3, Ibkr, "SPY", Timeframe::MINUTE_15),
            chart(4, Ibkr, "NVDA", Timeframe::DAY_1),
            chart(5, Yahoo, "AMD", Timeframe::MINUTE_5),
            chart(6, Ibkr, "QCOM", Timeframe::DAY_1),
            chart(7, Yahoo, "GOOGL", Timeframe::MINUTE_5),
            chart(8, Ibkr, "AAPL", Timeframe::MINUTE_15),
        ],
        11,
    )
}

#[test]
fn ranges_preserve_direction_and_an_edited_source() {
    let mut picker = grid().keep_current();
    picker.toggle(5, false);
    picker.toggle(2, true);
    assert_eq!(picker.selected(), [11, 13, 14, 15, 16]);
    picker.toggle(3, false);
    picker.toggle(6, true);
    assert_eq!(picker.selected(), [11, 13]);
    picker.invert();
    assert_eq!(picker.selected(), [11, 12, 14, 15, 16, 17, 18]);
    picker.toggle(4, true);
    assert_eq!(picker.selected(), [11, 12, 14, 16, 17, 18]);
}

#[test]
fn group_keys_distinguish_the_same_ticker_on_different_feeds() {
    use super::groups::By;
    let mut picker = grid();
    let groups = picker.groups();
    let group = |by| groups.iter().find(|g| g.by == by).unwrap();
    picker.select_group(group(By::Market));
    assert_eq!(picker.selected(), [11, 14]);
    picker.select_group(group(By::Interval));
    assert_eq!(picker.selected(), [11, 15, 17]);
    picker.select_group(group(By::Feed));
    assert_eq!(picker.selected(), [11, 13, 14, 16, 18]);
    let mut picker = picker.keep_current();
    picker.select_group(
        groups
            .iter()
            .find(|g| g.by == By::Feed && g.members.contains(&1))
            .unwrap(),
    );
    assert_eq!(picker.selected(), [11, 12, 15, 17]);
}

#[test]
fn picking_a_group_does_not_confirm_the_operation() {
    let mut picker = grid();
    let mut clicker = Clicker::new(vec2(680., 640.));
    let mut result = None;
    let mut show = |ui: &mut Ui| {
        if result.is_none() {
            result = picker.dialog(
                ui.ctx(),
                Id::unique("select-group"),
                "Clear indicators",
                "",
                "Clear",
                true,
            );
        }
    };
    for _ in 0..4 {
        clicker.frame(vec![], &mut show);
    }
    clicker.click("Select a group", &mut show);
    clicker.save("chart-scope-groups", &mut show);
    clicker.click_text("NVDA · Interactive Brokers", &mut show);
    clicker.save("chart-scope-selected", &mut show);
    assert_eq!(result, None);
    assert_eq!(picker.selected(), [11, 14]);
}

#[test]
fn focused_chart_list_handles_select_all_and_inverts_without_confirming() {
    let mut picker = grid();
    let mut clicker = Clicker::new(vec2(680., 640.));
    let mut result = None;
    let mut show = |ui: &mut Ui| {
        if result.is_none() {
            result = picker.dialog(
                ui.ctx(),
                Id::unique("focus-group"),
                "Clear indicators",
                "",
                "Clear",
                true,
            );
        }
    };
    for _ in 0..4 {
        clicker.frame(vec![], &mut show);
    }
    clicker.click_text("AMD", &mut show);
    for pressed in [true, false] {
        clicker.frame(
            vec![egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            &mut show,
        );
    }
    clicker.click("Select a group", &mut show);
    clicker.click_text("Invert selection", &mut show);
    clicker.click_text("Clear", &mut show);
    assert_eq!(result, None);
    assert!(picker.is_empty());
}

#[test]
#[ignore = "writes a gallery of synthetic narrow chart lists"]
fn gallery_of_small_chooser() {
    use crate::i18n::{Locale, with_locale};
    for tag in ["de", "es", "zh", "en"] {
        with_locale(Locale::from_tag(tag).unwrap(), || {
            let mut picker = grid();
            let mut clicker = Clicker::new(vec2(412., 366.));
            let mut show = |ui: &mut Ui| {
                picker.dialog(
                    ui.ctx(),
                    Id::unique("pick"),
                    "Indicators",
                    "Apply to the charts selected in this tab.",
                    "Apply",
                    false,
                );
            };
            for _ in 0..4 {
                clicker.frame(vec![], &mut show);
            }
            clicker.save(&format!("chart-scope-narrow-{tag}"), &mut show);
        });
    }
}
