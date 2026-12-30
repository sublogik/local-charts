//! The Balances page: what IBKR says an account is worth, what it must keep and what is free, each
//! under IBKR's own meaning. Margin and buying power are never added up over accounts.

use super::list::Cell;
use super::text::{self, Mask};
use super::{Look, Room, clock};
use crate::i18n::tr;
use crate::trading::ibkr::balances::{BASE, Balances, CurrencyRow, Entry, Money, Outlook};
use crate::trading::ibkr::snapshot::Figures;
use crate::trading::ibkr::standing::AccountId;
use crate::ui::kit::{self, REGULAR, SEMIBOLD, size};
use crate::ui::{accessibility, theme};
use eframe::egui::{self, Align, Color32, Id, Layout, Sense, Ui, UiBuilder, vec2};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct BalancesState {
    /// The cards that are folded in a narrow page; the first is open to begin with.
    folded: BTreeSet<&'static str>,
    opened: BTreeSet<&'static str>,
    /// The order of the table by currency.
    sort: Option<(usize, bool)>,
}

const ROW: f32 = 26.0;
/// From this width on two cards stand side by side.
const TWO: f32 = 820.0;
const WIDEST: f32 = 1480.0;

fn entry_name(entry: Entry) -> &'static str {
    match entry {
        Entry::NetLiquidation => tr!("Net liquidation"),
        Entry::NetLiquidationUncertainty => tr!("Net liquidation uncertainty"),
        Entry::EquityWithLoan => tr!("Equity with loan"),
        Entry::GrossPositionValue => tr!("Gross position value"),
        Entry::TotalCash => tr!("Total cash"),
        Entry::SettledCash => tr!("Settled cash"),
        Entry::UnsettledCash => tr!("Unsettled cash"),
        Entry::MonthInterest => tr!("Month's interest"),
        Entry::AccruedDividends => tr!("Accrued dividends"),
        Entry::PendingCardCharges => tr!("Pending card charges"),
    }
}

fn money(mask: Mask, money: Option<&Money>) -> String {
    money.map_or_else(
        || text::NONE.to_owned(),
        |money| mask.money(Some(money.amount), &money.currency),
    )
}

/// The least an account should have above what it must keep.
const THIN: f64 = 0.1;
const FAIR: f64 = 0.2;

fn cushion_ink(cushion: f64) -> Color32 {
    if cushion < THIN {
        kit::RED
    } else if cushion < FAIR {
        kit::ORANGE
    } else {
        kit::GREEN
    }
}

fn label(ui: &Ui, rect: egui::Rect, text: &str, right: bool, weight: f32, ink: Color32) {
    let galley = kit::galley(ui, text, size::CALLOUT, weight, ink, rect.width());
    let x = if right {
        rect.right() - galley.size().x
    } else {
        rect.left()
    };
    let at = egui::pos2(x, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, ink);
}

/// A name on the left and its figure on the right.
fn fact(ui: &mut Ui, name: &str, value: &Cell) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let ink = value.ink.unwrap_or(theme::text_primary());
    let figure = kit::galley(ui, &value.text, size::CALLOUT, REGULAR, ink, rect.width());
    let mut left = rect;
    left.max.x -= figure.size().x + 12.0;
    label(ui, left, name, false, REGULAR, theme::text_secondary());
    label(ui, rect, &value.text, true, REGULAR, ink);
    let spoken = format!("{name}: {}", value.text);
    let response = accessibility::label(response, spoken);
    if let Some(hover) = &value.hover {
        response.on_hover_text(hover);
    }
}

fn equity(ui: &mut Ui, balances: &Balances, mask: Mask) {
    for (entry, amount) in &balances.equity {
        let mut cell = Cell::new(money(mask, amount.as_ref()));
        if *entry == Entry::UnsettledCash {
            cell = cell.hover(tr!("Total cash less settled cash"));
        }
        fact(ui, entry_name(*entry), &cell);
    }
}

/// Requirements or allowances, one row each, as they stand now and as they will.
fn outlooks(ui: &mut Ui, id: &str, rows: &[(&str, &Outlook)], mask: Mask) {
    let titles = [
        "",
        tr!("Current"),
        tr!("Look-ahead"),
        tr!("Without intraday discounts"),
        tr!("After expiry"),
    ];
    let figures: Vec<[String; 4]> = rows
        .iter()
        .map(|(_, outlook)| {
            [
                outlook.now.as_ref(),
                outlook.look_ahead.as_ref(),
                outlook.full.as_ref(),
                outlook
                    .after_expiry
                    .as_ref()
                    .filter(|money| !is_zero(money)),
            ]
            .map(|amount| money(mask, amount))
        })
        .collect();
    // Each column is as wide as its words; what does not fit scrolls sideways.
    let wide = |ui: &Ui, text: &str| {
        kit::galley(
            ui,
            text,
            size::CALLOUT,
            SEMIBOLD,
            Color32::PLACEHOLDER,
            f32::INFINITY,
        )
        .size()
        .x
        .ceil()
    };
    let mut widths = [0.0_f32; 5];
    for (name, _) in rows {
        widths[0] = widths[0].max(wide(ui, name));
    }
    for at in 0..4 {
        widths[at + 1] = figures
            .iter()
            .map(|row| wide(ui, &row[at]))
            .fold(wide(ui, titles[at + 1]), f32::max);
    }
    let gap = 18.0;
    let least = widths.iter().sum::<f32>() + gap * 4.0;
    let spare = (ui.available_width() - least).max(0.0);
    widths[0] += spare;
    egui::ScrollArea::horizontal()
        .id_salt((id, "matrix"))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut line = |texts: [&str; 5], weight: f32, quiet: bool| {
                let (rect, _) = ui.allocate_exact_size(vec2(least + spare, ROW), Sense::hover());
                let mut x = rect.left();
                for (at, text) in texts.into_iter().enumerate() {
                    let cell =
                        egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(widths[at], ROW));
                    let ink = if quiet || at == 0 {
                        theme::text_secondary()
                    } else {
                        theme::text_primary()
                    };
                    label(ui, cell, text, at > 0, weight, ink);
                    x += widths[at] + gap;
                }
            };
            line(titles, SEMIBOLD, true);
            for ((name, _), figures) in rows.iter().zip(&figures) {
                line(
                    [name, &figures[0], &figures[1], &figures[2], &figures[3]],
                    REGULAR,
                    false,
                );
            }
        });
}

fn is_zero(money: &Money) -> bool {
    money.amount == 0.0
}

fn quiet(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.add(
        egui::Label::new(kit::text(
            text,
            size::SUBHEADLINE,
            REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}

fn margin(ui: &mut Ui, balances: &Balances, mask: Mask) {
    outlooks(
        ui,
        "requirements",
        &[
            (tr!("Initial margin"), &balances.initial_margin),
            (tr!("Maintenance margin"), &balances.maintenance_margin),
        ],
        mask,
    );
    if let Some(at) = balances.next_change_ms {
        let when = kit::time_text::compact_text(at);
        quiet(ui, &tr!("Look-ahead takes effect {time}", time = when));
    }
    // IBKR says so with a zero; no answer is not one.
    if balances
        .maintenance_margin
        .after_expiry
        .as_ref()
        .is_some_and(is_zero)
    {
        quiet(ui, tr!("Nothing is about to expire."));
    }
}

fn liquidity(ui: &mut Ui, balances: &Balances, mask: Mask) {
    outlooks(
        ui,
        "allowances",
        &[
            (tr!("Available funds"), &balances.available_funds),
            (tr!("Excess liquidity"), &balances.excess_liquidity),
        ],
        mask,
    );
    ui.add_space(4.0);
    let power = Cell::new(money(mask, balances.buying_power.as_ref()));
    fact(ui, tr!("Buying power"), &power);
    let cushion = Cell {
        ink: balances.cushion.map(cushion_ink),
        ..Cell::new(balances.cushion.map_or_else(
            || text::NONE.to_owned(),
            |cushion| format!("{:.1}%", cushion * 100.0),
        ))
    }
    .hover(tr!(
        "Excess liquidity as a share of net liquidation. At zero IBKR may close positions."
    ));
    fact(ui, tr!("Margin cushion"), &cushion);
    if is_thin(balances) {
        ui.add_space(6.0);
        crate::ui::trade::notice::note(
            ui,
            tr!("Little is left above what IBKR requires. It may close positions without asking."),
            true,
        );
    }
}

fn is_thin(balances: &Balances) -> bool {
    balances.cushion.is_some_and(|cushion| cushion < THIN)
        || balances
            .excess_liquidity
            .now
            .as_ref()
            .is_some_and(|excess| excess.amount < 0.0)
}

type Read = fn(&CurrencyRow) -> Option<f64>;

fn currency_columns(room: Room) -> Vec<(&'static str, Read)> {
    let mut columns: Vec<(&'static str, Read)> = vec![(tr!("Total cash"), |row| row.total_cash)];
    if room != Room::Small {
        columns.extend([
            (tr!("FX cash"), (|row| row.fx_cash) as Read),
            (tr!("Interest"), |row| row.interest),
            (tr!("Stocks"), |row| row.stock),
            (tr!("Options"), |row| row.options),
            (tr!("Futures"), |row| row.futures),
            (tr!("Futures options"), |row| row.future_options),
        ]);
    }
    columns.push((tr!("Net liquidation"), |row| row.net_liquidation));
    if room != Room::Small {
        columns.extend([
            (tr!("Unrealized P&L"), (|row| row.unrealized) as Read),
            (tr!("Realized P&L"), |row| row.realized),
        ]);
    }
    columns
}

fn currencies(
    ui: &mut Ui,
    account: &AccountId,
    balances: &Balances,
    mask: Mask,
    room: Room,
    sort: &mut Option<(usize, bool)>,
) {
    if balances.currencies.is_empty() {
        return quiet(ui, tr!("IBKR has not sent the currencies yet."));
    }
    let columns = currency_columns(room);
    let mut rows: Vec<&CurrencyRow> = balances.currencies.iter().collect();
    if let Some((column, ascending)) = *sort
        && let Some((_, read)) = columns.get(column)
    {
        use super::list::Rank;
        // The row of all currencies together stays on top.
        rows.sort_by(|a, b| {
            (a.currency != BASE)
                .cmp(&(b.currency != BASE))
                .then_with(|| Rank::Figure(read(a)).compare(&Rank::Figure(read(b)), ascending))
        });
    }
    egui::ScrollArea::horizontal()
        .id_salt((account, "currencies"))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Grid::new(Id::unique(("account-currencies", account)))
                .spacing(vec2(22.0, 9.0))
                .show(ui, |ui| {
                    ui.label(head(tr!("Currency"), false));
                    for (at, (title, _)) in columns.iter().enumerate() {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let held = sort.filter(|(column, _)| *column == at);
                            let title = match held {
                                Some((_, true)) => format!("{title} ↑"),
                                Some((_, false)) => format!("{title} ↓"),
                                None => (*title).to_owned(),
                            };
                            let response = ui
                                .add(
                                    egui::Label::new(head(&title, held.is_some()))
                                        .sense(Sense::click())
                                        .extend(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if response.clicked() {
                                *sort = match held {
                                    Some((_, false)) => Some((at, true)),
                                    Some((_, true)) => None,
                                    None => Some((at, false)),
                                };
                            }
                        });
                    }
                    ui.label(head(tr!("Exchange rate"), false));
                    ui.end_row();
                    for row in rows {
                        let all = row.currency == BASE;
                        let name = if all {
                            match &balances.base_currency {
                                Some(base) => tr!("All, in {currency}", currency = base),
                                None => tr!("All").to_owned(),
                            }
                        } else {
                            row.currency.clone()
                        };
                        ui.label(plain(&name, theme::text_primary()));
                        for (_, read) in &columns {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(plain(&mask.money(read(row), ""), theme::text_primary()));
                            });
                        }
                        let rate = row.exchange_rate.filter(|_| !all);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(plain(
                                &rate.map_or_else(
                                    || text::NONE.to_owned(),
                                    |rate| format!("{rate:.4}"),
                                ),
                                theme::text_secondary(),
                            ));
                        });
                        ui.end_row();
                    }
                });
        });
}

fn head(text: &str, held: bool) -> egui::RichText {
    kit::text(
        text,
        size::SUBHEADLINE,
        SEMIBOLD,
        if held {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    )
}

fn plain(text: &str, ink: Color32) -> egui::RichText {
    kit::text(text, size::CALLOUT, REGULAR, ink)
}

fn card(ui: &mut Ui, title: &str, body: impl FnOnce(&mut Ui)) {
    kit::card_frame(false).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(kit::text(
            title,
            size::HEADLINE,
            SEMIBOLD,
            theme::text_primary(),
        ));
        ui.add_space(6.0);
        body(ui);
    });
}

pub fn show(ui: &mut Ui, state: &mut BalancesState, look: &Look) {
    let snapshot = &look.view.snapshot;
    egui::ScrollArea::vertical()
        .id_salt("account-balances")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(if look.room == Room::Small { 8.0 } else { 16.0 })
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(WIDEST));
                    ui.spacing_mut().item_spacing = vec2(12.0, 0.0);
                    let several = look.accounts.len() > 1;
                    if several {
                        quiet(
                            ui,
                            tr!("Margin and buying power are shown for each account and never added up."),
                        );
                        ui.add_space(12.0);
                    }
                    for account in look.accounts {
                        ui.push_id(account, |ui| {
                            if several {
                                ui.label(kit::text(
                                    look.mask.account(account),
                                    size::HEADLINE,
                                    SEMIBOLD,
                                    theme::text_primary(),
                                ));
                                ui.add_space(8.0);
                            }
                            let nothing = Figures::default();
                            let figures = snapshot.figures.get(account).unwrap_or(&nothing);
                            one(ui, state, look, account, figures);
                            ui.add_space(18.0);
                        });
                    }
                });
        });
}

fn one(
    ui: &mut Ui,
    state: &mut BalancesState,
    look: &Look,
    account: &AccountId,
    figures: &Figures,
) {
    let balances = Balances::of(figures);
    let mask = look.mask;
    if balances.resetting {
        crate::ui::trade::notice::note(
            ui,
            tr!("IBKR's server is resetting. These figures may be wrong for the moment."),
            false,
        );
        ui.add_space(8.0);
    }
    let titles = [
        ("equity", tr!("Equity and cash")),
        ("margin", tr!("Margin requirements")),
        ("liquidity", tr!("Liquidity and buying power")),
        ("currencies", tr!("By currency")),
    ];
    if look.room == Room::Small {
        for (at, (slug, title)) in titles.into_iter().enumerate() {
            let open = if at == 0 {
                !state.folded.contains(slug)
            } else {
                state.opened.contains(slug)
            };
            let id = Id::unique(("account-balances", account, slug));
            if kit::disclosure::row(ui, id, open, title, "", &[], true).clicked() {
                let set = if at == 0 {
                    &mut state.folded
                } else {
                    &mut state.opened
                };
                if !set.remove(slug) {
                    set.insert(slug);
                }
            }
            if open {
                match slug {
                    "equity" => equity(ui, &balances, mask),
                    "margin" => margin(ui, &balances, mask),
                    "liquidity" => liquidity(ui, &balances, mask),
                    _ => currencies(ui, account, &balances, mask, look.room, &mut state.sort),
                }
                ui.add_space(8.0);
            }
        }
    } else {
        let gap = 12.0;
        let width = ui.available_width();
        if width >= TWO {
            let half = (width - gap) / 2.0;
            let top = ui.cursor().min;
            let mut left = ui.new_child(
                UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(top, vec2(half, 0.0)))
                    .layout(Layout::top_down(Align::Min)),
            );
            card(&mut left, titles[0].1, |ui| equity(ui, &balances, mask));
            let mut right = ui.new_child(
                UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(
                        top + vec2(half + gap, 0.0),
                        vec2(half, 0.0),
                    ))
                    .layout(Layout::top_down(Align::Min)),
            );
            card(&mut right, titles[1].1, |ui| margin(ui, &balances, mask));
            right.add_space(gap);
            card(&mut right, titles[2].1, |ui| liquidity(ui, &balances, mask));
            let used = left.min_rect().union(right.min_rect());
            ui.advance_cursor_after_rect(used);
        } else {
            card(ui, titles[0].1, |ui| equity(ui, &balances, mask));
            ui.add_space(gap);
            card(ui, titles[1].1, |ui| margin(ui, &balances, mask));
            ui.add_space(gap);
            card(ui, titles[2].1, |ui| liquidity(ui, &balances, mask));
        }
        ui.add_space(gap);
        card(ui, titles[3].1, |ui| {
            currencies(ui, account, &balances, mask, look.room, &mut state.sort);
        });
    }
    if let Some(heard) = figures.heard_ms {
        ui.add_space(4.0);
        quiet(
            ui,
            &tr!(
                "Heard from IBKR at {time}. It sends account values about every three minutes.",
                time = clock(heard)
            ),
        );
    }
}
