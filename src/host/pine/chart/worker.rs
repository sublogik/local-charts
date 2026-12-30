//! One applied script's background runner: a persistent `ExecutionController` fed the chart's
//! bars on the work queue, latest request first.

use super::super::{KlineSecurityDataProvider, SeriesHold};
use super::script_queue;
#[cfg(test)]
use crate::service::work_queue;
use crate::service::work_queue::{Pending, WorkQueue};
use crate::store::scripts::registry::LibraryRegistry;
use eframe::egui;
use local_charts_market_core::Timeframe;
use local_charts_market_core::lock::lock;
use local_charts_pine::compiler::program::{ChartTheme, InputValue, SymbolInfo, VisualOutput};
use local_charts_pine::logs::LogBatch;
use local_charts_pine::runtime::bars::BarSnapshot;
use local_charts_pine::runtime::execution::ExecutionController;
use local_charts_pine::syntax::token::{Diagnostic, Limits};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct WorkerRequest {
    pub(super) generation: u64,
    /// The bars to run over, shared with every other request made from the same bars.
    pub(super) bars: Arc<BarSnapshot>,
    pub(super) visible_range: Option<(i64, i64)>,
    pub(super) now_ms: i64,
    pub(super) replayed: bool,
}

pub(super) struct WorkerResult {
    pub(super) generation: u64,
    /// The exact shared snapshot this output describes, even after a newer tick arrives.
    pub(super) bars: Arc<BarSnapshot>,
    pub(super) output: VisualOutput,
    pub(super) error: Option<Diagnostic>,
    pub(super) logs: LogBatch,
    /// The controller compiled the declaration, so `output.overlay` is authoritative even when
    /// execution stopped with a runtime error.
    pub(super) placement_known: bool,
}

/// What the controller is built from, on the first request.
pub(super) struct WorkerConfig {
    pub(super) company: Option<Arc<degenview_fundamentals::Snapshot>>,
    pub(super) adjusted_history: Option<crate::model::chart::adjusted::AdjustedHistory>,
    pub(super) theme: ChartTheme,
    pub(super) source: String,
    pub(super) inputs: HashMap<String, InputValue>,
    pub(super) symbol: SymbolInfo,
    /// The length of the chart's bars, when their times cannot say (price-based charts).
    pub(super) bar_seconds: Option<f64>,
    /// The timeframe the chart is set to.
    pub(super) timeframe: Option<Timeframe>,
    /// Keeps the `request.*` series the run reads.
    pub(super) series: SeriesHold,
}

enum WorkerEngine {
    Uninitialized(WorkerConfig),
    Ready(Box<ExecutionController>),
    Failed(Diagnostic),
}

struct WorkerState {
    engine: Option<WorkerEngine>,
    pending: Option<WorkerRequest>,
}

/// One in-flight update or unread result, and at most one newer snapshot. Each job executes
/// exactly once. The next update joins the back of the queue when the UI takes the result.
pub(super) struct PineWorker {
    state: Arc<Mutex<WorkerState>>,
    result: Option<Pending<Option<WorkerResult>>>,
    queue: &'static WorkQueue,
    repaint: egui::Context,
    cancellation: Arc<AtomicBool>,
}

impl PineWorker {
    pub(super) fn new(config: WorkerConfig, repaint: egui::Context) -> Self {
        Self {
            queue: script_queue(&config.source),
            state: Arc::new(Mutex::new(WorkerState {
                engine: Some(WorkerEngine::Uninitialized(config)),
                pending: None,
            })),
            result: None,
            repaint,
            cancellation: Arc::new(AtomicBool::new(false)),
        }
    }

    #[cfg(all(test, feature = "alloc-count"))]
    pub(super) fn install_fixture(&self, controller: ExecutionController) {
        lock(&self.state).engine = Some(WorkerEngine::Ready(Box::new(controller)));
    }

    #[cfg(all(test, feature = "alloc-count"))]
    pub(super) fn drop_fixture(&self) {
        lock(&self.state).engine = None;
    }

    #[cfg(all(test, feature = "alloc-count"))]
    pub(super) fn desk_buffers(&self) -> (usize, usize) {
        let state = lock(&self.state);
        let Some(WorkerEngine::Ready(controller)) = &state.engine else {
            panic!("measure only settled workers");
        };
        controller.desk_buffers()
    }

    pub(super) fn request(&mut self, request: WorkerRequest) {
        lock(&self.state).pending = Some(request);
        self.start_pending();
    }

    pub(super) fn start_pending(&mut self) {
        if self.result.is_some() || lock(&self.state).pending.is_none() {
            return;
        }
        // A closed chart or changed symbol must release its controller and bars immediately,
        // even if this queue is backed up. No lock is held during compilation or a data read.
        let state = Arc::downgrade(&self.state);
        let cancellation = Arc::clone(&self.cancellation);
        self.result = Some(self.queue.start(Some((&self.repaint).into()), move || {
            let state = state.upgrade()?;
            let (request, engine) = {
                let mut state = lock(&state);
                (state.pending.take()?, state.engine.take()?)
            };
            let mut engine = match engine {
                WorkerEngine::Uninitialized(config) => {
                    let mut provider = KlineSecurityDataProvider::for_study(
                        config.series.clone(),
                        &config.source,
                        &config.inputs,
                        config.adjusted_history,
                    );
                    provider.company = config
                        .company
                        .as_deref()
                        .map(super::super::financial::from_snapshot);
                    match ExecutionController::new(
                        &config.source,
                        config.inputs,
                        config.symbol,
                        request.visible_range,
                        Limits::default(),
                        &LibraryRegistry,
                        Some(Box::new(provider)),
                        Some(cancellation),
                    ) {
                        Ok(controller) => {
                            let controller = controller
                                .with_theme(config.theme)
                                .with_logs()
                                .with_recent_bars_kept();
                            let controller = match config.timeframe {
                                Some(timeframe) => controller.with_timeframe(timeframe),
                                None => controller,
                            };
                            WorkerEngine::Ready(Box::new(match config.bar_seconds {
                                Some(seconds) => controller.with_bar_seconds(seconds),
                                None => controller,
                            }))
                        }
                        Err(error) => {
                            // A script that does not compile reads nothing.
                            config.series.settle();
                            WorkerEngine::Failed(error)
                        }
                    }
                }
                engine => engine,
            };
            let result = match &mut engine {
                WorkerEngine::Ready(controller) => {
                    controller.set_replayed(request.replayed);
                    let update = controller.update_shared(
                        &request.bars,
                        request.visible_range,
                        request.now_ms,
                    );
                    WorkerResult {
                        generation: request.generation,
                        bars: request.bars,
                        output: update.output,
                        error: update.error,
                        logs: update.logs,
                        placement_known: true,
                    }
                }
                WorkerEngine::Failed(error) => {
                    WorkerResult::failed(request.generation, request.bars, error.clone())
                }
                WorkerEngine::Uninitialized(_) => unreachable!(),
            };
            lock(&state).engine = Some(engine);
            Some(result)
        }));
    }

    pub(super) fn poll(
        &mut self,
        generation: u64,
        bars: &Arc<BarSnapshot>,
    ) -> Option<WorkerResult> {
        let answer = self.result.as_mut()?.poll_or(|| None)?;
        self.result = None;
        if let Some(result) = answer {
            return Some(result);
        }
        // A panic never kills a pool thread or leaves a chart waiting forever. A replacement
        // configuration gets its own controller and can retry, as for a compile failure.
        let error = Diagnostic::error(
            "PINE9999",
            local_charts_pine::DiagnosticCategory::Runtime,
            "The script stopped unexpectedly.",
            local_charts_pine::SourceRange::ZERO,
        );
        let mut state = lock(&self.state);
        state.engine = Some(WorkerEngine::Failed(error.clone()));
        state.pending = None;
        Some(WorkerResult::failed(generation, Arc::clone(bars), error))
    }
}

impl WorkerResult {
    fn failed(generation: u64, bars: Arc<BarSnapshot>, error: Diagnostic) -> Self {
        Self {
            generation,
            bars,
            output: VisualOutput::default(),
            error: Some(error),
            logs: LogBatch::default(),
            placement_known: false,
        }
    }
}

impl Drop for PineWorker {
    fn drop(&mut self) {
        self.cancellation.store(true, Ordering::Release);
        lock(&self.state).pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn test_worker(queue: &'static WorkQueue) -> PineWorker {
        let mut worker = PineWorker::new(
            WorkerConfig {
                company: None,
                adjusted_history: None,
                theme: ChartTheme::DARK,
                source: "//@version=6\nindicator(\"Test\")\nplot(close)\n".to_string(),
                inputs: HashMap::new(),
                symbol: SymbolInfo::default(),
                bar_seconds: None,
                timeframe: Some(Timeframe::HOUR_1),
                series: SeriesHold::default(),
            },
            egui::Context::default(),
        );
        worker.queue = queue;
        worker
    }

    fn request(generation: u64, bars: &Arc<BarSnapshot>) -> WorkerRequest {
        WorkerRequest {
            generation,
            bars: Arc::clone(bars),
            visible_range: None,
            now_ms: crate::clock::now_ms(),
            replayed: false,
        }
    }

    #[test]
    fn the_default_desk_can_draw_local_studies_while_history_is_blocked() {
        use crate::model::study_templates::Starter;

        let scripts = Starter::Desk.studies(Timeframe::DAY_1).scripts;
        let mut counts = [0, 0];
        for study in scripts {
            let history = crate::model::chart::ib_desk::history_study(&study.source).is_some();
            let expected = if history {
                &work_queue::SCRIPT_HISTORY
            } else {
                &work_queue::SCRIPTS
            };
            assert!(
                std::ptr::eq(script_queue(&study.source), expected),
                "{}",
                study.name
            );
            counts[history as usize] += 1;
        }
        assert!(counts.iter().all(|&n| n > 0));
        assert!(std::ptr::eq(
            script_queue("import author/library/1"),
            &work_queue::SCRIPT_HISTORY
        ));
        assert!(!std::ptr::eq(
            &work_queue::SCRIPTS,
            &work_queue::SCRIPT_HISTORY
        ));
    }

    #[test]
    fn each_turn_uses_the_newest_bars_and_releases_cancelled_work() {
        // Occupy only this test's private worker. The first page waits while ticks arrive.
        static QUEUE: WorkQueue = WorkQueue::new(1);
        let (release, hold) = mpsc::channel();
        QUEUE.submit(move || {
            let _ = hold.recv_timeout(Duration::from_secs(5));
        });
        let bars = Arc::new(BarSnapshot::new(Arc::new(super::super::tests::hourly(20))));
        let mut worker = test_worker(&QUEUE);
        let obsolete = Arc::new(BarSnapshot::new(Arc::new(super::super::tests::hourly(10))));
        worker.request(request(1, &obsolete));
        worker.request(request(2, &bars));
        assert_eq!(Arc::strong_count(&obsolete), 1);

        let mut cancelled = test_worker(&QUEUE);
        cancelled.request(request(1, &obsolete));
        drop(cancelled);
        assert_eq!(Arc::strong_count(&obsolete), 1);

        // This unrelated job must run before a live script can take a second turn.
        let (between, entered) = mpsc::channel();
        let (go, blocked) = mpsc::channel();
        QUEUE.submit(move || {
            let _ = between.send(());
            let _ = blocked.recv_timeout(Duration::from_secs(5));
        });
        release.send(()).unwrap();
        entered.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.request(request(3, &obsolete));
        let first = worker.poll(3, &bars).expect("first page");
        assert_eq!(first.generation, 2);
        assert!(first.error.is_none());
        assert!(Arc::ptr_eq(&first.bars, &bars));
        assert!(
            worker.result.is_none(),
            "no job submitted before the latest frame"
        );
        worker.request(request(4, &bars));
        assert_eq!(Arc::strong_count(&obsolete), 1);
        assert!(worker.poll(4, &bars).is_none());
        go.send(()).unwrap();
        work_queue::wait_until("the latest tick", || {
            worker
                .poll(4, &bars)
                .is_some_and(|done| done.generation == 4 && done.error.is_none())
        });
        worker.start_pending();
        assert!(worker.result.is_none());
    }

    #[test]
    fn losing_a_job_ends_the_wait_and_does_not_spin() {
        static QUEUE: WorkQueue = WorkQueue::new(1);
        let mut worker = test_worker(&QUEUE);
        let (send, lost) = mpsc::channel();
        drop(send);
        worker.result = Some(Pending::from_receiver(lost));
        let bars = Arc::new(BarSnapshot::new(Arc::new(super::super::tests::hourly(10))));
        assert_eq!(
            worker.poll(1, &bars).unwrap().error.unwrap().code,
            "PINE9999"
        );
        assert!(worker.poll(1, &bars).is_none());
    }
}
