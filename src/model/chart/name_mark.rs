//! Whether charts carry the app's icon and name in their bottom-left corner: one choice for the
//! whole app (Settings ▸ Appearance ▸ Charts), off until someone turns it on. Kept in `model` so
//! the settings, the chart's menu and the canvas read the same value; the store saves it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

struct Active {
    shown: AtomicBool,
    revision: AtomicU64,
}

impl Active {
    const fn new() -> Self {
        Self {
            shown: AtomicBool::new(false),
            revision: AtomicU64::new(0),
        }
    }

    fn set(&self, shown: bool) {
        if self.shown.swap(shown, Ordering::AcqRel) != shown {
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
    }
}

#[cfg(not(test))]
static ACTIVE: Active = Active::new();

#[cfg(test)]
thread_local! {
    /// Each test thread has a choice of its own, so tests do not change what others draw.
    static ACTIVE: Active = const { Active::new() };
}

fn active<R>(read: impl FnOnce(&Active) -> R) -> R {
    #[cfg(test)]
    return ACTIVE.with(read);
    #[cfg(not(test))]
    read(&ACTIVE)
}

/// Whether every chart shows the name now.
pub fn shown() -> bool {
    active(|active| active.shown.load(Ordering::Acquire))
}

/// Shows or hides the name on every chart, bumping [`revision`] when it actually changed.
pub fn set_shown(shown: bool) {
    active(|active| active.set(shown));
}

/// Changes whenever the choice does, so the other windows know to repaint.
pub fn revision() -> u64 {
    active(|active| active.revision.load(Ordering::Acquire))
}

/// Puts the choice back when a test ends.
#[cfg(test)]
pub struct Restore(bool);

#[cfg(test)]
impl Drop for Restore {
    fn drop(&mut self) {
        set_shown(self.0);
    }
}

/// Sets the choice for the rest of a test, on its thread only.
#[cfg(test)]
#[must_use]
pub fn set_for_test(show: bool) -> Restore {
    let restore = Restore(shown());
    set_shown(show);
    restore
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_until_chosen_and_only_a_change_repaints() {
        let active = Active::new();
        let read = |active: &Active| {
            (
                active.shown.load(Ordering::Acquire),
                active.revision.load(Ordering::Acquire),
            )
        };
        assert_eq!(read(&active), (false, 0));
        active.set(false);
        assert_eq!(read(&active), (false, 0));
        active.set(true);
        active.set(true);
        assert_eq!(read(&active), (true, 1));
        active.set(false);
        assert_eq!(read(&active), (false, 2));
    }
}
