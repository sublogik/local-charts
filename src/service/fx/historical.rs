//! Ask for an unchecked day before using a previous rate. A checked weekend or holiday
//! can use the newest observation within a week, as can a request that failed offline.

use super::bitcoin::close_on;
use super::cache::HistoricalCache;
use super::day::{DAY_MS, day_key, historical_day, parse_day, start_of_day};
use super::error::FxError;
use super::frankfurter::{QUOTES, RATES, parse_frankfurter};
use super::rate::{Conversion, cross_rate, is_btc_or_usd};
use super::{FxRateService, State};
use crate::model::portfolio::PortfolioCurrency;
use std::collections::HashMap;
use std::sync::Arc;

impl FxRateService {
    pub(super) fn historical_conversion(
        &self,
        state: &mut State,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        date: i64,
    ) -> Result<Conversion, FxError> {
        let requested = historical_day(date).ok_or(FxError::RateUnavailable {
            from,
            to,
            date_ms: Some(date),
        })?;
        let involves_btc = from == PortfolioCurrency::Btc || to == PortfolioCurrency::Btc;
        let btc = if involves_btc {
            let history = self.refresh_bitcoin(state, false)?;
            close_on(&history.closes, requested)
        } else {
            None
        };
        if involves_btc
            && is_btc_or_usd(from)
            && is_btc_or_usd(to)
            && let Some(rate) = cross_rate(from, to, &HashMap::new(), btc)
        {
            return Ok(Conversion {
                rate,
                observation_ms: requested,
                is_cached: false,
            });
        }
        let mut history = state.historical.read(self).unwrap_or_default();
        if let Some(found) = self.stored_historical(&history, from, to, requested, btc) {
            return Ok(found);
        }
        if let Err(error) =
            self.fetch_historical_fiat(state, &mut history, requested - 7 * DAY_MS, requested)
        {
            // Offline, an older day of the week may still answer.
            return self
                .cached_historical(&history, from, to, requested, btc)
                .ok_or(error);
        }
        match self.stored_historical(&history, from, to, requested, btc) {
            Some(found) => Ok(Conversion {
                is_cached: false,
                ..found
            }),
            None => self
                .cached_historical(&history, from, to, requested, btc)
                .ok_or(FxError::RateUnavailable {
                    from,
                    to,
                    date_ms: Some(date),
                }),
        }
    }

    /// A stored observation answers only across days known to have no rate. Stop at
    /// the first unchecked day or a rate saved without a currency now needed.
    pub(super) fn stored_historical(
        &self,
        history: &HistoricalCache,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        requested: i64,
        btc_usd: Option<f64>,
    ) -> Option<Conversion> {
        let now = self.now();
        for offset in 0..=7 {
            let observation_ms = requested - offset * DAY_MS;
            let key = day_key(observation_ms);
            if let Some(rates) = history.rates_by_day.get(&key) {
                return cross_rate(from, to, rates, btc_usd).map(|rate| Conversion {
                    rate,
                    observation_ms,
                    is_cached: true,
                });
            }
            let checked = *history.checked_empty.get(&key)?;
            // A check before publication must not hide the rate for the rest of the day.
            if checked > now
                || (checked < observation_ms + DAY_MS && now.saturating_sub(checked) >= 15 * 60_000)
            {
                return None;
            }
        }
        None
    }

    /// The newest stored rate within a week before `requested` that covers both currencies.
    pub(super) fn cached_historical(
        &self,
        history: &HistoricalCache,
        from: PortfolioCurrency,
        to: PortfolioCurrency,
        requested: i64,
        btc_usd: Option<f64>,
    ) -> Option<Conversion> {
        (0..=7).find_map(|offset| {
            let candidate = requested - offset * DAY_MS;
            let rates = history.rates_by_day.get(&day_key(candidate))?;
            cross_rate(from, to, rates, btc_usd).map(|rate| Conversion {
                rate,
                observation_ms: candidate,
                is_cached: true,
            })
        })
    }

    pub(super) fn fetch_historical_fiat(
        &self,
        state: &mut State,
        history: &mut Arc<HistoricalCache>,
        start: i64,
        end: i64,
    ) -> Result<(), FxError> {
        let url = format!(
            "{RATES}?base=USD&quotes={QUOTES}&from={}&to={}",
            day_key(start),
            day_key(end)
        );
        let items = parse_frankfurter(&self.request(&url)?)?;
        let now = self.now();
        let through = end.min(start_of_day(now));
        let mut items = items
            .into_iter()
            .filter_map(|(date, quote, rate)| {
                let day = date?;
                let at = parse_day(&day).filter(|at| (start..=through).contains(at))?;
                Some((at, day, quote, rate))
            })
            .peekable();
        // An empty or unrelated answer cannot make an old cached rate current.
        // Leave even an unsaved history pinned until there is a real update.
        let Some(&(mut first, ..)) = items.peek() else {
            return Ok(());
        };
        // Only this caller holds the service lock. Release our cache
        // reference so a large history can usually be updated in place.
        state.historical = Default::default();
        let next = Arc::make_mut(history);
        for (at, day, quote, rate) in items {
            first = first.min(at);
            next.checked_empty.remove(&day);
            next.rates_by_day
                .entry(day)
                .or_default()
                .insert(quote, rate);
        }
        // Only a gap after a returned observation is evidence for carrying it forward.
        for day in (first..=through).step_by(DAY_MS as usize) {
            let key = day_key(day);
            if !next.rates_by_day.contains_key(&key) {
                next.checked_empty.insert(key, now);
            }
        }
        state.historical.save(self, history);
        Ok(())
    }
}
