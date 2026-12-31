//! Slots in tabs and windows of their own: moving a content out of its layout and back, the link
//! groups the two still share, the sleep of what no window shows, and putting a tab back in its
//! window after a version without panels has run.

use super::LocalChartsApp;
use super::session::PersistedTab;
use super::tabs::{TabContent, TabSlot, TabState};
use crate::model::tab::desktop::{self, Desktop, Strip};
use crate::model::tab::windows::TabId;
use crate::store::Store;
use crate::ui::window::tab_bar::TabBarEvent;
use crate::workspace::ChartWorkspace;
use crate::workspace::panel::{Destination, Request, SharedLarder};
use eframe::egui;
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

/// Where the tabs with panels were when this version last saved the session. An older version
/// saves the arrangement of the windows without them.
pub(super) const DESKTOP_KEY: &str = "session.panels.v1";

impl TabState {
    fn in_chart<R>(&self, tab: u64, f: impl FnOnce(&mut ChartWorkspace) -> R) -> Option<R> {
        let content = self.content(tab)?;
        let mut content = content.lock().ok()?;
        match &mut *content {
            TabContent::Chart(workspace) => Some(f(workspace)),
            TabContent::Portfolio(_)
            | TabContent::Pine(_)
            | TabContent::Screener(_)
            | TabContent::News(_)
            | TabContent::Account(_)
            | TabContent::SidePanel(_) => None,
        }
    }

    /// Does what the slots of `tab` asked for. `blank` makes an empty chart tab.
    pub(super) fn panel_request(
        &mut self,
        ctx: &egui::Context,
        tab: u64,
        request: Request,
        blank: impl FnOnce(&mut Self) -> TabSlot,
    ) {
        match request {
            Request::CloseTab => {
                if self.in_chart(tab, |workspace| workspace.is_spent()) == Some(true) {
                    self.request_close(ctx, tab);
                }
            }
            Request::Move { content, to } => self.move_content(ctx, tab, content, to, blank),
            Request::Receive { from, content } => self.hand_over(ctx, from, content, tab),
            // The app opens it, see `LocalChartsApp::panel_request`.
            Request::Show(_) => {}
        }
        self.repaint_windows(ctx);
    }

    fn move_content(
        &mut self,
        ctx: &egui::Context,
        from: u64,
        content: u64,
        to: Destination,
        blank: impl FnOnce(&mut Self) -> TabSlot,
    ) {
        // What the slot may do depends on what stands in the other tabs at this moment.
        self.meet_homes();
        let Some((home, alone, contents)) = self.in_chart(from, |workspace| {
            (
                workspace.can_go_home().then(|| workspace.link_home()),
                workspace.is_alone(),
                workspace.content_count(),
            )
        }) else {
            return;
        };
        if to == Destination::Home {
            let Some(home) = home else {
                return;
            };
            let plain = self.in_chart(from, |workspace| workspace.is_plain_chart(content));
            self.in_chart(home, |workspace| {
                workspace.offer(from, content, plain == Some(true), ctx);
            });
            self.show(ctx, home);
            return;
        }
        // The tab is that one content already: the whole tab moves.
        if alone && contents == 1 {
            if to == Destination::Window
                && let Some(window) = self.window_of(from)
                && self.windows().tabs_of(window).len() > 1
            {
                self.windows()
                    .apply(window, vec![TabBarEvent::MoveToNewWindow(from)]);
            }
            return;
        }
        // The new tab is there before the content leaves the old one.
        let slot = blank(self);
        let id = slot.id();
        let Some(parcel) = self
            .in_chart(from, |workspace| workspace.give_up(content))
            .flatten()
        else {
            return;
        };
        if let Ok(mut held) = slot.content.lock()
            && let TabContent::Chart(workspace) = &mut *held
        {
            workspace.open_alone(parcel, ctx);
        }
        let window = self.window_of(from);
        match (to, window) {
            (Destination::Window, Some(source)) => {
                self.track(slot);
                self.windows().new_window(source, id);
            }
            (_, window) => self.register(slot, window),
        }
        self.meet_homes();
        self.show(ctx, id);
    }

    /// Moves a content of `from` into `to`, which said it can take it.
    fn hand_over(&mut self, ctx: &egui::Context, from: u64, content: u64, to: u64) {
        // Its layout may have gone from there since, and knows the last of its drawings now.
        self.meet_homes();
        let home = self.in_chart(from, |workspace| {
            workspace.can_go_home().then(|| workspace.link_home())
        });
        if home.flatten() != Some(to) {
            return;
        }
        let Some(parcel) = self
            .in_chart(from, |workspace| workspace.give_up(content))
            .flatten()
        else {
            return;
        };
        self.in_chart(to, |workspace| workspace.receive(parcel, ctx));
        if self.in_chart(from, |workspace| workspace.is_spent()) == Some(true) {
            self.request_close(ctx, from);
        }
        self.show(ctx, to);
    }

    /// Has every slot that left its layout and that layout agree: on the switches of the link groups
    /// and on the drawings of a layout that was never saved. What was done in a slot's tab goes
    /// first, then what the layout says. Tabs are locked one at a time.
    pub(super) fn meet_homes(&self) {
        let mut edits = Vec::new();
        let mut homes = HashMap::new();
        let mut away = Vec::new();
        self.each_chart(|workspace| {
            let (id, home) = (workspace.id(), workspace.link_home());
            let made: BTreeMap<_, _> = workspace.take_group_edits().into_iter().collect();
            if !made.is_empty() {
                edits.push((home, made));
            }
            if home == id {
                homes.insert(id, workspace.standing());
            } else {
                away.push((id, home));
            }
        });
        for (home, made) in edits {
            if let Some(standing) = homes.get_mut(&home) {
                self.in_chart(home, |workspace| workspace.adopt_group_toggles(&made));
                standing.add_groups(made);
            }
        }
        for (tab, home) in &away {
            let there = homes.get(home);
            let edits = self.in_chart(*tab, |workspace| workspace.for_home(there));
            let (Some(edits), Some(there)) = (edits.flatten(), homes.get_mut(home)) else {
                continue;
            };
            if !edits.is_empty() {
                let told = self.in_chart(*home, |workspace| {
                    (workspace.take_from_away(edits), workspace.standing())
                });
                let Some((true, standing)) = told else {
                    continue;
                };
                *there = standing;
            }
            self.in_chart(*tab, |workspace| workspace.at_home(there));
        }
        for (tab, home) in away {
            let Some(there) = homes.get(&home) else {
                continue;
            };
            if self.in_chart(tab, |workspace| workspace.lags_behind(there)) == Some(true)
                && let Some(rows) = self.in_chart(home, |workspace| workspace.unsaved_drawings())
            {
                self.in_chart(tab, |workspace| workspace.take_home_drawings(rows, there));
            }
        }
    }

    /// Tells every slot in a tab of its own whether it has the window to itself.
    pub(super) fn note_own_windows(&self) {
        self.each_chart(|workspace| {
            if workspace.is_alone() {
                let window = self.window_of(workspace.id());
                let own = window.is_some_and(|window| self.windows().tabs_of(window).len() == 1);
                workspace.note_own_window(own);
            }
        });
    }

    /// A step to sleep for every tab no window shows, and the app's larder for all of them.
    pub(super) fn rest_hidden(&self, ctx: &egui::Context, larder: &SharedLarder, now: Instant) {
        for slot in self.slots() {
            let Ok(mut content) = slot.content.lock() else {
                continue;
            };
            let TabContent::Chart(workspace) = &mut *content else {
                continue;
            };
            workspace.set_larder(larder);
            if !self.windows().is_showing(workspace.id())
                && let Some(again) = workspace.rest_hidden(now)
            {
                ctx.request_repaint_after(again);
            }
        }
    }
}

impl LocalChartsApp {
    pub(super) fn panel_request(&mut self, tab: u64, request: Request, ctx: &egui::Context) {
        if let Request::Show(item) = request {
            match self.tabs.shared().last_chart() {
                Some(target) => {
                    self.tabs.in_chart(target, |workspace| {
                        workspace.show_market(&item, ctx);
                    });
                    self.tabs.show(ctx, target);
                }
                None => self.add_watchlist_tab(item, ctx),
            }
            return;
        }
        let blank = self.blank_tabs();
        self.tabs.panel_request(ctx, tab, request, blank);
    }
}

/// The visible desktop omits tabs this build could not open. Keep their old
/// places in the recovery copy so a newer build can restore them.
pub(super) fn save_desktop(
    store: &Store,
    desktop: &Desktop,
    kept: &[PersistedTab],
) -> rusqlite::Result<()> {
    if !kept.is_empty()
        && let Some(previous) = store.setting_strict::<Desktop>(DESKTOP_KEY)?
    {
        let mut complete = desktop.clone();
        let hidden: Vec<_> = kept.iter().map(PersistedTab::id).collect();
        put_back(&mut complete, &previous, &hidden);
        return store.set_setting(DESKTOP_KEY, &complete);
    }
    store.set_setting(DESKTOP_KEY, desktop)
}

/// The arrangement of the windows to start with, for the tabs `saved`.
pub(super) fn stored_desktop(store: &Store, saved: &[PersistedTab]) -> Desktop {
    let mut desktop = store.setting::<Desktop>(desktop::KEY).unwrap_or_default();
    if let Some(kept) = store.setting::<Desktop>(DESKTOP_KEY) {
        let panels: Vec<TabId> = saved
            .iter()
            .filter(|tab| matches!(tab, PersistedTab::Panels(_)))
            .map(PersistedTab::id)
            .collect();
        put_back(&mut desktop, &kept, &panels);
    }
    desktop
}

/// Puts the tabs named in `kept` (the arrangement when this version last saved) that `desktop`
/// does not know back in the windows and places they had. An older version keeps their rows and
/// leaves them out of its windows.
fn put_back(desktop: &mut Desktop, kept: &Desktop, ids: &[TabId]) {
    let known: Vec<TabId> = desktop
        .windows
        .iter()
        .flat_map(|window| window.tabs.iter().copied())
        .collect();
    let lost = |id: &TabId| ids.contains(id) && !known.contains(id);
    for old in &kept.windows {
        if !old.tabs.iter().any(lost) {
            continue;
        }
        // The window is the one that still has a tab it had; else it is made again.
        let window = desktop
            .windows
            .iter()
            .position(|window| old.tabs.iter().any(|tab| window.tabs.contains(tab)));
        let Some(window) = window else {
            let tabs: Vec<TabId> = old.tabs.iter().copied().filter(lost).collect();
            let active = if tabs.contains(&old.active) {
                old.active
            } else {
                tabs[0]
            };
            desktop.windows.push(Strip {
                tabs,
                active,
                frame: old.frame.clone(),
            });
            continue;
        };
        let strip = &mut desktop.windows[window];
        for (index, tab) in old.tabs.iter().enumerate() {
            if !lost(tab) {
                continue;
            }
            let after = old.tabs[..index]
                .iter()
                .rev()
                .find_map(|before| strip.tabs.iter().position(|held| held == before));
            strip.tabs.insert(after.map_or(0, |at| at + 1), *tab);
            if old.active == *tab {
                strip.active = *tab;
            }
        }
    }
    if let Some(focused) = kept.focused.filter(|id| lost(id)) {
        desktop.focused = Some(focused);
    }
}
