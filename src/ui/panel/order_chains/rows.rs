//! Tabular (Tier L) and compact 2-line (Tier S) chain rows plus expandable Open Positions and
//! chronological Roll / Transaction History drawers.

use super::controls::pnl_ink;
use crate::i18n::tr;
use crate::model::panel::order_chains::{
    ChainAction, ChainOrderEvent, ChainStatus, OpenLeg, OrderChain, PRIVACY_MASK,
    format_mark_price, format_money, format_qty, format_signed_money, format_signed_qty,
    format_trade_price,
};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, size, time_text};
use crate::ui::theme;
use eframe::egui::{self, Color32, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

const HEADER_H: f32 = 26.0;
const WIDE_ROW_H: f32 = 34.0;
const NARROW_ROW_H: f32 = 52.0;

pub(super) struct RowOutcome {
    pub toggled: bool,
    pub open_underlying: bool,
}

/// Column proportions for wide tabular rows.
struct Columns {
    underlying: (f32, f32),
    strategy: (f32, f32),
    status: (f32, f32),
    trade_price: (f32, f32),
    mark: (f32, f32),
    basis: (f32, f32),
    pnl: (f32, f32),
}

impl Columns {
    fn of(rect: Rect) -> Self {
        let w = rect.width().max(1.0);
        let left = rect.left();
        let x0 = left;
        let x1 = left + w * 0.17;
        let x2 = left + w * 0.39;
        let x3 = left + w * 0.50;
        let x4 = left + w * 0.62;
        let x5 = left + w * 0.74;
        let x6 = left + w * 0.86;
        let x7 = rect.right();
        Self {
            underlying: (x0, x1),
            strategy: (x1, x2),
            status: (x2, x3),
            trade_price: (x3, x4),
            mark: (x4, x5),
            basis: (x5, x6),
            pnl: (x6, x7),
        }
    }
}

pub(super) fn show_table_header(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER_H), Sense::hover());
    let cols = Columns::of(rect);
    let ink = theme::text_tertiary();
    paint_left(ui, cols.underlying, rect, tr!("Underlying"), size::CAPTION, MEDIUM, ink, 26.0);
    paint_left(ui, cols.strategy, rect, tr!("Strategy"), size::CAPTION, MEDIUM, ink, 6.0);
    paint_left(ui, cols.status, rect, tr!("Status"), size::CAPTION, MEDIUM, ink, 6.0);
    paint_right(ui, cols.trade_price, rect, tr!("Avg Price"), size::CAPTION, MEDIUM, ink, 8.0);
    paint_right(ui, cols.mark, rect, tr!("Mark"), size::CAPTION, MEDIUM, ink, 8.0);
    paint_right(ui, cols.basis, rect, tr!("Cost Basis"), size::CAPTION, MEDIUM, ink, 8.0);
    paint_right(ui, cols.pnl, rect, tr!("Total P&L"), size::CAPTION, MEDIUM, ink, 10.0);
}

pub(super) fn show_wide_row(
    ui: &mut Ui,
    chain: &OrderChain,
    expanded: bool,
    privacy: bool,
    linked: bool,
) -> RowOutcome {
    let row_id = ui.scope_id().with(("oc-row", &chain.id));
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), WIDE_ROW_H), Sense::click());
    let hovered = response.hovered();
    if expanded || hovered {
        ui.painter().rect_filled(
            rect,
            0.0,
            if expanded {
                theme::selected_tint(hovered)
            } else {
                theme::card_fill(true)
            },
        );
    }

    let cols = Columns::of(rect);

    // Disclosure chevron.
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(11.0)),
        if expanded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        theme::text_secondary(),
    );

    // Underlying ticker (clickable to focus chart when linked).
    let ticker_g = kit::galley(
        ui,
        &chain.underlying,
        size::BODY,
        SEMIBOLD,
        theme::text_primary(),
        (cols.underlying.1 - cols.underlying.0 - 30.0).max(20.0),
    );
    let ticker_pos = pos2(cols.underlying.0 + 26.0, rect.center().y - ticker_g.size().y / 2.0);
    let ticker_rect = Rect::from_min_size(ticker_pos, ticker_g.size()).expand2(vec2(3.0, 4.0));
    let mut open_underlying = false;
    if linked {
        let hit = ui
            .interact(ticker_rect, kit::child_button_id(row_id, "sym"), Sense::click())
            .on_hover_text(tr!("Show {symbol} on chart", symbol = &chain.underlying))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if hit.hovered() {
            ui.painter().hline(
                ticker_pos.x..=ticker_pos.x + ticker_g.size().x,
                ticker_pos.y + ticker_g.size().y,
                Stroke::new(1.0, theme::text_secondary()),
            );
        }
        open_underlying = hit.clicked();
    }
    ui.painter().galley(ticker_pos, ticker_g, theme::text_primary());

    // Strategy + optional roll count badge.
    let strat_text = match chain.roll_badge() {
        Some(rolls) => format!("{} · {}", chain.strategy.label(), rolls),
        None => chain.strategy.label().to_owned(),
    };
    paint_left(
        ui,
        cols.strategy,
        rect,
        &strat_text,
        size::BODY - 0.5,
        REGULAR,
        theme::text_secondary(),
        6.0,
    );

    // Status pill (Open / Closed).
    paint_status_pill(
        ui,
        pos2(cols.status.0 + 6.0, rect.center().y),
        chain.status,
    );

    // Avg Trade Price (net Cr/Db across all rolls).
    let avg_text = format_trade_price(chain.avg_trade_price, privacy);
    paint_right(
        ui,
        cols.trade_price,
        rect,
        &avg_text,
        size::BODY - 0.5,
        REGULAR,
        theme::text_primary(),
        8.0,
    );

    // Current Mark.
    let mark_text = format_mark_price(chain.mark_price, privacy);
    paint_right(
        ui,
        cols.mark,
        rect,
        &mark_text,
        size::BODY - 0.5,
        REGULAR,
        theme::text_secondary(),
        8.0,
    );

    // Cost Basis.
    let basis_text = format_money(chain.cost_basis, privacy);
    paint_right(
        ui,
        cols.basis,
        rect,
        &basis_text,
        size::BODY - 0.5,
        REGULAR,
        theme::text_secondary(),
        8.0,
    );

    // Total P&L (realized + unrealized).
    let pnl_text = format_signed_money(chain.total_pnl, privacy);
    paint_right(
        ui,
        cols.pnl,
        rect,
        &pnl_text,
        size::BODY,
        SEMIBOLD,
        pnl_ink(chain.total_pnl, privacy),
        10.0,
    );

    let toggled = !open_underlying && response.clicked();
    RowOutcome {
        toggled,
        open_underlying,
    }
}

pub(super) fn show_narrow_row(
    ui: &mut Ui,
    chain: &OrderChain,
    expanded: bool,
    privacy: bool,
    linked: bool,
) -> RowOutcome {
    let row_id = ui.scope_id().with(("oc-narrow", &chain.id));
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), NARROW_ROW_H), Sense::click());
    let hovered = response.hovered();
    if expanded || hovered {
        ui.painter().rect_filled(
            rect,
            0.0,
            if expanded {
                theme::selected_tint(hovered)
            } else {
                theme::card_fill(true)
            },
        );
    }

    let line1_y = rect.top() + 16.0;
    let line2_y = rect.top() + 36.0;

    // Chevron.
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 13.0, line1_y), Vec2::splat(10.0)),
        if expanded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        theme::text_secondary(),
    );

    // Line 1 right: Total P&L.
    let pnl_text = format_signed_money(chain.total_pnl, privacy);
    let pnl_ink = pnl_ink(chain.total_pnl, privacy);
    let pnl_g = kit::galley(ui, &pnl_text, size::BODY, SEMIBOLD, pnl_ink, f32::INFINITY);
    let pnl_left = rect.right() - 10.0 - pnl_g.size().x;
    ui.painter().galley(
        pos2(pnl_left, line1_y - pnl_g.size().y / 2.0),
        pnl_g,
        pnl_ink,
    );

    // Line 1 left: Underlying + Strategy.
    let ticker_g = kit::galley(
        ui,
        &chain.underlying,
        size::BODY,
        SEMIBOLD,
        theme::text_primary(),
        (pnl_left - rect.left() - 32.0).max(36.0),
    );
    let ticker_pos = pos2(rect.left() + 24.0, line1_y - ticker_g.size().y / 2.0);
    let ticker_rect = Rect::from_min_size(ticker_pos, ticker_g.size()).expand2(vec2(3.0, 3.0));
    let mut open_underlying = false;
    if linked {
        let hit = ui
            .interact(ticker_rect, kit::child_button_id(row_id, "sym"), Sense::click())
            .on_hover_text(tr!("Show {symbol} on chart", symbol = &chain.underlying))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if hit.hovered() {
            ui.painter().hline(
                ticker_pos.x..=ticker_pos.x + ticker_g.size().x,
                ticker_pos.y + ticker_g.size().y,
                Stroke::new(1.0, theme::text_secondary()),
            );
        }
        open_underlying = hit.clicked();
    }
    let strat_left = ticker_pos.x + ticker_g.size().x + 6.0;
    ui.painter().galley(ticker_pos, ticker_g, theme::text_primary());

    let strat_room = (pnl_left - strat_left - 8.0).max(0.0);
    if strat_room > 24.0 {
        let strat_g = kit::galley(
            ui,
            chain.strategy.label(),
            size::CAPTION + 0.5,
            REGULAR,
            theme::text_secondary(),
            strat_room,
        );
        ui.painter().galley(
            pos2(strat_left, line1_y - strat_g.size().y / 2.0),
            strat_g,
            theme::text_secondary(),
        );
    }

    // Line 2 left: Status pill + optional roll badge.
    let pill_right = paint_status_pill(ui, pos2(rect.left() + 24.0, line2_y), chain.status);
    let meta_left = if let Some(rolls) = chain.roll_badge() {
        let rg = kit::galley(
            ui,
            &rolls,
            size::CAPTION,
            REGULAR,
            theme::text_tertiary(),
            80.0,
        );
        let right = pill_right + 6.0 + rg.size().x;
        ui.painter().galley(
            pos2(pill_right + 6.0, line2_y - rg.size().y / 2.0),
            rg,
            theme::text_tertiary(),
        );
        right + 8.0
    } else {
        pill_right + 8.0
    };

    // Line 2 right: Avg Price / Mark compact summary.
    let price_summary = match chain.mark_price {
        Some(mark) => format!(
            "{} · {}",
            format_trade_price(chain.avg_trade_price, privacy),
            format_mark_price(Some(mark), privacy)
        ),
        None => format_trade_price(chain.avg_trade_price, privacy),
    };
    let room = (rect.right() - 10.0 - meta_left).max(20.0);
    let pg = kit::galley(
        ui,
        &price_summary,
        size::CAPTION,
        REGULAR,
        theme::text_secondary(),
        room,
    );
    ui.painter().galley(
        pos2(rect.right() - 10.0 - pg.size().x, line2_y - pg.size().y / 2.0),
        pg,
        theme::text_secondary(),
    );

    let toggled = !open_underlying && response.clicked();
    RowOutcome {
        toggled,
        open_underlying,
    }
}

/// Expanded chain drawer showing Open Positions + chronological Roll / Transaction History.
pub(super) fn show_chain_detail(ui: &mut Ui, chain: &OrderChain, privacy: bool, wide: bool) {
    egui::Frame::new()
        .fill(theme::card_fill(false))
        .inner_margin(egui::Margin {
            left: if wide { 26 } else { 14 },
            right: 10,
            top: 8,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 5.0);

            // Origin & realized/unrealized breakdown bar.
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                let account_display = if privacy {
                    PRIVACY_MASK
                } else {
                    chain.account.as_str()
                };
                ui.add(
                    egui::Label::new(kit::text(
                        format!("{} · {}", chain.origin.label(), account_display),
                        size::CAPTION,
                        MEDIUM,
                        theme::text_tertiary(),
                    ))
                    .wrap_mode(egui::TextWrapMode::Extend),
                );
                ui.add(
                    egui::Label::new(kit::text(
                        tr!(
                            "Realized {value}",
                            value = format_signed_money(chain.realized_pnl, privacy)
                        ),
                        size::CAPTION,
                        REGULAR,
                        pnl_ink(chain.realized_pnl, privacy),
                    ))
                    .wrap_mode(egui::TextWrapMode::Extend),
                );
                if chain.is_open() {
                    ui.add(
                        egui::Label::new(kit::text(
                            tr!(
                                "Unrealized {value}",
                                value = format_signed_money(chain.unrealized_pnl, privacy)
                            ),
                            size::CAPTION,
                            REGULAR,
                            pnl_ink(chain.unrealized_pnl, privacy),
                        ))
                        .wrap_mode(egui::TextWrapMode::Extend),
                    );
                }
                if chain.total_commissions > 0.004 {
                    ui.add(
                        egui::Label::new(kit::text(
                            tr!(
                                "Fees {value}",
                                value = format_money(chain.total_commissions, privacy)
                            ),
                            size::CAPTION,
                            REGULAR,
                            theme::text_tertiary(),
                        ))
                        .wrap_mode(egui::TextWrapMode::Extend),
                    );
                }
            });

            // Open Positions section.
            if !chain.open_legs.is_empty() {
                ui.add_space(4.0);
                ui.label(kit::text(
                    tr!("Open positions"),
                    size::CAPTION,
                    SEMIBOLD,
                    theme::text_secondary(),
                ));
                for leg in &chain.open_legs {
                    show_open_leg(ui, leg, privacy, wide);
                }
            }

            // Roll / Transaction History section.
            if !chain.events.is_empty() {
                ui.add_space(6.0);
                ui.label(kit::text(
                    tr!("Roll & order history"),
                    size::CAPTION,
                    SEMIBOLD,
                    theme::text_secondary(),
                ));
                for (idx, event) in chain.events.iter().enumerate() {
                    show_order_event(ui, event, idx + 1, privacy, wide);
                }
            }
        });
}

fn show_open_leg(ui: &mut Ui, leg: &OpenLeg, privacy: bool, wide: bool) {
    let h = if wide { 24.0 } else { 36.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    ui.painter().rect_filled(rect, 4.0, theme::chrome());
    ui.painter().rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, theme::card_border(false)),
        StrokeKind::Inside,
    );

    let qty_text = format_signed_qty(leg.signed_quantity);
    let qty_color = if leg.signed_quantity >= 0.0 {
        theme::up()
    } else {
        theme::down()
    };
    let dte_suffix = leg
        .dte
        .map(|d| format!(" · {d}d"))
        .unwrap_or_default();
    let leg_title = format!("{}{}", leg.display_symbol, dte_suffix);
    let pnl_text = format_signed_money(leg.unrealized_pnl, privacy);
    let pnl_color = pnl_ink(leg.unrealized_pnl, privacy);

    if wide {
        let mid_y = rect.center().y;
        let qg = kit::galley(ui, &qty_text, size::CAPTION + 0.5, SEMIBOLD, qty_color, 44.0);
        ui.painter().galley(pos2(rect.left() + 8.0, mid_y - qg.size().y / 2.0), qg, qty_color);

        let pg = kit::galley(ui, &pnl_text, size::CAPTION + 0.5, SEMIBOLD, pnl_color, f32::INFINITY);
        let pnl_x = rect.right() - 8.0 - pg.size().x;
        ui.painter().galley(pos2(pnl_x, mid_y - pg.size().y / 2.0), pg, pnl_color);

        let prices = if privacy {
            format!("{PRIVACY_MASK} → {PRIVACY_MASK}")
        } else {
            format!(
                "{} → {}",
                format_money(leg.avg_entry_price, false),
                format_money(leg.mark_price, false)
            )
        };
        let mg = kit::galley(ui, &prices, size::CAPTION, REGULAR, theme::text_secondary(), 140.0);
        let price_x = pnl_x - 14.0 - mg.size().x;
        ui.painter().galley(pos2(price_x, mid_y - mg.size().y / 2.0), mg, theme::text_secondary());

        let title_room = (price_x - rect.left() - 56.0).max(40.0);
        let tg = kit::galley(ui, &leg_title, size::CAPTION + 0.5, MEDIUM, theme::text_primary(), title_room);
        ui.painter().galley(pos2(rect.left() + 48.0, mid_y - tg.size().y / 2.0), tg, theme::text_primary());
    } else {
        let y1 = rect.top() + 11.0;
        let y2 = rect.top() + 26.0;
        let qg = kit::galley(ui, &qty_text, size::CAPTION, SEMIBOLD, qty_color, 40.0);
        let title_left = rect.left() + 8.0 + qg.size().x + 6.0;
        ui.painter().galley(pos2(rect.left() + 8.0, y1 - qg.size().y / 2.0), qg, qty_color);

        let pg = kit::galley(ui, &pnl_text, size::CAPTION, SEMIBOLD, pnl_color, f32::INFINITY);
        let pnl_x = rect.right() - 8.0 - pg.size().x;
        ui.painter().galley(pos2(pnl_x, y1 - pg.size().y / 2.0), pg, pnl_color);

        let tg = kit::galley(
            ui,
            &leg_title,
            size::CAPTION,
            MEDIUM,
            theme::text_primary(),
            (pnl_x - title_left - 6.0).max(24.0),
        );
        ui.painter().galley(pos2(title_left, y1 - tg.size().y / 2.0), tg, theme::text_primary());

        let sub = if privacy {
            format!("{} {PRIVACY_MASK}", tr!("Mark"))
        } else {
            format!(
                "{} {} · {} {}",
                tr!("Avg"),
                format_money(leg.avg_entry_price, false),
                tr!("Mark"),
                format_money(leg.mark_price, false)
            )
        };
        let sg = kit::galley(
            ui,
            &sub,
            size::CAPTION - 0.5,
            REGULAR,
            theme::text_tertiary(),
            (rect.width() - 16.0).max(24.0),
        );
        ui.painter().galley(pos2(rect.left() + 8.0, y2 - sg.size().y / 2.0), sg, theme::text_tertiary());
    }
}

fn show_order_event(
    ui: &mut Ui,
    event: &ChainOrderEvent,
    step: usize,
    privacy: bool,
    wide: bool,
) {
    egui::Frame::new()
        .fill(theme::chrome())
        .stroke(Stroke::new(1.0, theme::card_border(false)))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
            // Event header: step/roll tag + timestamp + net credit/debit.
            ui.horizontal(|ui| {
                let tag = if event.is_roll {
                    tr!("Roll")
                } else if step == 1 {
                    tr!("Open")
                } else {
                    tr!("Fill")
                };
                paint_mini_tag(ui, tag, event.is_roll);
                ui.label(kit::text(
                    time_text::compact_text(event.timestamp_ms),
                    size::CAPTION,
                    REGULAR,
                    theme::text_tertiary(),
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let net_text = format_trade_price(event.net_price, privacy);
                    let net_color = if privacy {
                        theme::text_secondary()
                    } else if event.net_cash_flow > 0.004 {
                        theme::up()
                    } else if event.net_cash_flow < -0.004 {
                        theme::down()
                    } else {
                        theme::text_secondary()
                    };
                    ui.label(kit::text(net_text, size::CAPTION + 0.5, SEMIBOLD, net_color));
                });
            });

            // Individual transaction legs (`BTO`/`STO`/`BTC`/`STC`).
            for leg in &event.legs {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    paint_action_badge(ui, leg.action);
                    let qty = format_qty(leg.quantity);
                    let dte = leg
                        .dte_at_trade
                        .map(|d| format!(" · {d}d"))
                        .unwrap_or_default();
                    let label = format!("{qty} {}{}", leg.display_symbol, dte);
                    let price_text = if privacy {
                        PRIVACY_MASK.to_owned()
                    } else {
                        format!("@ {}", format_money(leg.price, false))
                    };
                    let price_g = kit::galley(
                        ui,
                        &price_text,
                        size::CAPTION,
                        REGULAR,
                        theme::text_secondary(),
                        f32::INFINITY,
                    );
                    let label_room = (ui.available_width() - price_g.size().x - 10.0).max(40.0);
                    let label_g = kit::galley(
                        ui,
                        &label,
                        size::CAPTION + if wide { 0.5 } else { 0.0 },
                        REGULAR,
                        theme::text_primary(),
                        label_room,
                    );
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 16.0), Sense::hover());
                    ui.painter().galley(
                        pos2(r.left(), r.center().y - label_g.size().y / 2.0),
                        label_g,
                        theme::text_primary(),
                    );
                    ui.painter().galley(
                        pos2(r.right() - price_g.size().x, r.center().y - price_g.size().y / 2.0),
                        price_g,
                        theme::text_secondary(),
                    );
                });
            }
        });
}

fn paint_action_badge(ui: &mut Ui, action: ChainAction) {
    let color = if action.is_buy() {
        theme::up()
    } else {
        theme::down()
    };
    let (rect, _) = ui.allocate_exact_size(vec2(30.0, 16.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, 3.0, theme::with_alpha(color, 0.14));
    ui.painter().rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, theme::with_alpha(color, 0.35)),
        StrokeKind::Inside,
    );
    let g = kit::galley(ui, action.code(), size::CAPTION - 1.0, SEMIBOLD, color, f32::INFINITY);
    ui.painter().galley(
        pos2(
            rect.center().x - g.size().x / 2.0,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        color,
    );
}

fn paint_mini_tag(ui: &mut Ui, text: &str, emphasize: bool) {
    let ink = if emphasize {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let g = kit::galley(ui, text, size::CAPTION - 0.5, SEMIBOLD, ink, f32::INFINITY);
    let (rect, _) = ui.allocate_exact_size(vec2((g.size().x + 10.0).ceil(), 16.0), Sense::hover());
    ui.painter().rect_filled(
        rect,
        3.0,
        if emphasize {
            theme::selected_plate()
        } else {
            theme::card_fill(false)
        },
    );
    ui.painter().rect_stroke(
        rect,
        3.0,
        Stroke::new(1.0, theme::card_border(emphasize)),
        StrokeKind::Inside,
    );
    let ink = if emphasize {
        theme::on_selected_plate()
    } else {
        theme::text_secondary()
    };
    let g = kit::galley(ui, text, size::CAPTION - 0.5, SEMIBOLD, ink, f32::INFINITY);
    ui.painter().galley(
        pos2(
            rect.center().x - g.size().x / 2.0,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        ink,
    );
}

fn paint_status_pill(ui: &Ui, left_center: egui::Pos2, status: ChainStatus) -> f32 {
    let label = status.label();
    let ink = match status {
        ChainStatus::Open => theme::text_primary(),
        ChainStatus::Closed => theme::text_tertiary(),
    };
    let g = kit::galley(ui, label, size::CAPTION - 0.5, MEDIUM, ink, f32::INFINITY);
    let w = (g.size().x + 12.0).ceil();
    let rect = Rect::from_min_size(pos2(left_center.x, left_center.y - 8.5), vec2(w, 17.0));
    ui.painter().rect_filled(
        rect,
        4.0,
        match status {
            ChainStatus::Open => theme::card_fill(true),
            ChainStatus::Closed => theme::card_fill(false),
        },
    );
    ui.painter().rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, theme::card_border(status == ChainStatus::Open)),
        StrokeKind::Inside,
    );
    ui.painter().galley(
        pos2(
            rect.center().x - g.size().x / 2.0,
            rect.center().y - g.size().y / 2.0,
        ),
        g,
        ink,
    );
    rect.right()
}

fn paint_left(
    ui: &Ui,
    span: (f32, f32),
    row: Rect,
    text: &str,
    font_size: f32,
    weight: f32,
    color: Color32,
    inset: f32,
) {
    let max_w = (span.1 - span.0 - inset - 4.0).max(8.0);
    let g = kit::galley(ui, text, font_size, weight, color, max_w);
    ui.painter().galley(
        pos2(span.0 + inset, row.center().y - g.size().y / 2.0),
        g,
        color,
    );
}

fn paint_right(
    ui: &Ui,
    span: (f32, f32),
    row: Rect,
    text: &str,
    font_size: f32,
    weight: f32,
    color: Color32,
    inset: f32,
) {
    let max_w = (span.1 - span.0 - inset - 4.0).max(8.0);
    let g = kit::galley(ui, text, font_size, weight, color, max_w);
    ui.painter().galley(
        pos2(span.1 - inset - g.size().x, row.center().y - g.size().y / 2.0),
        g,
        color,
    );
}
