//! What the calendar panel lists: its filters, one `setting` kept on this device.

use super::Store;
use local_charts_calendar::week::Filters;
use std::sync::Arc;

pub(super) const KEY: &str = "calendar.filters";

impl Store {
    /// The filters, read again only after a write.
    pub fn calendar_filters(&self) -> Arc<Filters> {
        self.frame_caches
            .calendar_filters
            .get(self.change_stamp(), || {
                self.setting(KEY).unwrap_or_else(Filters::united_states)
            })
    }

    pub fn set_calendar_filters(&self, filters: &Filters) -> rusqlite::Result<()> {
        self.set_setting(KEY, filters)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_are_kept() {
        let store = Store::open_in_memory().expect("open");
        assert_eq!(*store.calendar_filters(), Filters::united_states());
        let mut filters = Filters {
            impacts: [local_charts_calendar::Importance::High].into(),
            reports: Filters::us_highlights().reports,
            ..Filters::default()
        };
        filters.countries.insert("ch".into());
        store.set_calendar_filters(&filters).expect("write");
        assert_eq!(*store.calendar_filters(), filters);
    }
}
