//! First-run chart layout for the standalone, private IB Gateway build.
//! These are ordinary saved charts. Once saved the user's changes always take precedence.
use super::session::PersistedTab;
use crate::model::ChartSyncSettings;
use crate::model::chart::ib_desk;
use crate::model::timezone::{self, ChartTimezone};
use crate::service::ibkr::{CONNECTION_KEY, Connection};
use crate::store::Store;
use crate::workspace::PersistedWorkspace;
use local_charts_chart_core::grid::ChartColumn;
use local_charts_market_core::Timeframe;

#[cfg(test)]
mod study_tests;
#[cfg(test)]
mod tests;

pub(super) fn initial_settings(store: &Store, set_gateway: bool) {
    let key = crate::store::timeframe_picker::FAVORITES_KEY;
    if matches!(store.setting_strict::<Vec<String>>(key), Ok(None)) {
        let favorites = [
            Timeframe::MINUTE_1,
            Timeframe::MINUTE_2,
            Timeframe::MINUTE_3,
            Timeframe::MINUTE_5,
            Timeframe::MINUTE_10,
            Timeframe::MINUTE_15,
            Timeframe::MINUTE_30,
            Timeframe::HOUR_1,
            Timeframe::HOUR_4,
            Timeframe::DAY_1,
            Timeframe::WEEK_1,
            Timeframe::MONTH_1,
            Timeframe::MONTH_3,
            Timeframe::YEAR_1,
        ]
        .map(|tf| tf.label());
        let _ = store.set_setting(key, &favorites);
    }
    if set_gateway && matches!(store.setting_strict::<Connection>(CONNECTION_KEY), Ok(None)) {
        let _ = store.set_setting(
            CONNECTION_KEY,
            &Connection {
                host: "127.0.0.1".to_owned(),
                port: Some(4002),
                reserved_lines: 0,
            },
        );
    }
    if matches!(
        store.setting_strict::<ChartTimezone>(crate::store::timezone::KEY),
        Ok(None)
    ) {
        let _ = store.set_chart_timezone(ChartTimezone::NewYork);
        timezone::set_active_timezone(store.chart_timezone());
    }
}

pub(super) fn desk() -> PersistedTab {
    PersistedTab::Chart(Box::new(PersistedWorkspace {
        id: 1,
        timeframe: Timeframe::MINUTE_1,
        watchlist_visible: false,
        watchlist_shows_detail: false,
        watchlist_selected_list: None,
        charts: ib_desk::THREE_PANES
            .into_iter()
            .enumerate()
            .map(|(index, (tf, count))| ib_desk::chart(index as u64 + 1, "NVDA".into(), tf, count))
            .collect(),
        columns: vec![
            ChartColumn::new(4, vec![1, 2]),
            ChartColumn::new(5, vec![3]),
        ],
        focused: Some(1),
        next_id: 6,
        sync: ChartSyncSettings {
            symbol: true,
            timeframe: false,
            horizontal_position: false,
            horizontal_zoom: false,
            ..Default::default()
        },
        active_view: None,
        custom_title: None,
        link: None,
        unsaved: None,
        shared: Default::default(),
        start_blank: false,
        panels: None,
    }))
}
