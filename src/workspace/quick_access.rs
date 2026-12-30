//! One command path for toolbar, launcher and pinned tools.
use super::{ChartWorkspace, WorkspaceAction};
use crate::i18n::tr;
use crate::store::SharedStore;
use crate::ui::theme;
use crate::ui::workspace::quick_access::{self as rail, Action, Entry, Preferences, Tool};
use eframe::egui::{self, Ui};
use local_charts_market_core::DataSource;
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

    pub(super) fn visible(&mut self, store: &SharedStore) -> Option<&Preferences> {
        self.refresh(store);
        (!self.prefs.hidden).then_some(&self.prefs)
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
    fn quick_entries(&self) -> Vec<Entry> {
        use Tool::*;
        let chart = self.focused_market_chart();
        let has_account = crate::host::account::is_offered();
        let offered = Tool::ALL
            .into_iter()
            .filter(|tool| !matches!(tool, Account(_)) || has_account);
        offered
            .map(|tool| {
                let (enabled, open) = match tool {
                    Watchlist => (true, self.watchlist_pane.is_visible()),
                    Alerts => (true, self.alert_dock.is_open()),
                    Portfolio | Account(_) | News | Scripts | Help => (true, false),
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
            .collect()
    }

    pub(super) fn launch_tool(&mut self, tool: Tool, actions: &mut Vec<WorkspaceAction>) {
        use Tool::*;
        match tool {
            Watchlist => {
                self.watchlist_pane.toggle();
            }
            Alerts => self.alert_dock.toggle(),
            Tree => self.toggle_object_tree(),
            Data => self.data_window = !self.data_window,
            Assistant => {
                if let Some(mut d) = self.doji.as_ref().and_then(|d| d.lock().ok()) {
                    d.toggle();
                }
            }
            Screener => self.toggle_screener(false),
            Calendar => self.toggle_calendar(),
            Portfolio => actions.push(WorkspaceAction::OpenPortfolio),
            Account(page) => actions.push(WorkspaceAction::OpenAccount(page)),
            News => actions.push(WorkspaceAction::OpenNews),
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
        } else if action == Action::ToggleStatusBar {
            self.toggle_status_bar(ctx);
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
            .show(ui, |ui| {
                rail::bar(
                    ui,
                    &self.quick.prefs,
                    &tools,
                    self.alerts.unseen(),
                    self.status_bar_visible(ui.ctx()),
                )
            })
            .inner;
        if let Some(action) = action {
            self.quick_action(action, actions, ui.ctx());
        }
    }

    /// With both rails hidden the grid occupies the corner. Keep the tools
    /// button on its own layer so the chart cannot cover it or take its click.
    pub(super) fn floating_launcher(&mut self, ui: &mut Ui, actions: &mut Vec<WorkspaceAction>) {
        self.quick.refresh(&self.store);
        if !self.quick.prefs.hidden {
            return;
        }
        let area = ui.available_rect_before_wrap();
        let size = egui::vec2(28., 28.);
        egui::Area::new(egui::Id::unique(("tools_launcher", self.id)))
            .fixed_pos(area.max - size)
            .movable(false)
            .order(egui::Order::Middle)
            .show(ui.ctx(), |ui| {
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter().rect_filled(rect, 4., theme::chrome());
                self.quick_launcher(ui, actions, rect);
            });
    }

    pub(super) fn quick_launcher(
        &mut self,
        ui: &mut Ui,
        actions: &mut Vec<WorkspaceAction>,
        area: egui::Rect,
    ) -> egui::Rect {
        self.quick.refresh(&self.store);
        if !self.quick.prefs.hidden {
            return area;
        }
        let mut rect = area;
        rect.min.x = (area.right() - 28.).max(area.left());
        if let Some(action) = rail::launcher(
            ui,
            rect,
            &self.quick.prefs,
            &self.quick_entries(),
            self.status_bar_visible(ui.ctx()),
        ) {
            self.quick_action(action, actions, ui.ctx());
        }
        egui::Rect::from_min_max(area.min, rect.left_bottom())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_alerts_bell_toggles_a_panel_in_this_chart_tab_only() {
        use crate::ui::render_tests::Clicker;
        use crate::workspace::test_support::empty_workspace;

        let mut tab = empty_workspace(1);
        let other = empty_workspace(2);
        let mut screen = Clicker::new(egui::vec2(960., 620.));
        let mut actions = Vec::new();
        let is_open = |tab: &ChartWorkspace| {
            tab.quick_entries()
                .iter()
                .any(|e| e.tool == Tool::Alerts && e.open)
        };
        for opened in [true, false] {
            let mut draw = |ui: &mut Ui| tab.show_quick_access(ui, &mut actions);
            for _ in 0..3 {
                screen.frame(vec![], &mut draw);
            }
            screen.click("Alerts", &mut draw);
            assert_eq!(is_open(&tab), opened);
            assert!(!is_open(&other));
            assert!(actions.is_empty(), "the dock must not launch the manager");
        }
    }

    #[test]
    fn quick_access_preserves_the_screeners_tab_or_window() {
        use crate::model::screener::place::Place;
        use crate::workspace::screener::Request;

        for place in [Place::Tab, Place::Window] {
            let mut tab = crate::workspace::test_support::empty_workspace(1);
            tab.screener.undock(place);
            tab.launch_tool(Tool::Screener, &mut Vec::new());
            assert_eq!(tab.screener.placement().last, place);
            assert!(matches!(
                tab.error_outbox.as_slice(),
                [WorkspaceAction::Screener(Request::Toggle { keys: false })]
            ));
        }
    }

    #[test]
    fn quick_access_lets_you_choose_an_account_page_before_opening_it() {
        use crate::ui::account::Page;
        use crate::ui::render_tests::Clicker;

        let tools = [Entry {
            tool: Tool::ACCOUNT,
            enabled: true,
            open: false,
        }];
        for (pinned, hidden) in [(true, false), (false, false), (true, true)] {
            let mut tab = crate::workspace::test_support::empty_workspace(1);
            let mut prefs = Preferences::default();
            prefs.edit(Action::Pin(Tool::ACCOUNT, pinned));
            prefs.edit(Action::Hide(hidden));
            let mut screen = Clicker::new(egui::vec2(720., 620.));
            let mut actions = Vec::new();
            let mut draw = |ui: &mut Ui| {
                let mut area = ui.max_rect();
                area.min.x = area.max.x - rail::WIDTH;
                let action = if hidden {
                    area.min.y = area.max.y - rail::WIDTH;
                    rail::launcher(ui, area, &prefs, &tools, true)
                } else {
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
                    rail::bar(&mut child, &prefs, &tools, 0, true)
                };
                if let Some(action) = action {
                    tab.quick_action(action, &mut actions, ui.ctx());
                }
            };
            for _ in 0..3 {
                screen.frame(vec![], &mut draw);
            }
            if pinned && !hidden {
                screen.click("IBKR account", &mut draw);
            } else {
                screen.click("All tools", &mut draw);
                screen.click_text("IBKR account", &mut draw);
            }
            let words = screen.words();
            for page in Page::ALL {
                assert!(words.iter().any(|w| w == page.title()), "missing {page:?}");
            }
            screen.save(&format!("account-menu-{pinned}-{hidden}"), &mut draw);
            screen.click_text("Trades", &mut draw);
            assert!(!screen.popup_open());
            assert!(matches!(
                actions.as_slice(),
                [WorkspaceAction::OpenAccount(Page::Trades)]
            ));
        }
    }

    #[test]
    fn the_toolbar_keeps_news_within_reach_when_its_rail_button_is_gone() {
        use crate::ui::accessibility::AccessNodes;
        use crate::ui::render_tests::Screen;

        let mut tab = crate::workspace::test_support::empty_workspace(1);
        for (edit, on_toolbar) in [
            (Action::Reset, false),
            (Action::Pin(Tool::News, false), true),
            (Action::Pin(Tool::News, true), false),
            (Action::Hide(true), true),
        ] {
            assert!(tab.quick.save(&tab.store, edit));
            let mut screen = Screen::new(egui::vec2(1600., 760.));
            let mut nodes = AccessNodes::start(&screen.ctx);
            for _ in 0..3 {
                nodes.absorb(screen.run(vec![], |ui| {
                    let ctx = ui.ctx().clone();
                    tab.show_toolbar(ui, &ctx);
                }));
            }
            assert_eq!(nodes.find("News").is_some(), on_toolbar, "{edit:?}");
            assert!(nodes.find("Portfolio Tracker").is_some());
        }
    }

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
