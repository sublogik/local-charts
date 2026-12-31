//! Width-adaptive strictly read-only Trades panel (`PanelKind::Trades`).
//!
//! Features:
//! - Period filter (`Today | 7D | MTD | 1M | 3M | YTD | All`), Account filter, `Summary view`
//!   toggle, Search (`kit::TextEdit`).
//! - Period Summary Strip (`Trades · Comm · Realized P&L`), 100% masked under Privacy Mode.
//! - Virtualized single scrolling list (`ScrollArea::show_rows`) with collapsible Day Group
//!   headers (`Dec 30, 2026 · 14 trades · +$1,420.50`) + collapsible Combo parent rows.
//! - Tier S (`320 px`) compact list: `Time | Sym+Side | Qty@Px | Realized`.
//! - Clicking any execution or summary row broadcasts its underlying symbol to the Link Group.

use super::{
    Tier, TradingPanelContext, TradingPanelEvent, account_picker, compact_picker_button,
    paint_cell_text, paint_row_hover, pnl_ink, search_box, show_status_band,
    show_unconfigured_empty, toggle_chip,
};
use crate::i18n::{tr, tr_n};
use crate::model::panel::trading::trades::{
    TradeActionKind, TradeListItem, TradePeriod, TradeRow, TradesFilter, TradesPeriodSummary,
    build_trades_list,
};
use crate::model::panel::trading::{
    MISSING, PRIVACY_MASK, TradingSnapshot, format_clock_hms, format_price, format_qty,
    format_signed_money_ccy,
};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, size};
use crate::ui::theme;
use eframe::egui::{
    self, Align, CornerRadius, Layout, Rect, RectAlign, Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use std::collections::BTreeSet;

pub const TRADES_FILTER_KEY: &str = "trades_filter";

#[derive(Clone, Debug, Default)]
pub struct TradesView {
    pub filter: TradesFilter,
    pub query: String,
    pub collapsed_days: BTreeSet<i64>,
    pub expanded_combos: BTreeSet<String>,
}

impl TradesView {
    pub fn with_filter(filter: TradesFilter) -> Self {
        Self {
            filter,
            query: String::new(),
            collapsed_days: BTreeSet::new(),
            expanded_combos: BTreeSet::new(),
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

        // 1. Toolbar
        self.show_toolbar(ui, snapshot, ctx, tier);
        kit::panel_divider(ui);

        // 2. Non-Ready status band
        show_status_band(ui, snapshot);

        if self.filter != before
            && let Ok(value) = serde_json::to_value(&self.filter)
        {
            events.push(TradingPanelEvent::KeepSetting {
                key: TRADES_FILTER_KEY,
                value,
            });
        }

        // 3. Empty states
        if snapshot.is_unconfigured() {
            show_unconfigured_empty(ui, Icon::ClockArrow, tr!("Trades"));
            return events;
        }
        if snapshot.trades.is_empty() {
            kit::empty_state(
                ui,
                ui.available_rect_before_wrap(),
                Icon::ClockArrow,
                tr!("No trades yet"),
                tr!("Executions from Paper Trading and connected read-only IBKR accounts appear here."),
            );
            return events;
        }

        let (summary, items) = build_trades_list(
            &snapshot.trades,
            &self.filter,
            &self.query,
            ctx.now_ms,
            &self.collapsed_days,
            &self.expanded_combos,
        );

        // 4. Period Summary Strip
        show_summary_strip(ui, &summary, ctx.privacy_mode, tier);
        kit::panel_divider(ui);

        if items.is_empty() {
            kit::empty_state(
                ui,
                ui.available_rect_before_wrap(),
                Icon::ClockArrow,
                tr!("No trades in this period"),
                tr!("Choose a wider period or clear your search query."),
            );
            return events;
        }

        // 5. Column Header
        show_table_header(ui, tier, self.filter.summary_view);
        kit::panel_divider(ui);

        // 6. Virtualized single scrolling list (`ScrollArea::show_rows`)
        let row_h = if tier == Tier::Small { 28.0 } else { 30.0 };
        let mut toggle_day: Option<i64> = None;
        let mut toggle_combo: Option<String> = None;

        egui::ScrollArea::vertical()
            .id_salt("trading-trades-rows")
            .auto_shrink([false, false])
            .show_rows(ui, row_h, items.len(), |ui, range| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for idx in range {
                    match &items[idx] {
                        TradeListItem::DayHeader {
                            day_key,
                            date_label,
                            trade_count,
                            realized_pnl,
                            currency,
                            expanded,
                        } => {
                            if show_day_header_row(
                                ui,
                                row_h,
                                date_label,
                                *trade_count,
                                *realized_pnl,
                                currency,
                                *expanded,
                                ctx.privacy_mode,
                            ) {
                                toggle_day = Some(*day_key);
                            }
                        }
                        TradeListItem::ComboParent {
                            combo_id,
                            underlying: _,
                            label,
                            timestamp_ms,
                            leg_count,
                            net_price,
                            commission,
                            realized_pnl,
                            currency,
                            expanded,
                        } => {
                            if show_combo_parent_row(
                                ui,
                                row_h,
                                label,
                                *timestamp_ms,
                                *leg_count,
                                *net_price,
                                *commission,
                                *realized_pnl,
                                currency,
                                *expanded,
                                tier,
                                ctx.privacy_mode,
                            ) {
                                toggle_combo = Some(combo_id.clone());
                            }
                        }
                        TradeListItem::Execution { row, indent } => {
                            if show_execution_row(ui, row_h, row, *indent, tier, ctx) {
                                events.push(TradingPanelEvent::OpenSymbol(row.underlying.clone()));
                            }
                        }
                        TradeListItem::SummaryRow {
                            underlying,
                            symbol,
                            bought_qty,
                            sold_qty,
                            vwap,
                            trade_count,
                            commission,
                            realized_pnl,
                            currency,
                            ..
                        } => {
                            if show_summary_item_row(
                                ui,
                                row_h,
                                underlying,
                                symbol,
                                *bought_qty,
                                *sold_qty,
                                *vwap,
                                *trade_count,
                                *commission,
                                *realized_pnl,
                                currency,
                                tier,
                                ctx,
                            ) {
                                events.push(TradingPanelEvent::OpenSymbol(underlying.clone()));
                            }
                        }
                    }
                }
            });

        if let Some(day) = toggle_day {
            if !self.collapsed_days.remove(&day) {
                self.collapsed_days.insert(day);
            }
        }
        if let Some(cid) = toggle_combo {
            if !self.expanded_combos.remove(&cid) {
                self.expanded_combos.insert(cid);
            }
        }

        events
    }

    fn show_toolbar(
        &mut self,
        ui: &mut Ui,
        snapshot: &TradingSnapshot,
        ctx: &TradingPanelContext<'_>,
        tier: Tier,
    ) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                if tier == Tier::Small {
                    ui.horizontal(|ui| {
                        period_picker(ui, &mut self.filter.period);
                        if toggle_chip(
                            ui,
                            "trd-sum",
                            tr!("Summary"),
                            self.filter.summary_view,
                        )
                        .clicked()
                        {
                            self.filter.summary_view = !self.filter.summary_view;
                        }
                        let w = (ui.available_width() - 4.0).max(72.0);
                        search_box(ui, "trd-q", &mut self.query, w);
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        if tier == Tier::Large {
                            let opts: Vec<(TradePeriod, &str)> = TradePeriod::ALL
                                .into_iter()
                                .map(|p| (p, p.label()))
                                .collect();
                            kit::segmented(
                                ui,
                                ui.scope_id().with("trd-period"),
                                &opts,
                                &mut self.filter.period,
                            );
                        } else {
                            period_picker(ui, &mut self.filter.period);
                        }
                        account_picker(
                            ui,
                            "trd-acct",
                            &snapshot.accounts,
                            &mut self.filter.account,
                            true,
                            ctx.privacy_mode,
                        );
                        if toggle_chip(
                            ui,
                            "trd-sum",
                            tr!("Summary view"),
                            self.filter.summary_view,
                        )
                        .clicked()
                        {
                            self.filter.summary_view = !self.filter.summary_view;
                        }
                        search_box(
                            ui,
                            "trd-q",
                            &mut self.query,
                            if tier == Tier::Large { 140.0 } else { 108.0 },
                        );
                    });
                }
            });
    }
}

fn period_picker(ui: &mut Ui, selected: &mut TradePeriod) {
    let trigger = compact_picker_button(ui, "trd-period-dd", selected.label(), Some(Icon::Calendar));
    let labels: Vec<&str> = TradePeriod::ALL.iter().map(|p| p.label()).collect();
    if let Some(pick) = kit::fitted_menu(ui, &trigger, RectAlign::BOTTOM_START, &labels, |ui| {
        let mut out = None;
        for &p in &TradePeriod::ALL {
            if kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: *selected == p,
                    ..kit::MenuRow::new(p.label())
                },
            )
            .clicked()
            {
                out = Some(p);
                ui.close();
            }
        }
        out
    })
    .flatten()
    {
        *selected = pick;
    }
}

fn show_summary_strip(
    ui: &mut Ui,
    summary: &TradesPeriodSummary,
    privacy: bool,
    tier: Tier,
) {
    egui::Frame::new()
        .fill(theme::card_fill(false))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                let count_txt = tr_n!(summary.trade_count, "{count} trade", "{count} trades");
                ui.label(kit::text(
                    count_txt,
                    size::CAPTION,
                    SEMIBOLD,
                    theme::text_primary(),
                ));
                if tier != Tier::Small {
                    let bs = format!("({}B · {}S)", summary.buy_count, summary.sell_count);
                    ui.label(kit::text(bs, size::CAPTION, REGULAR, theme::text_secondary()));
                    ui.label(kit::text("·", size::CAPTION, REGULAR, theme::text_tertiary()));
                    let comm_txt = format!(
                        "{} {}",
                        tr!("Comm"),
                        format_signed_money_ccy(
                            Some(summary.total_commission),
                            &summary.currency,
                            privacy
                        )
                    );
                    ui.label(kit::text(
                        comm_txt,
                        size::CAPTION,
                        REGULAR,
                        theme::text_secondary(),
                    ));
                    if summary.pending_commission_count > 0 {
                        let pend = tr!(
                            "· {count} pending",
                            count = summary.pending_commission_count
                        );
                        ui.label(kit::text(pend, size::CAPTION, REGULAR, kit::ORANGE));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let pnl_txt = format_signed_money_ccy(
                        summary.total_realized_pnl,
                        &summary.currency,
                        privacy,
                    );
                    ui.label(kit::text(
                        pnl_txt,
                        size::CAPTION + 0.5,
                        SEMIBOLD,
                        pnl_ink(summary.total_realized_pnl, privacy),
                    ));
                    if tier != Tier::Small {
                        ui.label(kit::text(
                            tr!("Realized P&L"),
                            size::CAPTION,
                            REGULAR,
                            theme::text_secondary(),
                        ));
                    }
                });
            });
        });
}

#[derive(Clone, Copy)]
enum TradeCol {
    Time,
    Instrument,
    Action,
    Qty,
    Price,
    Venue,
    OrderType,
    Comm,
    Realized,
}

struct ColSpec {
    kind: TradeCol,
    title: &'static str,
    x: f32,
    w: f32,
    right: bool,
}

fn trade_columns(avail: f32, tier: Tier, summary_view: bool) -> Vec<ColSpec> {
    let w = avail.max(280.0);
    match tier {
        // Tier S (320px): Time | Sym+Side | Qty@Px | Realized
        Tier::Small => {
            let pnl_w = 72.0;
            let qp_w = 88.0;
            let time_w = 50.0;
            let sym_w = (w - pnl_w - qp_w - time_w).max(86.0);
            vec![
                ColSpec { kind: TradeCol::Time, title: if summary_view { tr!("Cnt") } else { tr!("Time") }, x: 0.0, w: time_w, right: false },
                ColSpec { kind: TradeCol::Instrument, title: tr!("Symbol"), x: time_w, w: sym_w, right: false },
                ColSpec { kind: TradeCol::Price, title: if summary_view { tr!("VWAP") } else { tr!("Qty @ Px") }, x: time_w + sym_w, w: qp_w, right: true },
                ColSpec { kind: TradeCol::Realized, title: tr!("Realized"), x: time_w + sym_w + qp_w, w: pnl_w, right: true },
            ]
        }
        Tier::Medium => {
            let fixed = [
                (TradeCol::Action, if summary_view { tr!("B / S") } else { tr!("Action") }, 64.0, false),
                (TradeCol::Qty, if summary_view { tr!("Trades") } else { tr!("Qty") }, 56.0, true),
                (TradeCol::Price, if summary_view { tr!("VWAP") } else { tr!("Price") }, 74.0, true),
                (TradeCol::Comm, tr!("Comm"), 66.0, true),
                (TradeCol::Realized, tr!("Realized"), 86.0, true),
            ];
            pack_trade_cols(w, !summary_view, 58.0, 110.0, &fixed)
        }
        Tier::Large => {
            let fixed = [
                (TradeCol::Action, if summary_view { tr!("Bought / Sold") } else { tr!("Action") }, 84.0, false),
                (TradeCol::Qty, if summary_view { tr!("Fills") } else { tr!("Qty") }, 60.0, true),
                (TradeCol::Price, if summary_view { tr!("VWAP") } else { tr!("Price") }, 82.0, true),
                (TradeCol::Venue, tr!("Exchange"), 76.0, false),
                (TradeCol::OrderType, tr!("Type"), 58.0, false),
                (TradeCol::Comm, tr!("Commission"), 76.0, true),
                (TradeCol::Realized, tr!("Realized P&L"), 94.0, true),
            ];
            pack_trade_cols(w, !summary_view, 64.0, 128.0, &fixed)
        }
    }
}

fn pack_trade_cols(
    w: f32,
    show_time: bool,
    time_w: f32,
    sym_min: f32,
    fixed: &[(TradeCol, &'static str, f32, bool)],
) -> Vec<ColSpec> {
    let lead_w = if show_time { time_w } else { 0.0 };
    let fixed_sum: f32 = lead_w + fixed.iter().map(|c| c.2).sum::<f32>();
    let sym_w = (w - fixed_sum).max(sym_min);
    let scale = if sym_w + fixed_sum > w {
        w / (sym_w + fixed_sum)
    } else {
        1.0
    };
    let mut out = Vec::with_capacity(fixed.len() + 2);
    let mut x = 0.0;
    if show_time {
        let tw = time_w * scale;
        out.push(ColSpec {
            kind: TradeCol::Time,
            title: tr!("Time"),
            x,
            w: tw,
            right: false,
        });
        x += tw;
    }
    let sw = sym_w * scale;
    out.push(ColSpec {
        kind: TradeCol::Instrument,
        title: tr!("Instrument"),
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

fn show_table_header(ui: &mut Ui, tier: Tier, summary_view: bool) {
    let cols = trade_columns(ui.available_width(), tier, summary_view);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, theme::chrome());
    for col in cols {
        let mut cell = Rect::from_min_max(
            pos2(rect.left() + col.x, rect.top()),
            pos2(rect.left() + col.x + col.w, rect.bottom()),
        )
        .shrink2(vec2(4.0, 0.0));
        if matches!(col.kind, TradeCol::Venue) {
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

#[allow(clippy::too_many_arguments)]
fn show_day_header_row(
    ui: &mut Ui,
    row_h: f32,
    date_label: &str,
    trade_count: usize,
    realized_pnl: Option<f64>,
    currency: &str,
    expanded: bool,
    privacy: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
    ui.painter().rect_filled(
        rect,
        CornerRadius::ZERO,
        theme::card_fill(resp.hovered()),
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 12.0, rect.center().y), Vec2::splat(10.0)),
        if expanded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        theme::text_secondary(),
    );
    let count_str = tr_n!(trade_count, "{count} trade", "{count} trades");
    let left_txt = format!("{date_label} · {count_str}");
    paint_cell_text(
        ui,
        Rect::from_min_max(pos2(rect.left() + 24.0, rect.top()), pos2(rect.right() - 96.0, rect.bottom())),
        &left_txt,
        size::CAPTION,
        SEMIBOLD,
        theme::text_primary(),
        false,
    );
    let pnl_txt = format_signed_money_ccy(realized_pnl, currency, privacy);
    paint_cell_text(
        ui,
        Rect::from_min_max(pos2(rect.right() - 110.0, rect.top()), pos2(rect.right() - 8.0, rect.bottom())),
        &pnl_txt,
        size::CAPTION,
        SEMIBOLD,
        pnl_ink(realized_pnl, privacy),
        true,
    );
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::separator()),
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

#[allow(clippy::too_many_arguments)]
fn show_combo_parent_row(
    ui: &mut Ui,
    row_h: f32,
    label: &str,
    timestamp_ms: i64,
    leg_count: usize,
    net_price: f64,
    commission: Option<f64>,
    realized_pnl: Option<f64>,
    currency: &str,
    expanded: bool,
    tier: Tier,
    privacy: bool,
) -> bool {
    let cols = trade_columns(ui.available_width(), tier, false);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
    paint_row_hover(ui, rect, resp.hovered());

    let font_sz = if tier == Tier::Small { size::CAPTION } else { size::BODY - 0.5 };
    for col in &cols {
        let cell = Rect::from_min_max(
            pos2(rect.left() + col.x, rect.top()),
            pos2(rect.left() + col.x + col.w, rect.bottom()),
        )
        .shrink2(vec2(4.0, 0.0));
        match col.kind {
            TradeCol::Time => {
                let ts = format_clock_hms(Some(timestamp_ms));
                let short = if tier == Tier::Small && ts.len() >= 5 { &ts[..5] } else { &ts };
                paint_cell_text(ui, cell, short, size::CAPTION, REGULAR, theme::text_tertiary(), false);
            }
            TradeCol::Instrument => {
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(pos2(cell.left() + 6.0, cell.center().y), Vec2::splat(9.0)),
                    if expanded { Icon::ChevronDown } else { Icon::ChevronRight },
                    theme::text_secondary(),
                );
                let txt = format!("{label} ({leg_count})");
                paint_cell_text(
                    ui,
                    Rect::from_min_max(pos2(cell.left() + 14.0, cell.top()), cell.max),
                    &txt,
                    font_sz,
                    SEMIBOLD,
                    theme::text_primary(),
                    false,
                );
            }
            TradeCol::Action => {
                paint_cell_text(ui, cell, tr!("Combo"), size::CAPTION, MEDIUM, theme::text_secondary(), false);
            }
            TradeCol::Qty => {
                paint_cell_text(ui, cell, &format!("{leg_count}"), font_sz, REGULAR, theme::text_secondary(), true);
            }
            TradeCol::Price => {
                let px = format_price(Some(net_price), true);
                paint_cell_text(ui, cell, &px, font_sz, REGULAR, theme::text_primary(), true);
            }
            TradeCol::Comm => {
                let c = format_signed_money_ccy(commission, currency, privacy);
                paint_cell_text(ui, cell, &c, font_sz, REGULAR, theme::text_secondary(), true);
            }
            TradeCol::Realized => {
                let r = format_signed_money_ccy(realized_pnl, currency, privacy);
                paint_cell_text(ui, cell, &r, font_sz, SEMIBOLD, pnl_ink(realized_pnl, privacy), true);
            }
            TradeCol::Venue | TradeCol::OrderType => {
                paint_cell_text(ui, cell, MISSING, size::CAPTION, REGULAR, theme::text_tertiary(), false);
            }
        }
    }

    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::separator()),
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn show_execution_row(
    ui: &mut Ui,
    row_h: f32,
    row: &TradeRow,
    indent: usize,
    tier: Tier,
    ctx: &TradingPanelContext<'_>,
) -> bool {
    let cols = trade_columns(ui.available_width(), tier, false);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
    let is_linked_active = ctx
        .linked_symbol
        .is_some_and(|s| s.eq_ignore_ascii_case(&row.underlying));
    if is_linked_active {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, theme::selected_tint(resp.hovered()));
    } else {
        paint_row_hover(ui, rect, resp.hovered());
    }

    let privacy = ctx.privacy_mode;
    let font_sz = if tier == Tier::Small { size::CAPTION } else { size::BODY - 0.5 };
    let action_ink = match row.action {
        TradeActionKind::Bought | TradeActionKind::DividendReinvested => theme::up(),
        TradeActionKind::Sold => theme::down(),
        _ => theme::text_secondary(),
    };

    for col in &cols {
        let cell = Rect::from_min_max(
            pos2(rect.left() + col.x, rect.top()),
            pos2(rect.left() + col.x + col.w, rect.bottom()),
        )
        .shrink2(vec2(4.0, 0.0));
        match col.kind {
            TradeCol::Time => {
                let ts = format_clock_hms(Some(row.timestamp_ms));
                let short = if tier == Tier::Small && ts.len() >= 5 { &ts[..5] } else { &ts };
                paint_cell_text(ui, cell, short, size::CAPTION, REGULAR, theme::text_tertiary(), false);
            }
            TradeCol::Instrument => {
                let pad_l = if indent > 0 { 14.0 } else { 0.0 };
                let label = if tier == Tier::Small {
                    format!("{} {}", row.symbol, row.action.short_code())
                } else {
                    row.symbol.clone()
                };
                paint_cell_text(
                    ui,
                    Rect::from_min_max(pos2(cell.left() + pad_l, cell.top()), cell.max),
                    &label,
                    font_sz,
                    if indent == 0 { MEDIUM } else { REGULAR },
                    theme::text_primary(),
                    false,
                );
            }
            TradeCol::Action => {
                paint_cell_text(ui, cell, row.action.label(), size::CAPTION, MEDIUM, action_ink, false);
            }
            TradeCol::Qty => {
                let q = if privacy {
                    PRIVACY_MASK.to_owned()
                } else {
                    format_qty(row.qty)
                };
                paint_cell_text(ui, cell, &q, font_sz, REGULAR, theme::text_primary(), true);
            }
            TradeCol::Price => {
                let txt = if tier == Tier::Small {
                    let q = if privacy { PRIVACY_MASK.to_owned() } else { format_qty(row.qty) };
                    format!("{q}@{}", format_price(Some(row.price), true))
                } else {
                    format_price(Some(row.price), true)
                };
                paint_cell_text(ui, cell, &txt, font_sz, REGULAR, theme::text_primary(), true);
            }
            TradeCol::Venue => {
                let v = if row.exchange.is_empty() { MISSING } else { row.exchange.as_str() };
                let padded = Rect::from_min_max(pos2(cell.left() + 8.0, cell.top()), cell.max);
                paint_cell_text(ui, padded, v, size::CAPTION, REGULAR, theme::text_secondary(), false);
            }
            TradeCol::OrderType => {
                let ot = if row.order_type.is_empty() { MISSING } else { row.order_type.as_str() };
                paint_cell_text(ui, cell, ot, size::CAPTION, REGULAR, theme::text_secondary(), false);
            }
            TradeCol::Comm => {
                let c = if row.commission.is_none() {
                    if privacy { PRIVACY_MASK.to_owned() } else { tr!("Pending").to_owned() }
                } else {
                    format_signed_money_ccy(row.commission, &row.currency, privacy)
                };
                paint_cell_text(ui, cell, &c, font_sz, REGULAR, theme::text_secondary(), true);
            }
            TradeCol::Realized => {
                let r = format_signed_money_ccy(row.realized_pnl, &row.currency, privacy);
                paint_cell_text(ui, cell, &r, font_sz, SEMIBOLD, pnl_ink(row.realized_pnl, privacy), true);
            }
        }
    }

    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::separator()),
    );
    let resp = if ctx.linked {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.clicked()
}

#[allow(clippy::too_many_arguments)]
fn show_summary_item_row(
    ui: &mut Ui,
    row_h: f32,
    underlying: &str,
    symbol: &str,
    bought_qty: f64,
    sold_qty: f64,
    vwap: f64,
    trade_count: usize,
    commission: Option<f64>,
    realized_pnl: Option<f64>,
    currency: &str,
    tier: Tier,
    ctx: &TradingPanelContext<'_>,
) -> bool {
    let cols = trade_columns(ui.available_width(), tier, true);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
    let is_linked_active = ctx
        .linked_symbol
        .is_some_and(|s| s.eq_ignore_ascii_case(underlying));
    if is_linked_active {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, theme::selected_tint(resp.hovered()));
    } else {
        paint_row_hover(ui, rect, resp.hovered());
    }
    let privacy = ctx.privacy_mode;
    let font_sz = if tier == Tier::Small { size::CAPTION } else { size::BODY - 0.5 };

    for col in &cols {
        let cell = Rect::from_min_max(
            pos2(rect.left() + col.x, rect.top()),
            pos2(rect.left() + col.x + col.w, rect.bottom()),
        )
        .shrink2(vec2(4.0, 0.0));
        match col.kind {
            TradeCol::Time => {
                paint_cell_text(ui, cell, &format!("{trade_count}×"), size::CAPTION, REGULAR, theme::text_secondary(), false);
            }
            TradeCol::Instrument => {
                paint_cell_text(ui, cell, symbol, font_sz, SEMIBOLD, theme::text_primary(), false);
            }
            TradeCol::Action => {
                let bs = if privacy {
                    PRIVACY_MASK.to_owned()
                } else {
                    format!("+{} / -{}", format_qty(bought_qty), format_qty(sold_qty))
                };
                paint_cell_text(ui, cell, &bs, size::CAPTION, REGULAR, theme::text_secondary(), false);
            }
            TradeCol::Qty => {
                paint_cell_text(ui, cell, &format!("{trade_count}"), font_sz, REGULAR, theme::text_secondary(), true);
            }
            TradeCol::Price => {
                paint_cell_text(ui, cell, &format_price(Some(vwap), true), font_sz, REGULAR, theme::text_primary(), true);
            }
            TradeCol::Comm => {
                let c = format_signed_money_ccy(commission, currency, privacy);
                paint_cell_text(ui, cell, &c, font_sz, REGULAR, theme::text_secondary(), true);
            }
            TradeCol::Realized => {
                let r = format_signed_money_ccy(realized_pnl, currency, privacy);
                paint_cell_text(ui, cell, &r, font_sz, SEMIBOLD, pnl_ink(realized_pnl, privacy), true);
            }
            TradeCol::Venue | TradeCol::OrderType => {
                paint_cell_text(ui, cell, MISSING, size::CAPTION, REGULAR, theme::text_tertiary(), false);
            }
        }
    }

    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::separator()),
    );
    let resp = if ctx.linked {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.clicked()
}
