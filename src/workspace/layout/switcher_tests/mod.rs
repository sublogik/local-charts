//! Drive the actual layout shortcut and chart toolbar against a private in-memory library.
mod gallery;
mod navigation;
mod safety;
use super::*;
use crate::model::chart::ib_desk::{CandlePreset, stock_chart};
use crate::ui::render_tests::Clicker;
use crate::workspace::test_support::empty_workspace;
use egui::{Key, Ui, vec2};

fn library() -> ChartWorkspace {
    let mut tab = empty_workspace(8);
    assert!(tab.save_named("Morning".into(), None));
    let mut other = tab.build_view(42, "Swing".into(), 1, None, None);
    other.charts.push(stock_chart(
        7,
        DataSource::Yahoo,
        "DEMO",
        Timeframe::MINUTE_15,
        120,
        CandlePreset::Classic,
    ));
    other.columns = None;
    tab.insert_view(other).unwrap();
    tab
}

fn draw(tab: &mut ChartWorkspace) -> impl FnMut(&mut Ui) {
    |ui| {
        let ctx = ui.ctx().clone();
        tab.handle_keyboard(ui);
        let bar = egui::Rect::from_min_size(ui.max_rect().min, vec2(ui.available_width(), 44.));
        tab.show_toolbar(
            &mut ui.new_child(egui::UiBuilder::new().max_rect(bar)),
            &ctx,
        );
    }
}

fn switcher(tab: &mut ChartWorkspace) -> Clicker {
    let mut screen = Clicker::new(vec2(960., 620.));
    screen.frame(vec![], &mut draw(tab));
    screen.press_key(Key::Period, &mut draw(tab));
    for _ in 0..3 {
        screen.frame(vec![], &mut draw(tab));
    }
    assert!(screen.words().iter().any(|word| word == "Swing"));
    screen
}

#[test]
fn arrows_preview_saved_charts_without_opening_and_enter_respects_edits() {
    let mut tab = library();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let before = tab.load_saved_views();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    let words = screen.words();
    assert!(words.iter().any(|word| word.contains("DEMO")), "{words:?}");
    assert!(words.iter().any(|word| word.contains("15m")), "{words:?}");
    assert_eq!(tab.load_saved_views(), before);
    assert!(tab.charts.is_empty());
    assert!(tab.layout.pending.is_none());
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert_eq!(tab.layout.pending, Some(PendingLayout::Open(42)));
    screen.press_key(Key::Escape, &mut draw(&mut tab));
    assert!(tab.layout.pending.is_none());
    assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    assert!(tab.is_dirty());
    assert_eq!(tab.load_saved_views(), before);
}

#[test]
fn a_row_click_only_previews_and_delete_requires_an_explicit_confirmation() {
    let mut tab = library();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let before = tab.load_saved_views();
    let mut screen = switcher(&mut tab);
    screen.click_text("Swing", &mut draw(&mut tab));
    assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    assert!(tab.layout.pending.is_none());
    screen.press_key(Key::Delete, &mut draw(&mut tab));
    assert!(screen.words().iter().any(|word| word == "Cancel"));
    assert_eq!(tab.load_saved_views(), before);
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert_eq!(tab.load_saved_views(), before);
    screen.press_key(Key::Delete, &mut draw(&mut tab));
    screen.click_top_text("Delete", &mut draw(&mut tab));
    assert_eq!(tab.load_saved_views(), before[..1]);
    assert!(screen.words().iter().any(|w| w == "Current layout"));
}

fn replace_name(screen: &mut Clicker, tab: &mut ChartWorkspace, name: &str) {
    use crate::ui::kit::focus::testing::key;
    assert!(screen.context().text_edit_focused());
    screen.frame(vec![key(Key::A, egui::Modifiers::COMMAND)], &mut draw(tab));
    screen.frame(vec![egui::Event::Text(name.into())], &mut draw(tab));
    screen.press_key(Key::Enter, &mut draw(tab));
}

#[test]
fn rename_changes_only_the_selected_saved_row_even_if_it_moves() {
    let mut tab = library();
    let mut expected = tab.load_saved_views();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    screen.press_key(Key::F2, &mut draw(&mut tab));
    replace_name(&mut screen, &mut tab, "   ");
    assert_eq!(tab.load_saved_views(), expected);
    expected.reverse();
    tab.store
        .lock()
        .unwrap()
        .replace_saved_views(&expected)
        .unwrap();
    screen.frame(vec![], &mut draw(&mut tab));
    replace_name(&mut screen, &mut tab, "  Afternoon  ");
    expected[0].name = "Afternoon".into();
    assert_eq!(tab.load_saved_views(), expected);
    assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    assert!(!tab.is_dirty());
}

#[test]
fn delete_cannot_remove_a_layout_changed_while_confirming() {
    let mut tab = library();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    screen.press_key(Key::Delete, &mut draw(&mut tab));
    assert!(screen.words().iter().any(|word| word == "Cancel"));
    let mut changed = tab.load_saved_views();
    changed[1].charts[0].symbol = "OTHER".into();
    tab.store
        .lock()
        .unwrap()
        .replace_saved_views(&changed)
        .unwrap();
    screen.click_top_text("Delete", &mut draw(&mut tab));
    assert_eq!(tab.load_saved_views(), changed);
}

#[test]
fn copying_an_inactive_layout_preserves_its_grid_and_forks_its_shared_drawings() {
    use crate::model::drawings::synced::{FIRST_ID, Scope};
    use crate::workspace::test_support::rectangle;
    let mut tab = library();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let before = tab.load_saved_views();
    let row = SyncedDrawing {
        id: FIRST_ID,
        scope: Scope::Layout(42),
        market: InstrumentId::new(DataSource::Yahoo, "DEMO").key(),
        z: 1,
        drawing: rectangle(FIRST_ID, 10),
    };
    tab.store
        .lock()
        .unwrap()
        .put_synced_drawings(&[row])
        .unwrap();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    screen.click_text("Make a copy", &mut draw(&mut tab));
    assert!(screen.words().iter().any(|word| word.contains("DEMO")));
    replace_name(&mut screen, &mut tab, "Study");
    let after = tab.load_saved_views();
    assert_eq!(after.len(), 3);
    assert_eq!(after[..2], before);
    let copy = &after[2];
    assert_eq!(copy.name, "Study");
    assert_ne!(copy.id, 42);
    assert_eq!(copy.charts, before[1].charts);
    assert_eq!(copy.columns, before[1].columns);
    assert_eq!(copy.sync, before[1].sync);
    let rows = tab.store.lock().unwrap().synced_drawings().unwrap();
    assert_eq!(rows.len(), 2);
    let cloned = rows
        .iter()
        .find(|d| d.scope == Scope::Layout(copy.id))
        .unwrap();
    assert_ne!(cloned.id, FIRST_ID);
    assert!(cloned.is_sound());
    assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    assert!(tab.is_dirty());
}

#[test]
fn the_preview_only_uses_prices_for_the_matching_saved_market_and_interval() {
    use crate::workspace::test_support::candle;
    let mut tab = library();
    let other = tab.load_saved_views().pop().unwrap();
    let mut chart = Chart::from_session(other.charts[0].clone(), other.timeframe);
    chart.candles = vec![candle(0, 12.25), candle(900_000, 13.75)].into();
    chart.note_arrival(Timeframe::MINUTE_15, 1_800_000);
    tab.charts.push(chart);
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
    let price = |screen: &Clicker| screen.words().iter().any(|w| w.contains("13.75"));
    assert!(price(&screen), "{:?}", screen.words());
    tab.charts[0].note_arrival(Timeframe::HOUR_1, 1_800_000);
    screen.frame(vec![], &mut draw(&mut tab));
    assert!(!price(&screen));
    tab.charts[0].note_arrival(Timeframe::MINUTE_15, 1_800_000);
    tab.charts[0].symbol = "OTHER".into();
    screen.frame(vec![], &mut draw(&mut tab));
    assert!(!price(&screen));
}

#[test]
fn entering_the_preview_opens_the_selected_id_even_when_names_match() {
    let mut tab = library();
    let other = tab.build_view(53, "Morning".into(), 2, None, None);
    tab.insert_view(other).unwrap();
    let mut screen = switcher(&mut tab);
    screen.press_key(Key::ArrowUp, &mut draw(&mut tab));
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert_eq!(tab.layout.active_view_id(), Some(53));
    assert!(!tab.is_dirty());
    assert!(tab.active_view().unwrap().last_opened_at_ms.is_some());
}

#[test]
fn toolbar_and_shortcut_reach_the_same_library_and_escape_leaves_it_unchanged() {
    for width in [620., 1410.] {
        let mut tab = library();
        let original = tab.load_saved_views();
        let mut screen = Clicker::new(vec2(width, 440.));
        for _ in 0..3 {
            screen.frame(vec![], &mut draw(&mut tab));
        }
        if width == 1410. {
            screen.click("Layout: Morning", &mut draw(&mut tab));
        } else {
            screen.press_key(Key::Period, &mut draw(&mut tab));
        }
        assert!(screen.words().iter().any(|word| word == "Saved layouts"));
        screen.press_key(Key::ArrowDown, &mut draw(&mut tab));
        assert!(screen.words().iter().any(|word| word.contains("DEMO")));
        screen.press_key(Key::Escape, &mut draw(&mut tab));
        assert!(!tab.layout.is_prompting());
        assert_eq!(tab.load_saved_views(), original);
        assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    }
}

#[test]
fn active_rename_and_copy_keep_current_edits_out_of_the_original() {
    let mut tab = library();
    let mut original = tab.load_saved_views();
    tab.shared_timeframe = Timeframe::HOUR_1;
    let mut screen = switcher(&mut tab);
    screen.click_text("Rename", &mut draw(&mut tab));
    replace_name(&mut screen, &mut tab, "Opening");
    original[0].name = "Opening".into();
    assert_eq!(tab.load_saved_views(), original);
    assert_eq!(tab.layout.active_view_name(), Some("Opening"));
    assert!(tab.is_dirty());
    screen.click_text("Make a copy", &mut draw(&mut tab));
    replace_name(&mut screen, &mut tab, "New study");
    let saved = tab.load_saved_views();
    assert_eq!(saved.len(), 3);
    assert_eq!(saved[..2], original);
    assert_eq!(saved[2].timeframe, Timeframe::HOUR_1);
    assert_eq!(tab.layout.active_view_id(), Some(saved[2].id));
    assert!(!tab.is_dirty());
    assert!(!tab.layout.is_prompting());
}

#[test]
fn the_empty_library_can_save_and_the_editor_never_deletes_a_layout() {
    let mut tab = empty_workspace(8);
    let mut screen = Clicker::new(vec2(960., 620.));
    screen.frame(vec![], &mut draw(&mut tab));
    screen.press_key(Key::Period, &mut draw(&mut tab));
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert!(tab.layout.is_prompting());
    screen.click_text("Save layout", &mut draw(&mut tab));
    replace_name(&mut screen, &mut tab, "First");
    let before = tab.load_saved_views();
    assert_eq!(before.len(), 1);
    assert_eq!(before[0].name, "First");
    screen.press_key(Key::Period, &mut draw(&mut tab));
    screen.click_text("Make a copy", &mut draw(&mut tab));
    screen.press_key(Key::Delete, &mut draw(&mut tab));
    screen.press_key(Key::Enter, &mut draw(&mut tab));
    assert!(tab.layout.deleting.is_none());
    assert_eq!(tab.load_saved_views(), before);
    screen.click("Cancel", &mut draw(&mut tab));
    assert!(screen.words().iter().any(|w| w == "Open layout"));
    screen.press_key(Key::Escape, &mut draw(&mut tab));
    assert!(!tab.layout.is_prompting());
}

#[test]
fn thumbnails_resolve_the_same_grid_membership_and_intervals_as_restoring() {
    let tab = library();
    let mut view = tab.load_saved_views().pop().unwrap();
    let template = view.charts[0].clone();
    view.charts.extend([template.clone(), template]);
    view.charts[1].id = 8;
    view.charts[1].symbol = "TWO".into();
    view.charts[1].timeframe = None;
    view.charts[2].id = 9;
    view.charts[2].symbol = "THREE".into();
    view.timeframe = Timeframe::DAY_1;
    view.sync.symbol = true;
    let horizontal = grid::PRESET_GROUPS[2]
        .iter()
        .find(|shape| shape.horizontal())
        .unwrap();
    view.columns = Some(horizontal.arrange(&[9, 7, 8], &mut 20));
    let saved = view.preview();
    assert!(saved.linked);
    let symbols: Vec<_> = saved
        .panes
        .iter()
        .map(|p| p.market().unwrap().symbol.as_str())
        .collect();
    assert_eq!(symbols, ["THREE", "DEMO", "TWO"]);
    assert_eq!(saved.panes[2].market().unwrap().timeframe, Timeframe::DAY_1);
    assert_eq!(
        saved.panes[1].market().unwrap().timeframe,
        Timeframe::MINUTE_15
    );
    assert_eq!(saved.panes[0].y, saved.panes[1].y, "same band");
    assert_ne!(saved.panes[0].x, saved.panes[1].x);
    // A partial legacy grid has an unknown id, a duplicate and a missing chart.
    view.columns = Some(vec![grid::ChartColumn::new(12, vec![99, 9, 9, 7])]);
    let preview = view.preview();
    assert_eq!(preview.panes.len(), 3);
    assert_eq!(
        preview
            .panes
            .iter()
            .filter_map(|p| p.market())
            .filter(|p| p.symbol == "THREE")
            .count(),
        1
    );
    assert!(
        preview
            .panes
            .iter()
            .filter_map(|p| p.market())
            .any(|p| p.symbol == "TWO")
    );
}

#[test]
fn the_switcher_previews_the_front_of_each_saved_slot_and_follows_changes() {
    use crate::model::panel::slot::{Arrangement, Content, Slot};
    use crate::model::panel::{Panel, PanelKind};

    let mut tab = library();
    let mut view = tab.store.lock().unwrap().saved_view(42).unwrap();
    view.id = 70;
    view.name = "Desk".into();
    let mut account = Panel::new(14, PanelKind::Performance);
    account.set("amount", "private-amount");
    let mut stack = Slot::new(10, Content::Panel(account));
    stack.tabs.push(Content::Chart(view.charts[0].id));
    let list = Slot::new(11, Content::Panel(Panel::new(15, PanelKind::Watchlist)));
    view.panels = Some(Arrangement {
        slots: vec![stack, list],
        ..Default::default()
    });
    // The grid has the opposite order to the saved array of slots.
    view.columns = Some(vec![grid::ChartColumn::new(12, vec![11, 10])]);
    tab.store.lock().unwrap().put_layout(view.clone()).unwrap();

    let mut screen = switcher(&mut tab);
    screen.click_text("Desk", &mut draw(&mut tab));
    let index = tab.layout_index();
    let preview = index.layouts.iter().find(|row| row.id == 70).unwrap();
    assert_eq!(preview.panes.len(), 2);
    assert_eq!(preview.panes[0].panel(), Some(&PanelKind::Watchlist));
    assert_eq!(preview.panes[1].panel(), Some(&PanelKind::Performance));
    assert!(screen.words().iter().any(|word| word == "Performance"));
    assert!(
        !screen
            .words()
            .iter()
            .any(|word| word.contains("DEMO") || word.contains("private-amount"))
    );
    assert_eq!(tab.store.lock().unwrap().saved_view(70), Some(view.clone()));

    // Putting the chart in front changes the preview, without opening it in this tab.
    view.panels.as_mut().unwrap().slots[0].active = view.charts[0].id;
    tab.store.lock().unwrap().put_layout(view).unwrap();
    screen.frame(vec![], &mut draw(&mut tab));
    assert!(screen.words().iter().any(|word| word.contains("DEMO")));
    assert!(!screen.words().iter().any(|word| word == "Performance"));
    assert_eq!(tab.layout.active_view_name(), Some("Morning"));
    assert!(tab.charts.is_empty());
}

#[test]
fn a_template_in_the_switcher_opens_as_an_unnamed_layout_without_replacing_a_saved_row() {
    use crate::model::panel::slot::{Arrangement, Content, Slot};
    use crate::model::panel::{Panel, PanelKind};

    let mut tab = library();
    let before = tab.load_saved_views();
    // A template and a saved layout may have the same id.
    let mut template = tab.build_view(42, "Panel start".into(), 1, None, None);
    // A portfolio card exercises the same visibility path without requesting market data.
    use crate::model::portfolio::card::{CardKind, PortfolioCard};
    let card = PortfolioCard::new(CardKind::Allocation, None);
    template
        .charts
        .push(Chart::portfolio_card(25, card).persisted());
    template.columns = None;
    let mut stack = Slot::new(10, Content::Panel(Panel::new(12, PanelKind::Watchlist)));
    stack.tabs.push(Content::Chart(25));
    template.panels = Some(Arrangement {
        slots: vec![stack],
        ..Default::default()
    });
    tab.store
        .lock()
        .unwrap()
        .put_layout_template(&template)
        .unwrap();
    let mut screen = switcher(&mut tab);
    screen.click("Templates", &mut draw(&mut tab));
    assert!(screen.words().iter().any(|word| word == "Panel start"));
    screen.click("New layout", &mut draw(&mut tab));
    assert_eq!(tab.panel_ids(), [12]);
    assert!(
        tab.charts[0].resting,
        "a hidden chart must rest as soon as the template opens"
    );
    assert!(tab.panels.slots.bring_forward(25));
    tab.rouse_charts();
    assert!(
        !tab.charts[0].resting,
        "the front chart wakes on the next frame"
    );
    assert_eq!(tab.layout.active_view_id(), None);
    assert_eq!(tab.load_saved_views(), before);
    assert_eq!(
        tab.store.lock().unwrap().layout_template(42),
        Some(template)
    );
}

#[test]
fn deleting_a_template_keeps_the_saved_layout_with_the_same_id_and_selects_the_next_template() {
    let mut tab = library();
    let before = tab.load_saved_views();
    let first = tab.build_view(42, "First template".into(), 1, None, None);
    let mut next = tab.build_view(43, "Next template".into(), 2, None, None);
    // Templates always carry an arrangement, even when no panels are open.
    next.panels = Some(Default::default());
    {
        let store = tab.store.lock().unwrap();
        store.put_layout_template(&first).unwrap();
        store.put_layout_template(&next).unwrap();
    }
    let mut screen = switcher(&mut tab);
    screen.click("Templates", &mut draw(&mut tab));
    screen.click_text("First template", &mut draw(&mut tab));
    screen.press_key(Key::Delete, &mut draw(&mut tab));
    screen.click_top_text("Delete", &mut draw(&mut tab));
    assert_eq!(tab.load_saved_views(), before);
    assert_eq!(tab.store.lock().unwrap().layout_templates(), [next]);
    assert!(screen.words().iter().all(|w| w != "First template"));
    assert!(screen.words().iter().any(|w| w == "New layout"));
    assert!(screen.words().iter().any(|w| w == "Next template"));
}
