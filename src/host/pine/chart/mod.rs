//! The Pine scripts applied to one chart, run in the background. The chart hands over its bars,
//! market and look each frame with the instances it carries; every visible instance gets a
//! persistent worker (`worker`) that runs it again only when something it reads changed, and the
//! chart draws the latest output it kept. An intrabar OHLCV change is a realtime tick, a new
//! opening time closes the prior bar, and a stale result never overwrites a newer request's.

#[cfg(test)]
mod benchmark;
#[cfg(test)]
mod desk;
pub(crate) mod history;
#[cfg(test)]
mod tests;
mod worker;
use history::HandedBars;
use local_charts_pine::runtime::bars::BarSnapshot;

use super::SeriesHold;
use crate::model::chart::synthetic::Construction;
use crate::model::pine::instance::{PineInstance, StoredInput, VisualOrder};
use crate::service::work_queue::{self, WorkQueue};
use crate::store::scripts::registry::LibraryRegistry;
use crate::ui::kit::loading::SHOWN_AFTER;
use eframe::egui;
use local_charts_market_core::{Kline, Timeframe, same_bars};
use local_charts_pine::compiler::program::{ChartTheme, SymbolInfo, VisualOutput};
use local_charts_pine::logs::LogHistory;
use local_charts_pine::outputs::rebase::BarMap;
use local_charts_pine::outputs::style_overrides::{StyleOverrides, StyleRow, style_rows};
use local_charts_pine::syntax::token::Diagnostic;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};
use worker::{PineWorker, WorkerConfig, WorkerRequest};

/// Imports can contain requests that are not in the source itself. Treat an uncertain
/// match (including older security() syntax) as history work, never as a local calculation.
pub(super) fn script_queue(source: &str) -> &'static WorkQueue {
    if ["request", "security", "import"]
        .iter()
        .any(|name| source.contains(name))
    {
        &work_queue::SCRIPT_HISTORY
    } else {
        &work_queue::SCRIPTS
    }
}

/// Whether a script asks where the chart is scrolled (`chart.left_visible_bar_time` and its
/// right-hand twin), the only thing about the viewport a run can depend on.
pub(crate) fn reads_visible_range(source: &str) -> bool {
    source.contains("visible_bar_time")
}

/// Whether a script may ask what colours the chart is drawn in (`chart.bg_color`,
/// `chart.fg_color`): it names one, or imports a library, whose text is not here to look in.
pub(crate) fn reads_chart_colors(source: &str) -> bool {
    ["bg_color", "fg_color", "import"]
        .iter()
        .any(|name| source.contains(name))
}

/// The library catalog a run of `source` is compiled against, for a script that imports one:
/// when a library is saved it runs again. `None` for every other script.
fn imported_libraries(source: &str) -> Option<u64> {
    source.contains("import").then(LibraryRegistry::revision)
}

/// A hash of every field of every candle, bit for bit: the [`same_bars`] have equal fingerprints,
/// and two series with equal fingerprints run a script the same way. The chart's run revision and
/// the Pine Studio's profiler both identify their data by it.
pub(crate) fn candles_fingerprint(candles: &[Kline]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    candles.len().hash(&mut hasher);
    for candle in candles {
        candle.open_time.hash(&mut hasher);
        candle.close_time.hash(&mut hasher);
        candle.open.to_bits().hash(&mut hasher);
        candle.high.to_bits().hash(&mut hasher);
        candle.low.to_bits().hash(&mut hasher);
        candle.close.to_bits().hash(&mut hasher);
        candle.volume.to_bits().hash(&mut hasher);
    }
    hasher.finish()
}

/// Whether the last candle has closed by `now_ms`: a forming candle runs a script as a realtime
/// tick, a closed one as a bar.
pub(crate) fn last_candle_is_closed(candles: &[Kline], now_ms: i64) -> bool {
    candles.last().is_some_and(|bar| bar.close_time <= now_ms)
}

/// What a run over a series of bars depends on besides the script: the bars (by fingerprint), the
/// visible range for a script that reads it, whether the last bar has closed, and whether a bar replay
/// cut them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RunRevision {
    candles: u64,
    visible_range: Option<(i64, i64)>,
    last_is_closed: bool,
    replayed: bool,
}

impl RunRevision {
    pub(crate) fn of(candles: &[Kline], visible_range: Option<(i64, i64)>, now_ms: i64) -> Self {
        Self {
            candles: candles_fingerprint(candles),
            visible_range,
            last_is_closed: last_candle_is_closed(candles, now_ms),
            replayed: false,
        }
    }
}

/// A late history result can describe only an unchanged prefix with the same origin.
/// Omit its final candle even if it has since closed. It could have been forming at the time.
fn confirmed_prefix<'a>(ran: &'a BarSnapshot, chart: &[Kline]) -> Option<&'a [Kline]> {
    let tail = ran.last()?;
    let prefix = ran.before_last();
    let current = chart.get(prefix.len())?;
    (!prefix.is_empty()
        && current.open_time == tail.open_time
        && same_bars(prefix, &chart[..prefix.len()]))
    .then_some(prefix)
}

/// The error of a script whose `request.*` series nobody answered for.
const NO_SERIES: &str = "PINE4022";

/// How long after its `failures`-th failure in a row for want of a series a script starts over. The
/// provider may have been busy, away or slow; a symbol it never knows is asked for ever less.
fn start_over_after(failures: u32) -> Duration {
    Duration::from_secs(10 << failures.min(5))
}

/// Whether a run requested at `since` is slow enough, at `now`, to show as busy.
fn is_slow(since: Option<Instant>, now: Instant) -> bool {
    since.is_some_and(|since| now.saturating_duration_since(since) >= SHOWN_AFTER)
}

/// What the bars a run goes over are: the market, and how the chart draws it. Two runs of one
/// script over equal series differ only by what the script, its inputs or the colours changed, so
/// what the earlier drew still describes the bars and can stay up while the next runs. Another
/// series (a new market, timeframe, chart type or construction) is drawn on other bars: what was
/// computed for the old ones means nothing on them and is never shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    /// The same adjusted revision that supplied the displayed bars. A change invalidates
    /// same-symbol request.security reads even when the newest chart price was unchanged.
    pub(crate) adjusted_history: Option<crate::model::chart::adjusted::AdjustedHistory>,
    /// The market and the kind of chart: what `syminfo.*` and `chart.is_*` read.
    pub symbol: SymbolInfo,
    /// The timeframe of the market's candles, when the chart knows it.
    pub timeframe: Option<Timeframe>,
    /// How a price-based type builds its bars out of those candles; `None` for a chart drawing
    /// them as they are.
    pub construction: Option<Construction>,
    /// The length of the chart's bars, when their times cannot say (price-based charts).
    pub bar_seconds: Option<f64>,
}

/// What the chart drawing this frame hands its scripts.
pub struct ChartFrame<'a> {
    /// The bars the chart is: the market's candles, or the bars a price-based type built.
    pub bars: &'a [Kline],
    /// What those bars are.
    pub series: Series,
    /// The colours the chart is drawn on: what `chart.bg_color` and `chart.fg_color` read.
    pub theme: ChartTheme,
    /// The open times of the first and last bar on screen, for a script that reads them.
    pub visible_range: Option<(i64, i64)>,
    /// Whether the bars are cut at a bar replay's position. A script is told nothing that came
    /// after them.
    pub replayed: bool,
}

/// One run's `log.*()` messages. The epoch tells a restarted run from the one before it, which
/// the instance id cannot.
pub struct PineLogs<'a> {
    pub epoch: u64,
    pub history: &'a LogHistory,
}

/// How one instance's run went: what it computed and whether it failed.
pub struct InstanceStatus<'a> {
    pub output: &'a VisualOutput,
    pub error: Option<&'a Diagnostic>,
}

/// An output with the bars it was computed over. Its bar 0 is the first of them, and a script that
/// stopped covers only as many as it got through.
#[derive(Clone)]
struct Computed {
    output: Arc<VisualOutput>,
    bars: Arc<BarSnapshot>,
}

/// How an output was last made ready to draw: the style choices, and where the run's bars lie
/// among the chart's.
struct Styling {
    overrides: HashMap<String, String>,
    tables_below: bool,
    /// The chart's bars `map` was read from: while they are these, it holds.
    bars: Arc<BarSnapshot>,
    map: Option<BarMap>,
}

/// What a script has shown of itself, which holds whatever bars it runs over: where it draws and
/// what can be restyled. The output these are read from may be of other bars than the run holding
/// this, so nothing else of it is handed out.
struct Declared(Arc<VisualOutput>);

impl Declared {
    /// An output with nothing drawn that says where the script draws.
    fn placement(&self) -> Arc<VisualOutput> {
        Arc::new(self.0.placement())
    }

    fn style_rows(&self) -> Vec<StyleRow> {
        style_rows(&self.0)
    }
}

/// One instance's last run, cached so the chart does not recompile every frame.
struct Run {
    source: Arc<str>,
    inputs: HashMap<String, StoredInput>,
    /// The series the run was started for: its output is of these bars.
    series: Series,
    /// The chart colours the script ran against; a script that reads them runs again when they
    /// change.
    theme: ChartTheme,
    /// See [`imported_libraries`].
    libraries: Option<u64>,
    worker: PineWorker,
    /// The `request.*` series the worker's run reads, and until it has replayed those of the run
    /// it replaced. Dropped with the run, which releases them.
    held_series: SeriesHold,
    requested: Option<RunRevision>,
    /// Only this generation can complete the pending request.
    generation: u64,
    /// Which run of this chart this is; a restart (new source, inputs, symbol) is a new epoch.
    epoch: u64,
    /// The `log.*()` messages the run wrote. They belong to the run, not to an output generation:
    /// a result whose output went stale still carries messages nothing else will deliver.
    logs: LogHistory,
    /// From the last run that compiled, this one or one it replaced. `None` until one is in: a
    /// script claims no pane before its declaration says which.
    declared: Option<Declared>,
    /// What was computed over `series`: this run's latest result, or until it has one what the run
    /// it replaced last drew cleanly over the same series. `None` while there is neither, and the
    /// run is still to be answered.
    output: Option<Computed>,
    /// A first drawing of confirmed bars while a slow higher-timeframe study catches up.
    /// Never used as a script result, report, alert, failure fallback or input to a new run.
    preview: Option<Computed>,
    /// The runtime failure that stopped this run early.
    error: Option<Diagnostic>,
    /// The last run that finished without a runtime failure: what stays on screen while a newer
    /// source fails to run.
    last_valid: Option<Computed>,
    /// What the chart draws: [`Self::drawing`] as last made, and what for (`None` until the first
    /// styling and after a new result).
    styled: Arc<VisualOutput>,
    styled_with: Option<Styling>,
    /// How often in a row this script failed for want of a series, and when it starts over for it.
    /// Its engine stays stopped once it failed, so nothing else would ask again.
    unserved: Option<(u32, Instant)>,
    /// When the run in flight was first requested; `None` while its latest result is in.
    busy_since: Option<Instant>,
}

impl Run {
    /// Whether this run is of `instance` as it is applied now, over the bars of `series`: what it
    /// computed describes them.
    fn is_of(&self, instance: &PineInstance, series: &Series) -> bool {
        self.source == instance.source && self.inputs == instance.inputs && self.series == *series
    }

    fn status(&self) -> Option<InstanceStatus<'_>> {
        self.output.as_ref().map(|computed| InstanceStatus {
            output: &computed.output,
            error: self.error.as_ref(),
        })
    }

    /// A tick can outrun the first history read. Only the bundled, backward-looking SMA
    /// and ADR plots can use a partial result. Do not expose a custom script's drawings,
    /// shifted values or a strategy report as if they belonged to the latest snapshot.
    fn preview_history(&mut self, output: VisualOutput, ran: Arc<BarSnapshot>, bars: &[Kline]) {
        if self.output.is_some()
            || self.series.construction.is_some()
            || crate::model::chart::ib_desk::history_study(&self.source).is_none()
            || confirmed_prefix(&ran, bars).is_none()
        {
            return;
        }
        let output = Arc::new(output);
        self.declared = Some(Declared(Arc::clone(&output)));
        self.preview = Some(Computed { output, bars: ran });
        self.styled_with = None;
    }

    /// Where the output's bars lie among the chart's. Check the preview again whenever the
    /// chart moves: correcting or prepending history invalidates its entire warm-up.
    fn bar_map(&self, bars: &[Kline]) -> Option<BarMap> {
        if let Some(computed) = &self.output {
            return computed.bars.map_to(bars);
        }
        let prefix = confirmed_prefix(&self.preview.as_ref()?.bars, bars)?;
        BarMap::new(prefix, bars)
    }

    /// `output` with the style choices applied and laid on the chart's bars as `map` says, or
    /// only where the script draws without one.
    fn drawing(&self, instance: &PineInstance, map: Option<&BarMap>) -> Arc<VisualOutput> {
        match (self.output.as_ref().or(self.preview.as_ref()), map) {
            (Some(computed), Some(map)) => {
                if instance.style_overrides.is_empty()
                    && map.is_identity(computed.output.bar_count)
                    && (!instance.tables_below || computed.output.tables.is_empty())
                    && !computed.output.fills.iter().any(|fill| fill.fill_gaps)
                {
                    return Arc::clone(&computed.output);
                }
                let mut visual = StyleOverrides::new(instance.style_overrides.clone())
                    .apply(&computed.output)
                    .on_bars(map)
                    .index_fill_gaps();
                // Drop tables only in the styled chart view. The dock reads the original
                // run. This also removes on-chart table hit regions and frozen overlays.
                if instance.tables_below {
                    visual.tables.clear();
                }
                Arc::new(visual)
            }
            _ => self
                .declared
                .as_ref()
                .map_or_else(Arc::default, Declared::placement),
        }
    }

    /// The last drawing made, if the instance's style and bar map still apply.
    fn styled_as(
        &self,
        instance: &PineInstance,
        map: Option<&BarMap>,
    ) -> Option<&Arc<VisualOutput>> {
        let made = self.styled_with.as_ref()?;
        (made.matches(instance) && made.map.as_ref() == map).then_some(&self.styled)
    }

    /// Makes the styled view again if the style, output or placement changed.
    fn restyle(&mut self, instance: &PineInstance, bars: &Arc<BarSnapshot>, chart: &[Kline]) {
        if self
            .styled_with
            .as_ref()
            .is_some_and(|made| Arc::ptr_eq(&made.bars, bars) && made.matches(instance))
        {
            return;
        }
        let map = self.bar_map(chart);
        if self.styled_as(instance, map.as_ref()).is_none() {
            self.styled = self.drawing(instance, map.as_ref());
        }
        self.styled_with = Some(Styling {
            overrides: instance.style_overrides.clone(),
            tables_below: instance.tables_below,
            bars: Arc::clone(bars),
            map,
        });
    }
}

impl Styling {
    fn matches(&self, instance: &PineInstance) -> bool {
        self.tables_below == instance.tables_below && self.overrides == instance.style_overrides
    }
}

/// The runs of the scripts on one chart, by instance id.
#[derive(Default)]
pub struct ChartRuns {
    runs: HashMap<u64, Run>,
    /// The next drawn frame must start fresh workers even if prices did not change.
    refresh_requested: bool,
    company: Option<(String, Arc<degenview_fundamentals::Snapshot>)>,
    /// Counts the runs this chart started, so each gets an epoch of its own: an instance id is
    /// reused once its script is removed, a run is never.
    epochs: u64,
    /// The instances whose realtime messages are not kept (the pane's Disable logging). The script
    /// keeps running; only what it writes from now on is left out.
    logging_paused: HashSet<u64>,
    handed: Option<HandedBars>,
}

impl ChartRuns {
    /// Data is provided by the chart's verified instrument. No script can
    /// choose another issuer or initiate a filing request from a worker.
    pub(crate) fn set_company(
        &mut self,
        instrument: &local_charts_market_core::InstrumentId,
        data: Option<&degenview_fundamentals::Snapshot>,
    ) {
        let data = data.filter(|s| s.facts.data.is_some() || s.filings.data.is_some());
        let next = data.map(|s| {
            (
                format!(
                    "{}:{}",
                    instrument.source.watchlist_slug(),
                    instrument.symbol
                ),
                s,
            )
        });
        match (&self.company, &next) {
            (None, None) => return,
            (Some((before, held)), Some((after, new)))
                if before == after && super::financial::same(held, new) =>
            {
                return;
            }
            _ => {}
        }
        self.company = next.map(|(key, snapshot)| (key, Arc::new(snapshot.clone())));
        self.runs
            .retain(|_, run| !super::financial::needed(&run.source));
    }

    fn company_for(
        &self,
        symbol: &SymbolInfo,
        source: &str,
    ) -> Option<Arc<degenview_fundamentals::Snapshot>> {
        let (ticker, data) = self.company.as_ref()?;
        let plain = crate::model::chart::session_choice::split(&symbol.ticker_id).0;
        (plain == ticker && super::financial::needed(source)).then(|| Arc::clone(data))
    }

    /// Whether a script here reads the user's own data, so that what it drew may carry it.
    pub fn read_own_data(&self) -> bool {
        self.runs
            .values()
            .any(|run| run.held_series.read_own_data())
    }

    /// Stops every run; the next frame starts the visible instances afresh. Logging choices stay.
    pub fn stop_all(&mut self) {
        self.runs.clear();
        self.handed = None;
    }

    pub(crate) fn refresh(&mut self) {
        // Restart through start() so the last valid picture survives the wait.
        self.refresh_requested = true;
        self.handed = None;
    }

    /// Stops instance `id`'s run and forgets its logging choice (the script was removed).
    pub fn remove(&mut self, id: u64) {
        self.suspend(id);
        self.logging_paused.remove(&id);
    }

    /// The next frame may be a long way off (a solo chart, or no bars yet).
    /// Drop the worker and release its data as soon as the study stops showing.
    pub fn suspend(&mut self, id: u64) {
        self.runs.remove(&id);
        if self.runs.is_empty() {
            self.handed = None;
        }
    }

    /// What the user can restyle in an instance's output, as the script itself draws it: a matter
    /// of the script, so it stays known while it runs again over other bars. `None` until the
    /// script has run.
    pub fn style_rows(&self, id: u64) -> Option<Vec<StyleRow>> {
        Some(self.runs.get(&id)?.declared.as_ref()?.style_rows())
    }

    /// The messages an instance's script wrote with `log.*()` in its current run.
    pub fn logs(&self, id: u64) -> Option<PineLogs<'_>> {
        self.runs.get(&id).map(|run| PineLogs {
            epoch: run.epoch,
            history: &run.logs,
        })
    }

    /// Forgets the messages kept for an instance's run. The run goes on and writes more.
    pub fn clear_logs(&mut self, id: u64) {
        if let Some(run) = self.runs.get_mut(&id) {
            run.logs.clear();
        }
    }

    /// Whether an instance keeps the messages it writes in realtime.
    pub fn logging(&self, id: u64) -> bool {
        !self.logging_paused.contains(&id)
    }

    /// Turns the keeping of an instance's realtime messages on or off. Messages already kept stay.
    pub fn set_logging(&mut self, id: u64, enabled: bool) {
        if enabled {
            self.logging_paused.remove(&id);
        } else {
            self.logging_paused.insert(id);
        }
    }

    /// The instance's output and failure over the series of the run it has, once there is a
    /// result. For a view of the chart that run was started by; see [`Self::status_of`].
    pub fn status(&self, id: u64) -> Option<InstanceStatus<'_>> {
        self.runs.get(&id)?.status()
    }

    /// [`Self::status`] of `instance` as it is applied now over `series`, `None` where the run is
    /// of something else: what to answer when no frame may have brought the runs up to date.
    pub fn status_of(
        &self,
        instance: &PineInstance,
        series: &Series,
    ) -> Option<InstanceStatus<'_>> {
        self.runs
            .get(&instance.id)
            .filter(|run| instance.runs_on(series.timeframe) && run.is_of(instance, series))?
            .status()
    }

    /// Whether a result is outstanding, including before the busy mark becomes visible.
    pub fn pending(&self, id: u64) -> bool {
        self.runs
            .get(&id)
            .is_some_and(|run| run.busy_since.is_some())
    }

    /// Whether the instance's latest run has been going on long enough to show a busy state. A
    /// hidden instance has no run, so it is never busy.
    pub fn busy(&self, id: u64, now: Instant) -> bool {
        self.runs
            .get(&id)
            .is_some_and(|run| is_slow(run.busy_since, now))
    }

    /// The runtime failure that stopped the instance's run early.
    pub fn error(&self, id: u64) -> Option<&Diagnostic> {
        self.runs.get(&id)?.error.as_ref()
    }

    /// Whether a run of the instance has finished cleanly, so a later failure leaves real output
    /// up.
    pub fn has_valid_output(&self, id: u64) -> bool {
        self.runs
            .get(&id)
            .is_some_and(|run| run.last_valid.is_some())
    }

    /// The instance's output as the script made it (strategy report, alerts), on the run's own bar
    /// numbers, once a script that compiled has computed one.
    pub fn output(&self, id: u64) -> Option<&VisualOutput> {
        self.computed(id).map(|(output, _)| output)
    }

    /// [`Self::output`] with the bars it was computed over, which the chart's may have moved on
    /// from. A script that stopped got through only the first of them.
    pub fn computed(&self, id: u64) -> Option<(&VisualOutput, &BarSnapshot)> {
        let run = self.runs.get(&id)?;
        run.declared.as_ref()?;
        let computed = run.output.as_ref()?;
        Some((&computed.output, &computed.bars))
    }

    /// The visible instances' last styled outputs for a chart of `bars` of `series`, in order and
    /// laid on those bars: of a run over another series, only where its script draws. Unlike
    /// [`Self::update`] it starts and requests nothing.
    pub fn last_outputs(
        &self,
        instances: &[PineInstance],
        series: &Series,
        bars: &[Kline],
    ) -> Vec<(Arc<VisualOutput>, VisualOrder, u64)> {
        instances
            .iter()
            .filter(|instance| instance.runs_on(series.timeframe))
            .filter_map(|instance| {
                let run = self.runs.get(&instance.id)?;
                let declared = run.declared.as_ref()?;
                let output = if !run.is_of(instance, series) {
                    declared.placement()
                } else {
                    let map = run.bar_map(bars);
                    run.styled_as(instance, map.as_ref())
                        .map_or_else(|| run.drawing(instance, map.as_ref()), Arc::clone)
                };
                Some((output, instance.visual_order, instance.id))
            })
            .collect()
    }

    /// The visible instances' styled outputs in order, laid on the chart's bars, after taking in
    /// what their workers finished and asking for a run of each whose script, inputs, market, look
    /// or bars changed.
    pub fn update(
        &mut self,
        repaint: &egui::Context,
        chart: &ChartFrame<'_>,
        instances: &[PineInstance],
    ) -> Vec<(Arc<VisualOutput>, VisualOrder, u64)> {
        self.update_at(repaint, chart, instances, crate::clock::now_ms())
    }

    fn update_at(
        &mut self,
        repaint: &egui::Context,
        chart: &ChartFrame<'_>,
        instances: &[PineInstance],
        now_ms: i64,
    ) -> Vec<(Arc<VisualOutput>, VisualOrder, u64)> {
        let refresh = std::mem::take(&mut self.refresh_requested);
        let visible = instances
            .iter()
            .filter(|i| i.runs_on(chart.series.timeframe));
        if visible.clone().next().is_none() {
            self.runs.clear();
            self.handed = None;
            return Vec::new();
        }
        let bars = self.handed_bars(&chart.series, chart.bars);
        let revision = RunRevision {
            candles: bars.fingerprint,
            visible_range: chart.visible_range,
            last_is_closed: last_candle_is_closed(
                chart.bars,
                chart.series.symbol.market_time_ms(now_ms),
            ),
            replayed: chart.replayed,
        };
        let bars = Arc::clone(&bars.bars);
        let visible_ids: HashSet<u64> = visible.clone().map(|instance| instance.id).collect();
        self.runs.retain(|id, _| visible_ids.contains(id));
        // Keep the visual order, but start the widest cold daily-history
        // request first. Short studies can join its first page even when
        // the history pool has only one free worker. No per-tick sorting.
        let mut startup = Vec::new();
        let mut outputs = Vec::new();
        for instance in visible {
            let configured = self.runs.get(&instance.id).is_some_and(|run| {
                run.is_of(instance, &chart.series)
                    // Another background is a reason to run again only for a script that reads it.
                    && (run.theme == chart.theme || !reads_chart_colors(&instance.source))
                    // A series it requested was rewritten: its earlier bars are computed again.
                    && !run.held_series.restated()
                    && run.libraries == imported_libraries(&instance.source)
            });
            let again = self.runs.get(&instance.id).is_some_and(|run| {
                run.busy_since.is_none()
                    && run
                        .unserved
                        .is_some_and(|(_, due)| run.error.is_some() && Instant::now() >= due)
            });
            if refresh || !configured || again {
                self.start(repaint, chart, instance);
            }
            let Some(run) = self.runs.get_mut(&instance.id) else {
                continue;
            };
            while let Some(result) = run.worker.poll(run.generation, &bars) {
                let mut batch = result.logs;
                if self.logging_paused.contains(&instance.id) {
                    batch.events.retain(|event| !event.realtime);
                }
                run.logs.apply(batch);
                if result.generation != run.generation {
                    if result.error.is_none() {
                        run.preview_history(result.output, result.bars, chart.bars);
                    }
                    continue;
                }
                run.preview = None;
                run.busy_since = None;
                let computed = Computed {
                    output: Arc::new(result.output),
                    bars: result.bars,
                };
                let shown = match (&result.error, run.last_valid.clone()) {
                    (None, _) => {
                        run.last_valid = Some(computed.clone());
                        computed
                    }
                    (Some(_), Some(valid)) => valid,
                    (Some(_), None) => computed,
                };
                let compiled = result.placement_known || run.last_valid.is_some();
                run.declared = compiled.then(|| Declared(Arc::clone(&shown.output)));
                run.output = Some(shown);
                run.unserved = result
                    .error
                    .as_ref()
                    .filter(|error| error.code == NO_SERIES)
                    .map(|_| {
                        let failures = run.unserved.map_or(0, |(failures, _)| failures);
                        let wait = start_over_after(failures);
                        repaint.request_repaint_after(wait);
                        (failures.saturating_add(1), Instant::now() + wait)
                    });
                run.error = result.error;
                run.styled_with = None;
            }
            // Only a script that reads the visible range depends on where the chart is scrolled:
            // for every other one, panning is not a reason to run it again.
            let (revision, visible_range) = if reads_visible_range(&instance.source) {
                (revision, chart.visible_range)
            } else {
                (
                    RunRevision {
                        visible_range: None,
                        ..revision
                    },
                    None,
                )
            };
            if run.requested != Some(revision) {
                run.generation = run.generation.wrapping_add(1);
                run.requested = Some(revision);
                let request = WorkerRequest {
                    generation: run.generation,
                    bars: Arc::clone(&bars),
                    visible_range,
                    now_ms,
                    replayed: chart.replayed,
                };
                if run.generation == 1
                    && let Some(study) =
                        crate::model::chart::ib_desk::history_study(&instance.source)
                {
                    use crate::model::chart::ib_desk::HistoryStudy;
                    let priority = match study {
                        HistoryStudy::Monthly => 0,
                        HistoryStudy::Weekly => 1,
                        HistoryStudy::Daily => 2,
                        HistoryStudy::Adr => 3,
                    };
                    startup.push((priority, instance.id, request));
                } else {
                    run.worker.request(request);
                }
                run.busy_since.get_or_insert_with(Instant::now);
            } else if run.busy_since.is_some() {
                // A previous turn just finished. Requeue only after this frame had the
                // opportunity to replace a pending snapshot with a still newer one.
                run.worker.start_pending();
            }
            if let Some(since) = run.busy_since {
                // The chip shows the indicator from the first frame past the threshold.
                if let Some(left) = SHOWN_AFTER.checked_sub(since.elapsed()) {
                    repaint.request_repaint_after(left);
                }
            }
            run.restyle(instance, &bars, chart.bars);
            if run.declared.is_some() {
                outputs.push((Arc::clone(&run.styled), instance.visual_order, instance.id));
            }
        }
        startup.sort_by_key(|(priority, _, _)| *priority);
        for (_, id, request) in startup {
            if let Some(run) = self.runs.get_mut(&id) {
                run.worker.request(request);
            }
        }
        outputs
    }

    /// Starts a new run of `instance` over the chart's series, in a new epoch. Until it has its
    /// own output, what the run it replaces last drew cleanly stays up if it was of the same
    /// series. What the script declared stays known whatever the bars are, and however many runs
    /// are replaced before one answers, so the chart does not lose and regain panes.
    fn start(&mut self, repaint: &egui::Context, chart: &ChartFrame<'_>, instance: &PineInstance) {
        self.epochs += 1;
        let previous = self.runs.remove(&instance.id);
        let last_valid = previous
            .as_ref()
            .filter(|run| run.series == chart.series && run.inputs == instance.inputs)
            .and_then(|run| run.last_valid.clone());
        let unserved = previous
            .as_ref()
            .filter(|run| run.is_of(instance, &chart.series))
            .and_then(|run| run.unserved);
        let held_series = previous
            .as_ref()
            .map(|run| run.held_series.succeeding())
            .unwrap_or_default();
        let declared = previous.and_then(|run| run.declared);
        let worker = PineWorker::new(
            WorkerConfig {
                company: self.company_for(&chart.series.symbol, &instance.source),
                adjusted_history: chart.series.adjusted_history.clone(),
                theme: chart.theme,
                source: instance.source.to_string(),
                inputs: instance.input_values(),
                symbol: chart.series.symbol.clone(),
                bar_seconds: chart.series.bar_seconds,
                timeframe: chart.series.timeframe,
                series: held_series.clone(),
            },
            repaint.clone(),
        );
        self.runs.insert(
            instance.id,
            Run {
                source: instance.source.clone(),
                inputs: instance.inputs.clone(),
                series: chart.series.clone(),
                theme: chart.theme,
                libraries: imported_libraries(&instance.source),
                worker,
                held_series,
                requested: None,
                generation: 0,
                epoch: self.epochs,
                logs: LogHistory::default(),
                declared,
                styled: Arc::default(),
                styled_with: None,
                output: last_valid.clone(),
                preview: None,
                error: None,
                last_valid,
                unserved,
                busy_since: None,
            },
        );
    }

    /// Comparing unchanged frames is cheaper than hashing them again.
    fn handed_bars(&mut self, series: &Series, bars: &[Kline]) -> &HandedBars {
        if !self
            .handed
            .as_ref()
            .is_some_and(|handed| handed.matches(series, bars))
        {
            self.handed = Some(HandedBars::publish(series, bars));
        }
        self.handed.as_ref().expect("bars were just handed")
    }

    /// Built-ins on the same chart share the scripts' snapshot. A chart
    /// with just built-ins can also share with other views of the market.
    pub(crate) fn indicator_bars(&self, series: &Series, bars: &[Kline]) -> Arc<BarSnapshot> {
        if let Some(handed) = &self.handed
            && handed.matches(series, bars)
        {
            return Arc::clone(&handed.bars);
        }
        HandedBars::publish(series, bars).bars
    }

    /// What keeps the series instance `id`'s run reads.
    #[cfg(test)]
    pub(crate) fn held_series_for_tests(&self, id: u64) -> Option<SeriesHold> {
        self.runs.get(&id).map(|run| run.held_series.clone())
    }

    /// Which request instance `id`'s run is on.
    #[cfg(test)]
    pub(crate) fn generation_for_tests(&self, id: u64) -> Option<u64> {
        self.runs.get(&id).map(|run| run.generation)
    }

    /// What instance `id`'s last run drew, with its style applied.
    #[cfg(test)]
    pub(crate) fn styled_for_tests(&self, id: u64) -> Option<&VisualOutput> {
        self.runs.get(&id).map(|run| &*run.styled)
    }
}
