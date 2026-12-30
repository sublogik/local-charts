//! The optional conditions on a price rule and the two kinds of evidence
//! that feed it. Live prices and completed bars share one frequency ledger.

use super::{
    AlertDeliveryRecord, AlertDeliveryState, AlertEventOrigin, AlertFrequency, AlertState,
    AlertTriggerEvent, PriceAlert, PriceUnit,
};
use crate::model::watchlist::new_id;
use local_charts_alert_core::price::{Bar, Claim, Hit, Line, Side};
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub enum Cadence {
    #[default]
    Trade,
    PerBar,
    Close,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub enum Measure {
    #[default]
    Price,
    Volume,
    Trend(Line),
    Channel(Line),
    Fibonacci {
        level: f64,
        ratio: f64,
    },
}

/// Positions relative to the last known bar, measured by the chart's
/// actual time index. The original session and interval stay fixed even
/// when the alert checks shorter bars or the chart is later closed.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Axis {
    pub origin_ms: i64,
    pub from: f64,
    pub to: f64,
    pub interval: Timeframe,
    pub session: SessionMode,
    pub logarithmic: bool,
    pub average_ms: Option<f64>,
}

impl Axis {
    fn at(self, line: Line, asset: &super::AlertAsset, at: i64) -> Option<f64> {
        let elapsed = match self.average_ms {
            Some(step) => at.saturating_sub(self.origin_ms) as f64 / step,
            None => {
                let market = asset
                    .instrument
                    .venue_symbol()
                    .in_session(self.session)
                    .for_timeframe(self.interval);
                let calendar = local_charts_market_core::market::bucket::Calendar {
                    grid: market.grid(),
                    timeframe: self.interval,
                };
                calendar.steps(self.origin_ms, at)
            }
        };
        let position = (elapsed - self.from) / (self.to - self.from);
        let value = line.at_fraction(position)?;
        let price = if self.logarithmic { value.exp() } else { value };
        price.is_finite().then_some(price)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum Filter {
    Above(f64),
    Below(f64),
    VolumeAtLeast(f64),
}

impl Filter {
    fn accepts(self, price: f64, volume: Option<f64>) -> bool {
        match self {
            Self::Above(level) => price > level,
            Self::Below(level) => price < level,
            Self::VolumeAtLeast(minimum) => volume.is_some_and(|v| v.is_finite() && v >= minimum),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Watch {
    pub list: Option<u64>,
    pub cadence: Cadence,
    pub timeframe: Timeframe,
    pub pause_seconds: u32,
    pub expires_at_ms: Option<i64>,
    pub session: Option<SessionMode>,
    /// Earlier schedules only muted notifications. A trading schedule gates
    /// evaluation itself, including webhooks and one-shot claims.
    pub scheduled: bool,
    pub measure: Measure,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub axis: Option<Axis>,
    pub filters: Vec<Filter>,
}

impl Default for Watch {
    fn default() -> Self {
        Self {
            list: None,
            cadence: Cadence::Trade,
            timeframe: Timeframe::MINUTE_1,
            pause_seconds: 0,
            expires_at_ms: None,
            session: None,
            scheduled: false,
            measure: Measure::Price,
            axis: None,
            filters: Vec::new(),
        }
    }
}

impl Watch {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn drawing_level(&self, asset: &super::AlertAsset, at: i64) -> Option<f64> {
        match self.measure {
            Measure::Trend(line) | Measure::Channel(line) => match self.axis {
                Some(axis) => axis.at(line, asset, at),
                None => line.at(at),
            },
            Measure::Fibonacci { level, .. } => level.is_finite().then_some(level),
            Measure::Price | Measure::Volume => None,
        }
    }

    pub fn requires_close(&self) -> bool {
        self.cadence == Cadence::Close
            || self.measure == Measure::Volume
            || self
                .filters
                .iter()
                .any(|f| matches!(f, Filter::VolumeAtLeast(_)))
    }
}

pub(super) struct Observation {
    pub hit: Hit,
    pub start: i64,
    pub end: i64,
    pub noticed: i64,
    pub fingerprint: String,
    pub origin: AlertEventOrigin,
}

impl PriceAlert {
    pub fn market(&self) -> VenueSymbol {
        VenueSymbol::new(self.asset.source(), &self.asset.instrument.symbol)
            .in_session(self.watch.session.unwrap_or_default())
    }

    pub fn level_at(&self, at: i64) -> Option<f64> {
        if self.awaiting_reference {
            return None;
        }
        let level = match self.watch.measure {
            Measure::Price | Measure::Volume => self.condition.target()?,
            _ => self.watch.drawing_level(&self.asset, at)?,
        };
        level.is_finite().then_some(level)
    }

    pub fn history_supported(&self) -> bool {
        self.unit == PriceUnit::Quote
            && !matches!(
                self.asset.source(),
                DataSource::Custom | DataSource::Formula
            )
            && self.market().plan(self.watch.timeframe).is_some()
    }

    pub fn watch_from(&self) -> i64 {
        self.created_at_ms
            .max(self.updated_at_ms)
            .max(self.snoozed_until_ms.unwrap_or(i64::MIN))
    }

    pub fn history_from(&self) -> i64 {
        self.progress.through_ms.map_or(self.watch_from(), |t| {
            self.watch_from().max(t.saturating_add(1))
        })
    }

    pub fn expired(&self, at: i64) -> bool {
        self.watch.expires_at_ms.is_some_and(|end| at >= end)
    }

    pub(super) fn watches(&self, at: i64) -> bool {
        at >= self.watch_from()
            && !self.expired(at)
            && (!self.watch.scheduled || self.schedule.is_none_or(|schedule| schedule.allows(at)))
            && self.watch.session.is_none_or(|session| {
                let market = self.market();
                market.session() == session && market.grid().is_traded(self.watch.timeframe, at)
            })
    }

    /// The two observations may be in different sessions even though both
    /// clocks read "open". Do not use yesterday's close to infer a crossing
    /// during today's window. Every schedule boundary is a whole minute.
    fn continuous(&self, before: i64, after: i64) -> bool {
        if !(self.watch.scheduled && self.schedule.is_some()) && self.watch.session.is_none() {
            return true;
        }
        if !self.watches(before) || after.saturating_sub(before) > 7 * 86_400_000 {
            return false;
        }
        let mut minute = before.div_euclid(60_000).saturating_add(1);
        while minute <= after.div_euclid(60_000) {
            if !self.watches(minute.saturating_mul(60_000)) {
                return false;
            }
            minute += 1;
        }
        true
    }

    pub(super) fn hit(
        &mut self,
        observation: Observation,
        sound: bool,
    ) -> Option<AlertTriggerEvent> {
        let Observation {
            hit,
            start,
            end,
            noticed,
            fingerprint,
            origin,
        } = observation;
        if self.state != AlertState::Active || !self.condition.direction_matches(hit.side) {
            return None;
        }
        let bar = (self.watch.cadence != Cadence::Trade).then(|| {
            self.market()
                .grid()
                .bucket_start_ms(self.watch.timeframe, end)
        });
        if !self
            .progress
            .due(start, bar, i64::from(self.watch.pause_seconds) * 1_000)
        {
            return None;
        }
        self.progress.fired(end, bar);
        if self.frequency == AlertFrequency::Once {
            self.state = AlertState::Triggered;
        }
        let allowed = self
            .schedule
            .is_none_or(|s| s.allows(start) && s.allows(noticed));
        let delivery = AlertDeliveryRecord {
            pending_dispatch: true,
            side: Some(hit.side),
            crossed_at_ms: Some(start),
            crossed_by_ms: (end != start).then_some(end),
            schedule: self.schedule,
            state: if allowed {
                AlertDeliveryState::Pending
            } else {
                AlertDeliveryState::Suppressed
            },
            volume: self.watch.measure == Measure::Volume,
            note: self.note.clone(),
            ..Default::default()
        };
        Some(AlertTriggerEvent {
            id: new_id(),
            alert_id: self.id,
            asset: self.asset.clone(),
            observed_value: hit.price,
            target: hit.level,
            unit: self.unit,
            timestamp_ms: noticed,
            quote_fingerprint: fingerprint,
            origin,
            delivery,
            sound: self.sound_choice.filter(|_| allowed && sound),
        })
    }

    pub(super) fn trade(
        &mut self,
        price: f64,
        at: i64,
        noticed: i64,
        fingerprint: &str,
        sound: bool,
    ) -> Option<AlertTriggerEvent> {
        let previous = self.previous_value?;
        let before = self.previous_at_ms.unwrap_or(self.watch_from());
        if !self.continuous(before, at) {
            return None;
        }
        let old = self.level_at(before)?;
        let level = self.level_at(at)?;
        let side = Side::between(previous, old, price, level)?;
        if !self.condition.direction_matches(side)
            || !self.watch.filters.iter().all(|f| f.accepts(price, None))
        {
            return None;
        }
        if self.frequency == AlertFrequency::EveryTime && self.history_supported() {
            self.progress.claims.push(Claim {
                after_ms: before,
                at_ms: at,
                side,
            });
        }
        self.hit(
            Observation {
                hit: Hit { price, level, side },
                start: at,
                end: at,
                noticed,
                fingerprint: fingerprint.to_owned(),
                origin: AlertEventOrigin::Live,
            },
            sound,
        )
    }

    /// Read in chronological order, excluding partial first/last bars. Never
    /// use today's FX rate for yesterday's wick, or a corrected custom series
    /// as evidence of a trade.
    pub(super) fn replay(
        &mut self,
        candle: &Kline,
        now: i64,
        sound: bool,
        events: &mut Vec<AlertTriggerEvent>,
    ) -> bool {
        let bar = Bar {
            start_ms: candle.open_time,
            end_ms: candle.close_time,
            open: candle.open,
            high: candle.high,
            low: candle.low,
            close: candle.close,
        };
        if self.state != AlertState::Active
            || !bar.complete(self.history_from(), now)
            || bar.end_ms.saturating_sub(bar.start_ms) >= self.watch.timeframe.nominal_ms()
        {
            return false;
        }
        if self.awaiting_reference && self.watches(bar.start_ms) {
            self.anchor_member(bar.open);
        }
        let (Some(first), Some(last)) = (self.level_at(bar.start_ms), self.level_at(bar.end_ms))
        else {
            return false;
        };
        let close_only = self.watch.requires_close();
        let valid = self.watches(bar.end_ms)
            && self.continuous(bar.start_ms, bar.end_ms)
            && self
                .schedule
                .is_none_or(|s| s.allows(bar.start_ms) && s.allows(bar.end_ms));
        let previous_at = self.progress.through_ms.unwrap_or(self.watch_from());
        let previous = self
            .progress
            .close
            .filter(|_| self.continuous(previous_at, bar.start_ms))
            .zip(self.level_at(previous_at));
        if valid {
            if close_only {
                let hit = if self.watch.measure == Measure::Volume {
                    let volume = candle.volume;
                    (volume.is_finite() && volume >= last && last > 0.).then_some(Hit {
                        price: volume,
                        level: last,
                        side: Side::Up,
                    })
                } else {
                    previous
                        .and_then(|(price, level)| Side::between(price, level, bar.close, last))
                        .map(|side| Hit {
                            price: bar.close,
                            level: last,
                            side,
                        })
                };
                if let Some(hit) = hit
                    && self
                        .watch
                        .filters
                        .iter()
                        .all(|f| f.accepts(bar.close, Some(candle.volume)))
                {
                    self.report_bar(bar, hit, bar.end_ms, now, sound, events);
                }
            } else {
                for hit in bar.crossings(previous, first, last) {
                    if !self.progress.consume(bar, hit.side)
                        && self
                            .watch
                            .filters
                            .iter()
                            .all(|f| f.accepts(hit.price, None))
                    {
                        self.report_bar(bar, hit, bar.start_ms, now, sound, events);
                    }
                }
            }
        }
        self.progress.settle(bar);
        if !valid {
            self.progress.close = None;
        }
        // A slow history response must not move a live baseline backwards.
        if self.previous_at_ms.is_none_or(|at| at <= bar.end_ms) {
            self.previous_value = self.progress.close;
            self.previous_at_ms = Some(bar.end_ms);
            self.armed = self.condition.is_armed_at(bar.close).unwrap_or(false);
        }
        true
    }

    fn report_bar(
        &mut self,
        bar: Bar,
        hit: Hit,
        start: i64,
        now: i64,
        sound: bool,
        events: &mut Vec<AlertTriggerEvent>,
    ) {
        let origin = if self.watch.requires_close() && now.saturating_sub(bar.end_ms) <= 60_000 {
            AlertEventOrigin::Live
        } else {
            AlertEventOrigin::CatchUp
        };
        if let Some(event) = self.hit(
            Observation {
                hit,
                start,
                end: bar.end_ms,
                noticed: now,
                fingerprint: format!("{}:{:?}", bar.start_ms, hit.side),
                origin,
            },
            sound,
        ) {
            events.push(event);
        }
    }
}
