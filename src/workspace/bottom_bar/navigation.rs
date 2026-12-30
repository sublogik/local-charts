use super::super::{
    ChartWorkspace,
    chart::{Chart, displayed_candles},
};
use crate::model::bottom_bar::range::Range;
use local_charts_market_core::{
    InstrumentId, Timeframe,
    market::{history::FULL_CANDLES, session::SessionMode},
};

#[derive(Clone, Copy, Debug)]
enum Target {
    Period(Range),
    Time(i64),
}

/// An interval change and paging can finish after the next frame. A user
/// gesture, a different chart, a session change or a replay cut supersedes
/// this request, even if there was nothing to display when it was made.
#[derive(Debug)]
pub(super) struct Request {
    id: u64,
    instrument: InstrumentId,
    session: SessionMode,
    timeframe: Timeframe,
    target: Target,
    previous: (usize, f64),
    cut: Option<i64>,
    fitted: Option<(i64, i64, usize)>,
    needs_older: bool,
}

fn horizontal(chart: &Chart) -> (usize, f64) {
    (
        chart.chart.visible_candles(),
        chart.chart.saved_viewport().right_offset,
    )
}

impl ChartWorkspace {
    pub(super) fn choose_period(&mut self, range: Range, ctx: &egui::Context) {
        if self.focused_market_chart().is_none() {
            return;
        }
        let interval = range.interval(|t| {
            self.charts_a_pick_reaches()
                .all(|c| Self::chart_instrument(c).serves(*t))
        });
        let Some(timeframe) = interval else {
            return;
        };
        if self.timeframe() != timeframe {
            self.pick_timeframe(timeframe, ctx);
        }
        self.navigate(Target::Period(range), ctx);
    }

    pub(super) fn go_to_time(&mut self, ms: i64, ctx: &egui::Context) {
        self.navigate(Target::Time(ms), ctx);
    }

    fn navigate(&mut self, target: Target, ctx: &egui::Context) {
        let Some(chart) = self.focused_market_chart() else {
            return;
        };
        self.bottom.range = Some(Request {
            id: chart.id,
            instrument: Self::chart_instrument(chart),
            session: chart.shown_session,
            timeframe: chart.timeframe_in(self.shared_timeframe),
            target,
            previous: horizontal(chart),
            cut: self.replay.cut_for(chart, self.shared_timeframe),
            fitted: None,
            needs_older: false,
        });
        self.fit_period(ctx);
    }

    pub(super) fn fit_period(&mut self, ctx: &egui::Context) -> Option<Range> {
        let mut request = self.bottom.range.take()?;
        if self.resolved_focused_id() != Some(request.id) {
            return None;
        }
        let chart = self
            .charts
            .iter_mut()
            .find(|c| c.id == request.id && c.is_market())?;
        let t = request.timeframe;
        let cut = self.replay.cut_for(chart, self.shared_timeframe);
        if chart.timeframe_in(self.shared_timeframe) != t
            || chart.shown_session != request.session
            || chart.source != request.instrument.source
            || chart.symbol != request.instrument.symbol
            || request.previous != horizontal(chart)
            || request.cut != cut
        {
            return None;
        }
        let shown = displayed_candles(&chart.candles, cut);
        let empty = shown.is_empty();
        let pending = chart.inbox.is_some() || chart.loading || chart.range_waits_for_history();
        if empty && pending {
            self.bottom.range = Some(request);
            return None;
        }
        let can_page = chart.candles.len() < FULL_CANDLES
            && chart.range_pages_supported()
            && !chart.older.is_exhausted()
            && crate::service::pages_back(chart.source, t);
        let (selected, older) = match request.target {
            Target::Time(at) => {
                if (!can_page && !pending) || shown.first().is_some_and(|bar| bar.open_time <= at) {
                    self.scroll_chart_to(request.id, at);
                    return None;
                }
                (None, true)
            }
            Target::Period(range) => {
                let span = shown
                    .first()
                    .zip(shown.last())
                    .map(|(a, b)| (a.open_time, b.open_time, shown.len()));
                // A failed page leaves the span unchanged. Cache the expensive
                // construction, not the decision to ask after the chart's retry gate.
                if request.fitted.is_none() || request.fitted != span {
                    let grid = chart.grid();
                    let fit = range.fit(grid, t, shown);
                    if let Some(fit) = fit {
                        let display = chart.adjustment.display(&chart.candles, cut);
                        let count = chart
                            .chart
                            .constructed_bars(display, (&chart.symbol, chart.source))
                            .and_then(|built| range.fit(grid, t, &built))
                            .map_or(fit.count, |f| f.count);
                        if request.fitted.is_none() || chart.chart.visible_candles() != count {
                            chart.chart.set_visible_candles(count);
                            chart.chart.scroll_to_latest_for_user();
                            request.previous = horizontal(chart);
                        }
                        request.fitted = span;
                    }
                    request.needs_older = fit.is_none_or(|f| f.needs_older);
                }
                (Some(range), request.needs_older)
            }
        };
        if older && can_page && !chart.candles.is_empty() && chart.older_inbox.is_none() {
            chart.request_range_history(t, ctx);
        }
        if empty && chart.inbox.is_none() && chart.older_inbox.is_none() && !chart.loading {
            return None;
        }
        self.bottom.range = Some(request);
        selected
    }
}
