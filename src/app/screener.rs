//! The screener in a tab or window of its own, and every move between those and a chart tab's
//! dock. A move sets the new place first, makes or shows where it goes, and only then closes the
//! tab it left, so the last tab of a window can be left without the window, or the app, going.

use super::LocalChartsApp;
use super::tabs::{SharedTabs, TabContent, TabSlot, TabState};
use crate::host::tab::window::TabWindowHost;
use crate::model::screener::place::{Destination, Place, Target};
use crate::model::tab::choice::{self, ChartTab, Choice};
use crate::model::tab::windows::WindowId;
use crate::ui::kit::{focus, popover};
use crate::ui::window::tab_bar::TabBarEvent;
use crate::ui::workspace::screener::Spot;
use crate::workspace::screener::{How, Outcome, Pick, Request, Screener, Seat};
use eframe::egui;

/// Initial size for a standalone detached Screener `TabWindow`: wide enough for its bar and
/// controls without crowding, while staying proportional to a side panel.
pub(super) const SCREENER_WINDOW_SIZE: egui::Vec2 = egui::vec2(560.0, 720.0);

/// A tab showing the app's screener.
pub(super) struct ScreenerTab {
    id: u64,
    screener: Screener,
}

/// What the screener's own tab is told about the rest of the app: the chart tabs its rows can
/// open in. Read before the tab is locked, since it reads every chart tab.
#[derive(Default)]
pub(super) struct Surroundings {
    tabs: Vec<Choice>,
    /// The one its rows open in now.
    target: Option<u64>,
    alone: bool,
}

impl ScreenerTab {
    pub(super) fn new(id: u64, screener: Screener) -> Self {
        Self { id, screener }
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn screener(&self) -> &Screener {
        &self.screener
    }

    /// Draws it over the whole tab, unless it is docked by now and this tab is about to close.
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, around: &Surroundings) -> Option<Request> {
        let placement = self.screener.placement();
        if placement.last == Place::Docked {
            return None;
        }
        let ctx = ui.ctx().clone();
        let typing = egui::Id::unique(("screener-tab", self.id));
        let modal = ctx.memory(|memory| memory.top_modal_layer().is_some());
        let escape = !modal
            && !popover::is_open(&ctx)
            && !focus::was_typing(&ctx, typing)
            && focus::escape_below_popups(&ctx);
        let outcome = self.screener.show(
            ui,
            Seat {
                spot: Spot {
                    place: placement.last,
                    tabs: &around.tabs,
                    chart_tab: placement.chart_tab,
                    target: around.target,
                    alone: around.alone,
                    ..Spot::default()
                },
                escape,
                ..Seat::default()
            },
        );
        focus::note_typing(&ctx, typing);
        match outcome? {
            Outcome::Ask(request) => Some(request),
            // Its tab has a close button, and nothing beside it wants the keys.
            Outcome::Close | Outcome::Release => None,
        }
    }
}

impl SharedTabs {
    /// The open chart tabs as a menu in the window `here` lists them.
    fn chart_tabs(&self, here: WindowId) -> Vec<ChartTab> {
        let mut found = Vec::new();
        for (index, (window, _)) in self.windows().snapshot().into_iter().enumerate() {
            for (position, tab) in window.tabs.iter().enumerate() {
                let Some(content) = self.content(*tab) else {
                    continue;
                };
                let Ok(content) = content.lock() else {
                    continue;
                };
                if let TabContent::Chart(workspace) = &*content
                    && workspace.takes_charts()
                {
                    found.push(ChartTab {
                        window: index + 1,
                        here: window.id == here,
                        position: position + 1,
                        ..workspace.tab_choice()
                    });
                }
            }
        }
        found
    }

    fn is_chart(&self, tab: u64) -> bool {
        self.content(tab).is_some_and(|content| {
            content.lock().is_ok_and(
                |content| matches!(&*content, TabContent::Chart(tab) if tab.takes_charts()),
            )
        })
    }

    /// The chart tab used last that is still open, else the one a window shows, else any.
    pub(super) fn last_chart(&self) -> Option<u64> {
        let windows = self.windows().snapshot();
        self.recent_charts()
            .into_iter()
            .chain(windows.iter().map(|(window, _)| window.active))
            .chain(windows.iter().flat_map(|(window, _)| window.tabs.clone()))
            .find(|tab| self.is_chart(*tab))
    }

    /// The chart tab a screener of its own tab opens its rows in.
    fn screener_target(&self, screener: &Screener) -> Option<u64> {
        screener
            .placement()
            .chart_tab
            .filter(|tab| self.is_chart(*tab))
            .or_else(|| self.last_chart())
    }

    pub(super) fn around_screener(&self, here: WindowId, screener: &Screener) -> Surroundings {
        let windows = self.windows();
        let target = self.screener_target(screener);
        Surroundings {
            tabs: choice::choices(&self.chart_tabs(here)),
            target,
            alone: windows.snapshot().len() == 1 && windows.tabs_of(here).len() == 1,
        }
    }

    /// Notes whether the screener's own tab, showing in `window`, has it to itself.
    pub(super) fn note_screener_window(&self, window: WindowId, screener: &Screener) {
        let windows = self.windows();
        let own = windows.tabs_of(window).len() == 1 && windows.snapshot().len() > 1;
        screener.note_place(if own { Place::Window } else { Place::Tab });
        screener.note_last_chart(self.last_chart());
    }

    /// Whether `window` holds only a screener, News or a panel while other windows are open:
    /// its close button closes that page, never the app.
    pub(super) fn is_page_window(&self, window: WindowId) -> bool {
        let [tab] = self.windows().tabs_of(window)[..] else {
            return false;
        };
        self.windows().snapshot().len() > 1
            && self.content(tab).is_some_and(|content| {
                content.lock().is_ok_and(|content| {
                    matches!(
                        &*content,
                        TabContent::Screener(_) | TabContent::News(_) | TabContent::SidePanel(_)
                    ) || matches!(&*content, TabContent::Chart(tab) if !tab.takes_charts())
                })
            })
    }
}

impl TabState {
    fn screener_tab(&self) -> Option<u64> {
        self.find(|content| matches!(content, TabContent::Screener(_)))
    }

    /// Records the source chart tab before moving the Screener into its own tab or window so
    /// results and one-click redock follow the originating chart, returning both that source tab
    /// and its stock feed for a first-time load.
    fn note_screener_source(
        &self,
        screener: &Screener,
        explicit_source: Option<u64>,
    ) -> (Option<u64>, Option<local_charts_market_core::DataSource>) {
        let placement = screener.placement();
        let focused = self.focused_tab();
        let source = explicit_source
            .filter(|&tab| self.shared().is_chart(tab))
            .or_else(|| {
                if placement.last == Place::Docked {
                    placement
                        .dock_tab
                        .filter(|&tab| self.shared().is_chart(tab))
                        .or_else(|| self.shared().is_chart(focused).then_some(focused))
                } else {
                    self.shared().is_chart(focused).then_some(focused)
                }
            })
            .or_else(|| self.shared().last_chart());
        if let Some(tab) = source {
            self.shared().note_recent_chart(tab);
            screener.note_last_chart(Some(tab));
            let feed = self.content(tab).and_then(|content| {
                let guard = content.lock().ok()?;
                match &*guard {
                    TabContent::Chart(workspace) => workspace.screener_feed(),
                    _ => None,
                }
            });
            (Some(tab), feed)
        } else {
            (None, None)
        }
    }

    /// Takes the screener to `to`. `blank` makes an empty chart tab, for a dock with no chart
    /// tab to be in.
    pub(super) fn move_screener(
        &mut self,
        ctx: &egui::Context,
        screener: &Screener,
        to: Destination,
        blank: impl FnOnce(&mut Self) -> TabSlot,
    ) {
        self.move_screener_from(ctx, screener, to, None, blank);
    }

    /// Like [`Self::move_screener`], with an explicit originating chart tab (used by the toolbar's
    /// Screener tab button so it targets the exact chart tab that clicked it without mutating dock
    /// placement mid-frame).
    pub(super) fn move_screener_from(
        &mut self,
        ctx: &egui::Context,
        screener: &Screener,
        to: Destination,
        explicit_source: Option<u64>,
        blank: impl FnOnce(&mut Self) -> TabSlot,
    ) {
        let own = self.screener_tab();
        match to {
            Destination::Dock(tab) => {
                let placement = screener.placement();
                let preferred = tab
                    .or(placement.chart_tab)
                    .or(placement.dock_tab)
                    .unwrap_or(0);
                let target = tab
                    .filter(|&id| self.shared().is_chart(id))
                    .or_else(|| {
                        tab.is_none()
                            .then_some(placement.chart_tab)
                            .flatten()
                            .filter(|&id| self.shared().is_chart(id))
                    })
                    .or_else(|| {
                        super::side_panel::chart_tab_for_dock(
                            self.shared(),
                            own.unwrap_or(0),
                            preferred,
                        )
                    });
                let tab = match target {
                    Some(tab) => tab,
                    None => {
                        let slot = blank(self);
                        let id = slot.id();
                        self.register(slot, None);
                        id
                    }
                };
                self.with_chart(tab, |workspace| {
                    workspace.set_screener(screener);
                    // The tab asked for it itself, and has it: only its old tab is left to close.
                    if !screener.docked_in(tab) {
                        workspace.dock_screener(true);
                    }
                });
                self.show(ctx, tab);
                if let Some(own) = own {
                    self.windows().close_tab(own);
                    self.drop_closed(ctx);
                }
            }
            Destination::Tab => {
                let (source, feed) = self.note_screener_source(screener, explicit_source);
                let source_window = source.and_then(|tab| self.window_of(tab));
                screener.undock_from(Place::Tab, feed);
                let id = own.unwrap_or_else(|| {
                    let id = self.allocate_id();
                    let tab = ScreenerTab::new(id, screener.clone());
                    self.register(
                        TabSlot::new(TabContent::Screener(Box::new(tab))),
                        source_window,
                    );
                    id
                });
                self.join_the_charts(id);
                self.show(ctx, id);
            }
            Destination::Window => {
                let (_, feed) = self.note_screener_source(screener, explicit_source);
                screener.undock_from(Place::Window, feed);
                let id = match own {
                    Some(id) => {
                        if let Some(window) = self.window_of(id)
                            && self.windows().tabs_of(window).len() > 1
                        {
                            self.windows().detach_tab_sized(id, SCREENER_WINDOW_SIZE);
                        }
                        id
                    }
                    None => {
                        let id = self.allocate_id();
                        let tab = ScreenerTab::new(id, screener.clone());
                        let slot = TabSlot::new(TabContent::Screener(Box::new(tab)));
                        self.track(slot);
                        self.windows().new_window_sized(id, SCREENER_WINDOW_SIZE);
                        id
                    }
                };
                self.show(ctx, id);
            }
        }
        self.repaint_windows(ctx);
    }

    pub(super) fn window_of(&self, tab: u64) -> Option<WindowId> {
        self.windows()
            .snapshot()
            .into_iter()
            .find(|(window, _)| window.tabs.contains(&tab))
            .map(|(window, _)| window.id)
    }

    /// Brings the screener's tab back from a window it has to itself.
    fn join_the_charts(&self, tab: u64) {
        let Some(own) = self.window_of(tab) else {
            return;
        };
        if let Some(window) = self.charts_window(own) {
            self.windows()
                .apply(own, vec![TabBarEvent::MoveToWindow { tab, window }]);
        }
    }

    fn with_chart(&self, tab: u64, f: impl FnOnce(&mut crate::workspace::ChartWorkspace)) {
        if let Some(content) = self.content(tab)
            && let Ok(mut content) = content.lock()
            && let TabContent::Chart(workspace) = &mut *content
        {
            f(workspace);
        }
    }

    /// Takes up the chart tab the last session used last, behind any used since the launch.
    pub(super) fn resume_last_chart(&self, screener: &Screener) {
        if let Some(tab) = screener.placement().last_chart
            && self.shared().is_chart(tab)
        {
            self.shared().note_older_chart(tab);
        }
    }

    /// The window a chart tab made for the screener joins: the charts' where the screener has
    /// its window to itself, which stays its own, and `None`, the one in front, anywhere else.
    pub(super) fn window_for_new_chart(&self) -> Option<WindowId> {
        self.charts_window(self.window_of(self.screener_tab()?)?)
    }

    /// Where the tab in the window `own` goes to be among the charts, if it is alone there: the
    /// window of the chart tab used last, else any other.
    pub(super) fn charts_window(&self, own: WindowId) -> Option<WindowId> {
        if self.windows().tabs_of(own).len() > 1 {
            return None;
        }
        let used = self
            .shared()
            .last_chart()
            .and_then(|chart| self.window_of(chart));
        let windows = self.windows().snapshot();
        used.into_iter()
            .chain(windows.iter().map(|(window, _)| window.id))
            .find(|window| *window != own)
    }

    /// Opens `slot`, a new chart tab, and has the rows open in it from now on. The person stays
    /// in the screener.
    pub(super) fn connect_new_chart(&mut self, screener: &Screener, slot: TabSlot) {
        let focused = self.windows().focused_tab();
        screener.connect(Some(slot.id()));
        let window = self.window_for_new_chart();
        self.register(slot, window);
        if let Some(tab) = focused {
            self.windows().select_tab(tab);
        }
    }

    /// Opens a row of a screener that has a tab of its own, in the chart tab it is connected to.
    /// That tab comes to the front unless it is on screen already, beside the screener. Hands
    /// the row back when there is no chart tab to open it in.
    pub(super) fn open_screened(
        &self,
        ctx: &egui::Context,
        screener: &Screener,
        pick: Pick,
    ) -> Option<Pick> {
        let Some(tab) = self.shared().screener_target(screener) else {
            return Some(pick);
        };
        self.with_chart(tab, |workspace| workspace.open_screened(pick, ctx));
        if self.windows().is_showing(tab) {
            if let Some(window) = self.window_of(tab) {
                ctx.request_repaint_of(TabWindowHost::viewport_id(window));
            }
        } else {
            self.show(ctx, tab);
        }
        None
    }

    /// The toolbar's button and the shortcut, from any tab: shows the screener where it was
    /// last, or puts a docked one away.
    pub(super) fn toggle_screener(
        &mut self,
        ctx: &egui::Context,
        screener: &Screener,
        keys: bool,
        blank: impl FnOnce(&mut Self) -> TabSlot,
    ) {
        match screener.placement().last {
            Place::Docked => {
                let focused = self.focused_tab();
                if self.shared().is_chart(focused) {
                    self.with_chart(focused, |workspace| {
                        workspace.set_screener(screener);
                        workspace.toggle_screener(keys);
                    });
                    self.repaint_windows(ctx);
                } else {
                    let tab = self.shared().last_chart();
                    self.move_screener(ctx, screener, Destination::Dock(tab), blank);
                }
            }
            place => match self.screener_tab() {
                Some(tab) => self.show(ctx, tab),
                None => {
                    let to = if place == Place::Window {
                        Destination::Window
                    } else {
                        Destination::Tab
                    };
                    self.move_screener(ctx, screener, to, blank);
                }
            },
        }
    }
}

impl LocalChartsApp {
    pub(super) fn screener_request(&mut self, request: Request, ctx: &egui::Context) {
        let screener = self.screener.clone();
        let maker = self.blank_tabs();
        match request {
            Request::Toggle { keys } => self.tabs.toggle_screener(ctx, &screener, keys, maker),
            Request::OpenTab { source } => {
                self.tabs
                    .move_screener_from(ctx, &screener, Destination::Tab, Some(source), maker)
            }
            Request::Move(to) => self.tabs.move_screener(ctx, &screener, to, maker),
            Request::Connect(Target::LastUsed) => screener.connect(None),
            Request::Connect(Target::Tab(tab)) => screener.connect(Some(tab)),
            Request::Connect(Target::New) => {
                let slot = maker(&mut self.tabs);
                self.tabs.connect_new_chart(&screener, slot);
            }
            Request::Open(pick) => {
                let pick = if pick.how == How::NewTab {
                    Some(pick)
                } else {
                    self.tabs.open_screened(ctx, &screener, pick)
                };
                if let Some(pick) = pick {
                    let window = self.tabs.window_for_new_chart();
                    let tab = self.add_market_tab(pick.item, None, window, ctx);
                    if window.is_some() {
                        self.tabs.show(ctx, tab);
                    }
                }
            }
            Request::SecSettings => {
                self.open_settings_page(ctx, crate::host::settings::SettingsHost::open_sec_edgar);
            }
        }
        self.tabs.repaint_windows(ctx);
    }
}
