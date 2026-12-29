//! `checkpoint`, `rewind` and `release` for a whole `RuntimeState` and the request sites inside it.
//! They destructure their struct completely, so a new field does not compile until it is placed:
//! marked in place when it grows with the chart, copied when it does not.

use std::sync::Arc;

use super::Point;
use super::outputs::{Marked, mark_all, restore_all};
use crate::builtins::random::Generators;
use crate::outputs::{
    ArrowOutput, BoxOutput, CandleOutput, ColorOutput, FillOutput, HorizontalLine, LabelOutput,
    LineOutput, LinefillOutput, MarkerOutput, PlotOutput, PolylineOutput,
};
use crate::runtime::fast_hash::FastMap;
use crate::runtime::reclaim::Schedule;
use crate::runtime::site_value::SiteValue;
use crate::runtime::state::{AlertEvent, RuntimeState, SecuritySite};
use crate::runtime::value::RuntimeValue;
use crate::strategy::broker::Broker;
use local_charts_market_core::Kline;

/// What a checkpoint copies of a `RuntimeState`: what the script bounds (its names, its drawing
/// limits, the alert cap) and, of what grows with the chart, only the part that does not (an
/// output's settings, the broker without its trade list), with the series' lengths.
#[derive(Clone, Debug)]
pub struct StateMark {
    variables: FastMap<String, RuntimeValue>,
    local_history_bar: FastMap<String, i64>,
    expression_values: FastMap<String, RuntimeValue>,
    once_finished: Vec<usize>,
    detached_copies: Vec<usize>,
    plots: Marked<PlotOutput>,
    hlines: FastMap<usize, HorizontalLine>,
    markers: Marked<MarkerOutput>,
    arrows: Marked<ArrowOutput>,
    backgrounds: Marked<ColorOutput>,
    bar_colors: Marked<ColorOutput>,
    fills: Marked<FillOutput>,
    lines: FastMap<usize, LineOutput>,
    labels: FastMap<usize, LabelOutput>,
    boxes: FastMap<usize, BoxOutput>,
    linefills: FastMap<usize, LinefillOutput>,
    polylines: FastMap<usize, PolylineOutput>,
    candles: Marked<CandleOutput>,
    alerts: Vec<AlertEvent>,
    broker: Broker,
    next_reference: usize,
    /// Handles are numbered again after a rewind, so what was weighed goes back with them.
    sweep: Schedule,
    bar_index: i64,
    instructions: usize,
    /// Only at an anchor: a trial's draws stay drawn when it is taken back, as on TradingView.
    random: Option<Generators>,
}

impl RuntimeState {
    /// The last handle given out before the oldest running trial: a higher one names something
    /// made since, which taking the trials back would lose.
    pub fn committed_reference(&self) -> usize {
        self.marks
            .trials()
            .first()
            .map_or(self.next_reference, |mark| mark.next_reference)
    }

    /// Marks the state so `rewind` can put it back as it is now.
    pub fn checkpoint(&mut self, point: Point) {
        let Self {
            variables,
            histories,
            local_history_bar,
            expression_values,
            ta_states,
            random,
            once_finished,
            plots,
            hlines,
            markers,
            arrows,
            backgrounds,
            bar_colors,
            fills,
            arrays,
            maps,
            matrices,
            instances,
            securities,
            lines,
            labels,
            boxes,
            linefills,
            polylines,
            tables,
            deleted_tables,
            candles,
            alerts,
            broker,
            next_reference,
            detached_copies,
            sweep,
            bar_index,
            instructions,
            marks,
        } = self;
        histories.values_mut().for_each(|log| log.checkpoint(point));
        ta_states.values_mut().for_each(|ta| ta.checkpoint(point));
        securities
            .values_mut()
            .for_each(|site| site.checkpoint(point));
        arrays.checkpoint(point, *next_reference);
        maps.checkpoint(point, *next_reference);
        matrices.checkpoint(point, *next_reference);
        instances.checkpoint(point, *next_reference);
        tables.checkpoint(point, *next_reference);
        deleted_tables.checkpoint(point, *next_reference);
        let mark = StateMark {
            variables: variables.clone(),
            local_history_bar: local_history_bar.clone(),
            expression_values: expression_values.clone(),
            once_finished: once_finished.clone(),
            plots: mark_all(plots),
            hlines: hlines.clone(),
            markers: mark_all(markers),
            arrows: mark_all(arrows),
            backgrounds: mark_all(backgrounds),
            bar_colors: mark_all(bar_colors),
            fills: mark_all(fills),
            lines: lines.clone(),
            labels: labels.clone(),
            boxes: boxes.clone(),
            linefills: linefills.clone(),
            polylines: polylines.clone(),
            candles: mark_all(candles),
            alerts: alerts.clone(),
            broker: broker.checkpoint(point),
            next_reference: *next_reference,
            detached_copies: detached_copies.clone(),
            sweep: *sweep,
            bar_index: *bar_index,
            instructions: *instructions,
            random: (point == Point::Anchor).then(|| random.clone()),
        };
        marks.set(point, mark);
    }

    /// Keeps what happened since the newest `checkpoint` and drops its mark.
    pub fn release(&mut self, point: Point) {
        if self.marks.take(point).is_none() {
            return;
        }
        self.histories
            .values_mut()
            .for_each(|log| log.release(point));
        self.ta_states.values_mut().for_each(|ta| ta.release(point));
        self.securities
            .values_mut()
            .for_each(|site| site.release(point));
        self.arrays.release(point);
        self.maps.release(point);
        self.matrices.release(point);
        self.instances.release(point);
        self.tables.release(point);
        self.deleted_tables.release(point);
        self.broker.release(point);
    }

    /// Puts the state back as the newest `checkpoint` found it; false when there is none.
    pub fn rewind(&mut self, point: Point) -> bool {
        let Some(mark) = self.marks.take(point) else {
            return false;
        };
        let StateMark {
            variables,
            local_history_bar,
            expression_values,
            once_finished,
            plots,
            hlines,
            markers,
            arrows,
            backgrounds,
            bar_colors,
            fills,
            lines,
            labels,
            boxes,
            linefills,
            polylines,
            candles,
            alerts,
            broker,
            next_reference,
            detached_copies,
            sweep,
            bar_index,
            instructions,
            random,
        } = mark;
        self.histories.retain(|_, history| history.rewind(point));
        self.ta_states.retain(|_, state| state.rewind(point));
        self.securities.retain(|_, site| site.rewind(point));
        self.arrays.rewind(point);
        self.maps.rewind(point);
        self.matrices.rewind(point);
        self.instances.rewind(point);
        self.tables.rewind(point);
        self.deleted_tables.rewind(point);
        self.variables = variables;
        self.local_history_bar = local_history_bar;
        self.expression_values = expression_values;
        self.once_finished = once_finished;
        restore_all(&mut self.plots, plots);
        self.hlines = hlines;
        restore_all(&mut self.markers, markers);
        restore_all(&mut self.arrows, arrows);
        restore_all(&mut self.backgrounds, backgrounds);
        restore_all(&mut self.bar_colors, bar_colors);
        restore_all(&mut self.fills, fills);
        self.lines = lines;
        self.labels = labels;
        self.boxes = boxes;
        self.linefills = linefills;
        self.polylines = polylines;
        restore_all(&mut self.candles, candles);
        self.alerts = alerts;
        self.broker.rewind(broker, point);
        self.next_reference = next_reference;
        self.detached_copies = detached_copies;
        self.sweep = sweep;
        self.bar_index = bar_index;
        self.instructions = instructions;
        if let Some(random) = random {
            self.random = random;
        }
        true
    }
}

/// What a checkpoint copies of a request site; its state and candles are marked in place.
#[derive(Clone, Debug)]
pub struct SiteMark {
    bucket: Option<i64>,
    accumulated: Option<Kline>,
    has_pending_bars: bool,
    is_warmed_up: bool,
    completed_through: Option<i64>,
    window_start: Option<i64>,
    first_bucket: Option<i64>,
    ahead: Option<(i64, SiteValue)>,
    known: Option<Arc<Vec<Kline>>>,
    last_result: SiteValue,
    processed_bar: Option<i64>,
    bar_result: SiteValue,
}

impl SecuritySite {
    /// Marks the site, one a request inside a throw-away evaluation may complete candles on.
    fn checkpoint(&mut self, point: Point) {
        let Self {
            bucket,
            accumulated,
            has_pending_bars,
            is_warmed_up,
            completed_through,
            window_start,
            first_bucket,
            ahead,
            known,
            state,
            bars,
            last_result,
            processed_bar,
            bar_result,
            marks,
        } = self;
        state.checkpoint(point);
        bars.checkpoint(point);
        let mark = SiteMark {
            bucket: *bucket,
            accumulated: accumulated.clone(),
            has_pending_bars: *has_pending_bars,
            is_warmed_up: *is_warmed_up,
            completed_through: *completed_through,
            window_start: *window_start,
            first_bucket: *first_bucket,
            ahead: ahead.clone(),
            known: known.clone(),
            last_result: last_result.clone(),
            processed_bar: *processed_bar,
            bar_result: bar_result.clone(),
        };
        marks.set(point, mark);
    }

    fn release(&mut self, point: Point) {
        if self.marks.take(point).is_none() {
            return;
        }
        self.state.release(point);
        self.bars.release(point);
    }

    fn rewind(&mut self, point: Point) -> bool {
        let Some(mark) = self.marks.take(point) else {
            return false;
        };
        let SiteMark {
            bucket,
            accumulated,
            has_pending_bars,
            is_warmed_up,
            completed_through,
            window_start,
            first_bucket,
            ahead,
            known,
            last_result,
            processed_bar,
            bar_result,
        } = mark;
        self.state.rewind(point);
        self.bars.rewind(point);
        self.bucket = bucket;
        self.accumulated = accumulated;
        self.has_pending_bars = has_pending_bars;
        self.is_warmed_up = is_warmed_up;
        self.completed_through = completed_through;
        self.window_start = window_start;
        self.first_bucket = first_bucket;
        self.ahead = ahead;
        self.known = known;
        self.last_result = last_result;
        self.processed_bar = processed_bar;
        self.bar_result = bar_result;
        true
    }
}
