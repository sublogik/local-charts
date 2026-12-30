//! Pending drops a reply, but a request queued behind chart history can
//! still start much later. Give the worker a weak reference to the demand.
use super::{Failure, Notify};
use crate::service::work_queue::{self, Pending};
use local_charts_market_core::DataSource;
use std::sync::Arc;

pub(super) enum Lane {
    Public,
    Ibkr,
    Background,
}

pub(super) struct Job<T> {
    pending: Pending<Result<T, Failure>>,
    _interest: Arc<()>,
}

impl<T: Send + 'static> Job<T> {
    pub fn start(
        lane: Lane,
        notify: Option<&Notify>,
        request: impl FnOnce(&dyn Fn() -> bool) -> Result<T, Failure> + Send + 'static,
    ) -> Self {
        let interest = Arc::new(());
        let run = guarded(&interest, request);
        let notify = notify.cloned();
        let pending = match lane {
            Lane::Public => work_queue::start(notify, run),
            Lane::Ibkr => work_queue::start_for(DataSource::Ibkr, notify, run),
            Lane::Background => work_queue::start_background_for(DataSource::Ibkr, notify, run),
        };
        Self {
            pending,
            _interest: interest,
        }
    }

    pub fn poll(&mut self) -> Option<Result<T, Failure>> {
        self.pending.poll_or(|| Err(Failure::Unavailable))
    }
}

fn guarded<T>(
    interest: &Arc<()>,
    request: impl FnOnce(&dyn Fn() -> bool) -> Result<T, Failure> + Send + 'static,
) -> impl FnOnce() -> Result<T, Failure> + Send + 'static {
    let weak = Arc::downgrade(interest);
    move || {
        let wanted = || weak.strong_count() != 0;
        if !wanted() {
            return Err(Failure::Unavailable);
        }
        request(&wanted)
    }
}

#[cfg(test)]
mod tests;
