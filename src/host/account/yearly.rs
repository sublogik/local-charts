//! The year's high and low and the usual volume of what is held, from its daily candles. Read once a
//! day for a position, and only while its columns are on screen.

use crate::clock::now_ms;
use crate::service::notify::Notify;
use crate::service::work_queue::{self, PendingMap};
use local_charts_market_core::{InstrumentId, Timeframe};
use std::collections::HashMap;

const DAY_MS: i64 = 86_400_000;
/// Trading days in a year, and in the quarter a usual volume is the mean of.
const YEAR: u32 = 252;
const QUARTER: usize = 63;
const AGAIN_AFTER_MS: i64 = 10 * 60_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct YearlyFigures {
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub volume: Option<f64>,
}

pub struct Yearly {
    held: HashMap<String, (i64, Option<YearlyFigures>)>,
    pending: PendingMap<String, Option<YearlyFigures>>,
}

impl Default for Yearly {
    fn default() -> Self {
        Self {
            held: HashMap::new(),
            pending: PendingMap::new(4),
        }
    }
}

impl Yearly {
    pub fn get(&mut self, instrument: &InstrumentId, notify: &Notify) -> Option<YearlyFigures> {
        let now = now_ms();
        for (key, answer) in self.pending.take_ended() {
            self.held.insert(key, (now, answer.flatten()));
        }
        let key = instrument.key();
        let known = self.held.get(&key).copied();
        let is_due = known.is_none_or(|(at, figures)| {
            now - at
                > if figures.is_some() {
                    DAY_MS
                } else {
                    AGAIN_AFTER_MS
                }
        });
        if is_due && !self.pending.contains(&key) {
            let InstrumentId { source, symbol } = instrument.clone();
            self.pending.start_with(&key, || {
                let (its_source, its_symbol) = (source, symbol.clone());
                work_queue::start_for_market(source, &symbol, Some(notify.clone()), move || {
                    crate::service::fetch_klines(its_source, &its_symbol, Timeframe::DAY_1, YEAR)
                        .ok()
                        .map(|days| figures(&days))
                })
            });
        }
        known.and_then(|(_, figures)| figures)
    }
}

pub(super) fn figures(days: &[local_charts_market_core::Kline]) -> YearlyFigures {
    let of = |values: Vec<f64>, pick: fn(f64, f64) -> f64| {
        values
            .into_iter()
            .filter(|value| value.is_finite() && *value > 0.0)
            .reduce(pick)
    };
    let volumes: Vec<f64> = days
        .iter()
        .rev()
        // Today's is not whole yet.
        .skip(1)
        .take(QUARTER)
        .map(|day| day.volume)
        .filter(|volume| volume.is_finite() && *volume > 0.0)
        .collect();
    YearlyFigures {
        high: of(days.iter().map(|day| day.high).collect(), f64::max),
        low: of(days.iter().map(|day| day.low).collect(), f64::min),
        volume: (!volumes.is_empty()).then(|| volumes.iter().sum::<f64>() / volumes.len() as f64),
    }
}
