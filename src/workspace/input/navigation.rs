//! Chart navigation needs the focused chart's own candles, time frame and replay cutoff.
//! It never changes the saved grid just to show a larger chart.
use super::*;
use crate::model::panel::slot::Content;
use crate::model::{ReplayCommand, ReplayStatus};
use crate::ui::{KeyNavigation, kit};
use local_charts_market_core::market::session::SessionMode;

impl ChartWorkspace {
    pub(super) fn chart_navigation(&mut self, ui: &egui::Ui) -> bool {
        use shortcut::*;
        let once = |binding: Shortcut| ui.input_mut(|input| binding.consume_once(input));
        if once(OPEN_DOM) {
            self.market_flow.toggle_book();
            return true;
        }
        if once(OPEN_LAYOUT) {
            self.layout_key = true;
            return true;
        }
        if once(CHART_AI) {
            if let Some(mut host) = self.doji.as_ref().and_then(|h| h.lock().ok()) {
                host.toggle();
            }
            return true;
        }
        if once(FULLSCREEN) {
            let fullscreen = ui.input(|input| input.viewport().fullscreen.unwrap_or(false));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            return true;
        }
        if self.charts.len() > 1 && kit::focus::keys_reach(ui) {
            let next = once(NEXT_CHART);
            if next || once(PREVIOUS_CHART) {
                // Egui queues Tab traversal at the start of the pass, before the chart
                // spends the event. Cancel it as well so the next Tab stays on the grid.
                ui.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
                self.cycle_chart(next);
                return true;
            }
            if !(self.lists_have_keys() && ui.input(|i| FLAG_ROWS.peek(i))) && once(MAXIMIZE_CHART)
            {
                self.solo_chart = !self.solo_chart;
                self.grid_resize = None;
                return true;
            }
        }
        let Some(id) = self.resolved_focused_id() else {
            return false;
        };
        let Some(index) = self.chart_index(id) else {
            return false;
        };
        if !self.charts[index].is_market() {
            return false;
        }
        for (binding, side) in [
            (MARKET_BUY, degenview_brokers::Side::Buy),
            (MARKET_SELL, degenview_brokers::Side::Sell),
        ] {
            if once(binding) {
                self.review_order(id, side, crate::trading::model::OrderClass::Market, None);
                return true;
            }
        }
        if once(SYMBOL_NOTE) {
            self.open_symbol_note(id);
            return true;
        }
        if once(DATA_WINDOW) {
            self.data_window = !self.data_window;
            if self.data_window {
                self.reclaim_panels
                    .push(crate::workspace::ReclaimPanel::DataWindow);
            }
            return true;
        }
        if once(GO_TO_DATE) {
            self.open_jump_to_date();
            return true;
        }
        if once(SWITCH_SESSION) {
            let chart = &self.charts[index];
            // The menu can offer to change feeds. A keyboard cycle stays on this feed.
            let own = chart.own_sessions(self.shared_timeframe);
            if chart.adjustment.requested && own.contains(&SessionMode::ExtendedDays) {
                self.announce(
                    crate::model::chart::context::days_need_traded_prices(),
                    false,
                );
            } else if own.len() > 1 {
                let current = own
                    .iter()
                    .position(|s| *s == chart.shown_session)
                    .unwrap_or(0);
                let _ = self.set_session(id, own[(current + 1) % own.len()], ui.ctx());
            } else {
                self.announce(
                    crate::i18n::tr!("This chart has no other trading sessions at this interval."),
                    false,
                );
            }
            return true;
        }
        if self.replay.is_active() {
            let command = if !(self.lists_have_keys() && ui.input(|i| EXTEND_DOWN.peek(i)))
                && once(PLAY_PAUSE)
            {
                Some(if self.replay.status() == ReplayStatus::Playing {
                    ReplayCommand::Pause
                } else {
                    ReplayCommand::Play
                })
            } else if ui.input_mut(|i| STEP_FORWARD.consume(i)) {
                Some(ReplayCommand::StepForward(1))
            } else {
                None
            };
            if let Some(command) = command {
                let _ = self.replay_command(command);
                return true;
            }
        }
        let selected = self.tools.selection().is_some();
        for (binding, movement) in [
            (FIRST_BAR, KeyNavigation::First),
            (PAN_LEFT, KeyNavigation::Left),
            (PAN_RIGHT, KeyNavigation::Right),
            (ZOOM_IN, KeyNavigation::ZoomIn),
            (ZOOM_OUT, KeyNavigation::ZoomOut),
            (PAN_ONE_LEFT, KeyNavigation::OneLeft),
            (PAN_ONE_RIGHT, KeyNavigation::OneRight),
        ] {
            if !ui.input_mut(|input|{
                // A selected drawing owns plain arrows even after a chart key is reassigned.
                let nudging=selected && input.events.iter().any(|event|matches!(event,egui::Event::Key{
                    key:egui::Key::ArrowLeft|egui::Key::ArrowRight|egui::Key::ArrowUp|egui::Key::ArrowDown,pressed:true,modifiers,..} if modifiers.is_none()));
                !nudging && binding.consume(input)
            }) {continue;}
            let chart = &mut self.charts[index];
            let cut = self.replay.cut_for(chart, self.shared_timeframe);
            let bars = chart.adjustment.display(&chart.candles, cut);
            chart.chart.navigate_by_key(movement, bars);
            return true;
        }
        false
    }

    fn cycle_chart(&mut self, forward: bool) {
        let ids: Vec<_> = self
            .columns
            .iter()
            .flat_map(|column| column.chart_ids())
            .filter_map(|place| match self.panels.slots.shown_at(*place) {
                Content::Chart(id) => Some(id),
                Content::Panel(_) => None,
            })
            .collect();
        let n = ids.len();
        if n < 2 {
            return;
        }
        let index = ids
            .iter()
            .position(|id| Some(*id) == self.resolved_focused_id());
        let next = match index {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None if forward => 0,
            None => n - 1,
        };
        self.focus_chart(ids[next]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::chart::snapshot::select_tests::Rig;
    use egui::{Event, Key, Modifiers};

    fn press(rig: &mut Rig, key: Key, modifiers: Modifiers) {
        let mut events: Vec<_> = [true, false]
            .into_iter()
            .map(|pressed| Event::Key {
                key,
                physical_key: Some(key),
                modifiers,
                pressed,
                repeat: false,
            })
            .collect();
        if key == Key::F && modifiers.shift {
            events.insert(1, Event::Text("F".into()));
        }
        rig.frame(events);
    }
    fn primary() -> Modifiers {
        Modifiers::COMMAND
            | if shortcut::is_mac() {
                Modifiers::MAC_CMD
            } else {
                Modifiers::CTRL
            }
    }

    #[test]
    fn alt_click_and_alt_drag_do_not_conflict_in_the_grid() {
        let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT"]).with_studio();
        rig.workspace.focus_chart(rig.ids[0]);
        let saved = rig.workspace.columns.clone();
        let from = rig.at(1, (0.42, 0.48));
        let to = rig.at(1, (0.60, 0.54));
        let click = |rig: &mut Rig, at, pressed| {
            let m = Modifiers::ALT;
            rig.frame(vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: m,
                },
            ]);
        };
        rig.frame(vec![Event::ModifiersChanged(Modifiers::ALT)]);
        click(&mut rig, from, true);
        rig.frame(vec![Event::PointerMoved(to)]);
        click(&mut rig, to, false);
        assert!(
            !rig.workspace.solo_chart,
            "Alt-drag does not maximize a chart"
        );
        assert_eq!(rig.drawings_of(1), 0);
        assert_eq!(rig.card(1).horizontal().right_offset, 0.);
        click(&mut rig, from, true);
        click(&mut rig, from, false);
        assert!(rig.workspace.solo_chart, "Alt-click maximizes a chart");
        assert_eq!(rig.workspace.resolved_focused_id(), Some(rig.ids[1]));
        assert_eq!(rig.workspace.columns, saved);
    }

    #[test]
    fn chart_keys_follow_focus_and_keep_the_underlying_grid_and_other_views() {
        let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT", "SOLUSDT"]).with_studio();
        rig.workspace.focus_chart(rig.ids[0]);
        rig.workspace.sync.horizontal_position = false;
        rig.workspace.sync.horizontal_zoom = false;
        let saved = rig.workspace.columns.clone();
        let first = rig.card(0).horizontal();
        press(&mut rig, Key::ArrowLeft, Modifiers::NONE);
        assert!((rig.card(0).horizontal().right_offset - first.right_offset - 1.).abs() < 1e-6);
        press(&mut rig, Key::ArrowRight, Modifiers::NONE);
        assert_eq!(rig.card(0).horizontal(), first);
        press(&mut rig, Key::ArrowUp, primary());
        assert!(rig.card(0).horizontal().visible < first.visible);
        press(&mut rig, Key::ArrowLeft, primary());
        let back = rig.card(0).horizontal().right_offset;
        assert!(back > 1.);
        press(&mut rig, Key::ArrowLeft, Modifiers::ALT | Modifiers::SHIFT);
        assert!(rig.card(0).horizontal().right_offset > back);
        press(&mut rig, Key::ArrowRight, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(rig.card(0).horizontal().right_offset, 0.);
        press(&mut rig, Key::Enter, Modifiers::ALT);
        assert!(rig.workspace.solo_chart);
        press(&mut rig, Key::Tab, Modifiers::NONE);
        assert_ne!(rig.workspace.resolved_focused_id(), Some(rig.ids[0]));
        assert!(
            !rig.ctx.egui_wants_keyboard_input(),
            "the chart keeps keyboard focus"
        );
        press(&mut rig, Key::Tab, Modifiers::SHIFT);
        assert_eq!(rig.workspace.resolved_focused_id(), Some(rig.ids[0]));
        press(&mut rig, Key::Enter, Modifiers::ALT);
        assert!(!rig.workspace.solo_chart);
        assert_eq!(rig.workspace.columns, saved);
        assert_eq!(rig.card(1).horizontal().right_offset, 0.);
        press(&mut rig, Key::Period, Modifiers::NONE);
        assert!(std::mem::take(&mut rig.workspace.layout_key));
        assert!(!rig.workspace.symbol_picker.is_open());
        press(&mut rig, Key::D, Modifiers::ALT);
        assert!(rig.workspace.data_window);
        press(&mut rig, Key::G, Modifiers::ALT);
        assert!(rig.workspace.replay.is_choosing_date() && !rig.workspace.replay.is_active());
    }

    #[test]
    fn the_session_key_turns_extended_days_on_and_is_undone_and_leaves_adjusted_days_alone() {
        use local_charts_market_core::{DataSource, Timeframe};
        let mut rig = Rig::new(&["AAPL"]).with_studio();
        let ctx = rig.ctx.clone();
        rig.workspace.charts[0].source = DataSource::Ibkr;
        rig.workspace.reload_for_timeframe(Timeframe::DAY_1, &ctx);
        let shown = |rig: &Rig| rig.workspace.charts[0].shown_session;
        let switch = |rig: &mut Rig| press(rig, Key::E, Modifiers::ALT | Modifiers::SHIFT);
        assert_eq!(shown(&rig), SessionMode::Regular);
        switch(&mut rig);
        assert_eq!(shown(&rig), SessionMode::ExtendedDays);
        // What the corner's badge is written from.
        let badge = crate::model::labels::session_button(rig.workspace.charts[0].shown_session);
        assert_eq!(badge, "ETH");
        rig.workspace.undo(&ctx);
        assert_eq!(shown(&rig), SessionMode::Regular);
        rig.workspace.redo(&ctx);
        assert_eq!(shown(&rig), SessionMode::ExtendedDays);
        switch(&mut rig);
        assert_eq!(shown(&rig), SessionMode::Regular);

        // The row is greyed out: neither the key nor a pick of it changes the kept choice.
        rig.workspace.charts[0].adjustment.requested = true;
        let steps = rig.workspace.history.can_undo();
        switch(&mut rig);
        let id = rig.ids[0];
        rig.workspace
            .set_session(id, SessionMode::ExtendedDays, &ctx);
        assert_eq!(shown(&rig), SessionMode::Regular);
        assert!(!rig.workspace.charts[0].extended_days);
        assert_eq!(rig.workspace.history.can_undo(), steps);
    }

    #[test]
    fn trading_keys_stage_a_ticket_and_open_the_book_without_creating_an_order() {
        use crate::trading::model::OrderClass;
        use degenview_brokers::Side;
        let mut rig = Rig::new(&["BTCUSDT", "ETHUSDT"]).with_studio();
        let before = rig.paper.snapshot().orders.len();
        press(&mut rig, Key::D, Modifiers::SHIFT);
        assert!(rig.workspace.market_flow.is_visible());
        press(&mut rig, Key::D, Modifiers::SHIFT);
        assert!(!rig.workspace.market_flow.is_visible());
        press(&mut rig, Key::T, Modifiers::SHIFT);
        assert!(rig.workspace.trade.is_sheet_open());
        press(&mut rig, Key::T, Modifiers::SHIFT);
        assert!(!rig.workspace.trade.is_sheet_open());
        for (key, side) in [(Key::B, Side::Buy), (Key::S, Side::Sell)] {
            press(&mut rig, key, Modifiers::SHIFT);
            assert_eq!(rig.workspace.trade.sheet().draft.side, side);
            assert_eq!(rig.workspace.trade.sheet().draft.class, OrderClass::Market);
            assert!(!rig.workspace.trade.sheet().is_sending());
            assert!(rig.workspace.trade.sheet().draft.size_text.is_empty());
        }
        let price = "45.00000123".parse().unwrap();
        rig.workspace
            .review_order(rig.ids[0], Side::Buy, OrderClass::Limit, Some(price));
        rig.workspace
            .review_order(rig.ids[1], Side::Sell, OrderClass::Stop, Some(price));
        assert_eq!(rig.workspace.resolved_focused_id(), Some(rig.ids[1]));
        assert_eq!(rig.workspace.trade.sheet().draft.stop_text, "45.00000123");
        assert_eq!(rig.paper.snapshot().orders.len(), before);
    }

    #[test]
    fn uppercase_chart_shortcuts_do_not_leak_into_the_symbol_search() {
        let mut rig = Rig::new(&["BTCUSDT"]).with_studio();
        press(&mut rig, Key::F, Modifiers::SHIFT);
        assert!(!rig.workspace.symbol_picker.is_open());
        press(&mut rig, Key::E, primary() | Modifiers::SHIFT);
        assert!(rig.workspace.calendar_panel.is_some());
        press(&mut rig, Key::E, primary() | Modifiers::SHIFT);
        assert!(rig.workspace.calendar_panel.is_none());
    }
}
