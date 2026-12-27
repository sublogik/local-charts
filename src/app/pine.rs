use super::LocalChartsApp;

use super::tabs::TabContent;
use super::tabs::TabSlot;
use crate::pine_studio::PineStudio;
use eframe::egui;
use local_charts_market_core::lock::lock;

impl LocalChartsApp {
    /// The focused tab's Pine Studio, if that is what has the keyboard, for the Edit menu.
    pub(super) fn with_focused_pine_studio<R>(
        &self,
        f: impl FnOnce(&mut PineStudio) -> R,
    ) -> Option<R> {
        let focused = self.tabs.focused_tab();
        for tab in self.tabs.slots() {
            let Ok(mut content) = tab.content.lock() else {
                continue;
            };
            if let TabContent::Pine(pine) = &mut *content
                && pine.id() == focused
            {
                return Some(f(pine));
            }
        }
        None
    }

    pub(super) fn open_pine(&mut self, ctx: &egui::Context) {
        if let Some(id) = self
            .tabs
            .find(|content| matches!(content, TabContent::Pine(_)))
        {
            self.tabs.show(ctx, id);
            return;
        }

        self.create_editor_tab(None, false);
    }

    pub(super) fn create_editor_tab(
        &mut self,
        document: Option<crate::pine_studio::Document>,
        window: bool,
    ) {
        let id = self.tabs.allocate_id();
        let studio = PineStudio::new(id, self.store.clone(), self.editor_themes.clone())
            .in_tabs(&self.editor_tabs, document);
        let slot = TabSlot::new(TabContent::Pine(Box::new(studio)));
        self.tabs.register(slot, None);
        if window {
            self.tabs.windows().detach_active();
        }
    }

    /// Opens the Pine Studio (the tab there already is, or a new one) on a log message's call.
    pub(super) fn open_pine_source(
        &mut self,
        ctx: &egui::Context,
        target: &crate::model::pine::logs_view::SourceTarget,
    ) {
        // A log may refer to a hidden editor, including one restored in another window.
        let owner = target
            .script_id
            .as_deref()
            .and_then(|id| self.editor_tabs.owner(id));
        let id = owner.or_else(|| {
            self.tabs
                .find(|content| matches!(content, TabContent::Pine(_)))
        });
        let id = match id {
            Some(id) => {
                self.tabs.show(ctx, id);
                id
            }
            None => {
                self.create_editor_tab(Some(crate::pine_studio::Document::Library), false);
                let Some(id) = self
                    .tabs
                    .find(|content| matches!(content, TabContent::Pine(_)))
                else {
                    return;
                };
                id
            }
        };
        if let Some(tab) = self.tabs.slots().iter().find(|slot| slot.id() == id)
            && let Ok(mut content) = tab.content.lock()
            && let TabContent::Pine(pine) = &mut *content
        {
            pine.reveal_source(target);
        }
    }

    /// The first chart tab's focused chart identity, for the Pine integration.
    pub(super) fn focused_pine_target(&self) -> Option<crate::workspace::PineChartTarget> {
        for tab in self.tabs.slots() {
            if let Ok(content) = tab.content.lock()
                && let TabContent::Chart(workspace) = &*content
            {
                return workspace.focused_pine_target();
            }
        }
        None
    }

    /// One-time compatibility check against the restored layout. An unrelated chart opened
    /// later must never silently turn a dormant webhook back on.
    pub(super) fn migrate_pine_alerts(&mut self) {
        if !std::mem::take(&mut self.check_legacy_alerts) {
            return;
        }
        let rows = lock(&self.store).pine_subscriptions_cached();
        if !rows.iter().any(|a| a.snapshot.is_none() && a.is_active()) {
            return;
        }
        let mut charts = Vec::new();
        for tab in self.tabs.slots() {
            if let Ok(content) = tab.content.lock()
                && let TabContent::Chart(workspace) = &*content
            {
                charts.extend(workspace.legacy_alert_charts());
            }
        }
        let confirmed = crate::host::pine::subscription::confirmed_legacy(&rows, &charts);
        let store = self.store.clone();
        crate::service::work_queue::submit(move || {
            use crate::model::alert::pine::{PineAlertSelector, PineAlertSnapshot};
            for row in rows
                .iter()
                .filter(|row| row.snapshot.is_none() && row.is_active())
            {
                if !lock(&store)
                    .begin_pine_alert_migration(row.id)
                    .unwrap_or(false)
                    || !confirmed.contains(&row.id)
                {
                    continue;
                }
                let program = local_charts_pine::compiler::compile(
                    &row.source,
                    Default::default(),
                    &crate::store::scripts::registry::LibraryRegistry,
                );
                if !program
                    .alert_capabilities()
                    .supports(PineAlertSelector::LegacyAll)
                {
                    continue;
                }
                let mut migrated = row.clone();
                migrated.snapshot = Some(PineAlertSnapshot {
                    selector: PineAlertSelector::LegacyAll,
                    construction: crate::host::pine::subscription::legacy_origin(row, &charts)
                        .and_then(|c| c.construction),
                    libraries: program.alert_libraries(),
                    revision: 1,
                    desktop: true,
                    sound: true,
                    ..Default::default()
                });
                let _ = lock(&store).migrate_pine_alert(row, &migrated);
            }
        });
    }
}
