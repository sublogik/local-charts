//! One command path for toolbar, launcher and pinned tools.
use super::{ChartWorkspace, WorkspaceAction};
use crate::i18n::tr;
use crate::store::SharedStore;
use crate::ui::chart::{session_menu, settings::Tab};
use crate::ui::workspace::quick_access::{self as rail, Action, Entry, Preferences, Tool};
use crate::ui::{kit, theme};
use eframe::egui::{self, Ui};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::bucket::Grid;
use std::sync::atomic::{AtomicU64, Ordering};

const KEY: &str = "workspace.quickAccess";
static REVISION: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct State {
    prefs: Preferences,
    seen: u64,
}

impl State {
    fn refresh(&mut self, store: &SharedStore) {
        let revision = REVISION.load(Ordering::Acquire);
        if self.seen == revision {
            return;
        }
        let Ok(db) = store.try_lock() else { return };
        if let Ok(prefs) = db.setting_strict(KEY) {
            self.prefs = prefs.unwrap_or_default();
        }
        self.seen = revision;
    }

    // An edit made by another window while the menu is open should be kept.
    fn save(&mut self, store: &SharedStore, action: Action) -> bool {
        let Ok(db) = store.lock() else { return false };
        let prefs = if action == Action::Reset {
            if db.remove_setting(KEY).is_err() {
                return false;
            }
            Preferences::default()
        } else {
            let Ok(current) = db.setting_strict::<Preferences>(KEY) else {
                return false;
            };
            let mut prefs = current.unwrap_or_default();
            prefs.edit(action);
            if db.set_setting(KEY, &prefs).is_err() {
                return false;
            }
            prefs
        };
        self.prefs = prefs;
        self.seen = REVISION.fetch_add(1, Ordering::AcqRel) + 1;
        true
    }
}

impl ChartWorkspace {
    fn quick_entries(&self) -> [Entry; Tool::ALL.len()] {
        use Tool::*;
        let chart = self.focused_market_chart();
        Tool::ALL.map(|tool| {
            let (enabled, open) = match tool {
                Watchlist => (true, self.watchlist_pane.is_visible()),
                Alerts | Portfolio | Scripts | Help => (true, false),
                Screener => (true, self.screener.docked_in(self.id)),
                Tree => (
                    self.object_tree_open() || self.object_tree_target().is_some(),
                    self.object_tree_open(),
                ),
                Data => (chart.is_some() || self.data_window, self.data_window),
                Assistant => (
                    self.doji.is_some(),
                    self.doji
                        .as_ref()
                        .and_then(|d| d.try_lock().ok())
                        .is_some_and(|d| d.is_open()),
                ),
                Calendar => (true, self.calendar_panel.is_some()),
                Flow => (true, self.market_flow.is_visible()),
                Indicators | Templates => (chart.is_some_and(|c| c.takes_indicators()), false),
                Compare => (chart.is_some_and(|c| self.can_compare(c.id)), false),
                Settings => (
                    chart.is_some_and(|c| c.source != DataSource::CoinMarketCap),
                    self.settings_chart.is_some(),
                ),
                Replay => (
                    self.replay.is_bar_visible()
                        || self
                            .charts
                            .iter()
                            .any(|c| c.is_market() && c.source != DataSource::CoinMarketCap),
                    self.replay.is_bar_visible(),
                ),
            };
            Entry {
                tool,
                enabled,
                open,
            }
        })
    }

    pub(super) fn launch_tool(&mut self, tool: Tool, actions: &mut Vec<WorkspaceAction>) {
        use Tool::*;
        match tool {
            Watchlist => {
                self.watchlist_pane.toggle();
            }
            Alerts => actions.push(WorkspaceAction::OpenAlerts),
            Tree => self.toggle_object_tree(),
            Data => self.data_window = !self.data_window,
            Assistant => {
                if let Some(mut d) = self.doji.as_ref().and_then(|d| d.lock().ok()) {
                    d.toggle();
                }
            }
            Screener => self.dock_or_hide_screener(),
            Calendar => self.toggle_calendar(),
            Portfolio => actions.push(WorkspaceAction::OpenPortfolio),
            Scripts => actions.push(WorkspaceAction::OpenPineScripts),
            Flow => self.market_flow.toggle(),
            Indicators => self.indicator_picker.open(),
            Compare => self.open_compare_picker(),
            Templates => self.open_study_templates(),
            Replay => self.toggle_replay(),
            Settings => self.open_focused_chart_settings(),
            Help => self.help.open(),
        }
    }

    fn quick_action(
        &mut self,
        action: Action,
        actions: &mut Vec<WorkspaceAction>,
        ctx: &egui::Context,
    ) {
        if let Action::Launch(tool) = action {
            self.launch_tool(tool, actions);
        } else if !self.quick.save(&self.store, action) {
            self.say(tr!("Could not save your quick access bar."), true);
        }
        ctx.request_repaint();
    }

    pub(super) fn show_quick_access(&mut self, ui: &mut Ui, actions: &mut Vec<WorkspaceAction>) {
        self.quick.refresh(&self.store);
        if self.quick.prefs.hidden {
            return;
        }
        let tools = self.quick_entries();
        let action = egui::Panel::right(egui::Id::unique(("quick_access", self.id)))
            .exact_size(rail::WIDTH)
            .resizable(false)
            .frame(egui::Frame::new().fill(theme::chrome()))
            .show(ui, |ui| rail::bar(ui, &self.quick.prefs, &tools))
            .inner;
        if let Some(action) = action {
            self.quick_action(action, actions, ui.ctx());
        }
    }

    pub(super) fn show_chart_status(&mut self, ui: &mut Ui, actions: &mut Vec<WorkspaceAction>) {
        egui::Panel::bottom(egui::Id::unique(("chart_status", self.id)))
            .exact_size(28.)
            .resizable(false)
            .frame(egui::Frame::new().fill(theme::chrome()))
            .show(ui, |ui| {
                let area = ui.max_rect();
                ui.painter().hline(
                    area.x_range(),
                    area.top(),
                    egui::Stroke::new(1., theme::separator()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    self.footer(ui, actions)
                });
            });
    }

    fn footer(&mut self, ui: &mut Ui, actions: &mut Vec<WorkspaceAction>) {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.add_space(4.);
        if self.quick.prefs.hidden {
            let (_, rect) = ui.allocate_space(egui::Vec2::splat(26.));
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("quick_launcher")
                    .max_rect(rect),
            );
            if let Some(action) =
                rail::launcher(&mut child, rect, &self.quick.prefs, &self.quick_entries())
            {
                self.quick_action(action, actions, ui.ctx());
            }
        }
        let chart = self.focused_market_chart();
        if ui.available_width() >= 136. {
            crate::ui::settings::chart_clock(
                ui,
                &self.store,
                chart.map(|c| c.grid()).unwrap_or(Grid::Utc),
            );
        }
        let Some(chart) = chart else {
            return;
        };
        let id = chart.id;
        let events = Tab::for_market(chart.source, &chart.symbol).contains(&Tab::Events);
        let session = session_menu::SessionButton {
            shown: chart.shown_session,
            offered: chart.sessions_offered(self.shared_timeframe),
            own: chart.own_sessions(self.shared_timeframe),
            multiple: self.has_multiple_session_charts(chart.timeframe_in(self.shared_timeframe)),
            dividends: chart.adjustment.requested,
            source: chart.source,
        };
        if !session.offered.is_empty() {
            let width = session_menu::width(ui.painter(), &session);
            if ui.available_width() >= width {
                let (_, rect) = ui.allocate_space(egui::vec2(width, 24.));
                if let Some(mode) = session_menu::show(
                    ui,
                    ui.scope_id().with(("footer_session", id)),
                    rect.center(),
                    &session,
                ) && let Some(a) = self.pick_session(id, mode, ui.ctx())
                {
                    actions.push(a);
                }
            }
        }
        if ui.available_width() >= 45.
            && let Some(current) = self.dividend_adjustment(id)
            && let Some(enabled) = adjustment_menu(ui, current)
        {
            self.set_dividend_adjustment(id, enabled, ui.ctx());
        }
        if events
            && ui.available_width() >= kit::neutral_button_width(ui, tr!("Events"), 0.)
            && footer_button(ui, tr!("Events")).clicked()
        {
            self.open_focused_chart_settings();
            self.settings_state.tab = Tab::Events;
        }
    }
}

fn footer_button(ui: &mut Ui, title: &str) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(title)
                .color(theme::text_secondary())
                .size(12.),
        )
        .frame(false),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn adjustment_menu(ui: &mut Ui, enabled: bool) -> Option<bool> {
    let labels = [tr!("As traded"), tr!("Adjusted for dividends")];
    let response = footer_button(ui, if enabled { tr!("ADJ") } else { tr!("TRD") })
        .on_hover_text(labels[usize::from(enabled)]);
    kit::fitted_menu(ui,&response,egui::RectAlign::TOP_END,&labels,|ui|{
        let mut picked=None;
        for (i,label) in labels.iter().enumerate(){
            let adjust=i!=0;
            let row=kit::menu_row(ui, kit::MenuRow{checked:adjust==enabled,..kit::MenuRow::new(label)});
            let tip=if adjust {
                tr!("Adjust past prices for known cash dividends. Orders and alerts keep their original prices.")
            }else{
                tr!("Use the prices from your feed without a dividend adjustment.")
            };
            if row.on_hover_text(tip).clicked(){picked=Some(adjust);ui.close();}
        }
        picked
    }).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_windows_merge_pin_and_visibility_changes_and_notice_a_reset() {
        let store: SharedStore = std::sync::Arc::new(std::sync::Mutex::new(
            crate::store::Store::open_in_memory().unwrap(),
        ));
        let (mut first, mut second) = (State::default(), State::default());
        first.refresh(&store);
        second.refresh(&store);
        let pin = Action::Pin(Tool::Compare, true);
        assert!(first.save(&store, pin));
        assert!(second.save(&store, Action::Hide(true)));
        first.refresh(&store);
        let mut expected = Preferences::default();
        expected.edit(pin);
        expected.edit(Action::Hide(true));
        assert_eq!(first.prefs, expected);
        assert_eq!(second.prefs, expected);
        assert!(second.save(&store, Action::Reset));
        first.refresh(&store);
        assert_eq!(first.prefs, Preferences::default());
    }
}
