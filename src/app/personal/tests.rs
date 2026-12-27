use super::*;
use local_charts_market_core::DataSource;
use local_charts_market_core::market::session::SessionMode;

#[test]
fn each_default_study_compiles() {
    use crate::store::scripts::registry::LibraryRegistry;
    use local_charts_pine::syntax::token::Limits;
    let PersistedTab::Chart(layout) = desk() else {
        unreachable!()
    };
    for chart in layout.charts {
        for study in chart.pine_instances {
            let program = local_charts_pine::compiler::compile(
                &study.source,
                Limits::default(),
                &LibraryRegistry,
            );
            let diagnostics: Vec<_> = program.diagnostics.iter().map(|d| &d.message).collect();
            assert!(diagnostics.is_empty(), "{} {diagnostics:?}", study.name);
        }
    }
}

#[test]
fn the_opening_layout_keeps_each_interval_and_session() {
    let tab = desk();
    let decoded: PersistedTab = serde_json::from_slice(&serde_json::to_vec(&tab).unwrap()).unwrap();
    assert_eq!(decoded, tab);
    let PersistedTab::Chart(layout) = decoded else {
        panic!("chart layout")
    };
    assert!(layout.sync.symbol && !layout.sync.timeframe);
    assert_eq!(layout.charts.len(), 3);
    for (chart, length) in
        layout
            .charts
            .iter()
            .zip([Timeframe::MINUTE_1, Timeframe::MINUTE_15, Timeframe::WEEK_1])
    {
        assert_eq!(chart.timeframe, Some(length));
        assert_eq!(chart.source, DataSource::Ibkr);
        assert_eq!(chart.session, SessionMode::Hours24);
        assert!(chart.indicators.visible_volume_profile);
        assert_eq!(
            chart
                .pine_instances
                .iter()
                .filter(|s| s.name.starts_with("SMA "))
                .count(),
            3
        );
    }
}

#[test]
fn a_distributable_build_never_seeds_a_gateway_or_replaces_the_recipients_settings() {
    let store = Store::open_in_memory().unwrap();
    store.set_chart_timezone(ChartTimezone::Tokyo).unwrap();
    initial_settings(&store, false);
    assert!(matches!(
        store.setting_strict::<Connection>(CONNECTION_KEY),
        Ok(None)
    ));
    let local = Connection {
        host: "localhost".into(),
        port: Some(7497),
        reserved_lines: 0,
    };
    store.set_setting(CONNECTION_KEY, &local).unwrap();
    initial_settings(&store, false);
    assert_eq!(store.setting::<Connection>(CONNECTION_KEY), Some(local));
    assert_eq!(store.chart_timezone(), ChartTimezone::Tokyo);
}

#[test]
fn user_settings_win_over_first_run_defaults() {
    let store = Store::open_in_memory().unwrap();
    store.set_chart_timezone(ChartTimezone::Tokyo).unwrap();
    initial_settings(&store, true);
    assert_eq!(
        store.setting::<Connection>(CONNECTION_KEY).unwrap().port,
        Some(4002)
    );
    let chosen = Connection::default();
    store.set_setting(CONNECTION_KEY, &chosen).unwrap();
    initial_settings(&store, true);
    assert_eq!(store.setting::<Connection>(CONNECTION_KEY), Some(chosen));
    assert_eq!(store.chart_timezone(), ChartTimezone::Tokyo);
}
