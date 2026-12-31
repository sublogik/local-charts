use super::*;
use local_charts_market_core::depth::{Price, Trade};
use local_charts_market_core::taker_flow::Taker;

fn trade(time_ms: i64, price: &str, size: f64, taker: Taker) -> Trade {
    Trade {
        time_ms,
        price: Price::parse(price).unwrap(),
        size,
        taker,
    }
}

#[test]
fn filters_by_notional_and_computes_cumulative_delta_and_ratio() {
    let trades = vec![
        trade(1_000, "100000", 1.5, Taker::Buy),  // $150,000 (buy, block)
        trade(2_000, "100000", 0.5, Taker::Sell), // $50,000 (sell, block)
        trade(3_000, "100000", 0.05, Taker::Buy), // $5,000 (buy, small)
    ];

    let (all_rows, stats) = summarize_tape(&trades, MinNotional::All);
    assert_eq!(all_rows.len(), 3);
    assert_eq!(stats.total_trades, 3);
    assert_eq!(stats.filtered_trades, 3);
    assert!(stats.has_volume);
    assert!((stats.buy_notional - 155_000.0).abs() < 1e-6);
    assert!((stats.sell_notional - 50_000.0).abs() < 1e-6);
    assert!((stats.cumulative_delta_notional - 105_000.0).abs() < 1e-6);
    assert!((stats.cumulative_delta_size - 1.05).abs() < 1e-9);
    assert!((stats.buy_ratio_pct - (155_000.0 / 205_000.0 * 100.0)).abs() < 1e-6);
    assert!(all_rows[0].is_block);
    assert!(all_rows[1].is_block);
    assert!(!all_rows[2].is_block);

    // Filter >= $50K drops the $5,000 trade while keeping full-window cumulative delta stats.
    let (filtered, fstats) = summarize_tape(&trades, MinNotional::FiftyK);
    assert_eq!(filtered.len(), 2);
    assert_eq!(fstats.total_trades, 3);
    assert_eq!(fstats.filtered_trades, 2);
    assert!((fstats.cumulative_delta_notional - 105_000.0).abs() < 1e-6);

    // Filter >= $250K keeps 0 rows cleanly.
    let (huge, hstats) = summarize_tape(&trades, MinNotional::TwoFiftyK);
    assert!(huge.is_empty());
    assert_eq!(hstats.filtered_trades, 0);
}

#[test]
fn drops_nan_infinity_and_non_positive_trades_safely() {
    let trades = vec![
        trade(1_000, "50000", f64::NAN, Taker::Buy),
        trade(2_000, "50000", f64::INFINITY, Taker::Sell),
        trade(3_000, "50000", -2.0, Taker::Buy),
        trade(4_000, "50000", 0.0, Taker::Sell),
        Trade {
            time_ms: 5_000,
            price: Price::ZERO,
            size: 10.0,
            taker: Taker::Buy,
        },
    ];
    let (rows, stats) = summarize_tape(&trades, MinNotional::All);
    assert!(rows.is_empty());
    assert!(!stats.has_volume);
    assert_eq!(stats.total_trades, 0);
    assert_eq!(stats.buy_ratio_pct, 50.0);
    assert_eq!(stats.sell_ratio_pct, 50.0);
    assert_eq!(stats.cumulative_delta_notional, 0.0);
}

#[test]
fn custom_min_notional_parsing_and_sanitization() {
    assert_eq!(MinNotional::parse_custom(""), Some(MinNotional::All));
    assert_eq!(MinNotional::parse_custom("0"), Some(MinNotional::All));
    assert_eq!(
        MinNotional::parse_custom("$25k"),
        Some(MinNotional::Custom(25_000.0))
    );
    assert_eq!(
        MinNotional::parse_custom("1.5M"),
        Some(MinNotional::Custom(1_500_000.0))
    );
    assert_eq!(
        MinNotional::parse_custom("50,000"),
        Some(MinNotional::Custom(50_000.0))
    );
    assert_eq!(MinNotional::parse_custom("-10"), None);
    assert_eq!(MinNotional::parse_custom("NaN"), None);
    assert_eq!(MinNotional::Custom(f64::NAN).threshold(), 0.0);
    assert_eq!(MinNotional::Custom(-50.0).threshold(), 0.0);
}
