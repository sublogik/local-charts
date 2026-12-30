//! The Orders page: what is waiting at IBKR and what became of the rest, wherever it was placed.

use super::list::{self, Cell, Column, ListState, Rank, Rows};
use super::text::{self, Mask};
use super::{Look, Room, clock};
use crate::i18n::{tr, tr_c};
use crate::trading::ibkr::snapshot::{Order, Status};
use crate::trading::ibkr::trade::{Origin, Side};
use crate::ui::kit::{self, Tone};
use crate::ui::theme;
use eframe::egui::Ui;
use local_charts_market_core::InstrumentId;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Part {
    #[default]
    Working,
    Completed,
    All,
}

impl Part {
    fn has(self, order: &Order) -> bool {
        match self {
            // One IBKR stopped answering about is shown with the open ones: it may be.
            Self::Working => order.is_open() || order.in_doubt,
            Self::Completed => !order.is_open() && !order.in_doubt,
            Self::All => true,
        }
    }
}

#[derive(Default)]
pub struct OrdersState {
    pub list: ListState,
    pub part: Part,
    pub search: String,
}

pub fn columns() -> Vec<(Column, bool)> {
    vec![
        (
            Column::new("instrument", tr!("Instrument"), 150.0).growing(1.3),
            true,
        ),
        (Column::new("account", tr!("Account"), 90.0), true),
        (Column::new("side", tr!("Action"), 62.0), true),
        (Column::new("kind", tr!("Type"), 84.0), true),
        (
            Column::figure("filled", tr!("Filled / Quantity"), 92.0),
            true,
        ),
        (Column::figure("limit", tr!("Limit"), 78.0), true),
        (Column::figure("stop", tr!("Stop / Trail"), 84.0), true),
        (Column::new("tif", tr!("Time in force"), 104.0), true),
        (Column::figure("price", tr!("Fill price"), 78.0), true),
        (Column::new("status", tr!("Status"), 130.0), true),
        (Column::figure("time", tr!("Time"), 78.0), true),
    ]
}

fn shown(look: &Look) -> Vec<Column> {
    let narrow = ["instrument", "side", "filled", "limit", "status"];
    columns()
        .into_iter()
        .filter(|(column, default)| match look.room {
            Room::Small => narrow.contains(&column.slug),
            _ => look.shows(column.slug, *default),
        })
        .filter(|(column, _)| column.slug != "account" || look.accounts.len() > 1)
        .map(|(column, _)| column)
        .collect()
}

/// How many orders of the accounts on the page wait.
pub fn working(look: &Look) -> usize {
    look.view
        .snapshot
        .orders
        .iter()
        .filter(|order| look.accounts.contains(&order.news.account) && Part::Working.has(order))
        .count()
}

/// Where it came from, where that is not this app.
pub fn origin_tag(origin: Origin) -> Option<String> {
    match origin {
        Origin::Ibkr => Some("IBKR".to_owned()),
        Origin::Program(number) => Some(format!("API {number}")),
        Origin::LocalCharts | Origin::Unknown => None,
    }
}

pub fn origin_hover(origin: Origin) -> Option<String> {
    match origin {
        Origin::Ibkr => Some(tr!("Placed in one of IBKR's own apps").to_owned()),
        Origin::Program(number) => Some(tr!(
            "Placed by another program, connection number {number}",
            number = number
        )),
        Origin::LocalCharts | Origin::Unknown => None,
    }
}

fn status(order: &Order) -> (String, Tone) {
    let part_filled = order.filled > 0.0 && order.filled < order.news.quantity;
    let (word, tone) = if order.in_doubt {
        (tr!("Not confirmed"), Tone::Warning)
    } else {
        match order.news.status {
            Status::Working if part_filled => (tr!("Partly filled"), Tone::Good),
            Status::Working => (tr!("Working"), Tone::Good),
            Status::Sending => (tr!("Sending"), Tone::Neutral),
            Status::Held => (tr!("Held"), Tone::Neutral),
            Status::Cancelling => (tr!("Cancelling"), Tone::Warning),
            Status::Cancelled => (tr!("Cancelled"), Tone::Neutral),
            Status::Filled => (tr_c!("order", "Filled"), Tone::Good),
            Status::Inactive => (tr!("Inactive"), Tone::Bad),
            Status::Unknown => (tr!("Unknown"), Tone::Warning),
        }
    };
    (word.to_owned(), tone)
}

pub fn side_cell(side: Option<Side>) -> Cell {
    match side {
        Some(Side::Buy) => Cell::new(tr!("Buy")).ink(theme::up()),
        Some(Side::Sell) => Cell::new(tr!("Sell")).ink(theme::down()),
        None => Cell::new(text::NONE),
    }
}

fn trail(order: &Order) -> Cell {
    let news = &order.news;
    match (news.stop, news.trail, news.trail_percent) {
        (_, Some(by), _) => Cell::new(format!("±{}", text::price(Some(by)))),
        (_, None, Some(percent)) => Cell::new(format!("±{percent}%")),
        (stop, None, None) => Cell::new(text::price(stop)),
    }
}

fn tif(order: &Order) -> Cell {
    let news = &order.news;
    let cell = Cell::new(news.tif.clone());
    let cell = if news.outside_hours {
        cell.tag(tr_c!("outside regular hours", "Ext"))
            .hover(tr!("Also works outside regular hours"))
    } else {
        cell
    };
    if news.good_till.is_empty() {
        return cell;
    }
    let until = tr!("Until {time}", time = news.good_till);
    let hover = match &cell.hover {
        Some(before) => format!("{before}\n{until}"),
        None => until,
    };
    cell.hover(hover)
}

/// When it ended, else when the program last spoke of it.
fn time(order: &Order) -> i64 {
    order.news.completed_ms.unwrap_or(order.heard_ms)
}

fn rank(order: &Order, column: &str) -> Rank {
    let news = &order.news;
    match column {
        "instrument" => Rank::Word(news.contract.name()),
        "account" => Rank::Word(news.account.number().to_owned()),
        "side" => Rank::Word(side_cell(news.side).text),
        "kind" => Rank::Word(news.kind.clone()),
        "filled" => Rank::Figure(Some(news.quantity)),
        "limit" => Rank::Figure(news.limit),
        "stop" => Rank::Figure(news.stop.or(news.trail).or(news.trail_percent)),
        "tif" => Rank::Word(news.tif.clone()),
        "price" => Rank::Figure(news.average_fill.filter(|price| *price != 0.0)),
        "status" => Rank::Word(status(order).0),
        _ => Rank::Figure(Some(time(order) as f64)),
    }
}

struct Table<'a> {
    orders: Vec<&'a Order>,
    mask: Mask,
}

impl Rows for Table<'_> {
    fn count(&self) -> usize {
        self.orders.len()
    }

    fn key(&self, row: usize) -> String {
        let news = &self.orders[row].news;
        format!("{}:{}:{}", news.perm_id, news.client_id, news.order_id)
    }

    fn cell(&mut self, row: usize, column: &'static str) -> Cell {
        let order = self.orders[row];
        let news = &order.news;
        match column {
            "instrument" => {
                let mut cell = Cell::new(news.contract.name());
                if news.legs > 1 {
                    cell = cell.tag(tr!("Combo ({legs} legs)", legs = news.legs));
                }
                cell.tags.extend(origin_tag(order.origin));
                let mut hover: Vec<String> = origin_hover(order.origin).into_iter().collect();
                if !news.submitter.is_empty() {
                    hover.push(tr!(
                        "Placed by {name}",
                        name = self.mask.name(&news.submitter)
                    ));
                }
                cell.hover = (!hover.is_empty()).then(|| hover.join("\n"));
                cell
            }
            "account" => Cell::quiet(self.mask.account(&news.account)),
            "side" => side_cell(news.side),
            "kind" => Cell::new(news.kind.clone()),
            "filled" => {
                let (filled, all) = (
                    self.mask.quantity(order.filled),
                    self.mask.quantity(news.quantity),
                );
                Cell::new(format!("{filled} / {all}"))
            }
            "limit" => Cell::new(text::price(news.limit)),
            "stop" => trail(order),
            "tif" => tif(order),
            "price" => Cell::new(text::price(news.average_fill.filter(|p| *p != 0.0))),
            "status" => {
                let hover = if order.in_doubt {
                    Some(
                        tr!("IBKR's lists no longer have this order and do not say what became of it. Check it in IBKR's app.")
                            .to_owned(),
                    )
                } else {
                    Some(self.mask.sentence(&news.reason)).filter(|reason| !reason.is_empty())
                };
                Cell {
                    status: Some(status(order)),
                    hover,
                    ..Cell::default()
                }
            }
            "time" => Cell::quiet(clock(time(order))),
            _ => Cell::default(),
        }
    }

    fn has_chart(&self, row: usize) -> bool {
        self.orders[row].news.contract.instrument().is_some()
    }
}

/// Which orders to show, with how many wait.
pub fn controls(ui: &mut Ui, state: &mut OrdersState, look: &Look) {
    let working = tr!("Working ({count})", count = working(look));
    kit::segmented(
        ui,
        eframe::egui::Id::unique("account-orders-part"),
        &[
            (Part::Working, working.as_str()),
            (Part::Completed, tr!("Completed")),
            (Part::All, tr_c!("orders", "All")),
        ],
        &mut state.part,
    );
}

pub fn show(ui: &mut Ui, state: &mut OrdersState, look: &Look) -> Option<InstrumentId> {
    let snapshot = &look.view.snapshot;
    let wanted = state.search.trim().to_lowercase();
    let mut orders: Vec<&Order> = snapshot
        .orders
        .iter()
        .filter(|order| look.accounts.contains(&order.news.account) && state.part.has(order))
        .filter(|order| {
            wanted.is_empty() || {
                let name = order.news.contract.name().to_lowercase();
                name.contains(&wanted)
            }
        })
        .collect();
    if orders.is_empty() {
        // An empty list says nothing while the program is away or keeps its orders to itself.
        let title = if !snapshot.state.is_confirmed() || snapshot.orders_refused {
            tr!("Which orders there are is not known now")
        } else if !wanted.is_empty() {
            tr!("Nothing matches your search")
        } else if state.part == Part::Working {
            tr!("No working orders")
        } else {
            tr!("No orders today")
        };
        let rect = ui.available_rect_before_wrap();
        kit::empty_state(ui, rect, crate::ui::icons::Icon::List, title, "");
        return None;
    }
    let (column, ascending) = state.list.sort.unwrap_or(("time", false));
    let mut ranked: Vec<(Rank, &Order)> = orders
        .drain(..)
        .map(|order| (rank(order, column), order))
        .collect();
    ranked.sort_by(|(a, one), (b, two)| {
        a.compare(b, ascending)
            .then_with(|| two.news.perm_id.cmp(&one.news.perm_id))
    });
    let mut table = Table {
        orders: ranked.into_iter().map(|(_, order)| order).collect(),
        mask: look.mask,
    };
    let columns = shown(look);
    let output = list::show(
        ui,
        "account-orders",
        &columns,
        &mut state.list,
        &mut table,
        look,
    );
    output
        .chart
        .and_then(|row| table.orders[row].news.contract.instrument())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trading::ibkr::event::OrderNews;

    #[test]
    fn a_refusal_in_ibkrs_words_tells_no_amount_while_they_are_hidden() {
        let order = Order {
            news: OrderNews {
                status: Status::Cancelled,
                reason: "Rejected by System: the Equity with Loan Value [142810.55 CAD] of \
                         DU0000001 must exceed the new total Initial Margin of [1,250,000.00 CAD]"
                    .into(),
                ..OrderNews::default()
            },
            filled: 0.0,
            in_doubt: false,
            heard_ms: 0,
            origin: Origin::Unknown,
        };
        let hover = |hidden| {
            let mut table = Table {
                orders: vec![&order],
                mask: Mask(hidden),
            };
            table.cell(0, "status").hover.unwrap()
        };
        assert_eq!(hover(false), order.news.reason);
        let covered = hover(true);
        assert!(!covered.contains(|c: char| c.is_ascii_digit()), "{covered}");
        assert!(covered.contains("Equity with Loan Value"), "{covered}");
    }
}
