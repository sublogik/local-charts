//! Top summary bar, underlying search/link chip, and tastytrade-style Gain/Loss/Open/Closed +
//! 30d/60d/180d/All filter controls.

use crate::i18n::{tr, tr_n};
use crate::model::panel::order_chains::{
    ChainFilter, ChainSummary, ChainTimeframe, format_signed_money,
};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, size};
use crate::ui::theme;
use eframe::egui::{
    self, Align, Color32, Layout, Rect, Response, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2,
    pos2, vec2,
};

#[derive(Clone, Copy)]
enum ChipTone {
    Neutral,
    Gain,
    Loss,
}

/// Compact search + linked-underlying chip + aggregate Total P&L / Open / Closed KPIs.
pub(super) fn show_header(
    ui: &mut Ui,
    query: &mut String,
    filter: &mut ChainFilter,
    summary: &ChainSummary,
    linked_underlying: Option<&str>,
    privacy: bool,
    wide: bool,
) {
    let pad = 10.0;
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(pad as i8, 8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            if wide {
                ui.horizontal(|ui| {
                    show_search_field(ui, query, 168.0);
                    if let Some(sym) = linked_underlying {
                        show_link_chip(ui, sym, &mut filter.follow_linked);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        show_kpis(ui, summary, privacy, true);
                    });
                });
            } else {
                // Tier S (320px): search + link chip on line 1, summary KPIs on line 2.
                ui.horizontal(|ui| {
                    let link_reserve = linked_underlying
                        .map(|sym| measure_chip(ui, sym) + 22.0)
                        .unwrap_or(0.0);
                    let search_w = (ui.available_width() - link_reserve).max(110.0);
                    show_search_field(ui, query, search_w);
                    if let Some(sym) = linked_underlying {
                        show_link_chip(ui, sym, &mut filter.follow_linked);
                    }
                });
                ui.horizontal(|ui| {
                    show_kpis(ui, summary, privacy, false);
                });
            }
        });
}

/// Compact status toggle strip (`Gain | Loss | Open | Closed`) and timeframe selector
/// (`30d | 60d | 180d | All`).
pub(super) fn show_filter_bar(ui: &mut Ui, filter: &mut ChainFilter, wide: bool) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let tf_options: Vec<(ChainTimeframe, &str)> = ChainTimeframe::ALL
                .into_iter()
                .map(|tf| (tf, tf.label()))
                .collect();
            if wide {
                ui.horizontal(|ui| {
                    show_status_chips(ui, filter);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        kit::segmented(
                            ui,
                            ui.scope_id().with("oc-timeframe"),
                            &tf_options,
                            &mut filter.timeframe,
                        );
                    });
                });
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
                    show_status_chips(ui, filter);
                });
                ui.horizontal(|ui| {
                    let avail = ui.available_width().min(220.0);
                    kit::segmented_filling(
                        ui,
                        ui.scope_id().with("oc-timeframe"),
                        &tf_options,
                        &mut filter.timeframe,
                        avail,
                    );
                });
            }
        });
}

fn show_status_chips(ui: &mut Ui, filter: &mut ChainFilter) {
    if status_chip(ui, "gain", tr!("Gain"), filter.gain, ChipTone::Gain).clicked() {
        filter.gain = !filter.gain;
    }
    if status_chip(ui, "loss", tr!("Loss"), filter.loss, ChipTone::Loss).clicked() {
        filter.loss = !filter.loss;
    }
    // Subtle neutral vertical divider between P&L outcome and lifecycle chips.
    let (sep_rect, _) = ui.allocate_exact_size(vec2(5.0, 16.0), Sense::hover());
    ui.painter().vline(
        sep_rect.center().x,
        sep_rect.y_range(),
        Stroke::new(1.0, theme::separator()),
    );
    if status_chip(ui, "open", tr!("Open"), filter.open, ChipTone::Neutral).clicked() {
        filter.open = !filter.open;
    }
    if status_chip(ui, "closed", tr!("Closed"), filter.closed, ChipTone::Neutral).clicked() {
        filter.closed = !filter.closed;
    }
}

fn status_chip(ui: &mut Ui, salt: &str, label: &str, active: bool, tone: ChipTone) -> Response {
    let galley = kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        if active { SEMIBOLD } else { MEDIUM },
        theme::text_primary(),
        f32::INFINITY,
    );
    let width = (galley.size().x + 16.0).ceil();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 22.0), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(("oc-chip", salt)), Sense::click());
    let hovered = response.hovered();
    let (fill, border, ink) = match (active, tone) {
        (true, ChipTone::Gain) => (
            theme::with_alpha(theme::up(), if hovered { 0.20 } else { 0.14 }),
            theme::with_alpha(theme::up(), 0.45),
            theme::up(),
        ),
        (true, ChipTone::Loss) => (
            theme::with_alpha(theme::down(), if hovered { 0.20 } else { 0.14 }),
            theme::with_alpha(theme::down(), 0.45),
            theme::down(),
        ),
        (true, ChipTone::Neutral) => (
            theme::selected_plate(),
            theme::card_border(true),
            theme::on_selected_plate(),
        ),
        (false, _) => (
            theme::card_fill(hovered),
            theme::card_border(hovered),
            if hovered {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        ),
    };
    ui.painter().rect_filled(rect, 5.0, fill);
    ui.painter()
        .rect_stroke(rect, 5.0, Stroke::new(1.0, border), StrokeKind::Inside);
    let text = kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        if active { SEMIBOLD } else { MEDIUM },
        ink,
        f32::INFINITY,
    );
    ui.painter().galley(
        pos2(
            rect.center().x - text.size().x / 2.0,
            rect.center().y - text.size().y / 2.0,
        ),
        text,
        ink,
    );
    let response = crate::ui::accessibility::label(response, label);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn measure_chip(ui: &Ui, label: &str) -> f32 {
    kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        MEDIUM,
        theme::text_primary(),
        f32::INFINITY,
    )
    .size()
    .x
        + 18.0
}

fn show_link_chip(ui: &mut Ui, symbol: &str, follow: &mut bool) {
    let text_g = kit::galley(
        ui,
        symbol,
        size::CAPTION + 0.5,
        if *follow { SEMIBOLD } else { MEDIUM },
        theme::text_primary(),
        f32::INFINITY,
    );
    let width = (text_g.size().x + 28.0).ceil();
    let (rect, response) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
    let hovered = response.hovered();
    let (fill, border, ink) = if *follow {
        (
            theme::selected_plate(),
            theme::card_border(true),
            theme::on_selected_plate(),
        )
    } else {
        (
            theme::card_fill(hovered),
            theme::card_border(hovered),
            if hovered {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        )
    };
    ui.painter().rect_filled(rect, 5.0, fill);
    ui.painter()
        .rect_stroke(rect, 5.0, Stroke::new(1.0, border), StrokeKind::Inside);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 11.0, rect.center().y), Vec2::splat(11.0)),
        Icon::Link,
        ink,
    );
    let g = kit::galley(
        ui,
        symbol,
        size::CAPTION + 0.5,
        if *follow { SEMIBOLD } else { MEDIUM },
        ink,
        f32::INFINITY,
    );
    ui.painter().galley(
        pos2(rect.left() + 20.0, rect.center().y - g.size().y / 2.0),
        g,
        ink,
    );
    let tip = if *follow {
        tr!("Showing chains for linked symbol {symbol}. Click to show all.", symbol = symbol)
    } else {
        tr!("Filter to linked symbol {symbol}", symbol = symbol)
    };
    let response = crate::ui::accessibility::label(response, &tip)
        .on_hover_text(tip)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.clicked() {
        *follow = !*follow;
    }
}

fn show_search_field(ui: &mut Ui, query: &mut String, width: f32) {
    let field_id = ui.scope_id().with("oc-search");
    let focused = ui.memory(|m| m.has_focus(field_id));
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
    let hovered = resp.hovered() || focused;
    ui.painter()
        .rect_filled(rect, 6.0, theme::card_fill(hovered));
    ui.painter().rect_stroke(
        rect,
        6.0,
        Stroke::new(
            1.0,
            if focused {
                theme::with_alpha(theme::text_secondary(), 0.7)
            } else {
                theme::card_border(hovered)
            },
        ),
        StrokeKind::Inside,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), Vec2::splat(12.0)),
        Icon::Magnifier,
        theme::text_secondary(),
    );
    let has_text = !query.is_empty();
    let edit_rect = Rect::from_min_max(
        pos2(rect.left() + 23.0, rect.top() + 3.0),
        pos2(rect.right() - if has_text { 22.0 } else { 6.0 }, rect.bottom() - 3.0),
    );
    let mut child = ui.new_child(UiBuilder::new().max_rect(edit_rect));
    let edit = child.add(
        kit::TextEdit::singleline(query)
            .id(field_id)
            .frame(egui::Frame::NONE)
            .hint_text(kit::text(
                tr!("Filter symbol…"),
                size::CAPTION + 1.0,
                REGULAR,
                theme::text_tertiary(),
            ))
            .font(egui::FontId::proportional(size::CAPTION + 1.0))
            .text_color(theme::text_primary())
            .desired_width(edit_rect.width()),
    );
    if resp.clicked() {
        edit.request_focus();
    }
    if has_text {
        let clear_rect = Rect::from_center_size(
            pos2(rect.right() - 11.0, rect.center().y),
            Vec2::splat(16.0),
        );
        let clear = ui
            .interact(clear_rect, field_id.with("clear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(clear_rect.center(), Vec2::splat(10.0)),
            Icon::Xmark,
            if clear.hovered() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        );
        if clear.clicked() {
            query.clear();
        }
    }
}

fn show_kpis(ui: &mut Ui, summary: &ChainSummary, privacy: bool, rtl: bool) {
    let pnl_text = format_signed_money(summary.total_pnl, privacy);
    let pnl_color = pnl_ink(summary.total_pnl, privacy);
    let count_text = tr_n!(
        summary.total_chains,
        "{count} chain",
        "{count} chains"
    );
    let breakdown = tr!(
        "{open} open · {closed} closed",
        open = summary.open_chains,
        closed = summary.closed_chains
    );

    if rtl {
        ui.label(kit::text(pnl_text, size::BODY, SEMIBOLD, pnl_color));
        ui.label(kit::text(
            tr!("Total P&L"),
            size::CAPTION,
            REGULAR,
            theme::text_secondary(),
        ));
        ui.add_space(6.0);
        ui.label(kit::text(
            breakdown,
            size::CAPTION,
            REGULAR,
            theme::text_secondary(),
        ));
    } else {
        ui.label(kit::text(
            tr!("Total P&L"),
            size::CAPTION,
            REGULAR,
            theme::text_secondary(),
        ));
        ui.label(kit::text(pnl_text, size::BODY, SEMIBOLD, pnl_color));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(kit::text(
                count_text,
                size::CAPTION,
                REGULAR,
                theme::text_secondary(),
            ));
        });
    }
}

pub(super) fn pnl_ink(value: f64, privacy: bool) -> Color32 {
    if privacy {
        return theme::text_secondary();
    }
    if value > 0.004 {
        theme::up()
    } else if value < -0.004 {
        theme::down()
    } else {
        theme::text_secondary()
    }
}
