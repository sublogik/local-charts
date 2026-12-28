//! The extended-hours price of the workspace's stock charts, from the watchlist quote book.

use super::super::*;
use crate::model::watchlist::quote::WatchlistQuote;
use local_charts_market_core::market::quote::{BrokerLevels, ExtendedQuote};
use local_charts_market_core::market::session::clock::{Hours, Phase};
use local_charts_market_core::market::session::{self, SessionMode};

/// The quote-demand owner of workspace `workspace_id`'s stock charts: clear of the sidebar's (the
/// tab id) and of the market states (`1 << 57`), the paper pricing (`1 << 60`), the symbol picker
/// (`1 << 61`) and the alert sheet (`1 << 62`).
pub(in crate::workspace) fn extended_quote_owner(workspace_id: u64) -> u64 {
    (1 << 58) + workspace_id
}

#[derive(Clone, Copy, Default)]
struct ChartPrices {
    extended: Option<ExtendedQuote>,
    levels: Option<BrokerLevels>,
}

impl ChartWorkspace {
    /// One leased market per symbol across all visible panes, including optional IBKR
    /// levels. The book shares the same demand with a watchlist showing that market.
    pub(in crate::workspace) fn sync_extended_quotes(&mut self) {
        let demand = self.apply_chart_quotes(crate::clock::now_ms());
        self.quote_coordinator
            .set_sidebar_demand(extended_quote_owner(self.id), demand, true);
    }

    fn apply_chart_quotes(&mut self, now_ms: i64) -> Vec<InstrumentId> {
        let phase = Hours::UsStock.phase(now_ms);
        let mut quotes: Vec<(InstrumentId, ChartPrices)> = Vec::new();
        if !self.replay.is_engaged() {
            for chart in &self.charts {
                let broker = chart.source == DataSource::Ibkr;
                let extended = phase != Phase::Open
                    && chart.shown_session.is_regular()
                    && chart.chart.wants_extended_quote();
                if !chart.is_market()
                    || (broker && phase == Phase::Closed)
                    || !(extended || (broker && chart.chart.wants_broker_levels()))
                    || !chart.source.has_extended_hours(&chart.symbol)
                    || quotes
                        .iter()
                        .any(|(id, _)| id.source == chart.source && id.symbol == chart.symbol)
                {
                    continue;
                }
                let id = InstrumentId::new(chart.source, chart.symbol.as_str());
                let prices = self
                    .quote_book
                    .get(&id)
                    .filter(|quote| quote.freshness.is_current())
                    .map(|quote| {
                        if broker {
                            self.ibkr_chart_prices(&id, &quote, phase, now_ms)
                        } else {
                            ChartPrices {
                                extended: quote.extended.filter(|ext| ext.holds_at(now_ms)),
                                levels: None,
                            }
                        }
                    })
                    .unwrap_or_default();
                quotes.push((id, prices));
            }
        }
        let shared = self.shared_timeframe;
        // Clear both outputs even when a pane just left the demand set (replay,
        // session switch, data refusal, or the last level switched off).
        for chart in &mut self.charts {
            let prices = quotes
                .iter()
                .find(|(id, _)| id.source == chart.source && id.symbol == chart.symbol)
                .map(|(_, prices)| *prices)
                .unwrap_or_default();
            let extended = prices
                .extended
                .filter(|_| chart.shown_session.is_regular() && chart.chart.wants_extended_quote());
            let levels = prices.levels.filter(|_| chart.chart.wants_broker_levels());
            chart.chart.set_extended_quote(extended);
            chart.chart.set_broker_levels(levels);
            chart.note_day_reference(prices.levels);
            let reference = chart.day_reference_at(shared, now_ms);
            chart.chart.set_day_reference(reference);
        }
        quotes.into_iter().map(|(id, _)| id).collect()
    }

    fn ibkr_chart_prices(
        &self,
        id: &InstrumentId,
        quote: &WatchlistQuote,
        phase: Phase,
        now_ms: i64,
    ) -> ChartPrices {
        let levels = quote.broker_levels_at(now_ms);
        let extended = if phase == Phase::Open || quote.delayed || quote.previous_close_only {
            None
        } else {
            quote.timestamp_ms.and_then(|at| {
                // An undated Close tick can still mean yesterday just after the bell.
                // Reuse a verified regular bar from any matching pane, never a forming
                // postmarket candle or another exchange's quote for the same ticker.
                let bar = self
                    .charts
                    .iter()
                    .filter(|chart| chart.source == id.source && chart.symbol == id.symbol)
                    .find_map(|chart| chart.confirmed_regular_close(now_ms));
                ExtendedQuote::ibkr_trade(
                    quote.last?,
                    at,
                    quote.delivery?,
                    levels.and_then(|l| l.previous_close),
                    bar,
                    now_ms,
                )
            })
        };
        ChartPrices { extended, levels }
    }
}

impl Chart {
    /// Keeps the close the program named while its day was certain: after that day's bell, and over
    /// the weekend, it still is what the day's change is counted from.
    fn note_day_reference(&mut self, levels: Option<BrokerLevels>) {
        if let Some((day, close)) = levels.and_then(|levels| levels.dated_previous_close()) {
            let market = InstrumentId::new(self.source, self.symbol.as_str());
            self.day_reference = Some((market, day, close));
        }
    }

    /// The reference the newest candle's change can be counted from at `now_ms`. A day's candle says
    /// which day it is of, and the card compares the two. A longer one does not say when its last
    /// price was made: that is of the reference's day from its opening bell until the next date
    /// begins to trade.
    fn day_reference_at(&self, shared: Timeframe, now_ms: i64) -> Option<(i64, f64)> {
        let (market, day, close) = self.day_reference.as_ref()?;
        if market.source != self.source || market.symbol != self.symbol {
            return None;
        }
        if self.timeframe_in(shared) != Timeframe::DAY_1 {
            let mut trading = SessionMode::ExtendedDays.grid().session_day(now_ms);
            while !session::is_trading_day(trading) {
                trading -= 1;
            }
            if trading != *day || self.data_as_of_ms? < session::open_ms(*day) {
                return None;
            }
        }
        Some((*day, *close))
    }

    fn confirmed_regular_close(&self, now_ms: i64) -> Option<(i64, f64)> {
        let end = session::traded_until(now_ms);
        if !self.shown_session.is_regular()
            || self.partial.is_some()
            || self.data_as_of_ms? < end
            || self.provided_ms? < end
        {
            return None;
        }
        let bar = self.candles.last()?;
        let tf = self.data_timeframe?;
        let covers_end = if tf == Timeframe::DAY_1 {
            session::bar_day(bar.open_time) == session::local_day(end)
        } else {
            tf.is_intraday()
                && session::is_trading(bar.open_time)
                && bar.open_time < end
                && bar.close_time.saturating_add(1) >= end
        };
        covers_end.then_some((end, self.market_close()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::watchlist::quote::Freshness;
    use crate::workspace::test_support::{candle, empty_workspace};
    use local_charts_market_core::market::quote::{ExtendedSession, MarketDataKind, QuoteDelivery};

    const DAY: i64 = 20_770; // 2026-11-13

    fn record(workspace: &mut ChartWorkspace, at: i64, kind: MarketDataKind) -> InstrumentId {
        let market = InstrumentId::new(DataSource::Ibkr, "AAPL");
        let delivery = QuoteDelivery {
            kind,
            received_at_ms: at,
        };
        let levels = BrokerLevels::new(Some(202.0), Some(202.5), Some(190.0), delivery);
        let quote = WatchlistQuote {
            last: Some(202.25),
            timestamp_ms: Some(at - 1_000),
            delivery: Some(delivery),
            delayed: kind.is_delayed(),
            broker_levels: levels.map(std::sync::Arc::new),
            freshness: if session::is_trading(at) {
                Freshness::Live
            } else {
                Freshness::MarketClosed
            },
            ..WatchlistQuote::default()
        };
        workspace
            .quote_book
            .apply([(market.key(), quote)].into_iter().collect());
        market
    }

    #[test]
    fn optional_levels_share_one_lease_and_clear_on_symbol_change_or_replay() {
        let mut workspace = empty_workspace(1);
        let at = session::open_ms(DAY) + 60_000;
        let market = record(&mut workspace, at, MarketDataKind::Realtime);
        workspace.charts = (1..=3)
            .map(|id| Chart::blank(id, "AAPL", DataSource::Ibkr))
            .collect();
        // Exercise demand without ever submitting it to the live coordinator.
        assert!(workspace.apply_chart_quotes(at).is_empty());
        workspace.charts[0]
            .chart
            .appearance_mut()
            .canvas
            .bid_ask_label = true;
        workspace.charts[1]
            .chart
            .appearance_mut()
            .canvas
            .previous_close_line = true;
        assert_eq!(workspace.apply_chart_quotes(at), [market]);
        assert_eq!(
            workspace.charts[0].chart.shown_broker_levels().unwrap().bid,
            Some(202.0)
        );
        assert_eq!(
            workspace.charts[1]
                .chart
                .shown_broker_levels()
                .unwrap()
                .previous_close,
            Some(190.0)
        );
        assert!(workspace.charts[2].chart.shown_broker_levels().is_none());
        workspace.charts[0].replace_market(&WatchlistInstrument::from_market(
            DataSource::Ibkr,
            "MSFT",
            "MSFT",
        ));
        assert!(workspace.charts[0].chart.shown_broker_levels().is_none());
        workspace
            .replay
            .start(at, "AAPL", vec![at, at + 60_000], None);
        assert!(workspace.apply_chart_quotes(at).is_empty());
        assert!(workspace.charts[1].chart.shown_broker_levels().is_none());
    }

    #[test]
    fn postmarket_uses_a_confirmed_regular_close_and_ignores_forming_extended_bars() {
        let mut workspace = empty_workspace(1);
        let close = session::close_ms(DAY);
        let at = close + 45_000;
        let market = record(&mut workspace, at, MarketDataKind::Realtime);
        let mut regular = Chart::blank(1, "AAPL", DataSource::Ibkr);
        regular.candles.push(candle(close - 60_000, 200.0));
        regular.note_live_arrival(Timeframe::MINUTE_1, close - 1);
        let mut extended = Chart::blank(2, "AAPL", DataSource::Ibkr);
        extended.shown_session = SessionMode::Extended;
        extended.candles.push(candle(close, 202.1));
        extended.note_live_arrival(Timeframe::MINUTE_1, at);
        extended.chart.appearance_mut().canvas.bid_ask_line = true;
        workspace.charts = vec![regular, extended];
        assert_eq!(workspace.apply_chart_quotes(at), [market.clone()]);
        assert!(workspace.charts[0].chart.shown_extended_quote().is_none());
        // A day that holds the extended hours closes at 20:00: it confirms no regular close.
        let mut days = Chart::blank(3, "AAPL", DataSource::Ibkr);
        days.candles.push(candle(DAY * 86_400_000, 202.1));
        days.note_live_arrival(Timeframe::DAY_1, close + 1);
        assert_eq!(days.confirmed_regular_close(at), Some((close, 202.1)));
        days.shown_session = SessionMode::ExtendedDays;
        assert_eq!(days.confirmed_regular_close(at), None);
        workspace.charts[0].note_live_arrival(Timeframe::MINUTE_1, close + 1);
        assert_eq!(workspace.apply_chart_quotes(at), [market]);
        let post = workspace.charts[0].chart.shown_extended_quote().unwrap();
        assert_eq!(post.session, ExtendedSession::Post);
        assert_eq!((post.price, post.regular_close), (202.25, 200.0));
        assert!(workspace.charts[1].chart.shown_extended_quote().is_none());
        assert!(workspace.charts[1].chart.shown_broker_levels().is_some());
        workspace.apply_chart_quotes(at + 60_001);
        assert!(workspace.charts[0].chart.shown_extended_quote().is_none());
        assert!(workspace.charts[1].chart.shown_broker_levels().is_none());
        record(&mut workspace, at, MarketDataKind::Delayed);
        workspace.apply_chart_quotes(at);
        assert!(workspace.charts[0].chart.shown_extended_quote().is_none());
        assert!(
            workspace.charts[1]
                .chart
                .shown_broker_levels()
                .unwrap()
                .delivery
                .kind
                .is_delayed()
        );
        record(&mut workspace, at, MarketDataKind::Realtime);
        workspace.apply_chart_quotes(at);
        workspace.charts[0].replace_market(&WatchlistInstrument::from_market(
            DataSource::Ibkr,
            "MSFT",
            "MSFT",
        ));
        assert!(workspace.charts[0].chart.shown_extended_quote().is_none());
    }

    /// The program's close has no date. Taken before a day's bell it is the session's before; it
    /// goes on being that day's reference, and never the next one's.
    #[test]
    fn a_days_reference_is_the_close_named_before_its_bell() {
        let mut workspace = empty_workspace(1);
        for (id, timeframe) in [(1, Timeframe::DAY_1), (2, Timeframe::WEEK_1)] {
            let mut chart = Chart::blank(id, "AAPL", DataSource::Ibkr);
            chart.shown_session = SessionMode::ExtendedDays;
            chart.chart.set_session(SessionMode::ExtendedDays);
            chart.own_timeframe = Some(timeframe);
            chart.chart.appearance_mut().canvas.status_line.day_change = true;
            workspace.charts.push(chart);
        }
        let mut references = |at: i64, quoted: bool| {
            if quoted {
                record(&mut workspace, at, MarketDataKind::Realtime);
            }
            for chart in &mut workspace.charts {
                chart.data_as_of_ms = Some(at);
            }
            let _ = workspace.apply_chart_quotes(at);
            [0, 1].map(|chart| {
                let chart = &workspace.charts[chart];
                chart.day_reference_at(Timeframe::DAY_1, at)
            })
        };
        let hour = 3_600_000;
        let (open, close) = (session::open_ms(DAY), session::close_ms(DAY));
        let friday = Some((DAY, 190.0));
        // A first look after the bell: the close may be Friday's own.
        assert_eq!(references(close + 60_000, true), [None, None]);
        // Before the market opens a week's last price can still be Thursday's.
        assert_eq!(references(open - hour, true), [friday, None]);
        assert_eq!(references(open + hour, true), [friday, friday]);
        // After the bell, on Saturday, and once Monday has begun on Sunday at 21:00.
        assert_eq!(references(close + hour, true), [friday, friday]);
        assert_eq!(references(close + 24 * hour, false), [friday, friday]);
        assert_eq!(references(close + 54 * hour, false), [friday, None]);
        // Another market has its own.
        workspace.charts[0].symbol = "MSFT".to_owned();
        assert_eq!(
            workspace.charts[0].day_reference_at(Timeframe::DAY_1, close),
            None
        );
    }

    #[test]
    fn suppressing_both_extended_controls_releases_demand_and_replay_clears_the_quote() {
        let mut workspace = empty_workspace(1);
        let at = session::open_ms(DAY) - 10_000;
        let market = record(&mut workspace, at, MarketDataKind::Realtime);
        workspace
            .charts
            .push(Chart::blank(1, "AAPL", DataSource::Ibkr));
        assert_eq!(workspace.apply_chart_quotes(at), [market]);
        assert_eq!(
            workspace.charts[0]
                .chart
                .shown_extended_quote()
                .unwrap()
                .session,
            ExtendedSession::Pre
        );
        let canvas = &mut workspace.charts[0].chart.appearance_mut().canvas;
        canvas.extended_price_label = false;
        canvas.extended_price_line = false;
        assert!(workspace.apply_chart_quotes(at).is_empty());
        assert!(workspace.charts[0].chart.shown_extended_quote().is_none());
        workspace.charts[0]
            .chart
            .appearance_mut()
            .canvas
            .extended_price_line = true;
        workspace.apply_chart_quotes(at);
        assert!(workspace.charts[0].chart.shown_extended_quote().is_some());
        workspace
            .replay
            .start(at, "AAPL", vec![at, at + 60_000], None);
        assert!(workspace.apply_chart_quotes(at).is_empty());
        assert!(workspace.charts[0].chart.shown_extended_quote().is_none());
    }
}
