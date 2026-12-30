//! Use only actions already published by the shared fundamentals host.
use super::ChartWorkspace;
use crate::{i18n::tr, ui::workspace::bottom_bar::Company};
use local_charts_market_core::InstrumentId;

impl ChartWorkspace {
    pub(super) fn bar_events(&self, instrument: &InstrumentId, now: i64) -> Vec<Company> {
        let Some(dataset) = self
            .fundamentals
            .as_ref()
            .and_then(|h| h.peek(instrument))
            .and_then(|s| s.actions.data)
        else {
            return Vec::new();
        };
        let actions = &dataset.value;
        let day = now.div_euclid(86_400_000);
        let dividends = actions
            .dividends
            .iter()
            .map(|d| (i64::from(d.ex_date.epoch_days()), true));
        let splits = actions
            .splits
            .iter()
            .map(|s| (i64::from(s.ex_date.epoch_days()), false));
        let mut events = dividends
            .chain(splits)
            .filter(|&(when, _)| when >= day)
            .map(|(day, dividend)| Company {
                instrument: instrument.clone(),
                day,
                dividend,
                kind: if dividend {
                    tr!("Dividend")
                } else {
                    tr!("Split")
                },
            })
            .collect::<Vec<_>>();
        events.sort_by_key(|e| e.day);
        events
    }
}
