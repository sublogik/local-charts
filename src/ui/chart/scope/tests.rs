use super::*;
use crate::ui::render_tests::Clicker;

fn choices() -> Vec<Choice> {
    [(16, "MES", "1m"), (21, "MES", "15m"), (8, "SPY", "1D")]
        .into_iter()
        .enumerate()
        .map(|(i, (id, symbol, interval))| Choice {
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
