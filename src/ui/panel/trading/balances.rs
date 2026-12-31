//! Width-adaptive strictly read-only Balances panel (`PanelKind::Balances`).
//!
//! Features:
//! - Account selector + freshness caption (`Account values · 3m cadence`).
//! - 4 flat monochrome cards (`kit::card_frame`):
//!   1. `Equity & Cash`
//!   2. `Margin Requirements` (4-column matrix `Current | Look-ahead | No Discounts | Post-Expiry`)
//!   3. `Liquidity & Buying Power` (same 4 columns + `Buying Power` + color-coded `Margin Cushion %`)
//!   4. `Balances by Currency` table (`CCY`, `Total Cash`, `Settled`, `Stock`, `Options`, `Futures`,
//!      `Net Liq`, `Unrealized`, `Realized`, `FX Rate`)
//! - ZERO "Deposit Funds" CTA, 100% Privacy Mode masking (`••••`), responsive 2×2 grid at Tier L
//!   → collapsible accordion stack (`kit::disclosure::row`) at Tier S (`320 px`).

use super::{
    Tier, TradingPanelContext, TradingPanelEvent, account_picker, band_frame, inline_badge,
    paint_cell_text, pnl_ink, show_status_band, show_unconfigured_empty,
};
use crate::i18n::tr;
use crate::model::panel::trading::balances::{
    AccountBalances, BalanceMoney, BalancesFilter, CurrencyBalanceRow, CushionHealth,
    MarginOutlook,
};
use crate::model::panel::trading::{
    MISSING, TradingOrigin, TradingSnapshot, format_clock_hms, format_fx_rate,
    format_ledger_amount, format_money_ccy, format_unsigned_percent,
};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::theme;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use std::collections::BTreeSet;

pub const BALANCES_FILTER_KEY: &str = "balances_filter";

#[derive(Clone, Debug)]
pub struct BalancesView {
    pub filter: BalancesFilter,
    /// Accordion sections expanded at Tier S (320px). `equity` is open by default.
    pub open_sections: BTreeSet<&'static str>,
}

impl Default for BalancesView {
    fn default() -> Self {
        let mut open_sections = BTreeSet::new();
        open_sections.insert("equity");
        Self {
            filter: BalancesFilter::default(),
            open_sections,
        }
    }
}

impl BalancesView {
    pub fn with_filter(filter: BalancesFilter) -> Self {
        Self {
            filter,
            ..Self::default()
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

        let active = self.resolve_account(snapshot);

        // 1. Toolbar (Account selector + LIVE/Paper pill + freshness caption)
        self.show_toolbar(ui, snapshot, active, ctx, tier);
        kit::panel_divider(ui);

        // 2. Non-Ready status band
        show_status_band(ui, snapshot);

        if self.filter != before
            && let Ok(value) = serde_json::to_value(&self.filter)
        {
            events.push(TradingPanelEvent::KeepSetting {
                key: BALANCES_FILTER_KEY,
                value,
            });
        }

        // 3. Empty states
        if snapshot.is_unconfigured() {
            show_unconfigured_empty(ui, Icon::Banknote, tr!("Balances"));
            return events;
        }
        let Some(bal) = active else {
            kit::empty_state(
                ui,
                ui.available_rect_before_wrap(),
                Icon::Banknote,
                tr!("No balance data yet"),
                tr!("Balances appear once an account snapshot is received."),
            );
            return events;
        };

        // 4. IBKR server resetting notice
        if bal.resetting {
            band_frame(
                ui,
                theme::with_alpha(kit::ORANGE, 0.09),
                theme::with_alpha(kit::ORANGE, 0.35),
                |ui| {
                    ui.label(kit::text(
                        tr!("IBKR server is resetting — balance figures may be temporary."),
                        size::CAPTION,
                        MEDIUM,
                        kit::ORANGE,
                    ));
                },
            );
            kit::panel_divider(ui);
        }

        // 5. Responsive body: 2×2 flat cards at Tier L, stacked at Tier M, accordion at Tier S
        egui::ScrollArea::vertical()
            .id_salt("trading-balances-body")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(if tier == Tier::Small { 8 } else { 10 }))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                        match tier {
                            Tier::Small => self.show_accordion(ui, bal, ctx.privacy_mode),
                            Tier::Medium => show_stacked_cards(ui, bal, ctx.privacy_mode, tier),
                            Tier::Large => show_wide_grid(ui, bal, ctx.privacy_mode),
                        }
                    });
            });

        events
    }

    pub(super) fn resolve_account<'a>(
        &self,
        snapshot: &'a TradingSnapshot,
    ) -> Option<&'a AccountBalances> {
        if let Some(id) = self.filter.account.as_deref() {
            if let Some(found) = snapshot.balances.iter().find(|b| b.account_id == id) {
                return Some(found);
            }
            // If the selected account still exists in `snapshot.accounts` (e.g. still loading its
            // figures), return `None` rather than silently displaying another account's balances.
            if snapshot.accounts.iter().any(|a| a.id == id) {
                return None;
            }
        }
        snapshot.balances.first()
    }

    fn show_toolbar(
        &mut self,
        ui: &mut Ui,
        snapshot: &TradingSnapshot,
        active: Option<&AccountBalances>,
        ctx: &TradingPanelContext<'_>,
        tier: Tier,
    ) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
                ui.horizontal(|ui| {
                    account_picker(
                        ui,
                        "bal-acct",
                        &snapshot.accounts,
                        &mut self.filter.account,
                        false,
                        ctx.privacy_mode,
                    );
                    if let Some(bal) = active {
                        if bal.is_live {
                            inline_badge(ui, tr!("LIVE"), Tone::Warning);
                        } else if bal.origin == TradingOrigin::Ibkr {
                            inline_badge(ui, tr!("IBKR RO"), Tone::Neutral);
                        } else {
                            inline_badge(ui, tr!("Paper"), Tone::Neutral);
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let caption = match active {
                            Some(bal) if bal.origin == TradingOrigin::Ibkr => {
                                let at = format_clock_hms(bal.updated_ms);
                                if tier == Tier::Small {
                                    format!("{at} (3m)")
                                } else {
                                    tr!(
                                        "Account values · {time} (3m cadence)",
                                        time = at
                                    )
                                }
                            }
                            Some(bal) => {
                                let at = format_clock_hms(bal.updated_ms);
                                if tier == Tier::Small {
                                    at
                                } else {
                                    tr!("Account values · {time}", time = at)
                                }
                            }
                            None => tr!("Account values · 3m cadence").to_owned(),
                        };
                        ui.label(kit::text(
                            caption,
                            size::CAPTION,
                            REGULAR,
                            theme::text_tertiary(),
                        ));
                    });
                });
            });
    }

    fn show_accordion(&mut self, ui: &mut Ui, bal: &AccountBalances, privacy: bool) {
        let sections: [(&'static str, &str); 4] = [
            ("equity", tr!("Equity & Cash")),
            ("margin", tr!("Margin Requirements")),
            ("liquidity", tr!("Liquidity & Buying Power")),
            ("currency", tr!("Balances by Currency")),
        ];

        for (key, title) in sections {
            let is_open = self.open_sections.contains(key);
            let card_border = if key == "liquidity" && bal.is_margin_at_risk() {
                theme::with_alpha(kit::RED, 0.50)
            } else {
                theme::card_border(false)
            };
            egui::Frame::new()
                .fill(theme::card_fill(false))
                .stroke(Stroke::new(1.0, card_border))
                .corner_radius(CornerRadius::same(kit::CARD_RADIUS as u8))
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    let detail = match key {
                        "equity" if !is_open => fmt_opt_money(bal.net_liquidation.as_ref(), privacy),
                        "liquidity" if !is_open => format_unsigned_percent(bal.margin_cushion_pct),
                        "currency" if !is_open => format!("({})", bal.currencies.len()),
                        _ => String::new(),
                    };
                    let clicked = kit::disclosure::row(
                        ui,
                        ui.scope_id().with(("bal-acc", key)),
                        is_open,
                        title,
                        &detail,
                        &[],
                        false,
                    )
                    .clicked();
                    if clicked {
                        if is_open {
                            self.open_sections.remove(key);
                        } else {
                            self.open_sections.insert(key);
                        }
                    }
                    if is_open {
                        ui.add_space(4.0);
                        kit::divider(ui);
                        ui.add_space(4.0);
                        match key {
                            "equity" => show_equity_rows(ui, bal, privacy),
                            "margin" => show_margin_matrix(ui, bal, privacy, Tier::Small),
                            "liquidity" => show_liquidity_card_body(ui, bal, privacy, Tier::Small),
                            "currency" => show_currency_table(ui, &bal.currencies, privacy, Tier::Small),
                            _ => {}
                        }
                    }
                });
        }
    }
}

fn show_wide_grid(ui: &mut Ui, bal: &AccountBalances, privacy: bool) {
    let gap = 10.0;
    let total_w = ui.available_width();
    let half_w = ((total_w - gap) * 0.5).max(320.0);

    // Row 1: Card 1 (Equity & Cash) | Card 2 (Margin Requirements)
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, 0.0);
        ui.allocate_ui_with_layout(
            vec2(half_w, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                balance_card(ui, tr!("Equity & Cash"), None, |ui| {
                    show_equity_rows(ui, bal, privacy);
                });
            },
        );
        ui.allocate_ui_with_layout(
            vec2(half_w, 0.0),
            Layout::top_down(Align::Min),
            |ui| {
                balance_card(ui, tr!("Margin Requirements"), None, |ui| {
                    show_margin_matrix(ui, bal, privacy, Tier::Large);
                });
            },
        );
    });

    // Row 2: Card 3 (Liquidity & Buying Power) | Card 4 (Balances by Currency) — or full-width
    // Row 2: Card 3 (Liquidity & Buying Power) full width when narrow-L, or 2×2 with Currency.
    // Using 2×2 at >= 1040pt and 2-up + full-width Currency at 760..1040pt keeps all 10 currency
    // columns super legible with zero clipping!
    if total_w >= 1120.0 {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, 0.0);
            let left_w = (total_w * 0.42).max(360.0);
            let right_w = (total_w - gap - left_w).max(420.0);
            let risk_stroke = bal.is_margin_at_risk().then_some(kit::RED);
            ui.allocate_ui_with_layout(
                vec2(left_w, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    balance_card(ui, tr!("Liquidity & Buying Power"), risk_stroke, |ui| {
                        show_liquidity_card_body(ui, bal, privacy, Tier::Large);
                    });
                },
            );
            ui.allocate_ui_with_layout(
                vec2(right_w, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    balance_card(ui, tr!("Balances by Currency"), None, |ui| {
                        show_currency_table(ui, &bal.currencies, privacy, Tier::Large);
                    });
                },
            );
        });
    } else {
        let risk_stroke = bal.is_margin_at_risk().then_some(kit::RED);
        balance_card(ui, tr!("Liquidity & Buying Power"), risk_stroke, |ui| {
            show_liquidity_card_body(ui, bal, privacy, Tier::Large);
        });
        balance_card(ui, tr!("Balances by Currency"), None, |ui| {
            show_currency_table(ui, &bal.currencies, privacy, Tier::Large);
        });
    }
}

fn show_stacked_cards(ui: &mut Ui, bal: &AccountBalances, privacy: bool, tier: Tier) {
    balance_card(ui, tr!("Equity & Cash"), None, |ui| {
        show_equity_rows(ui, bal, privacy);
    });
    balance_card(ui, tr!("Margin Requirements"), None, |ui| {
        show_margin_matrix(ui, bal, privacy, tier);
    });
    let risk_stroke = bal.is_margin_at_risk().then_some(kit::RED);
    balance_card(ui, tr!("Liquidity & Buying Power"), risk_stroke, |ui| {
        show_liquidity_card_body(ui, bal, privacy, tier);
    });
    balance_card(ui, tr!("Balances by Currency"), None, |ui| {
        show_currency_table(ui, &bal.currencies, privacy, tier);
    });
}

fn balance_card(
    ui: &mut Ui,
    title: &str,
    accent_border: Option<Color32>,
    body: impl FnOnce(&mut Ui),
) {
    let mut frame = kit::card_frame(false);
    if let Some(c) = accent_border {
        frame = frame.stroke(Stroke::new(1.0, theme::with_alpha(c, 0.55)));
    }
    frame.show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.label(kit::text(
            title,
            size::BODY,
            SEMIBOLD,
            theme::text_primary(),
        ));
        ui.add_space(6.0);
        kit::divider(ui);
        ui.add_space(4.0);
        body(ui);
    });
}

fn show_equity_rows(ui: &mut Ui, bal: &AccountBalances, privacy: bool) {
    let mut rows: Vec<(&str, Option<&BalanceMoney>)> = vec![
        (tr!("Net liquidation"), bal.net_liquidation.as_ref()),
    ];
    if bal.net_liq_uncertainty.is_some() {
        rows.push((
            tr!("Net liquidation uncertainty"),
            bal.net_liq_uncertainty.as_ref(),
        ));
    }
    rows.extend([
        (tr!("Equity with loan"), bal.equity_with_loan.as_ref()),
        (tr!("Gross position value"), bal.gross_position_value.as_ref()),
        (tr!("Total cash"), bal.total_cash.as_ref()),
        (tr!("Settled cash"), bal.settled_cash.as_ref()),
        (tr!("Unsettled cash"), bal.unsettled_cash.as_ref()),
        (tr!("Month's interest"), bal.month_interest.as_ref()),
        (tr!("Accrued dividends"), bal.accrued_dividends.as_ref()),
    ]);
    if bal.pending_card_charges.is_some() {
        rows.push((
            tr!("Pending card charges"),
            bal.pending_card_charges.as_ref(),
        ));
    }
    for (name, val) in rows {
        kv_row(ui, name, &fmt_opt_money(val, privacy), theme::text_primary());
    }
}

fn show_margin_matrix(ui: &mut Ui, bal: &AccountBalances, privacy: bool, tier: Tier) {
    let rows = [
        (tr!("Initial margin"), &bal.initial_margin),
        (tr!("Maintenance margin"), &bal.maintenance_margin),
    ];
    outlook_matrix(ui, &rows, privacy, tier);
    if let Some(ts) = bal.look_ahead_next_change_ms {
        ui.add_space(4.0);
        let note = tr!(
            "Look-ahead takes effect {time}",
            time = format_clock_hms(Some(ts))
        );
        ui.label(kit::text(
            note,
            size::CAPTION,
            REGULAR,
            theme::text_tertiary(),
        ));
    }
}

fn show_liquidity_card_body(ui: &mut Ui, bal: &AccountBalances, privacy: bool, tier: Tier) {
    let rows = [
        (tr!("Available funds"), &bal.available_funds),
        (tr!("Excess liquidity"), &bal.excess_liquidity),
    ];
    outlook_matrix(ui, &rows, privacy, tier);
    ui.add_space(4.0);
    kit::divider(ui);
    ui.add_space(4.0);

    kv_row(
        ui,
        tr!("Buying power"),
        &fmt_opt_money(bal.buying_power.as_ref(), privacy),
        theme::text_primary(),
    );

    let cushion_ink = match bal.cushion_health() {
        Some(CushionHealth::Healthy) => kit::GREEN,
        Some(CushionHealth::Caution) => kit::ORANGE,
        Some(CushionHealth::Critical) => kit::RED,
        None => theme::text_secondary(),
    };
    kv_row(
        ui,
        tr!("Margin cushion"),
        &format_unsigned_percent(bal.margin_cushion_pct),
        cushion_ink,
    );

    if bal.is_margin_at_risk() {
        ui.add_space(4.0);
        ui.label(kit::text(
            tr!("Low excess liquidity — margin call risk"),
            size::CAPTION,
            SEMIBOLD,
            kit::RED,
        ));
    }
}

/// 4-column matrix (`Current | Look-ahead | No Discounts | Post-Expiry`) at Tier M/L,
/// or clean compact key/value rows (`Current | Look-ahead`) at Tier S 320px.
fn outlook_matrix(ui: &mut Ui, rows: &[(&str, &MarginOutlook)], privacy: bool, tier: Tier) {
    if tier == Tier::Small {
        for (name, outlook) in rows {
            kv_row(
                ui,
                name,
                &fmt_opt_money(outlook.current.as_ref(), privacy),
                theme::text_primary(),
            );
            if outlook.look_ahead.is_some() {
                let sub = format!("  {}", tr!("Look-ahead"));
                kv_row(
                    ui,
                    &sub,
                    &fmt_opt_money(outlook.look_ahead.as_ref(), privacy),
                    theme::text_secondary(),
                );
            }
        }
        return;
    }

    let w = ui.available_width().max(300.0);
    let metric_w = (w * 0.28).clamp(88.0, 126.0);
    let col_w = (w - metric_w) / 4.0;
    let headers = [
        tr!("Metric"),
        tr!("Current"),
        tr!("Look-ahead"),
        tr!("No Discounts"),
        tr!("Post-Expiry"),
    ];

    let (hdr_rect, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    paint_cell_text(
        ui,
        Rect::from_min_size(hdr_rect.min, vec2(metric_w, 22.0)),
        headers[0],
        size::CAPTION,
        MEDIUM,
        theme::text_secondary(),
        false,
    );
    for (i, &h) in headers[1..].iter().enumerate() {
        let cell = Rect::from_min_size(
            pos2(hdr_rect.left() + metric_w + i as f32 * col_w, hdr_rect.top()),
            vec2(col_w, 22.0),
        )
        .shrink2(vec2(3.0, 0.0));
        paint_cell_text(ui, cell, h, size::CAPTION, MEDIUM, theme::text_secondary(), true);
    }
    ui.painter().hline(
        hdr_rect.x_range(),
        hdr_rect.bottom(),
        Stroke::new(1.0, theme::separator()),
    );

    for (name, outlook) in rows {
        let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
        paint_cell_text(
            ui,
            Rect::from_min_size(r.min, vec2(metric_w, 24.0)),
            name,
            size::CAPTION,
            REGULAR,
            theme::text_secondary(),
            false,
        );
        let vals = [
            fmt_opt_money(outlook.current.as_ref(), privacy),
            fmt_opt_money(outlook.look_ahead.as_ref(), privacy),
            fmt_opt_money(outlook.no_discounts.as_ref(), privacy),
            fmt_post_expiry(outlook.post_expiry.as_ref(), privacy),
        ];
        for (i, txt) in vals.iter().enumerate() {
            let cell = Rect::from_min_size(
                pos2(r.left() + metric_w + i as f32 * col_w, r.top()),
                vec2(col_w, 24.0),
            )
            .shrink2(vec2(3.0, 0.0));
            paint_cell_text(
                ui,
                cell,
                txt,
                size::CAPTION,
                if i == 0 { MEDIUM } else { REGULAR },
                if txt == MISSING {
                    theme::text_tertiary()
                } else {
                    theme::text_primary()
                },
                true,
            );
        }
    }
}

fn show_currency_table(ui: &mut Ui, rows: &[CurrencyBalanceRow], privacy: bool, tier: Tier) {
    if rows.is_empty() {
        ui.label(kit::text(
            tr!("No per-currency ledger rows available."),
            size::CAPTION,
            REGULAR,
            theme::text_secondary(),
        ));
        return;
    }

    let w = ui.available_width().max(260.0);
    // Compact 4-column table at Tier S (`CCY | Cash | Net Liq | FX`), full multi-column at M/L.
    let cols: Vec<(&str, f32, bool)> = if tier == Tier::Small {
        let ccy_w = 46.0;
        let fx_w = 54.0;
        let rem = (w - ccy_w - fx_w) * 0.5;
        vec![
            (tr!("CCY"), ccy_w, false),
            (tr!("Cash"), rem, true),
            (tr!("Net Liq"), rem, true),
            (tr!("FX"), fx_w, true),
        ]
    } else if tier == Tier::Medium {
        let ccy_w = 48.0;
        let fx_w = 58.0;
        let rem = (w - ccy_w - fx_w) / 4.0;
        vec![
            (tr!("CCY"), ccy_w, false),
            (tr!("Total Cash"), rem, true),
            (tr!("Stock"), rem, true),
            (tr!("Net Liq"), rem, true),
            (tr!("Unrealized"), rem, true),
            (tr!("FX Rate"), fx_w, true),
        ]
    } else {
        let ccy_w = 48.0;
        let fx_w = 58.0;
        let rem = (w - ccy_w - fx_w) / 7.0;
        vec![
            (tr!("CCY"), ccy_w, false),
            (tr!("Total Cash"), rem, true),
            (tr!("Settled"), rem, true),
            (tr!("Stock"), rem, true),
            (tr!("Options"), rem, true),
            (tr!("Net Liq"), rem, true),
            (tr!("Unrealized"), rem, true),
            (tr!("Realized"), rem, true),
            (tr!("FX Rate"), fx_w, true),
        ]
    };

    // Header
    let (hdr, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    let mut x = hdr.left();
    for &(title, cw, right) in &cols {
        let cell = Rect::from_min_size(pos2(x, hdr.top()), vec2(cw, 22.0)).shrink2(vec2(3.0, 0.0));
        paint_cell_text(ui, cell, title, size::CAPTION, MEDIUM, theme::text_secondary(), right);
        x += cw;
    }
    ui.painter().hline(
        hdr.x_range(),
        hdr.bottom(),
        Stroke::new(1.0, theme::separator()),
    );

    // Rows
    for row in rows {
        let (r, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
        let is_base = row.currency == "BASE";
        if is_base {
            ui.painter()
                .rect_filled(r, CornerRadius::ZERO, theme::card_fill(true));
        }
        let mut x = r.left();
        let vals: Vec<(String, Color32)> = if tier == Tier::Small {
            vec![
                (row.currency.clone(), theme::text_primary()),
                (format_ledger_amount(row.total_cash, false, privacy), theme::text_primary()),
                (format_ledger_amount(row.net_liquidation, false, privacy), theme::text_primary()),
                (format_fx_rate(row.fx_rate), theme::text_secondary()),
            ]
        } else if tier == Tier::Medium {
            vec![
                (row.currency.clone(), theme::text_primary()),
                (format_ledger_amount(row.total_cash, false, privacy), theme::text_primary()),
                (format_ledger_amount(row.stock, false, privacy), theme::text_primary()),
                (format_ledger_amount(row.net_liquidation, false, privacy), theme::text_primary()),
                (format_ledger_amount(row.unrealized_pnl, true, privacy), pnl_ink(row.unrealized_pnl, privacy)),
                (format_fx_rate(row.fx_rate), theme::text_secondary()),
            ]
        } else {
            vec![
                (row.currency.clone(), theme::text_primary()),
                (format_ledger_amount(row.total_cash, false, privacy), theme::text_primary()),
                (format_ledger_amount(row.settled_cash, false, privacy), theme::text_secondary()),
                (format_ledger_amount(row.stock, false, privacy), theme::text_primary()),
                (format_ledger_amount(row.options, false, privacy), theme::text_primary()),
                (format_ledger_amount(row.net_liquidation, false, privacy), theme::text_primary()),
                (format_ledger_amount(row.unrealized_pnl, true, privacy), pnl_ink(row.unrealized_pnl, privacy)),
                (format_ledger_amount(row.realized_pnl, true, privacy), pnl_ink(row.realized_pnl, privacy)),
                (format_fx_rate(row.fx_rate), theme::text_secondary()),
            ]
        };

        for ((_, cw, right), (txt, ink)) in cols.iter().zip(&vals) {
            let cell = Rect::from_min_size(pos2(x, r.top()), vec2(*cw, 24.0)).shrink2(vec2(3.0, 0.0));
            paint_cell_text(
                ui,
                cell,
                txt,
                size::CAPTION,
                if is_base && !*right { SEMIBOLD } else { REGULAR },
                *ink,
                *right,
            );
            x += *cw;
        }
        ui.painter().hline(
            r.x_range(),
            r.bottom(),
            Stroke::new(1.0, theme::separator()),
        );
    }
}

fn kv_row(ui: &mut Ui, name: &str, value: &str, value_ink: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    let val_g = kit::galley(ui, value, size::CAPTION + 0.5, MEDIUM, value_ink, rect.width());
    let left_rect = Rect::from_min_max(
        rect.min,
        pos2((rect.right() - val_g.size().x - 8.0).max(rect.left() + 20.0), rect.bottom()),
    );
    paint_cell_text(
        ui,
        left_rect,
        name,
        size::CAPTION + 0.5,
        REGULAR,
        theme::text_secondary(),
        false,
    );
    ui.painter().galley(
        pos2(rect.right() - val_g.size().x, rect.center().y - val_g.size().y / 2.0),
        val_g,
        value_ink,
    );
}

fn fmt_opt_money(m: Option<&BalanceMoney>, privacy: bool) -> String {
    match m {
        Some(money) => format_money_ccy(Some(money.amount), &money.currency, privacy),
        None => {
            if privacy {
                crate::model::panel::trading::PRIVACY_MASK.to_owned()
            } else {
                MISSING.to_owned()
            }
        }
    }
}

fn fmt_post_expiry(m: Option<&BalanceMoney>, privacy: bool) -> String {
    if privacy {
        return crate::model::panel::trading::PRIVACY_MASK.to_owned();
    }
    match m {
        Some(money) if money.amount.is_finite() && money.amount.abs() < 0.005 => {
            tr!("None").to_owned()
        }
        other => fmt_opt_money(other, false),
    }
}
