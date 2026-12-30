//! Each spacing of a perpetual has one writer. Its samples never change, so
//! extend a resident span only at the ends. The watchlist uses the same span
//! as a chart. Only charts ask for a permanent copy of the finest readings.

use super::Sample;
use crate::error::ProviderError;
use crate::ports::archive::{CandleArchive, Series};
use local_charts_market_core::{
    Timeframe,
    cache::{Budget, Class, Resident},
    lock::lock,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// A venue sometimes publishes a sample minutes after its time.
const ASK_AGAIN_MS: i64 = 30_000;

struct Held {
    from_ms: i64,
    upto_ms: i64,
    asked_ms: i64,
    rows: Resident<Vec<Sample>>,
    // Only this span of the resident rows has been written successfully.
    // A failed write pins the values, including the peak of a forming candle.
    saved: Option<(i64, i64)>,
    pending: Option<Arc<Vec<Sample>>>,
}

type Slot = Arc<Mutex<Option<Held>>>;
pub(super) type Archive<'a> = (&'a dyn CandleArchive, &'a Series);

pub(crate) struct SampleCache {
    pool: Budget,
    series: Mutex<HashMap<(String, i64), Slot>>,
}

impl SampleCache {
    pub(crate) fn new(pool: Budget) -> Self {
        Self {
            pool,
            series: Mutex::default(),
        }
    }

    fn series(&self, perpetual: &str, step: i64) -> Slot {
        let mut entries = lock(&self.series);
        let key = (perpetual.to_owned(), step);
        if !entries.contains_key(&key) && entries.len() >= 128 {
            entries.retain(|_, slot| {
                Arc::strong_count(slot) > 1
                    || lock(slot)
                        .as_ref()
                        .is_some_and(|held| held.rows.is_resident())
            });
        }
        entries.entry(key).or_default().clone()
    }

    /// A longer candle must still see a peak that the archive could not save.
    pub(super) fn pending(&self, perpetual: &str, span: (i64, i64)) -> Vec<Sample> {
        let key = (perpetual.to_owned(), Timeframe::MINUTE_5.nominal_ms());
        let Some(series) = lock(&self.series).get(&key).cloned() else {
            return Vec::new();
        };
        lock(&series)
            .as_ref()
            .and_then(|held| held.pending.as_ref())
            .map_or_else(Vec::new, |rows| slice(rows, span).to_vec())
    }

    pub(super) fn read(
        &self,
        perpetual: &str,
        period: Timeframe,
        span: (i64, i64),
        now_ms: i64,
        archive: Option<Archive<'_>>,
        fetch: impl Fn(i64, i64) -> Result<Vec<Sample>, ProviderError>,
    ) -> Result<Vec<Sample>, ProviderError> {
        let step = period.nominal_ms();
        let series = self.series(perpetual, step);
        let mut slot = lock(&series);
        let (from_ms, to_ms) = span;
        let held = slot.as_ref().and_then(|h| Some((h, h.rows.get()?)));
        let was_pending = slot.as_ref().is_some_and(|h| h.pending.is_some());
        let mut saved = None;
        let (mut from, mut upto, mut asked) = (from_ms, to_ms, now_ms);
        let (mut earlier, mut later) = (None, Some(span));
        if let Some((held, rows)) = &held {
            saved = held.saved;
            let next = rows
                .last()
                .map_or(held.from_ms, |last| last.time_ms.saturating_add(1));
            let due = rows
                .last()
                .is_none_or(|last| to_ms >= last.time_ms.saturating_add(step));
            // Only a request reaching the present waits for a new sample.
            let waiting = held.upto_ms > held.asked_ms.saturating_sub(step)
                && now_ms.saturating_sub(held.asked_ms) < ASK_AGAIN_MS;
            if from_ms < held.from_ms {
                earlier = Some((from_ms, held.from_ms - 1));
            }
            from = from_ms.min(held.from_ms);
            later = (to_ms > held.upto_ms && due && !waiting).then_some((next, to_ms));
            if later.is_none() {
                (upto, asked) = (held.upto_ms, held.asked_ms);
                if earlier.is_none() && (archive.is_none() || is_saved(rows, saved)) {
                    return Ok(slice(rows, span).to_vec());
                }
            }
        }

        // A quote may have refilled only a few rows after eviction. A chart
        // must also see peaks that are now available only in the archive.
        // The saved middle is already present, so read only the two ends.
        let mut disk = Vec::new();
        if let Some((store, key)) = archive {
            match saved {
                None => disk = super::kept(store, key, (from, upto)),
                Some((start, end)) => {
                    if from < start {
                        disk = super::kept(store, key, (from, start - 1));
                    }
                    if end < upto {
                        disk.extend(super::kept(store, key, (end + 1, upto)));
                    }
                }
            }
        }
        let mut older = load(earlier, &disk, step, &fetch)?;
        let newer = load(later, &disk, step, &fetch)?;
        // Do not change the previous answer until both reads succeeded.
        let previous = held.map(|(_, rows)| rows);
        *slot = None;
        let mut joined = previous.map(Arc::unwrap_or_clone).unwrap_or_default();
        if !older.is_empty() {
            older.append(&mut joined);
            joined = older;
        }
        joined.extend(newer);
        if !disk.is_empty() {
            joined.extend_from_slice(&disk);
            joined.sort_by_key(|row| row.time_ms);
            joined.dedup_by_key(|row| row.time_ms);
        }
        let rows = Arc::new(joined);
        let mut pending = None;
        if let Some((store, key)) = archive {
            // Do not turn a read-only disk hit into a failed write. If a
            // value really changed, the more recent venue reading wins.
            let mut stored = disk.iter().peekable();
            let unwritten = rows.iter().filter(|row| {
                if saved.is_some_and(|(start, end)| (start..=end).contains(&row.time_ms)) {
                    return false;
                }
                while stored
                    .next_if(|known| known.time_ms < row.time_ms)
                    .is_some()
                {}
                stored.next_if(|known| **known == **row).is_none()
            });
            if super::keep(store, key, unwritten) {
                saved = rows.last().map(|last| (from, last.time_ms));
            } else {
                pending = Some(rows.clone());
            }
        } else if was_pending {
            pending = Some(rows.clone());
        }
        let on_disk = is_saved(&rows, saved);
        let class = if on_disk {
            Class::SavedHistory
        } else {
            Class::Candles
        };
        let bytes = perpetual.len()
            + size_of::<Held>()
            + size_of::<Vec<Sample>>()
            + rows.capacity() * size_of::<Sample>();
        *slot = Some(Held {
            from_ms: from,
            upto_ms: upto,
            asked_ms: asked,
            saved,
            pending,
            rows: self.pool.keep(class, bytes, rows.clone()),
        });
        Ok(slice(&rows, span).to_vec())
    }
}

fn is_saved(rows: &[Sample], saved: Option<(i64, i64)>) -> bool {
    saved.is_some_and(|(start, end)| {
        rows.first().is_some_and(|r| r.time_ms >= start)
            && rows.last().is_some_and(|r| r.time_ms <= end)
    })
}

fn slice(rows: &[Sample], (from, to): (i64, i64)) -> &[Sample] {
    let first = rows.partition_point(|r| r.time_ms < from);
    let end = rows.partition_point(|r| r.time_ms <= to);
    &rows[first..end.max(first)]
}

/// A saved peak may have aged out at the venue. Only skip a download
/// for a full sequence of five-minute readings, never across a hole.
fn load(
    span: Option<(i64, i64)>,
    disk: &[Sample],
    step: i64,
    fetch: impl Fn(i64, i64) -> Result<Vec<Sample>, ProviderError>,
) -> Result<Vec<Sample>, ProviderError> {
    let Some((from, to)) = span else {
        return Ok(Vec::new());
    };
    let mut next = from;
    for row in slice(disk, (from, to)) {
        let expected = next.saturating_add((-next.rem_euclid(step)).rem_euclid(step));
        if row.time_ms != expected {
            break;
        }
        next = row.time_ms.saturating_add(1);
    }
    if next > from && next.saturating_add((-next.rem_euclid(step)).rem_euclid(step)) > to {
        return Ok(Vec::new());
    }
    fetch(next, to)
}
