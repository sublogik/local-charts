//! A cache reader that returns owned strings or texture ids would otherwise
//! release its last pin in the middle of painting. Give each window the
//! references it used until that window replaces its frame. Background
//! callers outside a pass continue to own their results directly.

use crate::service::notify::Notify;
use local_charts_market_core::lock::lock;
use std::cell::RefCell;
use std::sync::{Arc, Mutex, Weak};

type Pins = Vec<Arc<dyn Send + Sync>>;

#[derive(Default)]
pub(crate) struct Window {
    shown: Pins,
    inbox: Arc<Mutex<Pins>>,
}

#[derive(Clone)]
struct Target {
    inbox: Weak<Mutex<Pins>>,
    wake: Notify,
}

struct Pass {
    target: Target,
    visible: Pins,
}

thread_local! {
    // An immediate child window can paint inside another window's pass.
    static PASSES: RefCell<Vec<Pass>> = const { RefCell::new(Vec::new()) };
}

impl Window {
    pub(crate) fn begin(&mut self, wake: Notify) {
        // Results that arrived since our last pass are safe until this
        // pass ends, even when the visible set exceeds the allowance.
        self.shown.append(&mut lock(&self.inbox));
        PASSES.with_borrow_mut(|passes| {
            passes.push(Pass {
                target: Target {
                    inbox: Arc::downgrade(&self.inbox),
                    wake,
                },
                visible: Vec::new(),
            })
        });
    }

    /// A nested immediate viewport may have a different viewport list.
    /// It cannot close a window that is still on the painting stack.
    pub(crate) fn painting(&self) -> bool {
        PASSES.with_borrow(|passes| {
            passes
                .iter()
                .any(|p| p.target.inbox.ptr_eq(&Arc::downgrade(&self.inbox)))
        })
    }

    pub(crate) fn end(&mut self) {
        let pass = PASSES.with_borrow_mut(Vec::pop).expect("cache pass began");
        debug_assert!(pass.target.inbox.ptr_eq(&Arc::downgrade(&self.inbox)));
        self.shown = pass.visible;
    }
}

/// Pin a result for this window or keep the caller's own lifetime outside paint.
pub(crate) fn show<T: Send + Sync + 'static>(value: &Arc<T>) {
    PASSES.with_borrow_mut(|passes| {
        if let Some(pass) = passes.last_mut() {
            pass.visible.push(value.clone());
        }
    });
}

/// The windows waiting for one job. Another window can request the
/// same mark or series while it is loading, and the first can close.
#[derive(Default)]
pub(crate) struct Delivery(Mutex<Vec<Target>>);

pub(crate) fn requested() -> Delivery {
    let job = Delivery::default();
    job.join();
    job
}

impl Delivery {
    pub(crate) fn join(&self) {
        PASSES.with_borrow(|passes| {
            if let Some(pass) = passes.last() {
                let mut targets = lock(&self.0);
                if !targets.iter().any(|t| t.inbox.ptr_eq(&pass.target.inbox)) {
                    targets.push(pass.target.clone());
                }
            }
        });
    }

    /// Give each consumer one pass to collect the answer.
    pub(crate) fn hold<T: Send + Sync + 'static>(&self, value: &Arc<T>) {
        for target in lock(&self.0).iter() {
            if let Some(inbox) = target.inbox.upgrade() {
                lock(&inbox).push(value.clone());
            }
        }
    }

    /// Notify outside the cache and queue locks. A headless context
    /// without the window hooks can fall back to its own repaint.
    pub(crate) fn wake(&self) -> bool {
        let targets = lock(&self.0).clone();
        let mut woke = false;
        for target in targets {
            if target.inbox.strong_count() != 0 {
                target.wake.notify();
                woke = true;
            }
        }
        woke
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::cache::{Budget, Class};

    #[test]
    fn other_windows_cannot_release_a_delivery_or_a_visible_value() {
        let pool = Budget::new(0);
        let (notify, calls) = crate::service::notify::counting::counter();
        let (mut root, mut child) = (Window::default(), Window::default());
        root.begin(notify.clone());
        child.begin(notify.clone());
        let job = requested();
        child.end();
        let value = Arc::new("outer");
        show(&value);
        let outer = pool.keep(Class::Text, 5, value);
        root.end();

        let value = Arc::new("child");
        let inner = pool.keep(Class::Text, 5, value.clone());
        job.hold(&value);
        drop(value);
        job.wake();
        pool.trim();
        assert!(outer.is_resident());
        assert!(inner.is_resident());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        for _ in 0..3 {
            root.begin(notify.clone());
            root.end();
            pool.trim();
            assert!(!outer.is_resident());
            assert!(inner.is_resident());
        }
        child.begin(notify.clone());
        pool.trim();
        show(&inner.get().expect("available during the consumer's pass"));
        child.end();
        pool.trim();
        assert!(inner.is_resident());
        child.begin(notify);
        child.end();
        pool.trim();
        assert!(!inner.is_resident());

        drop(child);
        let value = Arc::new("closed");
        job.hold(&value);
        job.wake();
        assert_eq!(Arc::strong_count(&value), 1);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn one_request_can_change_windows_without_losing_or_duplicating_a_delivery() {
        let (notify, calls) = crate::service::notify::counting::counter();
        let mut first = Window::default();
        let mut second = Window::default();
        first.begin(notify.clone());
        let job = requested();
        second.begin(notify.clone());
        assert!(first.painting() && second.painting());
        job.join();
        job.join();
        second.end();
        assert!(first.painting() && !second.painting());
        first.end();
        drop(first);
        let answer = Arc::new("ABC");
        job.hold(&answer);
        assert!(job.wake());
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(Arc::strong_count(&answer), 2);
        second.begin(notify);
        assert_eq!(Arc::strong_count(&answer), 2);
        second.end();
        assert_eq!(Arc::strong_count(&answer), 1);
    }
}
