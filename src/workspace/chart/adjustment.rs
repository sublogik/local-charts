//! Optional dividend-adjusted prices for a single chart. Keep native observations in
//! `Chart::candles` for replay, alerts, quotes and paper fills. Only the displayed bars and
//! their indicator inputs use the adjusted snapshot, and they switch revisions together.
use super::{Chart, displayed_candles};
use crate::model::chart::adjusted::AdjustedHistory;
use crate::model::chart::ib_desk::{HistoryStudy, history_study};
use crate::model::pine::instance::{PineInstance, StoredInput};
use crate::service::{self, work_queue::Pending};
use crate::workspace::ChartWorkspace;
use eframe::egui;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::{Kline, Timeframe, VenueSymbol};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DAY: i64 = 86_400_000;
const REFRESH: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    timeframe: Timeframe,
    first: i64,
    last: i64,
    len: usize,
    warmup_days: usize,
}

/// Only cross-timeframe studies need earlier days than the chart. Count the largest
/// configured period once across all scripts. A month can have 23 trading days.
fn study_warmup(script: &PineInstance) -> usize {
    let Some(kind) = history_study(&script.source) else {
        // A custom security request can choose another interval dynamically. Bound
        // the check for local-only scripts, including the bundled volume, VWAP and EMA.
        return if script.source.len() <= 8192 && !script.source.contains("request") {
            0
        } else {
            4_500
        };
    };
    let default = if kind == HistoryStudy::Adr { 20 } else { 200 };
    let period = script
        .inputs
        .values()
        .filter_map(|value| match value {
            StoredInput::Int(length) => usize::try_from(*length).ok(),
            _ => None,
        })
        .max()
        .unwrap_or(default)
        .clamp(default, 50_000);
    let days_per_period = match kind {
        HistoryStudy::Monthly => 23,
        HistoryStudy::Weekly => 5,
        HistoryStudy::Daily | HistoryStudy::Adr => 1,
    };
    (period + 2) * days_per_period
}

impl Window {
    fn of(timeframe: Timeframe, bars: &[Kline], studies: &[PineInstance]) -> Option<Self> {
        Some(Self {
            timeframe,
            first: bars.first()?.open_time,
            last: bars.last()?.open_time,
            len: bars.len(),
            warmup_days: studies
                .iter()
                .filter(|study| study.runs_on(Some(timeframe)))
                .map(study_warmup)
                .max()
                .unwrap_or(0),
        })
    }

    fn count(self, now_ms: i64) -> usize {
        let elapsed = now_ms.saturating_sub(self.first).max(0) / DAY;
        let sessions = elapsed as usize * 5 / 7 + 8;
        // Chart studies can ask for a 200-month SMA from a daily chart. Warm the daily
        // series once, not once per line, and let nearby lookbacks share the same request.
        (sessions + self.warmup_days)
            .next_multiple_of(256)
            .min(50_000)
    }
}

struct Display {
    history: AdjustedHistory,
    candles: Vec<Kline>,
    revision: u64,
}

impl Display {
    fn load(
        symbol: VenueSymbol,
        window: Window,
        labels: &[(i64, i64)],
        previous: Option<(AdjustedHistory, u64)>,
    ) -> Result<Self, ProviderError> {
        let count = window.count(crate::clock::now_ms());
        let request = CandleRequest::latest(&symbol, Timeframe::DAY_1, count);
        let days = service::fetch_dividend_adjusted_daily(&request)?;
        let history = AdjustedHistory::new(symbol, days, count);
        let (history, revision) = match previous {
            Some((prior, revision)) if prior.same_prices(&history) => (prior, revision),
            _ => (history, crate::model::chart::next_series_revision()),
        };
        let candles = history
            .aligned(window.timeframe, labels)
            .ok_or_else(|| ProviderError::new(history.market.source(), ErrorKind::NoData))?;
        Ok(Self {
            history,
            candles,
            revision,
        })
    }
}

#[derive(Default)]
pub(in crate::workspace) struct Adjustment {
    pub(in crate::workspace) requested: bool,
    active: bool,
    window: Option<Window>,
    ready: Option<Display>,
    pending: Option<Pending<Result<Display, ProviderError>>>,
    wanted: Arc<()>,
    began: Option<Instant>,
    answered: Option<Instant>,
    failure: Option<ProviderError>,
}

impl Adjustment {
    /// The error card may belong to the second history read. Retry its failed
    /// request on the next frame, without spending another native history request.
    pub(super) fn retry_failed(&mut self) -> bool {
        if !self.active || self.failure.is_none() {
            return false;
        }
        self.answered = None;
        true
    }

    pub(super) fn clear(&mut self) {
        *self = Self {
            requested: self.requested,
            ..Self::default()
        };
    }

    pub(in crate::workspace) fn display<'a>(
        &'a self,
        native: &'a [Kline],
        cut: Option<i64>,
    ) -> &'a [Kline] {
        if !self.active || cut.is_some() {
            return displayed_candles(native, cut);
        }
        self.ready
            .as_ref()
            .map_or(&[], |view| view.candles.as_slice())
    }

    pub(in crate::workspace) fn display_revision(&self, cut: Option<i64>) -> Option<u64> {
        if !self.active || cut.is_some() {
            return None;
        }
        Some(self.ready.as_ref().map_or(0, |view| view.revision))
    }

    pub(in crate::workspace) fn history(&self, cut: Option<i64>) -> Option<AdjustedHistory> {
        self.ready
            .as_ref()
            .filter(|_| self.active && cut.is_none())
            .map(|d| d.history.clone())
    }

    pub(in crate::workspace) fn error(&self, cut: Option<i64>) -> Option<&ProviderError> {
        self.failure
            .as_ref()
            .filter(|_| self.active && cut.is_none())
    }

    pub(in crate::workspace) fn waited(&self, cut: Option<i64>) -> Option<Duration> {
        self.began
            .filter(|_| self.active && self.ready.is_none() && cut.is_none())
            .map(|began| began.elapsed())
    }
}

impl Chart {
    fn adjustment_offered(&self, timeframe: Timeframe) -> bool {
        self.is_market()
            && self.pm_series.is_empty()
            && AdjustedHistory::supports(timeframe)
            && service::supports_dividend_adjusted_daily(&self.venue_symbol())
    }

    pub(in crate::workspace) fn dividend_adjusted(&self) -> bool {
        self.adjustment.active
    }

    pub(in crate::workspace) fn update_adjustment(
        &mut self,
        timeframe: Timeframe,
        replay: bool,
        ctx: &egui::Context,
    ) {
        if !self.adjustment.requested || replay || !self.adjustment_offered(timeframe) {
            if self.dividend_adjusted() {
                self.adjustment.clear();
                self.chart.set_adjusted_history(None, false);
            }
            return;
        }
        let window = Window::of(timeframe, &self.candles, self.chart.pine_instances());
        if window != self.adjustment.window {
            // Paging and rollover change the visible dates. Do not apply an older reply
            // to this new window, even for the same symbol and timeframe.
            self.adjustment.clear();
            self.adjustment.window = window;
            self.chart.set_adjusted_history(None, false);
        }
        self.adjustment.active = true;
        let Some(window) = window else { return };
        let symbol = self.venue_symbol();
        let state = &mut self.adjustment;
        if let Some(job) = &mut state.pending {
            let Some(result) = job.poll_or(|| Err(ProviderError::interrupted(self.source))) else {
                return;
            };
            state.pending = None;
            state.began = None;
            state.answered = Some(Instant::now());
            match result {
                Ok(display) => {
                    state.ready = Some(display);
                    state.failure = None;
                }
                Err(error) => {
                    state.ready = None;
                    state.failure = Some(error);
                }
            }
            self.chart
                .set_adjusted_history(state.history(None), state.failure.is_some());
        }
        let interval = if state.failure.is_some() {
            RETRY
        } else {
            REFRESH
        };
        if state.answered.is_some_and(|at| at.elapsed() < interval) {
            return;
        }
        let wanted = Arc::downgrade(&state.wanted);
        let previous = state
            .ready
            .as_ref()
            .map(|ready| (ready.history.clone(), ready.revision));
        let labels: Vec<_> = self
            .candles
            .iter()
            .map(|bar| (bar.open_time, bar.close_time))
            .collect();
        state.began = Some(Instant::now());
        state.pending = Some(service::work_queue::start_for_market(
            self.source,
            &self.symbol,
            Some(ctx.into()),
            move || {
                if wanted.upgrade().is_none() {
                    return Err(ProviderError::interrupted(symbol.source()));
                }
                Display::load(symbol, window, &labels, previous)
            },
        ));
    }
}

impl ChartWorkspace {
    pub(crate) fn dividend_adjustment(&self, chart_id: u64) -> Option<bool> {
        let chart = self.charts.iter().find(|chart| chart.id == chart_id)?;
        (!self.replay.is_active()
            && chart.adjustment_offered(chart.timeframe_in(self.shared_timeframe)))
        .then_some(chart.adjustment.requested)
    }

    pub(crate) fn set_dividend_adjustment(
        &mut self,
        chart_id: u64,
        enabled: bool,
        ctx: &egui::Context,
    ) -> bool {
        let Some(current) = self.dividend_adjustment(chart_id) else {
            return false;
        };
        if current == enabled {
            return false;
        }
        let Some(chart) = self.charts.iter_mut().find(|chart| chart.id == chart_id) else {
            return false;
        };
        chart.adjustment.requested = enabled;
        chart.adjustment.clear();
        chart.chart.set_adjusted_history(None, false);
        chart.drop_rulers();
        chart.update_adjustment(chart.timeframe_in(self.shared_timeframe), false, ctx);
        self.link_state.series_changed();
        // Days that hold the extended hours give way to regular ones, and come back.
        self.reload_session(chart_id, ctx);
        ctx.request_repaint();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::test_support::{candle, empty_workspace};
    use local_charts_market_core::DataSource;

    #[test]
    fn adjusted_warmup_obeys_custom_periods_and_skips_chart_only_scripts() {
        let average = include_str!("../../model/chart/ib_desk/averages.pine");
        let daily = PineInstance::new(1, None, "D", &average.replace("PERIOD", "D"));
        let mut monthly = PineInstance::new(2, None, "M", &average.replace("PERIOD", "M"));
        let ema = PineInstance::new(
            3,
            None,
            "EMA",
            include_str!("../../model/chart/ib_desk/ema.pine"),
        );
        assert_eq!(study_warmup(&ema), 0);
        assert_eq!(study_warmup(&daily), 202);
        monthly.inputs.insert("len4".into(), StoredInput::Int(350));
        let mut studies = [daily, monthly, ema];
        let window = |scripts: &[PineInstance]| {
            Window::of(Timeframe::DAY_1, &[candle(0, 1.)], scripts).unwrap()
        };
        assert_eq!(window(&studies).warmup_days, 352 * 23);
        assert!(window(&studies).count(DAY) >= 350 * 23);

        use crate::model::indicators::intervals::{Intervals, Rule};
        studies[1].set_rule(Rule {
            intervals: Intervals::Only([Timeframe::HOUR_1].into()),
            ..Default::default()
        });
        assert_eq!(window(&studies), window(&studies[..1]));
        studies[0].visible = false;
        assert_eq!(window(&studies), window(&[]));
    }

    #[test]
    fn retry_on_missing_adjusted_prices_clears_the_wait_without_reloading_the_native_feed() {
        let mut workspace = empty_workspace(1);
        let mut chart = Chart::blank(1, "AAPL", DataSource::Yahoo);
        assert!(!chart.adjustment.retry_failed());
        chart.adjustment.active = true;
        chart.adjustment.answered = Some(Instant::now());
        chart.adjustment.failure = Some(ProviderError::new(DataSource::Yahoo, ErrorKind::NoData));
        workspace.charts.push(chart);
        workspace.recover_chart(1, crate::ui::ErrorAction::Retry, &egui::Context::default());
        assert!(workspace.charts[0].adjustment.answered.is_none());
        assert!(!workspace.charts[0].loading);
    }

    #[test]
    fn dividend_adjustment_is_per_chart_saved_and_dormant_when_unsupported() {
        let mut workspace = empty_workspace(1);
        let ctx = egui::Context::default();
        workspace
            .charts
            .push(Chart::blank(1, "AAPL", DataSource::Ibkr));
        workspace
            .charts
            .push(Chart::blank(2, "AAPL", DataSource::Ibkr));
        workspace
            .charts
            .push(Chart::blank(3, "BTCUSDT", DataSource::Binance));
        assert_eq!(workspace.dividend_adjustment(1), Some(false));
        assert_eq!(workspace.dividend_adjustment(3), None);
        assert!(!workspace.set_dividend_adjustment(3, true, &ctx));
        let original = workspace.layout_snapshot();
        assert!(workspace.set_dividend_adjustment(1, true, &ctx));
        assert_ne!(workspace.layout_snapshot(), original);
        assert_eq!(workspace.dividend_adjustment(1), Some(true));
        assert_eq!(workspace.dividend_adjustment(2), Some(false));
        let saved = serde_json::to_value(workspace.charts[0].persisted()).unwrap();
        assert_eq!(saved["dividend_adjusted"], true);
        let restored =
            Chart::from_session(serde_json::from_value(saved).unwrap(), Timeframe::DAY_1);
        assert!(restored.adjustment.requested);
        let old = serde_json::to_value(workspace.charts[1].persisted()).unwrap();
        assert!(old.get("dividend_adjusted").is_none());
        let defaults = Chart::from_session(serde_json::from_value(old).unwrap(), Timeframe::DAY_1);
        assert!(!defaults.adjustment.requested);
        workspace.shared_timeframe = Timeframe::MINUTE_1;
        assert_eq!(workspace.dividend_adjustment(1), None);
        workspace.charts[0].update_adjustment(Timeframe::MINUTE_1, false, &ctx);
        assert!(!workspace.charts[0].dividend_adjusted());
        workspace.shared_timeframe = Timeframe::MONTH_1;
        assert_eq!(workspace.dividend_adjustment(1), Some(true));
        assert!(workspace.set_dividend_adjustment(1, false, &ctx));
        assert_eq!(workspace.dividend_adjustment(1), Some(false));
    }

    #[test]
    fn adjusted_display_never_substitutes_native_bars_and_replay_never_sees_future_adjustments() {
        let mut workspace = empty_workspace(1);
        let mut chart = Chart::blank(1, "AAPL", DataSource::Yahoo);
        let first = 20_801 * DAY;
        chart.candles = vec![candle(first, 100.), candle(first + DAY, 104.)].into();
        chart.adjustment.requested = true;
        chart.adjustment.active = true;
        assert!(chart.adjustment.display(&chart.candles, None).is_empty());
        let candles = vec![candle(first, 96.), candle(first + DAY, 102.)];
        chart.adjustment.ready = Some(Display {
            history: AdjustedHistory::new(chart.venue_symbol(), candles.clone(), 10),
            candles,
            revision: crate::model::chart::next_series_revision(),
        });
        assert_eq!(chart.market_close(), Some(104.));
        workspace.charts.push(chart);
        assert_eq!(workspace.chart_data(1).unwrap().candles[0].close, 96.);
        workspace
            .replay
            .start(first, "AAPL", vec![first, first + DAY], None);
        assert_eq!(workspace.dividend_adjustment(1), None);
        let replay = workspace.chart_data(1).unwrap();
        assert_eq!(replay.candles.len(), 1);
        assert_eq!(replay.candles[0].close, 100.);
        let chart = &mut workspace.charts[0];
        assert!(chart.adjustment.history(Some(first)).is_none());
        chart.update_adjustment(Timeframe::DAY_1, true, &egui::Context::default());
        assert!(chart.adjustment.ready.is_none());
        assert!(chart.adjustment.requested);
        assert_eq!(chart.market_close(), Some(104.));
    }
}
