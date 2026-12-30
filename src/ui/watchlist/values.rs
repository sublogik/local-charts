//! The same readings drive display and whole-list sort. A missing measurement sorts last.
//! All lookups are against local snapshots. None can subscribe to a market.
use super::appearance::{Column, Field};
use super::company::Company;
use super::sidebar::WatchlistSidebarInput;
use crate::model::PriceFormat;
use crate::model::alert::{AlertState, PriceAlert};
use crate::model::watchlist::quote::{self, Freshness, WatchlistQuote};
use crate::model::watchlist::{
    WatchlistColumn as Basic, WatchlistInstrument, WatchlistSortKey as Key, layout::natural_cmp,
};
use degenview_fundamentals::{Day, Snapshot};
use local_charts_market_core::{
    InstrumentId, Kline,
    market::trend::{DayVolume, Trend},
};
use std::{cmp::Ordering, collections::HashMap, sync::Arc};

pub(crate) use crate::ui::account::holdings::Position;

#[derive(Clone, Default)]
pub(crate) struct History {
    pub bars: Arc<[Kline]>,
    pub fetched_ms: i64,
}

const DAY: i64 = 86_400_000;

impl History {
    pub fn range(&self, days: u16) -> Option<(f64, f64)> {
        let newest = self.bars.last()?;
        let start = newest
            .open_time
            .saturating_sub(i64::from(days.checked_sub(1)?) * DAY);
        if days > 1 && self.bars.first()?.open_time > start {
            return None;
        }
        let first = self.bars.partition_point(|bar| bar.open_time < start);
        self.bars[first..]
            .iter()
            .map(|bar| (bar.low, bar.high))
            .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))
    }

    fn reference(&self, days: u16) -> Option<f64> {
        let end = self
            .bars
            .last()?
            .open_time
            .saturating_sub(i64::from(days) * DAY);
        let index = self.bars.partition_point(|bar| bar.open_time <= end);
        Some(self.bars.get(index.checked_sub(1)?)?.close)
    }

    fn average(&self, days: u16) -> Option<f64> {
        let start = self.bars.len().checked_sub(usize::from(days))?;
        Some(self.bars[start..].iter().map(|b| b.close).sum::<f64>() / f64::from(days))
    }
}

/// One union per visible grid and one for the sort key. Requests are made after
/// painting, even when the user scrolls, and never from a cell's format function.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    pub daily: u32,
    pub day: bool,
    pub month: bool,
    pub actions: bool,
    /// A release mark only needs the filing, not the full financial statements.
    pub filings: bool,
    pub facts: bool,
    pub positions: bool,
}

impl Needs {
    pub fn include(&mut self, column: Column) {
        let field = column.field;
        if field.needs_history() {
            let days = u32::from(column.days);
            let daily = match field {
                Field::Trend if days == 1 => {
                    self.day = true;
                    0
                }
                Field::Trend if days == 30 => {
                    self.month = true;
                    0
                }
                Field::RelativeVolume | Field::AverageVolume => {
                    self.month = true;
                    0
                }
                Field::PeriodChange | Field::Trend => days + 2,
                Field::Distance => days,
                Field::YearHigh | Field::YearLow => 366,
                _ => 2,
            };
            self.daily = self.daily.max(daily);
        }
        if super::company::uses_company(field) {
            self.actions |= matches!(field, Field::ExDate | Field::Dividend | Field::Yield);
            self.facts |= !matches!(field, Field::ExDate | Field::Dividend | Field::Earnings);
        }
        self.positions |= matches!(field, Field::Position | Field::Profit);
    }
}

/// The independent sources a column can read. An arrival for one column should
/// not make a large list sorted by a different one read every row again.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Revisions {
    pub quotes: u64,
    pub positions: u64,
    pub alerts: u64,
    pub daily: u64,
    pub intraday: u64,
    pub month: u64,
    pub company: u64,
}

#[derive(Default)]
pub(crate) struct Extra<'a> {
    pub revision: Option<Revisions>,
    pub now_ms: Option<i64>,
    pub charted: Option<&'a dyn Fn(&InstrumentId) -> bool>,
    pub intraday: Option<&'a HashMap<String, Trend>>,
    pub history: Option<&'a HashMap<String, History>>,
    pub positions: Option<&'a dyn Fn(&str) -> Option<Position>>,
    pub alerts: Option<&'a HashMap<String, Vec<PriceAlert>>>,
    pub known: Option<&'a dyn Fn(&InstrumentId) -> Option<Snapshot>>,
    pub headlines: Option<&'a dyn Fn(&InstrumentId) -> Option<crate::model::news::Briefs>>,
    pub rates: Option<&'a crate::model::alert::FxRates>,
    pub expected: Option<&'a HashMap<String, Day>>,
    pub charts: &'a [WatchlistInstrument],
}

#[derive(Debug, PartialEq)]
pub(super) enum SortValue {
    Number(f64),
    Text(String),
}

impl SortValue {
    pub fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => natural_cmp(a, b),
            (Self::Number(a), Self::Number(b)) => a.total_cmp(b),
            (Self::Number(_), _) => Ordering::Less,
            _ => Ordering::Greater,
        }
    }
}

fn number(value: Option<f64>) -> Option<SortValue> {
    value.filter(|v| v.is_finite()).map(SortValue::Number)
}

/// Matches layout::rows, including the provider's last *reported* status. The current
/// age changes while a row waits off-page and must not reshuffle it.
pub(super) fn basic_sort(
    id: &InstrumentId,
    quote: Option<&WatchlistQuote>,
    key: Key,
) -> Option<SortValue> {
    let q = quote?;
    number(match key {
        Key::Last => q.shown().last,
        Key::Change => q.shown().change,
        Key::ChangePercent => q.shown().change_percent,
        Key::Volume => q.volume,
        Key::ExtendedHours => Some(q.extended?.change().1),
        Key::Status => {
            let said = q.said();
            let status = if said == Freshness::Live && id.source.data_delay(&id.symbol).is_some() {
                Freshness::Delayed
            } else {
                said
            };
            Some(f64::from(status as u8))
        }
        _ => None,
    })
}

pub(crate) struct Reading<'a> {
    pub item: &'a WatchlistInstrument,
    pub quote: Option<&'a WatchlistQuote>,
    pub input: &'a WatchlistSidebarInput<'a>,
    pub key: String,
}

impl<'a> Reading<'a> {
    pub fn new(
        input: &'a WatchlistSidebarInput,
        item: &'a WatchlistInstrument,
        quote: Option<&'a WatchlistQuote>,
    ) -> Self {
        Self {
            item,
            input,
            quote: quote.filter(|_| item.card.is_none()),
            key: item.instrument.key(),
        }
    }

    pub fn history(&self) -> Option<&History> {
        self.input.extra.history?.get(&self.key)
    }

    pub fn volume(&self) -> Option<DayVolume> {
        (self.input.volume)(&self.item.instrument)
            .or_else(|| local_charts_market_core::market::trend::day_volume(&self.history()?.bars))
    }

    pub fn position(&self) -> Option<Position> {
        (self.input.extra.positions?)(&self.key)
    }

    pub fn position_price(&self) -> Option<f64> {
        let quote = self.quote?;
        let now_ms = self.input.extra.now_ms.unwrap_or_else(crate::clock::now_ms);
        quote
            .can_value_position(self.item.instrument.source, now_ms)
            .then(|| quote.shown().last)?
    }

    pub fn alerts(&self) -> &[PriceAlert] {
        self.input
            .extra
            .alerts
            .and_then(|alerts| alerts.get(&self.key))
            .map_or(&[], Vec::as_slice)
    }

    pub fn active_alerts(&self) -> usize {
        self.alerts()
            .iter()
            .filter(|a| a.state == AlertState::Active)
            .count()
    }

    pub fn trend(&self, days: u16) -> Option<std::borrow::Cow<'_, Trend>> {
        if days == 1 {
            return self
                .input
                .extra
                .intraday?
                .get(&self.key)
                .map(std::borrow::Cow::Borrowed);
        }
        if days == 30 {
            return self
                .input
                .trends
                .get(&self.key)
                .map(std::borrow::Cow::Borrowed);
        }
        let bars = &self.history()?.bars;
        let points = local_charts_market_core::market::trend::closes_within(bars, u32::from(days));
        Some(std::borrow::Cow::Owned(if points.len() > 1 {
            Trend::Ready(points)
        } else {
            Trend::Unavailable
        }))
    }

    pub(super) fn value(&self, column: Column) -> Option<SortValue> {
        let id = &self.item.instrument;
        let q = self.quote;
        let last = q.and_then(|q| q.shown().last);
        let levels =
            || q?.broker_levels_at(self.input.extra.now_ms.unwrap_or_else(crate::clock::now_ms));
        let difference = |a: f64, b: f64| {
            if column.percent {
                (b > 0.0).then(|| (a - b) / b * 100.0)
            } else {
                Some(a - b)
            }
        };
        if self.item.card.is_some() {
            return None;
        }
        number(match column.field {
            Field::Basic(Basic::Exchange) => {
                return Some(SortValue::Text(
                    id.source.name_beside(&id.symbol).to_owned(),
                ));
            }
            Field::Basic(Basic::Change | Basic::ChangePercent) => {
                let shown = q?.shown();
                if column.percent {
                    shown.change_percent
                } else {
                    shown.change
                }
            }
            Field::Basic(Basic::ExtendedHours) => {
                let (money, percent) = q?.extended?.change();
                Some(if column.percent { percent } else { money })
            }
            Field::Basic(c) => return basic_sort(id, q, c.sort_key()?),
            Field::Bid => levels()?.bid,
            Field::Ask => levels()?.ask,
            Field::Spread => {
                let levels = levels()?;
                difference(levels.ask?, levels.bid?)
            }
            Field::Previous => levels().and_then(|v| v.previous_close).or_else(|| {
                let q = q?;
                if let Some(ext) = q.extended {
                    return ext.previous_close;
                }
                (q.change_basis == Some(quote::ChangeBasis::PreviousClose))
                    .then_some(last? - q.shown().change?)
            }),
            Field::AverageVolume => Some(self.volume()?.average),
            Field::RelativeVolume => {
                let volume = self.volume()?;
                (volume.average > 0.0).then(|| volume.latest / volume.average)
            }
            Field::Open => Some(self.history()?.bars.last()?.open),
            Field::High => Some(self.history()?.bars.last()?.high),
            Field::Low => Some(self.history()?.bars.last()?.low),
            Field::YearHigh => Some(self.history()?.range(364)?.1),
            Field::YearLow => Some(self.history()?.range(364)?.0),
            Field::Distance => difference(last?, self.history()?.average(column.days)?),
            Field::PeriodChange => difference(last?, self.history()?.reference(column.days)?),
            Field::Trend => {
                let trend = self.trend(column.days)?;
                let Trend::Ready(points) = trend.as_ref() else {
                    return None;
                };
                let start = f64::from(*points.first()?);
                (start > 0.0).then_some(f64::from(*points.last()?) / start - 1.0)
            }
            Field::Position => Some(self.position()?.quantity),
            Field::Profit => self
                .position()?
                .profit(self.position_price()?, column.percent),
            Field::Alerts => self.input.extra.alerts.map(|_| self.active_alerts() as f64),
            Field::Note => {
                return self
                    .alerts()
                    .iter()
                    .find(|a| !a.note.trim().is_empty())
                    .map(|a| SortValue::Text(a.note.clone()))
                    .or_else(|| q?.note.clone().map(SortValue::Text));
            }
            field => {
                let snapshot = (self.input.extra.known?)(id)?;
                let currency = id.source.price_currency(&id.symbol);
                Company {
                    snapshot: &snapshot,
                    today: self.input.today,
                    price: last.map(|v| (v, currency.as_str())),
                    expected: self
                        .input
                        .extra
                        .expected
                        .and_then(|d| d.get(&self.key))
                        .copied(),
                }
                .figure(field)
            }
        })
    }

    pub fn text(&self, column: Column) -> (String, Option<f64>) {
        let id = &self.item.instrument;
        let format = PriceFormat::quoted(id.source, &id.symbol);
        let source = Some(id.source);
        let value = self.value(column);
        let n = match value {
            Some(SortValue::Number(n)) => n,
            Some(SortValue::Text(s)) => return (s, None),
            None => return (quote::MISSING.to_owned(), None),
        };
        let signed = matches!(
            column.field,
            Field::PeriodChange
                | Field::Distance
                | Field::Profit
                | Field::Basic(Basic::Change | Basic::ChangePercent | Basic::ExtendedHours)
        );
        let pct = matches!(
            column.field,
            Field::Yield | Field::EarningsYield | Field::FcfYield
        ) || matches!(column.field,Field::Reported(m) if m.percent())
            || column.field.unit_choice() && column.percent;
        let decimals = usize::from(column.decimals.unwrap_or(2).min(10));
        let digits = || {
            if signed {
                format!("{n:+.decimals$}")
            } else {
                format!("{n:.decimals$}")
            }
        };
        let text = match column.field {
            Field::Basic(Basic::Status) => self
                .quote
                .unwrap()
                .freshness
                .label_for(id.source.data_delay(&id.symbol))
                .to_owned(),
            Field::Earnings | Field::ExDate => {
                crate::ui::fundamentals::date(Day::from_epoch_days(n as i32))
            }
            Field::Alerts => n.to_string(),
            Field::RelativeVolume => format!("{}×", digits()),
            Field::Basic(Basic::Change | Basic::ChangePercent)
                if pct && column.decimals.is_none() =>
            {
                quote::percent_text(self.quote, source)
            }
            Field::Basic(Basic::Volume)
                if column.decimals.is_some()
                    && self.quote.is_some_and(|q| {
                        q.volume_kind
                            == Some(
                                local_charts_market_core::market::quote::VolumeKind::QuoteCurrency,
                            )
                    }) =>
            {
                crate::format::in_currency(&digits(), Some(&id.source.price_currency(&id.symbol)))
            }
            _ if pct => format!("{}%", digits()),
            _ if column.decimals.is_some() => digits(),
            Field::Basic(Basic::Last) => quote::last_text(self.quote, source, format),
            Field::Basic(Basic::Change | Basic::ChangePercent) => {
                quote::change_text(self.quote, source, format)
            }
            Field::Basic(Basic::Volume) => {
                quote::volume_text(self.quote, &id.source.price_currency(&id.symbol))
            }
            Field::Reported(metric) => metric.text(n),
            Field::Ev | Field::MarketCap | Field::Shares | Field::AverageVolume => {
                quote::compact_number(n)
            }
            Field::Bid
            | Field::Ask
            | Field::Spread
            | Field::Previous
            | Field::Open
            | Field::Low
            | Field::High
            | Field::YearLow
            | Field::YearHigh => format.format(n),
            Field::Position => n.to_string(),
            _ => digits(),
        };
        (text, Some(n))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_displayable_close_or_an_old_delayed_trade_cannot_set_profit() {
        use local_charts_market_core::DataSource;
        use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};
        let now = 1_797_435_090_000;
        let item = WatchlistInstrument::from_market(DataSource::Ibkr, "AAPL", "AAPL");
        let input = WatchlistSidebarInput {
            extra: Extra {
                positions: Some(&|_| Some(Position::manual(10., Some(950.)))),
                now_ms: Some(now),
                ..Default::default()
            },
            lists: &[],
            flags: &Default::default(),
            quote: &|_| None,
            trends: &HashMap::new(),
            focused_market: None,
            load_failed: false,
            error: None,
            import_report: None,
            fundamentals: &|_| None,
            today: crate::model::chart::events::new_york(now).0,
            volume: &|_| None,
        };
        let profit = Column::new(Field::Profit, true);
        for (freshness, timestamp_ms, expected) in [
            (Freshness::Delayed, Some(now - 86_400_000), None),
            (Freshness::PreviousClose, None, None),
            (Freshness::Delayed, Some(now - 900_000), Some(-50.)),
        ] {
            let quote = WatchlistQuote {
                last: Some(90.),
                freshness,
                timestamp_ms,
                delayed: true,
                previous_close_only: freshness == Freshness::PreviousClose,
                delivery: Some(QuoteDelivery {
                    kind: MarketDataKind::Delayed,
                    received_at_ms: now,
                }),
                ..Default::default()
            };
            let reading = Reading::new(&input, &item, Some(&quote));
            assert_eq!(reading.value(profit), expected.map(SortValue::Number));
            assert_eq!(quote.shown().last, Some(90.));
        }
    }

    #[test]
    fn only_figures_that_need_another_source_request_it() {
        let mut needs = Needs::default();
        for field in [
            Field::Basic(Basic::Last),
            Field::Bid,
            Field::Alerts,
            Field::Spread,
        ] {
            needs.include(Column::new(field, true));
        }
        assert_eq!(needs, Needs::default());
        let mut trend = Column::new(Field::Trend, true);
        trend.days = 1;
        needs.include(trend);
        assert!(needs.day && !needs.month && needs.daily == 0);
        needs.include(Column::new(Field::YearLow, true));
        needs.include(Column::new(Field::High, true));
        assert_eq!(needs.daily, 366);
        needs.include(Column::new(Field::ExDate, true));
        assert!(needs.actions && !needs.facts);
        needs.include(Column::new(Field::MarketCap, true));
        assert!(needs.facts);
        needs.include(Column::new(Field::Profit, true));
        assert!(needs.positions);
    }

    #[test]
    fn periods_use_calendar_days_but_moving_averages_take_trading_sessions() {
        let bars = [1, 2, 3, 6].map(|n| Kline {
            open_time: n * DAY,
            close_time: n * DAY + DAY - 1,
            high: n as f64 + 1.,
            low: n as f64 - 1.,
            open: n as f64,
            close: n as f64,
            volume: 2.,
        });
        let history = History {
            bars: bars.into(),
            fetched_ms: 7 * DAY,
        };
        assert_eq!(history.range(2), Some((5., 7.)));
        assert_eq!(history.range(7), None);
        assert_eq!(history.reference(2), Some(3.));
        assert_eq!(history.reference(4), Some(2.));
        assert_eq!(history.reference(6), None);
        assert_eq!(history.average(2), Some(4.5));
        assert_eq!(history.average(5), None);
    }
}
