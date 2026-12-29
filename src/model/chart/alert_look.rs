//! How every chart shows its price alerts: whether a dashed line crosses the plot at each level,
//! and the one colour of the marks and lines. One choice for the whole app (the alerts' own menu,
//! and a chart's Settings ▸ Scales ▸ Lines). Kept in `model` so the settings, the menu and the
//! painter read the same value; the store saves it.

use super::kind::Rgba;
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertLook {
    /// The dashed line over the plot. Off, only the mark at the price axis is left.
    pub lines: bool,
    /// The user's colour, or the chart's text colour while there is none.
    pub color: Option<Rgba>,
}

impl AlertLook {
    pub const DEFAULT: Self = Self {
        lines: true,
        color: None,
    };
}

impl Default for AlertLook {
    fn default() -> Self {
        Self::DEFAULT
    }
}

struct Active {
    look: Mutex<(AlertLook, u64)>,
}

impl Active {
    const fn new() -> Self {
        Self {
            look: Mutex::new((AlertLook::DEFAULT, 0)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, (AlertLook, u64)> {
        self.look.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(not(test))]
static ACTIVE: Active = Active::new();

#[cfg(test)]
thread_local! {
    /// Each test thread has a choice of its own, so tests do not change what others draw.
    static ACTIVE: Active = const { Active::new() };
}

fn active_look<R>(read: impl FnOnce(&Active) -> R) -> R {
    #[cfg(test)]
    return ACTIVE.with(read);
    #[cfg(not(test))]
    read(&ACTIVE)
}

/// How every chart shows its alerts now.
pub fn active() -> AlertLook {
    active_look(|active| active.lock().0)
}

/// Switches every chart to `look`, bumping [`revision`] when it actually changed.
pub fn set_active(look: AlertLook) {
    active_look(|active| {
        let mut current = active.lock();
        if current.0 != look {
            *current = (look, current.1 + 1);
        }
    });
}

/// Changes whenever the choice does, so the other windows know to repaint.
pub fn revision() -> u64 {
    active_look(|active| active.lock().1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_show_until_switched_off_and_only_a_change_repaints() {
        assert_eq!(active(), AlertLook::DEFAULT);
        assert!(active().lines);
        let before = revision();
        set_active(AlertLook::DEFAULT);
        assert_eq!(revision(), before);
        let chosen = AlertLook {
            lines: false,
            color: Some([1, 2, 3, 255]),
        };
        set_active(chosen);
        assert_eq!((active(), revision()), (chosen, before + 1));
        set_active(AlertLook::DEFAULT);
    }
}
