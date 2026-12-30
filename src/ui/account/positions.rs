//! The Positions page: what is held, in which currency, and what it has brought.

use super::list::{self, Cell, Column, Lead, ListState, Rank, RowLook, Rows};
use super::text::{self, Mask};
use super::{Look, Room};
use crate::host::account::{Yearly, YearlyFigures};
use crate::i18n::{tr, tr_c};
use crate::trading::ibkr::balances::{Balances, Entry, Rates};
use crate::trading::ibkr::contract::AssetKind;
use crate::trading::ibkr::snapshot::{Position, ResultsIn};
use crate::trading::ibkr::standing::AccountId;
use crate::ui::{kit, theme};
use eframe::egui::{self, Ui};
use local_charts_market_core::InstrumentId;
use std::collections::BTreeMap;

/// How many positions a page can hold.
pub const PAGE_SIZES: [usize; 4] = [10, 25, 50, 100];

#[derive(Default)]
pub struct PositionsState {
    pub list: ListState,
    pub search: String,
    page: usize,
    yearly: Yearly,
    /// The positions drawn last, for the reader to keep current first.
    pub in_view: Vec<(AccountId, i32)>,
}

impl PositionsState {
    pub fn sleep(&mut self) {
        self.yearly = Yearly::default();
        self.in_view.clear();
    }
}

/// Every column with its name and whether it shows without being asked for.
pub fn columns() -> Vec<(Column, bool)> {
    vec![
        (
            Column::new("instrument", tr!("Instrument"), 150.0).growing(1.4),
            true,
        ),
        (Column::new("account", tr!("Account"), 90.0), true),
        (Column::figure("quantity", tr!("Position"), 72.0), true),
        (Column::figure("last", tr!("Last"), 104.0), true),
        (Column::figure("change", tr!("Chg %"), 74.0), true),
        (Column::figure("average", tr!("Avg price"), 84.0), true),
        (Column::figure("daily", tr!("Daily P&L"), 112.0), true),
        (
            Column::figure("daily_share", tr!("Daily % of account"), 80.0),
            true,
        ),
        (
            Column::figure("unrealized", tr!("Unrealized P&L"), 118.0),
            true,
        ),
        (
            Column::figure("unrealized_percent", tr!("Unrealized %"), 80.0),
            true,
        ),
        (Column::figure("realized", tr!("Realized P&L"), 108.0), true),
        (Column::figure("value", tr!("Market value"), 116.0), true),
        (Column::figure("cost", tr!("Cost basis"), 116.0), true),
        (Column::figure("volume", tr!("Avg volume"), 76.0), false),
        (Column::figure("low", tr!("52-week low"), 84.0), false),
        (Column::figure("high", tr!("52-week high"), 84.0), false),
    ]
}

fn shown(look: &Look) -> Vec<Column> {
    let narrow = ["instrument", "quantity", "last", "unrealized"];
    columns()
        .into_iter()
        .filter(|(column, default)| match look.room {
            Room::Small => narrow.contains(&column.slug),
            // In half a window the cost waits until it is asked for.
            Room::Middle => look.shows(column.slug, *default && column.slug != "cost"),
            Room::Large => look.shows(column.slug, *default),
        })
        .filter(|(column, _)| column.slug != "account" || look.accounts.len() > 1)
        .map(|(column, _)| column)
        .collect()
}

/// One position with everything its row shows worked out.
struct Line<'a> {
    position: &'a Position,
    name: String,
    instrument: Option<InstrumentId>,
    /// The currency the amounts are written in; empty where IBKR left it open.
    unit: String,
    /// The same for what was paid, which is always known.
    paid_unit: String,
    last: Option<f64>,
    change: Option<f64>,
    is_late: bool,
    daily: Option<f64>,
    daily_share: Option<f64>,
    unrealized: Option<f64>,
    realized: Option<f64>,
    value: Option<f64>,
    cost: Option<f64>,
    yearly: Option<YearlyFigures>,
    indent: usize,
}

/// What the rows need of each account.
struct Purse {
    rates: Rates,
    /// The account's worth when the day began.
    morning: Option<f64>,
}

fn purses(look: &Look) -> BTreeMap<AccountId, Purse> {
    look.view
        .snapshot
        .figures
        .iter()
        .map(|(account, figures)| {
            let now = Balances::of(figures)
                .entry(Entry::NetLiquidation)
                .map(|money| money.amount);
            let daily = figures.results.and_then(|results| results.daily);
            let purse = Purse {
                rates: Rates::of(figures),
                morning: now
                    .zip(daily)
                    .map(|(now, daily)| now - daily)
                    .filter(|worth| *worth > 0.0),
            };
            (account.clone(), purse)
        })
        .collect()
}

fn line<'a>(look: &Look, position: &'a Position, purse: Option<&Purse>) -> Line<'a> {
    let contract = &position.news.contract;
    let own = contract.id.currency.as_str();
    let base = purse.and_then(|purse| purse.rates.base.as_deref());
    let rate = purse.and_then(|purse| purse.rates.rate(own));
    let results_in = position.results_in(base, rate);
    let in_base = look.view.choices.in_base;
    // What one unit of the results is in the currency the page shows, and in the account's.
    let to_base = match results_in {
        Some(ResultsIn::Own) => rate,
        Some(ResultsIn::Base) => Some(1.0),
        None => None,
    };
    let (factor, unit) = match (results_in, in_base, rate) {
        (Some(ResultsIn::Own), false, _) => (1.0, own),
        (Some(ResultsIn::Own), true, Some(rate)) => (rate, base.unwrap_or(own)),
        (Some(ResultsIn::Own), true, None) => (1.0, own),
        (Some(ResultsIn::Base), true, _) => (1.0, base.unwrap_or("")),
        (Some(ResultsIn::Base), false, Some(rate)) => (1.0 / rate, own),
        (Some(ResultsIn::Base), false, None) => (1.0, base.unwrap_or("")),
        (None, _, _) => (1.0, ""),
    };
    let results = position.results.unwrap_or_default();
    // What the position is worth and its open result go with the quantity they were worked out for.
    let now = position.results_now().copied().unwrap_or_default();
    let amount = |figure: Option<f64>| figure.map(|figure| figure * factor);
    let (cost, paid_unit) = match (in_base, rate, base) {
        (true, Some(rate), Some(base)) => (position.cost_basis() * rate, base),
        _ => (position.cost_basis(), own),
    };
    let instrument = contract.instrument();
    let quote = instrument.as_ref().and_then(|id| {
        look.quotes
            .book
            .get(id)
            .filter(|quote| quote.can_value_position(id.source, super::now_ms()))
    });
    let shown = quote
        .as_ref()
        .map(|quote| quote.shown())
        .unwrap_or_default();
    // Without a quote, the price IBKR itself values the position at.
    let valued = || match results_in? {
        ResultsIn::Own => position.price(),
        ResultsIn::Base => Some(position.price()? / rate?),
    };
    Line {
        name: contract.name(),
        instrument,
        unit: unit.to_owned(),
        paid_unit: paid_unit.to_owned(),
        last: shown.last.or_else(valued),
        change: shown.change_percent,
        is_late: quote.is_some_and(|quote| {
            quote.delayed || quote.freshness == crate::model::watchlist::quote::Freshness::Delayed
        }),
        daily: amount(results.daily),
        daily_share: results
            .daily
            .zip(to_base)
            .zip(purse.and_then(|purse| purse.morning))
            .map(|((daily, rate), worth)| daily * rate / worth * 100.0),
        unrealized: amount(now.unrealized),
        realized: amount(results.realized),
        value: amount(now.value),
        cost: position.closed_ms.is_none().then_some(cost),
        yearly: None,
        indent: 0,
        position,
    }
}

#[cfg(test)]
#[test]
fn only_current_quotes_can_replace_a_position_valuation() {
    use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
    use crate::service::watchlist_quotes::{
        QuoteAccess, WatchlistQuoteBook, WatchlistQuoteCoordinator,
    };
    use crate::trading::ibkr::{
        contract::{Contract, ContractId},
        event::{PositionNews, Results},
    };
    use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};
    let mut position = Position::new(PositionNews {
        quantity: 10.,
        average_cost: 95.,
        contract: Contract {
            kind: AssetKind::Stock,
            symbol: "AAPL".into(),
            listing_exchange: "NASDAQ".into(),
            id: ContractId {
                currency: "USD".into(),
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    });
    let book = WatchlistQuoteBook::default();
    let quotes = QuoteAccess {
        coordinator: WatchlistQuoteCoordinator::offline(book.clone()),
        book,
    };
    let look = Look {
        view: &Default::default(),
        page: super::Page::Positions,
        mask: Mask(false),
        room: Room::Large,
        accounts: &[],
        standing: None,
        quotes: &quotes,
        quote_owner: 1,
    };
    let key = position.news.contract.instrument().unwrap().key();
    let now = crate::clock::now_ms();
    for freshness in [
        Freshness::Stale,
        Freshness::Frozen,
        Freshness::Unverified,
        Freshness::Delayed,
        Freshness::Live,
    ] {
        quotes.book.apply(
            [(
                key.clone(),
                WatchlistQuote {
                    last: Some(90.),
                    change_percent: Some(2.),
                    timestamp_ms: Some(now),
                    delayed: freshness == Freshness::Delayed,
                    delivery: Some(QuoteDelivery {
                        kind: if freshness == Freshness::Delayed {
                            MarketDataKind::Delayed
                        } else {
                            MarketDataKind::Realtime
                        },
                        received_at_ms: now,
                    }),
                    freshness,
                    ..Default::default()
                },
            )]
            .into(),
        );
        let row = line(&look, &position, None);
        assert_eq!(
            row.last,
            freshness.is_current().then_some(90.),
            "{freshness:?}"
        );
        assert_eq!(row.change, freshness.is_current().then_some(2.));
        assert_eq!(row.is_late, freshness == Freshness::Delayed);
    }

    position.results = Some(Results {
        quantity: Some(10.),
        value: Some(1_000.),
        unrealized: Some(50.),
        ..Default::default()
    });
    let mut rates = Rates::default();
    rates.base = Some("USD".into());
    let purse = Purse {
        rates,
        morning: None,
    };
    for (freshness, timestamp_ms, expected) in [
        (Freshness::PreviousClose, None, 100.),
        (Freshness::MarketClosed, None, 100.),
        (Freshness::Delayed, Some(now - 86_400_000), 100.),
        (Freshness::Delayed, None, 100.),
        (Freshness::Delayed, Some(now - 900_000), 90.),
    ] {
        let quote = WatchlistQuote {
            last: Some(90.),
            change_percent: Some(2.),
            freshness,
            timestamp_ms,
            previous_close_only: freshness != Freshness::Delayed,
            delayed: true,
            delivery: Some(QuoteDelivery {
                kind: MarketDataKind::Delayed,
                received_at_ms: now,
            }),
            ..Default::default()
        };
        quotes.book.apply([(key.clone(), quote)].into());
        let row = line(&look, &position, Some(&purse));
        assert_eq!(row.last, Some(expected), "{freshness:?} {timestamp_ms:?}");
        assert_eq!(row.change, (expected == 90.).then_some(2.));
        assert_eq!(row.is_late, expected == 90.);
    }
}

impl Line<'_> {
    /// Nothing is held of a closed position, so nothing was paid for it.
    fn average(&self) -> Option<f64> {
        let position = self.position;
        position
            .closed_ms
            .is_none()
            .then(|| position.average_price())
    }

    fn rank(&self, column: &str) -> Rank {
        let position = self.position;
        let yearly = self.yearly.unwrap_or_default();
        Rank::Figure(match column {
            "instrument" => return Rank::Word(self.name.clone()),
            "account" => return Rank::Word(position.news.account.number().to_owned()),
            "quantity" => Some(position.news.quantity),
            "last" => self.last,
            "change" => self.change,
            "average" => self.average(),
            "daily" => self.daily,
            "daily_share" => self.daily_share,
            "unrealized" => self.unrealized,
            "unrealized_percent" => position.unrealized_percent(),
            "realized" => self.realized,
            "value" => self.value,
            "cost" => self.cost,
            "volume" => yearly.volume,
            "low" => yearly.low,
            "high" => yearly.high,
            _ => None,
        })
    }

    fn cell(&self, column: &str, mask: Mask) -> Cell {
        let position = self.position;
        let contract = &position.news.contract;
        let gain = |amount: Option<f64>| {
            let cell = Cell::new(mask.gain(amount, &self.unit)).ink(mask.tint(amount));
            if amount.is_some() && self.unit.is_empty() {
                cell.hover(tr!(
                    "IBKR does not say which currency this amount is in, and it cannot be told from the figures yet."
                ))
            } else {
                cell
            }
        };
        let share = |percent| Cell::new(text::percent(percent)).ink(text::direction(percent));
        match column {
            "instrument" => {
                let mut cell = Cell::new(self.name.clone());
                if !contract.venue().is_empty() {
                    cell = cell.tag(contract.venue());
                }
                match position.closed_ms {
                    Some(at) => cell
                        .tag(tr_c!("position", "Closed"))
                        .hover(tr!("Closed today at {time}", time = super::clock_only(at))),
                    None => cell,
                }
            }
            "account" => Cell::quiet(mask.account(&position.news.account)),
            "quantity" => {
                let cell = Cell::new(mask.quantity(position.news.quantity));
                if position.news.quantity < 0.0 && !mask.0 {
                    cell.ink(theme::down()).hover(tr!("Sold short"))
                } else {
                    cell
                }
            }
            "last" => {
                let cell = Cell::new(with_currency(self.last, &contract.id.currency));
                if self.is_late {
                    cell.tag(crate::model::labels::delay_badge())
                        .hover(tr!("Delayed price"))
                } else {
                    cell
                }
            }
            "change" => share(self.change),
            "average" => Cell::new(text::price(self.average())).hover(tr!(
                "IBKR's average cost, commissions included. After a transfer or a corporate action it can be wrong; statements hold the official cost."
            )),
            "daily" => gain(self.daily),
            "daily_share" => share(self.daily_share),
            "unrealized" => gain(self.unrealized),
            "unrealized_percent" => share(position.unrealized_percent()),
            "realized" => gain(self.realized),
            "value" => Cell::new(mask.money(self.value, &self.unit)),
            "cost" => Cell::new(mask.money(self.cost, &self.paid_unit)),
            "volume" => Cell::new(text::count(self.yearly.and_then(|year| year.volume))),
            "low" => Cell::new(text::price(self.yearly.and_then(|year| year.low))),
            "high" => Cell::new(text::price(self.yearly.and_then(|year| year.high))),
            _ => Cell::default(),
        }
    }
}

fn with_currency(price: Option<f64>, currency: &str) -> String {
    match price {
        Some(_) => format!("{} {currency}", text::price(price)),
        None => text::NONE.to_owned(),
    }
}

/// Puts what is written on the same thing together, where its first line stands, the thing itself
/// first and what is written on it under it.
fn grouped(lines: Vec<Line>) -> Vec<Line> {
    let mut places: BTreeMap<(String, AccountId), usize> = BTreeMap::new();
    let mut groups: Vec<Vec<Line>> = Vec::new();
    for line in lines {
        let news = &line.position.news;
        let key = (news.contract.symbol.clone(), news.account.clone());
        let place = *places.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[place].push(line);
    }
    for group in &mut groups {
        let is_written_on = |line: &Line| {
            let kind = line.position.news.contract.kind;
            kind.is_option() || matches!(kind, AssetKind::Future | AssetKind::Warrant)
        };
        group.sort_by_key(is_written_on);
        if group.len() > 1 && !is_written_on(&group[0]) {
            for line in group.iter_mut().filter(|line| is_written_on(line)) {
                line.indent = 1;
            }
        }
    }
    groups.into_iter().flatten().collect()
}

struct Table<'a> {
    lines: &'a [Line<'a>],
    mask: Mask,
    seen: Vec<usize>,
}

impl Rows for Table<'_> {
    fn count(&self) -> usize {
        self.lines.len()
    }

    fn key(&self, row: usize) -> String {
        let news = &self.lines[row].position.news;
        format!("{}:{}", news.account.number(), news.contract.id.conid)
    }

    fn look(&self, row: usize) -> RowLook {
        RowLook::Cells(Lead {
            indent: self.lines[row].indent,
            open: None,
        })
    }

    fn cell(&mut self, row: usize, column: &'static str) -> Cell {
        if self.seen.last() != Some(&row) {
            self.seen.push(row);
        }
        self.lines[row].cell(column, self.mask)
    }

    fn has_chart(&self, row: usize) -> bool {
        self.lines[row].instrument.is_some()
    }
}

/// Draws the list; the market whose chart was asked for.
pub fn show(ui: &mut Ui, state: &mut PositionsState, look: &Look) -> Option<InstrumentId> {
    let columns = shown(look);
    let purses = purses(look);
    let wanted = state.search.trim().to_lowercase();
    let wants_year = columns
        .iter()
        .any(|column| matches!(column.slug, "volume" | "low" | "high"));
    let notify = crate::service::notify::Notify::from(ui.ctx());
    let snapshot = &look.view.snapshot;
    let mut lines: Vec<Line> = snapshot
        .positions
        .iter()
        .filter(|position| look.accounts.contains(&position.news.account))
        .map(|position| line(look, position, purses.get(&position.news.account)))
        .filter(|line| wanted.is_empty() || line.name.to_lowercase().contains(&wanted))
        .collect();
    if lines.is_empty() {
        state.in_view.clear();
        look.quotes.coordinator.release(look.quote_owner);
        let rect = ui.available_rect_before_wrap();
        let title = if !wanted.is_empty() {
            tr!("Nothing matches your search")
        } else if snapshot.state.is_confirmed() {
            tr!("No positions")
        } else {
            tr!("Positions are not known during the outage")
        };
        kit::empty_state(ui, rect, crate::ui::icons::Icon::Briefcase, title, "");
        return None;
    }
    if wants_year {
        for line in &mut lines {
            if let Some(instrument) = &line.instrument {
                line.yearly = state.yearly.get(instrument, &notify);
            }
        }
    }
    let sort = state.list.sort.unwrap_or(("instrument", true));
    let ranks: Vec<Rank> = lines.iter().map(|line| line.rank(sort.0)).collect();
    let mut order: Vec<(Rank, Line)> = ranks.into_iter().zip(lines).collect();
    order.sort_by(|(a, one), (b, two)| a.compare(b, sort.1).then_with(|| one.name.cmp(&two.name)));
    let mut lines: Vec<Line> = order.into_iter().map(|(_, line)| line).collect();
    if look.view.choices.grouped {
        lines = grouped(lines);
    }

    let per_page = look.view.choices.per_page.filter(|size| *size > 0);
    let area = ui.available_rect_before_wrap();
    let mut table_area = area;
    // The whole list is in order before it is cut, so the first page holds the right rows.
    let shown = match per_page {
        Some(size) => {
            let pages = lines.len().div_ceil(size);
            state.page = state.page.min(pages - 1);
            table_area.max.y -= PAGER;
            let first = state.page * size;
            let last = (first + size).min(lines.len());
            let strip =
                egui::Rect::from_min_max(egui::pos2(area.left(), table_area.bottom()), area.max);
            if let Some(page) = pager(ui, strip, state.page, pages, (first, last, lines.len())) {
                state.page = page;
            }
            first..last
        }
        None => 0..lines.len(),
    };
    let mut table = Table {
        lines: &lines[shown.clone()],
        mask: look.mask,
        seen: Vec::new(),
    };
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(table_area));
    let output = list::show(
        &mut child,
        "account-positions",
        &columns,
        &mut state.list,
        &mut table,
        look,
    );
    let seen: Vec<usize> = table.seen.iter().map(|row| shown.start + row).collect();
    state.in_view = seen
        .iter()
        .map(|row| {
            let news = &lines[*row].position.news;
            (news.account.clone(), news.contract.id.conid)
        })
        .collect();
    // The rows in view come first. An order by price needs the others' too, a little later.
    let by_price = matches!(sort.0, "last" | "change");
    let visible: Vec<InstrumentId> = seen
        .iter()
        .filter_map(|row| lines[*row].instrument.clone())
        .collect();
    let active: std::collections::HashSet<_> = visible.iter().map(InstrumentId::key).collect();
    let others: Vec<_> = lines
        .iter()
        .filter_map(|line| line.instrument.as_ref())
        .filter(|id| !active.contains(&id.key()))
        .cloned()
        .collect();
    let (ranked, kept) = if by_price {
        (others.as_slice(), &[][..])
    } else {
        (&[][..], others.as_slice())
    };
    look.quotes
        .coordinator
        .set_sidebar_pages(look.quote_owner, &visible, ranked, kept);
    output
        .chart
        .and_then(|row| lines[shown.start + row].instrument.clone())
}

const PAGER: f32 = 34.0;

fn pager(
    ui: &mut Ui,
    rect: egui::Rect,
    page: usize,
    pages: usize,
    (first, last, all): (usize, usize, usize),
) -> Option<usize> {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(egui::vec2(12.0, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = 8.0;
    let mut next = None;
    if kit::push_button(&mut child, None, tr!("Next"), page + 1 < pages).clicked() {
        next = Some(page + 1);
    }
    if kit::push_button(&mut child, None, tr!("Previous"), page > 0).clicked() {
        next = Some(page - 1);
    }
    child.label(kit::text(
        tr!(
            "{first}–{last} of {all}",
            first = first + 1,
            last = last,
            all = all
        ),
        kit::size::CALLOUT,
        kit::REGULAR,
        theme::text_secondary(),
    ));
    next
}
