//! The figures over the positions: how the day went and what the account is worth. Which of them
//! show is the person's choice.

use super::Look;
use super::list::Cell;
use super::text;
use crate::i18n::tr;
use crate::trading::ibkr::balances::{Balances, Entry, Money};
use crate::trading::ibkr::event::Results;
use crate::ui::kit::{self, REGULAR, size};
use crate::ui::theme;
use eframe::egui::{self, Ui};

/// Every figure with its name and whether it shows without being asked for.
pub fn figures() -> Vec<(&'static str, &'static str, bool)> {
    vec![
        ("sum_net", tr!("Net liquidation"), true),
        ("sum_daily", tr!("Daily P&L"), true),
        ("sum_unrealized", tr!("Unrealized P&L"), true),
        ("sum_realized", tr!("Realized P&L"), true),
        ("sum_excess", tr!("Excess liquidity"), true),
        ("sum_available", tr!("Available funds"), false),
        ("sum_maintenance", tr!("Maintenance margin"), false),
        ("sum_initial", tr!("Initial margin"), false),
        ("sum_power", tr!("Buying power"), false),
        ("sum_cash", tr!("Total cash"), false),
    ]
}

/// The accounts' amounts added up, where they are kept in one currency.
fn together(amounts: Vec<Option<Money>>) -> Option<Money> {
    let mut amounts = amounts.into_iter();
    let mut sum = amounts.next()??;
    for more in amounts {
        let more = more?;
        if more.currency != sum.currency {
            return None;
        }
        sum.amount += more.amount;
    }
    Some(sum)
}

/// The compact bar has no room to explain incomplete or resetting balances.
/// Use IBKR's daily figure, with the oldest observation across the selected accounts.
pub(crate) fn daily_result(
    snapshot: &crate::trading::ibkr::snapshot::Snapshot,
    accounts: &[crate::trading::ibkr::standing::AccountId],
) -> Option<(Money, i64)> {
    let mut oldest = i64::MAX;
    let mut amounts = Vec::with_capacity(accounts.len());
    for id in accounts {
        let figures = snapshot.figures.get(id)?;
        let balances = Balances::of(figures);
        if balances.resetting || figures.results_ended {
            return None;
        }
        oldest = oldest.min(figures.results_ms?);
        amounts.push(Some(Money {
            amount: figures.results?.daily?,
            currency: balances.base_currency?,
        }));
    }
    let result = together(amounts)?;
    result.amount.is_finite().then_some((result, oldest))
}

fn cell(
    held: &[Option<(Results, Balances)>],
    mask: text::Mask,
    slug: &str,
    shows_result: &mut bool,
) -> Option<Cell> {
    let mut gain = |read: fn(&Results) -> Option<f64>| {
        let sum = together(
            held.iter()
                .map(|one| {
                    let (results, balances) = one.as_ref()?;
                    let currency = match &balances.base_currency {
                        Some(currency) => currency.clone(),
                        // Alone it is still an amount; with others it cannot be added up.
                        None if held.len() == 1 => String::new(),
                        None => return None,
                    };
                    Some(Money {
                        amount: read(results)?,
                        currency,
                    })
                })
                .collect(),
        );
        *shows_result |= sum.is_some();
        let amount = sum.as_ref().map(|sum| sum.amount);
        let unit = sum.map(|sum| sum.currency).unwrap_or_default();
        Cell::new(mask.gain(amount, &unit)).ink(mask.tint(amount))
    };
    let plain = |money: Option<Money>| match money {
        Some(money) => Cell::new(mask.money(Some(money.amount), &money.currency)),
        None => Cell::new(text::NONE),
    };
    let added = |read: fn(&Balances) -> Option<Money>| {
        plain(together(
            held.iter().map(|one| read(&one.as_ref()?.1)).collect(),
        ))
    };
    // Margin and buying power belong to one account and are never added up.
    let single = |read: fn(&Balances) -> Option<Money>| match held {
        [Some((_, balances))] => Some(plain(read(balances))),
        [None] => Some(Cell::new(text::NONE)),
        [] => Some(Cell::new(text::NONE)),
        _ => None,
    };
    match slug {
        "sum_net" => Some(added(|b| b.entry(Entry::NetLiquidation).cloned())),
        "sum_cash" => Some(added(|b| b.entry(Entry::TotalCash).cloned())),
        "sum_daily" => {
            let mut cell = gain(|results| results.daily);
            let worth = together(
                held.iter()
                    .map(|one| one.as_ref()?.1.entry(Entry::NetLiquidation).cloned())
                    .collect(),
            );
            let daily: Option<f64> = held.iter().map(|one| one.as_ref()?.0.daily).sum();
            if let (Some(worth), Some(daily)) = (worth, daily)
                && worth.amount - daily > 0.0
            {
                let share = daily / (worth.amount - daily) * 100.0;
                cell.tags.push(text::percent(Some(share)));
            }
            Some(cell)
        }
        "sum_unrealized" => Some(gain(|results| results.unrealized)),
        "sum_realized" => Some(gain(|results| results.realized)),
        "sum_excess" => single(|b| b.excess_liquidity.now.clone()),
        "sum_available" => single(|b| b.available_funds.now.clone()),
        "sum_maintenance" => single(|b| b.maintenance_margin.now.clone()),
        "sum_initial" => single(|b| b.initial_margin.now.clone()),
        "sum_power" => single(|b| b.buying_power.clone()),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Summary {
    shown: Vec<(&'static str, Cell)>,
    pub(super) shows_result: bool,
}

/// Prepare the visible cells before the freshness line is drawn. Only a result actually shown
/// above the positions can make that line say "Snapshot". Missing totals are just dashes.
pub(super) fn visible(look: &Look) -> Summary {
    if look.page != super::Page::Positions {
        return Summary::default();
    }
    // An account that has not answered yet stays in the list as `None`, so that what the others say
    // is never taken for the sum of all.
    let held: Vec<Option<(Results, Balances)>> = look
        .accounts
        .iter()
        .map(|account| {
            let figures = look.view.snapshot.figures.get(account)?;
            Some((figures.results.unwrap_or_default(), Balances::of(figures)))
        })
        .collect();
    let mut shows_result = false;
    let most = if look.room == super::Room::Small {
        2
    } else {
        10
    };
    let shown = figures()
        .into_iter()
        .filter(|(slug, _, default)| look.shows(slug, *default))
        .filter_map(|(slug, title, _)| {
            Some((title, cell(&held, look.mask, slug, &mut shows_result)?))
        })
        .take(most)
        .collect();
    Summary {
        shown,
        shows_result,
    }
}

pub(super) fn show(ui: &mut Ui, summary: Summary) {
    if summary.shown.is_empty() {
        return;
    }
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(14, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(26.0, 8.0);
                for (title, cell) in summary.shown {
                    ui.allocate_ui_with_layout(
                        egui::vec2(0.0, 32.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(0.0, 3.0);
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            ui.label(kit::text(
                                title,
                                size::SUBHEADLINE,
                                REGULAR,
                                theme::text_secondary(),
                            ));
                            let ink = cell.ink.unwrap_or(theme::text_primary());
                            let mut text = cell.text.clone();
                            for tag in &cell.tags {
                                text.push_str(&format!("  {tag}"));
                            }
                            ui.label(kit::text(text, size::BODY, REGULAR, ink));
                        },
                    );
                }
            });
        });
    kit::panel_divider(ui);
}
