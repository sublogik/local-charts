//! The Status line page of the chart settings: what the values line and the indicator legend
//! write. Each switch writes straight into the chart's canvas, as the Canvas page's do.

use crate::i18n::tr;
use crate::model::chart::canvas::{ChartCanvas, StatusItem, TitleFormat};
use crate::ui::chart::card::ChartCard;
use crate::ui::chart::settings::rows as card;
use crate::ui::icons::Icon;
use crate::ui::kit;
use eframe::egui::Ui;
use std::cell::Cell;

/// The interval, logo and exchange have their own visibility, even when the
/// title is off. Picking a format restores a hidden title.
fn instrument(ui: &mut Ui, canvas: &mut ChartCanvas) -> bool {
    let before = canvas.status_line;
    let labels = TitleFormat::ALL.map(|format| format.label().to_owned());
    let selected = TitleFormat::ALL
        .iter()
        .position(|format| *format == before.title_format)
        .unwrap_or_default();
    let reserved = kit::fitted_picker_width(ui, 0., &labels) + 52.;
    let mut title = before.symbol_title;
    let mut picked = None;
    card::card_below(
        ui,
        Icon::Eye,
        tr!("Symbol title"),
        Some(tr!(
            "Show the title and watchlist star. Data warnings stay visible."
        )),
        reserved,
        |ui| {
            card::switch(ui, &mut title);
            picked = kit::menu_picker_fitted(ui, 0., &labels, selected, true);
        },
        Some(|ui: &mut Ui| {
            for (item, title) in [
                (StatusItem::Logo, tr!("Logo")),
                (StatusItem::Interval, tr!("Interval")),
                (StatusItem::Exchange, tr!("Exchange")),
            ] {
                card::sub_row(ui, title, None, |ui| {
                    let mut visible = canvas.shows(item);
                    if card::switch(ui, &mut visible) {
                        canvas.toggle(item);
                    }
                });
            }
        }),
    );
    if let Some(index) = picked {
        canvas.status_line.title_format = TitleFormat::ALL[index];
        title = true;
    }
    canvas.status_line.symbol_title = title;
    canvas.status_line != before
}

pub fn page(ui: &mut Ui, chart: &mut ChartCard) {
    ui.spacing_mut().item_spacing.y = card::SPACING;
    card::section_title(ui, tr!("Instrument"), None);
    let mut appearance = chart.appearance();
    if instrument(ui, &mut appearance.canvas) {
        chart.set_appearance(appearance);
    }
    let rows = [
        (
            StatusItem::ChartValues,
            tr!("Chart values"),
            tr!(
                "Open, high, low and close above the chart, for the bar under the crosshair or else the last one."
            ),
        ),
        (
            StatusItem::BarChange,
            tr!("Bar change values"),
            tr!("How far the bar moved, beside the chart's title."),
        ),
        (
            StatusItem::Volume,
            tr!("Volume"),
            tr!("Show bar volume unless the Volume indicator already displays it."),
        ),
        (
            StatusItem::DayChange,
            tr!("Last day change values"),
            tr!(
                "Compare the latest price with the previous trading day's close. A dash means the close is unavailable."
            ),
        ),
        (
            StatusItem::MarketSession,
            tr!("Market session"),
            tr!(
                "Show the current session beside the symbol. Hover for trading hours and the next change."
            ),
        ),
        (
            StatusItem::TradeButtons,
            tr!("Show Buy/Sell buttons"),
            tr!(
                "Show shortcuts to the order ticket when trading is available. Opening a ticket never places an order."
            ),
        ),
        (
            StatusItem::Titles,
            tr!("Indicator titles"),
            tr!("Each indicator's name in the legend, with its inputs."),
        ),
        (
            StatusItem::Inputs,
            tr!("Indicator inputs"),
            tr!("The settings an indicator is computed with, after its name."),
        ),
        (
            StatusItem::Values,
            tr!("Indicator values"),
            tr!("Each indicator's readings, in the colours it draws with."),
        ),
    ];
    // A switch that needs another is a row inside that one's card.
    for &(item, title, hint) in rows.iter().filter(|row| row.0.parent().is_none()) {
        if item == StatusItem::Titles {
            ui.add_space(8.);
            kit::divider(ui);
            ui.add_space(8.);
            card::section_title(ui, tr!("Indicators"), None);
        }
        let children: Vec<_> = rows
            .iter()
            .filter(|row| row.0.parent() == Some(item))
            .map(|&(child, title, hint)| {
                let applies = appearance.canvas.applies(child);
                (child, title, hint, applies, appearance.canvas.shows(child))
            })
            .collect();
        let mut on = appearance.canvas.shows(item);
        // Written by the card's control or by a row under it.
        let toggled = Cell::new(None);
        let below = (!children.is_empty()).then_some(|ui: &mut Ui| {
            for (child, title, hint, applies, mut on) in children {
                ui.add_enabled_ui(applies, |ui| {
                    card::sub_row(ui, title, Some(hint), |ui| {
                        if card::switch(ui, &mut on) {
                            toggled.set(Some(child));
                        }
                    });
                });
            }
        });
        card::card_below(
            ui,
            Icon::Eye,
            title,
            Some(hint),
            card::CONTROL_RESERVE,
            |ui| {
                if card::switch(ui, &mut on) {
                    toggled.set(Some(item));
                }
            },
            below,
        );
        if let Some(item) = toggled.get() {
            appearance.canvas.toggle(item);
            chart.set_appearance(appearance);
        }
    }
}
