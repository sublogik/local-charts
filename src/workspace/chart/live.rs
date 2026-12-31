//! Keeping the charts' candles current: fetches, and the live candle feeds, one per streamed
//! source on the workspace, folding its candles into the charts.

use crate::service;
use crate::service::chart_series::Reload;
use crate::service::live::LiveFeed;
use crate::service::live::trades::{self, Want, Wants};
use crate::workspace::ChartWorkspace;
use crate::workspace::chart::Chart;
use eframe::egui;
use local_charts_market_core::market;
use local_charts_market_core::market::ibkr_listing;
use local_charts_market_core::market::live::LiveMark;
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, InstrumentId, Kline, Listing, Timeframe, VenueSymbol};
use std::collections::HashMap;
use std::time::Instant;

impl Chart {
    /// A refresh preserves the viewport, drawings, indicators, replay cut
    /// and older candles. A replaced reply must never make this view fresh.
    fn request_reload(&mut self, reload: Reload) {
        if !self.is_market() {
            return;
        }
        self.inbox = None;
        self.older_inbox = None;
        self.older.abandoned();
        self.fetch_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.loading = false;
        self.reload = Some(reload);
    }

    pub(super) fn observe_ibkr(&mut self, link: service::ibkr::ChartLink, now_ms: i64) {
        if !self.is_market() || !self.source.draws_on(DataSource::Ibkr, &self.symbol) {
            return;
        }
        self.link_seen(link.up);
        if link.offline {
            self.series_gap_since_ms.get_or_insert(now_ms);
        } else if let Some(since) = link.restored
            && self.last_fetch < since
        {
            if !matches!(self.reload, Some(Reload::Manual(_))) {
                let now = Instant::now();
                self.answer_lost(now);
                self.timing.restart(now);
                self.request_reload(Reload::Restored(since));
            }
            // No cached price or delayed pre-reconnect answer can bridge
            // an alert gap. Only a fresh response may do so.
            self.series_gap_since_ms
                .get_or_insert(now_ms.saturating_sub(1));
            self.provided_ms = None;
            self.forget_live();
        }
    }
}

impl ChartWorkspace {
    pub(in crate::workspace) fn reload_charts(&mut self, ctx: &egui::Context) {
        let library = if cfg!(test) {
            None
        } else {
            crate::store::scripts::ScriptStore::default_location()
        };
        self.reload_charts_from(ctx, library);
    }

    fn reload_charts_from(
        &mut self,
        ctx: &egui::Context,
        library: Option<crate::store::scripts::ScriptStore>,
    ) {
        if !self.charts.iter().any(Chart::is_market) {
            return;
        }
        let reload = Reload::Manual(Instant::now());
        for chart in &mut self.charts {
            chart.request_reload(reload);
            chart.retry_asked();
            if chart.takes_indicators() {
                chart.chart.refresh_indicators();
            }
        }
        if let Some(store) = library {
            self.reload_attached_scripts(ctx, store);
        }
        self.overlay_hub.reload(reload);
        self.say(crate::i18n::tr!("Reloading charts in this tab…"), false);
        ctx.request_repaint();
    }

    /// Brings the charts' data up to date: takes finished fetches, starts the ones due and reads
    /// the live feeds. Needs no window, so it serves a tab that is drawn and one that is only
    /// watched (a script alert on a tab that is not on screen).
    pub fn update_market_data(&mut self, ctx: &egui::Context) {
        self.poll_script_reload();
        let shared = self.shared_timeframe;
        let now_ms = crate::clock::now_ms();
        let needs_ibkr = self.charts.iter().any(|chart| {
            !chart.resting
                && chart.is_market()
                && chart.source.draws_on(DataSource::Ibkr, &chart.symbol)
        });
        let ibkr = if needs_ibkr || self.overlay_hub.shows_ibkr() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
            self.focus_ibkr();
            service::ibkr::chart_link(|| ctx.into())
        } else {
            service::ibkr::ChartLink::default()
        };
        if let Some(since) = ibkr.restored
            && !ibkr.offline
        {
            self.overlay_hub.reload(Reload::Restored(since));
        }
        let [intraday, days] = [Timeframe::HOUR_1, Timeframe::DAY_1]
            .map(|timeframe| self.has_multiple_session_charts(timeframe));
        for chart in self.charts.iter_mut().filter(|chart| !chart.resting) {
            let timeframe = chart.timeframe_in(shared);
            chart
                .chart
                .set_multiple_sessions(if timeframe.is_intraday() {
                    intraday
                } else {
                    days
                });
            chart
                .chart
                .set_dividends_requested(chart.adjustment.requested);
            chart.observe_ibkr(ibkr, now_ms);
            chart.receive_fetch(timeframe);
            chart.mark_stale(now_ms);
            chart.receive_older(timeframe);
            let cut = self.replay.cut_for(chart, shared);
            chart.request_older(timeframe, cut, ctx);
            if chart.refresh_due() {
                chart.fetch(timeframe, ctx);
            }
        }
        self.tick_link_probation(ctx);
        self.tick_overlays(ctx);
        self.update_live_feeds(ctx);
        self.update_trade_feeds(ctx);
        self.live_viewport = Some(ctx.viewport_id());
        self.apply_trades();
        self.follow_gateway_prices(ctx);
        let now = Instant::now();
        for chart in &mut self.charts {
            let timeframe = chart.timeframe_in(shared);
            if !chart.resting {
                chart.update_adjustment(timeframe, self.replay.is_active(), ctx);
            }
            chart.publish_series(timeframe, now);
        }
        self.publish_chart_prices();
    }

    /// IBKR Desktop answers one request after the other, so the chart worked with goes first.
    fn focus_ibkr(&self) {
        let focused = self.resolved_focused_id();
        if let Some(chart) = self.charts.iter().find(|chart| {
            !chart.resting && Some(chart.id) == focused && chart.source == DataSource::Ibkr
        }) {
            service::ibkr::focus(
                InstrumentId::new(chart.source, chart.symbol.as_str())
                    .venue_symbol()
                    .as_str(),
            );
        }
    }

    fn update_live_feeds(&mut self, ctx: &egui::Context) {
        for listing in service::candle_stream_listings() {
            let active = self.live_feeds.keys().any(|(of, _)| *of == listing)
                || self
                    .charts
                    .iter()
                    .any(|c| c.is_market() && !c.resting && c.source == listing.source)
                || self.overlay_hub.streamed(listing).next().is_some();
            if active {
                self.update_listing_feeds(listing, ctx);
            }
        }
    }

    /// One feed per candle length the charts of `listing` are served from: the streams are of
    /// the length the source serves a timeframe from (one-minute klines for a 22-minute chart,
    /// monthly ones for a quarter), and a timeframe it cannot reach has none.
    fn update_listing_feeds(&mut self, listing: Listing, ctx: &egui::Context) {
        let wanted = self.wanted_feeds(listing);
        self.live_feeds.retain(|(of, base), _| {
            *of != listing || wanted.iter().any(|(wanted, _)| wanted == base)
        });
        for (base, symbols) in wanted {
            let key = (listing, base);
            let current = self
                .live_feeds
                .get(&key)
                .is_some_and(|feed| feed.signature().0 == symbols);
            if !current {
                // The new feed is asked for before the old one is dropped: the markets they
                // share keep their sockets, so they see no gap.
                let feed = service::for_source(listing.source)
                    .candle_stream()
                    .and_then(|stream| {
                        LiveFeed::connect(stream, listing, symbols, base, ctx.into())
                    });
                match feed {
                    Some(feed) => {
                        self.live_feeds.insert(key, feed);
                    }
                    None => {
                        self.live_feeds.remove(&key);
                    }
                }
            }

            if self.live_viewport != Some(ctx.viewport_id())
                && let Some(feed) = self.live_feeds.get(&key)
            {
                feed.set_notify(ctx.into());
            }
            let (updates, partial, gaps) = self
                .live_feeds
                .get(&key)
                .map(|feed| (feed.inbox.drain(), feed.partial, feed.take_gaps()))
                .unwrap_or_default();
            if !gaps.is_empty() {
                let shared = self.shared_timeframe;
                for chart in &mut self.charts {
                    if chart.source != listing.source {
                        continue;
                    }
                    let symbol = chart.venue_symbol();
                    if symbol.listing() == listing
                        && gaps.contains(&listing.source.id_key(symbol.as_str()))
                        && symbol
                            .plan(chart.timeframe_in(shared))
                            .is_some_and(|plan| plan.base() == base)
                    {
                        chart.series_gap_since_ms = Some(crate::clock::now_ms());
                    }
                }
            }
            let now = Instant::now();
            for (symbol, kline) in updates {
                if partial {
                    self.overlay_hub.extend_live(listing, base, &symbol, &kline);
                    self.extend_live(listing, base, &symbol, &kline);
                } else {
                    self.overlay_hub
                        .apply_live(listing, base, &symbol, &kline, now);
                    self.apply_live_kline(listing, base, &symbol, kline, now);
                }
            }
        }
    }

    /// The candle lengths to stream for `listing`, each with its markets: the charts' own and
    /// the markets compared on them, once however many charts and overlays name them, and none
    /// the source lists no market for.
    fn wanted_feeds(&self, listing: Listing) -> Vec<(Timeframe, Vec<VenueSymbol>)> {
        let source = listing.source;
        let charts = self
            .charts
            .iter()
            .filter(|chart| {
                chart.is_market()
                    && !chart.resting
                    && chart.source == source
                    && !chart.is_unlisted()
            })
            .filter_map(|chart| {
                let symbol = chart.venue_symbol();
                (symbol.listing() == listing && source.streams_symbol(symbol.as_str()))
                    .then(|| (chart.timeframe_in(self.shared_timeframe), symbol))
            });
        let mut wanted: Vec<(Timeframe, Vec<VenueSymbol>)> = Vec::new();
        let overlays = self
            .overlay_hub
            .streamed(listing)
            .filter(|(_, symbol)| source.streams_symbol(symbol.as_str()));
        for (timeframe, symbol) in charts.chain(overlays) {
            // One listing can carry both US session bars and UTC bars.
            let Some(base) = symbol.plan(timeframe).map(|plan| plan.base()) else {
                continue;
            };
            let index = wanted
                .iter()
                .position(|(of, _)| *of == base)
                .unwrap_or_else(|| {
                    wanted.push((base, Vec::new()));
                    wanted.len() - 1
                });
            let symbols = &mut wanted[index].1;
            if !symbols.contains(&symbol) {
                symbols.push(symbol);
            }
        }
        wanted
    }

    /// The charts of `symbol` on the listing's source whose timeframe is served from `base`
    /// candles, whatever else they show. A chart's symbol may be spelled any way the source
    /// takes (`BTC`, `btc/usdt`): the feed names the market as the source does, so they are
    /// compared by their venue ids.
    fn streamed_charts<'a>(
        charts: &'a mut [Chart],
        shared: Timeframe,
        listing: Listing,
        base: Timeframe,
        symbol: &'a str,
    ) -> impl Iterator<Item = &'a mut Chart> {
        let source = listing.source;
        charts.iter_mut().filter(move |chart| {
            if chart.resting || chart.source != source {
                return false;
            }
            let market = chart.venue_symbol();
            market.listing() == listing
                && source.same_id(market.as_str(), symbol)
                && market
                    .plan(chart.timeframe_in(shared))
                    .is_some_and(|plan| plan.base() == base)
        })
    }

    /// What a price socket saw of a bar extends the charts' forming candle. No [`LiveMark`]: the
    /// next refresh knows the candle better and replaces it.
    fn extend_live(&mut self, listing: Listing, base: Timeframe, symbol: &str, seen: &Kline) {
        let shared = self.shared_timeframe;
        for chart in Self::streamed_charts(&mut self.charts, shared, listing, base, symbol) {
            let timeframe = chart.timeframe_in(shared);
            let grid = chart.grid();
            if market::live::extend_live(grid, timeframe, &mut chart.candles, seen).is_some() {
                chart.bump_candles_revision();
                chart.note_live_arrival(timeframe, crate::clock::now_ms());
            }
        }
    }

    fn apply_live_kline(
        &mut self,
        listing: Listing,
        base: Timeframe,
        symbol: &str,
        kline: Kline,
        now: Instant,
    ) {
        let shared = self.shared_timeframe;
        for chart in Self::streamed_charts(&mut self.charts, shared, listing, base, symbol) {
            let timeframe = chart.timeframe_in(shared);
            if let Some(open_time) = chart.live_fold.apply(
                chart.grid(),
                timeframe,
                base,
                &mut chart.candles,
                kline.clone(),
            ) {
                chart.live = Some(LiveMark::new(open_time, now));
                chart.bump_candles_revision();
                chart.note_live_arrival(timeframe, crate::clock::now_ms());
            }
        }
    }

    /// Says which markets the charts want trades of: each source's shared trade socket
    /// (`service::live::trades`) carries the union of every open chart's and every watchlist's, and
    /// ends with its last reader. The focused chart is wanted before the others, as a plan that
    /// carries few symbols cuts the last first. Called on every frame the workspace is drawn, and
    /// only then: `TradeFeed::want` notes each call, and a workspace that stops calling it (a tab
    /// that is not shown) has its charts ranked after those of the tabs that are.
    fn update_trade_feeds(&mut self, ctx: &egui::Context) {
        let shared = self.shared_timeframe;
        let focused = self.resolved_focused_id();
        let mut wants: HashMap<DataSource, Wants> = HashMap::new();
        for chart in self
            .charts
            .iter()
            .filter(|chart| !chart.resting && chart.follows_trades(shared))
        {
            let want = if Some(chart.id) == focused {
                Want::FocusedChart
            } else {
                Want::Chart
            };
            wants.entry(chart.source).or_default().push((
                want,
                InstrumentId::new(chart.source, chart.symbol.as_str()).venue_symbol(),
            ));
        }
        self.trade_feeds
            .retain(|source, _| wants.contains_key(source));
        for (source, wants) in wants {
            if !self.trade_feeds.contains_key(&source)
                && let Some(feed) = trades::feed(source, ctx.into())
            {
                self.trade_feeds.insert(source, feed);
            }
            if let Some(feed) = self.trade_feeds.get(&source) {
                if self.live_viewport != Some(ctx.viewport_id()) {
                    feed.set_notify(ctx.into());
                }
                feed.want(wants);
            }
        }
    }

    /// Moves the forming candle of each Interactive Brokers chart with the Gateway's live price: its
    /// bars are updated every five seconds, and a continuous future's only when asked for again.
    fn follow_gateway_prices(&mut self, ctx: &egui::Context) {
        let (shared, reader, now_ms) = (self.shared_timeframe, self.id, crate::clock::now_ms());
        for chart in &mut self.charts {
            if chart.source != DataSource::Ibkr
                || !chart.is_market()
                || chart.resting
                || chart.is_unlisted()
            {
                continue;
            }
            let market = InstrumentId::new(chart.source, chart.symbol.as_str()).venue_symbol();
            let feed = service::ibkr::live_feed(market.as_str(), reader, || ctx.into());
            let timeframe = chart.timeframe_in(shared);
            chart.follow_gateway(market.as_str(), timeframe, feed, now_ms);
        }
    }

    /// Extends the forming candle of each chart from the trades of its market, where the bar is one
    /// the venue gives in real time: a stock's IEX bar inside its regular session, never Alpaca's
    /// days, extended hours or options, whose SIP bars are delayed on a Basic account and stay
    /// with the poll. A market whose connection broke may have missed trades, so its chart is
    /// fetched again before its candles are trusted.
    fn apply_trades(&mut self) {
        let shared = self.shared_timeframe;
        let now_ms = crate::clock::now_ms();
        for (source, feed) in &self.trade_feeds {
            let source = *source;
            let gaps = feed.take_gaps();
            if !gaps.is_empty() {
                for chart in &mut self.charts {
                    if chart.source == source
                        && chart.follows_trades(shared)
                        && gaps.contains(&source.id_key(chart.symbol.as_str()))
                    {
                        chart.series_gap_since_ms = Some(now_ms);
                    }
                }
            }
            for trade in feed.drain() {
                let Some(at_ms) = trade.quote.timestamp_ms else {
                    continue;
                };
                let price = trade.quote.price;
                if !price.is_finite() || price <= 0.0 {
                    continue;
                }
                let seen = Kline {
                    open_time: at_ms,
                    close_time: at_ms,
                    open: price,
                    high: price,
                    low: price,
                    close: price,
                    volume: 0.0,
                };
                for chart in &mut self.charts {
                    if chart.source != source
                        || !chart.follows_trades(shared)
                        || !source.same_id(
                            &InstrumentId::new(source, chart.symbol.as_str()).canonical_symbol(),
                            &trade.product_id,
                        )
                    {
                        continue;
                    }
                    // A trade older than the newest drawn would roll the candle back, and so would
                    // one the fetch now out was begun after: its answer holds the trade. A trade
                    // of the same millisecond as the last is another trade (IEX stamps are cut
                    // to the millisecond, and each trade is handed over once), so it counts.
                    if chart.last_trade_ms.is_some_and(|drawn| at_ms < drawn)
                        || at_ms <= chart.fetch_began_ms
                    {
                        continue;
                    }
                    chart.last_trade_ms = Some(at_ms);
                    let timeframe = chart.timeframe_in(shared);
                    if market::live::extend_live(chart.grid(), timeframe, &mut chart.candles, &seen)
                        .is_some()
                    {
                        chart.bump_candles_revision();
                        chart.note_arrival(timeframe, now_ms);
                    }
                }
            }
        }
    }
}

/// How long a live price is drawn over what a refresh brings. The bars trail it by some seconds,
/// so each refresh would step the candle back; after this they have had time to hold it too.
const GATEWAY_PRICE_HOLDS_MS: i64 = 10_000;
/// The same for a continuous future, whose bars are an answer that can be reused for 30 s.
const CONTINUOUS_PRICE_HOLDS_MS: i64 = 40_000;

/// Whether a trade at `at_ms` belongs to a candle of `timeframe` of the Gateway's `market` on a
/// chart that shows `shown`. A stock's candles of a day and longer hold its regular session alone,
/// or all of the exchanges' hours where the chart asks for those, and the live line also brings the
/// trades around them; a shorter candle's own grid leaves those out.
fn counts_in_candle(market: &str, timeframe: Timeframe, shown: SessionMode, at_ms: i64) -> bool {
    use local_charts_market_core::market::bucket::Grid;
    if shown == SessionMode::ExtendedDays {
        return shown.grid().is_trading(at_ms);
    }
    let regular = match ibkr_listing::parse(market).map(|listing| listing.grid()) {
        None | Some(Grid::CboeFull) => Grid::UsEquities,
        Some(grid) => grid,
    };
    timeframe.is_intraday() || !regular.is_us_session() || regular.is_trading(at_ms)
}

impl Chart {
    pub(super) fn follow_gateway(
        &mut self,
        market: &str,
        timeframe: Timeframe,
        feed: service::ibkr::LiveFeed,
        now_ms: i64,
    ) {
        self.show_feed_marks(market, feed.delayed, feed.taken, Instant::now());
        if self.series_gap_since_ms.is_some()
            || matches!(
                self.partial,
                Some(
                    crate::service::metatrader::Opening::Kept
                        | crate::service::metatrader::Opening::DaySession
                )
            )
        {
            return;
        }
        let continuous = ibkr_listing::parse(market)
            .is_some_and(|listing| listing.kind == ibkr_listing::Kind::ContinuousFuture);
        let holds = if continuous {
            CONTINUOUS_PRICE_HOLDS_MS
        } else {
            GATEWAY_PRICE_HOLDS_MS
        };
        let Some(live) = feed.price.filter(|live| {
            self.data_timeframe == Some(timeframe)
                && !(!timeframe.is_intraday() && self.shown_close_basis.is_settlement())
                && (0..holds).contains(&now_ms.saturating_sub(live.at_ms))
                && counts_in_candle(market, timeframe, self.shown_session, live.at_ms)
        }) else {
            return;
        };
        let Some(open_ms) = self.candles.last().map(|candle| candle.open_time) else {
            return;
        };
        let at_ms = self.grid().candle_time_ms(live.at_ms);
        // A wick the prices drew stays when the refresh that comes next does not hold it yet.
        let same_bar = self.grid().bucket_start_ms(timeframe, at_ms)
            == self.grid().bucket_start_ms(timeframe, open_ms);
        let (high, low) = match self.gateway_range {
            Some((of, high, low)) if of == open_ms => (high.max(live.price), low.min(live.price)),
            _ => (live.price, live.price),
        };
        if same_bar {
            self.gateway_range = Some((open_ms, high, low));
        }
        let seen = Kline {
            open_time: live.at_ms,
            close_time: live.at_ms,
            open: live.price,
            high,
            low,
            close: live.price,
            volume: 0.0,
        };
        if market::live::extend_live(self.grid(), timeframe, &mut self.candles, &seen).is_some() {
            self.bump_candles_revision();
            self.note_live_arrival(timeframe, now_ms);
        }
    }

    /// Whether this chart takes its forming candle from its market's trades on a shared socket: a
    /// stock whose bar is real time at its length (never an option, whose own quotes carry the
    /// delay, nor a crypto source, which has a socket or poll of its own), on a source that has
    /// such a socket and no candle stream to prefer.
    fn follows_trades(&self, shared: Timeframe) -> bool {
        if !self.is_market() || self.is_unlisted() || !self.source.is_stock(&self.symbol) {
            return false;
        }
        let timeframe = self.timeframe_in(shared);
        timeframe.is_intraday()
            && self
                .source
                .bars_are_real_time(&self.symbol, timeframe, self.shown_session)
            && !service::streams_candles(
                InstrumentId::new(self.source, self.symbol.as_str()).listing(),
            )
            && service::streams_trades(self.source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::chart::Chart;
    use crate::workspace::test_support::{candle, empty_workspace};
    use local_charts_market::error::{ErrorKind, ProviderError};
    use local_charts_market::venue::streams::StreamTick;
    use local_charts_market_core::market::quote::SourceQuote;

    #[test]
    fn a_covered_chart_yields_its_series_to_an_alert_until_it_returns() {
        use crate::model::panel::PanelKind;
        use crate::service::chart_series::Reader;

        let mut workspace = empty_workspace(1);
        let ctx = egui::Context::default();
        let tf = Timeframe::MINUTE_1;
        workspace.shared_timeframe = tf;
        let id = workspace.fresh_id();
        // No socket or network job. A pending answer and an exhausted history
        // keep both fetch paths idle when the chart comes back to the front.
        let mut chart = Chart::blank(id, "ZZCOVERED", DataSource::Yahoo);
        chart.candles = vec![candle(1_797_435_000_000, 42.0)].into();
        chart.data_timeframe = Some(tf);
        chart.older.arrived(0);
        let (_pending, inbox) = std::sync::mpsc::channel();
        chart.inbox = Some(inbox);
        let mut alert = Reader::new(&chart.venue_symbol(), tf);
        let shown = Instant::now() - std::time::Duration::from_secs(30);
        chart.publish_series(tf, shown);
        assert_eq!(alert.chart(shown).unwrap().snapshot.bars[0].close, 42.0);
        workspace.charts.push(chart);
        workspace.place_in_grid(id);

        workspace.stack_panel(id, PanelKind::Performance, &ctx);
        assert!(workspace.is_behind(id));
        assert!(
            alert.chart(Instant::now()).is_none(),
            "the old lease expired"
        );
        // The same order as ChartWorkspace::ui, with the tab still on screen.
        workspace.rouse_charts();
        workspace.update_market_data(&ctx);
        assert!(
            alert.chart(Instant::now()).is_none(),
            "a chart that stopped acquiring bars reclaimed the alert's series"
        );

        workspace.focus_chart(id);
        workspace.rouse_charts();
        workspace.update_market_data(&ctx);
        let front = alert.chart(Instant::now()).expect("the chart resumed");
        assert_eq!(front.snapshot.bars[0].close, 42.0);
    }

    #[test]
    fn a_gateway_price_moves_the_forming_candle_and_a_late_refresh_does_not_step_it_back() {
        use crate::service::ibkr::{LiveFeed, LivePrice};
        const ES: &str = "ES@CME.USD.CONTFUT.1";
        let tf = Timeframe::MINUTE_30;
        // Wednesday 2026-12-16, 10:30 in New York.
        let open = 1_797_435_000_000;
        let mut chart = Chart::blank(1, ES, DataSource::Ibkr);
        let bars = vec![candle(open - 1_800_000, 7_440.0), candle(open, 7_445.0)];
        chart.candles = bars.clone().into();
        chart.data_timeframe = Some(tf);
        let feed = |price: f64, at_ms: i64| LiveFeed {
            price: Some(LivePrice { price, at_ms }),
            delayed: false,
            taken: false,
        };
        let at = open + 60_000;
        chart.follow_gateway(ES, tf, feed(7_451.25, at), at);
        assert_eq!(chart.candles[1].close, 7_451.25);
        assert!(chart.candles[1].high >= 7_451.25);
        assert_eq!(chart.candles[1].open, bars[1].open);
        assert_eq!(chart.candles[1].volume, bars[1].volume);

        // A refresh a few seconds behind the price.
        chart.candles = bars.clone().into();
        chart.follow_gateway(ES, tf, feed(7_451.25, at), at + 3_000);
        assert_eq!(chart.candles[1].close, 7_451.25);
        // It dips and comes back between two refreshes: the wick stays.
        chart.follow_gateway(ES, tf, feed(7_440.0, at + 1_000), at + 1_000);
        chart.candles = bars.clone().into();
        chart.follow_gateway(ES, tf, feed(7_451.25, at + 2_000), at + 4_000);
        assert_eq!(chart.candles[1].low, 7_440.0);
        assert_eq!(chart.candles[1].close, 7_451.25);
        // The answer a continuous future's bars come from can be 30 seconds old.
        chart.candles = bars.clone().into();
        chart.follow_gateway(ES, tf, feed(7_451.25, at), at + 29_000);
        assert_eq!(chart.candles[1].close, 7_451.25);
        // One long after it holds every trade there was.
        chart.candles = bars.clone().into();
        chart.follow_gateway(ES, tf, feed(7_451.25, at), at + 60_000);
        assert_eq!(chart.candles, bars);
        // A price of the next bar neither starts it nor changes this one.
        let next = open + 1_800_000;
        chart.follow_gateway(ES, tf, feed(7_460.0, next), next);
        assert_eq!(chart.candles, bars);
        assert_eq!(chart.chart.shown_delay(ES, DataSource::Ibkr), None);

        // The account has no live data for it: said on the chart, and nothing is drawn.
        let late = LiveFeed {
            price: None,
            delayed: true,
            taken: false,
        };
        chart.follow_gateway(ES, tf, late, at);
        assert_eq!(chart.candles, bars);
        assert_eq!(
            chart.chart.shown_delay(ES, DataSource::Ibkr),
            Some(std::time::Duration::from_secs(600))
        );
        // The next market is not late because this one was.
        chart.forget_candles();
        assert_eq!(
            chart.chart.shown_delay("BTCUSDT", DataSource::Binance),
            None
        );
    }

    #[test]
    fn a_daily_stock_candle_takes_no_price_from_outside_the_regular_session() {
        use crate::service::ibkr::{LiveFeed, LivePrice};
        // Wednesday 2026-12-16: the day's candle, 10:30 and 16:30 in New York.
        const DAY: i64 = 1_797_379_200_000;
        const OPEN: i64 = 1_797_435_000_000;
        const AFTER: i64 = 1_797_456_600_000;
        const BEFORE: i64 = 1_797_427_800_000;
        for tf in [Timeframe::DAY_1, Timeframe::WEEK_1] {
            let mut chart = Chart::blank(1, "AAPL", DataSource::Ibkr);
            let first = if tf == Timeframe::DAY_1 {
                DAY
            } else {
                DAY - 2 * 86_400_000
            };
            chart.candles = vec![candle(first, 200.0)].into();
            chart.data_timeframe = Some(tf);
            let at = |at_ms| LiveFeed {
                price: Some(LivePrice {
                    price: 194.0,
                    at_ms,
                }),
                delayed: false,
                taken: false,
            };
            for outside in [BEFORE, AFTER] {
                chart.follow_gateway("AAPL", tf, at(outside), outside);
                assert_eq!(chart.candles[0].close, 200.0);
            }
            chart.follow_gateway("AAPL", tf, at(OPEN), OPEN);
            assert_eq!(chart.candles[0].close, 194.0);
        }
    }

    #[test]
    fn an_extended_days_candle_takes_the_prices_of_the_hours_its_bars_hold() {
        use crate::service::ibkr::{LiveFeed, LivePrice};
        use local_charts_market_core::market::session::local_instant;
        // Wednesday 2026-12-16, counted in half hours from its midnight in New York.
        const DATE: i64 = 20_803;
        let at = |halves: i64| local_instant(DATE, halves * 1_800_000);
        for (tf, first) in [(Timeframe::DAY_1, DATE), (Timeframe::WEEK_1, DATE - 2)] {
            let mut chart = Chart::blank(1, "AAPL", DataSource::Ibkr);
            chart.shown_session = SessionMode::ExtendedDays;
            chart.data_timeframe = Some(tf);
            let mut close_after = |halves: i64| {
                let at_ms = at(halves);
                chart.candles = vec![candle(first * 86_400_000, 200.0)].into();
                chart.gateway_range = None;
                let price = Some(LivePrice {
                    price: 194.0,
                    at_ms,
                });
                let delayed = false;
                chart.follow_gateway(
                    "AAPL",
                    tf,
                    LiveFeed {
                        price,
                        delayed,
                        taken: false,
                    },
                    at_ms,
                );
                chart.candles[0].close
            };
            // 21:00 the evening before, 02:00, 08:00, 10:30, 16:30 and 19:30.
            for inside in [-6, 4, 16, 21, 33, 39] {
                assert_eq!(close_after(inside), 194.0, "{tf} {inside}");
            }
            // 20:30 on either evening, which only the separate overnight venue trades.
            for outside in [-7, 41] {
                assert_eq!(close_after(outside), 200.0, "{tf} {outside}");
            }
            // The next evening is the next day's, and the same week's.
            let next = if tf == Timeframe::DAY_1 { 200.0 } else { 194.0 };
            assert_eq!(close_after(43), next, "{tf}");
        }
    }

    #[test]
    fn hourly_futures_show_the_latest_session_before_the_rest_of_history() {
        use crate::service::chart_fixture::{CONTINUOUS, Desk};
        use crate::service::work_queue::wait_until;

        let desk = Desk::start(CONTINUOUS);
        let tf = Timeframe::HOUR_1;
        let ctx = egui::Context::default();
        let mut chart = Chart::blank(1, CONTINUOUS, DataSource::Ibkr);
        let receive = |chart: &mut Chart| {
            wait_until("continuous chart history", || {
                chart.receive_fetch(tf);
                chart.inbox.is_none()
            });
            assert!(chart.error.is_none(), "{:?}", chart.error);
        };
        chart.fetch(tf, &ctx);
        receive(&mut chart);
        assert_eq!(chart.partial, Some(super::super::Opening::Newest));
        assert_eq!(desk.wire_count(), 1);
        let first = chart.candles.clone();
        assert!(!first.is_empty());
        assert!(chart.refresh_due());
        chart.fetch(tf, &ctx);
        assert_eq!(chart.candles, first);
        receive(&mut chart);
        assert!(chart.partial.is_none());
        assert!(chart.candles.len() > first.len());
        assert!(chart.candles.ends_with(&first));
    }

    #[test]
    fn eight_daily_charts_recover_on_the_wire_without_a_user_action() {
        use crate::service::chart_fixture::{Desk, SYMBOL};
        use crate::service::work_queue::wait_until;

        // The same contract forces every chart through the shared fetch path.
        // A successful restore should read it once and deliver to all eight.
        let desk = Desk::start(SYMBOL);
        let tf = Timeframe::DAY_1;
        let ctx = egui::Context::default();
        let mut grid: Vec<_> = (0..8)
            .map(|id| Chart::blank(id, SYMBOL, DataSource::Ibkr))
            .collect();
        let update = |grid: &mut [Chart]| {
            let link = desk.link();
            for chart in grid {
                chart.observe_ibkr(link, crate::clock::now_ms());
                chart.receive_fetch(tf);
                if chart.refresh_due() {
                    chart.fetch(tf, &ctx);
                }
            }
            link
        };
        for chart in &mut grid {
            chart.fetch(tf, &ctx);
        }
        wait_until("initial daily charts", || {
            update(&mut grid);
            grid.iter().all(|chart| chart.inbox.is_none())
        });
        for chart in &grid {
            assert!(!chart.candles.is_empty(), "{:?}", chart.error);
        }
        let before = desk.wire_count();
        assert!(before > 0);
        let lost = Instant::now();
        desk.restart();
        wait_until("new session and completed daily history", || {
            let link = update(&mut grid);
            link.restored.is_some_and(|at| at >= lost)
                && !link.offline
                && grid
                    .iter()
                    .all(|c| c.inbox.is_none() && c.last_fetch >= lost)
        });
        for chart in &grid {
            assert!(chart.error.is_none(), "{:?}", chart.error);
            assert!(chart.provided_ms.is_some() && chart.series_gap_since_ms.is_none());
        }
        assert_eq!(desk.wire_count(), before + 1);
    }

    #[test]
    fn a_restore_retries_the_entire_ibkr_grid_once_and_rejects_old_replies() {
        let mut charts: Vec<_> = (0..8)
            .map(|i| Chart::blank(i, format!("STOCK{i}"), DataSource::Ibkr))
            .collect();
        let mut other = Chart::blank(10, "YAHOO", DataSource::Yahoo);
        let offline = service::ibkr::ChartLink {
            offline: true,
            ..Default::default()
        };
        let restored = service::ibkr::ChartLink {
            restored: Some(Instant::now()),
            ..Default::default()
        };
        for c in &mut charts {
            c.candles = vec![candle(0, 45.0)].into();
            c.data_timeframe = Some(Timeframe::DAY_1);
            let (send, recv) = std::sync::mpsc::channel();
            c.inbox = Some(recv);
            c.observe_ibkr(offline, 100);
            c.observe_ibkr(restored, 200);
            assert!(c.refresh_due());
            assert!(
                send.send(Err(ProviderError::interrupted(DataSource::Ibkr)))
                    .is_err()
            );
            assert_eq!(c.candles[0].close, 45.0);
            assert_eq!(c.series_gap_since_ms, Some(100));
            assert_eq!(
                c.reload.take(),
                Some(Reload::Restored(restored.restored.unwrap()))
            );
            c.last_fetch = Instant::now();
            c.observe_ibkr(restored, 201);
            assert!(c.reload.is_none());
        }
        other.observe_ibkr(offline, 100);
        other.observe_ibkr(restored, 200);
        assert!(other.series_gap_since_ms.is_none() && other.reload.is_none());
    }

    #[test]
    fn manual_reload_adopts_a_changed_library_file_but_keeps_an_applied_draft() {
        use crate::model::pine::script::ScriptType;
        use crate::store::scripts::ScriptStore;
        use degenview_fundamentals::testing::TempDir;

        let tmp = TempDir::new();
        let mut store = ScriptStore::new(tmp.path().join("Scripts"), tmp.path().join("Metadata"));
        let source = "//@version=6\nindicator(\"Levels\")\nplot(close)\n";
        let saved = store
            .create("Levels", ScriptType::Indicator, Some(source), true)
            .unwrap();
        let mut workspace = empty_workspace(1);
        let draft = source.replace("close", "high");
        let edited = source.replace("close", "low");
        for (id, text) in [(1, source), (2, draft.as_str())] {
            let mut chart = Chart::blank(id, "XYZ", DataSource::Ibkr);
            chart
                .chart
                .add_pine_instance(Some(saved.id.clone()), "Levels", text);
            workspace.charts.push(chart);
        }
        let path = store.file_path(&saved.id).unwrap().unwrap();
        std::fs::write(&path, &edited).unwrap();
        store.read_again(&saved.id);
        store.all_scripts().unwrap();
        workspace.reload_charts_from(&egui::Context::default(), Some(store));
        crate::service::work_queue::wait_until("script scan did not complete", || {
            workspace.poll_script_reload();
            workspace.script_reload.is_none()
        });
        let attached = |index: usize| &workspace.charts[index].chart.pine_instances()[0];
        assert_eq!(attached(0).source.as_ref(), edited);
        assert_eq!(attached(1).source.as_ref(), draft);
        assert_eq!(std::fs::read_to_string(path).unwrap(), edited);
    }

    #[test]
    fn reload_chord_refreshes_the_whole_tab_and_preserves_the_manual_view() {
        let mut workspace = empty_workspace(1);
        for i in 1..=8 {
            let mut chart = Chart::blank(i, "XYZ", DataSource::Ibkr);
            chart.candles = vec![candle(0, 42.0)].into();
            chart.chart.place_prices_for_test(41.0, 43.0);
            chart.error = Some(ProviderError::new(
                chart.source,
                ErrorKind::OvernightUnavailable,
            ));
            assert!(!chart.refresh_due());
            chart.older.started();
            workspace.charts.push(chart);
        }
        let ctx = egui::Context::default();
        let key = |ws: &mut ChartWorkspace, repeat| {
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::Key {
                key: egui::Key::R,
                physical_key: None,
                pressed: true,
                repeat,
                modifiers: egui::Modifiers {
                    ctrl: !crate::ui::shortcut::is_mac(),
                    mac_cmd: crate::ui::shortcut::is_mac(),
                    command: true,
                    ..Default::default()
                },
            });
            ctx.run_ui(input, |ui| ws.handle_keyboard(ui))
                .textures_delta
                .clear();
        };
        let field = egui::Id::unique("type-instead");
        ctx.memory_mut(|m| m.request_focus(field));
        let mut text = String::new();
        ctx.run_ui(Default::default(), |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id(field));
        })
        .textures_delta
        .clear();
        key(&mut workspace, false);
        assert!(workspace.charts.iter().all(|c| c.reload.is_none()));
        ctx.memory_mut(|m| m.surrender_focus(field));
        let mut release = egui::RawInput::default();
        release.events.push(egui::Event::Key {
            key: egui::Key::R,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        ctx.run_ui(release, |_| {}).textures_delta.clear();
        key(&mut workspace, false);
        let expected = workspace.charts[0].reload;
        assert!(matches!(expected, Some(Reload::Manual(_))));
        key(&mut workspace, true);
        for c in &workspace.charts {
            assert!(c.refresh_due() && c.reload == expected);
            assert!(
                c.older.untouched(),
                "its page was dropped, so it asks again"
            );
            assert_eq!(c.candles[0].close, 42.0);
            assert!(!c.chart.prices_fit_screen());
        }
    }

    /// A tab that is not on screen is never drawn; its data must arrive all the same.
    #[test]
    fn a_fetch_reaches_a_chart_that_is_never_drawn() {
        let mut workspace = empty_workspace(1);
        // A source without a live stream or older pages, so nothing here reaches the network.
        let mut chart = Chart::blank(1, "pair", DataSource::DexScreener);
        let (sender, receiver) = std::sync::mpsc::channel();
        sender
            .send(Ok(crate::workspace::chart::Fetched {
                candles: vec![candle(0, 5.0)],
                bars: Vec::new(),
                series: Vec::new(),
                opening: None,
                borrowed: false,
                provided_ms: crate::clock::now_ms(),
                stale: false,
            }))
            .expect("send");
        chart.inbox = Some(receiver);
        workspace.charts.push(chart);

        workspace.update_market_data(&egui::Context::default());

        assert_eq!(workspace.charts[0].candles.len(), 1);
    }

    #[test]
    fn every_chart_of_the_symbol_takes_the_live_bar() {
        let mut workspace = empty_workspace(1);
        for id in 1..=2 {
            let mut chart = Chart::blank(id, "BTCUSDT", DataSource::Binance);
            chart.candles = vec![candle(1, 1.0)].into();
            workspace.charts.push(chart);
        }
        let mut other = Chart::blank(3, "ETHUSDT", DataSource::Binance);
        other.candles = vec![candle(1, 1.0)].into();
        workspace.charts.push(other);

        let base = workspace.shared_timeframe;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            base,
            "btcusdt",
            candle(2, 5.0),
            Instant::now(),
        );

        let lens: Vec<usize> = workspace.charts.iter().map(|c| c.candles.len()).collect();
        assert_eq!(lens, [2, 2, 1]);
        assert!(workspace.charts[0].live.is_some() && workspace.charts[1].live.is_some());
    }

    /// A 1-minute kline of the bar that holds the clock now.
    fn minute_bar_now() -> Kline {
        let now = crate::clock::now_ms();
        let open =
            local_charts_market_core::market::bucket::bucket_start_ms(Timeframe::MINUTE_1, now);
        let mut bar = candle(open, 1.0);
        bar.close_time = open + 60_000 - 1;
        bar
    }

    #[test]
    fn a_live_bar_alone_gives_a_chart_its_countdown_while_the_history_is_still_coming() {
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::MINUTE_1;
        workspace
            .charts
            .push(Chart::blank(1, "BTCUSDT", DataSource::Binance));
        let now = crate::clock::now_ms();
        assert!(
            workspace.charts[0]
                .bar_countdown(Timeframe::MINUTE_1, false, now)
                .is_none(),
            "nothing has arrived"
        );

        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            Timeframe::MINUTE_1,
            "BTCUSDT",
            minute_bar_now(),
            Instant::now(),
        );
        assert!(
            workspace.charts[0]
                .bar_countdown(Timeframe::MINUTE_1, false, crate::clock::now_ms())
                .is_some(),
            "the socket's bar is a bar of this timeframe, REST or no REST"
        );
    }

    #[test]
    fn a_live_bar_of_a_new_timeframe_counts_down_where_old_candles_do_not() {
        let mut workspace = empty_workspace(1);
        let mut chart = Chart::blank(1, "BTCUSDT", DataSource::Binance);
        // The chart was fetched on 5 minutes; the workspace has moved on to 1 minute.
        chart.candles = vec![candle(1, 1.0)].into();
        chart.note_arrival(Timeframe::MINUTE_5, crate::clock::now_ms());
        workspace.charts.push(chart);
        workspace.shared_timeframe = Timeframe::MINUTE_1;
        let at = |workspace: &ChartWorkspace| {
            workspace.charts[0].bar_countdown(Timeframe::MINUTE_1, false, crate::clock::now_ms())
        };
        assert!(
            at(&workspace).is_none(),
            "the old candles are not a bar of it"
        );

        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            Timeframe::MINUTE_1,
            "BTCUSDT",
            minute_bar_now(),
            Instant::now(),
        );
        assert!(at(&workspace).is_some());
    }

    #[test]
    fn a_live_bar_the_chart_drops_records_no_arrival() {
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::MINUTE_1;
        let mut chart = Chart::blank(1, "BTCUSDT", DataSource::Binance);
        chart.candles = vec![candle(1_000_000_000_000, 1.0)].into();
        workspace.charts.push(chart);
        // Older than the newest candle: dropped.
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            Timeframe::MINUTE_1,
            "BTCUSDT",
            candle(1, 1.0),
            Instant::now(),
        );
        assert_eq!(workspace.charts[0].last_data_ms, None);
        assert_eq!(workspace.charts[0].data_timeframe, None);
    }

    /// Hyperliquid closes the connection that subscribes to a name it does not list, and one
    /// connection carries every chart.
    #[test]
    fn a_market_the_source_does_not_list_is_not_streamed() {
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::MINUTE_1;
        for (id, symbol) in [(1, "BTC"), (2, "NOPE")] {
            workspace
                .charts
                .push(Chart::blank(id, symbol, DataSource::Hyperliquid));
        }
        let listing = InstrumentId::new(DataSource::Hyperliquid, "BTC").listing();
        let names = |workspace: &ChartWorkspace| -> Vec<String> {
            workspace
                .wanted_feeds(listing)
                .into_iter()
                .flat_map(|(_, symbols)| symbols)
                .map(|symbol| symbol.as_str().to_owned())
                .collect()
        };
        assert_eq!(names(&workspace), ["BTC", "NOPE"], "not yet answered");
        workspace.charts[1].error = Some(ProviderError::new(
            DataSource::Hyperliquid,
            ErrorKind::UnknownSymbol,
        ));
        assert_eq!(names(&workspace), ["BTC"]);
    }

    #[test]
    fn a_hyperliquid_bar_reaches_only_the_name_spelled_as_listed() {
        let mut workspace = empty_workspace(1);
        for (id, symbol) in [(1, "BTC"), (2, "btc")] {
            let mut chart = Chart::blank(id, symbol, DataSource::Hyperliquid);
            chart.candles = vec![candle(1, 1.0)].into();
            workspace.charts.push(chart);
        }
        let base = workspace.shared_timeframe;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Hyperliquid, "BTC").listing(),
            base,
            "BTC",
            candle(2, 5.0),
            Instant::now(),
        );
        let lens: Vec<usize> = workspace.charts.iter().map(|c| c.candles.len()).collect();
        assert_eq!(lens, [2, 1]);
    }

    #[test]
    fn a_kraken_chart_takes_the_live_bar_whatever_way_its_symbol_is_spelled() {
        let mut workspace = empty_workspace(1);
        for (id, symbol) in [(1, "xbt/usd"), (2, "BTC-USD"), (3, "BTC")] {
            let mut chart = Chart::blank(id, symbol, DataSource::Kraken);
            chart.candles = vec![candle(1, 1.0)].into();
            workspace.charts.push(chart);
        }
        let mut other = Chart::blank(4, "ETH/USD", DataSource::Kraken);
        other.candles = vec![candle(1, 1.0)].into();
        workspace.charts.push(other);

        let base = workspace.shared_timeframe;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Kraken, "x").listing(),
            base,
            "BTC/USD",
            candle(2, 5.0),
            Instant::now(),
        );

        let lens: Vec<usize> = workspace.charts.iter().map(|c| c.candles.len()).collect();
        assert_eq!(lens, [2, 2, 2, 1]);
    }

    #[test]
    fn an_okx_chart_takes_the_live_bar_whatever_way_its_symbol_is_spelled() {
        let mut workspace = empty_workspace(1);
        for (id, symbol) in [(1, "btc/usdt"), (2, "BTC-USDT"), (3, "BTC")] {
            let mut chart = Chart::blank(id, symbol, DataSource::Okx);
            chart.candles = vec![candle(1, 1.0)].into();
            workspace.charts.push(chart);
        }
        let mut other = Chart::blank(4, "ETH-USDT", DataSource::Okx);
        other.candles = vec![candle(1, 1.0)].into();
        workspace.charts.push(other);

        let base = workspace.shared_timeframe;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Okx, "x").listing(),
            base,
            "BTC-USDT",
            candle(2, 5.0),
            Instant::now(),
        );

        let lens: Vec<usize> = workspace.charts.iter().map(|c| c.candles.len()).collect();
        assert_eq!(lens, [2, 2, 2, 1]);
    }

    #[test]
    fn a_bybit_chart_takes_the_live_bar_whatever_way_its_symbol_is_spelled() {
        let mut workspace = empty_workspace(1);
        for (id, symbol) in [(1, "btc/usdt"), (2, "BTCUSDT"), (3, "BTC")] {
            let mut chart = Chart::blank(id, symbol, DataSource::Bybit);
            chart.candles = vec![candle(1, 1.0)].into();
            workspace.charts.push(chart);
        }
        let mut other = Chart::blank(4, "ETHUSDT", DataSource::Bybit);
        other.candles = vec![candle(1, 1.0)].into();
        workspace.charts.push(other);

        let base = workspace.shared_timeframe;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Bybit, "x").listing(),
            base,
            "BTCUSDT",
            candle(2, 5.0),
            Instant::now(),
        );

        let lens: Vec<usize> = workspace.charts.iter().map(|c| c.candles.len()).collect();
        assert_eq!(lens, [2, 2, 2, 1]);
    }

    #[test]
    fn a_gate_chart_takes_the_live_bar_whatever_way_its_symbol_is_spelled() {
        let mut workspace = empty_workspace(1);
        for (id, symbol) in [(1, "btc/usdt"), (2, "BTC_USDT"), (3, "BTC")] {
            let mut chart = Chart::blank(id, symbol, DataSource::Gate);
            chart.candles = vec![candle(1, 1.0)].into();
            workspace.charts.push(chart);
        }
        let mut other = Chart::blank(4, "ETH_USDT", DataSource::Gate);
        other.candles = vec![candle(1, 1.0)].into();
        workspace.charts.push(other);

        let base = workspace.shared_timeframe;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Gate, "x").listing(),
            base,
            "BTC_USDT",
            candle(2, 5.0),
            Instant::now(),
        );

        let lens: Vec<usize> = workspace.charts.iter().map(|c| c.candles.len()).collect();
        assert_eq!(lens, [2, 2, 2, 1]);
    }

    #[test]
    fn a_mexc_chart_takes_the_live_bar_whatever_way_its_symbol_is_spelled() {
        let mut workspace = empty_workspace(1);
        for (id, symbol) in [(1, "btc/usdt"), (2, "BTCUSDT"), (3, "BTC")] {
            let mut chart = Chart::blank(id, symbol, DataSource::Mexc);
            chart.candles = vec![candle(1, 1.0)].into();
            workspace.charts.push(chart);
        }
        let mut other = Chart::blank(4, "ETHUSDT", DataSource::Mexc);
        other.candles = vec![candle(1, 1.0)].into();
        workspace.charts.push(other);

        let base = workspace.shared_timeframe;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Mexc, "x").listing(),
            base,
            "BTCUSDT",
            candle(2, 5.0),
            Instant::now(),
        );

        let lens: Vec<usize> = workspace.charts.iter().map(|c| c.candles.len()).collect();
        assert_eq!(lens, [2, 2, 2, 1]);
    }

    #[test]
    fn a_price_socket_extends_the_forming_candle_and_leaves_it_to_the_next_refresh() {
        let mut workspace = empty_workspace(1);
        let mut chart = Chart::blank(1, "BTCUSD", DataSource::Biquote);
        let mut held = candle(0, 5.0);
        held.open = 4.0;
        held.volume = 30.0;
        chart.candles = vec![held].into();
        workspace.charts.push(chart);

        let mut seen = candle(0, 9.0);
        seen.volume = 0.0;
        let base = workspace.shared_timeframe;
        workspace.extend_live(DataSource::Biquote.into(), base, "BTCUSD", &seen);

        let chart = &workspace.charts[0];
        assert_eq!(chart.candles.len(), 1);
        let last = &chart.candles[0];
        assert_eq!((last.open, last.close, last.volume), (4.0, 9.0, 30.0));
        assert!(chart.live.is_none(), "a refresh may replace it");
    }

    #[test]
    fn a_late_tick_of_an_older_bar_does_not_unsort_the_chart() {
        let mut workspace = empty_workspace(1);
        let mut chart = Chart::blank(1, "BTCUSDT", DataSource::Binance);
        chart.candles = vec![candle(1, 1.0), candle(2, 2.0)].into();
        workspace.charts.push(chart);

        let base = workspace.shared_timeframe;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            base,
            "BTCUSDT",
            candle(1, 9.0),
            Instant::now(),
        );

        assert_eq!(
            workspace.charts[0].candles.as_slice(),
            [candle(1, 1.0), candle(2, 2.0)]
        );
        assert!(workspace.charts[0].live.is_none());
    }

    #[test]
    fn dxfeed_stock_streams_and_gaps_follow_the_same_half_hours_as_history() {
        let source = DataSource::DxFeed;
        let listing = Listing::spot(source);
        let base = Timeframe::MINUTE_30;
        let mut workspace = empty_workspace(1);
        workspace.charts.push(Chart::blank(1, "AAPL", source));
        let wanted = vec![VenueSymbol::new(source, "AAPL")];
        for tf in ["1h", "2h", "3h", "4h", "6h", "8h", "12h"] {
            workspace.shared_timeframe = Timeframe::parse(tf).unwrap();
            assert_eq!(
                workspace.wanted_feeds(listing),
                [(base, wanted.clone())],
                "{tf}"
            );
        }
        let ctx = egui::Context::default();
        let feed = LiveFeed::connect(
            service::live::idle_stream(),
            listing,
            wanted,
            base,
            (&ctx).into(),
        )
        .unwrap();
        feed.break_connection_for_test(&["AAPL"]);
        workspace.live_feeds.insert((listing, base), feed);
        workspace.update_listing_feeds(listing, &ctx);
        assert!(workspace.charts[0].series_gap_since_ms.is_some());

        workspace.shared_timeframe = Timeframe::parse("3h").unwrap();
        workspace.charts.push(Chart::blank(2, "SPX", source));
        let feeds = workspace.wanted_feeds(listing);
        assert!(feeds.contains(&(Timeframe::HOUR_1, vec![VenueSymbol::new(source, "SPX")])));
    }

    #[test]
    fn dxfeed_stock_chart_counts_each_half_hour_once_through_a_late_refresh() {
        let source = DataSource::DxFeed;
        let listing = Listing::spot(source);
        let tf = Timeframe::parse("3h").unwrap();
        let half = Timeframe::MINUTE_30;
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = tf;
        workspace.charts.push(Chart::blank(1, "AAPL", source));
        let start =
            local_charts_market_core::calendar::parse_iso8601("2026-12-16T14:30:00Z").unwrap();
        let bar = |i: i64, price, volume| Kline {
            volume,
            close_time: start + (i + 1) * half.nominal_ms() - 1,
            ..candle(start + i * half.nominal_ms(), price)
        };
        let now = Instant::now();
        workspace.apply_live_kline(listing, half, "AAPL", bar(1, 12., 8.), now);
        let chart = &mut workspace.charts[0];
        let live = chart.live.expect("the same base as history").guard_for(now);
        let grid = chart.grid();
        chart.candles = chart
            .live_fold
            .merge_fetched(
                grid,
                tf,
                vec![bar(0, 10., 5.)],
                vec![bar(0, 10., 2.), bar(1, 11., 3.)],
                &chart.candles,
                live,
                100,
            )
            .into();
        let held = &chart.candles[0];
        assert_eq!(
            (held.open, held.high, held.low, held.close, held.volume),
            (10., 12., 10., 12., 10.)
        );
        workspace.apply_live_kline(listing, Timeframe::HOUR_1, "AAPL", bar(0, 99., 100.), now);
        assert_eq!(workspace.charts[0].candles[0].volume, 10.);
        workspace.apply_live_kline(listing, half, "AAPL", bar(12, 15., 20.), now);
        let last = workspace.charts[0].candles.last().unwrap();
        assert_eq!(
            (last.open_time, last.close_time),
            (
                start + 12 * half.nominal_ms(),
                start + 13 * half.nominal_ms() - 1
            )
        );
    }

    #[test]
    fn every_chart_of_the_symbol_folds_the_base_klines_into_its_own_bucket() {
        let minute = 60_000;
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::parse("4m").unwrap();
        for id in 1..=2 {
            workspace
                .charts
                .push(Chart::blank(id, "BTCUSDT", DataSource::Binance));
        }
        let live = |open: i64, volume: f64| Kline {
            volume,
            ..candle(open, 5.0)
        };

        for kline in [live(0, 1.0), live(0, 2.0), live(minute, 3.0)] {
            workspace.apply_live_kline(
                InstrumentId::new(DataSource::Binance, "x").listing(),
                Timeframe::MINUTE_1,
                "BTCUSDT",
                kline,
                Instant::now(),
            );
        }

        for chart in &workspace.charts {
            assert_eq!(chart.candles.len(), 1);
            assert_eq!(
                chart.candles[0].volume, 5.0,
                "each bar once, each chart its own"
            );
            assert_eq!(
                chart.live.map(|mark| mark.guard_for(Instant::now())),
                Some(None)
            );
        }
    }

    #[test]
    fn a_refresh_that_replaces_the_forming_bucket_makes_the_next_live_kline_start_from_it() {
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::parse("4m").unwrap();
        workspace
            .charts
            .push(Chart::blank(1, "BTCUSDT", DataSource::Binance));
        let mut kline = candle(0, 5.0);
        kline.volume = 4.0;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            Timeframe::MINUTE_1,
            "BTCUSDT",
            kline.clone(),
            Instant::now(),
        );

        // A refresh with no live guard replaces the candle: the socket's account is dropped.
        let chart = &mut workspace.charts[0];
        chart.live = None;
        let (sender, receiver) = std::sync::mpsc::channel();
        let fetched = Kline {
            volume: 10.0,
            close_time: 5 * 60_000 - 1,
            ..candle(0, 5.0)
        };
        sender
            .send(Ok(crate::workspace::chart::Fetched {
                candles: vec![fetched],
                bars: Vec::new(),
                series: Vec::new(),
                opening: None,
                borrowed: false,
                provided_ms: crate::clock::now_ms(),
                stale: false,
            }))
            .unwrap();
        chart.inbox = Some(receiver);
        chart.receive_fetch(workspace.shared_timeframe);

        // The bar already counted in the refresh's volume adds only what it trades from here.
        kline.volume = 4.5;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            Timeframe::MINUTE_1,
            "BTCUSDT",
            kline.clone(),
            Instant::now(),
        );
        assert_eq!(workspace.charts[0].candles[0].volume, 10.0);
        kline.volume = 5.0;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            Timeframe::MINUTE_1,
            "BTCUSDT",
            kline,
            Instant::now(),
        );
        assert_eq!(workspace.charts[0].candles[0].volume, 10.5);
    }

    #[test]
    fn an_answer_with_the_buckets_base_bars_gives_the_forming_candle_what_the_socket_missed() {
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::parse("4m").unwrap();
        let mut chart = Chart::blank(1, "BTCUSDT", DataSource::Binance);
        // The socket was first: it saw only the bar at minute 3, 8 traded.
        chart.last_fetch = Instant::now();
        workspace.charts.push(chart);
        let mut kline = candle(3 * 60_000, 5.0);
        kline.volume = 8.0;
        workspace.apply_live_kline(
            InstrumentId::new(DataSource::Binance, "x").listing(),
            Timeframe::MINUTE_1,
            "BTCUSDT",
            kline,
            Instant::now(),
        );

        // REST answers later with the bucket's first four minutes, the last one cut at 3.
        let bars: Vec<Kline> = (0..4)
            .map(|minute| {
                let mut bar = candle(minute * 60_000, 4.0);
                bar.volume = if minute == 3 { 3.0 } else { 2.0 };
                bar
            })
            .collect();
        let chart = &mut workspace.charts[0];
        let (sender, receiver) = std::sync::mpsc::channel();
        sender
            .send(Ok(crate::workspace::chart::Fetched {
                candles: vec![Kline {
                    volume: 9.0,
                    close_time: 5 * 60_000 - 1,
                    ..candle(0, 4.0)
                }],
                bars,
                series: Vec::new(),
                opening: None,
                borrowed: false,
                provided_ms: crate::clock::now_ms(),
                stale: false,
            }))
            .unwrap();
        chart.inbox = Some(receiver);
        chart.live = Some(LiveMark::new(0, Instant::now()));
        chart.receive_fetch(workspace.shared_timeframe);

        assert_eq!(workspace.charts[0].candles.len(), 1);
        assert_eq!(
            workspace.charts[0].candles[0].volume, 14.0,
            "three minutes of 2 and the socket's 8"
        );
    }

    /// A trade of `symbol` as the stock socket delivers it.
    fn trade(symbol: &str, price: f64, at_ms: i64) -> StreamTick {
        StreamTick {
            source: DataSource::Alpaca,
            product_id: symbol.to_owned(),
            quote: SourceQuote {
                price,
                timestamp_ms: Some(at_ms),
                ..SourceQuote::default()
            },
        }
    }

    /// The trade reaches the readers of the shared socket (the hub's thread does this on the real
    /// connection), then the workspace applies what it was handed. Every test names a symbol of its
    /// own: the hub is the app's one, and its readers hear every trade of their market.
    fn trades_arrive(workspace: &mut ChartWorkspace, trade: StreamTick) {
        workspace.update_trade_feeds(&egui::Context::default());
        trades::inject(trade.source, trade);
        workspace.apply_trades();
    }

    /// A moment inside a regular session (Monday 14 December 2026, 11:00:30 in New York), so what
    /// a test of a stock chart finds does not depend on the hour it runs at: a trade outside the
    /// session is never drawn.
    fn session_now() -> i64 {
        local_charts_market_core::calendar::parse_iso8601("2026-12-14T16:00:30Z").unwrap()
    }

    /// A stock chart holding one candle of the bar the clock is in.
    fn stock_chart(workspace: &mut ChartWorkspace, symbol: &str, timeframe: Timeframe) -> i64 {
        workspace.shared_timeframe = timeframe;
        let now = session_now();
        let open = local_charts_market_core::market::bucket::bucket_start_ms(timeframe, now);
        let mut held = candle(open, 100.0);
        held.open = 99.0;
        held.high = 101.0;
        held.low = 98.0;
        held.volume = 1_234.0;
        let id = workspace.charts.len() as u64 + 1;
        let mut chart = Chart::blank(id, symbol, DataSource::Alpaca);
        chart.candles = vec![held].into();
        workspace.charts.push(chart);
        now
    }

    #[test]
    fn a_trade_extends_the_forming_minute_of_a_stock_no_watchlist_shows() {
        // No quote book, no coordinator and no selected row: the chart reads the shared socket's
        // trades itself.
        let mut workspace = empty_workspace(1);
        let now = stock_chart(&mut workspace, "TRDA", Timeframe::MINUTE_1);

        trades_arrive(&mut workspace, trade("TRDA", 105.0, now));

        let chart = &workspace.charts[0];
        assert_eq!(chart.candles.len(), 1, "the trade is in the bar held");
        let last = &chart.candles[0];
        assert_eq!(
            (last.open, last.high, last.low, last.close, last.volume),
            (99.0, 105.0, 98.0, 105.0, 1_234.0),
            "the trade moves the range and the close; REST keeps the open and the volume"
        );
        assert!(chart.last_data_ms.is_some_and(|at| at >= now));
    }

    #[test]
    fn every_trade_since_the_last_frame_counts_not_only_the_newest() {
        let mut workspace = empty_workspace(1);
        let now = stock_chart(&mut workspace, "TRDB", Timeframe::MINUTE_1);
        workspace.update_trade_feeds(&egui::Context::default());
        for (price, at) in [(110.0, now), (90.0, now + 100), (100.5, now + 200)] {
            trades::inject(DataSource::Alpaca, trade("TRDB", price, at));
        }
        workspace.apply_trades();

        let last = &workspace.charts[0].candles[0];
        assert_eq!(
            (last.high, last.low, last.close),
            (110.0, 90.0, 100.5),
            "a high and a low between two frames are not lost"
        );
    }

    #[test]
    fn a_daily_stock_chart_is_left_to_its_delayed_poll() {
        let mut workspace = empty_workspace(1);
        let now = stock_chart(&mut workspace, "TRDC", Timeframe::DAY_1);
        let held = workspace.charts[0].candles.clone();

        trades_arrive(&mut workspace, trade("TRDC", 105.0, now));

        assert_eq!(
            workspace.charts[0].candles, held,
            "Alpaca's daily bars are SIP, delayed on Basic, beside an IEX trade"
        );
        assert!(
            workspace.trade_feeds.is_empty(),
            "a chart that takes no trades holds no place on the socket"
        );
    }

    #[test]
    fn a_trade_the_fetch_already_asked_for_is_not_drawn() {
        let mut workspace = empty_workspace(1);
        let now = stock_chart(&mut workspace, "TRDD", Timeframe::MINUTE_1);
        let held = workspace.charts[0].candles.clone();
        workspace.charts[0].fetch_began_ms = now;

        trades_arrive(&mut workspace, trade("TRDD", 105.0, now - 1_000));

        assert_eq!(workspace.charts[0].candles, held);
    }

    #[test]
    fn a_trade_older_than_the_newest_one_drawn_is_not_drawn() {
        let mut workspace = empty_workspace(1);
        let now = stock_chart(&mut workspace, "TRDE", Timeframe::MINUTE_1);
        trades_arrive(&mut workspace, trade("TRDE", 105.0, now));
        assert_eq!(workspace.charts[0].candles[0].close, 105.0);

        // A trade that was stamped earlier but arrived later must not roll the close back.
        trades_arrive(&mut workspace, trade("TRDE", 103.0, now - 5));
        assert_eq!(workspace.charts[0].candles[0].close, 105.0);
    }

    #[test]
    fn two_trades_of_one_millisecond_both_count() {
        let mut workspace = empty_workspace(1);
        let now = stock_chart(&mut workspace, "TRDM", Timeframe::MINUTE_1);
        workspace.update_trade_feeds(&egui::Context::default());
        trades::inject(DataSource::Alpaca, trade("TRDM", 104.0, now));
        trades::inject(DataSource::Alpaca, trade("TRDM", 112.0, now));
        workspace.apply_trades();

        let last = &workspace.charts[0].candles[0];
        assert_eq!(
            (last.high, last.close),
            (112.0, 112.0),
            "the second trade of the millisecond set a new high"
        );
    }

    #[test]
    fn a_chart_of_a_source_with_no_stock_socket_is_untouched() {
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::MINUTE_1;
        let now = session_now();
        let open =
            local_charts_market_core::market::bucket::bucket_start_ms(Timeframe::MINUTE_1, now);
        let mut chart = Chart::blank(1, "TRDF", DataSource::Yahoo);
        chart.candles = vec![candle(open, 100.0)].into();
        workspace.charts.push(chart);
        let held = workspace.charts[0].candles.clone();

        workspace.update_trade_feeds(&egui::Context::default());
        trades::inject(DataSource::Alpaca, trade("TRDF", 105.0, now));
        workspace.apply_trades();

        assert_eq!(
            workspace.charts[0].candles, held,
            "Yahoo has no ticker socket"
        );
        assert!(workspace.trade_feeds.is_empty());
    }

    #[test]
    fn an_option_chart_is_not_extended_by_a_trade_of_a_stock() {
        let mut workspace = empty_workspace(1);
        let symbol = "TRDG261218C00200000";
        let now = stock_chart(&mut workspace, symbol, Timeframe::MINUTE_1);
        let held = workspace.charts[0].candles.clone();

        trades_arrive(&mut workspace, trade(symbol, 3.25, now));

        assert_eq!(
            workspace.charts[0].candles, held,
            "no options are streamed, and a delayed option quote is no stock trade"
        );
        assert!(workspace.trade_feeds.is_empty());
    }

    #[test]
    fn a_trade_after_the_close_does_not_move_the_last_candle_of_an_hour_chart() {
        use local_charts_market_core::calendar::parse_iso8601;
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::HOUR_1;
        // The 15:30 to 16:00 candle of Monday 14 December 2026; the trade is 16:20 in New York.
        let open = parse_iso8601("2026-12-14T20:30:00Z").unwrap();
        let after_close = parse_iso8601("2026-12-14T21:20:00Z").unwrap();
        let mut chart = Chart::blank(1, "TRDH", DataSource::Alpaca);
        chart.candles = vec![candle(open, 100.0)].into();
        workspace.charts.push(chart);
        let held = workspace.charts[0].candles.clone();

        trades_arrive(&mut workspace, trade("TRDH", 120.0, after_close));

        assert_eq!(
            workspace.charts[0].candles, held,
            "the session grid counts the hour after the close into the last bucket"
        );
    }

    #[test]
    fn a_crypto_chart_is_left_to_its_poll() {
        let mut workspace = empty_workspace(1);
        workspace.shared_timeframe = Timeframe::MINUTE_1;
        let now = session_now();
        let open =
            local_charts_market_core::market::bucket::bucket_start_ms(Timeframe::MINUTE_1, now);
        let mut chart = Chart::blank(1, "BTC-USD", DataSource::Coinbase);
        chart.candles = vec![candle(open, 100.0)].into();
        workspace.charts.push(chart);
        let held = workspace.charts[0].candles.clone();

        workspace.update_trade_feeds(&egui::Context::default());
        workspace.apply_trades();

        assert_eq!(
            workspace.charts[0].candles, held,
            "only a stock chart takes a stock trade"
        );
        assert!(workspace.trade_feeds.is_empty());
    }

    #[test]
    fn the_focused_chart_is_wanted_before_the_others_and_a_closed_chart_stops_being_wanted() {
        let mut workspace = empty_workspace(1);
        stock_chart(&mut workspace, "TRDI", Timeframe::MINUTE_1);
        stock_chart(&mut workspace, "TRDJ", Timeframe::MINUTE_1);
        workspace.focused = Some(2);
        workspace.update_trade_feeds(&egui::Context::default());

        let mut wants = workspace.trade_feeds[&DataSource::Alpaca].wants();
        wants.sort_by_key(|(_, symbol)| symbol.as_str().to_owned());
        let wants: Vec<_> = wants
            .iter()
            .map(|(want, symbol)| (*want, symbol.as_str()))
            .collect();
        assert_eq!(wants, [(Want::Chart, "TRDI"), (Want::FocusedChart, "TRDJ")]);

        workspace.charts.clear();
        workspace.update_trade_feeds(&egui::Context::default());
        assert!(
            workspace.trade_feeds.is_empty(),
            "the last chart gone, the workspace leaves the socket"
        );
    }

    #[test]
    fn a_broken_connection_makes_the_chart_fetch_again_before_it_trusts_its_candles() {
        let mut workspace = empty_workspace(1);
        stock_chart(&mut workspace, "TRDK", Timeframe::MINUTE_1);
        stock_chart(&mut workspace, "TRDL", Timeframe::MINUTE_1);
        workspace.update_trade_feeds(&egui::Context::default());
        workspace.trade_feeds[&DataSource::Alpaca].break_for_test(&["TRDK"]);

        workspace.apply_trades();

        assert!(workspace.charts[0].series_gap_since_ms.is_some());
        assert!(
            workspace.charts[1].series_gap_since_ms.is_none(),
            "a market the connection did not break is no gap"
        );
    }
}
