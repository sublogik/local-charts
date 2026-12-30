//! Heat map, pinned quotes and list movers use the same observation as
//! the strip. Only the chart target is interactive, never a rank number.
use super::super::Quote;
use super::*;
use crate::model::{bottom_bar::Change, timezone::effective_offset_secs};
use egui::Color32;
use strip::{direction, ink, quote_change, quote_price, spark};

pub(in super::super) fn quick_symbol(kind: Kind, q: &Quote) -> Option<&str> {
    if !q.live() {
        return None; // Keep the status printed with a delayed or missing price.
    }
    let id = &q.instrument;
    match kind {
        Kind::Sectors => Some(sector(&id.symbol)),
        Kind::Quotes => id.source.index(&id.symbol)?.aliases.first().copied(),
        _ => None,
    }
}

fn sector(symbol: &str) -> &str {
    match symbol {
        "XLB" => tr!("Materials"),
        "XLC" => tr!("Communications"),
        "XLE" => tr!("Energy"),
        "XLF" => tr!("Finance"),
        "XLI" => tr!("Industrials"),
        "XLK" => tr!("Technology"),
        "XLP" => tr!("Staples"),
        "XLRE" => tr!("Real estate"),
        "XLU" => tr!("Utilities"),
        "XLV" => tr!("Health care"),
        "XLY" => tr!("Discretionary"),
        _ => symbol,
    }
}

pub(super) fn caption(ui: &Ui, area: Rect, text: &str, color: Color32) {
    let label = kit::galley(
        ui,
        text,
        kit::size::SUBHEADLINE,
        kit::MEDIUM,
        color,
        area.width().max(1.),
    );
    ui.painter().galley(
        pos2(area.left(), area.center().y - label.size().y / 2.),
        label,
        color,
    );
}

pub(super) fn figure(ui: &Ui, area: Rect, text: &str, color: Color32, right: bool) {
    if text.is_empty() {
        return;
    }
    let label = kit::galley(
        ui,
        text,
        kit::size::CALLOUT,
        kit::SEMIBOLD,
        color,
        f32::INFINITY,
    );
    // A sign or an exponent must never be cut off.
    if label.size().x <= area.width() {
        let x = if right {
            area.right() - label.size().x
        } else {
            area.left()
        };
        ui.painter()
            .galley(pos2(x, area.center().y - label.size().y / 2.), label, color);
    }
}

pub(super) fn band(rect: Rect, left: f32, right: f32, top: f32, bottom: f32) -> Rect {
    Rect::from_min_max(rect.min + vec2(left, top), rect.min + vec2(right, bottom))
}

fn target(ui: &Ui, rect: Rect, q: &Quote, label: &str) -> egui::Response {
    let i = &q.instrument;
    let title = format!(
        "{} · {} · {} · {} · {}",
        label,
        i.symbol,
        quote_price(q),
        quote_change(q, Change::Both),
        q.status()
    );
    let button = ui
        .interact(rect, ui.scope_id().with(("market", i)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    accessibility::label(button, &title).on_hover_text(title)
}

pub(in super::super) fn sectors(ui: &mut Ui, list: &[Quote]) -> Option<Action> {
    // The strip puts the weakest fund second. Restore market order here.
    let mut ordered = list.iter().collect::<Vec<_>>();
    ordered.sort_by(|a, b| {
        b.percent
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&a.percent.unwrap_or(f64::NEG_INFINITY))
    });
    let mut action = None;
    let minimum = if list.iter().any(|q| !q.live() && q.spark.len() > 1) {
        68.
    } else {
        54.
    };
    let row_height = ((ui.available_height() - 8.) / 3.).clamp(minimum, 76.);
    let width = ui.available_width();
    let mut start = 0;
    while start < ordered.len() {
        let n = if start == 0 && ordered.len() == 11 {
            3
        } else {
            4.min(ordered.len() - start)
        };
        let (row, _) = ui.allocate_exact_size(vec2(width, row_height), Sense::hover());
        let step = (width + 4.) / n as f32;
        for (j, &q) in ordered[start..start + n].iter().enumerate() {
            let rect = Rect::from_min_size(
                row.min + vec2(step * j as f32, 0.),
                vec2(step - 4., row_height),
            );
            let name = sector(&q.instrument.symbol);
            let response = target(ui, rect, q, name);
            if response.clicked() {
                action = Some(Action::OpenChart(q.instrument.clone()));
            }
            let change = q.percent.unwrap_or_default();
            let color = ink(direction(change));
            let strength = 0.055 + (change.abs().min(2.5) as f32 * 0.13);
            ui.painter().rect_filled(
                rect,
                4.,
                theme::with_alpha(color, strength + if response.hovered() { 0.10 } else { 0. }),
            );
            let r = rect.shrink2(vec2(6., 4.));
            let (w, h) = (r.width(), r.height());
            let title = kit::galley(
                ui,
                name,
                kit::size::SUBHEADLINE,
                kit::MEDIUM,
                theme::text_primary(),
                f32::INFINITY,
            );
            caption(
                ui,
                band(r, 0., w, 0., 14.),
                if title.size().x <= w {
                    name
                } else {
                    &q.instrument.symbol
                },
                theme::text_primary(),
            );
            let change = if q.percent.is_some() {
                quote_change(q, Change::Percent)
            } else {
                "—".into()
            };
            figure(
                ui,
                band(r, 0., w, 14., 31.),
                &change,
                theme::text_primary(),
                false,
            );
            let top = if !q.live() {
                let status = if q.delayed && q.last.is_some() {
                    tr!("Delayed").into()
                } else {
                    q.status()
                };
                caption(ui, band(r, 0., w, 31., 45.), &status, theme::text_primary());
                46.
            } else {
                33.
            };
            if h > top {
                // A light line on a dark tile (and vice versa) remains readable
                // even where the day's change gives the tile its strongest tint.
                spark(ui, band(r, 0., w, top, h), &q.spark, theme::ink(188));
            }
        }
        start += n;
    }
    action
}

fn coverage(ui: &mut Ui, b: &Block, data: &Snapshot) {
    let Some(stats) = data.lists_used.get(&b.id) else {
        return;
    };
    let mut pieces = Vec::new();
    if stats.scanned && stats.at.is_none() {
        pieces.push(tr!("Run the screener to see movers for a large list.").to_string());
    } else {
        if b.kind == Kind::Breadth {
            pieces.push(format!(
                "↑ {}   ↓ {}   = {}",
                stats.up, stats.down, stats.unchanged
            ));
        }
        if !stats.complete() {
            let n = stats.up + stats.down + stats.unchanged;
            pieces.push(format!("{} {n} / {}", tr!("Coverage"), stats.total));
        }
        if let Some(t) = stats.at {
            let label = if stats.scanned {
                tr!("Screener snapshot")
            } else {
                tr!("Oldest quote")
            };
            pieces.push(format!(
                "{label} {}",
                kit::time_text::date_time_text(t, effective_offset_secs(t))
            ));
        }
    }
    if !pieces.is_empty() {
        ui.label(kit::text(
            pieces.join(" · "),
            kit::size::SUBHEADLINE,
            kit::REGULAR,
            theme::text_secondary(),
        ));
    }
}

pub(super) fn quotes(ui: &mut Ui, b: &Block, data: &Snapshot) -> Option<Action> {
    let scan = data.tray_scans.get(&b.id);
    let list = scan
        .map(AsRef::as_ref)
        .or_else(|| data.quotes.get(&b.id).map(Vec::as_slice))
        .unwrap_or_default();
    coverage(ui, b, data);
    if list.is_empty() {
        ui.label(kit::text(
            tr!("No quote"),
            kit::size::CALLOUT,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        return None;
    }
    if b.kind == Kind::Sectors {
        return sectors(ui, list);
    }
    if b.kind != Kind::Quotes {
        return super::movers::watchlist(ui, list, scan.is_some());
    }
    ui.spacing_mut().item_spacing.y = 0.;
    let mut action = None;
    for q in list {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 54.), Sense::hover());
        if !ui.is_rect_visible(r) {
            continue;
        }
        let i = &q.instrument;
        let symbol = i.source.display_symbol(&i.symbol);
        let index = i.source.index(&i.symbol);
        let name = index.map_or(symbol.as_str(), |index| index.name);
        if market_row(ui, r, q, name) {
            action = Some(Action::OpenChart(i.clone()));
        }
        let color = ink(direction(q.percent.or(q.change).unwrap_or(0.)));
        let w = r.width();
        let top = if q.live() { 7. } else { 1. };
        let left = (w * 0.41).max(80.);
        let right = w - (w * 0.27).max(62.);
        let neutral = theme::text_secondary();
        let heading = kit::galley(
            ui,
            name,
            kit::size::SUBHEADLINE,
            kit::MEDIUM,
            neutral,
            f32::INFINITY,
        );
        let short = index
            .and_then(|index| index.aliases.first().copied())
            .unwrap_or(&symbol);
        caption(
            ui,
            band(r, 0., left, top, top + 17.),
            if heading.size().x <= left {
                name
            } else {
                short
            },
            neutral,
        );
        figure(
            ui,
            band(r, 0., left, top + 17., top + 36.),
            &quote_price(q),
            theme::text_primary(),
            false,
        );
        if right - left > 20. {
            spark(
                ui,
                band(r, left + 4., right - 4., top + 4., top + 32.),
                &q.spark,
                color,
            );
        }
        figure(
            ui,
            band(r, right, w, top, top + 17.),
            &quote_change(q, Change::Percent),
            color,
            true,
        );
        figure(
            ui,
            band(r, right, w, top + 17., top + 36.),
            &quote_change(q, Change::Price),
            color,
            true,
        );
        if !q.live() {
            caption(
                ui,
                band(r, 0., w, 37., 53.),
                &q.status(),
                kit::Tone::Warning.text(),
            );
        }
    }
    action
}

pub(super) fn market_row(ui: &Ui, r: Rect, q: &Quote, name: &str) -> bool {
    let response = target(ui, r, q, name);
    if response.hovered() {
        ui.painter().rect_filled(r, 4., theme::selected_tint(false));
    }
    ui.painter()
        .hline(r.x_range(), r.bottom(), Stroke::new(1., theme::separator()));
    response.clicked()
}
