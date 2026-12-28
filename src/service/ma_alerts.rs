//! Local moving-average alerts. The app supplies only the quote book and cached daily
//! averages. No request or market-data subscription is made for an alert.

use crate::model::watchlist::quote::{WatchlistQuote, maximum_age_secs};
use local_charts_market_core::market::session;
use local_charts_market_core::screener::MovingAverages;
use local_charts_market_core::{DataSource, InstrumentId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

pub const SETTING_KEY: &str = "ma_alerts.v1";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MaAlertRule {
    pub id: u64,
    pub source: DataSource,
    pub symbol: String,
    /// Index into `MovingAverages::levels` (1D/1W/1M × 20/50/100/200).
    pub ma_index: u8,
    /// Zero is crossing only. A positive value also alerts on entering the band.
    pub within_pct: f64,
}

impl MaAlertRule {
    fn matches(&self, id: &InstrumentId) -> bool {
        self.source == id.source && self.symbol.eq_ignore_ascii_case(&id.symbol)
    }
}

pub type Thresholds = [Option<f64>; 12];

pub fn thresholds(rules: &[MaAlertRule], id: &InstrumentId) -> Thresholds {
    let mut result = [None; 12];
    for rule in rules {
        if rule.matches(id)
            && let Some(slot) = result.get_mut(usize::from(rule.ma_index))
        {
            *slot = Some(rule.within_pct);
        }
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edit {
    pub ma_index: u8,
    /// None removes this rule explicitly, even if another tab just changed it.
    pub within_pct: Option<f64>,
}

pub fn apply(rules: &mut Vec<MaAlertRule>, id: &InstrumentId, edit: Edit) {
    if edit.ma_index >= 12 || edit.within_pct.is_some_and(|p| !p.is_finite() || p < 0.0) {
        return;
    }
    // New ids never reuse a deleted rule's observation, even across edits between two ticks.
    static LAST_ASSIGNED: AtomicU64 = AtomicU64::new(0);
    let highest = rules.iter().map(|r| r.id).max().unwrap_or_default();
    LAST_ASSIGNED.fetch_max(highest, Ordering::Relaxed);
    rules.retain(|rule| !rule.matches(id) || rule.ma_index != edit.ma_index);
    if let Some(within_pct) = edit.within_pct {
        rules.push(MaAlertRule {
            id: LAST_ASSIGNED
                .fetch_add(1, Ordering::Relaxed)
                .wrapping_add(1),
            source: id.source,
            symbol: id.symbol.to_ascii_uppercase(),
            ma_index: edit.ma_index,
            within_pct,
        });
    }
}

pub struct Triggered {
    pub rule_id: u64,
    pub symbol: String,
    pub ma_index: u8,
    pub price: f64,
    pub ma_level: f64,
    pub distance_pct: f64,
    pub crossed: bool,
}

/// Use the trade itself, never a chart refresh time or an extended-hours regular close.
pub fn regular_trade(source: DataSource, quote: &WatchlistQuote, now: i64) -> Option<(i64, f64)> {
    let at = quote.timestamp_ms?;
    let price = quote.last?;
    (quote.verified_live(source, now)
        && quote.extended.is_none()
        && price.is_finite()
        && price > 0.0
        && session::is_trading(now)
        && session::is_trading(at)
        && session::local_day(at) == session::local_day(now))
    .then_some((at, price))
}

struct Observation {
    rule: MaAlertRule,
    at: i64,
    price: f64,
    side: i8,
    inside: bool,
}

#[derive(Default)]
pub struct Evaluator {
    previous: HashMap<u64, Observation>,
}

impl Evaluator {
    /// Missing eligibility breaks continuity. A resumed subscription, a changed rule or a
    /// different session must seed a new observation before it can report a crossing.
    pub fn evaluate(
        &mut self,
        rules: &[MaAlertRule],
        now: i64,
        quote_of: impl Fn(&InstrumentId) -> Option<WatchlistQuote>,
        mut levels_of: impl FnMut(&InstrumentId) -> Option<MovingAverages>,
    ) -> Vec<Triggered> {
        let mut fired = Vec::new();
        if rules.is_empty() || !session::is_trading(now) {
            self.previous.clear();
            return fired;
        }
        let day = session::local_day(now);
        let mut previous = std::mem::take(&mut self.previous);
        let mut markets = HashMap::new();
        for rule in rules {
            if rule.ma_index >= 12 || !rule.within_pct.is_finite() || rule.within_pct < 0.0 {
                continue;
            }
            let id = InstrumentId::new(rule.source, &rule.symbol);
            let Some((at, price, marked)) = *markets.entry(id).or_insert_with_key(|id| {
                if !crate::model::screener::SOURCES.contains(&id.source)
                    || !id.source.is_us_stock(&id.symbol)
                {
                    return None;
                }
                let (at, price) = regular_trade(id.source, &quote_of(id)?, now)?;
                Some((at, price, levels_of(id)?.marked(day, price)?))
            }) else {
                continue;
            };
            let Some(distance) = marked.distance(usize::from(rule.ma_index)) else {
                continue;
            };
            if !distance.percent.is_finite() || !distance.level.is_finite() || distance.level <= 0.0
            {
                continue;
            }
            let side = if distance.dollars > 0.0 {
                1
            } else if distance.dollars < 0.0 {
                -1
            } else {
                0
            };
            let inside = distance.percent.abs() <= rule.within_pct;
            if let Some(last) = previous.remove(&rule.id)
                && last.rule == *rule
                && session::local_day(last.at) == day
                && at.saturating_sub(last.at) <= maximum_age_secs(rule.source) * 1_000
            {
                if at < last.at || (at == last.at && price == last.price) {
                    self.previous.insert(rule.id, last);
                    continue;
                }
                let crossed = last.side != 0 && side != last.side;
                if crossed || (rule.within_pct > 0.0 && !last.inside && inside) {
                    fired.push(Triggered {
                        rule_id: rule.id,
                        symbol: rule.symbol.clone(),
                        ma_index: rule.ma_index,
                        price,
                        ma_level: distance.level,
                        distance_pct: distance.percent,
                        crossed,
                    });
                }
            }
            self.previous.insert(
                rule.id,
                Observation {
                    rule: rule.clone(),
                    at,
                    price,
                    side,
                    inside,
                },
            );
        }
        fired
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::watchlist::quote::Freshness;
    use local_charts_market_core::calendar::days_from_civil;
    use local_charts_market_core::market::quote::{ExtendedQuote, ExtendedSession};

    fn session_start() -> i64 {
        session::open_ms(days_from_civil(2026, 6, 17))
    }

    fn trade(at: i64, price: f64) -> WatchlistQuote {
        WatchlistQuote {
            timestamp_ms: Some(at),
            last: Some(price),
            freshness: Freshness::Live,
            ..Default::default()
        }
    }

    fn averages(now: i64) -> MovingAverages {
        MovingAverages {
            day: session::local_day(now),
            close: 100.0,
            levels: [Some(100.0); 12],
        }
    }

    fn rules() -> Vec<MaAlertRule> {
        vec![MaAlertRule {
            id: 1,
            source: DataSource::Yahoo,
            symbol: "AAPL".into(),
            ma_index: 0,
            within_pct: 0.5,
        }]
    }

    #[test]
    fn dynamic_ma_alert_fires_on_cross_and_approach_only_once() {
        let mut eval = Evaluator::default();
        let rules = rules();
        let now = session_start() + 10_000;
        let mut tick = |offset, price| {
            eval.evaluate(
                &rules,
                now + offset,
                |_| Some(trade(now + offset, price)),
                |_| Some(averages(now)),
            )
        };
        assert!(tick(0, 103.0).is_empty());
        assert!(tick(1000, 101.0).is_empty());
        let hit = tick(2000, 100.2).pop().unwrap();
        assert_eq!(hit.symbol, "AAPL");
        assert!(!hit.crossed);
        assert!(tick(3000, 100.1).is_empty());
        let cross = tick(4000, 99.8).pop().unwrap();
        assert!(cross.crossed && cross.distance_pct < 0.0);
        assert!(tick(4000, 99.8).is_empty());
    }

    #[test]
    fn changing_and_rearming_a_threshold_seeds_a_new_observation() {
        let mut eval = Evaluator::default();
        let mut rules = rules();
        let id = InstrumentId::new(DataSource::Yahoo, "aapl");
        let now = session_start() + 10_000;
        let mut tick = |rules: &[MaAlertRule], offset, price| {
            eval.evaluate(
                rules,
                now + offset,
                |_| Some(trade(now + offset, price)),
                |_| Some(averages(now)),
            )
        };
        assert!(tick(&rules, 0, 103.0).is_empty());
        let edit = Edit {
            ma_index: 0,
            within_pct: Some(0.0),
        };
        apply(&mut rules, &id, edit);
        assert_eq!(thresholds(&rules, &id)[0], Some(0.0));
        assert_eq!(rules.len(), 1);
        assert!(tick(&rules, 1000, 98.0).is_empty());
        assert!(tick(&rules, 2000, 99.9).is_empty());
        assert!(tick(&rules, 3000, 100.1)[0].crossed);
        apply(
            &mut rules,
            &id,
            Edit {
                within_pct: None,
                ..edit
            },
        );
        assert_eq!(thresholds(&rules, &id), [None; 12]);
        apply(&mut rules, &id, edit);
        assert!(tick(&rules, 4000, 98.0).is_empty());
        rules[0].symbol = "MSFT".into();
        assert!(tick(&rules, 5000, 102.0).is_empty());
    }

    #[test]
    fn stale_missing_or_extended_marks_cannot_bridge_a_cross() {
        let now = session_start() + 120_000;
        let regular = trade(now, 102.0);
        let extended = ExtendedQuote {
            session: ExtendedSession::Pre,
            price: 100.0,
            timestamp_ms: now,
            regular_close: 99.0,
            previous_close: None,
            regular_close_ms: now,
        };
        let rules = rules();
        for bad in [
            WatchlistQuote {
                previous_close_only: true,
                ..regular.clone()
            },
            WatchlistQuote {
                delayed: true,
                ..regular.clone()
            },
            WatchlistQuote {
                timestamp_ms: None,
                ..regular.clone()
            },
            WatchlistQuote {
                extended: Some(extended),
                ..regular.clone()
            },
            trade(now - 90_000, 99.0),
            trade(now + 1000, 99.0),
            trade(now, f64::NAN),
        ] {
            let mut eval = Evaluator::default();
            let mut tick = |at, q: WatchlistQuote| {
                eval.evaluate(&rules, at, |_| Some(q.clone()), |_| Some(averages(at)))
            };
            assert!(tick(now - 1000, trade(now - 1000, 102.0)).is_empty());
            assert!(tick(now, bad).is_empty());
            assert!(tick(now + 1000, trade(now + 1000, 98.0)).is_empty());
        }
        assert!(regular_trade(DataSource::Ibkr, &regular, now).is_none());
        assert!(
            regular_trade(
                DataSource::Yahoo,
                &trade(session_start() - 1, 99.0),
                session_start()
            )
            .is_none()
        );
        let close = session::close_ms(session::local_day(now));
        assert!(regular_trade(DataSource::Yahoo, &trade(close - 1000, 99.0), close).is_none());
    }

    #[test]
    fn inactive_rules_and_day_rolls_reset_and_duplicate_instruments_share_one_read() {
        let now = session_start() + 20_000;
        let mut eval = Evaluator::default();
        let mut rules = rules();
        rules.push(MaAlertRule {
            ma_index: 1,
            id: 2,
            ..rules[0].clone()
        });
        let mut sample = |rules: &[MaAlertRule], at, price, base| {
            let mut reads = 0;
            let result = eval.evaluate(
                rules,
                at,
                |_| Some(trade(at, price)),
                |_| {
                    reads += 1;
                    Some(base)
                },
            );
            assert!(reads <= 1);
            result
        };
        assert!(sample(&rules, now, 98.0, averages(now)).is_empty());
        assert!(sample(&[], now + 1000, 98.0, averages(now)).is_empty());
        assert!(sample(&rules, now + 2000, 102.0, averages(now)).is_empty());
        assert!(sample(&rules, now + 92_000, 98.0, averages(now)).is_empty());
        let tomorrow = now + 86_400_000;
        assert!(sample(&rules, tomorrow, 102.0, averages(now)).is_empty());
        assert!(sample(&rules, tomorrow + 1000, 98.0, averages(tomorrow)).is_empty());
        assert_eq!(
            sample(&rules, tomorrow + 2000, 102.0, averages(tomorrow)).len(),
            2
        );
    }
}
