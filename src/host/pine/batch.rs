//! Scripts run once each over the same bars, one after the other on the work queue: what the
//! indicator picker draws its previews from. Each result is handed over as it finishes, so a frame
//! never waits for a script.

use eframe::egui;
use local_charts_market_core::Kline;
use local_charts_market_core::lock::lock;
use local_charts_pine::compiler::program::{SymbolInfo, VisualOutput};
use local_charts_pine::syntax::token::Diagnostic;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

/// One script's run: what it drew, and the failure that stopped it, if one did.
pub struct Finished<K> {
    pub key: K,
    pub output: VisualOutput,
    pub failure: Option<Diagnostic>,
}

/// A batch of runs in flight. Dropping it stops the batch after the script running then.
pub struct BatchRun<K> {
    results: Receiver<Finished<K>>,
    // A queued turn keeps only a weak reference to this slot. Closing the picker
    // immediately releases its remaining scripts, bars and series.
    _pending: Arc<Mutex<Option<Batch<K>>>>,
}

struct Batch<K> {
    scripts: std::vec::IntoIter<(K, String)>,
    bars: Arc<Vec<Kline>>,
    symbol: SymbolInfo,
    sender: Sender<Finished<K>>,
    // Retain provider results across turns but release them after the last one.
    hold: super::SeriesHold,
    repaint: egui::Context,
}

impl<K: Send + 'static> Batch<K> {
    fn enqueue(self, pending: &Arc<Mutex<Option<Self>>>) {
        let Some((_, source)) = self.scripts.as_slice().first() else {
            return;
        };
        let queue = super::chart::script_queue(source);
        let notify = (&self.repaint).into();
        *lock(pending) = Some(self);
        let pending = Arc::downgrade(pending);
        // The picker shares its queue with applied studies. Yield after each script,
        // including between a local preview and a script that needs provider data.
        let _ = queue.start(Some(notify), move || {
            let Some(pending) = pending.upgrade() else {
                return;
            };
            let Some(mut batch) = lock(&pending).take() else {
                return;
            };
            let Some((key, source)) = batch.scripts.next() else {
                return;
            };
            let (output, failure) = super::run_holding(
                &source,
                &batch.bars,
                &batch.symbol,
                &HashMap::new(),
                None,
                batch.hold.clone(),
            );
            if batch
                .sender
                .send(Finished {
                    key,
                    output,
                    failure,
                })
                .is_ok()
            {
                batch.enqueue(&pending);
            }
        });
    }
}

impl<K: Send + 'static> BatchRun<K> {
    /// Runs every `(key, source)` in order over `bars` at its default inputs, repainting as each
    /// one finishes.
    pub fn start(
        scripts: Vec<(K, String)>,
        bars: Arc<Vec<Kline>>,
        symbol: SymbolInfo,
        repaint: egui::Context,
    ) -> Self {
        let (sender, results) = channel();
        let pending = Arc::new(Mutex::new(None));
        Batch {
            scripts: scripts.into_iter(),
            bars,
            symbol,
            sender,
            hold: super::SeriesHold::default(),
            repaint,
        }
        .enqueue(&pending);
        Self {
            results,
            _pending: pending,
        }
    }

    /// The runs finished since the last call.
    pub fn finished(&self) -> impl Iterator<Item = Finished<K>> + '_ {
        self.results.try_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_turns_preserve_order_across_queues_and_release_their_bars() {
        let bars = Arc::new(vec![Kline {
            open_time: 0,
            close_time: 59_999,
            open: 1.,
            high: 2.,
            low: 1.,
            close: 2.,
            volume: 1.,
        }]);
        let local = "//@version=6\nindicator(\"Preview\")\nplot(close)";
        let batch = BatchRun::start(
            vec![
                (1, local.to_owned()),
                // Conservative matching puts this script on the history queue without a fetch.
                (2, format!("{local}\n// request")),
                (3, local.to_owned()),
            ],
            Arc::clone(&bars),
            SymbolInfo::default(),
            egui::Context::default(),
        );
        let mut keys = vec![];
        crate::service::work_queue::wait_until("picker previews did not finish", || {
            for result in batch.finished() {
                assert!(result.failure.is_none());
                keys.push(result.key);
            }
            keys.len() == 3 && Arc::strong_count(&bars) == 1
        });
        assert_eq!(keys, [1, 2, 3]);
    }
}
