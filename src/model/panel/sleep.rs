//! What a view keeps while nobody sees it (`docs/panels.md`).
//!
//! Drawn, a view is live. Hidden, it gives up its requests at once and its data after
//! [`WARM`]: what is left is [`Kept`], small enough to have hundreds of and enough to draw the
//! first frame when it is seen again. A chart gives up more slowly, see [`CHART_WARM`].

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How long a hidden panel keeps its data.
pub const WARM: Duration = Duration::from_secs(30);
/// How long a hidden chart keeps its candles, pictures and study results.
pub const CHART_WARM: Duration = Duration::from_secs(10 * 60);
/// The most one view keeps, and all of them together.
pub const KEPT_LIMIT: usize = 256 * 1024;
pub const KEPT_TOTAL: usize = 8 * 1024 * 1024;

/// Where a view is between being drawn and being closed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Wakefulness {
    /// Drawn now, or not hidden yet.
    #[default]
    Live,
    /// Hidden since this moment: everything but its requests is still there.
    Warm {
        since: Instant,
    },
    Asleep,
}

/// What a view has to do now that time has passed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Turn {
    /// Nothing changes.
    Stay,
    /// It is seen again: ask for data. `asleep` says it kept only [`Kept`].
    Wake { asleep: bool },
    /// It was hidden just now: give up every request.
    Release,
    /// It has been hidden long enough: give up its data.
    Sleep,
}

impl Wakefulness {
    /// Moves on. `warm` is how long this kind of view keeps its data once hidden.
    pub fn step(&mut self, visible: bool, now: Instant, warm: Duration) -> Turn {
        let turn = match (*self, visible) {
            (Self::Live, true) | (Self::Asleep, false) => Turn::Stay,
            (Self::Warm { .. }, true) => Turn::Wake { asleep: false },
            (Self::Asleep, true) => Turn::Wake { asleep: true },
            (Self::Live, false) => Turn::Release,
            (Self::Warm { since }, false) if now.saturating_duration_since(since) >= warm => {
                Turn::Sleep
            }
            (Self::Warm { .. }, false) => Turn::Stay,
        };
        *self = match turn {
            Turn::Stay => *self,
            Turn::Wake { .. } => Self::Live,
            Turn::Release => Self::Warm { since: now },
            Turn::Sleep => Self::Asleep,
        };
        turn
    }

    /// When the next step is due, for whoever has to come back for it.
    pub fn due(self, now: Instant, warm: Duration) -> Option<Duration> {
        match self {
            Self::Warm { since } => Some((since + warm).saturating_duration_since(now)),
            Self::Live | Self::Asleep => None,
        }
    }
}

/// The last thing a view showed: enough to draw it again before its data is back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    /// When it was true.
    pub at_ms: i64,
    pub columns: Vec<String>,
    /// The rows that were in view, from the top.
    pub rows: Vec<Vec<String>>,
    /// How far down the list was scrolled.
    pub scroll: f32,
    /// The column it was sorted by, and whether upwards.
    pub sort: Option<(String, bool)>,
    /// What the selected row is about.
    pub selection: Option<String>,
}

impl Kept {
    fn text_size(text: &String) -> usize {
        text.capacity() + size_of::<String>()
    }

    fn row_size(row: &Vec<String>) -> usize {
        size_of::<Vec<String>>() + row.iter().map(Self::text_size).sum::<usize>()
    }

    pub fn size(&self) -> usize {
        let text = Self::text_size;
        size_of::<Self>()
            + self.columns.iter().map(text).sum::<usize>()
            + self.rows.iter().map(Self::row_size).sum::<usize>()
            + self.sort.as_ref().map_or(0, |(column, _)| text(column))
            + self.selection.as_ref().map_or(0, text)
    }

    /// Drops rows from the bottom until it is small enough. `None` when even without rows it is not.
    fn trimmed(mut self) -> Option<Self> {
        let rows = std::mem::take(&mut self.rows);
        let mut room = KEPT_LIMIT.checked_sub(self.size())?;
        self.rows = rows
            .into_iter()
            .map_while(|row| {
                room = room.checked_sub(Self::row_size(&row))?;
                Some(row)
            })
            .collect();
        Some(self)
    }
}

/// Names a view across the app: its tab and its content there.
pub type ViewId = (u64, u64);

/// What every sleeping view of the app keeps. Full, it lets go of what fell asleep first.
#[derive(Debug, Default)]
pub struct Larder {
    held: BTreeMap<u64, (ViewId, Kept)>,
    size: usize,
    count: u64,
}

impl Larder {
    pub fn put(&mut self, view: ViewId, kept: Kept) {
        self.take(view);
        let Some(kept) = kept.trimmed() else {
            return;
        };
        self.size += kept.size();
        self.count += 1;
        self.held.insert(self.count, (view, kept));
        while self.size > KEPT_TOTAL {
            let Some((_, (_, oldest))) = self.held.pop_first() else {
                break;
            };
            self.size -= oldest.size();
        }
    }

    /// Hands back what `view` kept, if it is still here.
    pub fn take(&mut self, view: ViewId) -> Option<Kept> {
        let (&at, _) = self.held.iter().find(|(_, (held, _))| *held == view)?;
        let (_, kept) = self.held.remove(&at)?;
        self.size -= kept.size();
        Some(kept)
    }

    /// Everything held, in bytes.
    #[cfg(test)]
    pub fn size(&self) -> usize {
        self.size
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.held.len()
    }
}
