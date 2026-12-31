//! Autosave: the debounce that writes a named layout once it has sat unchanged.

use super::SaveMode;
use crate::i18n::tr;
use crate::model::LayoutSnapshot;
use crate::model::drawings::market::MarketDrawings;
use crate::workspace::ChartWorkspace;
use crate::workspace::chart::Chart;
use eframe::egui;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long the layout must sit unchanged before an autosave-enabled layout is written.
const AUTOSAVE_DELAY: Duration = Duration::from_secs(2);

/// A layout whose edits could not be written, and why.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnsavedLayout {
    pub name: String,
    pub error: String,
}

/// What the debounce wants done this frame.
#[derive(Debug, Eq, PartialEq)]
enum AutosaveStep {
    Nothing,
    /// Check again after this long.
    Wait(Duration),
    Save,
}

/// The debounce behind autosave. `armed`, with its drawings, is the last layout seen dirty; `due` is when it gets
/// written, or `None` once it has been tried, so an unchanged layout is never retried in a loop.
#[derive(Default)]
pub(in crate::workspace) struct AutosaveState {
    armed: Option<LayoutSnapshot>,
    /// The drawings of each chart as last seen dirty: the snapshot holds none.
    armed_drawings: HashMap<u64, MarketDrawings>,
    pub(super) due: Option<Instant>,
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
        charts: &[Chart],
        now: Instant,
    ) -> AutosaveStep {
        if !dirty || !enabled {
            self.armed = None;
            self.armed_drawings.clear();
            self.due = None;
            self.failed = false;
            return AutosaveStep::Nothing;
        }
        let snapshot = snapshot();
        let redrawn = self.arm_drawings(charts);
        if redrawn || self.armed.as_ref() != Some(&snapshot) {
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

    /// Notes the drawings the charts hold now. True when any differ from those noted before.
    fn arm_drawings(&mut self, charts: &[Chart]) -> bool {
        let mut redrawn = false;
        for chart in charts {
            let armed = self.armed_drawings.get(&chart.id);
            if armed.is_none_or(|armed| !chart.stored_drawings_are(armed)) {
                self.armed_drawings
                    .insert(chart.id, chart.stored_drawings());
                redrawn = true;
            }
        }
        redrawn
    }
}

impl ChartWorkspace {
    #[cfg(test)]
    pub(super) fn autosave_enabled(&self) -> bool {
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

    /// The app ticks every tab, including those behind other tabs or in minimized windows.
    /// Follow the stored layout first, in case a different window changed its drawings or
    /// Autosave choice since the last tick.
    pub(crate) fn tick_autosave(&mut self, ctx: &egui::Context, now: Instant) {
        if self.layout.active_view_id.is_none() {
            return;
        }
        self.follow_stored_layout();
        let enabled = self.layout.autosave_on;
        let dirty = enabled && self.is_dirty();
        let mut state = std::mem::take(&mut self.layout.autosave);
        let step = state.step(dirty, enabled, || self.layout_snapshot(), &self.charts, now);
        self.layout.autosave = state;
        match step {
            AutosaveStep::Nothing => {}
            AutosaveStep::Wait(remaining) => ctx.request_repaint_after(remaining),
            // Kept as `autosave.failed`: nobody asked for it, so no alert interrupts.
            AutosaveStep::Save => drop(self.write_active(SaveMode::Autosave)),
        }
    }

    /// Writes a pending autosave now, before the layout changes. On failure the tab keeps its
    /// edits and an alert says why.
    pub fn flush_autosave(&mut self) -> bool {
        self.save_active(SaveMode::Autosave)
    }

    /// Writes a pending autosave as the app quits, which asks about a failure itself.
    pub fn flush_for_exit(&mut self) -> Result<(), UnsavedLayout> {
        self.write_active(SaveMode::Autosave)
            .map_err(|error| UnsavedLayout {
                name: self.shown_layout_name(),
                error,
            })
    }

    /// Writes a pending autosave as the tab closes. False means it could not be written: the tab
    /// has to stay open, and asks whether to close it all the same
    /// ([`Self::take_close_anyway`]).
    pub fn begin_close(&mut self) -> bool {
        self.layout.close_failed = self.write_active(SaveMode::Autosave).err();
        self.layout.close_failed.is_none()
    }

    /// Whether the user chose to close the tab without the edits that could not be saved.
    pub fn take_close_anyway(&mut self) -> bool {
        std::mem::take(&mut self.layout.close_anyway)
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
                continuous_adjustment: Default::default(),
                close_basis: Default::default(),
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
            panels: None,
        }
    }

    #[test]
    fn autosave_waits_for_the_layout_to_sit_still_then_saves_once() {
        let mut state = AutosaveState::default();
        let start = Instant::now();
        assert_eq!(
            state.step(true, true, || snapshot(false), &[], start),
            AutosaveStep::Wait(AUTOSAVE_DELAY)
        );
        // An edit one second in restarts the countdown.
        let edited = start + Duration::from_secs(1);
        assert_eq!(
            state.step(true, true, || snapshot(true), &[], edited),
            AutosaveStep::Wait(AUTOSAVE_DELAY)
        );
        // Unchanged since, the layout is due once the delay has passed.
        let due = edited + AUTOSAVE_DELAY;
        assert_eq!(
            state.step(
                true,
                true,
                || snapshot(true),
                &[],
                due - Duration::from_millis(1)
            ),
            AutosaveStep::Wait(Duration::from_millis(1))
        );
        assert_eq!(
            state.step(true, true, || snapshot(true), &[], due),
            AutosaveStep::Save
        );
        // Tried once: a failed write is not retried every frame, only after the next edit.
        assert_eq!(
            state.step(
                true,
                true,
                || snapshot(true),
                &[],
                due + Duration::from_secs(5)
            ),
            AutosaveStep::Nothing
        );
        assert_eq!(
            state.step(
                true,
                true,
                || snapshot(false),
                &[],
                due + Duration::from_secs(6)
            ),
            AutosaveStep::Wait(AUTOSAVE_DELAY)
        );
    }

    /// Both tabs are on one layout and in one Tab Linking colour: the symbol changed in the tab in
    /// front follows in the hidden one, which is then written without having been shown.
    #[test]
    fn a_hidden_tab_that_follows_keeps_what_the_tab_in_front_saved() {
        use crate::model::watchlist::WatchlistInstrument;
        use crate::workspace::test_support::{chart_with_drawings, empty_workspace};
        let ctx = egui::Context::default();
        let mut front = empty_workspace(8);
        let chart = chart_with_drawings(&mut front, "BTCUSDT", &[]);
        assert!(front.save_named("Desk".to_owned(), Some(true)));
        let mut hidden = ChartWorkspace::restored(
            front.persisted(),
            front.watchlist.clone(),
            front.quote_book.clone(),
            front.quote_coordinator.clone(),
            front.store.clone(),
            &ctx,
        );
        front.charts[0].indicators.show_ema = true;
        assert!(front.flush_autosave());
        let other = WatchlistInstrument::from_market(DataSource::Binance, "ETHUSDT", "ETHUSDT");
        for tab in [&mut front, &mut hidden] {
            tab.switch_chart(chart, &other, &ctx);
            assert!(tab.is_dirty());
            let now = Instant::now();
            tab.tick_autosave(&ctx, now);
            tab.tick_autosave(&ctx, now + AUTOSAVE_DELAY);
            assert!(!tab.is_dirty(), "it was written");
        }
        let stored = front.active_view().unwrap();
        assert_eq!(stored.charts[0].symbol, "ETHUSDT");
        assert!(stored.charts[0].indicators.show_ema);
    }

    /// A write that failed is tried again after the next drawing, and drawing on restarts the wait.
    #[test]
    fn a_drawing_is_an_edit_that_waits_and_is_tried_again() {
        use crate::model::DrawingCommand;
        use crate::workspace::test_support::{chart_with_drawings, empty_workspace, rectangle};
        let mut workspace = empty_workspace(8);
        let chart = chart_with_drawings(&mut workspace, "BTCUSDT", &[]);
        assert!(workspace.save_named("Desk".to_owned(), Some(true)));
        let mut state = AutosaveState::default();
        let mut now = Instant::now();
        let mut look = |workspace: &ChartWorkspace, now| {
            let snapshot = || workspace.layout_snapshot();
            state.step(workspace.is_dirty(), true, snapshot, &workspace.charts, now)
        };
        for id in 1..=3 {
            let drawing = DrawingCommand::Add(rectangle(id, 100));
            workspace.apply_drawing_commands(chart, vec![drawing]);
            assert_eq!(look(&workspace, now), AutosaveStep::Wait(AUTOSAVE_DELAY));
            now += AUTOSAVE_DELAY / 2;
        }
        now += AUTOSAVE_DELAY;
        assert_eq!(look(&workspace, now), AutosaveStep::Save);
        // It never reached the disk: nothing until the next drawing.
        assert_eq!(look(&workspace, now), AutosaveStep::Nothing);
        workspace.apply_drawing_commands(chart, vec![DrawingCommand::Remove(1)]);
        assert_eq!(look(&workspace, now), AutosaveStep::Wait(AUTOSAVE_DELAY));
    }

    #[test]
    fn autosave_stays_idle_for_clean_layouts_and_layouts_with_it_off() {
        let mut state = AutosaveState::default();
        let now = Instant::now();
        assert_eq!(
            state.step(false, true, || snapshot(true), &[], now),
            AutosaveStep::Nothing
        );
        assert_eq!(
            state.step(true, false, || snapshot(true), &[], now),
            AutosaveStep::Nothing
        );
        assert!(state.armed.is_none() && state.due.is_none());
        // Going clean (saved by hand) drops a pending countdown.
        state.step(true, true, || snapshot(true), &[], now);
        assert!(state.due.is_some());
        state.step(false, true, || snapshot(true), &[], now);
        assert!(state.due.is_none());
    }
}
