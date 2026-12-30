use super::*;
use crate::ui::render_tests::Clicker;
use eframe::egui::{self, vec2};
use local_charts_pine::compiler::program::InputValue;

fn new_editor() -> Editor {
    Editor::new(
        Ok(Book::default()),
        IndicatorPresets::default(),
        false,
        Timeframe::DAY_1,
        None,
        None,
    )
}

#[test]
fn choosing_an_unnamed_edit_and_saving_a_copy_generate_distinct_names() {
    let mut editor = new_editor();
    editor.draft = Starter::Momentum.studies(Timeframe::DAY_1);
    let Some(Action::Write {
        book,
        select,
        close: true,
    }) = editor.write(SaveMode::Choose)
    else {
        panic!()
    };
    assert_eq!(book.preferred, select);
    let first = book.entries[0].name.clone();
    assert!(!first.trim().is_empty());
    editor.committed(*book, select);
    let Some(Action::Write { book, .. }) = editor.write(SaveMode::New) else {
        panic!()
    };
    assert_eq!(book.entries.len(), 2);
    assert_eq!(book.entries[0].name, first);
    assert_ne!(book.entries[1].name, first);
    assert_eq!(book.next_name(&"ญ".repeat(48)).chars().count(), 48);
}

#[test]
fn save_update_duplicate_default_skip_delete_and_cancel_leave_the_starting_point_available() {
    let mut editor = new_editor();
    assert!(matches!(editor.close(), Some(Action::Cancel)));
    editor.pick(Some(Choice::Preset(Starter::Momentum)));
    editor.name = "Pulse".into();
    let Some(Action::Write {
        book,
        select,
        close: false,
    }) = editor.write(SaveMode::New)
    else {
        panic!()
    };
    editor.committed(*book, select);
    let Some(Choice::Saved(first)) = select else {
        panic!()
    };
    editor.name = "Follow".into();
    let Some(Action::Write {
        book,
        select,
        close: false,
    }) = editor.write(SaveMode::New)
    else {
        panic!()
    };
    editor.committed(*book, select);
    let Some(Choice::Saved(second)) = select else {
        panic!()
    };
    assert_ne!(first, second);
    assert_eq!(editor.book.entries.len(), 2);
    editor.draft.scripts.remove(0);
    assert!(editor.close().is_none());
    assert!(matches!(editor.confirm, Some(Confirm::Close)));
    editor.close();
    let Some(Action::Write {
        book,
        select,
        close: false,
    }) = editor.write(SaveMode::Update(second))
    else {
        panic!()
    };
    editor.committed(*book, select);
    let Some(Action::Write {
        book,
        select,
        close: true,
    }) = editor.write(SaveMode::Choose)
    else {
        panic!()
    };
    assert_eq!(book.preferred, Some(Choice::Saved(second)));
    editor.committed(*book, select);
    assert_eq!(editor.draft.scripts.len(), 1);
    editor.confirm = Some(Confirm::Delete(second));
    let Some(Action::Write { book, select, .. }) = editor.confirmed() else {
        panic!()
    };
    editor.committed(*book, select);
    assert_eq!(editor.book.entries[0].studies.scripts.len(), 2);
    assert_eq!(editor.selected, Some(Choice::Preset(Starter::Price)));
}

#[test]
fn desktop_and_compact_editors_allow_adding_and_tuning_rsi_before_login() {
    for width in [1190.0, 530.0] {
        let mut editor = new_editor();
        let mut screen = Clicker::new(vec2(width, 715.0));
        let mut draw = |ui: &mut egui::Ui| {
            editor.show(ui.ctx());
        };
        for _ in 0..5 {
            screen.frame(vec![], &mut draw);
        }
        screen.click_text("RSI + MACD", &mut draw);
        for _ in 0..4 {
            screen.frame(vec![], &mut draw);
        }
        screen.save(&format!("study-list-{width}"), &mut draw);
        screen.click_text("RSI", &mut draw);
        for _ in 0..4 {
            screen.frame(vec![], &mut draw);
        }
        screen.save(&format!("study-inputs-{width}"), &mut draw);
        assert_eq!(editor.active, Some(Study::Script(0)));
        editor
            .edits
            .as_mut()
            .unwrap()
            .edit_for_test("length", InputValue::Int(8));
        let mut draw = |ui: &mut egui::Ui| {
            editor.show(ui.ctx());
        };
        screen.frame(vec![], &mut draw);
        screen.click_text("Style", &mut draw);
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.save(&format!("study-style-{width}"), &mut draw);
        screen.click_text("Visibility", &mut draw);
        screen.click_text("15m", &mut draw);
        screen.click_text("1h", &mut draw);
        assert!(!screen.words().iter().any(|text| text == "Whole layout"));
        let script = &editor.draft.scripts[0];
        assert_eq!(script.link(), None);
        assert!(
            script.shows_on(Some(Timeframe::MINUTE_15)) && script.shows_on(Some(Timeframe::HOUR_1))
        );
        assert!(!script.shows_on(Some(Timeframe::DAY_1)));
        assert!(editor.dirty());
    }
}

#[test]
fn picking_a_different_template_does_not_drop_unsaved_changes_or_apply_without_consent() {
    let mut e = new_editor();
    e.draft = Starter::Momentum.studies(Timeframe::DAY_1);
    e.pick(Some(Choice::Preset(Starter::Kullamagi)));
    assert!(matches!(e.confirm, Some(Confirm::Change(_))));
    assert_eq!(e.draft.count(), 2);
    assert!(e.book.entries.is_empty());
    e.confirmed();
    assert_eq!(e.selected, Some(Choice::Preset(Starter::Kullamagi)));
}

#[test]
fn applying_a_template_names_the_selected_charts_and_requires_confirmation_for_group_replacement() {
    use crate::ui::chart::scope::Choice as Destination;
    let mut editor = new_editor();
    let choices = (1..=3)
        .map(|index| Destination {
            market: None,
            id: index as u64,
            index,
            symbol: "AMD".to_owned(),
            interval: "1D".to_owned(),
            detail: String::new(),
        })
        .collect();
    let mut selection = Selection::new(choices, 1);
    editor.destinations = Some(Destinations::new(selection.clone()));
    let Some(Action::Apply(_, ids)) = editor.request_apply() else {
        panic!()
    };
    assert_eq!(ids, [1]);
    editor.pending = vec![1];
    assert!(editor.request_apply().is_none());
    assert!(matches!(
        editor.confirm,
        Some(Confirm::Replace { pending: true })
    ));
    assert!(editor.close().is_none());
    selection.select_all();
    selection.set_selected(1, false);
    editor.destinations = Some(Destinations::new(selection));
    assert!(editor.request_apply().is_none());
    assert!(matches!(
        editor.confirm,
        Some(Confirm::Replace { pending: false })
    ));
    let Some(Action::Apply(_, ids)) = editor.confirmed() else {
        panic!()
    };
    assert_eq!(ids, [2, 3]);
}

#[test]
fn indicator_templates_choose_destination_charts_in_compact_and_desktop_footers() {
    use crate::ui::chart::scope::Choice as Destination;
    for width in [1100.0, 490.0] {
        let mut editor = new_editor();
        editor.current = Some(Studies::default());
        let choices = (1..=3)
            .map(|index| Destination {
                market: None,
                id: index as u64,
                index,
                symbol: "AMD".to_owned(),
                interval: "15m".to_owned(),
                detail: String::new(),
            })
            .collect();
        editor.destinations = Some(Destinations::new(Selection::new(choices, 1)));
        let mut screen = Clicker::new(vec2(width, 700.0));
        let mut draw = |ui: &mut egui::Ui| {
            assert!(editor.show(ui.ctx()).is_none());
        };
        for _ in 0..4 {
            screen.frame(Vec::new(), &mut draw);
        }
        screen.save(&format!("study-destinations-{width}"), &mut draw);
        screen.click_text("Charts (1/3)", &mut draw);
        for _ in 0..3 {
            screen.frame(Vec::new(), &mut draw);
        }
        screen.click_top_text("All", &mut draw);
        screen.click_text("Apply", &mut draw);
        for _ in 0..3 {
            screen.frame(Vec::new(), &mut draw);
        }
        assert!(screen.words().iter().any(|text| text == "Charts (3/3)"));
        screen.click_text("Apply", &mut draw);
        assert!(matches!(
            editor.confirm,
            Some(Confirm::Replace { pending: false })
        ));
    }
}

#[test]
fn copying_a_study_to_selected_templates_requires_review_and_keeps_other_unsaved_edits() {
    let mut editor = new_editor();
    let set = Starter::Momentum.studies(Timeframe::DAY_1);
    let first = editor.book.save(None, "Momentum", set.clone()).unwrap();
    editor
        .book
        .save(None, "Breakouts", Studies::default())
        .unwrap();
    editor.book.save(None, "Swing", set.clone()).unwrap();
    let mut matching = set;
    matching.scripts[0].visible = !matching.scripts[0].visible;
    editor
        .book
        .save(None, "Already matches", matching.clone())
        .unwrap();
    editor.load(Some(Choice::Saved(first)));
    editor.draft.scripts[0].visible = matching.scripts[0].visible;
    let original_second = editor.draft.scripts[1].visible;
    editor.draft.scripts[1].visible = !original_second;
    editor.open_details(Study::Script(0));
    let before = editor.book.clone();

    let mut screen = Clicker::new(vec2(1160., 730.));
    let mut action = None;
    let mut draw = |ui: &mut egui::Ui| {
        if action.is_none() {
            action = editor.show(ui.ctx());
        }
    };
    for _ in 0..5 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text("Copy to templates…", &mut draw);
    // A blank selection cannot accept, even if the source was a saved set.
    screen.click_text("Review changes", &mut draw);
    screen.click_text("Momentum", &mut draw);
    screen.click_text("Breakouts", &mut draw);
    screen.click_text("Review changes", &mut draw);
    screen.click_text("Back", &mut draw);
    screen.save("study-copy-choose", &mut draw);
    screen.click_text("Review changes", &mut draw);
    screen.save("study-copy-review", &mut draw);
    screen.click_text("Copy", &mut draw);
    let Some(Action::Write {
        book,
        select: None,
        close: false,
    }) = action
    else {
        panic!("a reviewed copy only writes the selected templates");
    };
    assert_eq!(editor.book, before);
    assert_eq!(book.entries[0].studies, matching);
    assert_eq!(book.entries[1].studies.scripts, matching.scripts[..1]);
    assert_eq!(book.entries[2..], before.entries[2..]);
    editor.committed(*book, None);
    assert!(editor.dirty());
    editor.draft.scripts[1].visible = original_second;
    assert!(!editor.dirty());
}

#[test]
fn dismissing_the_template_copy_or_acknowledging_an_exact_match_writes_nothing() {
    let mut editor = new_editor();
    editor.draft = Starter::Momentum.studies(Timeframe::DAY_1);
    editor
        .book
        .save(None, "Momentum", editor.draft.clone())
        .unwrap();
    let before = editor.book.clone();
    for (matches, button) in [(true, "Done"), (false, "Cancel")] {
        if !matches {
            editor.draft.scripts[0].visible = !editor.draft.scripts[0].visible;
        }
        editor.start_copy(Study::Script(0));
        let mut screen = Clicker::new(vec2(540., 630.));
        let mut draw = |ui: &mut egui::Ui| {
            assert!(editor.show(ui.ctx()).is_none());
        };
        for _ in 0..4 {
            screen.frame(vec![], &mut draw);
        }
        if !matches {
            screen.click_text("All", &mut draw);
        }
        screen.click_text(button, &mut draw);
        assert!(editor.copying.is_none());
        assert_eq!(editor.book, before);
    }
    editor.read_only = true;
    editor.start_copy(Study::Script(0));
    assert!(editor.copying.is_none());
}

#[test]
fn resetting_a_focused_script_input_keeps_it_reset() {
    let mut editor = new_editor();
    let mut screen = Clicker::new(vec2(1190.0, 715.0));
    let mut draw = |ui: &mut egui::Ui| {
        editor.show(ui.ctx());
    };
    for _ in 0..4 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text("RSI + MACD", &mut draw);
    for _ in 0..3 {
        screen.frame(vec![], &mut draw);
    }
    screen.click_text("RSI", &mut draw);
    for _ in 0..4 {
        screen.frame(vec![], &mut draw);
    }
    // Click the default length field ("14"), select all, and type "30" without blurring.
    screen.click_text("14", &mut draw);
    screen.frame(
        vec![
            egui::Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers {
                    command: true,
                    ..Default::default()
                },
            },
            egui::Event::Text("30".to_owned()),
        ],
        &mut draw,
    );
    screen.frame(vec![], &mut draw);
    // Click Reset directly while the field still holds focus.
    screen.click_text("Reset", &mut draw);
    screen.frame(vec![], &mut draw);
    assert!(
        editor.draft.scripts[0].inputs.is_empty(),
        "Reset must not restore focused input edits: {:?}",
        editor.draft.scripts[0].inputs
    );
}
