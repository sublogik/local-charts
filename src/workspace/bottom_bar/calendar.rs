//! The panel and the bar use the same week, filters and reminders. Reuse a
//! selection until its first release or a new answer changes what is next.
use super::Snapshot;
use crate::host::calendar::Calendar;
use local_charts_calendar::{EconomicEvent, week::Filters};
use std::sync::Arc;

struct Selection {
    source: Arc<Vec<EconomicEvent>>,
    filters: Arc<Filters>,
    since: i64,
    events: Arc<Vec<EconomicEvent>>,
}

#[derive(Default)]
pub(super) struct Cache([Option<Selection>; 2]);

impl Cache {
    pub(super) fn read(
        &mut self,
        data: &mut Snapshot,
        filters: &Arc<Filters>,
        monday: i64,
        mut week: impl FnMut(i64) -> Calendar,
    ) {
        for (i, slot) in self.0.iter_mut().enumerate() {
            let answer = week(monday + i as i64 * 7);
            data.calendar_error = answer.error.is_some();
            data.calendar_loading = !answer.answered && !data.calendar_error;
            if data.calendar_error || data.calendar_loading {
                // A cached release can have been rescheduled. Don't count down to it.
                data.calendar = Some(Arc::default());
                return;
            }
            if !slot.as_ref().is_some_and(|s| {
                Arc::ptr_eq(&s.source, &answer.events)
                    && Arc::ptr_eq(&s.filters, filters)
                    && data.now >= s.since
                    && s.events.first().is_none_or(|e| e.at_ms > data.now)
            }) {
                let mut events = answer
                    .events
                    .iter()
                    .filter(|e| e.exact_time && e.at_ms > data.now && filters.shows(e))
                    .collect::<Vec<_>>();
                events.sort_by_key(|e| e.at_ms);
                *slot = Some(Selection {
                    source: answer.events.clone(),
                    filters: filters.clone(),
                    since: data.now,
                    events: Arc::new(events.into_iter().take(12).cloned().collect()),
                });
            }
            let selection = &slot.as_ref().unwrap().events;
            if !selection.is_empty() || i == 1 {
                data.calendar = Some(selection.clone());
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_calendar::{Importance, Unit};

    fn release(at_ms: i64, country: &str, exact_time: bool) -> EconomicEvent {
        EconomicEvent {
            at_ms,
            country: country.into(),
            name: "CPI".into(),
            actual: None,
            forecast: None,
            prior: None,
            unit: Unit {
                percent: true,
                scale: None,
            },
            digits: 1,
            exact_time,
            importance: Importance::High,
            sector: None,
        }
    }

    #[test]
    fn next_release_obeys_filters_time_and_a_revised_or_pending_week() {
        let mut cache = Cache::default();
        let mut data = Snapshot {
            now: 1000,
            ..Default::default()
        };
        let filters = Arc::new(Filters::united_states());
        let mut answer = Calendar {
            answered: true,
            events: Arc::new(vec![
                release(5000, "us", true),
                release(2000, "ca", true),
                release(2500, "us", false),
                release(3000, "us", true),
                release(1000, "us", true),
            ]),
            ..Default::default()
        };
        cache.read(&mut data, &filters, 3, |d| {
            assert_eq!(d, 3);
            answer.clone()
        });
        assert_eq!(data.calendar.as_ref().unwrap()[0].at_ms, 3000);
        data.now = 3000;
        cache.read(&mut data, &filters, 3, |_| answer.clone());
        assert_eq!(data.calendar.as_ref().unwrap()[0].at_ms, 5000);
        answer.events = Arc::new(vec![release(4000, "us", true)]);
        cache.read(&mut data, &filters, 3, |_| answer.clone());
        assert_eq!(data.calendar.as_ref().unwrap()[0].at_ms, 4000);
        data.now = 4000;
        cache.read(&mut data, &filters, 3, |d| {
            if d == 3 {
                answer.clone()
            } else {
                assert_eq!(d, 10);
                Calendar {
                    answered: true,
                    events: Arc::new(vec![release(8888, "us", true)]),
                    ..Default::default()
                }
            }
        });
        assert_eq!(data.calendar.as_ref().unwrap()[0].at_ms, 8888);
        cache.read(&mut data, &filters, 3, |_| Calendar::default());
        assert!(data.calendar_loading && data.calendar.as_ref().unwrap().is_empty());
    }
}
