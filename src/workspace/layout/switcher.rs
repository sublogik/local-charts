//! Commands from the saved-layout library. Previewing never restores a chart, changes
//! the active tab or records an open. All switches use the normal unsaved-edits flow.

use super::{ChartWorkspace, NamePrompt, SavedView, SyncedDrawing, new_id, now_ms};
use crate::host::tradingview::Start;
use crate::i18n::tr;
use crate::store::Store;
use crate::ui::workspace::layout_switcher::{self, Action, Input, State};
use eframe::egui;

/// What the confirmation actually covers. A concurrent writer can change both.
pub(super) struct Deletion {
    view: SavedView,
    template: bool,
    shared: Vec<SyncedDrawing>,
}

pub(super) fn unavailable() -> String {
    tr!("The layout changed or is no longer available.").to_owned()
}

impl ChartWorkspace {
    pub(in crate::workspace) fn open_layout_switcher(&mut self, ctx: &egui::Context) {
        self.layout.switcher = Some(State::new(self.layout.active_view_id()));
        ctx.request_repaint();
    }

    pub(super) fn show_layout_switcher(&mut self, ctx: &egui::Context) {
        if let Some(pending) = &self.layout.deleting {
            if let Some(confirmed) =
                layout_switcher::confirm_delete(ctx, self.id, &pending.view.name)
            {
                if let Some(pending) = self.layout.deleting.take()
                    && confirmed
                {
                    self.delete_confirmed(*pending);
                }
                ctx.request_repaint();
            }
            return;
        }
        let Some(mut state) = self.layout.switcher.take() else {
            return;
        };
        let index = self.layout_index();
        let active = self.layout.active_view_id();
        let autosave = active.is_some() && self.layout.autosave_on;
        let input = Input {
            tab: self.id,
            layouts: if state.templates {
                &index.templates
            } else {
                &index.layouts
            },
            templates: state.templates,
            active: if state.templates { None } else { active },
            autosave,
            failed: self.layout.autosave_failed(),
            candles: &|pane| {
                self.charts
                    .iter()
                    .find_map(|chart| {
                        chart
                            .layout_candles(pane, self.replay.cut_for(chart, self.shared_timeframe))
                    })
                    .unwrap_or_default()
            },
        };
        let action = state.show(ctx, &input);
        if let Some(action) = action {
            ctx.request_repaint();
            match action {
                Action::Close => return,
                Action::ToggleTemplates => {
                    state = if state.templates {
                        State::new(active)
                    } else {
                        State::templates(None)
                    };
                }
                Action::Open(id) if state.templates => return self.request_template(id, ctx),
                Action::Open(id) => return self.request_open_saved_view(id, ctx),
                Action::New => return self.request_new_layout(ctx),
                Action::Save if state.templates => self.open_name_prompt(NamePrompt::Template, ctx),
                Action::Save => return self.request_save(ctx),
                Action::Import => return self.open_tradingview_import(Start::Welcome, ctx),
                Action::Autosave => self.set_autosave(!autosave),
                Action::Rename(id, original) => {
                    self.open_name_prompt(NamePrompt::Rename { id, original }, ctx);
                }
                Action::Delete(id) => self.ask_delete(id, state.templates),
                Action::MakeCopy(id, name) => {
                    // Copying the active layout has always included the unsaved edits.
                    let current = (active == Some(id) && self.is_dirty())
                        .then(|| self.build_view(id, name.clone(), 0, None, None).preview());
                    state.begin_copy(&name, current);
                }
                Action::SaveCopy(id, name) => {
                    if active == Some(id) {
                        self.copy_layout(name);
                        if self.layout.error.is_none() {
                            return;
                        }
                    } else {
                        match self.copy_saved(id, name) {
                            Ok(new_id) => {
                                self.empty_page.data = None;
                                state = State::new(Some(new_id));
                            }
                            Err(error) => self
                                .layout
                                .report(tr!("Couldn’t save the layout: {error}", error = error)),
                        }
                    }
                }
            }
        }
        self.layout.switcher = Some(state);
    }

    /// The selected row can move or disappear while the sheet is up. Read it under
    /// the write lock and use the same strict single-row edits as the active layout.
    fn change_saved(
        &self,
        id: u64,
        change: impl FnOnce(&Store, SavedView) -> rusqlite::Result<()>,
    ) -> Result<(), String> {
        let store = self.store.lock().map_err(|err| err.to_string())?;
        store
            .in_transaction(|| change(&store, store.saved_view_for_edit(id)?))
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => unavailable(),
                error => error.to_string(),
            })
    }

    pub(super) fn rename_layout(&mut self, id: u64, original: &str, name: String) {
        let result = self.change_saved(id, |store, mut view| {
            if view.name != original {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            view.name = name.clone();
            store.put_layout(view)
        });
        match result {
            Ok(()) => {
                self.empty_page.data = None;
                if self.layout.active_view_id() == Some(id) {
                    self.layout.active_view_name = Some(name);
                }
            }
            Err(error) => self
                .layout
                .report(tr!("Couldn’t rename the layout: {error}", error = error)),
        }
    }

    /// Fork a saved row without loading it over the active workspace or sharing
    /// its layout-scoped drawing ids. Everything commits in the same transaction.
    fn copy_saved(&self, source: u64, name: String) -> Result<u64, String> {
        let id = new_id();
        self.change_saved(source, |store, mut copy| {
            copy.id = id;
            copy.name = name;
            copy.created_at_ms = now_ms();
            copy.last_opened_at_ms = None;
            store.put_layout(copy)?;
            self.write_new_layout_drawings(store, id, Some(source))
        })?;
        Ok(id)
    }

    fn ask_delete(&mut self, id: u64, template: bool) {
        let result = self
            .store
            .lock()
            .map_err(|err| err.to_string())
            .and_then(|store| {
                let (view, shared) = if template {
                    (
                        store.layout_template(id).ok_or_else(unavailable)?,
                        Vec::new(),
                    )
                } else {
                    let view = store.saved_view(id).ok_or_else(unavailable)?;
                    let shared = Self::shared_within(&store, id).map_err(|err| err.to_string())?;
                    (view, shared)
                };
                Ok(Box::new(Deletion {
                    view,
                    shared,
                    template,
                }))
            });
        match result {
            Ok(request) => self.layout.deleting = Some(request),
            Err(error) => self
                .layout
                .report(tr!("Couldn’t delete the layout: {error}", error = error)),
        }
    }

    fn delete_confirmed(&mut self, pending: Deletion) {
        if pending.template {
            self.delete_template(&pending.view);
            return;
        }
        let id = pending.view.id;
        let result = self.change_saved(id, |store, view| {
            if view != pending.view || Self::shared_within(store, id)? != pending.shared {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            store.delete_layout(id)
        });
        if let Err(error) = result {
            self.layout
                .report(tr!("Couldn’t delete the layout: {error}", error = error));
            return;
        }
        if self.layout.active_view_id() == Some(id) {
            self.become_unnamed(pending.shared);
        }
        // Only our own confirmed deletion should move the selection. If a row
        // disappears elsewhere, the next key must never act on its neighbour.
        let active = self.layout.active_view_id();
        if let Some(state) = &mut self.layout.switcher {
            *state = State::new(active);
        }
        self.empty_page.data = None;
        self.follow_shared_drawings();
    }

    #[cfg(test)]
    pub(in crate::workspace) fn delete_saved_view(&mut self, id: u64) {
        self.ask_delete(id, false);
        if let Some(pending) = self.layout.deleting.take() {
            self.delete_confirmed(*pending);
        }
    }
}
