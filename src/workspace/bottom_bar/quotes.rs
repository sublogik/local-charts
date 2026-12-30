//! Footer prices share the watchlist book. There is no independent polling.
//! Until the line planner offers preemptible leases, Gateway markets can
//! only piggyback on a quote already wanted by a chart, alert or list.
use super::{Bar, ChartWorkspace, Kind, Snapshot, owner};
use crate::model::{
    bottom_bar::{Block, Direction, MAX_PICKS},
    watchlist::quote::{
        Freshness, WatchlistQuote, evaluate_freshness, is_shut, maximum_price_age_secs,
    },
};
use crate::ui::workspace::bottom_bar::Quote;
use local_charts_market_core::{
    DataSource, InstrumentId, Kline,
    market::{bucket::Grid, quote::MarketDataKind},
};
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::sync::{Arc, Weak};

const FUNDS: [&str; 11] = [
    "XLB", "XLC", "XLE", "XLF", "XLI", "XLK", "XLP", "XLRE", "XLU", "XLV", "XLY",
];
const SMALL_LIST: usize = 64;

#[derive(Default)]
pub(super) struct State {
    lease: Option<(i64, Vec<InstrumentId>)>,
    lists: Option<Lists>,
    scan: super::scan::Cache,
    sparks: HashMap<String, Spark>,
    trails: HashMap<String, Trail>,
}

struct Lists {
    at: i64,
    selection: Vec<Option<u64>>,
    editing: bool,
    rows: Vec<(u64, String, Vec<InstrumentId>)>,
    names: HashMap<String, String>,
    chart_only: Vec<String>,
}

impl State {
    /// The editor borrows every list, up to thousands of rows each. Move
    /// its catalog back after drawing so a frame never clones all of it.
    pub(super) fn keep_editor_lists(&mut self, data: Snapshot) {
        if let Some(lists) = &mut self.lists
            && lists.editing
            && !data.lists.is_empty()
        {
            lists.rows = data.lists;
            lists.names = data.names;
            // Only watchlist descriptions belong to the saved catalog.
            // A chart can disappear or change its title on the next frame.
            for key in lists.chart_only.drain(..) {
                lists.names.remove(&key);
            }
        }
    }
}

fn recent(at: i64, now: i64) -> bool {
    (0..1_000).contains(&now.saturating_sub(at))
}

/// ChartBars detaches on a write, including corrections that leave the
/// length and quote time alone. A weak reference identifies that version
/// without keeping old history alive or making the next tick copy it.
#[derive(Default)]
struct Spark {
    bars: Weak<Vec<Kline>>,
    grid: Grid,
    at: i64,
    points: Vec<f64>,
}

impl Spark {
    fn read(&mut self, bars: &Arc<Vec<Kline>>, grid: Grid, at: i64) -> Vec<f64> {
        if self.at != at || self.grid != grid || self.bars.as_ptr() != Arc::as_ptr(bars) {
            let day = grid.trading_day(at);
            let end = bars.partition_point(|c| c.open_time <= at);
            let start = bars[..end].partition_point(|c| grid.trading_day(c.open_time) < day);
            self.points = sampled(end - start, |j| bars[start + j].close);
            self.bars = Arc::downgrade(bars);
            self.grid = grid;
            self.at = at;
        }
        self.points.clone()
    }
}

/// One observation per minute, plus the original trade. A symbol without
/// an open intraday chart can still build a real sparkline without a fetch.
#[derive(Default)]
struct Trail {
    day: Option<i64>,
    samples: Vec<(i64, f64)>,
    points: Vec<f64>,
}

impl Trail {
    fn observe(&mut self, day: i64, at: i64, price: f64) -> Vec<f64> {
        if self.day != Some(day) {
            self.samples.clear();
            self.day = Some(day);
        }
        if let Some(&(last, previous)) = self.samples.last() {
            if at < last {
                return Vec::new();
            }
            if at == last && price == previous {
                return self.points.clone();
            }
            if at == last || (self.samples.len() > 1 && at / 60_000 == last / 60_000) {
                self.samples.pop();
            }
        }
        self.samples.push((at, price));
        if self.samples.len() > 1502 {
            self.samples.remove(0);
        }
        self.points = sampled(self.samples.len(), |index| self.samples[index].1);
        self.points.clone()
    }
}

fn sampled(n: usize, close: impl Fn(usize) -> f64) -> Vec<f64> {
    let slots = n.min(48);
    if slots < 2 {
        return Vec::new();
    }
    (0..slots)
        .map(|i| close(i * (n - 1) / (slots - 1)))
        .collect()
}

fn add_picks<'a>(
    demand: &mut Vec<InstrumentId>,
    seen: &mut HashSet<String>,
    picks: impl IntoIterator<Item = &'a InstrumentId>,
    spare: &mut usize,
) {
    for i in picks {
        if *spare == 0 {
            break;
        }
        if !matches!(i.source, DataSource::Ibkr | DataSource::Formula) && seen.insert(i.key()) {
            demand.push(i.clone());
            *spare -= 1;
        }
    }
}

pub(super) fn wanted<'a>(
    blocks: impl Iterator<Item = &'a Block>,
    data: &Snapshot,
    holdings: &[InstrumentId],
    limited: &[(u64, usize)],
) -> Vec<InstrumentId> {
    let visible = blocks.filter(|b| b.visible).collect::<Vec<_>>();
    let mut seen = HashSet::new();
    let mut demand = Vec::new();
    let mut spare = MAX_PICKS;
    for b in &visible {
        if b.kind == Kind::Quotes {
            let limit = limited
                .iter()
                .find(|(id, _)| *id == b.id)
                .map_or(b.picks.len(), |v| v.1);
            add_picks(
                &mut demand,
                &mut seen,
                b.picks.iter().take(limit),
                &mut spare,
            );
        }
    }
    let sectors = visible.iter().any(|b| b.kind == Kind::Sectors);
    // These eleven funds are one comparison. Interleaved quote blocks
    // cannot silently shrink the universe used to find the weakest one.
    if sectors {
        demand.extend(
            FUNDS
                .map(|s| InstrumentId::new(DataSource::Yahoo, s))
                .into_iter()
                .filter(|i| seen.insert(i.key())),
        );
    }
    for b in visible {
        match b.kind {
            Kind::Watchlist | Kind::Breadth => {
                if let Some((_, _, list)) = data
                    .lists
                    .iter()
                    .find(|(id, _, _)| b.list.is_none_or(|v| v == *id))
                    && list.len() <= MAX_PICKS
                {
                    add_picks(
                        &mut demand,
                        &mut seen,
                        list.iter().filter(|i| super::scan::include(b.kind, i)),
                        &mut spare,
                    );
                }
            }
            Kind::Portfolio | Kind::Holdings if !data.private && holdings.len() <= MAX_PICKS => {
                add_picks(&mut demand, &mut seen, holdings, &mut spare);
            }
            _ => {}
        }
    }
    demand
}

pub(super) fn read(instrument: InstrumentId, quote: WatchlistQuote, now: i64) -> Quote {
    let source = instrument.source;
    let market = (instrument.symbol.as_str(), source);
    let delay = source.data_delay(&instrument.symbol);
    let delayed = quote.delayed
        || quote.freshness == Freshness::Delayed
        || delay.is_some()
        || quote.delivery.is_some_and(|d| d.kind.is_delayed());
    let mut freshness = quote.freshness;
    if freshness.is_current() {
        if source == DataSource::Ibkr {
            freshness = match quote.delivery {
                None => Freshness::Unverified,
                Some(d) => match d.kind {
                    MarketDataKind::Unknown => Freshness::Unverified,
                    MarketDataKind::Frozen | MarketDataKind::DelayedFrozen => Freshness::Frozen,
                    _ if !(1..=now).contains(&d.received_at_ms)
                        || evaluate_freshness(market, d.received_at_ms, now)
                            == Freshness::Stale =>
                    {
                        Freshness::Stale
                    }
                    _ => freshness,
                },
            };
        }
        if freshness.is_current() {
            freshness = match quote.timestamp_ms {
                Some(t) if !(1..=now).contains(&t) => Freshness::Unverified,
                None if freshness != Freshness::PreviousClose => Freshness::Unverified,
                Some(_) if freshness == Freshness::MarketClosed && !is_shut(market, now) => {
                    Freshness::Stale
                }
                Some(t) if matches!(freshness, Freshness::Live | Freshness::Delayed) && delayed => {
                    // A delayed stream can go silent too. When the venue gives no fixed
                    // lag, accept at most half an hour, never an old session's trade.
                    let limit = if delay.is_some() {
                        maximum_price_age_secs(market)
                    } else {
                        30 * 60
                    };
                    if now.saturating_sub(t) > limit.saturating_mul(1000) {
                        Freshness::Stale
                    } else {
                        Freshness::Delayed
                    }
                }
                Some(t) if freshness == Freshness::Live => evaluate_freshness(market, t, now),
                _ => freshness,
            };
        }
    }
    let shown = quote.shown();
    let last = shown
        .last
        .filter(|x| x.is_finite() && freshness.is_current());
    let valid = |x: &f64| last.is_some() && x.is_finite();
    Quote {
        instrument,
        last,
        change: shown.change.filter(valid),
        percent: shown.change_percent.filter(valid),
        delayed,
        as_of: quote.timestamp_ms.filter(|t| (1..=now).contains(t)),
        freshness: Some(freshness),
        spark: Vec::new(),
    }
}

pub(super) fn rank(quotes: &mut Vec<Quote>, direction: Direction) {
    quotes.retain(|q| {
        q.percent.is_some_and(|x| {
            x.is_finite()
                && match direction {
                    Direction::Both => true,
                    Direction::Up => x > 0.,
                    Direction::Down => x < 0.,
                }
        })
    });
    quotes.sort_by(|a, b| {
        b.percent
            .unwrap()
            .abs()
            .total_cmp(&a.percent.unwrap().abs())
    });
}

impl ChartWorkspace {
    pub(super) fn suspend_bar_quotes(&mut self) {
        self.release_bar_profit();
        self.release_bar_quotes();
        self.bottom.quotes.trails.clear();
        self.bottom.quotes.sparks.clear();
        if !self.bottom.ui.editing() || self.replay.is_engaged() {
            self.bottom.quotes.lists = None;
        }
        self.bottom.quotes.scan.retain(&[], Default::default());
    }

    fn release_bar_quotes(&mut self) {
        if self.bottom.quotes.lease.take().is_some() {
            self.quote_coordinator.release(owner(self.id));
        }
    }

    /// Decide ownership *after* fitting the strip and choosing the active
    /// tabs. A closed tray, a gallery preview or a hidden tab owns no lines.
    pub(super) fn update_bar_demand(&mut self, ctx: &egui::Context, bar: &Bar, data: &Snapshot) {
        if bar.hidden || self.replay.is_engaged() {
            self.suspend_bar_quotes();
            return;
        }
        let shown = &self.bottom.ui.tray.shown;
        let blocks = bar.blocks.iter().filter(|b| {
            b.shown(data.tray.open)
                && (shown.contains(&b.id) ||
                // A strip total needs its first quote before it can appear.
                !b.expanded_only && match b.kind {
                    Kind::Portfolio | Kind::Holdings => data.portfolio.is_none(),
                    Kind::Profit => data.account.as_ref().is_some_and(|a| a.profit.is_none()),
                    _ => false,
                })
        });
        let profit = data.account.as_ref().is_some_and(|a| a.ibkr)
            && blocks.clone().any(|b| b.kind == Kind::Profit);
        let demand = wanted(
            blocks,
            data,
            self.bottom.portfolio.picks(),
            &self.bottom.ui.tray.limited,
        );
        self.follow_bar_profit(ctx, profit);
        if demand.is_empty() {
            self.release_bar_quotes();
        } else if self
            .bottom
            .quotes
            .lease
            .as_ref()
            .is_none_or(|(at, sent)| *sent != demand || !recent(*at, data.now))
        {
            self.quote_coordinator
                .set_status_demand(owner(self.id), demand.clone());
            self.bottom.quotes.lease = Some((data.now, demand));
        }
    }

    fn sample_bar_quote(&mut self, q: &mut Quote, hidden: bool) {
        let i = &q.instrument;
        if let (Some(price), Some(at)) = (q.last, q.as_of) {
            if let Some(chart) = self.charts.iter().find(|c| {
                c.is_market()
                    && c.source == i.source
                    && c.symbol == i.symbol
                    && c.timeframe_in(self.shared_timeframe).is_intraday()
            }) {
                q.spark = self.bottom.quotes.sparks.entry(i.key()).or_default().read(
                    chart.candles.shared(),
                    chart.grid(),
                    at,
                );
            }
            if q.spark.is_empty() && !hidden {
                let day = i.source.market_grid(&i.symbol).trading_day(at);
                q.spark = self
                    .bottom
                    .quotes
                    .trails
                    .entry(i.key())
                    .or_default()
                    .observe(day, at, price);
            }
        }
    }

    fn bar_lists(&mut self, bar: &Bar, data: &mut Snapshot) {
        let editing = self.bottom.ui.editing();
        let selection = bar
            .blocks
            .iter()
            .filter(|b| {
                b.shown(data.tray.open) && matches!(b.kind, Kind::Watchlist | Kind::Breadth)
            })
            .map(|b| b.list)
            .collect::<Vec<_>>();
        let state = &mut self.bottom.quotes;
        if !editing && selection.is_empty() {
            state.lists = None;
            return;
        }
        // A changed selection must never borrow another block's list. If
        // a writer is busy, keep a matching snapshot and retry next frame.
        if state
            .lists
            .as_ref()
            .is_some_and(|old| old.editing != editing || old.selection != selection)
        {
            state.lists = None;
        }
        if state
            .lists
            .as_ref()
            .is_none_or(|old| !recent(old.at, data.now))
            && let Ok(watchlist) = self.watchlist.try_lock()
        {
            let favorites = watchlist.favorites();
            let mut rows = Vec::new();
            let mut names = HashMap::new();
            for list in watchlist.lists() {
                if !editing
                    && !selection
                        .iter()
                        .any(|id| id.unwrap_or(favorites) == list.id)
                {
                    continue;
                }
                let instruments = list
                    .instruments()
                    .filter(|i| i.card.is_none())
                    .take(if editing { 2048 } else { SMALL_LIST + 1 })
                    .map(|i| {
                        if editing {
                            names.insert(i.instrument.key(), i.shown_name().to_owned());
                        }
                        i.instrument.clone()
                    })
                    .collect();
                rows.push((list.id, list.name.clone(), instruments));
            }
            rows.sort_by_key(|(id, _, _)| *id != favorites);
            state.scan.follow_lists(watchlist.lists());
            state.lists = Some(Lists {
                at: data.now,
                selection,
                editing,
                rows,
                names,
                chart_only: Vec::new(),
            });
        }
        if let Some(lists) = &mut state.lists {
            if editing {
                data.lists = std::mem::take(&mut lists.rows);
                data.names = std::mem::take(&mut lists.names);
            } else {
                data.lists.clone_from(&lists.rows);
            }
        }
    }

    pub(super) fn bar_quotes(&mut self, bar: &Bar, data: &mut Snapshot) {
        let editing = self.bottom.ui.editing();
        self.bottom.quotes.scan.retain(&bar.blocks, data.tray);
        self.bar_lists(bar, data);
        if editing {
            for chart in self.charts.iter().filter(|c| c.is_market()) {
                let instrument = Self::chart_instrument(chart);
                if let Entry::Vacant(name) = data.names.entry(instrument.key()) {
                    if let Some(lists) = &mut self.bottom.quotes.lists {
                        lists.chart_only.push(name.key().clone());
                    }
                    name.insert(chart.display_title());
                }
                data.charts.push(instrument);
            }
        }
        let blocks = bar
            .blocks
            .iter()
            .filter(|b| editing || b.shown(data.tray.open));
        let mut cache = HashMap::new();
        for b in blocks {
            let funds;
            let instruments = match b.kind {
                Kind::Quotes => &b.picks[..],
                Kind::Sectors => {
                    funds = FUNDS.map(|s| InstrumentId::new(DataSource::Yahoo, s));
                    &funds[..]
                }
                Kind::Watchlist | Kind::Breadth => {
                    let Some((id, _, list)) = data
                        .lists
                        .iter()
                        .find(|(id, _, _)| b.list.is_none_or(|v| v == *id))
                    else {
                        continue;
                    };
                    if list.len() > SMALL_LIST {
                        let result = self
                            .screener
                            .completed_rows(|source, at, rows| {
                                if at > data.now {
                                    return None;
                                }
                                if let Some(hit) = self.bottom.quotes.scan.current(
                                    b,
                                    *id,
                                    source,
                                    at,
                                    data.tray.is_full(),
                                ) {
                                    return Some(hit);
                                }
                                let watchlist = self.watchlist.try_lock().ok()?;
                                let selected = watchlist.lists().iter().find(|l| l.id == *id)?;
                                Some(self.bottom.quotes.scan.read(
                                    b,
                                    selected,
                                    source,
                                    at,
                                    rows,
                                    data.tray.is_full(),
                                ))
                            })
                            .flatten();
                        if let Some((counts, quotes)) = result {
                            data.lists_used.insert(b.id, counts);
                            data.quotes
                                .insert(b.id, quotes.iter().take(MAX_PICKS).cloned().collect());
                            if data.tray.is_full() {
                                data.tray_scans.insert(b.id, quotes);
                            }
                        } else {
                            data.lists_used.insert(
                                b.id,
                                crate::ui::workspace::bottom_bar::Coverage {
                                    scanned: true,
                                    ..Default::default()
                                },
                            );
                        }
                        continue;
                    }
                    list.as_slice()
                }
                _ => continue,
            };
            let mut seen = HashSet::new();
            let mut quotes = instruments
                .iter()
                .filter(|i| super::scan::include(b.kind, i) && seen.insert(i.key()))
                .map(|i| {
                    cache
                        .entry(i.key())
                        .or_insert_with(|| {
                            let now = data.now;
                            let mut q = read(
                                i.clone(),
                                self.quote_book.get_at_chart(i, now).unwrap_or_default(),
                                now,
                            );
                            self.sample_bar_quote(&mut q, bar.hidden);
                            q
                        })
                        .clone()
                })
                .collect::<Vec<_>>();
            if matches!(b.kind, Kind::Watchlist | Kind::Breadth | Kind::Sectors) {
                let at = quotes
                    .iter()
                    .filter(|q| q.percent.is_some())
                    .filter_map(|q| q.as_of)
                    .min();
                data.lists_used.insert(
                    b.id,
                    super::scan::coverage(&quotes, quotes.len(), false, at),
                );
            }
            match b.kind {
                Kind::Watchlist => rank(&mut quotes, b.direction),
                // Partial sector coverage can still fill the heat map, but
                // cannot determine the strongest and weakest of all eleven.
                Kind::Sectors if quotes.iter().all(|q| q.percent.is_some()) => {
                    quotes.sort_by(|a, b| {
                        b.percent
                            .unwrap_or(f64::NEG_INFINITY)
                            .total_cmp(&a.percent.unwrap_or(f64::NEG_INFINITY))
                    });
                    if let Some(last) = quotes.iter().rposition(|q| q.percent.is_some())
                        && last > 1
                    {
                        quotes.swap(1, last);
                    }
                }
                _ => (),
            }
            data.quotes.insert(b.id, quotes);
        }
        if data.tray.is_full()
            && !data.private
            && bar
                .blocks
                .iter()
                .any(|b| b.visible && b.kind == Kind::Holdings)
            && let Some(portfolio) = &data.portfolio
        {
            // Share observations with any matching pinned or watchlist row.
            // A portfolio spark must never require another quote line.
            for mover in &portfolio.movers {
                cache
                    .entry(mover.quote.instrument.key())
                    .or_insert_with(|| {
                        let mut q = mover.quote.clone();
                        self.sample_bar_quote(&mut q, bar.hidden);
                        q
                    });
            }
        }
        self.bottom
            .quotes
            .trails
            .retain(|key, _| cache.contains_key(key));
        self.bottom
            .quotes
            .sparks
            .retain(|key, value| cache.contains_key(key) && value.bars.strong_count() > 0);
        if editing || data.tray.open {
            data.catalog = cache;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trails_do_not_make_ticks_up_or_mix_days_or_future_data() {
        let mut trace = Trail::default();
        assert!(trace.observe(1, 60001, 10.).is_empty());
        assert!(trace.observe(1, 60001, 11.).is_empty());
        assert_eq!(trace.observe(1, 60002, 12.), vec![11., 12.]);
        assert_eq!(trace.observe(1, 60003, 13.), vec![11., 13.]);
        assert!(trace.observe(1, 59999, 1.).is_empty());
        let mut marks = Vec::new();
        for j in 2..720 {
            marks = trace.observe(1, j * 60_000, j as f64);
        }
        assert_eq!(marks.len(), 48);
        assert_eq!(marks.first(), Some(&11.));
        assert_eq!(marks.last(), Some(&719.));
        assert!(trace.observe(2, 86_400_000, 5.).is_empty());
    }
}
