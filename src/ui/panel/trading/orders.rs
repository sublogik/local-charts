//! Width-adaptive strictly read-only Orders panel (`PanelKind::Orders`).
//!
//! Features:
//! - `Working | Completed | All` segment control (`kit::segmented`), Account filter, `Group plans`
//!   toggle (indented hairline bracket joining Entry / TP1 / SL1 pairs), Search (`kit::TextEdit`).
//! - Status badges (`Working`, `Partly filled`, `Filled`, `Cancelled`, `Rejected`, `External RO`,
//!   `Pending cancel`, `Triggered · Unfilled`), strictly read-only badge for IBKR (ZERO write,
//!   edit, or cancel buttons).
//! - Tier S (`320 px`) compact list: `Sym+Side+Role | Price | Fill/Qty | Status`.
//! - Clicking any row broadcasts its underlying symbol to the Link Group.

use super::{
    Tier, TradingPanelContext, TradingPanelEvent, account_picker, inline_badge, paint_cell_text,
    paint_row_hover, search_box, show_status_band, show_unconfigured_empty, toggle_chip,
};
use crate::i18n::{tr, tr_n};
use crate::model::panel::trading::orders::{
    OrderBucket, OrderDisplayRow, OrderRoleKind, OrderRow, OrderSide, OrderStatusKind,
    OrdersFilter, PlanBracket, build_order_rows, count_buckets,
};
use crate::model::panel::trading::{
    TradingOrigin, TradingSnapshot, format_clock_hms, format_price, redact_sensitive_text,
};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::theme;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2,
    vec2,
};

pub const ORDERS_FILTER_KEY: &str = "orders_filter";

#[derive(Clone, Debug, Default)]
pub struct OrdersView {
    pub filter: OrdersFilter,
    pub query: String,
}

impl OrdersView {
    pub fn with_filter(filter: OrdersFilter) -> Self {
        Self {
            filter,
            query: String::new(),
        }
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        snapshot: &TradingSnapshot,
        ctx: &TradingPanelContext<'_>,
    ) -> Vec<TradingPanelEvent> {
        let mut events = Vec::new();
        let before = self.filter.clone();
        let tier = Tier::of(ui.available_width());
        ui.spacing_mut().item_spacing = Vec2::ZERO;

        let (working_cnt, completed_cnt, _all_cnt) =
            count_buckets(&snapshot.orders, self.filter.account.as_deref(), &self.query);

        // 1. Toolbar
        self.show_toolbar(ui, snapshot, ctx, tier, working_cnt, completed_cnt);
        kit::panel_divider(ui);

        // 2. Non-Ready status band
        show_status_band(ui, snapshot);

        if self.filter != before
            && let Ok(value) = serde_json::to_value(&self.filter)
        {
            events.push(TradingPanelEvent::KeepSetting {
                key: ORDERS_FILTER_KEY,
                value,
            });
        }

        // 3. Empty states
        if snapshot.is_unconfigured() {
            show_unconfigured_empty(ui, Icon::Layers, tr!("Orders"));
            return events;
        }
        if snapshot.orders.is_empty() {
            kit::empty_state(
                ui,
                ui.available_rect_before_wrap(),
                Icon::Layers,
                tr!("No orders yet"),
                tr!("Working and completed orders from Paper Trading and read-only IBKR accounts appear here."),
            );
            return events;
        }

        let display_rows = build_order_rows(&snapshot.orders, &self.filter, &self.query);
        if display_rows.is_empty() {
            let title = match self.filter.bucket {
                OrderBucket::Working => tr!("No working orders"),
                OrderBucket::Completed => tr!("No completed orders"),
                OrderBucket::All => tr!("No matching orders"),
            };
            kit::empty_state(
                ui,
                ui.available_rect_before_wrap(),
                Icon::Layers,
                title,
                tr!("Switch filter bucket or clear your search query to see other orders."),
            );
            return events;
        }

        // 4. Table header
        show_table_header(ui, tier);
        kit::panel_divider(ui);

        // 5. Virtualized rows
        let footer_h = 26.0;
        let list_h = (ui.available_height() - footer_h - 1.0).max(60.0);
        let row_h = if tier == Tier::Small { 28.0 } else { 32.0 };

        egui::ScrollArea::vertical()
            .id_salt("trading-orders-rows")
            .max_height(list_h)
            .auto_shrink([false, false])
            .show_rows(ui, row_h, display_rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for idx in range {
                    let item = &display_rows[idx];
                    if show_order_row(ui, row_h, item, tier, ctx) {
                        events.push(TradingPanelEvent::OpenSymbol(item.row.underlying.clone()));
                    }
                }
            });

        kit::panel_divider(ui);

        // 6. Footer
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.set_min_height(22.0);
                ui.horizontal(|ui| {
                    let count_txt = tr_n!(display_rows.len(), "{count} order", "{count} orders");
                    ui.label(kit::text(
                        count_txt,
                        size::CAPTION,
                        REGULAR,
                        theme::text_secondary(),
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(kit::text(
                            tr!("Read-only snapshot"),
                            size::CAPTION,
                            REGULAR,
                            theme::text_tertiary(),
                        ));
                    });
                });
            });

        events
    }

    fn show_toolbar(
        &mut self,
        ui: &mut Ui,
        snapshot: &TradingSnapshot,
        ctx: &TradingPanelContext<'_>,
        tier: Tier,
        working_cnt: usize,
        _completed_cnt: usize,
    ) {
        let working_lbl = if working_cnt > 0 {
            format!("{} ({working_cnt})", tr!("Working"))
        } else {
            tr!("Working").to_owned()
        };
        let completed_lbl = tr!("Completed");
        let all_lbl = tr!("All");
        let segs = [
            (OrderBucket::Working, working_lbl.as_str()),
            (OrderBucket::Completed, completed_lbl),
            (OrderBucket::All, all_lbl),
        ];

        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                if tier == Tier::Small {
                    ui.horizontal(|ui| {
                        kit::segmented(
                            ui,
                            ui.scope_id().with("ord-bucket"),
                            &segs,
                            &mut self.filter.bucket,
                        );
                    });
                    ui.horizontal(|ui| {
                        account_picker(
                            ui,
                            "ord-acct",
                            &snapshot.accounts,
                            &mut self.filter.account,
                            true,
                            ctx.privacy_mode,
                        );
                        let w = (ui.available_width() - 4.0).max(80.0);
                        search_box(ui, "ord-q", &mut self.query, w);
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        kit::segmented(
                            ui,
                            ui.scope_id().with("ord-bucket"),
                            &segs,
                            &mut self.filter.bucket,
                        );
                        account_picker(
                            ui,
                            "ord-acct",
                            &snapshot.accounts,
                            &mut self.filter.account,
                            true,
                            ctx.privacy_mode,
                        );
                        if toggle_chip(
                            ui,
                            "ord-grp-plans",
                            tr!("Group plans"),
                            self.filter.group_plans,
                        )
                        .clicked()
                        {
                            self.filter.group_plans = !self.filter.group_plans;
                        }
                        search_box(
                            ui,
                            "ord-q",
                            &mut self.query,
                            if tier == Tier::Large { 148.0 } else { 110.0 },
                        );
                        if snapshot.ibkr_read_only || snapshot.has_ibkr {
                            inline_badge(ui, tr!("IBKR read-only"), Tone::Neutral);
                        }
                    });
                }
            });
    }
}

#[derive(Clone, Copy)]
enum OrderCol {
    Instrument,
    Side,
    Role,
    Type,
    FillQty,
    Limit,
    Stop,
    Tif,
    Status,
    Time,
}

struct ColSpec {
    kind: OrderCol,
    title: &'static str,
    x: f32,
    w: f32,
    right: bool,
}

fn order_columns(avail: f32, tier: Tier) -> Vec<ColSpec> {
    let w = avail.max(280.0);
    match tier {
        // Tier S (320px): Sym+Side+Role | Price | Fill/Qty | Status
        Tier::Small => {
            let status_w = 68.0;
            let qty_w = 56.0;
            let px_w = 64.0;
            let sym_w = (w - status_w - qty_w - px_w).max(100.0);
            vec![
                ColSpec { kind: OrderCol::Instrument, title: tr!("Order"), x: 0.0, w: sym_w, right: false },
                ColSpec { kind: OrderCol::Limit, title: tr!("Price"), x: sym_w, w: px_w, right: true },
                ColSpec { kind: OrderCol::FillQty, title: tr!("Fill/Qty"), x: sym_w + px_w, w: qty_w, right: true },
                ColSpec { kind: OrderCol::Status, title: tr!("Status"), x: sym_w + px_w + qty_w, w: status_w, right: true },
            ]
        }
        Tier::Medium => {
            let fixed = [
                (OrderCol::Side, tr!("Side"), 44.0, false),
                (OrderCol::Role, tr!("Role"), 54.0, false),
                (OrderCol::Type, tr!("Type"), 54.0, false),
                (OrderCol::FillQty, tr!("Fill/Qty"), 68.0, true),
                (OrderCol::Limit, tr!("Limit"), 66.0, true),
                (OrderCol::Stop, tr!("Stop"), 66.0, true),
                (OrderCol::Status, tr!("Status"), 96.0, true),
            ];
            pack_cols(w, tr!("Instrument"), 108.0, &fixed)
        }
        Tier::Large => {
            let fixed = [
                (OrderCol::Side, tr!("Action"), 48.0, false),
                (OrderCol::Role, tr!("Role"), 64.0, false),
                (OrderCol::Type, tr!("Type"), 64.0, false),
                (OrderCol::FillQty, tr!("Filled / Qty"), 76.0, true),
                (OrderCol::Limit, tr!("Limit"), 70.0, true),
                (OrderCol::Stop, tr!("Stop"), 70.0, true),
                (OrderCol::Tif, tr!("TIF"), 80.0, false),
                (OrderCol::Status, tr!("Status"), 108.0, true),
                (OrderCol::Time, tr!("Time"), 62.0, true),
            ];
            pack_cols(w, tr!("Instrument"), 124.0, &fixed)
        }
    }
}

fn pack_cols(
    w: f32,
    first_title: &'static str,
    first_min: f32,
    fixed: &[(OrderCol, &'static str, f32, bool)],
) -> Vec<ColSpec> {
    let fixed_sum: f32 = fixed.iter().map(|c| c.2).sum();
    let sym_w = (w - fixed_sum).max(first_min);
    let scale = if sym_w + fixed_sum > w {
        w / (sym_w + fixed_sum)
    } else {
        1.0
    };
    let mut out = Vec::with_capacity(fixed.len() + 1);
    let mut x = 0.0;
    let sw = sym_w * scale;
    out.push(ColSpec {
        kind: OrderCol::Instrument,
        title: first_title,
        x,
        w: sw,
        right: false,
    });
    x += sw;
    for &(kind, title, cw, right) in fixed {
        let scw = cw * scale;
        out.push(ColSpec {
            kind,
            title,
            x,
            w: scw,
            right,
        });
        x += scw;
    }
    out
}

fn show_table_header(ui: &mut Ui, tier: Tier) {
    let cols = order_columns(ui.available_width(), tier);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, theme::chrome());
    for col in cols {
        let mut cell = Rect::from_min_max(
            pos2(rect.left() + col.x, rect.top()),
            pos2(rect.left() + col.x + col.w, rect.bottom()),
        )
        .shrink2(vec2(4.0, 0.0));
        if matches!(col.kind, OrderCol::Tif) {
            cell.min.x += 8.0;
        }
        paint_cell_text(
            ui,
            cell,
            col.title,
            size::CAPTION,
            MEDIUM,
            theme::text_secondary(),
            col.right,
        );
    }
}

fn show_order_row(
    ui: &mut Ui,
    row_h: f32,
    item: &OrderDisplayRow<'_>,
    tier: Tier,
    ctx: &TradingPanelContext<'_>,
) -> bool {
    let row = item.row;
    let cols = order_columns(ui.available_width(), tier);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
    let hovered = resp.hovered();
    let is_linked_active = ctx
        .linked_symbol
        .is_some_and(|s| s.eq_ignore_ascii_case(&row.underlying));

    if is_linked_active {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, theme::selected_tint(hovered));
    } else {
        paint_row_hover(ui, rect, hovered);
    }

    let font_sz = if tier == Tier::Small {
        size::CAPTION
    } else {
        size::BODY - 0.5
    };

    for col in &cols {
        let cell = Rect::from_min_max(
            pos2(rect.left() + col.x, rect.top()),
            pos2(rect.left() + col.x + col.w, rect.bottom()),
        )
        .shrink2(vec2(4.0, 0.0));

        match col.kind {
            OrderCol::Instrument => {
                let indent_px = if item.indent > 0 { 14.0 } else { 2.0 };
                if item.indent > 0 {
                    // Paint clean hairline bracket joining Entry -> TP1 / SL1 pairs.
                    let bx = cell.left() + 5.0;
                    let bottom_y = match item.bracket {
                        PlanBracket::Branch => rect.bottom(),
                        PlanBracket::LastBranch | PlanBracket::None => rect.center().y,
                    };
                    ui.painter().vline(
                        bx,
                        rect.top()..=bottom_y,
                        Stroke::new(1.0, theme::separator()),
                    );
                    ui.painter().hline(
                        bx..=(bx + 6.0),
                        rect.center().y,
                        Stroke::new(1.0, theme::separator()),
                    );
                }
                let text_rect = Rect::from_min_max(
                    pos2(cell.left() + indent_px, cell.top()),
                    cell.max,
                );
                let label = if tier == Tier::Small {
                    let s = match row.side {
                        OrderSide::Buy => "B",
                        OrderSide::Sell => "S",
                    };
                    if row.role_badge.is_empty() {
                        format!("{} {s}", row.symbol)
                    } else {
                        format!("{} {s} {}", row.symbol, row.role_badge)
                    }
                } else if let Some(tag) = &row.source_tag {
                    format!("{} ({tag})", row.symbol)
                } else {
                    row.symbol.clone()
                };
                paint_cell_text(
                    ui,
                    text_rect,
                    &label,
                    font_sz,
                    if item.indent == 0 { SEMIBOLD } else { REGULAR },
                    theme::text_primary(),
                    false,
                );
            }
            OrderCol::Side => {
                let ink = match row.side {
                    OrderSide::Buy => theme::up(),
                    OrderSide::Sell => theme::down(),
                };
                paint_cell_text(ui, cell, row.side.short_label(), size::CAPTION, SEMIBOLD, ink, false);
            }
            OrderCol::Role => {
                let text = if row.role_badge.is_empty() {
                    "—"
                } else {
                    row.role_badge.as_str()
                };
                let ink = match row.role {
                    OrderRoleKind::TakeProfit => theme::up(),
                    OrderRoleKind::StopLoss => theme::down(),
                    OrderRoleKind::Entry => theme::text_primary(),
                    OrderRoleKind::Standalone => theme::text_tertiary(),
                };
                paint_cell_text(ui, cell, text, size::CAPTION, MEDIUM, ink, false);
            }
            OrderCol::Type => {
                paint_cell_text(
                    ui,
                    cell,
                    &row.order_type,
                    size::CAPTION,
                    REGULAR,
                    theme::text_secondary(),
                    false,
                );
            }
            OrderCol::FillQty => {
                let txt = row.filled_of_total_text(ctx.privacy_mode);
                paint_cell_text(ui, cell, &txt, font_sz, REGULAR, theme::text_primary(), true);
            }
            OrderCol::Limit => {
                let px = if tier == Tier::Small {
                    row.limit_price.or(row.stop_price).or(row.avg_fill_price)
                } else {
                    row.limit_price
                };
                let txt = format_price(px, false);
                paint_cell_text(ui, cell, &txt, font_sz, REGULAR, theme::text_primary(), true);
            }
            OrderCol::Stop => {
                let txt = format_price(row.stop_price, false);
                paint_cell_text(
                    ui,
                    cell,
                    &txt,
                    font_sz,
                    REGULAR,
                    theme::text_secondary(),
                    true,
                );
            }
            OrderCol::Tif => {
                let txt = row.tif_session_text();
                let padded = Rect::from_min_max(pos2(cell.left() + 8.0, cell.top()), cell.max);
                paint_cell_text(
                    ui,
                    padded,
                    &txt,
                    size::CAPTION,
                    REGULAR,
                    theme::text_secondary(),
                    false,
                );
            }
            OrderCol::Status => {
                paint_status_badge(ui, cell, row, tier == Tier::Small);
            }
            OrderCol::Time => {
                let txt = format_clock_hms(Some(row.timestamp_ms));
                paint_cell_text(
                    ui,
                    cell,
                    &txt,
                    size::CAPTION,
                    REGULAR,
                    theme::text_tertiary(),
                    true,
                );
            }
        }
    }

    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::separator()),
    );

    let tip = build_order_tooltip(row, ctx.privacy_mode);
    let resp = resp.on_hover_text(tip);
    let resp = if ctx.linked {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.clicked()
}

fn paint_status_badge(ui: &Ui, cell: Rect, row: &OrderRow, compact: bool) {
    let status = if row.is_external_ro && row.status == OrderStatusKind::Working {
        OrderStatusKind::ExternalRo
    } else {
        row.status
    };
    let (fg, bg): (Color32, Color32) = match status {
        OrderStatusKind::Working => (
            theme::text_primary(),
            theme::card_fill(true),
        ),
        OrderStatusKind::PartlyFilled => (kit::ORANGE, theme::with_alpha(kit::ORANGE, 0.14)),
        OrderStatusKind::Filled => (kit::GREEN, theme::with_alpha(kit::GREEN, 0.13)),
        OrderStatusKind::Cancelled | OrderStatusKind::Inactive => (
            theme::text_secondary(),
            theme::card_fill(false),
        ),
        OrderStatusKind::Rejected
        | OrderStatusKind::PendingCancel
        | OrderStatusKind::TriggeredUnfilled => (kit::RED, theme::with_alpha(kit::RED, 0.15)),
        OrderStatusKind::ExternalRo => (kit::ORANGE, theme::with_alpha(kit::ORANGE, 0.12)),
    };

    let label = if compact {
        match status {
            OrderStatusKind::Working => tr!("Work"),
            OrderStatusKind::PartlyFilled => tr!("Part"),
            OrderStatusKind::Filled => tr!("Fill"),
            OrderStatusKind::Cancelled => tr!("Canc"),
            OrderStatusKind::Rejected => tr!("Rej"),
            OrderStatusKind::PendingCancel => tr!("Canc…"),
            OrderStatusKind::TriggeredUnfilled => tr!("Trig"),
            OrderStatusKind::ExternalRo => tr!("RO"),
            OrderStatusKind::Inactive => tr!("Off"),
        }
    } else {
        status.label()
    };

    let g = kit::galley(ui, label, size::CAPTION, SEMIBOLD, fg, cell.width());
    let pill_w = (g.size().x + 10.0).min(cell.width());
    let pill = Rect::from_min_size(
        pos2(cell.right() - pill_w, cell.center().y - 9.0),
        vec2(pill_w, 18.0),
    );
    ui.painter().rect_filled(pill, CornerRadius::same(4), bg);
    ui.painter().rect_stroke(
        pill,
        CornerRadius::same(4),
        Stroke::new(1.0, theme::with_alpha(fg, 0.30)),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(
            pill.center().x - g.size().x / 2.0,
            pill.center().y - g.size().y / 2.0,
        ),
        g,
        fg,
    );
}

pub(super) fn build_order_tooltip(row: &OrderRow, privacy: bool) -> String {
    let origin = match row.origin {
        TradingOrigin::Paper => tr!("Paper"),
        TradingOrigin::Ibkr => tr!("IBKR read-only — manage in IBKR's app"),
    };
    if let Some(reason) = row.reason.as_deref().filter(|r| !r.is_empty()) {
        let safe_reason = redact_sensitive_text(reason, privacy);
        format!("{} {} · {origin} · {safe_reason}", row.symbol, row.order_type)
    } else {
        format!("{} {} · {origin}", row.symbol, row.order_type)
    }
}
