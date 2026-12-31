//! Width-adaptive read-only Positions panel (`PanelKind::Positions`).
//!
//! Features:
//! - Account filter, `Scroll | Pages` (`10/25/50 per page`), `Native | Base` CCY toggle,
//!   `Group options` toggle, search (`kit::TextEdit`), read-only badge.
//! - Protection Keeper `Stop` column (`80/100`, `100/100`, `0/100`, `120/100!`, `RTH`) + summary
//!   warning strip when any position is unprotected or over-allocated.
//! - Columns: `Instrument`, `Position`, `Stop`, `Last`, `Chg %`, `Avg Price`, `Daily P&L`,
//!   `Unrealized`, `Realized`, `Mkt Value` (sortable across whole list before paging).
//! - Tier S (`320 px`) compact list: `Symbol | Last | Unr | Stop` with zero horizontal scroll.
//! - Clicking any row broadcasts its underlying symbol to the Link Group.

use super::{
    Tier, TradingPanelContext, TradingPanelEvent, account_picker, band_frame,
    compact_picker_button, inline_badge, paint_cell_text, paint_row_hover, pnl_ink, search_box,
    show_status_band, show_unconfigured_empty, toggle_chip,
};
use crate::i18n::{tr, tr_n};
use crate::model::panel::trading::positions::{
    PAGE_SIZES, PositionDisplayRow, PositionRow, PositionSortCol, PositionsFilter,
    PositionsSummary, build_display_rows, page_bounds,
};
use crate::model::panel::trading::{
    PRIVACY_MASK, ProtectionState, TradingSnapshot, format_clock_hms, format_money_ccy,
    format_percent, format_price_ccy, format_signed_money_ccy, format_signed_qty,
};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::theme;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Rect, RectAlign, Sense, Stroke, StrokeKind, Ui,
    Vec2, pos2, vec2,
};

pub const POSITIONS_FILTER_KEY: &str = "positions_filter";

#[derive(Clone, Debug, Default)]
pub struct PositionsView {
    pub filter: PositionsFilter,
    pub query: String,
    pub page: usize,
}

impl PositionsView {
    pub fn with_filter(filter: PositionsFilter) -> Self {
        Self {
            filter,
            query: String::new(),
            page: 0,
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

        if self.filter != before {
            self.page = 0;
            if let Ok(value) = serde_json::to_value(&self.filter) {
                events.push(TradingPanelEvent::KeepSetting {
                    key: POSITIONS_FILTER_KEY,
                    value,
                });
            }
        }

        // 3. Empty states
        if snapshot.is_unconfigured() {
            show_unconfigured_empty(ui, Icon::Briefcase, tr!("Positions"));
            return events;
        }
        if snapshot.positions.is_empty() {
            kit::empty_state(
                ui,
                ui.available_rect_before_wrap(),
                Icon::Briefcase,
                tr!("No open positions"),
                tr!("Open positions from Paper Trading and connected read-only IBKR accounts appear here."),
            );
            return events;
        }

        let display_rows = build_display_rows(&snapshot.positions, &self.filter, &self.query);
        let filtered_positions: Vec<&PositionRow> = display_rows
            .iter()
            .filter_map(|r| match r {
                PositionDisplayRow::Position { row, .. } => Some(*row),
                PositionDisplayRow::GroupHeader { .. } => None,
            })
            .collect();
        let summary = PositionsSummary::of(filtered_positions.iter().copied());

        // 4. Protection Keeper warning strip when any position needs stop attention.
        if summary.over_allocated_count > 0 || summary.unprotected_count > 0 || summary.partial_count > 0 {
            show_protection_banner(ui, &summary);
            kit::panel_divider(ui);
        }

        if display_rows.is_empty() {
            kit::empty_state(
                ui,
                ui.available_rect_before_wrap(),
                Icon::Filter,
                tr!("No matching positions"),
                tr!("Adjust your account filter or search query."),
            );
            return events;
        }

        // 5. Pagination slice (sorted across entire list before slicing).
        let total = display_rows.len();
        let (clamped_page, total_pages, start, end) = if self.filter.paged {
            page_bounds(total, self.page, self.filter.clamped_page_size())
        } else {
            (0, 1, 0, total)
        };
        self.page = clamped_page;
        let visible_slice = &display_rows[start..end];

        // 6. Table header
        let mut sort_changed = false;
        self.show_table_header(ui, tier, &mut sort_changed);
        kit::panel_divider(ui);
        if sort_changed && let Ok(value) = serde_json::to_value(&self.filter) {
            events.push(TradingPanelEvent::KeepSetting {
                key: POSITIONS_FILTER_KEY,
                value,
            });
        }

        // 7. Footer height reservation
        let footer_h = 28.0;
        let list_h = (ui.available_height() - footer_h - 1.0).max(60.0);

        // 8. Virtualized scrollable table body
        let row_h = if tier == Tier::Small { 28.0 } else { 32.0 };
        egui::ScrollArea::vertical()
            .id_salt("trading-positions-rows")
            .max_height(list_h)
            .auto_shrink([false, false])
            .show_rows(ui, row_h, visible_slice.len(), |ui, range| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for idx in range {
                    match &visible_slice[idx] {
                        PositionDisplayRow::GroupHeader {
                            underlying,
                            option_count,
                            total_unrealized,
                            currency,
                        } => {
                            show_group_header_row(
                                ui,
                                row_h,
                                underlying,
                                *option_count,
                                *total_unrealized,
                                currency,
                                ctx.privacy_mode,
                            );
                        }
                        PositionDisplayRow::Position { row, indent } => {
                            if show_position_row(
                                ui,
                                row_h,
                                row,
                                *indent,
                                self.filter.in_base_ccy,
                                tier,
                                ctx,
                            ) {
                                events.push(TradingPanelEvent::OpenSymbol(row.underlying.clone()));
                            }
                        }
                    }
                }
            });

        kit::panel_divider(ui);

        // 9. Footer (Pages controls + Protection summary + freshness timestamp)
        self.show_footer(ui, snapshot, &summary, total, start, end, total_pages, tier);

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
                        account_picker(
                            ui,
                            "pos-acct",
                            &snapshot.accounts,
                            &mut self.filter.account,
                            true,
                            ctx.privacy_mode,
                        );
                        let w = (ui.available_width() - 4.0).max(80.0);
                        search_box(ui, "pos-q", &mut self.query, w);
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        account_picker(
                            ui,
                            "pos-acct",
                            &snapshot.accounts,
                            &mut self.filter.account,
                            true,
                            ctx.privacy_mode,
                        );
                        // Scroll | Pages toggle
                        let view_options = [(false, tr!("Scroll")), (true, tr!("Pages"))];
                        kit::segmented(
                            ui,
                            ui.scope_id().with("pos-view-mode"),
                            &view_options,
                            &mut self.filter.paged,
                        );
                        // Native | Base CCY toggle
                        let ccy_options = [(false, tr!("Native")), (true, tr!("Base"))];
                        kit::segmented(
                            ui,
                            ui.scope_id().with("pos-ccy-mode"),
                            &ccy_options,
                            &mut self.filter.in_base_ccy,
                        );
                        if toggle_chip(ui, "pos-grp-opt", tr!("Group options"), self.filter.group_options)
                            .clicked()
                        {
                            self.filter.group_options = !self.filter.group_options;
                        }
                        search_box(
                            ui,
                            "pos-q",
                            &mut self.query,
                            if tier == Tier::Large { 148.0 } else { 112.0 },
                        );
                        if snapshot.ibkr_read_only || snapshot.has_ibkr {
                            inline_badge(ui, tr!("Read-only"), Tone::Neutral);
                        }
                    });
                }
            });
    }

    fn show_table_header(&mut self, ui: &mut Ui, tier: Tier, changed: &mut bool) {
        let cols = column_layout(ui.available_width(), tier);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, theme::chrome());

        for col in cols {
            let cell = Rect::from_min_max(
                pos2(rect.left() + col.x, rect.top()),
                pos2(rect.left() + col.x + col.w, rect.bottom()),
            );
            let resp = ui
                .interact(
                    cell,
                    ui.scope_id().with(("pos-hdr", col.sort as u8)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let active = self.filter.sort_col == col.sort;
            let arrow = if active {
                if self.filter.sort_asc { " ▲" } else { " ▼" }
            } else {
                ""
            };
            let title = format!("{}{arrow}", col.title);
            let ink = if active || resp.hovered() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            };
            paint_cell_text(
                ui,
                cell.shrink2(vec2(4.0, 0.0)),
                &title,
                size::CAPTION,
                if active { SEMIBOLD } else { MEDIUM },
                ink,
                col.right,
            );
            if resp.clicked() {
                if self.filter.sort_col == col.sort {
                    self.filter.sort_asc = !self.filter.sort_asc;
                } else {
                    self.filter.sort_col = col.sort;
                    self.filter.sort_asc = matches!(col.sort, PositionSortCol::Symbol);
                }
                *changed = true;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn show_footer(
        &mut self,
        ui: &mut Ui,
        snapshot: &TradingSnapshot,
        summary: &PositionsSummary,
        total: usize,
        start: usize,
        end: usize,
        total_pages: usize,
        tier: Tier,
    ) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 2))
            .show(ui, |ui| {
                ui.set_min_height(24.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                    if self.filter.paged {
                        let size_label = tr!("{size} per page", size = self.filter.clamped_page_size());
                        let trigger = compact_picker_button(ui, "pos-pg-sz", &size_label, None);
                        let labels: Vec<String> = PAGE_SIZES
                            .iter()
                            .map(|&s| tr!("{size} per page", size = s))
                            .collect();
                        let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                        if let Some(new_sz) = kit::fitted_menu(
                            ui,
                            &trigger,
                            RectAlign::TOP_START,
                            &refs,
                            |ui| {
                                let mut pick = None;
                                for (&sz, lbl) in PAGE_SIZES.iter().zip(&labels) {
                                    if kit::menu_row(
                                        ui,
                                        kit::MenuRow {
                                            checked: self.filter.clamped_page_size() == sz,
                                            ..kit::MenuRow::new(lbl)
                                        },
                                    )
                                    .clicked()
                                    {
                                        pick = Some(sz);
                                        ui.close();
                                    }
                                }
                                pick
                            },
                        )
                        .flatten()
                        {
                            self.filter.page_size = new_sz;
                            self.page = 0;
                        }

                        if kit::push_button(ui, None, "<", self.page > 0).clicked() {
                            self.page = self.page.saturating_sub(1);
                        }
                        let range_txt = if total == 0 {
                            "0".to_owned()
                        } else {
                            format!("{}–{} / {}", start + 1, end, total)
                        };
                        ui.label(kit::text(
                            range_txt,
                            size::CAPTION,
                            REGULAR,
                            theme::text_secondary(),
                        ));
                        if kit::push_button(ui, None, ">", self.page + 1 < total_pages).clicked() {
                            self.page = (self.page + 1).min(total_pages.saturating_sub(1));
                        }
                    } else {
                        let count_txt = tr_n!(
                            summary.total_positions,
                            "{count} position",
                            "{count} positions"
                        );
                        ui.label(kit::text(
                            count_txt,
                            size::CAPTION,
                            REGULAR,
                            theme::text_secondary(),
                        ));
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let stamp = format_clock_hms(
                            snapshot.ibkr_confirmed_ms.or(Some(snapshot.generated_at_ms)),
                        );
                        ui.label(kit::text(
                            stamp,
                            size::CAPTION,
                            REGULAR,
                            theme::text_tertiary(),
                        ));
                        if tier != Tier::Small {
                            let prot = tr!(
                                "Protected {covered} of {held}",
                                covered = summary.protected_count,
                                held = summary.total_positions
                            );
                            ui.label(kit::text(
                                prot,
                                size::CAPTION,
                                REGULAR,
                                theme::text_secondary(),
                            ));
                        }
                    });
                });
            });
    }
}

struct ColSpec {
    sort: PositionSortCol,
    title: &'static str,
    x: f32,
    w: f32,
    right: bool,
}

fn column_layout(avail: f32, tier: Tier) -> Vec<ColSpec> {
    let w = avail.max(280.0);
    match tier {
        // Tier S (320px): Symbol | Last | Unr | Stop — fits 100% with zero horizontal scroll!
        Tier::Small => {
            let stop_w = 56.0;
            let unr_w = 72.0;
            let last_w = 64.0;
            let sym_w = (w - stop_w - unr_w - last_w).max(96.0);
            vec![
                ColSpec { sort: PositionSortCol::Symbol, title: tr!("Symbol"), x: 0.0, w: sym_w, right: false },
                ColSpec { sort: PositionSortCol::Last, title: tr!("Last"), x: sym_w, w: last_w, right: true },
                ColSpec { sort: PositionSortCol::UnrealizedPnl, title: tr!("Unrealized"), x: sym_w + last_w, w: unr_w, right: true },
                ColSpec { sort: PositionSortCol::Stop, title: tr!("Stop"), x: sym_w + last_w + unr_w, w: stop_w, right: true },
            ]
        }
        // Tier M (440..760px): Instrument | Pos | Stop | Last | Chg% | Unrealized | Mkt Value
        Tier::Medium => {
            let fixed = [
                (PositionSortCol::Quantity, tr!("Pos"), 56.0, true),
                (PositionSortCol::Stop, tr!("Stop"), 74.0, true),
                (PositionSortCol::Last, tr!("Last"), 74.0, true),
                (PositionSortCol::ChangePct, tr!("Chg %"), 56.0, true),
                (PositionSortCol::UnrealizedPnl, tr!("Unrealized"), 88.0, true),
                (PositionSortCol::MarketValue, tr!("Mkt Value"), 84.0, true),
            ];
            let fixed_sum: f32 = fixed.iter().map(|c| c.2).sum();
            let sym_w = (w - fixed_sum).max(110.0);
            let scale = if sym_w + fixed_sum > w { w / (sym_w + fixed_sum) } else { 1.0 };
            let mut out = Vec::with_capacity(fixed.len() + 1);
            let mut x = 0.0;
            let sw = sym_w * scale;
            out.push(ColSpec { sort: PositionSortCol::Symbol, title: tr!("Instrument"), x, w: sw, right: false });
            x += sw;
            for (sort, title, cw, right) in fixed {
                let scw = cw * scale;
                out.push(ColSpec { sort, title, x, w: scw, right });
                x += scw;
            }
            out
        }
        // Tier L (>=760px): Full trading desk table
        Tier::Large => {
            let fixed = [
                (PositionSortCol::Quantity, tr!("Position"), 62.0, true),
                (PositionSortCol::Stop, tr!("Stop"), 82.0, true),
                (PositionSortCol::Last, tr!("Last"), 88.0, true),
                (PositionSortCol::ChangePct, tr!("Chg %"), 58.0, true),
                (PositionSortCol::AvgPrice, tr!("Avg Price"), 72.0, true),
                (PositionSortCol::DailyPnl, tr!("Daily P&L"), 92.0, true),
                (PositionSortCol::UnrealizedPnl, tr!("Unrealized"), 96.0, true),
                (PositionSortCol::RealizedPnl, tr!("Realized"), 94.0, true),
                (PositionSortCol::MarketValue, tr!("Mkt Value"), 96.0, true),
            ];
            let fixed_sum: f32 = fixed.iter().map(|c| c.2).sum();
            let sym_w = (w - fixed_sum).max(132.0);
            let scale = if sym_w + fixed_sum > w { w / (sym_w + fixed_sum) } else { 1.0 };
            let mut out = Vec::with_capacity(fixed.len() + 1);
            let mut x = 0.0;
            let sw = sym_w * scale;
            out.push(ColSpec { sort: PositionSortCol::Symbol, title: tr!("Instrument"), x, w: sw, right: false });
            x += sw;
            for (sort, title, cw, right) in fixed {
                let scw = cw * scale;
                out.push(ColSpec { sort, title, x, w: scw, right });
                x += scw;
            }
            out
        }
    }
}

fn show_protection_banner(ui: &mut Ui, summary: &PositionsSummary) {
    let severe = summary.over_allocated_count > 0;
    let accent = if severe { kit::RED } else { kit::ORANGE };
    let fill = theme::with_alpha(accent, 0.09);
    let border = theme::with_alpha(accent, 0.35);
    let uncovered = summary.unprotected_count + summary.partial_count;
    let msg = if summary.over_allocated_count > 0 && uncovered > 0 {
        tr!(
            "{over} over-allocated · {uncovered} missing full stop protection",
            over = summary.over_allocated_count,
            uncovered = uncovered
        )
    } else if summary.over_allocated_count > 0 {
        tr_n!(
            summary.over_allocated_count,
            "{count} position has exits exceeding held shares",
            "{count} positions have exits exceeding held shares"
        )
    } else {
        tr_n!(
            uncovered,
            "{count} position without full stop protection",
            "{count} positions without full stop protection"
        )
    };
    band_frame(ui, fill, border, |ui| {
        ui.horizontal(|ui| {
            let (ic_rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
            icons::paint(ui.painter(), ic_rect, Icon::Shield, accent);
            ui.add_space(6.0);
            ui.label(kit::text(msg, size::CAPTION, MEDIUM, accent));
        });
    });
}

fn show_group_header_row(
    ui: &mut Ui,
    row_h: f32,
    underlying: &str,
    option_count: usize,
    total_unrealized: Option<f64>,
    currency: &str,
    privacy: bool,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::ZERO, theme::card_fill(false));
    let label = tr_n!(
        option_count,
        "{underlying} ({count} option)",
        "{underlying} ({count} options)",
        underlying = underlying
    );
    paint_cell_text(
        ui,
        rect.shrink2(vec2(8.0, 0.0)),
        &label,
        size::CAPTION,
        SEMIBOLD,
        theme::text_primary(),
        false,
    );
    let unr_text = format_signed_money_ccy(total_unrealized, currency, privacy);
    paint_cell_text(
        ui,
        rect.shrink2(vec2(8.0, 0.0)),
        &unr_text,
        size::CAPTION,
        MEDIUM,
        pnl_ink(total_unrealized, privacy),
        true,
    );
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, theme::separator()),
    );
}

fn show_position_row(
    ui: &mut Ui,
    row_h: f32,
    row: &PositionRow,
    indent: usize,
    in_base: bool,
    tier: Tier,
    ctx: &TradingPanelContext<'_>,
) -> bool {
    let cols = column_layout(ui.available_width(), tier);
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

    let privacy = ctx.privacy_mode;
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

        match col.sort {
            PositionSortCol::Symbol => {
                let pad_l = if indent > 0 { 14.0 } else { 2.0 };
                let text_rect = Rect::from_min_max(
                    pos2(cell.left() + pad_l, cell.top()),
                    cell.max,
                );
                if indent > 0 {
                    // Hairline bracket for grouped option child.
                    let bx = cell.left() + 6.0;
                    ui.painter().vline(
                        bx,
                        rect.top()..=rect.center().y,
                        Stroke::new(1.0, theme::separator()),
                    );
                    ui.painter().hline(
                        bx..=(bx + 5.0),
                        rect.center().y,
                        Stroke::new(1.0, theme::separator()),
                    );
                }
                let mut label = row.symbol.clone();
                if row.is_canadian {
                    label.push_str(" · CA");
                } else if tier == Tier::Large && !row.exchange.is_empty() && indent == 0 {
                    label.push_str(" · ");
                    label.push_str(&row.exchange);
                }
                paint_cell_text(
                    ui,
                    text_rect,
                    &label,
                    font_sz,
                    if indent == 0 { SEMIBOLD } else { REGULAR },
                    theme::text_primary(),
                    false,
                );
            }
            PositionSortCol::Quantity => {
                let qty_txt = format_signed_qty(row.signed_qty, privacy);
                let ink = if privacy {
                    theme::text_secondary()
                } else if row.signed_qty < 0.0 {
                    theme::down()
                } else {
                    theme::text_primary()
                };
                paint_cell_text(ui, cell, &qty_txt, font_sz, MEDIUM, ink, true);
            }
            PositionSortCol::Stop => {
                paint_protection_cell(ui, cell, row, tier == Tier::Small, privacy);
            }
            PositionSortCol::Last => {
                let show_ccy = tier != Tier::Small && !row.currency.eq_ignore_ascii_case("USD");
                let txt = format_price_ccy(row.last_price, &row.currency, show_ccy, false);
                paint_cell_text(ui, cell, &txt, font_sz, REGULAR, theme::text_primary(), true);
            }
            PositionSortCol::ChangePct => {
                let txt = format_percent(row.change_pct);
                paint_cell_text(
                    ui,
                    cell,
                    &txt,
                    font_sz,
                    MEDIUM,
                    pnl_ink(row.change_pct, false),
                    true,
                );
            }
            PositionSortCol::AvgPrice => {
                let txt = format_price_ccy(Some(row.avg_price), "", false, false);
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
            PositionSortCol::DailyPnl => {
                let (val, ccy) = row.display_money(row.daily_pnl, in_base);
                let txt = format_signed_money_ccy(val, ccy, privacy);
                paint_cell_text(ui, cell, &txt, font_sz, MEDIUM, pnl_ink(val, privacy), true);
            }
            PositionSortCol::UnrealizedPnl => {
                let (val, ccy) = row.display_money(row.unrealized_pnl, in_base);
                let txt = format_signed_money_ccy(val, ccy, privacy);
                paint_cell_text(ui, cell, &txt, font_sz, SEMIBOLD, pnl_ink(val, privacy), true);
            }
            PositionSortCol::RealizedPnl => {
                let (val, ccy) = row.display_money(row.realized_pnl, in_base);
                let txt = format_signed_money_ccy(val, ccy, privacy);
                paint_cell_text(ui, cell, &txt, font_sz, REGULAR, pnl_ink(val, privacy), true);
            }
            PositionSortCol::MarketValue => {
                let (val, ccy) = row.display_money(row.market_value, in_base);
                let txt = format_money_ccy(val, ccy, privacy);
                paint_cell_text(
                    ui,
                    cell,
                    &txt,
                    font_sz,
                    REGULAR,
                    theme::text_primary(),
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

    let tip = if privacy {
        format!(
            "{} ({}) · {}",
            row.symbol,
            row.origin.label(),
            row.protection.state.label()
        )
    } else {
        format!(
            "{} ({}) · {} — {}",
            row.symbol,
            row.origin.label(),
            row.protection.state.label(),
            row.protection.detail_text()
        )
    };
    let resp = resp.on_hover_text(tip);
    let resp = if ctx.linked {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    };
    resp.clicked()
}

fn paint_protection_cell(ui: &Ui, cell: Rect, row: &PositionRow, compact: bool, privacy: bool) {
    if privacy {
        paint_cell_text(
            ui,
            cell,
            PRIVACY_MASK,
            size::CAPTION,
            REGULAR,
            theme::text_secondary(),
            true,
        );
        return;
    }
    let prot = &row.protection;
    let (ink, bg): (Color32, Option<Color32>) = match prot.state {
        ProtectionState::Protected => (kit::GREEN, Some(theme::with_alpha(kit::GREEN, 0.12))),
        ProtectionState::RthOnly => (kit::GREEN, Some(theme::with_alpha(kit::ORANGE, 0.12))),
        ProtectionState::Partial => (kit::ORANGE, Some(theme::with_alpha(kit::ORANGE, 0.14))),
        ProtectionState::OverAllocated => (kit::RED, Some(theme::with_alpha(kit::RED, 0.16))),
        ProtectionState::NoStop => (theme::text_tertiary(), None),
    };

    let ratio = prot.ratio_text();
    let text = if !compact && prot.state == ProtectionState::RthOnly {
        format!("{ratio} RTH")
    } else {
        ratio
    };

    let g = kit::galley(ui, &text, size::CAPTION, SEMIBOLD, ink, cell.width());
    let pill_w = (g.size().x + if compact { 8.0 } else { 18.0 }).min(cell.width());
    let pill = Rect::from_min_size(
        pos2(cell.right() - pill_w, cell.center().y - 9.0),
        vec2(pill_w, 18.0),
    );
    if let Some(fill) = bg {
        ui.painter().rect_filled(pill, CornerRadius::same(4), fill);
        ui.painter().rect_stroke(
            pill,
            CornerRadius::same(4),
            Stroke::new(1.0, theme::with_alpha(ink, 0.35)),
            StrokeKind::Inside,
        );
    }
    if !compact && pill.width() >= g.size().x + 16.0 {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(pill.left() + 7.5, pill.center().y), Vec2::splat(9.5)),
            Icon::Shield,
            ink,
        );
    }
    ui.painter().galley(
        pos2(
            pill.right() - g.size().x - 4.0,
            pill.center().y - g.size().y / 2.0,
        ),
        g,
        ink,
    );
}
