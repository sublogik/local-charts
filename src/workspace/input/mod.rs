//! Keyboard shortcuts on the workspace.

mod navigation;
pub(super) mod note;
use super::ChartWorkspace;
use crate::model::chart::price_scale::PriceScaleMode;
use crate::model::chart::snapshot::SnapshotAction;
use crate::model::{Placement, Tool};
use crate::ui::shortcut;
use eframe::egui;

impl ChartWorkspace {
    pub(super) fn handle_keyboard(&mut self, ui: &egui::Ui) {
        self.context.line_key = None;
        self.context.price_action = None;
        self.watchlist_pane.allow_browsing(false);
        self.allow_panel_browsing(false);
        // A sheet over the charts has the keyboard: none of these shortcuts, the snapshot ones
        // included, act on the charts under it.
        if self.sheet_over_charts() {
            return;
        }
        // Not under another picker, and not while typing: the field keeps Ctrl+K where it means
        // something else.
        let chart_keys = !self.symbol_picker.is_open()
            && !self.indicator_picker.is_open()
            && self.interval_jump.is_none()
            && !self.covered_for_keys(ui.ctx())
            && crate::ui::kit::focus::chords_reach(ui);
        let table_cell = crate::ui::table_cell_selected(ui.ctx());
        // The docked screener has the keys: only what opens something of its own, or takes a
        // picture, works from there.
        if self.screener_dock.owns_keys() {
            if chart_keys && ui.input_mut(|input| shortcut::ECONOMIC_CALENDAR.consume_once(input)) {
                self.toggle_calendar();
            } else if chart_keys && ui.input_mut(|input| shortcut::SYMBOL_SEARCH.consume(input)) {
                self.open_symbol_picker();
            } else if chart_keys {
                self.handle_snapshot_keys(ui);
            }
            return;
        }
        let browsing = chart_keys && !table_cell && self.tools.selection().is_none();
        self.watchlist_pane.allow_browsing(browsing);
        self.allow_panel_browsing(browsing);
        if !self.shows_chart_tools() {
            return;
        }
        if chart_keys
            && !table_cell
            && (self.handle_watchlist_keys(ui) || self.chart_navigation(ui))
        {
            return;
        }
        if chart_keys
            && !table_cell
            && ui.input_mut(|input| shortcut::ECONOMIC_CALENDAR.consume_once(input))
        {
            self.toggle_calendar();
            return;
        }
        if chart_keys && !table_cell && ui.input_mut(|input| shortcut::SYMBOL_SEARCH.consume(input))
        {
            self.open_symbol_picker();
            return;
        }
        if chart_keys
            && self.market_charts() > 0
            && crate::ui::kit::focus::keys_reach(ui)
            && !crate::ui::table_cell_selected(ui.ctx())
            && ui.input_mut(|input| shortcut::OPEN_INDICATORS.consume_once(input))
        {
            self.indicator_picker.open();
            return;
        }
        // Both digit rows arrive as egui::Key::Num*. The Windows event loop preserves the
        // row for us. Comma stays an interval shortcut even on laptops with no keypad.
        if chart_keys
            && (self.charts.is_empty() || self.market_charts() > 0)
            && crate::ui::kit::focus::keys_reach(ui)
            && !crate::ui::table_cell_selected(ui.ctx())
            && !crate::ui::window::digits::keypad(ui.ctx())
            && let Some(seed) = ui.input_mut(symbol_seed)
        {
            let enter =
                ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            self.open_typed_picker(&seed, enter);
            return;
        }
        self.open_interval_jump_on_typing(ui);
        // A text field (the properties dialog's) keeps its own undo and its Option+letters, and a
        // modal dialog keeps everything.
        let reach = chart_keys && self.interval_jump.is_none() && !table_cell;
        let (undo, redo) =
            ui.input(|input| (shortcut::UNDO.peek(input), shortcut::REDO.peek(input)));
        if undo && reach {
            self.undo(ui.ctx());
        }
        if redo && reach {
            self.redo(ui.ctx());
        }
        if chart_keys && ui.input_mut(|input| shortcut::HIDE_DRAWINGS.consume_once(input)) {
            self.tools.toggle_hide_all();
        }
        if reach && ui.input_mut(|input| shortcut::RELOAD_CHARTS.consume_once(input)) {
            self.reload_charts(ui.ctx());
            return;
        }
        if reach && ui.input_mut(|input| shortcut::OBJECT_TREE.consume(input)) {
            self.toggle_object_tree();
        }
        // Alt+R resets the focused chart's view.
        if reach
            && ui.input_mut(|input| shortcut::RESET_VIEW.consume(input))
            && let Some(chart_id) = self.resolved_focused_id()
            && let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == chart_id)
        {
            chart.chart.reset_view_for_user();
        }
        // Alt+Shift+→ scrolls the focused chart to its most recent bar.
        if reach
            && ui.input_mut(|input| shortcut::SCROLL_TO_LATEST.consume(input))
            && let Some(chart_id) = self.resolved_focused_id()
            && let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == chart_id)
        {
            chart.chart.scroll_to_latest_for_user();
        }
        // With the pointer on a chart, the plus button's keys act at the level it stands on.
        if reach {
            self.handle_plus_keys(ui);
        }
        // Single-point tools use this frame's projection, once the grid has drawn.
        if chart_keys && self.interval_jump.is_none() {
            for tool in Tool::GROUPED {
                let pressed = shortcut::tool(tool)
                    .is_some_and(|shortcut| ui.input_mut(|input| shortcut.consume_once(input)));
                if pressed {
                    if tool.spec().placement == Placement::Single {
                        self.context.line_key = Some(tool);
                    } else {
                        self.toggle_tool(tool);
                        self.sync_drawing_prefs();
                    }
                }
            }
        }
        // Alt+P and Alt+L switch the focused chart's price scale, and press again to go back to
        // Regular.
        if reach && let Some(chart_id) = self.resolved_focused_id() {
            for target in [PriceScaleMode::Percent, PriceScaleMode::Logarithmic] {
                let pressed = shortcut::scale_mode(target)
                    .is_some_and(|shortcut| ui.input_mut(|input| shortcut.consume(input)));
                if let Some(chart) = self.charts.iter().find(|chart| chart.id == chart_id)
                    && pressed
                {
                    self.set_scale_mode(chart_id, chart.scale_mode.toggled(target));
                }
            }
        }
        // Alt+I flips the focused chart's price scale, and flips it back.
        if reach
            && ui.input_mut(|input| shortcut::SCALE_INVERT.consume(input))
            && let Some(chart_id) = self.resolved_focused_id()
            && let Some(chart) = self.charts.iter().find(|chart| chart.id == chart_id)
        {
            self.set_scale_inverted(chart_id, !chart.scale_inverted);
        }
        if chart_keys && !table_cell {
            self.handle_snapshot_keys(ui);
        }
        // macOS owns Save in its menu (`NativeCommand::SaveCurrentLayout`); everywhere else the
        // shortcut is handled here, in the tab that has focus.
        if reach
            && !shortcut::is_mac()
            && !self.layout.is_prompting()
            && ui.input_mut(|input| shortcut::SAVE.consume(input))
        {
            self.save_layout(ui.ctx());
        }
    }

    /// The snapshot shortcuts act on the focused chart, the one whose frame is lit.
    fn handle_snapshot_keys(&mut self, ui: &egui::Ui) {
        let Some(chart_id) = self.resolved_focused_id() else {
            return;
        };
        if ui.input_mut(|input| shortcut::COPY_WINDOW.consume_once(input)) {
            self.copy_window(ui.ctx(), false);
        } else if ui.input_mut(|input| shortcut::COPY_SIDEBAR.consume_once(input)) {
            self.copy_window(ui.ctx(), true);
        } else if ui.input_mut(|input| shortcut::COPY_GRID.consume_once(input)) {
            self.copy_chart_layout(ui.ctx());
        } else if ui.input_mut(|input| shortcut::SELECT_PORTION.consume_once(input)) {
            self.begin_portion_selection();
        }
        for action in [
            SnapshotAction::Download,
            SnapshotAction::CopyImage,
            SnapshotAction::CopyLink,
        ] {
            let pressed = shortcut::snapshot(action)
                .is_some_and(|shortcut| ui.input_mut(|input| shortcut.consume_once(input)));
            if pressed {
                self.begin_snapshot(ui.ctx(), chart_id, action);
            }
        }
    }
}

/// Only committed text starts a lookup. Leave shortcuts and paste operations to their
/// respective handlers, and do not lose leading zeros, a venue prefix or same-frame input.
fn symbol_seed(input: &mut egui::InputState) -> Option<String> {
    use egui::{Event, ImeEvent};
    let m = input.modifiers;
    if m.command
        || m.ctrl
        || m.alt
        || input.events.iter().any(|e| {
            matches!(e,
                Event::Key{modifiers:m,pressed:true,..} if m.command || m.ctrl || m.alt
            )
        })
        || shortcut::custom::takes_shift_letter(input)
    {
        return None;
    }
    let text = |e: &Event| matches!(e, Event::Text(_) | Event::Ime(ImeEvent::Commit(_)));
    let mut seed = String::new();
    for e in input.events.iter().filter(|e| text(e)) {
        if let Event::Text(part) | Event::Ime(ImeEvent::Commit(part)) = e {
            seed.push_str(part);
        }
    }
    if !seed.starts_with(char::is_alphanumeric) {
        return None;
    }
    input.events.retain(|e| !text(e));
    Some(seed)
}
