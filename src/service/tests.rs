//! The functions of `service` that answer from the app's venues. What each venue can do is written
//! out in `crates/market/src/venue/tests.rs`; these check that what the app lists and asks follows it.

use crate::service::{
    candle_stream_listings, fetch_candles, pages_back, streams_candles, supports_trending, trending,
};
use DataSource::{
    Alpaca, Binance, BingX, Bitget, Bitpanda, Bitstamp, Bitvavo, Bybit, CoinGecko, CoinMarketCap,
    Coinbase, Custom, Deriv, DexScreener, DxFeed, Formula, Gate, Hyperliquid, Ibkr, Kalshi, Kraken,
    KuCoin, Massive, MetaTrader, Mexc, Moex, Oanda, Okx, Polymarket, Robinhood, Schwab, Tiingo,
    TwelveData, Vci, Yahoo,
};
use local_charts_market::error::ErrorKind;
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::exchange::Market;
use local_charts_market_core::{DataSource, Listing, Timeframe, VenueSymbol};

#[test]
fn only_polymarket_ranks_its_busiest_markets_for_the_app() {
    assert!(supports_trending(Polymarket));
    assert!(!supports_trending(Kalshi));
    assert_eq!(trending(Kalshi, 5).unwrap(), []);
}

#[test]
fn the_service_gives_the_same_answer_to_a_time_range() {
    for source in [CoinGecko, Polymarket, Kalshi, CoinMarketCap] {
        let symbol = VenueSymbol::new(source, "x");
        let error = fetch_candles(&CandleRequest::between(&symbol, Timeframe::HOUR_1, 0, 1, 1))
            .expect_err("no range");
        assert_eq!(error.kind, ErrorKind::NoTimeRange, "{source:?}");
    }
}

#[test]
fn a_listing_streams_its_candles_only_where_its_venue_follows_that_market() {
    for listing in candle_stream_listings() {
        assert!(streams_candles(listing), "{listing:?}");
    }
    assert!(!streams_candles(Listing::new(Okx, Market::Perpetual)));
    assert!(!streams_candles(Listing::spot(Alpaca)));
}

#[test]
fn older_candles_can_be_had_where_they_could_when_the_sources_were_listed_by_hand() {
    // The hand list: every exchange and Tiingo's archive, Kraken once (it holds 720 candles), and GeckoTerminal's
    // pools while a page of the base candles is short of its 180 days (from 1m up to the 8h
    // folded from 4h; no seconds, and 12h and longer are first-fetch cap); no line chart. The
    // user's own series page back through what is kept of them.
    let exchanges = [
        Binance,
        Coinbase,
        Okx,
        Kraken,
        Bybit,
        Bitget,
        KuCoin,
        BingX,
        Gate,
        Mexc,
        Bitvavo,
        Bitstamp,
        Bitpanda,
        Robinhood,
        Hyperliquid,
        Alpaca,
        Yahoo,
        Ibkr,
        Schwab,
        Massive,
        Oanda,
        Tiingo,
        TwelveData,
        // As far back as dxFeed keeps candles of the length.
        DxFeed,
        Vci,
        Moex,
        // A year of days, and as far back as it keeps the finer ones.
        Deriv,
        // As far back as the terminal keeps.
        MetaTrader,
        // As far back as its legs go.
        Formula,
        Custom,
    ];
    let pools = [
        Timeframe::MINUTE_1,
        Timeframe::MINUTE_2,
        Timeframe::MINUTE_3,
        Timeframe::MINUTE_5,
        Timeframe::MINUTE_10,
        Timeframe::MINUTE_15,
        Timeframe::MINUTE_30,
        Timeframe::HOUR_1,
        Timeframe::HOUR_2,
        Timeframe::HOUR_3,
        Timeframe::HOUR_4,
        Timeframe::HOUR_6,
        Timeframe::HOUR_8,
    ];
    for source in DataSource::ALL {
        for timeframe in Timeframe::PRESETS {
            let expected = match source {
                source if exchanges.contains(&source) => true,
                DexScreener => pools.contains(&timeframe),
                _ => false,
            };
            assert_eq!(
                pages_back(source, timeframe),
                expected,
                "{source:?} {timeframe}"
            );
        }
    }
}

#[test]
fn a_formula_of_a_continuous_future_asks_for_its_older_candles_once() {
    use crate::service::chart_fixture::Roll;
    use crate::service::read_klines;
    use std::sync::atomic::{AtomicI64, Ordering};
    const ZQC: &str = "ZQC@CME.USD.CONTFUT.9200002";
    const EUR: &str = "EUR.USD@IDEALPRO.USD.CASH.12087792";
    /// Wednesday 2026-12-16 10:31:30 in New York.
    const BEGAN: i64 = 1_797_435_090_000;
    static CLOCK: AtomicI64 = AtomicI64::new(BEGAN);
    let desk = Roll::with(ZQC, Some(EUR), || CLOCK.load(Ordering::SeqCst));
    let go = |ms: i64| {
        let now = CLOCK.fetch_add(ms, Ordering::SeqCst) + ms;
        desk.fake.set_now(now / 1_000);
    };
    let formula = VenueSymbol::new(Formula, &format!("IBKR:{ZQC}/IBKR:{EUR}"));
    let read = || read_klines(&formula, Timeframe::MINUTE_5, 500, None).unwrap();
    let dated = || {
        let sent = desk.fake.requests_of("historical").into_iter();
        sent.filter(|sent| sent.detail.contains("IDEALPRO") && !sent.detail.contains("end=\"\""))
            .count()
    };
    go(0);
    // The two trade at other hours, so 500 candles of each make fewer.
    let first = read().candles;
    let asked = dated();
    assert!(first.len() == 500 && asked > 0, "{} {asked}", first.len());
    for _ in 0..120 {
        go(5_000);
        assert_eq!(read().candles.len(), 500);
    }
    eprintln!(
        "FORMULA dated requests: {asked} to open, {} in ten minutes",
        dated() - asked
    );
    assert_eq!(dated(), asked);

    // A roll restates all of it, and a correction three candles far from the newest.
    let same = |what: &str| {
        let mut candles = Vec::new();
        for _ in 0..3 {
            go(35_000);
            candles = read().candles;
        }
        let leg = desk.whole(Timeframe::MINUTE_5, 5_000);
        let eur = fetch_candles(&CandleRequest::latest(
            &VenueSymbol::new(Ibkr, EUR),
            Timeframe::MINUTE_5,
            500,
        ))
        .unwrap();
        let at = |rows: &[local_charts_market_core::Kline], open: i64| {
            rows.iter()
                .find(|row| row.open_time == open)
                .map(|row| row.open)
        };
        let mut compared = 0;
        for candle in &candles {
            if let (Some(leg), Some(eur)) = (at(&leg, candle.open_time), at(&eur, candle.open_time))
            {
                assert!((candle.open - leg / eur).abs() < 1e-6, "{what} {candle:?}");
                compared += 1;
            }
        }
        assert!(compared > 100, "{what} {compared}");
    };
    same("before");
    desk.fake.options().restated = 1.01;
    same("rolled");
    let from = CLOCK.load(Ordering::SeqCst) / 1_000 - 9 * 300;
    desk.fake
        .options()
        .corrected
        .push((from, from + 900, 1.003));
    same("corrected");
    // One further back shows when the Gateway reads the whole window again.
    let from = from - 100 * 300;
    desk.fake
        .options()
        .corrected
        .push((from, from + 900, 0.997));
    go(9 * 3_600_000);
    same("corrected long ago");
}
