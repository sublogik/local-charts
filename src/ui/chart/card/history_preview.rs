//! A quiet, noninteractive placeholder while IBKR answers. No price axis,
//! crosshair, trade buttons, or live values are derived from a preview.
use super::ChartCard;
use crate::i18n::tr;
use crate::service::ibkr::preview::Picture;
use crate::ui::{kit, theme};
use eframe::egui::{Color32, FontId, Painter, Rect, Stroke, pos2, vec2};

impl ChartCard {
    pub(super) fn paint_history_preview(
        &self,
        painter: &Painter,
        plot: Rect,
        updating: bool,
    ) -> bool {
        if self.replay_end.is_some()
            || self.series_cutoff.is_some()
            || self.preview
            || self.adjusted_history.is_some()
        {
            return false;
        }
        let Some(picture) = self.opening_preview.as_ref().and_then(|p| p.picture()) else {
            return false;
        };
        paint(self, painter, self.below_header(plot), picture, updating)
    }
}

fn paint(
    chart: &ChartCard,
    painter: &Painter,
    plot: Rect,
    picture: &Picture,
    updating: bool,
) -> bool {
    let area = plot.shrink2(vec2(12., 10.));
    if area.width() < 110. || area.height() < 68. {
        return false;
    }
    let painter = painter.with_clip_rect(plot.intersect(painter.clip_rect()));
    let age = kit::time_text::relative_time(crate::clock::now_ms(), picture.saved_ms);
    let fg = theme::text_secondary();
    let label = painter.layout(
        if updating {
            tr!("Saved preview · {age} · Updating…", age = age)
        } else {
            tr!("Preview: {message}", message = age)
        },
        FontId::proportional(12.),
        fg,
        area.width(),
    );
    let top = area.top() + 6.;
    let bottom = area.bottom() - label.size().y - 16.;
    if bottom < top + 32. {
        return false;
    }
    let count = chart
        .visible_candles()
        .clamp(2, (area.width() / 2.).floor() as usize)
        .min(picture.rows.len());
    if count < 2 {
        return false;
    }
    let bars = &picture.rows[picture.rows.len() - count..];
    let (min, max) = bars
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), (_, row)| {
            (lo.min(row[2]), hi.max(row[1]))
        });
    let span = max - min;
    if !span.is_finite() || span <= 0. {
        return false;
    }
    let y = |v: f64| bottom - ((v - min) / span) as f32 * (bottom - top);
    let step = area.width() / count as f32;
    let body = (step * 0.7).clamp(1., 12.);
    let tint = |custom: Option<[u8; 3]>, fallback: fn() -> Color32| {
        let color = custom.map_or_else(fallback, |[r, g, b]| Color32::from_rgb(r, g, b));
        theme::with_alpha(color, 0.52)
    };
    let up = tint(chart.appearance.bullish, theme::up);
    let down = tint(chart.appearance.bearish, theme::down);
    for (index, &(_, [open, high, low, close])) in bars.iter().enumerate() {
        let x = area.left() + (index as f32 + 0.5) * step;
        let color = if close >= open { up } else { down };
        painter.line_segment([pos2(x, y(high)), pos2(x, y(low))], Stroke::new(1., color));
        let body_rect = Rect::from_center_size(
            pos2(x, (y(close) + y(open)) * 0.5),
            vec2(body, (y(close) - y(open)).abs().max(1.)),
        );
        painter.rect_filled(body_rect, 0., color);
    }
    painter.galley(pos2(area.left(), area.bottom() - label.size().y), label, fg);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::{Screen, gallery_dir};

    #[test]
    #[ignore = "off-screen loading preview with synthetic history"]
    fn gallery_of_ibkr_previews() {
        if gallery_dir().is_none() {
            return;
        }
        let picture = Picture::sample();
        for (name, width, height) in [
            ("ibkr-loading", 492., 248.),
            ("ibkr-loading-small", 264., 154.),
        ] {
            let mut screen = Screen::new(vec2(width, height));
            let mut card = ChartCard::default();
            card.set_visible_candles(80);
            let mut last = None;
            for _ in 0..3 {
                last = Some(screen.run(vec![], |ui| {
                    let rect = ui.max_rect();
                    ui.painter().rect_filled(rect, 0., theme::chart_surface());
                    assert!(paint(&card, ui.painter(), rect, &picture, true));
                }));
            }
            screen.save(name, last.unwrap());
        }
    }
}
