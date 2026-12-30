use super::*;
#[test]
fn the_preview_uses_the_focused_charts_title_and_never_manufactures_a_price() {
    let mut chart = sample();
    assert_eq!(chart.tab_title(TabTitleStyle::SymbolOnly), "DEMO");
    assert_eq!(chart.tab_title(TabTitleStyle::LayoutOnly), "Example");
    assert!(chart.tab_title(TabTitleStyle::Full).contains('%'));
    chart.quote.as_mut().unwrap().freshness = crate::model::watchlist::quote::Freshness::Stale;
    assert_eq!(chart.tab_title(TabTitleStyle::Full), "DEMO / Example");
    chart.quote = None;
    assert_eq!(chart.tab_title(TabTitleStyle::Full), "DEMO / Example");
    chart.tab.custom_title = Some("My tab".into());
    assert_eq!(chart.tab_title(TabTitleStyle::SymbolOnly), "My tab");
    let last = chart.candles.last().unwrap().clone();
    let current = Preview::new(
        chart.tab,
        chart.timeframe,
        &[
            last.clone(),
            Kline {
                close: f64::NAN,
                ..last.clone()
            },
        ],
    );
    assert_eq!(current.candles, [last]);
}
