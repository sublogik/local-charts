//! The price each market's chart shows as the present one, published for the watchlist rows
//! (see [`crate::model::watchlist::chart_price`]): a row of a charted market reads it in whichever
//! window it is drawn, in place of its own quote's.

use super::super::*;
use crate::model::watchlist::chart_price::{self, ChartObservation};
use std::collections::HashMap;

impl Chart {
    /// The newest close of the chart's own market, however old. `None` while the candles drawn
    /// are another's.
    pub(in crate::workspace) fn market_close(&self) -> Option<f64> {
        let newest = self.candles.last().filter(|_| !self.borrowed_candles)?;
        Some(newest.close)
    }

    fn poll_ms(&self) -> i64 {
        self.refresh_cadence().as_millis() as i64
    }

    /// Whether the provider gave the candles too long ago to price anything, however recently
    /// they were handed over again from what is held.
    pub(in crate::workspace) fn candles_aged_out(&self, now_ms: i64) -> bool {
        self.provided_ms.is_some_and(|provided_ms| {
            chart_price::aged_out(
                (&self.symbol, self.source),
                provided_ms,
                self.poll_ms(),
                now_ms,
            )
        })
    }

    /// What this chart holds for the market's price: `None` while its bars may be late (a share's
    /// Alpaca bars on SIP, the days of a Yahoo future around a roll), another market's, or the
    /// chart's market is not one. A source that publishes no hours (biquote, a terminal) answers a
    /// shut market with its last bars, so its chart counts only while its quote says it trades. Whether it still is the present price is judged when it is
    /// read ([`ChartObservation::is_present`]).
    pub(in crate::workspace) fn observation(&self) -> Option<ChartObservation> {
        let timeframe = self.data_timeframe?;
        let current = self.said_open
            || self
                .source
                .bars_are_real_time(&self.symbol, timeframe, self.shown_session);
        if !self.is_market()
            || !current
            || self.series_gap_since_ms.is_some()
            || self.feed_taken()
            || self.stale_answer
            || self.own_series_stale
            || matches!(
                self.partial,
                Some(
                    crate::service::metatrader::Opening::Kept
                        | crate::service::metatrader::Opening::DaySession
                )
            )
        {
            return None;
        }
        Some(ChartObservation {
            price: self.market_close()?,
            provided_ms: self.provided_ms?,
            bar_close_ms: self.candles.last()?.close_time,
            poll_ms: self.poll_ms(),
            session: self.shown_session,
        })
    }
}

impl ChartWorkspace {
    /// Read only already acquired, native bars. A replay (including start selection)
    /// must never expose the unsliced live buffer through another surface.
    pub(crate) fn news_prices(&self, now: i64) -> Option<crate::model::news::Prices> {
        use crate::model::news::{Prices, Topic};
        use local_charts_market_core::market::ibkr_listing;
        if self.replay.is_bar_visible() || self.replay.is_engaged() {
            return None;
        }
        let chart = self.focused_market_chart()?;
        let timeframe = chart.data_timeframe?;
        if timeframe != self.timeframe()
            || !timeframe.is_intraday()
            // A folded bucket may start with a later trade when its first base
            // candle is missing. Its timestamp cannot verify a publication open.
            || !chart.venue_symbol().plan(timeframe)?.is_native()
            || chart.borrowed_candles
            || chart.error.is_some()
            || chart.series_gap_since_ms.is_some()
            || chart.chart.shows_taken()
            || chart.chart.shown_stale()
            || chart.candles_aged_out(now)
        {
            return None;
        }
        let instrument = Self::chart_instrument(chart);
        let topic = if chart.source == DataSource::Ibkr
            && let Some(contract) = ibkr_listing::parse(&chart.symbol)
        {
            Topic::Contract(contract.con_id, contract.ticker.into())
        } else {
            Topic::Us(
                crate::host::fundamentals::security(&instrument)?
                    .as_str()
                    .into(),
            )
        };
        let delay = chart
            .chart
            .shown_delay(&chart.symbol, chart.source)
            .max(chart.source.bars_delay(&chart.symbol, chart.shown_session));
        let delayed = delay.is_some()
            || self
                .quote_book
                .get(&instrument)
                .is_some_and(|q| q.delayed || q.delivery.is_some_and(|d| d.kind.is_delayed()));
        let delay_ms = i64::try_from(delay.unwrap_or_default().as_millis()).ok()?;
        let through = now
            .min(chart.provided_ms?)
            .min(chart.data_as_of_ms?)
            .checked_sub(delay_ms)?;
        Prices::new(
            instrument,
            topic,
            chart.candles.shared(),
            timeframe,
            through,
            now.checked_sub(delay_ms)?,
            delayed,
        )
    }

    /// Publishes what the charts hold, by instrument key, to the quote book every window's
    /// watchlist reads. Of several charts of one market, the one answered last.
    pub(in crate::workspace) fn publish_chart_prices(&self) {
        self.publish_chart_prices_at(crate::clock::now_ms());
    }

    fn publish_chart_prices_at(&self, now_ms: i64) {
        let mut observed: HashMap<String, ChartObservation> = HashMap::new();
        for chart in &self.charts {
            let Some(observation) = chart.observation() else {
                continue;
            };
            let held = observed
                .entry(chart.drawing_market())
                .or_insert(observation);
            if observation.provided_ms > held.provided_ms {
                *held = observation;
            }
        }
        self.quote_book.observe_charts(self.id, observed, now_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::watchlist::quote::Freshness;
    use crate::workspace::test_support::{candle, empty_workspace};

    // Monday 2026-12-07 14:41 UTC, 09:41 in New York.
    const NOW: i64 = 1_796_654_460_000;

    impl ChartWorkspace {
        pub(crate) fn set_news_test_delay(&mut self, delay: std::time::Duration) {
            self.charts[0].chart.set_feed_delay(Some(delay));
        }

        pub(crate) fn load_news_test_bars(&mut self, start: i64, now: i64) {
            let mut chart = Chart::blank(1, "ABC", DataSource::Yahoo);
            let mut first = candle(start, 102.);
            first.open = 100.;
            first.low = 100.;
            chart.candles = vec![
                first,
                candle(start + 60_000, 105.),
                candle(start + 120_000, 150.),
            ]
            .into();
            chart.last_data_ms = Some(now);
            chart.provided_ms = Some(now);
            chart.data_as_of_ms = Some(now);
            chart.data_timeframe = Some(Timeframe::MINUTE_1);
            self.charts = vec![chart];
            self.focused = Some(1);
        }
    }

    impl Chart {
        /// What a row reads of this chart at `now_ms`.
        fn present_price(&self, now_ms: i64) -> Option<ChartObservation> {
            self.observation()
                .filter(|observed| observed.is_present((&self.symbol, self.source), now_ms))
        }
    }

    #[test]
    fn news_never_moves_a_later_trade_back_to_publication_when_folding() {
        use crate::model::news::{
            Cursor, Headline, Provider, Snapshot, Source, State, StoryId, Topic,
        };
        use local_charts_market_core::VenueSymbol;
        let store = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
        let book = WatchlistQuoteBook::default();
        let interval = Timeframe::MINUTE_3;
        let mut w = ChartWorkspace::empty(
            1,
            interval,
            Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
            book.clone(),
            WatchlistQuoteCoordinator::offline(book),
            store,
        );
        let open = NOW - 11 * 60_000;
        let published = open + 3 * 60_000;
        let now = open + 6 * 60_000;
        w.load_news_test_bars(open, now);
        let plan = VenueSymbol::new(DataSource::Yahoo, "ABC")
            .plan(interval)
            .unwrap();
        assert_eq!(plan.base(), Timeframe::MINUTE_1);
        // The 09:33 minute is absent. The first available trade after the
        // headline is from 09:34. The chart stamps that bucket at 09:33.
        let folded = plan.fold(
            vec![
                candle(open, 99.),
                candle(published + 60_000, 110.),
                candle(published + 120_000, 112.),
                candle(now, 115.),
            ],
            false,
        );
        assert_eq!((folded[1].open_time, folded[1].open), (published, 110.));
        w.charts[0].candles = folded.into();
        w.charts[0].own_timeframe = Some(interval);
        w.charts[0].data_timeframe = Some(interval);
        let snapshot = Snapshot {
            state: State::Ready,
            providers: [Provider {
                source: Source::Finnhub,
                name: "Sample".into(),
            }]
            .into(),
            ..Default::default()
        };
        let row = Headline {
            cursor: Cursor {
                published: Some(published),
                row: 1,
            },
            key: StoryId::new(Source::Finnhub, "sample").unwrap(),
            title: "Test".into(),
            topics: [Topic::Us("ABC".into())].into(),
            read: false,
            link: None,
        };
        let prices = w.news_prices(now);
        assert!(
            prices
                .as_ref()
                .and_then(|p| p.reaction(&snapshot, &row))
                .is_none(),
            "the 09:34 trade cannot be the publication price at 09:33"
        );
    }

    #[test]
    fn news_ignores_replay_stale_foreign_and_transitional_bars() {
        let mut w = empty_workspace(1);
        let start = NOW - 120_000;
        w.load_news_test_bars(start, NOW);
        w.charts[0].own_timeframe = Some(Timeframe::MINUTE_1);
        assert!(w.news_prices(NOW).is_some());
        w.charts[0]
            .chart
            .set_feed_delay(Some(std::time::Duration::from_secs(60)));
        assert!(w.news_prices(NOW).unwrap().delayed);
        w.charts[0]
            .chart
            .set_feed_delay(Some(std::time::Duration::from_secs(900)));
        assert!(w.news_prices(NOW).is_none());
        w.charts[0].chart.set_feed_delay(None);
        w.charts[0].borrowed_candles = true;
        assert!(w.news_prices(NOW).is_none());
        w.charts[0].borrowed_candles = false;
        w.charts[0].chart.set_stale(true);
        assert!(w.news_prices(NOW).is_none());
        w.charts[0].chart.set_stale(false);
        w.charts[0].series_gap_since_ms = Some(start);
        assert!(w.news_prices(NOW).is_none());
        w.charts[0].series_gap_since_ms = None;
        w.charts[0].own_timeframe = Some(Timeframe::MINUTE_5);
        assert!(w.news_prices(NOW).is_none());
        w.charts[0].own_timeframe = Some(Timeframe::MINUTE_1);
        w.charts[0].symbol = "ABC.TO".into();
        assert!(w.news_prices(NOW).is_none());
        w.charts[0].symbol = "ABC".into();
        assert!(w.news_prices(NOW).is_some());
        w.toggle_replay();
        assert!(w.news_prices(NOW).is_none());
    }

    fn chart(id: u64, price: f64, provided_ms: i64) -> Chart {
        let mut chart = Chart::blank(id, "TSLA", DataSource::Yahoo);
        let mut newest = candle(NOW - 60_000, price);
        newest.close_time = NOW + 4 * 60_000 - 1;
        chart.candles = vec![newest].into();
        chart.last_data_ms = Some(provided_ms);
        chart.provided_ms = Some(provided_ms);
        chart.data_timeframe = Some(Timeframe::MINUTE_5);
        chart
    }

    #[test]
    fn a_market_is_priced_by_the_chart_answered_last() {
        let mut workspace = empty_workspace(1);
        workspace.charts = vec![chart(1, 361.0, NOW - 4_000), chart(2, 359.6, NOW - 1_000)];
        workspace.publish_chart_prices_at(NOW);
        let tsla = InstrumentId::new(DataSource::Yahoo, "TSLA");
        workspace
            .quote_book
            .apply([(tsla.key(), tsla_quote(361.42))].into_iter().collect());
        let row = workspace
            .quote_book
            .get_at_chart(&tsla, NOW)
            .expect("a quote");
        assert_eq!(row.last, Some(359.6));
    }

    /// A TSLA quote from the session the charts are in, whose change is from the previous close.
    fn tsla_quote(last: f64) -> crate::model::watchlist::quote::WatchlistQuote {
        use crate::model::watchlist::quote::{ChangeBasis, WatchlistQuote};
        WatchlistQuote {
            last: Some(last),
            change: Some(last - 410.65),
            change_basis: Some(ChangeBasis::PreviousClose),
            timestamp_ms: Some(NOW - 5_000),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        }
    }

    /// A tab that is not on screen stops updating and so stops saying what its charts hold: its
    /// last reading is not the price any more, and the row's own quote is newer. A tab that says
    /// so again is read again.
    #[test]
    fn a_workspace_that_stopped_publishing_prices_nothing() {
        let mut workspace = empty_workspace(1);
        workspace.charts = vec![chart(1, 359.6, NOW - 1_000)];
        let tsla = InstrumentId::new(DataSource::Yahoo, "TSLA");
        let book = workspace.quote_book.clone();
        book.apply([(tsla.key(), tsla_quote(361.42))].into_iter().collect());
        workspace.publish_chart_prices_at(NOW);
        let last = |at| book.get_at_chart(&tsla, at).expect("quote").last;
        assert_eq!(last(NOW + 2_000), Some(359.6));
        assert_eq!(last(NOW + 4_000), Some(361.42), "not seen for 4 s");
        workspace.publish_chart_prices_at(NOW + 4_000);
        assert_eq!(last(NOW + 4_000), Some(359.6));
    }

    /// A row in one window reads the chart of another: the charts publish to the book every
    /// window's watchlist reads, and a window whose chart is gone takes its price back.
    #[test]
    fn a_row_reads_a_chart_in_another_window() {
        let charting = {
            let mut workspace = empty_workspace(1);
            workspace.charts = vec![chart(1, 359.6, NOW - 1_000)];
            workspace
        };
        let watching = empty_workspace(2);
        // Both windows share one book, as the app gives them.
        let book = watching.quote_book.clone();
        let tsla = InstrumentId::new(DataSource::Yahoo, "TSLA");
        book.apply([(tsla.key(), tsla_quote(361.42))].into_iter().collect());

        assert_eq!(
            book.get_at_chart(&tsla, NOW).expect("quote").last,
            Some(361.42)
        );
        let mut charting = charting;
        charting.quote_book = book.clone();
        charting.publish_chart_prices_at(NOW);
        assert_eq!(
            book.get_at_chart(&tsla, NOW).expect("quote").last,
            Some(359.6)
        );
        charting.charts.clear();
        charting.publish_chart_prices_at(NOW);
        assert_eq!(
            book.get_at_chart(&tsla, NOW).expect("quote").last,
            Some(361.42)
        );
    }

    #[test]
    fn a_row_reads_its_charts_price_and_the_book_keeps_the_quote() {
        let mut workspace = empty_workspace(1);
        workspace.charts = vec![chart(1, 359.6, NOW - 1_000)];
        workspace.publish_chart_prices_at(NOW);
        let tsla = InstrumentId::new(DataSource::Yahoo, "TSLA");
        let other = InstrumentId::new(DataSource::Yahoo, "AAPL");
        let book = workspace.quote_book.clone();
        book.apply(
            [
                (tsla.key(), tsla_quote(361.42)),
                (other.key(), tsla_quote(200.0)),
            ]
            .into_iter()
            .collect(),
        );
        let row = book.get_at_chart(&tsla, NOW).expect("a quote");
        assert_eq!(row.last, Some(359.6));
        assert!((row.change.expect("a change") + 51.05).abs() < 1e-9);
        // Alerts and the MCP read the book, which a chart does not change; a market without a
        // chart reads its own quote.
        assert_eq!(book.get(&tsla), Some(tsla_quote(361.42)));
        assert_eq!(book.get_at_chart(&other, NOW), Some(tsla_quote(200.0)));
        let unquoted = InstrumentId::new(DataSource::Yahoo, "MSFT");
        assert_eq!(book.get_at_chart(&unquoted, NOW), None);
    }

    /// The sidebar as drawn: a charted market's row reads its chart, another's its own quote.
    #[test]
    fn a_drawn_row_agrees_with_the_chart_beside_it() {
        use crate::model::watchlist::WatchlistInstrument;
        use crate::model::watchlist::quote::{ChangeBasis, WatchlistQuote};
        use crate::ui::render_tests::Screen;
        use local_charts_market_core::lock::lock;

        let now = crate::clock::now_ms();
        let mut workspace = empty_workspace(1);
        let mut btc = Chart::blank(1, "BTCUSDT", DataSource::Binance);
        let mut newest = candle(now - 30_000, 61_234.5);
        newest.close_time = now + 30_000;
        btc.candles = vec![newest].into();
        btc.last_data_ms = Some(now);
        btc.provided_ms = Some(now);
        btc.data_timeframe = Some(Timeframe::MINUTE_1);
        workspace.charts = vec![btc];
        let quote = |last| WatchlistQuote {
            last: Some(last),
            change: Some(-500.0),
            change_basis: Some(ChangeBasis::Rolling24h),
            timestamp_ms: Some(now),
            freshness: Freshness::Live,
            ..WatchlistQuote::default()
        };
        let markets = [("BTCUSDT", 61_999.5), ("ETHUSDT", 1_898.25)];
        for (symbol, last) in markets {
            let id = InstrumentId::new(DataSource::Binance, symbol);
            workspace.quote_book.apply([(id.key(), quote(last))].into());
            let item = WatchlistInstrument::new(id, symbol, symbol);
            let list = lock(&workspace.watchlist).lists()[0].id;
            lock(&workspace.watchlist)
                .add_to_list(list, item)
                .expect("added");
        }
        workspace.watchlist_pane.set_visible(true);
        workspace.publish_chart_prices();

        let mut screen = Screen::new(egui::vec2(360.0, 420.0));
        let ctx = screen.ctx.clone();
        let mut output = None;
        for _ in 0..3 {
            output = Some(screen.run(Vec::new(), |ui| {
                workspace.show_watchlist_panel(ui, &ctx);
            }));
        }
        let output = output.expect("a frame");
        let words = Screen::words(&output);
        let shown = |price: &str| words.iter().any(|word| word.contains(price));
        assert!(shown("61,234"), "the chart's price: {words:?}");
        // Counted from the quote's reference, 62,499.5.
        assert!(shown("-1,265"), "the change is the price's: {words:?}");
        assert!(!shown("61,999"), "not the quote's: {words:?}");
        assert!(
            shown("1,898"),
            "a market without a chart keeps its quote: {words:?}"
        );
        screen.save("watchlist-follows-chart", output);
    }

    #[test]
    fn a_chart_that_is_not_of_the_present_prices_nothing() {
        let live = chart(1, 359.6, NOW - 1_000);
        assert!(live.present_price(NOW).is_some());

        let quiet = chart(1, 359.6, NOW - 60_000);
        assert_eq!(quiet.present_price(NOW), None, "stopped arriving");

        let mut over = chart(1, 359.6, NOW - 1_000);
        over.candles[0].close_time = NOW - 3_600_000;
        assert_eq!(over.present_price(NOW), None, "the last session's bar");

        // 16:30 in New York.
        let evening = NOW + 7 * 3_600_000 - 11 * 60_000;
        let mut shut = chart(1, 359.6, evening - 1_000);
        shut.candles[0].close_time = evening;
        assert_eq!(shut.present_price(evening), None, "the market is shut");

        let mut other = chart(1, 359.6, NOW - 1_000);
        other.borrowed_candles = true;
        assert_eq!(other.present_price(NOW), None, "another choice's candles");
        assert_eq!(other.market_close(), None);

        let mut late = chart(1, 359.6, NOW - 1_000);
        late.source = DataSource::Alpaca;
        late.data_timeframe = Some(Timeframe::DAY_1);
        assert_eq!(late.present_price(NOW), None, "bars published late");

        // A terminal answers a shut market with its last bars: its quote has to vouch for them.
        let mut terminal = chart(1, 3_605.0, NOW - 1_000);
        terminal.source = DataSource::MetaTrader;
        terminal.symbol = "XAUUSD".into();
        assert_eq!(terminal.present_price(NOW), None, "not said to be trading");
        terminal.said_open = true;
        assert!(terminal.present_price(NOW).is_some());
    }

    #[test]
    fn a_held_answer_is_as_old_as_when_the_provider_gave_it() {
        let mut held = chart(1, 359.6, NOW - 1_000);
        held.provided_ms = Some(NOW - 60_000);
        assert_eq!(held.present_price(NOW), None);
        assert!(held.candles_aged_out(NOW));
    }

    #[test]
    fn a_series_held_for_its_whole_window_does_not_lapse_before_the_next_poll() {
        // CoinGecko's answers are held for the two minutes its prices may be old.
        let mut coin = chart(1, 64_000.0, NOW - 125_000);
        coin.source = DataSource::CoinGecko;
        coin.symbol = "bitcoin".into();
        assert!(!coin.candles_aged_out(NOW));
        assert!(coin.present_price(NOW).is_some());
        coin.provided_ms = Some(NOW - 200_000);
        assert!(coin.candles_aged_out(NOW));
        assert_eq!(coin.present_price(NOW), None);
    }

    #[test]
    fn an_answer_of_before_the_open_prices_nothing_after_it() {
        // 09:30 in New York is eleven minutes before `NOW`.
        let open = NOW - 11 * 60_000;
        let mut week = chart(1, 359.6, open - 10_000);
        week.data_timeframe = Some(Timeframe::WEEK_1);
        week.candles[0].close_time = NOW + 3 * 86_400_000;
        assert_eq!(week.present_price(open + 10_000), None);
        // The same answer after the open is the present.
        week.provided_ms = Some(NOW - 1_000);
        assert!(week.present_price(NOW).is_some());
    }

    #[test]
    fn a_prediction_line_is_present_only_while_its_ask_is() {
        let mut line = chart(1, 0.79, NOW - 1_000);
        line.source = DataSource::Polymarket;
        line.data_timeframe = Some(Timeframe::HOUR_1);
        // Stamped with when the ask was read.
        line.candles[0].close_time = NOW - 1_000;
        assert!(line.present_price(NOW).is_some());
        // The ask failed: the line ends in the sample of twenty minutes ago.
        line.candles[0].close_time = NOW - 20 * 60_000;
        assert_eq!(line.present_price(NOW), None);
    }

    #[test]
    fn a_late_markets_filling_bar_is_its_present_one() {
        // Yahoo's gold is 10 minutes late: its minute bar closed 9 minutes ago by the clock.
        let mut gold = chart(1, 2_650.0, NOW - 1_000);
        gold.symbol = "GC=F".into();
        gold.data_timeframe = Some(Timeframe::MINUTE_1);
        gold.candles[0].close_time = NOW - 9 * 60_000;
        assert!(gold.present_price(NOW).is_some());
        gold.data_timeframe = Some(Timeframe::DAY_1);
        assert_eq!(gold.present_price(NOW), None, "may be the expiring month's");
    }
}
