//! Sortable contract chain table for `PanelKind::Futures`.
//!
//! Width-adaptive from Tier S (`Contract | DTE | Last | Spr`) to Tier M/L (full Tenor, Contract,
//! Expiry, DTE/Roll, Last, Chg %, Spread vs M1, Annualized Roll %, Basis tag, Volume). Clicking a
//! row opens that contract in the linked chart; right-clicking opens a `kit::fitted_context_menu`.

use super::{FuturesEvent, FuturesTier};
use crate::i18n::tr;
use crate::model::panel::futures::{
    FuturesContractRow, FuturesCurveSnapshot, FuturesSettings, FuturesSortColumn, SortDir,
    format_signed_pct, format_signed_spread,
};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::panel::depth::size_text;
use crate::ui::theme;
use eframe::egui::{self, Align2, Color32, Rect, Sense, Stroke, Ui, pos2, vec2};
use local_charts_market_core::market::futures::CloseBasis;

const HEADER_HEIGHT: f32 = 24.0;
const ROW_HEIGHT: f32 = 26.0;
const PAD: f32 = 10.0;
const FONT: f32 = 12.0;

pub(super) fn show(
    ui: &mut Ui,
    settings: &mut FuturesSettings,
    snapshot: &FuturesCurveSnapshot,
    _outer_tier: FuturesTier,
    hovered_tenor: Option<usize>,
    chart_targets: &[(u64, String)],
    events: &mut Vec<FuturesEvent>,
) {
    let width = ui.available_width().max(180.0);
    // Derive column density from the table's OWN available width so side-by-side splits never overflow.
    let table_tier = TableTier::of(width);
    let cols = TableCols::new(width, table_tier);
    if paint_header(ui, width, &cols, settings, table_tier) {
        events.push(FuturesEvent::SettingsChanged);
    }

    let order = snapshot.sorted_indices(settings.sort_col, settings.sort_dir);
    egui::ScrollArea::vertical()
        .id_salt(("futures-contract-table", snapshot.spec.root))
        .auto_shrink([false, false])
        .show_rows(ui, ROW_HEIGHT, order.len(), |ui, range| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for pos in range {
                let row = &snapshot.contracts[order[pos]];
                let curve_hovered = hovered_tenor == Some(row.tenor_index);
                draw_row(
                    ui,
                    snapshot,
                    row,
                    &cols,
                    table_tier,
                    curve_hovered,
                    chart_targets,
                    events,
                );
            }
        });
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TableTier {
    /// `< 460 pt`: 4 compact columns (`Contract | DTE | Last | Spr`).
    Small,
    /// `460..570 pt`: 7 columns (`Contract | Expiry | DTE | Last | Chg % | vs M1 | Roll %`).
    Medium,
    /// `>= 570 pt`: all 9 institutional columns (`+ Basis | Vol`).
    Large,
}

impl TableTier {
    fn of(width: f32) -> Self {
        if width < 460.0 {
            Self::Small
        } else if width < 570.0 {
            Self::Medium
        } else {
            Self::Large
        }
    }
}

struct TableCols {
    contract: (f32, f32),
    expiry: Option<(f32, f32)>,
    dte: (f32, f32),
    price: (f32, f32),
    chg: Option<(f32, f32)>,
    spread: (f32, f32),
    roll: Option<(f32, f32)>,
    basis: Option<(f32, f32)>,
    volume: Option<(f32, f32)>,
}

impl TableCols {
    fn new(width: f32, tier: TableTier) -> Self {
        let inner = (width - 2.0 * PAD).max(160.0);
        let mut x = PAD;
        let mut take = |w: f32| {
            let r = (x, x + w);
            x += w;
            r
        };
        match tier {
            TableTier::Small => {
                let contract_w = inner * 0.34;
                let dte_w = inner * 0.16;
                let price_w = inner * 0.27;
                let spread_w = (inner - contract_w - dte_w - price_w).max(0.0);
                Self {
                    contract: take(contract_w),
                    expiry: None,
                    dte: take(dte_w),
                    price: take(price_w),
                    chg: None,
                    spread: take(spread_w),
                    roll: None,
                    basis: None,
                    volume: None,
                }
            }
            TableTier::Medium => {
                let contract_w = inner * 0.205;
                let expiry_w = inner * 0.18;
                let dte_w = inner * 0.10;
                let price_w = inner * 0.15;
                let chg_w = inner * 0.12;
                let spread_w = inner * 0.125;
                let roll_w = (inner - contract_w - expiry_w - dte_w - price_w - chg_w - spread_w).max(0.0);
                Self {
                    contract: take(contract_w),
                    expiry: Some(take(expiry_w)),
                    dte: take(dte_w),
                    price: take(price_w),
                    chg: Some(take(chg_w)),
                    spread: take(spread_w),
                    roll: Some(take(roll_w)),
                    basis: None,
                    volume: None,
                }
            }
            TableTier::Large => {
                let contract_w = inner * 0.16;
                let expiry_w = inner * 0.145;
                let dte_w = inner * 0.08;
                let price_w = inner * 0.12;
                let chg_w = inner * 0.10;
                let spread_w = inner * 0.10;
                let roll_w = inner * 0.10;
                let basis_w = inner * 0.11;
                let vol_w = (inner
                    - contract_w
                    - expiry_w
                    - dte_w
                    - price_w
                    - chg_w
                    - spread_w
                    - roll_w
                    - basis_w)
                    .max(0.0);
                Self {
                    contract: take(contract_w),
                    expiry: Some(take(expiry_w)),
                    dte: take(dte_w),
                    price: take(price_w),
                    chg: Some(take(chg_w)),
                    spread: take(spread_w),
                    roll: Some(take(roll_w)),
                    basis: Some(take(basis_w)),
                    volume: Some(take(vol_w)),
                }
            }
        }
    }
}

fn paint_header(
    ui: &mut Ui,
    width: f32,
    cols: &TableCols,
    settings: &mut FuturesSettings,
    tier: TableTier,
) -> bool {
    let mut changed = false;
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEADER_HEIGHT), Sense::hover());
    let painter = ui.painter();
    let y = rect.center().y;

    let mut col_btn = |id_salt: &str,
                       label: &str,
                       range: (f32, f32),
                       align: Align2,
                       sort: Option<FuturesSortColumn>,
                       show_arrow: bool| {
        let cell = Rect::from_min_max(
            pos2(rect.left() + range.0, rect.top()),
            pos2(rect.left() + range.1, rect.bottom()),
        );
        let active = sort.is_some_and(|s| settings.sort_col == s);
        let text = if active && show_arrow {
            let arrow = match settings.sort_dir {
                SortDir::Asc => "▲",
                SortDir::Desc => "▼",
            };
            format!("{label} {arrow}")
        } else {
            label.to_owned()
        };
        let color = if active && show_arrow {
            theme::text_primary()
        } else {
            theme::text_tertiary()
        };
        let x = match align {
            Align2::RIGHT_CENTER => cell.right() - 4.0,
            Align2::CENTER_CENTER => cell.center().x,
            _ => cell.left(),
        };
        let g = kit::galley_fitted(ui, &text, size::CAPTION, REGULAR, color, (cell.width() - 4.0).max(16.0));
        let left = match align {
            Align2::RIGHT_CENTER => x - g.size().x,
            Align2::CENTER_CENTER => x - g.size().x * 0.5,
            _ => x,
        };
        painter.galley(pos2(left, y - g.size().y * 0.5), g, Color32::PLACEHOLDER);

        if let Some(col_key) = sort {
            let resp = ui.interact(cell, ui.scope_id().with(("fut-sort", id_salt)), Sense::click());
            if resp.clicked() {
                if settings.sort_col == col_key {
                    settings.sort_dir = settings.sort_dir.flip();
                } else {
                    settings.sort_col = col_key;
                    settings.sort_dir = SortDir::Asc;
                }
                changed = true;
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }
    };

    col_btn(
        "contract",
        tr!("Contract"),
        cols.contract,
        Align2::LEFT_CENTER,
        Some(FuturesSortColumn::Expiry),
        cols.expiry.is_none(),
    );
    if let Some(exp) = cols.expiry {
        col_btn("expiry", tr!("Expiry"), exp, Align2::LEFT_CENTER, Some(FuturesSortColumn::Expiry), true);
    }
    col_btn("dte", tr!("DTE"), cols.dte, Align2::RIGHT_CENTER, Some(FuturesSortColumn::DaysToExpiry), true);
    col_btn("price", tr!("Last"), cols.price, Align2::RIGHT_CENTER, Some(FuturesSortColumn::Price), true);
    if let Some(chg) = cols.chg {
        col_btn("chg", tr!("Chg %"), chg, Align2::RIGHT_CENTER, Some(FuturesSortColumn::ChangePct), true);
    }
    col_btn(
        "spread",
        if tier == TableTier::Small { tr!("Spr") } else { tr!("vs M1") },
        cols.spread,
        Align2::RIGHT_CENTER,
        Some(FuturesSortColumn::SpreadVsFront),
        true,
    );
    if let Some(roll) = cols.roll {
        col_btn("roll", tr!("Roll %"), roll, Align2::RIGHT_CENTER, None, false);
    }
    if let Some(basis) = cols.basis {
        col_btn("basis", tr!("Basis"), basis, Align2::RIGHT_CENTER, None, false);
    }
    if let Some(vol) = cols.volume {
        col_btn("vol", tr!("Vol"), vol, Align2::RIGHT_CENTER, Some(FuturesSortColumn::Volume), true);
    }

    painter.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, theme::separator()),
    );
    changed
}

#[allow(clippy::too_many_arguments)]
fn draw_row(
    ui: &mut Ui,
    snapshot: &FuturesCurveSnapshot,
    row: &FuturesContractRow,
    cols: &TableCols,
    tier: TableTier,
    curve_hovered: bool,
    chart_targets: &[(u64, String)],
    events: &mut Vec<FuturesEvent>,
) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    if !ui.is_rect_visible(rect) {
        return;
    }

    if response.hovered() || curve_hovered {
        ui.painter().rect_filled(rect, 0.0, kit::primary(0.06));
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    let y = rect.center().y;
    let put = |text: &str, x: f32, align: Align2, color: Color32, weight: f32, max_w: f32| {
        let g = kit::galley(ui, text, FONT, weight, color, max_w.max(20.0));
        let left = match align {
            Align2::RIGHT_CENTER => rect.left() + x - g.size().x,
            Align2::CENTER_CENTER => rect.left() + x - g.size().x * 0.5,
            _ => rect.left() + x,
        };
        ui.painter()
            .galley(pos2(left, y - g.size().y * 0.5), g, Color32::PLACEHOLDER);
    };

    // Contract column: `M1 ESH27` (+ subtle Front tag on wider tiers)
    let contract_w = cols.contract.1 - cols.contract.0 - 4.0;
    let contract_label = if tier == TableTier::Small {
        format!("{} {}", row.tenor_label, row.local_symbol)
    } else {
        format!("{} · {}", row.tenor_label, row.local_symbol)
    };
    put(
        &contract_label,
        cols.contract.0,
        Align2::LEFT_CENTER,
        theme::text_primary(),
        if row.is_front { SEMIBOLD } else { MEDIUM },
        contract_w,
    );

    if let Some(exp) = cols.expiry {
        let exp_s = format!(
            "{:04}-{:02}-{:02}",
            row.expiry.year(),
            row.expiry.month(),
            row.expiry.day()
        );
        put(
            &exp_s,
            exp.0,
            Align2::LEFT_CENTER,
            theme::text_secondary(),
            REGULAR,
            exp.1 - exp.0 - 4.0,
        );
    }

    let dte_color = if row.roll_soon {
        kit::ORANGE
    } else {
        theme::text_secondary()
    };
    let dte_s = if row.roll_soon {
        tr!("{dte}d!", dte = row.days_to_expiry)
    } else {
        tr!("{dte}d", dte = row.days_to_expiry)
    };
    put(
        &dte_s,
        cols.dte.1 - 4.0,
        Align2::RIGHT_CENTER,
        dte_color,
        if row.roll_soon { SEMIBOLD } else { REGULAR },
        cols.dte.1 - cols.dte.0,
    );

    let px_s = row
        .last_price
        .map(|p| snapshot.spec.format_price(p))
        .unwrap_or_else(|| "—".to_owned());
    put(
        &px_s,
        cols.price.1 - 4.0,
        Align2::RIGHT_CENTER,
        if row.last_price.is_some() {
            theme::text_primary()
        } else {
            theme::text_tertiary()
        },
        if row.is_front { SEMIBOLD } else { REGULAR },
        cols.price.1 - cols.price.0,
    );

    if let Some(chg) = cols.chg {
        let chg_color = match row.change_pct {
            Some(v) if v > 0.0 => theme::up(),
            Some(v) if v < 0.0 => theme::down(),
            _ => theme::text_tertiary(),
        };
        put(
            &format_signed_pct(row.change_pct),
            chg.1 - 4.0,
            Align2::RIGHT_CENTER,
            chg_color,
            REGULAR,
            chg.1 - chg.0,
        );
    }

    let (spr_s, spr_color) = if row.is_front {
        (tr!("Front").to_owned(), theme::text_tertiary())
    } else if let Some(s) = row.spread_vs_front {
        let c = if s > 0.0 {
            theme::text_secondary()
        } else if s < 0.0 {
            theme::up()
        } else {
            theme::text_tertiary()
        };
        (format_signed_spread(s, snapshot.spec.decimals), c)
    } else {
        ("—".to_owned(), theme::text_tertiary())
    };
    put(
        &spr_s,
        cols.spread.1 - 4.0,
        Align2::RIGHT_CENTER,
        spr_color,
        REGULAR,
        cols.spread.1 - cols.spread.0,
    );

    if let Some(roll) = cols.roll {
        let roll_color = match row.annualized_vs_front_pct {
            Some(v) if v > 0.0 => theme::up(),
            Some(v) if v < 0.0 => theme::down(),
            _ => theme::text_tertiary(),
        };
        put(
            &format_signed_pct(row.annualized_vs_front_pct),
            roll.1 - 4.0,
            Align2::RIGHT_CENTER,
            roll_color,
            REGULAR,
            roll.1 - roll.0,
        );
    }

    if let Some(basis) = cols.basis {
        let tag = match row.price_basis {
            CloseBasis::Settlement => tr!("Settle"),
            CloseBasis::LastTrade => tr!("Last"),
        };
        kit::paint_status_badge(ui, rect.left() + basis.1 - 3.0, y, tag, Tone::Neutral);
    }

    if let Some(vol) = cols.volume {
        let vol_s = row
            .volume
            .map(size_text)
            .unwrap_or_else(|| "—".to_owned());
        put(
            &vol_s,
            vol.1 - 4.0,
            Align2::RIGHT_CENTER,
            theme::text_secondary(),
            REGULAR,
            vol.1 - vol.0,
        );
    }

    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, theme::with_alpha(theme::separator(), 0.4)),
    );

    let contract_name = format!("{} ({})", row.local_symbol, row.month_label);
    if response.clicked() {
        events.push(FuturesEvent::OpenContract {
            symbol: row.yahoo_symbol.clone(),
            name: contract_name.clone(),
        });
    }

    // Context menu via kit::fitted_context_menu
    let open_lbl = tr!("Open in chart").to_owned();
    let new_tab_lbl = tr!("Open in new tab").to_owned();
    let cont_lbl = tr!(
        "Open continuous ({symbol})",
        symbol = snapshot.spec.yahoo_continuous
    );
    let wl_lbl = tr!("Add to watchlist").to_owned();
    let mut menu_rows: Vec<(&str, Option<&str>)> = vec![
        (&open_lbl, None),
        (&new_tab_lbl, None),
        (&cont_lbl, None),
        (&wl_lbl, None),
    ];
    for (_, lbl) in chart_targets {
        menu_rows.push((lbl.as_str(), None));
    }
    kit::fitted_context_menu(ui, &response, &menu_rows, |ui| {
        if kit::menu_item(ui, Icon::ChartLine, &open_lbl, true, false) {
            events.push(FuturesEvent::OpenContract {
                symbol: row.yahoo_symbol.clone(),
                name: contract_name.clone(),
            });
            ui.close();
        }
        if !chart_targets.is_empty() {
            kit::menu_separator(ui);
            for (chart_id, lbl) in chart_targets {
                if kit::menu_item(ui, Icon::ChartLine, lbl, true, false) {
                    events.push(FuturesEvent::OpenContractInChart {
                        chart_id: *chart_id,
                        symbol: row.yahoo_symbol.clone(),
                        name: contract_name.clone(),
                    });
                    ui.close();
                }
            }
        }
        kit::menu_separator(ui);
        if kit::menu_item(ui, Icon::ArrowUpRightSquare, &new_tab_lbl, true, false) {
            events.push(FuturesEvent::OpenContractInNewTab {
                symbol: row.yahoo_symbol.clone(),
                name: contract_name.clone(),
            });
            ui.close();
        }
        if kit::menu_item(ui, Icon::LineWithMarkers, &cont_lbl, true, false) {
            events.push(FuturesEvent::OpenContinuous {
                symbol: snapshot.spec.yahoo_continuous.to_owned(),
                name: format!("{} · {}", snapshot.spec.root, snapshot.spec.name),
            });
            ui.close();
        }
        if kit::menu_item(ui, Icon::WatchlistAdd, &wl_lbl, true, false) {
            events.push(FuturesEvent::AddToWatchlist {
                symbol: row.yahoo_symbol.clone(),
                name: contract_name.clone(),
            });
            ui.close();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn futures_table_columns_never_overflow_across_all_widths_and_side_by_side_splits() {
        for width in [320.0, 420.0, 454.0, 460.0, 491.0, 500.0, 570.0, 580.0, 640.0, 780.0, 920.0] {
            let tier = TableTier::of(width);
            let cols = TableCols::new(width, tier);
            let rightmost = cols
                .volume
                .or(cols.roll)
                .unwrap_or(cols.spread)
                .1;
            let limit = width - PAD + 0.05;
            assert!(
                cols.contract.0 >= PAD - 0.05,
                "width {width} ({tier:?}): left overflow {}",
                cols.contract.0
            );
            assert!(
                rightmost <= limit,
                "width {width} ({tier:?}): right overflow {rightmost} > {limit}"
            );
        }
    }
}
