//! What a venue says of the bars it hands out besides the bars: that it held them, since when, and
//! that it would not give newer ones. It is told while the bars are read, so that nothing another
//! reader does before or after can be taken for this one's.

use local_charts_market_core::lock::lock;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How the bars of an answer stand.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Served {
    /// How long ago the provider gave them.
    pub(crate) age: Duration,
    /// Newer ones were asked for in vain.
    pub(crate) stale: bool,
}

/// The series an answer was made of, each as its last read left it.
type Told = Arc<Mutex<HashMap<String, Served>>>;

thread_local! {
    static TOLD: RefCell<Option<Told>> = const { RefCell::new(None) };
}

/// Runs `read` and returns how the bars it was given stand: as the oldest of its series.
pub(crate) fn collect<T>(read: impl FnOnce() -> T) -> (T, Served) {
    struct Before(Option<Told>);
    impl Drop for Before {
        fn drop(&mut self) {
            TOLD.set(self.0.take());
        }
    }
    let told = Told::default();
    let before = Before(TOLD.replace(Some(Arc::clone(&told))));
    let answer = read();
    drop(before);
    let served = lock(&told)
        .values()
        .fold(Served::default(), |one, other| Served {
            age: one.age.max(other.age),
            stale: one.stale | other.stale,
        });
    (answer, served)
}

/// Tells who collects on this thread how the bars of `series` stand. A second read of the same
/// series replaces the first.
pub(crate) fn tell(series: impl std::fmt::Debug, served: Served) {
    TOLD.with_borrow(|told| {
        if let Some(told) = told {
            lock(told).insert(format!("{series:?}"), served);
        }
    });
}

/// For a thread that reads part of this one's answer: call it there first.
pub(crate) fn pass_on() -> impl Fn() + Send + Sync + 'static {
    let told = TOLD.with_borrow(Clone::clone);
    move || TOLD.set(told.clone())
}
