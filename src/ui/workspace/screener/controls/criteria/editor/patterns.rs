//! Illustrations use only the detector's dimensionless examples. They have
//! no path back to price history, the chart or the scan results.
use super::*;
use local_charts_market_core::screener::{PATTERNS, candle_example};

pub(super) fn choose(ui: &mut Ui, rule: &mut Rule) {
    let which = usize::from(rule.period);
    let name = PATTERNS
        .get(which)
        .copied()
        .unwrap_or_else(|| tr!("Unavailable"));
    let field = choice_field(ui, "pattern", tr!("Pattern"), name);
    kit::fitted_menu(ui, &field, egui::RectAlign::BOTTOM_END, PATTERNS, |ui| {
        egui::ScrollArea::vertical()
            .max_height(kit::MENU_MAX_HEIGHT)
            .show(ui, |ui| {
                for (index, &item) in PATTERNS.iter().enumerate() {
                    let glyph = |p: &egui::Painter, slot: Rect, _: Color32| {
                        paint(p, slot.expand2(vec2(3., 2.)), index);
                    };
                    let row = kit::menu_row(
                        ui,
                        kit::MenuRow {
                            checked: index == which,
                            glyph: Some(&glyph),
                            ..kit::MenuRow::new(item)
                        },
                    );
                    if row.clicked() {
                        rule.period = index as u16;
                        ui.close();
                    } else if row.hovered() {
                        row.on_hover_ui(|ui| {
                            ui.label(tr!("Example"));
                            let (r, _) = ui.allocate_exact_size(vec2(100., 60.), Sense::hover());
                            paint(ui.painter(), r.shrink(3.), index);
                        });
                    }
                }
            });
    });

    let index = usize::from(rule.period);
    let Some(bars) = candle_example(index) else {
        return;
    };
    let row = strip(ui, 86.);
    line(ui, row);
    let plot = row.shrink2(vec2(2., 13.));
    let plot = plot.with_min_x(plot.right() - (plot.width() * 0.53).min(104.));
    let legend = row.with_max_x(plot.left() - 8.);
    let span = format!("{} × 1{}", bars.len(), rule.interval.suffix());
    ma::label(
        ui,
        legend.translate(vec2(0., -10.)),
        tr!("Example"),
        false,
        theme::text_secondary(),
        13.,
        kit::REGULAR,
    );
    ma::label(
        ui,
        legend.translate(vec2(0., 10.)),
        &span,
        false,
        theme::text_primary(),
        13.,
        kit::MEDIUM,
    );
    let spoken = format!("{} · {} · {span}", tr!("Example"), PATTERNS[index]);
    let region = ui.interact(row, ui.scope_id().with("pattern-example"), Sense::hover());
    crate::ui::accessibility::label_as(region, egui::Role::Image, spoken);
    paint(ui.painter(), plot, index);
}

fn paint(painter: &egui::Painter, plot: Rect, index: usize) {
    let Some(bars) = candle_example(index) else {
        return;
    };
    let Some(high) = bars.iter().map(|b| b[1]).max() else {
        return;
    };
    let Some(low) = bars.iter().map(|b| b[2]).min() else {
        return;
    };
    if high <= low || !plot.is_positive() {
        return;
    }
    let step = (plot.width() / bars.len() as f32).min(plot.height() * 0.44);
    let center = (bars.len() - 1) as f32 * 0.5;
    let y = |v: u8| plot.top() + plot.height() * f32::from(high - v) / f32::from(high - low);
    let painter = painter.with_clip_rect(plot);
    for (i, &[o, h, l, c]) in bars.iter().enumerate() {
        let ink = match c.cmp(&o) {
            std::cmp::Ordering::Greater => theme::up(),
            std::cmp::Ordering::Less => theme::down(),
            std::cmp::Ordering::Equal => theme::text_primary(),
        };
        let x = plot.center().x + step * (i as f32 - center);
        let width = (step * 0.58).clamp(1., 13.);
        let stroke = if plot.height() > 30. { 1.5 } else { 1. };
        painter.vline(x, y(h)..=y(l), Stroke::new(stroke, ink));
        let height = (y(o) - y(c)).abs().max(stroke * 1.5);
        let body = Rect::from_center_size(pos2(x, (y(c) + y(o)) * 0.5), vec2(width, height));
        painter.rect_filled(body, 0., ink);
    }
}
