use super::*;
use crate::ui::render_tests::Clicker;
use eframe::egui::{self, vec2};
use local_charts_pine::compiler::program::InputValue;

fn new_editor() -> Editor {
    Editor::new(Ok(Book::default()), false, Timeframe::DAY_1, None, false)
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
