use super::*;
use crate::ports::fakes::Rig;
use crate::ports::terminal::{TerminalSymbol, Tick};
use crate::venue::candles::{CandleRequest, CandleSource, KeptCandles};
use crate::venue::quotes::{QuoteRequest, QuoteSource};
use crate::venue::search::SymbolSearch;
use local_charts_market_core::exchange::Market;
use local_charts_market_core::{Kline, Timeframe, VenueSymbol};

const HOUR: i64 = 3_600_000;

fn bar(open_time: i64, close: f64) -> Kline {
    Kline {
        open_time,
        close_time: open_time,
        open: close,
        high: close + 1.0,
        low: close - 1.0,
        close,
        volume: 1.0,
    }
}

/// `count` bars of `period_ms`, the last one opening at `last`.
fn bars(last: i64, period_ms: i64, count: i64) -> Vec<Kline> {
    (0..count)
        .rev()
        .map(|back| bar(last - back * period_ms, (count - back) as f64))
        .collect()
}

fn symbol(name: &str) -> VenueSymbol {
    VenueSymbol::new(DataSource::MetaTrader, name)
}

fn venue(rig: &Rig) -> MetaTrader {
    MetaTrader::new(&rig.context())
}

#[test]
fn a_chart_reads_the_newest_bars_and_older_pages_without_reading_any_twice() {
    let rig = Rig::new();
    let noon = Rig::NOON;
    rig.terminal
        .holds("EURUSD.r", Timeframe::HOUR_1, bars(noon, HOUR, 6_500));
    let (venue, market) = (venue(&rig), symbol("EURUSD.r"));
    let newest = venue
        .fetch_candles(&CandleRequest::latest(&market, Timeframe::HOUR_1, 5_000))
        .unwrap();
    assert_eq!(newest.len(), 5_000);
    assert_eq!(newest.last().unwrap().open_time, noon);
    let page = |end| {
        venue
            .fetch_candles(&CandleRequest::between(
                &market,
                Timeframe::HOUR_1,
                0,
                end,
                1_000,
            ))
            .unwrap()
    };
    let older = page(newest[0].open_time);
    assert_eq!(older.len(), 1_000);
    assert_eq!(older.last().unwrap().open_time, newest[0].open_time - HOUR);
    let oldest = page(older[0].open_time);
    assert_eq!(oldest.len(), 500);
    // Where the history ends the page is empty.
    assert!(page(oldest[0].open_time).is_empty());
    assert_eq!(rig.terminal.asked.lock().unwrap().len(), 4);
}

#[test]
fn lane_d_an_older_trade_does_not_remove_a_complete_sparse_bucket() {
    let minute = HOUR / 60;
    let start = Rig::NOON;
    let four = Timeframe::parse("4m").unwrap();
    let eight = Timeframe::parse("8m").unwrap();
    let read = |older: bool, since| {
        let rig = Rig::new();
        // The only trade in [12:00, 12:08) was at 12:04.
        let mut history = bars(start + 20 * minute, 4 * minute, 5);
        if older {
            history.insert(0, bar(start - 4 * minute, 30.0));
        }
        rig.terminal.holds("EURUSD.r", four, history);
        venue(&rig)
            .fetch_candles(&CandleRequest::between(
                &symbol("EURUSD.r"),
                eight,
                since,
                start + 24 * minute,
                100,
            ))
            .unwrap()
    };
    let whole = read(false, start);
    assert_eq!(whole.len(), 3);
    assert_eq!(whole[0].open_time, start);
    assert_eq!(read(true, start), whole);
    // Beginning inside the bucket still discards the fragment.
    assert_eq!(read(true, start + 2 * minute), whole[1..]);
}

#[test]
fn a_length_the_terminal_lacks_is_folded_from_one_it_has() {
    let rig = Rig::new();
    let minute = HOUR / 60;
    let ninety = Timeframe::parse("8m").unwrap();
    // Four-minute bars are the coarsest that fill eight minutes.
    let four = Timeframe::parse("4m").unwrap();
    rig.terminal
        .holds("US500", four, bars(Rig::NOON + 4 * minute, 4 * minute, 100));
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::latest(&symbol("US500"), ninety, 3))
        .unwrap();
    assert_eq!(candles.len(), 3);
    assert_eq!(candles[2].open_time, Rig::NOON);
    assert_eq!(candles[2].volume, 2.0);
}

#[test]
fn a_complete_short_folded_range_keeps_its_oldest_candle() {
    let rig = Rig::new();
    let minute = HOUR / 60;
    let start = Rig::NOON;
    let four = Timeframe::parse("4m").unwrap();
    let eight = Timeframe::parse("8m").unwrap();
    // Complete short history whose first recorded bar starts mid-bucket at 12:04 (5 bars across 3 buckets).
    rig.terminal
        .holds("EURUSD.r", four, bars(start + 20 * minute, 4 * minute, 5));
    let candles = venue(&rig)
        .fetch_candles(&CandleRequest::between(
            &symbol("EURUSD.r"),
            eight,
            start,
            start + 24 * minute,
            100,
        ))
        .unwrap();
    assert_eq!(
        candles.len(),
        3,
        "oldest folded bucket was dropped: {candles:?}"
    );
    assert_eq!(candles[0].open_time, start);
}

#[test]
fn nothing_yet_is_a_download_and_a_closed_terminal_says_so() {
    let rig = Rig::new();
    let (venue, market) = (venue(&rig), symbol("AUDHUF"));
    let latest = CandleRequest::latest(&market, Timeframe::DAY_1, 100);
    assert_eq!(
        venue.fetch_candles(&latest).unwrap_err().kind,
        ErrorKind::Downloading
    );
    *rig.terminal.failure.lock().unwrap() = Some(Error::Busy);
    assert_eq!(
        venue.fetch_candles(&latest).unwrap_err().kind,
        ErrorKind::Downloading
    );
    *rig.terminal.failure.lock().unwrap() = Some(Error::Closed);
    assert_eq!(
        venue.fetch_candles(&latest).unwrap_err().kind,
        ErrorKind::TerminalClosed
    );
}

#[test]
fn a_glance_reads_only_what_is_watched() {
    let rig = Rig::new();
    rig.terminal
        .holds("XAUUSD", Timeframe::DAY_1, bars(Rig::NOON, 24 * HOUR, 5));
    let (venue, market) = (venue(&rig), symbol("XAUUSD"));
    let glance = CandleRequest::latest(&market, Timeframe::DAY_1, 5);
    assert_eq!(
        venue.kept_candles(&glance).unwrap_err().kind,
        ErrorKind::NoData
    );
    assert!(!venue.glances("XAUUSD"));
    assert!(rig.terminal.asked.lock().unwrap().is_empty());
    rig.terminal
        .watched
        .lock()
        .unwrap()
        .insert("XAUUSD".to_owned());
    assert!(venue.glances("XAUUSD"));
    assert_eq!(venue.kept_candles(&glance).unwrap().len(), 5);
}

#[test]
fn a_quote_is_the_last_tick_against_the_day_before() {
    let rig = Rig::new();
    let day = 24 * HOUR;
    // The broker's midnight is 22:00 UTC. The Friday and Monday bars are adjacent.
    let monday = Rig::NOON - 14 * HOUR;
    let friday = monday - 3 * day;
    let daily = |open, price| Kline {
        close_time: open + day - 1,
        ..bar(open, price)
    };
    let thu = daily(friday - day, 0.9);
    let fri = daily(friday, 1.0);
    let mon = daily(monday, 2.0);
    let history = |bars| rig.terminal.holds("EURUSD", Timeframe::DAY_1, bars);
    history(vec![fri.clone(), mon.clone()]);
    let read = |time_ms| {
        rig.terminal.ticks.lock().unwrap().insert(
            "EURUSD".to_owned(),
            Tick {
                price: 5.0,
                time_ms,
            },
        );
        let requests = [
            QuoteRequest::plain(DataSource::MetaTrader, "EURUSD"),
            QuoteRequest::plain(DataSource::MetaTrader, "GONE"),
        ];
        let outcome = venue(&rig)
            .fetch_quotes(Market::Spot, &requests)
            .unwrap()
            .outcome;
        assert_eq!(
            outcome.rejected.into_iter().collect::<Vec<_>>(),
            ["GONE".to_owned()]
        );
        outcome.quotes.get("EURUSD").cloned()
    };
    let quote = |at| read(at).unwrap();
    let live = quote(Rig::NOON);
    assert_eq!(live.price, 5.0);
    assert_eq!(live.previous_day_price, Some(1.0));
    assert!(!live.market_closed);
    assert!(quote(Rig::NOON - HOUR).market_closed);
    assert_eq!(quote(monday).previous_day_price, Some(1.0));
    assert_eq!(quote(fri.close_time).previous_day_price, None);

    // Even if Monday's bar has arrived, a Friday tick compares to Thursday.
    history(vec![thu.clone(), fri.clone(), mon]);
    assert_eq!(quote(friday + HOUR).previous_day_price, Some(0.9));

    // The first tick of Monday can precede the new daily bar.
    history(vec![thu, fri.clone()]);
    assert_eq!(quote(monday).previous_day_price, Some(1.0));
    history(vec![fri.clone()]);
    assert_eq!(quote(monday).previous_day_price, Some(1.0));
    assert_eq!(quote(fri.close_time).previous_day_price, None);
    assert_eq!(quote(friday - HOUR).previous_day_price, None);

    // A computer whose clock runs a little slow still shows the live price.
    let ahead = quote(Rig::NOON + 3_000);
    assert_eq!((ahead.price, ahead.previous_day_price), (5.0, Some(1.0)));
    assert!(!ahead.market_closed && !ahead.trade_time_unknown);

    // A broker clock an hour ahead keeps the price, without a time or a comparison day.
    assert!(read(i64::MIN).is_none());
    let wrong = quote(Rig::NOON + HOUR);
    assert_eq!((wrong.price, wrong.previous_day_price), (5.0, None));
    assert!(wrong.trade_time_unknown && wrong.timestamp_ms.is_none());
}

#[test]
fn a_symbol_is_found_by_its_name_or_its_description() {
    let rig = Rig::new();
    let listed = |name: &str, description: &str, path: &str, base: &str| TerminalSymbol {
        name: name.to_owned(),
        description: description.to_owned(),
        path: path.to_owned(),
        base: base.to_owned(),
        currency: "USD".to_owned(),
    };
    *rig.terminal.symbols.lock().unwrap() = vec![
        listed(
            "EURUSD.r",
            "Euro vs US Dollar",
            "Forex\\Majors\\EURUSD.r",
            "EUR",
        ),
        listed("#AAPL", "Apple Inc", "Stocks\\US\\#AAPL", "USD"),
    ];
    let find = |query| venue(&rig).search_tickers(query).unwrap().hits;
    let pair = &find("eurusd")[0];
    assert_eq!(pair.full_symbol, "EURUSD.r");
    assert_eq!(pair.symbol, "EURUSD.r");
    assert_eq!(pair.base.as_deref(), Some("EUR"));
    let share = &find("apple")[0];
    assert_eq!(share.full_symbol, "#AAPL");
    assert_eq!(share.company(), Some("Apple Inc"));
    assert_eq!(share.base, None);
    assert!(find("  ").is_empty());
}
