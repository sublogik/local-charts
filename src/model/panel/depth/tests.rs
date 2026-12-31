use super::*;
use local_charts_market_core::depth::{Ladder, Price, Row};

fn p(s: &str) -> Price {
    Price::parse(s).unwrap()
}

fn sample_ladder() -> Ladder {
    let mut ladder = Ladder::empty(p("0.50"));
    ladder.group_choices = vec![p("0.01"), p("0.10"), p("0.50"), p("1.00"), p("5.00")];
    ladder.rows = vec![
        Row { price: p("101.50"), ask: 3.0, ..Row::default() },
        Row { price: p("101.00"), ask: 2.0, ..Row::default() },
        Row { price: p("100.50"), ask: 1.0, ..Row::default() },
        Row { price: p("100.00"), bid: 4.0, ..Row::default() },
        Row { price: p("99.50"), bid: 2.0, ..Row::default() },
        Row { price: p("99.00"), bid: 4.0, ..Row::default() },
    ];
    ladder.best_bid = Some(p("100.00"));
    ladder.best_ask = Some(p("100.50"));
    ladder
}

#[test]
fn analyzes_mid_spread_bps_imbalance_and_cumulative_curves() {
    let ladder = sample_ladder();
    let b = analyze_ladder(&ladder);

    assert_eq!(b.metrics.mid_price, Some(100.25));
    assert_eq!(b.metrics.spread, Some(0.50));
    let bps = b.metrics.spread_bps.unwrap();
    assert!((bps - (0.50 / 100.25 * 10_000.0)).abs() < 1e-6);

    // Bids: 4 + 2 + 4 = 10; Asks: 1 + 2 + 3 = 6 -> Total = 16 -> 62.5% bid / 37.5% ask.
    assert!(b.metrics.has_liquidity);
    assert!((b.metrics.total_bid_size - 10.0).abs() < 1e-9);
    assert!((b.metrics.total_ask_size - 6.0).abs() < 1e-9);
    assert!((b.metrics.bid_imbalance_pct - 62.5).abs() < 1e-9);
    assert!((b.metrics.ask_imbalance_pct - 37.5).abs() < 1e-9);

    // Cumulative bids accumulate downward: 4, 6, 10.
    assert_eq!(b.row_cum_bid, vec![0.0, 0.0, 0.0, 4.0, 6.0, 10.0]);
    // Cumulative asks accumulate upward from best ask (index 2 -> 0): 1, 3, 6.
    assert_eq!(b.row_cum_ask, vec![6.0, 3.0, 1.0, 0.0, 0.0, 0.0]);
    assert_eq!(b.bids.len(), 3);
    assert_eq!(b.asks.len(), 3);
    assert_eq!(b.bids[0].price, p("100.00"));
    assert_eq!(b.asks[0].price, p("100.50"));
    assert!((b.bids[2].fill_ratio - 1.0).abs() < 1e-9);
    assert!((b.asks[2].fill_ratio - 0.6).abs() < 1e-9);
}

#[test]
fn empty_and_nan_sizes_produce_safe_neutral_metrics() {
    let mut ladder = Ladder::empty(p("0.01"));
    ladder.rows.push(Row {
        price: p("10.00"),
        bid: f64::NAN,
        ask: f64::INFINITY,
        ..Row::default()
    });
    ladder.rows.push(Row {
        price: p("9.99"),
        bid: -5.0,
        ask: f64::NEG_INFINITY,
        ..Row::default()
    });
    let b = analyze_ladder(&ladder);
    assert!(!b.metrics.has_liquidity);
    assert_eq!(b.metrics.bid_imbalance_pct, 50.0);
    assert_eq!(b.metrics.ask_imbalance_pct, 50.0);
    assert_eq!(b.metrics.total_bid_size, 0.0);
    assert_eq!(b.metrics.total_ask_size, 0.0);
    assert!(b.bids.is_empty() && b.asks.is_empty());
}

#[test]
fn feed_target_resolves_supported_exchanges_and_flags_unsupported_sources() {
    let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    assert!(matches!(
        DepthFeedTarget::resolve(Some(&btc)),
        DepthFeedTarget::Supported(_)
    ));

    let aapl = InstrumentId::new(DataSource::Yahoo, "AAPL");
    assert_eq!(
        DepthFeedTarget::resolve(Some(&aapl)),
        DepthFeedTarget::Unsupported {
            source: DataSource::Yahoo,
            symbol: "AAPL".into(),
        }
    );

    assert_eq!(DepthFeedTarget::resolve(None), DepthFeedTarget::NoMarket);
}

#[test]
fn depth_settings_roundtrip_and_sanitize_non_positive_group() {
    let mut s = DepthSettings::default();
    assert!(!s.paused);
    assert!(s.show_chart);
    s.set_group_price(Some(p("0.50")));
    s.paused = true;

    let json = serde_json::to_string(&s).unwrap();
    let decoded: DepthSettings = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, s);
    assert_eq!(decoded.group_price(), Some(p("0.50")));

    s.group_units = Some(0);
    assert_eq!(s.group_price(), None);
    s.group_units = Some(-10);
    assert_eq!(s.group_price(), None);
}

#[test]
fn crossed_book_best_bid_ge_best_ask_stays_finite_and_safe() {
    let mut ladder = Ladder::empty(p("0.50"));
    ladder.rows = vec![
        Row { price: p("101.00"), bid: 5.0, ..Row::default() },
        Row { price: p("100.50"), ask: 5.0, ..Row::default() },
    ];
    ladder.best_bid = Some(p("101.00"));
    ladder.best_ask = Some(p("100.50"));

    let b = analyze_ladder(&ladder);
    assert_eq!(b.metrics.mid_price, Some(100.75));
    assert_eq!(b.metrics.spread, Some(-0.50));
    assert!(b.metrics.spread_bps.is_some_and(|v| v.is_finite() && v < 0.0));
    assert!(b.metrics.has_liquidity);
    assert!((b.metrics.bid_imbalance_pct - 50.0).abs() < 1e-9);
    assert!((b.metrics.ask_imbalance_pct - 50.0).abs() < 1e-9);
}
