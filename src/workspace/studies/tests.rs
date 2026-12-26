use super::*;
use crate::model::study_templates::{Choice, Starter};
use crate::workspace::test_support::empty_workspace;

#[test]
fn a_reopened_personal_desk_uses_the_saved_choice_only_if_one_exists() {
    let tab = empty_workspace(1);
    let store = lock(&tab.store);
    let mut chart = ib_desk::chart(1, "NVDA".into(), Timeframe::MINUTE_15, 220);
    let before = chart.clone();
    preferred_studies(&store, &mut chart);
    assert_eq!(chart, before);
    let mut book = Book::default();
    book.preferred = Some(Choice::Preset(Starter::Price));
    write(&store, &Book::default(), &book).unwrap();
    preferred_studies(&store, &mut chart);
    assert!(chart.pine_instances.is_empty());
    assert_eq!(chart.timeframe, before.timeframe);
    assert_eq!(chart.symbol, before.symbol);
}

#[test]
fn first_run_uses_only_the_selected_feed_and_the_recipients_preferred_studies() {
    let ctx = egui::Context::default();
    let mut tab = empty_workspace(1);
    let mut book = Book::default();
    let id = book
        .save(
            None,
            "My studies",
            Starter::Momentum.studies(Timeframe::DAY_1),
        )
        .unwrap();
    book.preferred = Some(Choice::Saved(id));
    write(&lock(&tab.store), &Book::default(), &book).unwrap();
    tab.start_stock_desk(DataSource::Schwab, "BRK-B", &ctx);
    assert_eq!(tab.charts.len(), 3);
    assert_eq!(tab.columns.len(), 2);
    assert!(tab.sync.symbol && !tab.sync.timeframe);
    for (chart, (tf, _)) in tab.charts.iter().zip(ib_desk::THREE_PANES) {
        assert_eq!(
            CandlePreset::matching(&chart.chart.appearance()),
            Some(CandlePreset::Classic)
        );
        assert_eq!(chart.symbol, "BRK.B");
        assert_eq!(chart.source, DataSource::Schwab);
        assert_eq!(chart.timeframe_in(tab.shared_timeframe), tf);
        let studies = chart.chart.pine_instances();
        assert_eq!(studies.len(), 2);
        assert!(
            studies
                .iter()
                .any(|s| s.script_id.as_deref() == Some("builtin:rsi"))
        );
        assert!(!chart.indicators.visible_volume_profile);
    }
    assert!(write(&lock(&tab.store), &Book::default(), &Book::default()).is_err());
    assert_eq!(read(&lock(&tab.store)).unwrap(), book);
}

#[test]
fn single_price_only_and_one_step_bulk_apply_leave_markets_and_intervals_untouched() {
    let ctx = egui::Context::default();
    let mut single = empty_workspace(2);
    single.studies.start.single = true;
    single.start_stock_desk(DataSource::Yahoo, "BRK.B", &ctx);
    assert_eq!(single.charts.len(), 1);
    assert_eq!(single.charts[0].symbol, "BRK-B");
    assert!(single.charts[0].chart.pine_instances().is_empty());
    let mut tab = empty_workspace(3);
    tab.start_stock_desk(DataSource::Ibkr, "AMD", &ctx);
    tab.apply_studies(Target::Starter(Starter::Momentum), false);
    assert_eq!(tab.charts[0].chart.pine_instances().len(), 2);
    assert!(tab.charts[1].chart.pine_instances().is_empty());
    let n = tab.history.steps();
    let ids = tab.charts[0]
        .chart
        .pine_instances()
        .iter()
        .map(|s| s.id)
        .collect::<Vec<_>>();
    tab.apply_studies(Target::Starter(Starter::Wilder), true);
    assert_eq!(tab.history.steps(), n + 1);
    for (chart, (tf, _)) in tab.charts.iter().zip(ib_desk::THREE_PANES) {
        assert_eq!(chart.symbol, "AMD");
        assert_eq!(chart.timeframe_in(tab.shared_timeframe), tf);
        assert_eq!(chart.chart.pine_instances().len(), 3);
    }
    let updated = tab.charts[0].chart.pine_instances();
    assert_eq!(updated[0].id, ids[0]);
    assert_ne!(updated[1].id, ids[1]);
    tab.undo(&ctx);
    assert_eq!(tab.charts[0].chart.pine_instances().len(), 2);
    assert!(tab.charts[1].chart.pine_instances().is_empty());
    tab.redo(&ctx);
    assert!(
        tab.charts
            .iter()
            .all(|c| c.chart.pine_instances().len() == 3)
    );
}
