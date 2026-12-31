//! Four width-adaptive, strictly read-only Trading Desk grid panels:
//! - [`positions::PositionsView`] (`PanelKind::Positions`)
//! - [`orders::OrdersView`] (`PanelKind::Orders`)
//! - [`trades::TradesView`] (`PanelKind::Trades`)
//! - [`balances::BalancesView`] (`PanelKind::Balances`)
//!
//! Flat monochrome chrome (zero blue), semantic colour strictly for state and data, 100% Privacy
//! Mode masking (`••••`), `kit::fitted_menu` pickers, and `kit::TextEdit` search fields.

pub mod balances;
pub mod orders;
pub mod positions;
pub mod trades;

#[cfg(test)]
pub(crate) mod tests;

use crate::i18n::tr;
use crate::model::panel::trading::{
    AccountOption, TradingOrigin, TradingSnapshot, TradingStatus,
};
use crate::ui::accessibility;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::theme;
use eframe::egui::{
    self, Color32, CornerRadius, Rect, RectAlign, Response, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2, pos2, vec2,
};

/// Responsive layout tier derived from `ui.available_width()`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tier {
    /// `< 440 pt`: 1/12 grid slot (~320 pt) or narrow sidebar.
    Small,
    /// `440..760 pt`: split slot or medium window.
    Medium,
    /// `>= 760 pt`: wide slot, 2-cell combined span, or dedicated tab.
    Large,
}

impl Tier {
    pub fn of(width: f32) -> Self {
        if width < 440.0 {
            Self::Small
        } else if width < 760.0 {
            Self::Medium
        } else {
            Self::Large
        }
    }
}

/// Per-frame workspace context passed into each trading panel view.
#[derive(Clone, Copy, Debug, Default)]
pub struct TradingPanelContext<'a> {
    /// Currently linked chart symbol, if any.
    pub linked_symbol: Option<&'a str>,
    /// Whether clicking a row broadcasts its symbol to the linked chart(s).
    pub linked: bool,
    /// Masks ALL money figures, P&L, cash/margin balances, currency totals, and account numbers.
    pub privacy_mode: bool,
    /// Wall-clock timestamp (epoch ms).
    pub now_ms: i64,
}

/// Events emitted by any of the 4 trading panels back to its workspace host.
#[derive(Clone, Debug, PartialEq)]
pub enum TradingPanelEvent {
    /// User clicked a position/order/trade row to broadcast its symbol to the Link Group.
    OpenSymbol(String),
    /// Panel filter or view preference changed (persisted in `Panel.settings`).
    KeepSetting {
        key: &'static str,
        value: serde_json::Value,
    },
}

/// Renders a quiet monochrome / amber / red status flow band beneath a panel's toolbar when
/// non-Ready (or when IBKR read-only info should be surfaced).
pub(super) fn show_status_band(ui: &mut Ui, snapshot: &TradingSnapshot) {
    match &snapshot.status {
        TradingStatus::Ready => {}
        TradingStatus::Loading => {
            band_frame(ui, theme::card_fill(false), theme::card_border(false), |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        kit::loading::LoadingIndicator::new()
                            .size(12.0)
                            .color(theme::text_secondary()),
                    );
                    ui.add_space(6.0);
                    ui.label(kit::text(
                        tr!("Refreshing account snapshot…"),
                        size::CAPTION,
                        REGULAR,
                        theme::text_secondary(),
                    ));
                });
            });
            kit::panel_divider(ui);
        }
        TradingStatus::ReadOnly(reason) => {
            let fill = theme::with_alpha(kit::ORANGE, 0.09);
            let border = theme::with_alpha(kit::ORANGE, 0.35);
            band_frame(ui, fill, border, |ui| {
                ui.horizontal_wrapped(|ui| {
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(
                            pos2(ui.cursor().left() + 6.0, ui.cursor().top() + 8.0),
                            Vec2::splat(12.0),
                        ),
                        Icon::LockFill,
                        kit::ORANGE,
                    );
                    ui.add_space(16.0);
                    ui.label(kit::text(
                        reason.as_str(),
                        size::CAPTION,
                        REGULAR,
                        theme::text_primary(),
                    ));
                });
            });
            kit::panel_divider(ui);
        }
        TradingStatus::Lost(reason) => {
            let fill = theme::with_alpha(kit::RED, 0.10);
            let border = theme::with_alpha(kit::RED, 0.40);
            band_frame(ui, fill, border, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(kit::text(
                        reason.as_str(),
                        size::CAPTION,
                        MEDIUM,
                        kit::RED,
                    ));
                });
            });
            kit::panel_divider(ui);
        }
    }
}

pub(super) fn band_frame(
    ui: &mut Ui,
    fill: Color32,
    border: Color32,
    add: impl FnOnce(&mut Ui),
) {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui);
        });
}

/// Read-only empty state shown when neither Paper Trading nor IBKR has any data yet.
pub(super) fn show_unconfigured_empty(ui: &mut Ui, icon: Icon, title: &str) {
    let room = ui.available_rect_before_wrap();
    kit::empty_state(
        ui,
        room,
        icon,
        title,
        tr!(
            "Read-only view. Open a Paper Trading account or connect read-only Interactive Brokers in Settings to inspect accounts here."
        ),
    );
}

/// Fitted pull-down picker for selecting `All accounts` or a specific Paper / IBKR account.
pub(super) fn account_picker(
    ui: &mut Ui,
    salt: &str,
    accounts: &[AccountOption],
    selected: &mut Option<String>,
    allow_all: bool,
    privacy: bool,
) -> bool {
    let all_label = tr!("All accounts");
    let current_text = match selected.as_deref() {
        Some(id) => accounts
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.display_label(privacy))
            .unwrap_or_else(|| all_label.to_owned()),
        None if allow_all => all_label.to_owned(),
        None => accounts
            .first()
            .map(|a| a.display_label(privacy))
            .unwrap_or_else(|| tr!("No account").to_owned()),
    };

    let trigger = compact_picker_button(ui, salt, &current_text, Some(Icon::Briefcase));
    let mut row_labels: Vec<String> = Vec::new();
    if allow_all {
        row_labels.push(all_label.to_owned());
    }
    for acct in accounts {
        row_labels.push(acct.display_label(privacy));
    }
    let refs: Vec<&str> = row_labels.iter().map(String::as_str).collect();
    let mut changed = false;

    if let Some(pick) = kit::fitted_menu(ui, &trigger, RectAlign::BOTTOM_START, &refs, |ui| {
        let mut choice: Option<Option<String>> = None;
        if allow_all {
            if kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: selected.is_none(),
                    ..kit::MenuRow::new(all_label)
                },
            )
            .clicked()
            {
                choice = Some(None);
                ui.close();
            }
            if !accounts.is_empty() {
                kit::menu_separator(ui);
            }
        }
        for acct in accounts {
            let label = acct.display_label(privacy);
            let is_sel = selected.as_deref() == Some(acct.id.as_str())
                || (!allow_all && selected.is_none() && accounts.first().is_some_and(|f| f.id == acct.id));
            if kit::menu_row(
                ui,
                kit::MenuRow {
                    icon: Some(match acct.origin {
                        TradingOrigin::Paper => Icon::DocText,
                        TradingOrigin::Ibkr => Icon::IbkrMark,
                    }),
                    checked: is_sel,
                    ..kit::MenuRow::new(&label)
                },
            )
            .clicked()
            {
                choice = Some(Some(acct.id.clone()));
                ui.close();
            }
        }
        choice
    })
    .flatten()
    {
        if *selected != pick {
            *selected = pick;
            changed = true;
        }
    }
    changed
}

/// Flat neutral outlined trigger button for `kit::fitted_menu` pickers (never blue).
pub(super) fn compact_picker_button(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    icon: Option<Icon>,
) -> Response {
    let text_g = kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        MEDIUM,
        theme::text_primary(),
        140.0,
    );
    let icon_w = if icon.is_some() { 15.0 } else { 0.0 };
    let width = (text_g.size().x + icon_w + 26.0).clamp(52.0, 176.0).ceil();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with(("td-pick", salt)), Sense::click());
    let hovered = resp.hovered();
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), theme::card_fill(hovered));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, theme::card_border(hovered)),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 8.0;
    if let Some(ic) = icon {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(x + 5.0, rect.center().y), Vec2::splat(11.0)),
            ic,
            theme::text_secondary(),
        );
        x += 15.0;
    }
    let avail_text = (rect.right() - 18.0 - x).max(12.0);
    let g = kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        MEDIUM,
        theme::text_primary(),
        avail_text,
    );
    ui.painter()
        .galley(pos2(x, rect.center().y - g.size().y / 2.0), g, theme::text_primary());
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.right() - 10.0, rect.center().y), Vec2::splat(9.0)),
        Icon::ChevronDown,
        theme::text_secondary(),
    );
    accessibility::label(resp, label).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Flat neutral toggle chip (selected uses `theme::selected_plate`, never blue).
pub(super) fn toggle_chip(ui: &mut Ui, salt: &str, label: &str, active: bool) -> Response {
    let g = kit::galley(
        ui,
        label,
        size::CAPTION + 0.5,
        if active { SEMIBOLD } else { MEDIUM },
        theme::text_primary(),
        f32::INFINITY,
    );
    let width = (g.size().x + 14.0).ceil();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    let resp = ui.interact(rect, ui.scope_id().with(("td-chip", salt)), Sense::click());
    let hovered = resp.hovered();
    let (fill, border, ink) = if active {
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
    ui.painter().rect_filled(rect, CornerRadius::same(6), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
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
    accessibility::label(resp, label).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Compact monochrome search input backed by `kit::TextEdit` (never bare `egui::TextEdit`).
pub(super) fn search_box(ui: &mut Ui, salt: &str, query: &mut String, width: f32) {
    let field_id = ui.scope_id().with(("td-search", salt));
    let focused = ui.memory(|m| m.has_focus(field_id));
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 24.0), Sense::click());
    let hovered = resp.hovered() || focused;
    ui.painter()
        .rect_filled(rect, CornerRadius::same(6), theme::card_fill(hovered));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(6),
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
        Rect::from_center_size(pos2(rect.left() + 11.0, rect.center().y), Vec2::splat(11.0)),
        Icon::Magnifier,
        theme::text_secondary(),
    );
    let has_text = !query.is_empty();
    let edit_rect = Rect::from_min_max(
        pos2(rect.left() + 22.0, rect.top() + 3.0),
        pos2(
            rect.right() - if has_text { 20.0 } else { 6.0 },
            rect.bottom() - 3.0,
        ),
    );
    let mut child = ui.new_child(UiBuilder::new().max_rect(edit_rect));
    let edit = child.add(
        kit::TextEdit::singleline(query)
            .id(field_id)
            .frame(egui::Frame::NONE)
            .hint_text(kit::text(
                tr!("Search…"),
                size::CAPTION + 0.5,
                REGULAR,
                theme::text_tertiary(),
            ))
            .font(egui::FontId::proportional(size::CAPTION + 0.5))
            .text_color(theme::text_primary())
            .desired_width(edit_rect.width()),
    );
    if resp.clicked() {
        edit.request_focus();
    }
    if has_text {
        let clear_rect = Rect::from_center_size(
            pos2(rect.right() - 10.0, rect.center().y),
            Vec2::splat(16.0),
        );
        let clear = ui
            .interact(clear_rect, field_id.with("clear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(clear_rect.center(), Vec2::splat(9.0)),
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

/// Paints a small flat badge (e.g. `Read-only`, `IBKR RO`, `RTH`, `CA`) inside `ui`.
pub(super) fn inline_badge(ui: &mut Ui, label: &str, tone: Tone) {
    let fg = match tone {
        Tone::Neutral => theme::text_secondary(),
        Tone::Good => kit::GREEN,
        Tone::Warning => kit::ORANGE,
        Tone::Bad => kit::RED,
    };
    let bg = match tone {
        Tone::Neutral => theme::card_fill(false),
        Tone::Good => theme::with_alpha(kit::GREEN, 0.14),
        Tone::Warning => theme::with_alpha(kit::ORANGE, 0.14),
        Tone::Bad => theme::with_alpha(kit::RED, 0.15),
    };
    let border = match tone {
        Tone::Neutral => theme::card_border(false),
        _ => theme::with_alpha(fg, 0.40),
    };
    let g = kit::galley(ui, label, size::CAPTION, SEMIBOLD, fg, f32::INFINITY);
    let (rect, _) = ui.allocate_exact_size(vec2((g.size().x + 10.0).ceil(), 18.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(4), bg);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(
            rect.center().x - g.size().x / 2.0,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        fg,
    );
}

/// Semantic P&L ink: green positive, red negative, neutral when zero, missing, or masked.
pub(super) fn pnl_ink(value: Option<f64>, privacy: bool) -> Color32 {
    if privacy {
        return theme::text_secondary();
    }
    match value.filter(|v| v.is_finite()) {
        Some(v) if v > 0.004 => theme::up(),
        Some(v) if v < -0.004 => theme::down(),
        _ => theme::text_secondary(),
    }
}

/// Paints single-line text aligned left or right inside `cell_rect`.
pub(super) fn paint_cell_text(
    ui: &Ui,
    cell: Rect,
    text: &str,
    font_size: f32,
    weight: f32,
    ink: Color32,
    right_align: bool,
) {
    let g = kit::galley(ui, text, font_size, weight, ink, cell.width().max(4.0));
    let x = if right_align {
        (cell.right() - g.size().x).max(cell.left())
    } else {
        cell.left()
    };
    ui.painter()
        .galley(pos2(x, cell.center().y - g.size().y / 2.0), g, ink);
}

/// Paints a subtle row hover highlight.
pub(super) fn paint_row_hover(ui: &Ui, rect: Rect, hovered: bool) {
    if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::ZERO, theme::card_fill(true));
    }
}
