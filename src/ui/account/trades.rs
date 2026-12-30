//! The Trades page: one scrolling list of every execution kept, by day, with the sums of the period
//! above it. Days fold, combos open into their legs, and thousands of rows cost no more than the ones
//! in view.

use super::list::{self, Cell, Column, Lead, ListState, RowLook, Rows};
use super::orders::{origin_hover, origin_tag};
use super::text::{self, Mask};
use super::{Look, Room, civil, clock_only};
use crate::host::account::{AccountHost, FlexProblem, TradeFeed};
use crate::i18n::{datetime, tr, tr_n};
use crate::model::portfolio::editor::parse_date_text;
use crate::model::timezone::effective_offset_secs;
use crate::store::trade::{Period, Totals, TradeIndex, TradeLine, TradeQuery, TradeSort};
use crate::trading::ibkr::contract::AssetKind;
use crate::trading::ibkr::event::Occasion;
use crate::trading::ibkr::trade::{Side, Trade};
use crate::ui::kit::{self, REGULAR, size};
use crate::ui::theme;
use eframe::egui::{self, Id, Ui};
use local_charts_market_core::InstrumentId;
use local_charts_market_core::calendar::days_from_civil;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

const DAY_MS: i64 = 86_400_000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Span {
    #[default]
    Today,
    Week,
    MonthToDate,
    Month,
    Quarter,
    YearToDate,
    Everything,
    Custom,
}

impl Span {
    const ALL: [Self; 8] = [
        Self::Today,
        Self::Week,
        Self::MonthToDate,
        Self::Month,
        Self::Quarter,
        Self::YearToDate,
        Self::Everything,
        Self::Custom,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Today => tr!("Today"),
            Self::Week => tr!("7 days"),
            Self::MonthToDate => tr!("This month"),
            Self::Month => tr!("30 days"),
            Self::Quarter => tr!("90 days"),
            Self::YearToDate => tr!("This year"),
            Self::Everything => tr!("All time"),
            Self::Custom => tr!("Custom dates"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Filter {
    #[default]
    All,
    Stocks,
    Options,
    Futures,
    Currencies,
    /// Expiries, exercises, assignments and reinvested dividends.
    Events,
}

impl Filter {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Stocks,
        Self::Options,
        Self::Futures,
        Self::Currencies,
        Self::Events,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => tr!("All types"),
            Self::Stocks => tr!("Stocks"),
            Self::Options => tr!("Options"),
            Self::Futures => tr!("Futures"),
            Self::Currencies => tr!("Currencies"),
            Self::Events => tr!("Expiries and dividends"),
        }
    }

    fn kinds(self) -> Vec<AssetKind> {
        match self {
            Self::All | Self::Events => Vec::new(),
            Self::Stocks => vec![AssetKind::Stock, AssetKind::Fund],
            Self::Options => vec![AssetKind::Option, AssetKind::FutureOption],
            Self::Futures => vec![AssetKind::Future],
            Self::Currencies => vec![AssetKind::Forex, AssetKind::Crypto],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Day(usize),
    Line(usize, usize),
    Leg(i64),
}

#[derive(Default)]
pub struct TradesState {
    pub list: ListState,
    span: Span,
    filter: Filter,
    summed: bool,
    pub search: String,
    /// The two ends of the custom dates, as the date picker writes them.
    from: String,
    to: String,
    feed: TradeFeed,
    folded: BTreeSet<i64>,
    opened: BTreeSet<i64>,
    /// The rows as they stand below each other, remade when the list or what is open changes.
    rows: Vec<Row>,
    made_of: Option<(Arc<TradeIndex>, u64)>,
    folds: u64,
    read: HashMap<i64, Arc<Trade>>,
}

impl TradesState {
    #[cfg(test)]
    pub(super) fn show_everything(&mut self) {
        self.span = Span::Everything;
    }

    pub fn sleep(&mut self) {
        self.feed.sleep();
        self.rows = Vec::new();
        self.made_of = None;
        self.read = HashMap::new();
    }
}

/// The first moment of the day `day` in the zone the interface writes times in.
fn midnight(day: i64) -> i64 {
    let near = day * DAY_MS - effective_offset_secs(day * DAY_MS) * 1_000;
    // Again with the offset in force there, for a day on which the clocks change.
    day * DAY_MS - effective_offset_secs(near) * 1_000
}

fn period(span: Span, custom: (&str, &str), now_ms: i64) -> Period {
    let offset = effective_offset_secs(now_ms);
    let today = (now_ms + offset * 1_000).div_euclid(DAY_MS);
    let (year, month, _) = civil(now_ms);
    let from = match span {
        Span::Today => midnight(today),
        Span::Week => midnight(today - 6),
        Span::MonthToDate => midnight(days_from_civil(year, month, 1)),
        Span::Month => midnight(today - 29),
        Span::Quarter => midnight(today - 89),
        Span::YearToDate => midnight(days_from_civil(year, 1, 1)),
        Span::Everything => 0,
        Span::Custom => parse_date_text(custom.0, offset).unwrap_or(0),
    };
    let to = match span {
        Span::Custom => parse_date_text(custom.1, offset).unwrap_or(i64::MAX),
        // A clock at IBKR that runs a little ahead still belongs to today.
        _ => i64::MAX,
    };
    Period {
        from_ms: from,
        to_ms: to,
    }
}

pub fn columns() -> Vec<(Column, bool)> {
    vec![
        (Column::figure("time", tr!("Time"), 78.0), true),
        (
            Column::new("instrument", tr!("Instrument"), 160.0).growing(1.4),
            true,
        ),
        (Column::new("side", tr!("Action"), 90.0), true),
        (Column::new("account", tr!("Account"), 90.0), true),
        (Column::figure("quantity", tr!("Quantity"), 74.0), true),
        (Column::figure("price", tr!("Price"), 80.0), true),
        (Column::new("currency", tr!("Currency"), 60.0), true),
        (Column::new("venue", tr!("Exchange"), 78.0), true),
        (Column::new("order", tr!("Order type"), 78.0), true),
        (Column::new("kind", tr!("Security type"), 70.0), true),
        (Column::figure("commission", tr!("Commission"), 96.0), true),
        (Column::figure("realized", tr!("Realized P&L"), 112.0), true),
    ]
}

fn sort_of(slug: &str) -> TradeSort {
    match slug {
        "instrument" => TradeSort::Instrument,
        "side" => TradeSort::Side,
        "account" => TradeSort::Account,
        "quantity" => TradeSort::Quantity,
        "price" => TradeSort::Price,
        "currency" => TradeSort::Currency,
        "venue" => TradeSort::Venue,
        "order" => TradeSort::OrderKind,
        "kind" => TradeSort::Kind,
        "commission" => TradeSort::Commission,
        "realized" => TradeSort::Realized,
        _ => TradeSort::Time,
    }
}

fn shown(look: &Look, summed: bool) -> Vec<Column> {
    let narrow = [
        "time",
        "instrument",
        "side",
        "quantity",
        "price",
        "realized",
    ];
    columns()
        .into_iter()
        .filter(|(column, default)| match look.room {
            Room::Small => narrow.contains(&column.slug),
            _ => look.shows(column.slug, *default),
        })
        .filter(|(column, _)| column.slug != "account" || look.accounts.len() > 1)
        .map(|(column, _)| if summed { column.unsortable() } else { column })
        .collect()
}

pub fn controls(ui: &mut Ui, state: &mut TradesState) {
    let now = crate::clock::now_ms();
    let spans = Span::ALL.map(Span::label);
    let mut span = state.span;
    menu(ui, "account-trades-span", &spans, &Span::ALL, &mut span);
    if span != state.span {
        if span == Span::Custom && state.from.is_empty() {
            let month = period(Span::Month, ("", ""), now).from_ms;
            state.from =
                crate::model::portfolio::editor::date_text(month, effective_offset_secs(month));
            state.to = crate::model::portfolio::editor::date_text(now, effective_offset_secs(now));
        }
        state.span = span;
    }
    if state.span == Span::Custom {
        let offset = effective_offset_secs(now);
        for (slug, value) in [("from", &mut state.from), ("to", &mut state.to)] {
            kit::date_picker::show(
                ui,
                Id::unique(("account-trades", slug)),
                value,
                offset,
                168.0,
                kit::date_picker::Look::Compact,
                false,
            );
        }
    }
    let filters = Filter::ALL.map(Filter::label);
    menu(
        ui,
        "account-trades-filter",
        &filters,
        &Filter::ALL,
        &mut state.filter,
    );
    kit::segmented(
        ui,
        Id::unique("account-trades-summed"),
        &[(false, tr!("Each trade")), (true, tr!("Summary"))],
        &mut state.summed,
    );
}

fn menu<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &'static str,
    labels: &[&str],
    values: &[T],
    chosen: &mut T,
) {
    let at = values.iter().position(|value| value == chosen).unwrap_or(0);
    ui.push_id(id, |ui| {
        crate::ui::portfolio::grid::dropdown(ui, labels[at], at > 0, 264.0, labels, |ui| {
            for (label, value) in labels.iter().zip(values) {
                if kit::header_controls::choice(ui, label, value == chosen) {
                    *chosen = *value;
                }
            }
        });
    });
}

/// What the page asked for: the chart of a trade's market, or the settings of Flex reports.
#[derive(Debug, PartialEq)]
pub enum Asked {
    Chart(InstrumentId),
    SetUpFlex,
}

pub fn show(
    ui: &mut Ui,
    state: &mut TradesState,
    host: &AccountHost,
    look: &Look,
) -> Option<Asked> {
    let now = crate::clock::now_ms();
    let query = TradeQuery {
        standing: look.standing,
        accounts: look.accounts.to_vec(),
        period: period(state.span, (&state.from, &state.to), now),
        search: state.search.trim().to_owned(),
        kinds: state.filter.kinds(),
        events: state.filter == Filter::Events,
        summed: state.summed,
        sort: state.list.sort.map(|(slug, way)| (sort_of(slug), way)),
    };
    let mut asked = None;
    if let Some(wish) = flex_band(ui, host, look, state.span) {
        asked = Some(wish);
    }
    let rect = ui.available_rect_before_wrap();
    if look.standing.is_none() {
        kit::empty_state(
            ui,
            rect,
            crate::ui::icons::Icon::Clock,
            tr!("Is this account live or paper?"),
            tr!("Trades are kept once you have answered above."),
        );
        return asked;
    }
    let Some(index) = state.feed.index(host, &query) else {
        kit::loading::message(ui, rect, tr!("Reading your trades…"));
        return asked;
    };
    totals(ui, &index.totals, look.mask);
    if index.days.is_empty() {
        let rect = ui.available_rect_before_wrap();
        let title = if query.search.is_empty() && state.filter == Filter::All {
            tr!("No trades in this period")
        } else {
            tr!("Nothing matches your search")
        };
        kit::empty_state(ui, rect, crate::ui::icons::Icon::Clock, title, "");
        return asked;
    }
    let is_current = state
        .made_of
        .as_ref()
        .is_some_and(|(made_of, folds)| Arc::ptr_eq(made_of, &index) && *folds == state.folds);
    if !is_current {
        state.rows = laid_out(&index, &state.folded, &state.opened);
        state.made_of = Some((Arc::clone(&index), state.folds));
    }
    let columns = shown(look, state.summed);
    let mut table = Table {
        index: &index,
        rows: &state.rows,
        folded: &state.folded,
        opened: &state.opened,
        read: &state.read,
        mask: look.mask,
        wanted: Vec::new(),
    };
    let output = list::show(
        ui,
        "account-trades",
        &columns,
        &mut state.list,
        &mut table,
        look,
    );
    let wanted = std::mem::take(&mut table.wanted);
    if let Some(row) = output.chart
        && let Some(instrument) = table.trade(row).and_then(|t| t.contract.instrument())
    {
        asked = Some(Asked::Chart(instrument));
    }
    if let Some(row) = output.toggled {
        let (set, key) = match state.rows[row] {
            Row::Day(day) => (&mut state.folded, index.days[day].day),
            Row::Line(day, line) => (&mut state.opened, first_id(&index.days[day].lines[line])),
            Row::Leg(_) => (&mut state.opened, None),
        };
        if let Some(key) = key {
            if !set.remove(&key) {
                set.insert(key);
            }
            state.folds += 1;
            ui.ctx().request_repaint();
        }
    }
    let read = state.feed.rows(host, &wanted);
    let more = read.len() != state.read.len() || read.keys().any(|id| !state.read.contains_key(id));
    state.read = read;
    if more {
        ui.ctx().request_repaint();
    }
    asked
}

/// The number a combo is remembered by: the first of its rows.
fn first_id(line: &TradeLine) -> Option<i64> {
    match line {
        TradeLine::Combo { whole, legs } => whole.iter().chain(legs).min().copied(),
        TradeLine::One(_) | TradeLine::Sum(_) => None,
    }
}

fn laid_out(index: &TradeIndex, folded: &BTreeSet<i64>, opened: &BTreeSet<i64>) -> Vec<Row> {
    let mut rows = Vec::new();
    for (at, day) in index.days.iter().enumerate() {
        if let Some(number) = day.day {
            rows.push(Row::Day(at));
            if folded.contains(&number) {
                continue;
            }
        }
        for (line_at, line) in day.lines.iter().enumerate() {
            rows.push(Row::Line(at, line_at));
            if let TradeLine::Combo { legs, .. } = line
                && first_id(line).is_some_and(|id| opened.contains(&id))
            {
                rows.extend(legs.iter().map(|id| Row::Leg(*id)));
            }
        }
    }
    rows
}

struct Table<'a> {
    index: &'a TradeIndex,
    rows: &'a [Row],
    folded: &'a BTreeSet<i64>,
    opened: &'a BTreeSet<i64>,
    read: &'a HashMap<i64, Arc<Trade>>,
    mask: Mask,
    wanted: Vec<i64>,
}

impl Table<'_> {
    fn line(&self, row: usize) -> Option<&TradeLine> {
        match self.rows[row] {
            Row::Line(day, line) => Some(&self.index.days[day].lines[line]),
            Row::Day(_) | Row::Leg(_) => None,
        }
    }

    /// The trade a row is of, or the first of them.
    fn trade(&self, row: usize) -> Option<&Arc<Trade>> {
        let id = match self.rows[row] {
            Row::Day(_) => return None,
            Row::Leg(id) => id,
            Row::Line(..) => match self.line(row)? {
                TradeLine::One(id) => *id,
                TradeLine::Sum(ids) => *ids.first()?,
                TradeLine::Combo { whole, legs } => *whole.first().or(legs.first())?,
            },
        };
        self.read.get(&id)
    }

    fn all(&self, ids: &[i64]) -> Option<Vec<&Trade>> {
        ids.iter()
            .map(|id| self.read.get(id).map(Arc::as_ref))
            .collect()
    }
}

impl Rows for Table<'_> {
    fn count(&self) -> usize {
        self.rows.len()
    }

    fn key(&self, row: usize) -> String {
        match self.rows[row] {
            Row::Day(day) => format!("day {:?}", self.index.days[day].day),
            Row::Leg(id) => id.to_string(),
            Row::Line(day, line) => match &self.index.days[day].lines[line] {
                TradeLine::One(id) => id.to_string(),
                TradeLine::Sum(ids) => format!("sum {:?}", ids.first()),
                combo => format!("combo {:?}", first_id(combo)),
            },
        }
    }

    fn look(&self, row: usize) -> RowLook {
        match self.rows[row] {
            Row::Day(at) => {
                let day = &self.index.days[at];
                let number = day.day.unwrap_or_default();
                let date = local_charts_market_core::calendar::civil_from_days(number);
                let mut notes = vec![Cell::new(tr_n!(
                    day.totals.trades as i64,
                    "{count} trade",
                    "{count} trades"
                ))];
                notes.extend(gains(&day.totals.realized, self.mask));
                RowLook::Heading {
                    open: !self.folded.contains(&number),
                    title: datetime::weekday_month_day(date, true),
                    notes,
                }
            }
            Row::Leg(_) => RowLook::Cells(Lead {
                indent: 2,
                open: None,
            }),
            Row::Line(..) => RowLook::Cells(Lead {
                indent: 0,
                open: self
                    .line(row)
                    .and_then(|line| first_id(line).map(|id| self.opened.contains(&id))),
            }),
        }
    }

    fn cell(&mut self, row: usize, column: &'static str) -> Cell {
        let leg;
        let line = match self.rows[row] {
            Row::Day(_) => return Cell::default(),
            Row::Leg(id) => {
                leg = TradeLine::One(id);
                &leg
            }
            Row::Line(day, line) => &self.index.days[day].lines[line],
        };
        let ids: Vec<i64> = match line {
            TradeLine::One(id) => vec![*id],
            TradeLine::Sum(ids) => ids.clone(),
            TradeLine::Combo { whole, legs } => whole.iter().chain(legs).copied().collect(),
        };
        if self.wanted.last() != ids.last() {
            self.wanted.extend(&ids);
        }
        match line {
            TradeLine::One(id) => self
                .read
                .get(id)
                .map_or_else(Cell::default, |trade| one(trade, column, self.mask)),
            TradeLine::Sum(ids) => self
                .all(ids)
                .map_or_else(Cell::default, |trades| summed(&trades, column, self.mask)),
            TradeLine::Combo { whole, legs } => match (self.all(whole), self.all(legs)) {
                (Some(whole), Some(legs)) => combo(&whole, &legs, column, self.mask),
                _ => Cell::default(),
            },
        }
    }

    fn has_chart(&self, row: usize) -> bool {
        self.trade(row)
            .is_some_and(|trade| trade.contract.instrument().is_some())
    }
}

fn action(trade: &Trade) -> Cell {
    let word = match trade.occasion {
        Occasion::Trade | Occasion::DividendReinvested => match trade.side {
            Side::Buy => tr!("Bought"),
            Side::Sell => tr!("Sold"),
        },
        Occasion::Expired => tr!("Expired"),
        Occasion::Assigned => tr!("Assigned"),
        Occasion::Exercised => tr!("Exercised"),
    };
    let ink = match (trade.occasion, trade.side) {
        (Occasion::Trade | Occasion::DividendReinvested, Side::Buy) => theme::up(),
        (Occasion::Trade | Occasion::DividendReinvested, Side::Sell) => theme::down(),
        _ => theme::text_secondary(),
    };
    Cell::new(word).ink(ink)
}

fn pending() -> Cell {
    Cell::quiet(tr!("Pending")).hover(tr!(
        "IBKR has not sent it yet. For some trades it comes with the next Flex report."
    ))
}

fn commission(amount: Option<f64>, currency: &str, mask: Mask) -> Cell {
    match amount {
        // Written as it changes the account: what is paid goes out.
        Some(paid) => Cell::new(mask.money(Some(-paid), currency)),
        None => pending(),
    }
}

fn one(trade: &Trade, column: &str, mask: Mask) -> Cell {
    match column {
        "time" => Cell::quiet(clock_only(trade.time_ms)),
        "instrument" => {
            let mut cell = Cell::new(trade.contract.name());
            if trade.occasion == Occasion::DividendReinvested {
                cell = cell.tag(tr!("Reinvested dividend"));
            }
            if trade.revision > 1 {
                cell = cell.tag(tr!("Corrected"));
            }
            cell.tags.extend(origin_tag(trade.origin));
            cell.hover = origin_hover(trade.origin);
            cell
        }
        "side" => action(trade),
        "account" => Cell::quiet(mask.account(&trade.account)),
        "quantity" => Cell::new(mask.quantity(trade.quantity)),
        "price" => Cell::new(text::price(Some(trade.price))),
        "currency" => Cell::quiet(trade.contract.id.currency.clone()),
        "venue" => Cell::quiet(trade.venue.clone()),
        "order" if trade.order_kind.is_empty() => {
            Cell::quiet(text::NONE).hover(tr!("It comes with the next Flex report"))
        }
        "order" => Cell::quiet(trade.order_kind.clone()),
        "kind" => Cell::quiet(trade.contract.kind.code()),
        // The legs carry a combo's cost.
        "commission" | "realized" if trade.is_summary() => Cell::quiet(text::NONE),
        "commission" => commission(trade.commission, &trade.commission_currency, mask),
        "realized" if trade.realized.is_none() && trade.commission.is_none() => pending(),
        "realized" => gain(trade.realized, &trade.contract.id.currency, mask),
        _ => Cell::default(),
    }
}

fn gain(amount: Option<f64>, currency: &str, mask: Mask) -> Cell {
    Cell::new(mask.gain(amount, currency)).ink(mask.tint(amount))
}

/// The sum of what every trade says, in the one currency they share; `None` where one is missing.
fn sum_of<'a>(
    trades: &[&'a Trade],
    read: impl Fn(&Trade) -> Option<f64>,
    unit: impl Fn(&'a Trade) -> &'a str,
) -> Option<(f64, &'a str)> {
    let first = unit(trades.first()?);
    let mut sum = 0.0;
    for trade in trades {
        if unit(trade) != first {
            return None;
        }
        sum += read(trade)?;
    }
    Some((sum, first))
}

fn costs(trades: &[&Trade], mask: Mask) -> Cell {
    match sum_of(
        trades,
        |trade| trade.commission,
        |trade| &trade.commission_currency,
    ) {
        Some((sum, unit)) => commission(Some(sum), unit, mask),
        None => pending(),
    }
}

fn results(trades: &[&Trade], mask: Mask) -> Cell {
    // A trade that only opened has no result and adds nothing.
    let closing: Vec<&Trade> = trades
        .iter()
        .filter(|trade| trade.realized.is_some())
        .copied()
        .collect();
    if trades.iter().any(|trade| trade.commission.is_none()) {
        return pending();
    }
    match sum_of(
        &closing,
        |trade| trade.realized,
        |trade| &trade.contract.id.currency,
    ) {
        Some((sum, unit)) => gain(Some(sum), unit, mask),
        None => Cell::quiet(text::NONE),
    }
}

/// All trades of an instrument on a day: what they come to, at the mean price of the larger side.
fn summed(trades: &[&Trade], column: &str, mask: Mask) -> Cell {
    let Some(first) = trades.first() else {
        return Cell::default();
    };
    if let [only] = trades {
        return one(only, column, mask);
    }
    let of = |side: Side| {
        trades.iter().filter(|trade| trade.side == side).fold(
            (0.0, 0.0),
            |(quantity, paid), trade| {
                (
                    quantity + trade.quantity,
                    paid + trade.quantity * trade.price,
                )
            },
        )
    };
    let (bought, sold) = (of(Side::Buy), of(Side::Sell));
    match column {
        "time" => Cell::default(),
        "instrument" => Cell::new(first.contract.name()).tag(tr_n!(
            trades.len() as i64,
            "{count} trade",
            "{count} trades"
        )),
        "side" => match (bought.0 > 0.0, sold.0 > 0.0) {
            (true, true) => Cell::quiet(tr!("Bought and sold")),
            _ => action(first),
        },
        "quantity" => match (bought.0 > 0.0, sold.0 > 0.0) {
            (true, true) => Cell::new(format!(
                "+{} −{}",
                mask.quantity(bought.0),
                mask.quantity(sold.0)
            )),
            (true, false) => Cell::new(mask.quantity(bought.0)),
            _ => Cell::new(mask.quantity(sold.0)),
        },
        "price" => {
            let mean = |(quantity, paid): (f64, f64)| (quantity > 0.0).then(|| paid / quantity);
            match (mean(bought), mean(sold)) {
                (Some(bought), Some(sold)) => Cell::new(format!(
                    "{} / {}",
                    text::price(Some(rounded(bought))),
                    text::price(Some(rounded(sold)))
                )),
                (one, other) => Cell::new(text::price(one.or(other).map(rounded))),
            }
            .hover(tr!("Mean price, by quantity"))
        }
        "venue" | "order" => {
            let word = |trade: &Trade| {
                if column == "venue" {
                    trade.venue.clone()
                } else {
                    trade.order_kind.clone()
                }
            };
            let held = word(first);
            if trades.iter().all(|trade| word(trade) == held) {
                one(first, column, mask)
            } else {
                Cell::quiet(tr!("Several"))
            }
        }
        "commission" => costs(trades, mask),
        "realized" => results(trades, mask),
        _ => one(first, column, mask),
    }
}

/// A mean has endless digits; a price has four at the most that matter.
fn rounded(mean: f64) -> f64 {
    (mean * 10_000.0).round() / 10_000.0
}

fn combo(whole: &[&Trade], legs: &[&Trade], column: &str, mask: Mask) -> Cell {
    let Some(first) = whole.first().or(legs.first()) else {
        return Cell::default();
    };
    let kinds: BTreeSet<i32> = legs.iter().map(|leg| leg.contract.id.conid).collect();
    match column {
        "instrument" => {
            let mut cell = Cell::new(first.contract.symbol.clone())
                .tag(tr!("Combo ({legs} legs)", legs = kinds.len()));
            cell.tags.extend(origin_tag(first.origin));
            cell.hover = origin_hover(first.origin);
            cell
        }
        "side" if whole.is_empty() => Cell::quiet(text::NONE),
        "quantity" if !whole.is_empty() => {
            Cell::new(mask.quantity(whole.iter().map(|trade| trade.quantity).sum()))
        }
        "price" if !whole.is_empty() => {
            let quantity: f64 = whole.iter().map(|trade| trade.quantity).sum();
            let paid: f64 = whole.iter().map(|t| t.quantity * t.price).sum();
            Cell::new(text::price(
                (quantity > 0.0).then(|| rounded(paid / quantity)),
            ))
        }
        // A report has no line for the whole, and the legs' sizes and prices do not add up to it.
        "quantity" | "price" => Cell::quiet(text::NONE),
        "kind" => Cell::quiet(AssetKind::Combo.code()),
        "commission" => costs(legs, mask),
        "realized" => results(legs, mask),
        _ => one(first, column, mask),
    }
}

fn gains(sums: &BTreeMap<String, f64>, mask: Mask) -> Vec<Cell> {
    sums.iter()
        .map(|(currency, amount)| gain(Some(*amount), currency, mask))
        .collect()
}

/// The sums of the whole period, each currency by itself.
fn totals(ui: &mut Ui, totals: &Totals, mask: Mask) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(14, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(16.0, 4.0);
                let word = |ui: &mut Ui, text: &str, ink| {
                    ui.label(kit::text(text, size::CALLOUT, REGULAR, ink));
                };
                word(
                    ui,
                    &tr!(
                        "{trades} trades: {bought} bought, {sold} sold",
                        trades = totals.trades,
                        bought = totals.bought,
                        sold = totals.sold
                    ),
                    theme::text_secondary(),
                );
                if !totals.commission.is_empty() {
                    let paid: Vec<String> = totals
                        .commission
                        .iter()
                        .map(|(currency, paid)| mask.money(Some(-paid), currency))
                        .collect();
                    word(ui, tr!("Commissions"), theme::text_secondary());
                    word(ui, &paid.join("  "), theme::text_primary());
                }
                if !totals.realized.is_empty() {
                    word(ui, tr!("Realized P&L"), theme::text_secondary());
                    for cell in gains(&totals.realized, mask) {
                        word(ui, &cell.text, cell.ink.unwrap_or(theme::text_primary()));
                    }
                }
                if totals.pending > 0 {
                    let text = tr_n!(
                        totals.pending as i64,
                        "Partial: {count} trade waits for its cost",
                        "Partial: {count} trades wait for their cost"
                    );
                    kit::status_badge(ui, &text, kit::Tone::Warning);
                }
            });
        });
    kit::panel_divider(ui);
}

/// What the reader cannot know, and what closes it.
fn flex_band(ui: &mut Ui, host: &AccountHost, look: &Look, span: Span) -> Option<Asked> {
    let flex = &look.view.flex;
    let mut asked = None;
    if flex.is_running {
        super::bands::band(ui, tr!("Fetching your Flex report…"), false, &[]);
    } else if let Some(problem) = flex.problem {
        let words = super::flex_form::problem(problem);
        let dismiss = tr!("Dismiss");
        // What can be done about it: a button that does nothing is worse than none.
        let needs_token = matches!(problem, FlexProblem::NoToken | FlexProblem::TokenNotKept);
        if flex.from_file {
            match super::bands::band(ui, &words, true, &[tr!("Open a Report File…"), dismiss]) {
                Some(0) => host.import_flex_file(),
                Some(_) => host.dismiss_flex_problem(),
                None => {}
            }
        } else if needs_token || !flex.settings.is_ready() {
            match super::bands::band(ui, &words, true, &[tr!("Set Up Flex Reports…"), dismiss]) {
                Some(0) => asked = Some(Asked::SetUpFlex),
                Some(_) => host.dismiss_flex_problem(),
                None => {}
            }
        } else if super::bands::band(ui, &words, true, &[tr!("Try Again")]).is_some() {
            host.fetch_flex();
        }
    } else if flex.settings.is_ready() {
        // Nothing to say: the button in the bar fetches.
    } else if span != Span::Today {
        let words = tr!(
            "Trader Workstation and IB Gateway only hand over the last trades. Local Charts keeps them from now on; a free Flex report brings the older ones."
        );
        let labels = [tr!("Set Up Flex Reports…")];
        if super::bands::band(ui, words, false, &labels).is_some() {
            asked = Some(Asked::SetUpFlex);
        }
    }
    let missing: usize = look
        .accounts
        .iter()
        .filter_map(|account| look.view.unwatched.get(account))
        .map(Vec::len)
        .sum();
    if missing > 0 && !flex.is_running {
        super::bands::band(
            ui,
            tr!(
                "Local Charts was not connected for a while. Trades from then may be missing until a Flex report covers it."
            ),
            false,
            &[],
        );
    }
    asked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::timezone::{ChartTimezone, with_timezone};

    #[test]
    fn a_period_begins_at_midnight_where_the_person_is() {
        let new_york = ChartTimezone::cities()
            .find(|zone| zone.iana_name() == Some("America/New_York"))
            .unwrap();
        with_timezone(new_york, || {
            let at = |text: &str| text.parse::<jiff::Timestamp>().unwrap().as_millisecond();
            let now = at("2026-03-10T03:00:00Z"); // 9 March, 23:00
            let from = |span| period(span, ("", ""), now).from_ms;
            assert_eq!(from(Span::Today), at("2026-03-09T04:00:00Z"));
            // The clocks went forward on the 8th.
            assert_eq!(from(Span::Week), at("2026-03-03T05:00:00Z"));
            assert_eq!(from(Span::YearToDate), at("2026-01-01T05:00:00Z"));
        });
    }

    #[test]
    fn a_summary_adds_nothing_up_that_does_not_belong_together() {
        let trade = |currency: &str, realized, commission| Trade {
            standing: crate::trading::ibkr::standing::Standing::Paper,
            account: crate::trading::ibkr::standing::AccountId::new("DU0000001"),
            base: "a".into(),
            revision: 1,
            source: Default::default(),
            perm_id: 0,
            contract: crate::trading::ibkr::contract::Contract {
                id: crate::trading::ibkr::contract::ContractId {
                    currency: currency.into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            side: Side::Sell,
            quantity: 1.0,
            price: 1.0,
            time_ms: 0,
            venue: String::new(),
            commission,
            commission_currency: currency.into(),
            realized,
            occasion: Occasion::Trade,
            order_kind: String::new(),
            origin: Default::default(),
        };
        let open = Mask(false);
        let usd = trade("USD", Some(5.0), Some(1.0));
        let opening = trade("USD", None, Some(1.0));
        let waiting = trade("USD", None, None);
        let cad = trade("CAD", Some(5.0), Some(1.0));
        assert_eq!(results(&[&usd, &opening], open).text, "+5.00 USD");
        assert_eq!(costs(&[&usd, &opening], open).text, "-2.00 USD");
        assert_eq!(costs(&[&usd, &waiting], open).text, tr!("Pending"));
        assert_eq!(results(&[&usd, &waiting], open).text, tr!("Pending"));
        assert_eq!(results(&[&usd, &cad], open).text, text::NONE);
    }
}
