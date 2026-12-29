//! Autosave: the debounce that writes a named layout once it has sat unchanged.

use crate::i18n::tr;
use crate::model::{LayoutSnapshot, SavedView};
use crate::workspace::ChartWorkspace;
use eframe::egui;
use std::time::{Duration, Instant};

/// How long the layout must sit unchanged before an autosave-enabled layout is written.
const AUTOSAVE_DELAY: Duration = Duration::from_secs(2);

/// How often the app looks at a tab that draws no frames of its own.
const UNSEEN_INTERVAL: Duration = Duration::from_secs(1);

/// What the debounce wants done this frame.
#[derive(Debug, Eq, PartialEq)]
enum AutosaveStep {
    Nothing,
    /// Check again after this long.
    Wait(Duration),
    Save,
}

/// The debounce behind autosave. `armed` is the last layout seen dirty; `due` is when it gets
/// written, or `None` once it has been tried, so an unchanged layout is never retried in a loop.
#[derive(Default)]
pub(in crate::workspace) struct AutosaveState {
    armed: Option<LayoutSnapshot>,
    due: Option<Instant>,
    /// When the layout was last looked at, by the tab's own frame or by the app for a tab that
    /// draws none.
    looked: Option<Instant>,
    /// The last autosave did not reach disk; the layout is still dirty.
    pub(in crate::workspace) failed: bool,
}

impl AutosaveState {
    /// Advances the debounce: an edit restarts the countdown, and a layout that has sat unchanged
    /// for [`AUTOSAVE_DELAY`] is due. Once tried, a layout is not retried until it changes again.
    fn step(
        &mut self,
        dirty: bool,
        enabled: bool,
        snapshot: impl FnOnce() -> LayoutSnapshot,
        now: Instant,
    ) -> AutosaveStep {
        if !dirty || !enabled {
            self.armed = None;
            self.due = None;
            return AutosaveStep::Nothing;
        }
        let snapshot = snapshot();
        if self.armed.as_ref() != Some(&snapshot) {
            self.armed = Some(snapshot);
            self.due = Some(now + AUTOSAVE_DELAY);
        }
        match self.due {
            None => AutosaveStep::Nothing,
            Some(due) if now < due => AutosaveStep::Wait(due - now),
            Some(_) => {
                self.due = None;
                AutosaveStep::Save
            }
        }
    }
}

impl ChartWorkspace {
    pub(in crate::workspace) fn autosave_enabled(&self) -> bool {
        self.active_view()
            .is_some_and(|view| view.autosave == Some(true))
    }

    pub(in crate::workspace) fn set_autosave(&mut self, enabled: bool) {
        match self.update_active_view(|view| view.autosave = enabled.then_some(true)) {
            Ok(()) => self.layout.autosave = AutosaveState::default(),
            Err(error) => {
                self.layout.error = Some(tr!("Couldn’t change Autosave: {error}", error = error));
            }
        }
    }

    /// Runs once a frame: arms the debounce while an autosave layout has unsaved edits, and
    /// writes it once it has sat unchanged for [`AUTOSAVE_DELAY`].
    pub(in crate::workspace) fn tick_autosave(
        &mut self,
        ctx: &egui::Context,
        dirty: bool,
        enabled: bool,
    ) {
        let now = Instant::now();
        let mut state = std::mem::take(&mut self.layout.autosave);
        state.looked = Some(now);
        let step = state.step(dirty, enabled, || self.layout_snapshot(), now);
        self.layout.autosave = state;
        match step {
            AutosaveStep::Nothing => {}
            AutosaveStep::Wait(remaining) => ctx.request_repaint_after(remaining),
            AutosaveStep::Save => self.layout.autosave.failed = !self.save_active(false),
        }
    }

    /// [`Self::tick_autosave`] for a tab that draws no frames: one behind another tab or in a
    /// minimized window, which Tab Linking, the assistant and scripts change all the same.
    pub fn tick_autosave_unseen(&mut self, ctx: &egui::Context) {
        let Some(id) = self.layout.active_view_id else {
            return;
        };
        let looked = self.layout.autosave.looked;
        if looked.is_some_and(|looked| looked.elapsed() < UNSEEN_INTERVAL) {
            return;
        }
        let enabled = self.layout_index().autosave.contains(&id);
        let dirty = enabled && self.is_dirty();
        self.tick_autosave(ctx, dirty, enabled);
    }

    /// Writes a pending autosave now, before the layout changes. False means the layout is still
    /// dirty on disk, and an alert says why.
    pub fn flush_autosave(&mut self) -> bool {
        let written = self.write_waiting();
        if let Err(error) = &written {
            self.report_unsaved(error);
        }
        written.is_ok()
    }

    /// Writes a pending autosave as the app quits. False means it could not be written; the app
    /// asks about that itself.
    pub fn flush_for_exit(&mut self) -> bool {
        self.write_waiting().is_ok()
    }

    /// Writes a pending autosave as the tab closes. False means it could not be written: the tab
    /// has to stay open, and asks whether to close it all the same
    /// ([`Self::take_close_anyway`]).
    pub fn begin_close(&mut self) -> bool {
        self.layout.close_failed = self.write_waiting().err();
        self.layout.close_failed.is_none()
    }

    /// Whether the user chose to close the tab without the edits that could not be saved.
    pub fn take_close_anyway(&mut self) -> bool {
        std::mem::take(&mut self.layout.close_anyway)
    }

    fn write_waiting(&mut self) -> Result<(), String> {
        self.layout.autosave.due = None;
        let Some(id) = self.layout.active_view_id else {
            return Ok(());
        };
        if !self.is_dirty() {
            return Ok(());
        }
        let result = match self.active_view() {
            Some(view) if view.autosave == Some(true) => self.write_active(&view),
            Some(_) => Ok(()),
            // Deleted elsewhere, there is no layout to write; one that cannot be read may have
            // Autosave on.
            None => self
                .store
                .lock()
                .map_err(|error| error.to_string())
                .and_then(|store| match store.has_saved_view(id) {
                    Ok(false) => Ok(()),
                    Ok(true) => store
                        .documents_strict::<SavedView>("saved_view")
                        .map(|_| ())
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error.to_string()),
                }),
        };
        self.layout.autosave.failed = result.is_err();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::chart::price_scale::PriceScaleMode;
    use local_charts_market_core::{DataSource, Timeframe};

    fn snapshot(logarithmic: bool) -> LayoutSnapshot {
        LayoutSnapshot {
            timeframe: Timeframe::HOUR_1,
            configs: vec![crate::model::ChartConfig {
                session: Default::default(),
                dividend_adjusted: false,
                extended_days: false,
                timeframe: None,
                id: 1,
                symbol: "BTCUSDT".into(),
                source: DataSource::Binance,
                scale_mode: PriceScaleMode::from_log_flag(logarithmic),
                scale_inverted: false,
                price_bar_ratio: None,
                appearance: crate::model::ChartAppearance::default(),
                card: None,
                overlays: Default::default(),
                studies: None,
            }],
            columns: vec![vec![1]],
            sizes: Vec::new(),
            sync: Default::default(),
        }
    }

    #[test]
    fn autosave_waits_for_the_layout_to_sit_still_then_saves_once() {
        let mut state = AutosaveState::default();
        let start = Instant::now();
        assert_eq!(
            state.step(true, true, || snapshot(false), start),
            AutosaveStep::Wait(AUTOSAVE_DELAY)
        );
        // An edit one second in restarts the countdown.
        let edited = start + Duration::from_secs(1);
        assert_eq!(
            state.step(true, true, || snapshot(true), edited),
            AutosaveStep::Wait(AUTOSAVE_DELAY)
        );
        // Unchanged since, the layout is due once the delay has passed.
        let due = edited + AUTOSAVE_DELAY;
        assert_eq!(
            state.step(
                true,
                true,
                || snapshot(true),
                due - Duration::from_millis(1)
            ),
            AutosaveStep::Wait(Duration::from_millis(1))
        );
        assert_eq!(
            state.step(true, true, || snapshot(true), due),
            AutosaveStep::Save
        );
        // Tried once: a failed write is not retried every frame, only after the next edit.
        assert_eq!(
            state.step(true, true, || snapshot(true), due + Duration::from_secs(5)),
            AutosaveStep::Nothing
        );
        assert_eq!(
            state.step(true, true, || snapshot(false), due + Duration::from_secs(6)),
            AutosaveStep::Wait(AUTOSAVE_DELAY)
        );
    }

    #[test]
    fn autosave_stays_idle_for_clean_layouts_and_layouts_with_it_off() {
        let mut state = AutosaveState::default();
        let now = Instant::now();
        assert_eq!(
            state.step(false, true, || snapshot(true), now),
            AutosaveStep::Nothing
        );
        assert_eq!(
            state.step(true, false, || snapshot(true), now),
            AutosaveStep::Nothing
        );
        assert!(state.armed.is_none() && state.due.is_none());
        // Going clean (saved by hand) drops a pending countdown.
        state.step(true, true, || snapshot(true), now);
        assert!(state.due.is_some());
        state.step(false, true, || snapshot(true), now);
        assert!(state.due.is_none());
    }
}
