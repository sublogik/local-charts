//! The wall clock, in the one unit the app stores and compares times in.

/// Milliseconds since the Unix epoch; 0 on a clock set before 1970.
pub fn now_ms() -> i64 {
    #[cfg(test)]
    if let Some(at) = stopped::at() {
        return at;
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// A clock a test holds still on its own thread, to compare two runs down to their times.
#[cfg(test)]
pub(crate) mod stopped {
    use std::cell::Cell;

    thread_local!(static AT: Cell<Option<i64>> = const { Cell::new(None) });

    pub(super) fn at() -> Option<i64> {
        AT.get()
    }

    /// Runs again when dropped.
    pub(crate) struct Stopped(());

    impl Stopped {
        pub(crate) fn new(at: i64) -> Self {
            AT.set(Some(at));
            Self(())
        }

        pub(crate) fn set(&self, at: i64) {
            AT.set(Some(at));
        }
    }

    impl Drop for Stopped {
        fn drop(&mut self) {
            AT.set(None);
        }
    }
}
