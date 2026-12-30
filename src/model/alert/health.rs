//! The status describes evidence this owner actually received. A connected
//! data source by itself says nothing about a particular symbol or interval.

use super::{AlertRuntimeHealth, AlertRuntimeOwner, AlertState, PriceAlert};
use crate::model::watchlist::quote::maximum_price_age_secs;
use local_charts_market_core::{DataSource, market::ibkr_listing};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Coverage {
    Live,
    Rotating,
    CompletedBars,
    Waiting,
    Outside,
    Snoozed,
    Stopped,
    Behind,
    MissingHistory,
    NoMarkets,
    Expired,
    Unsupported,
}

impl AlertRuntimeHealth {
    pub fn running(&self, now: i64) -> bool {
        self.owner != AlertRuntimeOwner::None
            && self
                .heartbeat_ms
                .is_some_and(|at| (0..=5_000).contains(&now.saturating_sub(at)))
    }

    /// A group can only claim the quality of its least watched member.
    pub fn coverage(&self, alert: &PriceAlert, now: i64) -> Coverage {
        if alert.state == AlertState::Unsupported {
            return Coverage::Unsupported;
        }
        if alert.expired(now) {
            return Coverage::Expired;
        }
        if alert.snoozed_until_ms.is_some_and(|at| at > now) {
            return Coverage::Snoozed;
        }
        if alert.state != AlertState::Active || !self.running(now) {
            return Coverage::Stopped;
        }
        alert
            .markets()
            .map(|a| self.single(a, now))
            .max()
            .unwrap_or(Coverage::NoMarkets)
    }

    fn single(&self, alert: &PriceAlert, now: i64) -> Coverage {
        if alert.watch.requires_close() && !alert.history_supported() {
            return Coverage::MissingHistory;
        }
        if !alert.watches(now) {
            return Coverage::Outside;
        }
        let key = alert.asset.key();
        let recent = |at: i64, age: i64| {
            at >= alert.watch_from() && (0..=age).contains(&now.saturating_sub(at))
        };
        let age = maximum_price_age_secs((&alert.asset.instrument.symbol, alert.asset.source()))
            .saturating_mul(1_000);
        let trade = alert.previous_value.and(alert.previous_at_ms);
        if !alert.watch.requires_close()
            && self.live_trades.get(&key).is_some_and(|&time| {
                recent(time, age.min(15_000)) && trade.is_some_and(|at| at >= time)
            })
        {
            return Coverage::Live;
        }
        let delay = alert.asset.data_delay().map_or(0, |d| d.as_millis() as i64);
        let bar_age = alert
            .watch
            .timeframe
            .nominal_ms()
            .saturating_mul(2)
            .saturating_add(delay)
            .saturating_add(60_000);
        let recent_bar = alert
            .progress
            .through_ms
            .is_some_and(|at| recent(at, bar_age));
        // A fresh midpoint or last quote with no trade clock is display data.
        // Only the completed-bar history can establish coverage for these feeds.
        if alert.asset.source() == DataSource::Ibkr
            && ibkr_listing::parse(&alert.asset.instrument.symbol).is_some_and(|listing| {
                listing.uses_midpoint()
                    || matches!(
                        listing.kind,
                        ibkr_listing::Kind::Crypto | ibkr_listing::Kind::Index
                    )
            })
        {
            if recent_bar {
                return Coverage::CompletedBars;
            }
        } else if recent_bar
            || (!alert.watch.requires_close() && trade.is_some_and(|at| recent(at, age)))
        {
            return Coverage::Rotating;
        }
        if self.unreconciled_gaps.contains(&key) || alert.progress.through_ms.is_some() {
            return Coverage::Behind;
        }
        Coverage::Waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertAsset, AlertCondition, PriceUnit, watch::Cadence};
    use local_charts_market_core::{DataSource, InstrumentId};

    #[test]
    fn coverage_needs_evidence_for_this_rule_and_a_current_owner() {
        let now = 1_700_000_000_000;
        let mut alert = PriceAlert::new(
            AlertAsset::new(
                InstrumentId::new(DataSource::Binance, "BTCUSDT"),
                "BTC",
                "Bitcoin",
            ),
            AlertCondition::Crosses { target: 2. },
            now - 1_000,
        );
        let mut health = AlertRuntimeHealth::default();
        assert_eq!(health.coverage(&alert, now), Coverage::Stopped);
        health.owner = AlertRuntimeOwner::App;
        health.heartbeat_ms = Some(now);
        assert_eq!(health.coverage(&alert, now), Coverage::Waiting);
        health.live_trades.insert(alert.asset.key(), now);
        assert_eq!(health.coverage(&alert, now), Coverage::Waiting);
        alert.previous_value = Some(1.);
        alert.previous_at_ms = Some(now);
        assert_eq!(health.coverage(&alert, now), Coverage::Live);
        assert_eq!(health.coverage(&alert, now - 1), Coverage::Stopped);
        assert_eq!(health.coverage(&alert, now + 10_000), Coverage::Stopped);
        health.live_trades.clear();
        assert_eq!(health.coverage(&alert, now), Coverage::Rotating);
        alert.watch.cadence = Cadence::Close;
        assert_eq!(health.coverage(&alert, now), Coverage::Waiting);
        health.unreconciled_gaps.push(alert.asset.key());
        assert_eq!(health.coverage(&alert, now), Coverage::Behind);
        alert.progress.through_ms = Some(now - 1);
        assert_eq!(health.coverage(&alert, now), Coverage::Rotating);
        alert.unit = PriceUnit::Converted(super::super::AlertCurrency::Eur);
        assert_eq!(health.coverage(&alert, now), Coverage::MissingHistory);
        alert.watch.list = Some(2);
        assert_eq!(health.coverage(&alert, now), Coverage::NoMarkets);
        alert.snoozed_until_ms = Some(now + 1);
        assert_eq!(health.coverage(&alert, now), Coverage::Snoozed);
        alert.watch.expires_at_ms = Some(now);
        assert_eq!(health.coverage(&alert, now), Coverage::Expired);
    }
}
