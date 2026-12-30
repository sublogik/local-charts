//! Two tabs can edit the same library while a selection or question is open.
use super::*;

#[test]
fn another_writer_renaming_the_selection_does_not_lose_their_edit() {
    let mut tab = library();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::F2, &mut draw(&mut tab));
    let mut stored = tab.load_saved_views();
    stored[0].name = "Other tab".into();
    tab.store
        .lock()
        .unwrap()
        .replace_saved_views(&stored)
        .unwrap();
    replace_name(&mut screen, &mut tab, "Old tab");
    assert_eq!(tab.load_saved_views(), stored);
    assert_eq!(tab.layout.active_view_name(), Some("Other tab"));
    assert!(tab.layout.error.is_some());
}

#[test]
fn a_removed_selection_cannot_redirect_keyboard_actions_to_a_different_row() {
    let mut tab = library();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    let mut rows = tab.load_saved_views();
    rows[1].id = 23;
    tab.store
        .lock()
        .unwrap()
        .replace_saved_views(&rows)
        .unwrap();
    for key in [Key::Enter, Key::F2, Key::Delete] {
        screen.press_key(key, &mut draw(&mut tab));
        assert!(tab.layout.deleting.is_none());
        assert!(tab.layout.prompt.is_none());
        assert!(tab.layout.pending.is_none());
        assert_eq!(tab.layout.active_view_id(), Some(rows[0].id));
        assert_eq!(tab.load_saved_views(), rows);
    }
}

#[test]
fn deleting_the_open_row_keeps_the_tab_and_returns_to_a_usable_library() {
    let mut tab = library();
    let other = tab.load_saved_views().pop().unwrap();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let mut screen = switcher(&mut tab);
    screen.click_text("Delete", &mut draw(&mut tab));
    screen.click_top_text("Delete", &mut draw(&mut tab));
    assert_eq!(tab.layout.active_view_id(), None);
    assert_eq!(tab.shared_timeframe, Timeframe::HOUR_1);
    assert!(tab.is_dirty());
    assert_eq!(tab.load_saved_views(), [other]);
    // An intentional delete should show the remaining layout, without opening it.
    assert!(screen.words().iter().any(|w| w.contains("DEMO")));
    assert!(tab.layout.pending.is_none());
}

#[test]
fn a_drawing_added_after_the_question_blocks_deletion_too() {
    use crate::model::drawings::synced::{FIRST_ID, Scope};
    use crate::workspace::test_support::rectangle;
    let mut tab = library();
    let before = tab.load_saved_views();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    screen.press_key(Key::Delete, &mut draw(&mut tab));
    let drawing = SyncedDrawing {
        id: FIRST_ID,
        scope: Scope::Layout(42),
        z: 1,
        market: InstrumentId::new(DataSource::Yahoo, "DEMO").key(),
        drawing: rectangle(FIRST_ID, 10),
    };
    tab.store
        .lock()
        .unwrap()
        .put_synced_drawings(std::slice::from_ref(&drawing))
        .unwrap();
    screen.click_top_text("Delete", &mut draw(&mut tab));
    assert!(tab.layout.error.is_some());
    assert_eq!(tab.load_saved_views(), before);
    assert_eq!(
        tab.store.lock().unwrap().synced_drawings().unwrap(),
        [drawing]
    );
}

#[test]
fn changing_an_unreadable_library_never_drops_another_row() {
    let mut tab = library();
    let before = tab.load_saved_views();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    screen.press_key(Key::F2, &mut draw(&mut tab));
    tab.store
        .lock()
        .unwrap()
        .raw_connection()
        .execute("UPDATE saved_view SET payload = '{}' WHERE id <> '42'", [])
        .unwrap();
    replace_name(&mut screen, &mut tab, "Edited");
    assert!(tab.layout.error.is_some());
    let store = tab.store.lock().unwrap();
    assert!(store.has_saved_view(before[0].id).unwrap());
    assert_eq!(store.saved_view(42), Some(before[1].clone()));
}

#[test]
fn save_and_autosave_in_the_header_stay_with_the_open_tab() {
    let mut tab = library();
    let mut expected = tab.load_saved_views();
    let mut screen = switcher(&mut tab);
    screen.click_text("Swing", &mut draw(&mut tab));
    screen.click_text("Autosave", &mut draw(&mut tab));
    expected[0].autosave = Some(true);
    assert_eq!(tab.load_saved_views(), expected);
    tab.shared_timeframe = Timeframe::HOUR_1;
    screen.click_text("Save layout", &mut draw(&mut tab));
    let after = tab.load_saved_views();
    assert_eq!(after[0].timeframe, Timeframe::HOUR_1);
    assert_eq!(after[1], expected[1]);
    assert!(!tab.layout.is_prompting());
    assert!(!tab.is_dirty());
}

#[test]
fn the_open_button_uses_the_selected_row_in_a_long_scrolling_library() {
    let mut tab = library();
    let mut rows = tab.load_saved_views();
    for i in 100..150 {
        rows.push(tab.build_view(i, format!("Desk {i}"), 0, None, None));
    }
    tab.store
        .lock()
        .unwrap()
        .replace_saved_views(&rows)
        .unwrap();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowUp, &mut draw(&mut tab));
    screen.click_text("Desk 148", &mut draw(&mut tab));
    assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    screen.click_text("Open layout", &mut draw(&mut tab));
    assert_eq!(tab.layout.active_view_id(), Some(148));
    assert!(!tab.layout.is_prompting());
}

#[test]
fn tabbing_through_the_copy_controls_does_not_throw_away_the_typed_name() {
    let mut tab = library();
    let before = tab.load_saved_views();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    screen.click_text("Make a copy", &mut draw(&mut tab));
    assert!(screen.context().text_edit_focused());
    screen.frame(vec![egui::Event::Text("Draft".into())], &mut draw(&mut tab));
    screen.frame(vec![], &mut draw(&mut tab));
    assert!(screen.words().iter().any(|w| w == "Draft"));
    for step in 1..=12 {
        screen.press_key(Key::Tab, &mut draw(&mut tab));
        let words = screen.words();
        assert!(words.iter().any(|w| w == "Draft"), "Tab {step}: {words:?}");
    }
    assert_eq!(tab.load_saved_views(), before);
    screen.click_text("Save copy", &mut draw(&mut tab));
    let copied = tab.load_saved_views();
    assert_eq!(copied.len(), 3);
    assert_eq!(copied[2].name, "Draft");
    assert_eq!(copied[2].charts, before[1].charts);
}
