//! What views do while nobody sees them (`model::panel::sleep`): requests go at once, a panel's
//! data after half a minute, a chart's after ten minutes and only once its candles are on disk.

use super::{ChartWorkspace, Seat};
use crate::model::panel::sleep::{CHART_WARM, Kept, Larder, Turn, ViewId, WARM, Wakefulness};
use local_charts_market_core::lock::lock;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the sleeping panels of every tab keep. A clone is the same one.
#[derive(Clone, Default)]
pub struct SharedLarder(Arc<Mutex<Larder>>);

impl SharedLarder {
    fn put(&self, view: ViewId, kept: Kept) {
        lock(&self.0).put(view, kept);
    }

    fn take(&self, view: ViewId) -> Option<Kept> {
        lock(&self.0).take(view)
    }

    #[cfg(test)]
    pub(super) fn size(&self) -> usize {
        lock(&self.0).size()
    }

    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        lock(&self.0).count()
    }
}

#[derive(Default)]
pub(in crate::workspace) struct RestHost {
    larder: SharedLarder,
    /// The contents this frame drew.
    drawn: HashSet<u64>,
}

impl RestHost {
    pub(super) fn forget(&self, view: ViewId) {
        self.larder.take(view);
    }

    pub(in crate::workspace) fn note_drawn(&mut self, content: u64) {
        self.drawn.insert(content);
    }
}

impl ChartWorkspace {
    /// Gives the tab the app's one larder. Cheap to call every frame.
    pub fn set_larder(&mut self, larder: &SharedLarder) {
        self.panels.rest.larder = larder.clone();
    }

    pub(in crate::workspace) fn note_drawn(&mut self, content: u64) {
        self.panels.rest.note_drawn(content);
    }

    /// Starts a frame of the tab: charts about to be drawn have their candles again, and those
    /// behind another content ask for nothing.
    pub(in crate::workspace) fn rouse_charts(&mut self) {
        let shared = self.shared_timeframe;
        for chart in &mut self.charts {
            chart.resting = self.panels.slots.is_behind(chart.id);
            if !chart.resting {
                chart.wake(shared);
            }
        }
    }

    /// Someone reads a chart without drawing it, or all of them: they have their candles again, and
    /// fall asleep anew if nobody looks.
    pub fn rouse_for_reading(&mut self, chart: Option<u64>) {
        let shared = self.shared_timeframe;
        for held in &mut self.charts {
            if chart.is_none_or(|id| id == held.id) {
                held.falling_asleep = false;
                held.wake(shared);
                self.panels.charts.insert(held.id, Wakefulness::Live);
            }
        }
    }

    /// Ends a frame of the tab: what it did not draw is on its way to sleep.
    pub(in crate::workspace) fn rest_undrawn(&mut self, now: Instant) -> Option<Duration> {
        let drawn = std::mem::take(&mut self.panels.rest.drawn);
        self.rest(&drawn, now)
    }

    /// A step for a tab nobody sees. Returns when it wants the next one.
    pub fn rest_hidden(&mut self, now: Instant) -> Option<Duration> {
        self.rest(&HashSet::new(), now)
    }

    fn rest(&mut self, drawn: &HashSet<u64>, now: Instant) -> Option<Duration> {
        let mut due: Option<Duration> = None;
        let mut again = |wait: Option<Duration>| {
            due = match (due, wait) {
                (Some(held), Some(wait)) => Some(held.min(wait)),
                (held, wait) => held.or(wait),
            };
        };
        let mut seats = std::mem::take(&mut self.panels.seats);
        for (id, seat) in &mut seats {
            // Drawn ones were woken as they were drawn.
            match seat.state.step(drawn.contains(id), now, WARM) {
                Turn::Stay | Turn::Wake { .. } => {}
                Turn::Release => seat.view.release(&self.quote_coordinator),
                Turn::Sleep => self.put_to_sleep(*id, seat),
            }
            again(seat.state.due(now, WARM));
        }
        self.panels.seats = seats;

        let mut charts = std::mem::take(&mut self.panels.charts);
        charts.retain(|id, _| self.chart_index(*id).is_some());
        for index in 0..self.charts.len() {
            if !self.charts[index].is_market() {
                continue;
            }
            let id = self.charts[index].id;
            let state = charts.entry(id).or_default();
            if state.step(drawn.contains(&id), now, CHART_WARM) == Turn::Sleep {
                self.charts[index].falling_asleep = true;
            }
            if drawn.contains(&id) {
                self.charts[index].falling_asleep = false;
            }
            again(state.due(now, CHART_WARM));
        }
        self.panels.charts = charts;
        if self.charts.iter().any(|chart| chart.falling_asleep) {
            again(self.lay_charts_to_rest());
        }
        due
    }

    /// Everything but the last thing it showed goes. A view that fell asleep before its data came
    /// keeps what it had kept.
    fn put_to_sleep(&mut self, id: u64, seat: &mut Seat) {
        let kept = seat.kept.take();
        let latest = self.with_shots(id, |shots| seat.view.sleep(shots));
        let kept = kept.unwrap_or(latest);
        if !kept.rows.is_empty() || kept.selection.is_some() {
            self.panels.rest.larder.put((self.id, id), kept);
        }
    }

    /// Wakes a panel that is about to be drawn.
    pub(super) fn wake(&mut self, id: u64, seat: &mut Seat) {
        if let Turn::Wake { asleep: true } = seat.state.step(true, Instant::now(), WARM) {
            seat.kept = self.panels.rest.larder.take((self.id, id));
            seat.view.wake(seat.kept.as_ref());
        }
    }

    /// Charts hidden long enough write their candles down, and are only what a session keeps of
    /// them from then on. Returns when to look again at one that is still being written.
    fn lay_charts_to_rest(&mut self) -> Option<Duration> {
        if self.replay.is_bar_visible() || self.sheet_over_charts() {
            return None;
        }
        let alerted: Vec<u64> = self
            .store
            .lock()
            .map(|store| {
                let alerts = store.pine_subscriptions();
                let here = alerts
                    .iter()
                    .filter(|alert| alert.workspace_id == Some(self.id));
                here.map(|alert| alert.chart_id).collect()
            })
            .unwrap_or_default();
        let shared = self.shared_timeframe;
        let mut writing = false;
        for chart in self.charts.iter_mut().filter(|chart| chart.falling_asleep) {
            if alerted.contains(&chart.id) {
                chart.falling_asleep = false;
                continue;
            }
            writing |= chart.lay_to_rest(self.id, shared);
        }
        writing.then_some(Duration::from_secs(1))
    }
}
