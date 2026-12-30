//! Build the filtered sections and page boundaries once. A quote revision can change
//! the ranking inside a section, never the page boundaries or a manual tie-break.
use super::*;
use crate::model::watchlist::{
    WatchlistEntry,
    layout::{self, Pages},
};
use crate::ui::watchlist::{
    appearance::{Column, Field},
    company::uses_company,
    values::{Reading, Revisions, SortValue},
};
use local_charts_market_core::market::quote::BrokerLevels;
use std::cmp::Ordering;
use std::ops::Range;

#[derive(Default)]
pub(super) struct Plan {
    source: Option<Source>,
    pub rows: Vec<Row>,
    pub pages: Option<Pages>,
    pub count: usize,
    ranks: HashMap<EntryId, Rank>,
    sections: Vec<Range<usize>>,
    revision: Option<(Revisions, Option<Day>)>,
    chart_quotes: Vec<(InstrumentId, WatchlistQuote)>,
    prices: PriceWindow,
    pub generation: u64,
    pub offsets: Vec<f32>,
    height: f32,
}

/// Bid and ask snapshots share a trading phase, so the oldest one lapses first.
/// Profit uses the trade's own time as well. A backwards clock invalidates either sort.
#[derive(Default)]
struct PriceWindow {
    sampled_ms: i64,
    oldest: Option<BrokerLevels>,
    next_change_ms: Option<i64>,
}

impl PriceWindow {
    fn changes_at(&mut self, at: i64) {
        if at > self.sampled_ms && self.next_change_ms.is_none_or(|next| at < next) {
            self.next_change_ms = Some(at);
        }
    }

    fn include_position(&mut self, quote: &WatchlistQuote, id: &InstrumentId) {
        if let Some(window) = quote.position_window(id.source) {
            self.changes_at(*window.start());
            if let Some(after) = window.end().checked_add(1) {
                self.changes_at(after);
            }
        }
    }

    fn include(&mut self, quote: &WatchlistQuote) {
        if let Some(levels) = quote.broker_levels_at(self.sampled_ms) {
            if self
                .oldest
                .is_none_or(|held| levels.delivery.received_at_ms < held.delivery.received_at_ms)
            {
                self.oldest = Some(levels);
            }
        } else if let Some(levels) = &quote.broker_levels {
            self.changes_at(levels.delivery.received_at_ms);
        }
    }

    fn current(&self, now_ms: i64) -> bool {
        now_ms >= self.sampled_ms
            && self.oldest.is_none_or(|levels| levels.current_at(now_ms))
            && self.next_change_ms.is_none_or(|at| now_ms < at)
    }
}

fn sort_revision(
    input: &WatchlistSidebarInput,
    extra: Option<(Column, bool)>,
) -> Option<(Revisions, Option<Day>)> {
    let mut revision = input.extra.revision?;
    let mut needs = Needs::default();
    if let Some((column, _)) = extra {
        needs.include(column);
    }
    let field = extra.map(|(column, _)| column.field);
    if field.is_some_and(|f| !f.uses_prices() && f != Field::Note) {
        revision.quotes = 0;
    }
    if !needs.positions {
        revision.positions = 0;
    }
    if !matches!(field, Some(Field::Alerts | Field::Note)) {
        revision.alerts = 0;
    }
    // Volume also falls back to the daily bars when the month is unavailable.
    if needs.daily == 0 && !matches!(field, Some(Field::AverageVolume | Field::RelativeVolume)) {
        revision.daily = 0;
    }
    if !needs.day {
        revision.intraday = 0;
    }
    if !needs.month {
        revision.month = 0;
    }
    if !field.is_some_and(uses_company) {
        revision.company = 0;
    }
    let dated = field.is_some_and(|f| {
        uses_company(f) && !matches!(f, Field::Reported(_) | Field::Eps | Field::Shares)
    });
    Some((revision, dated.then_some(input.today)))
}

struct Source {
    list: EntryId,
    entries: Vec<WatchlistEntry>,
    pages: watchlist::PageSettings,
    sort: WatchlistSort,
    extra: Option<(Column, bool)>,
    filter: Filter,
    flags: Option<Flags>,
}

struct Rank {
    value: Option<SortValue>,
    manual: usize,
    settled: bool,
}

impl Rank {
    fn cmp(&self, other: &Self, ascending: bool) -> Ordering {
        match (&self.value, &other.value) {
            (Some(a), Some(b)) => {
                if ascending {
                    a.cmp(b)
                } else {
                    b.cmp(a)
                }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
        .then_with(|| self.manual.cmp(&other.manual))
    }
}

impl Plan {
    pub fn refresh(
        &mut self,
        list: &Watchlist,
        filter: &Filter,
        input: &WatchlistSidebarInput,
        extra: Option<(Column, bool)>,
        height: f32,
    ) {
        let sort = list.display.sort;
        let pages = list.display.pages;
        let flags = filter.flag.map(|_| input.flags);
        // A fold or a company name can change without updating the document's timestamp.
        let rebuild = !self.source.as_ref().is_some_and(|s| {
            s.list == list.id
                && s.pages == pages
                && s.sort == sort
                && s.extra == extra
                && s.filter == *filter
                && s.entries == list.entries
                && s.flags.as_ref() == flags
        });
        if rebuild {
            self.source = Some(Source {
                list: list.id,
                entries: list.entries.clone(),
                pages,
                sort,
                extra,
                filter: filter.clone(),
                flags: flags.cloned(),
            });
            self.generation = self.generation.wrapping_add(1);
            // Ranked below, as quotes arrive. A sorted list in pages is one sequence without
            // its sections (`layout::ignores_sections`), whatever column it is sorted by.
            let ranked = extra.is_some() || sort.key.live();
            self.rows = if ranked && pages.enabled {
                list.instruments()
                    .filter(|item| layout::matches(item, filter, input.flags))
                    .map(|item| Row::Instrument {
                        item: item.clone(),
                        section_id: None,
                    })
                    .collect()
            } else {
                let sort = if ranked { WatchlistSort::MANUAL } else { sort };
                layout::rows(list, filter, input.flags, sort, input.quote)
            };
            self.pages = Some(Pages::new(&self.rows, pages));
            self.sections.clear();
            self.ranks.clear();
            self.count = 0;
            let mut start = 0;
            for (i, row) in self.rows.iter().enumerate() {
                if matches!(row, Row::Instrument { .. }) {
                    self.count += 1;
                } else {
                    if start < i {
                        self.sections.push(start..i);
                    }
                    start = i + 1;
                }
            }
            if start < self.rows.len() {
                self.sections.push(start..self.rows.len());
            }
            if extra.is_some() || sort.key.live() {
                for (manual, item) in list.instruments().enumerate() {
                    self.ranks.insert(
                        item.id,
                        Rank {
                            manual,
                            value: None,
                            settled: false,
                        },
                    );
                }
            }
        }
        if rebuild || self.height != height {
            self.height = height;
            self.offsets.clear();
            let mut y = 0.0;
            self.offsets.push(y);
            for row in &self.rows {
                y += match row {
                    Row::Instrument { .. } => height,
                    Row::Section { .. } => style::SECTION_HEIGHT,
                    Row::EmptySection { .. } => style::EMPTY_HEIGHT,
                };
                self.offsets.push(y);
            }
        }
        if self.ranks.is_empty() {
            return;
        }
        let revision = sort_revision(input, extra);
        let now_ms = input.extra.now_ms.unwrap_or_else(crate::clock::now_ms);
        let field = extra.map(|(column, _)| column.field);
        let levels = matches!(
            field,
            Some(Field::Bid | Field::Ask | Field::Spread | Field::Previous)
        );
        if !rebuild
            && revision.is_some()
            && self.revision == revision
            && (!(levels || field == Some(Field::Profit)) || self.prices.current(now_ms))
            // A chart can stop pricing its row on a closed session or a sleeping
            // tab, and resume without a new tick. Check only those few markets.
            && self.chart_quotes.iter().all(|(id, quote)| (input.quote)(id).as_ref() == Some(quote))
        {
            return;
        }
        self.revision = revision;
        self.chart_quotes.clear();
        self.prices = PriceWindow {
            sampled_ms: now_ms,
            ..Default::default()
        };
        let prices = field.is_none_or(Field::uses_prices);
        let chart_prices = prices
            && field.map_or(Some(sort.key), Field::sort_key) != Some(WatchlistSortKey::Volume);
        let ascending = extra.map_or(sort.ascending, |(_, up)| up);
        for section in &self.sections {
            let rows = &mut self.rows[section.clone()];
            let mut changed = None;
            let mut several = false;
            for (index, row) in rows.iter().enumerate() {
                let Row::Instrument { item, .. } = row else {
                    continue;
                };
                let rank = self.ranks.get_mut(&item.id).unwrap();
                let quote = if prices || field == Some(Field::Note) {
                    (input.quote)(&item.instrument)
                } else {
                    None
                };
                let q = quote.as_ref();
                if let Some(q) = q {
                    if levels {
                        self.prices.include(q);
                    } else if field == Some(Field::Profit) {
                        self.prices.include_position(q, &item.instrument);
                    }
                }
                let settled = sort.key == WatchlistSortKey::Volume
                    && extra.is_none()
                    && q.is_some_and(|q| q.last.is_some() && q.volume.is_none());
                if rank.settled != settled {
                    self.generation = self.generation.wrapping_add(1);
                }
                rank.settled = settled;
                let value = if let Some((column, _)) = extra {
                    Reading::new(input, item, q).value(column)
                } else {
                    super::super::values::basic_sort(&item.instrument, q, sort.key)
                };
                if chart_prices
                    && let Some(quote) = quote
                    && input
                        .extra
                        .charted
                        .is_some_and(|has_chart| has_chart(&item.instrument))
                {
                    self.chart_quotes.push((item.instrument.clone(), quote));
                }
                if value != rank.value {
                    rank.value = value;
                    several |= changed.replace(index).is_some();
                }
            }
            let Some(at) = changed else { continue };
            let rank = |row: &Row| &self.ranks[&row.entry_id().unwrap()];
            let compare = |a: &Row, b: &Row| rank(a).cmp(rank(b), ascending);
            // For one changed quote the rest is still ordered. Move that row only.
            if !several {
                let before = rows[..at].partition_point(|r| compare(r, &rows[at]).is_lt());
                if before < at {
                    rows[before..=at].rotate_right(1);
                } else {
                    let after = rows[at + 1..].partition_point(|r| compare(r, &rows[at]).is_lt());
                    if after == 0 {
                        continue;
                    }
                    rows[at..=at + after].rotate_left(1);
                }
            } else if !rows.is_sorted_by(|a, b| !compare(a, b).is_gt()) {
                rows.sort_unstable_by(compare);
            } else {
                continue;
            }
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn live(&self) -> bool {
        self.source.as_ref().is_some_and(|s| {
            s.extra
                .map_or(s.sort.key.live(), |(c, _)| c.field.uses_prices())
        })
    }

    pub fn settled(&self, id: EntryId) -> bool {
        self.ranks.get(&id).is_some_and(|r| r.settled)
    }

    pub fn visible(&self, page: Range<usize>, top: f32, bottom: f32) -> Range<usize> {
        let y = &self.offsets[page.clone()];
        let origin = self.offsets[page.start];
        let start = if top + origin >= self.offsets[page.end] {
            y.len()
        } else {
            y.partition_point(|v| *v <= origin + top).saturating_sub(1)
        };
        let end = y.partition_point(|v| *v < origin + bottom);
        page.start + start..page.start + end.max(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::watchlist::{PageSettings, WatchlistSection};
    use crate::ui::watchlist::values::Extra;
    use local_charts_market_core::DataSource;
    use std::cell::Cell;

    fn sample() -> Watchlist {
        let mut list = Watchlist::new("Prices");
        list.display.pages = PageSettings::paged(5);
        for n in 0..34 {
            if n == 8 || n == 25 {
                list.entries
                    .push(WatchlistEntry::Section(WatchlistSection::new(
                        n.to_string(),
                    )));
            }
            let symbol = format!("ABC{n}");
            list.push_unchecked(WatchlistInstrument::from_market(
                DataSource::Alpaca,
                &symbol,
                &symbol,
            ));
        }
        list
    }

    fn arrange(
        plan: &mut Plan,
        list: &Watchlist,
        filter: &Filter,
        quotes: &HashMap<String, WatchlistQuote>,
        revision: u64,
        extra: Option<(Column, bool)>,
    ) -> usize {
        arrange_at(plan, list, filter, quotes, revision, extra, 0)
    }

    fn arrange_at(
        plan: &mut Plan,
        list: &Watchlist,
        filter: &Filter,
        quotes: &HashMap<String, WatchlistQuote>,
        revision: u64,
        extra: Option<(Column, bool)>,
        second: i64,
    ) -> usize {
        arrange_with(
            plan,
            list,
            filter,
            quotes,
            extra,
            Extra {
                revision: Some(Revisions {
                    quotes: revision,
                    ..Default::default()
                }),
                now_ms: Some(second * 1000),
                ..Default::default()
            },
        )
    }

    fn arrange_with(
        plan: &mut Plan,
        list: &Watchlist,
        filter: &Filter,
        quotes: &HashMap<String, WatchlistQuote>,
        extra: Option<(Column, bool)>,
        data: Extra,
    ) -> usize {
        let read = Cell::new(0);
        let input = WatchlistSidebarInput {
            today: crate::model::chart::events::new_york(data.now_ms.unwrap_or_default()).0,
            extra: data,
            volume: &|_| None,
            fundamentals: &|_| None,
            lists: std::slice::from_ref(list),
            flags: &Flags::new(),
            trends: &HashMap::new(),
            quote: &|id| {
                read.set(read.get() + 1);
                quotes.get(&id.symbol).cloned()
            },
            focused_market: None,
            load_failed: false,
            error: None,
            import_report: None,
        };
        plan.refresh(list, filter, &input, extra, 30.0);
        if extra.is_none() {
            let expected = layout::rows(list, filter, input.flags, list.display.sort, &|id| {
                quotes.get(&id.symbol).cloned()
            });
            assert_eq!(plan.rows, expected);
            let pages = Pages::new(&expected, list.display.pages);
            for n in 0..pages.count() {
                assert_eq!(plan.pages.as_ref().unwrap().range(n), pages.range(n));
            }
        }
        read.get()
    }

    #[test]
    fn an_idle_second_does_not_reread_every_quote_for_a_price_sort() {
        let mut list = sample();
        list.display.sort = WatchlistSort {
            key: WatchlistSortKey::Last,
            ascending: true,
        };
        let mut plan = Plan::default();
        let quotes = HashMap::new();
        let filter = Filter::default();
        assert!(arrange(&mut plan, &list, &filter, &quotes, 1, None) > 0);
        assert_eq!(
            arrange_at(&mut plan, &list, &filter, &quotes, 1, None, 1),
            0
        );
        for field in [Field::Pe, Field::Distance] {
            let extra = Some((Column::new(field, true), true));
            assert!(arrange(&mut plan, &list, &filter, &quotes, 1, extra) > 0);
            assert_eq!(
                arrange_at(&mut plan, &list, &filter, &quotes, 1, extra, 1),
                0
            );
        }
    }

    fn first_symbol(plan: &Plan) -> &str {
        let Row::Instrument { item, .. } = &plan.rows[0] else {
            panic!()
        };
        &item.instrument.symbol
    }

    #[test]
    fn only_charted_prices_are_rechecked_for_a_sleeping_or_returning_tab() {
        let mut list = sample();
        list.display.sort = WatchlistSort {
            key: WatchlistSortKey::Last,
            ascending: true,
        };
        let mut plan = Plan::default();
        let mut quotes = HashMap::new();
        let mut update = |price| {
            for (symbol, last) in [("ABC0", 20.), ("ABC1", price)] {
                quotes.insert(
                    symbol.to_owned(),
                    WatchlistQuote {
                        last: Some(last),
                        ..Default::default()
                    },
                );
            }
            // The same published chart price can lapse and return with no book revision.
            arrange_with(
                &mut plan,
                &list,
                &Filter::default(),
                &quotes,
                None,
                Extra {
                    revision: Some(Revisions::default()),
                    charted: Some(&|id| id.symbol == "ABC1"),
                    ..Default::default()
                },
            )
        };
        assert_eq!(update(10.), 34);
        assert_eq!(update(10.), 1);
        update(30.);
        update(10.);
    }

    #[test]
    fn broker_levels_drop_in_order_of_expiry_even_without_a_new_quote() {
        use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};
        let list = sample();
        let mut plan = Plan::default();
        let now = 1_796_654_460_000; // 09:41 in New York
        let mut quotes = HashMap::new();
        for (symbol, bid, age) in [("ABC1", 10., 10_000), ("ABC2", 20., 0)] {
            let delivery = QuoteDelivery {
                kind: MarketDataKind::Realtime,
                received_at_ms: now - age,
            };
            quotes.insert(
                symbol.to_owned(),
                WatchlistQuote {
                    freshness: watchlist::quote::Freshness::Live,
                    delivery: Some(delivery),
                    broker_levels: BrokerLevels::new(Some(bid), None, None, delivery).map(Arc::new),
                    ..Default::default()
                },
            );
        }
        let mut update = |elapsed, first| {
            let reads = arrange_with(
                &mut plan,
                &list,
                &Filter::default(),
                &quotes,
                Some((Column::new(Field::Bid, true), true)),
                Extra {
                    revision: Some(Revisions::default()),
                    now_ms: Some(now + elapsed),
                    ..Default::default()
                },
            );
            assert_eq!(first_symbol(&plan), first);
            reads
        };
        update(0, "ABC1");
        assert_eq!(update(50_000, "ABC1"), 0);
        update(50_001, "ABC2");
        update(60_001, "ABC0");
        update(-1, "ABC1");
        update(50_001, "ABC2");
    }

    #[test]
    fn profit_sort_expires_with_the_broker_price_without_a_book_revision() {
        use crate::ui::watchlist::values::Position;
        use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};
        let now = 1_797_435_090_000;
        let mut list = Watchlist::new("Prices");
        let mut quotes = HashMap::new();
        for (symbol, last, age) in [("AAPL", 100., 0), ("MSFT", 90., 10_000)] {
            list.push_unchecked(WatchlistInstrument::from_market(
                DataSource::Ibkr,
                symbol,
                symbol,
            ));
            quotes.insert(
                symbol.to_owned(),
                WatchlistQuote {
                    freshness: watchlist::quote::Freshness::Delayed,
                    delayed: true,
                    last: Some(last),
                    timestamp_ms: Some(now - age - 900_000),
                    delivery: Some(QuoteDelivery {
                        kind: MarketDataKind::Delayed,
                        received_at_ms: now - age,
                    }),
                    ..Default::default()
                },
            );
        }
        let mut plan = Plan::default();
        let mut update = |elapsed, first| {
            let reads = arrange_with(
                &mut plan,
                &list,
                &Filter::default(),
                &quotes,
                Some((Column::new(Field::Profit, true), true)),
                Extra {
                    revision: Some(Revisions::default()),
                    now_ms: Some(now + elapsed),
                    positions: Some(&|_| Some(Position::manual(10., Some(950.)))),
                    ..Default::default()
                },
            );
            assert_eq!(first_symbol(&plan), first);
            reads
        };
        update(0, "MSFT");
        assert_eq!(update(50_000, "MSFT"), 0);
        update(50_001, "AAPL");
        update(0, "MSFT");
    }

    #[test]
    fn company_and_trend_arrivals_and_new_york_midnight_refresh_their_own_sort() {
        let list = sample();
        let mut plan = Plan::default();
        let id = list.instruments().nth(1).unwrap().instrument.key();
        let snapshot = crate::ui::fundamentals::sample::snapshot();
        // Midnight in New York, with the UTC date unchanged.
        let tomorrow: Day = "2026-12-08".parse().unwrap();
        let now = tomorrow.midnight_utc_ms() + 5 * 3_600_000 - 1;
        let expected = HashMap::from([(id.clone(), crate::model::chart::events::new_york(now).0)]);
        let trends = HashMap::from([(id, Trend::Ready(vec![1., 2.]))]);
        let mut update = |field, revision, now, first| {
            let mut column = Column::new(field, true);
            column.days = 1;
            let mut revisions = Revisions::default();
            if field == Field::Trend {
                revisions.intraday = revision;
            } else {
                revisions.company = revision;
            }
            arrange_with(
                &mut plan,
                &list,
                &Filter::default(),
                &HashMap::new(),
                Some((column, true)),
                Extra {
                    revision: Some(revisions),
                    now_ms: Some(now),
                    expected: Some(&expected),
                    known: Some(&|_| (revision > 0).then(|| snapshot.clone())),
                    intraday: (revision > 0).then_some(&trends),
                    ..Default::default()
                },
            );
            assert_eq!(first_symbol(&plan), first);
        };
        update(Field::Earnings, 0, now, "ABC0");
        update(Field::Earnings, 1, now, "ABC1");
        update(Field::Earnings, 1, now + 1, "ABC0");
        update(Field::Trend, 0, now, "ABC0");
        update(Field::Trend, 1, now, "ABC1");
    }

    #[test]
    fn incremental_order_matches_whole_list_even_for_missing_tied_and_changed_quotes() {
        let mut list = sample();
        let mut plan = Plan::default();
        let filter = Filter::default();
        for key in WatchlistSortKey::ALL {
            for ascending in [true, false] {
                list.display.sort = WatchlistSort { key, ascending };
                let mut quotes = HashMap::new();
                arrange(&mut plan, &list, &filter, &quotes, 0, None);
                for turn in 1..=49 {
                    let mut change = |n: u64| {
                        let symbol = format!("ABC{}", (n * 7) % 34);
                        let value = ((n * 3) % 9) as f64;
                        if n % 9 == 0 {
                            quotes.remove(&symbol);
                            return;
                        }
                        quotes.insert(
                            symbol,
                            WatchlistQuote {
                                last: Some(value),
                                change: Some(-value),
                                change_percent: Some(value - 2.0),
                                volume: (n % 5 != 0).then_some(value),
                                freshness: if n % 2 == 0 {
                                    watchlist::quote::Freshness::Delayed
                                } else {
                                    watchlist::quote::Freshness::Live
                                },
                                ..Default::default()
                            },
                        );
                    };
                    change(turn);
                    if turn % 5 == 0 {
                        change(turn + 12);
                    }
                    arrange(&mut plan, &list, &filter, &quotes, turn, None);
                    assert_eq!(arrange(&mut plan, &list, &filter, &quotes, turn, None), 0);
                }
            }
        }
    }

    #[test]
    fn a_fold_and_a_name_resolution_can_both_invalidate_the_plan_without_a_new_timestamp() {
        let mut list = sample();
        let mut plan = Plan::default();
        let quotes = HashMap::new();
        let mut filter = Filter::default();
        let mut update = |list: &Watchlist, filter: &Filter| {
            arrange(&mut plan, list, filter, &quotes, 0, None);
            plan.count
        };
        assert_eq!(update(&list, &filter), 34);
        if let WatchlistEntry::Section(section) = &mut list.entries[8] {
            section.is_collapsed = true;
        }
        assert_eq!(update(&list, &filter), 17);
        filter.text = "Renamed".into();
        assert_eq!(update(&list, &filter), 0);
        if let WatchlistEntry::Instrument(item) = &mut list.entries[10] {
            item.resolved_name = Some("Renamed".into());
        }
        assert_eq!(update(&list, &filter), 1);
    }

    #[test]
    fn a_new_column_sorts_the_whole_list_in_pages_and_inside_sections_when_scrolling() {
        let mut list = sample();
        let mut plan = Plan::default();
        let mut quotes = HashMap::new();
        for (symbol, note) in [("ABC2", "a10"), ("ABC7", "a2"), ("ABC15", "a1")] {
            quotes.insert(
                symbol.to_string(),
                WatchlistQuote {
                    note: Some(note.into()),
                    ..Default::default()
                },
            );
        }
        let extra = Some((Column::new(Field::Note, true), true));
        arrange(&mut plan, &list, &Filter::default(), &quotes, 0, extra);
        let ordered = |plan: &Plan| {
            plan.rows
                .iter()
                .filter_map(|r| match r {
                    Row::Instrument { item, .. } => Some(item.instrument.symbol.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(&ordered(&plan)[..3], &["ABC15", "ABC7", "ABC2"]);
        list.display.pages.enabled = false;
        arrange(&mut plan, &list, &Filter::default(), &quotes, 0, extra);
        assert_eq!(&ordered(&plan)[..3], &["ABC7", "ABC2", "ABC0"]);
        assert_eq!(ordered(&plan)[8], "ABC15");
        assert_eq!(plan.visible(0..5, 29.0, 61.0), 0..3);
        assert_eq!(plan.visible(5..8, 30.0, 60.0), 6..7);
        assert_eq!(plan.visible(5..8, 90.0, 120.0), 8..8);
    }
}
