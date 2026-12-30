//! Follow focus as well as selection. The focused action owns Enter.
use super::*;

#[test]
fn tabbing_to_a_layout_previews_it_and_enter_opens_it() {
    let mut tab = library();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let mut screen = switcher(&mut tab);
    for _ in 0..16 {
        screen.press_key(Key::Tab, &mut draw(&mut tab));
        if screen.words().iter().any(|word| word == "DEMO") {
            break;
        }
    }
    assert!(screen.words().iter().any(|word| word == "DEMO"));
    screen.press_key(Key::Space, &mut draw(&mut tab));
    assert!(tab.layout.pending.is_none());
    assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert_eq!(tab.layout.pending, Some(PendingLayout::Open(42)));
}

#[test]
fn enter_after_a_pointer_preview_uses_the_same_explicit_open_command() {
    let mut tab = library();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let mut screen = switcher(&mut tab);
    screen.click_text("Swing", &mut draw(&mut tab));
    assert!(tab.layout.pending.is_none());
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert_eq!(tab.layout.pending, Some(PendingLayout::Open(42)));
}

#[test]
fn a_focused_header_button_keeps_enter() {
    let mut tab = library();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    screen.press_key(Key::Tab, &mut draw(&mut tab));
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert_eq!(tab.layout.pending, Some(PendingLayout::New));
}

#[test]
fn a_missing_layout_during_the_unsaved_question_never_discards_this_tab() {
    let mut tab = library();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert_eq!(tab.layout.pending, Some(PendingLayout::Open(42)));
    let stored = tab.load_saved_views();
    tab.store
        .lock()
        .unwrap()
        .replace_saved_views(&stored[..1])
        .unwrap();
    screen.click_text("Don’t Save", &mut draw(&mut tab));
    assert!(tab.layout.error.is_some());
    assert!(tab.layout.pending.is_none());
    assert!(tab.is_dirty());
    assert_eq!(tab.shared_timeframe, Timeframe::HOUR_1);
    assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    assert_eq!(tab.load_saved_views(), stored[..1]);
}
