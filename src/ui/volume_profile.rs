//! The picker and chart share the same price-aligned histogram and static levels.
use crate::model::chart::value_format::ValueFormat;
use crate::model::forecast::style::ProfileVolume;
use crate::model::forecast::volume_profile::{Levels, Profile};
use crate::model::indicators::{VisibleProfile, profile::LevelLine};
use crate::ui::chart::canvas::{self, LineStyle};
use eframe::egui::{Color32, FontId, Painter, Pos2, Rect, Stroke};

fn color([r, g, b, a]: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

fn appearance(line: LevelLine) -> LineStyle {
    LineStyle {
        dash: line.dash,
        stroke: Stroke::new(f32::from(line.width.clamp(1, 4)), color(line.color)),
    }
}

pub(in crate::ui) fn paint(
    painter: &Painter,
    plot: Rect,
    y_of: impl Fn(f64) -> f32,
    profile: &Profile,
    style: &VisibleProfile,
) {
    let painter = painter.with_clip_rect(plot.intersect(painter.clip_rect()));
    if style.histogram {
        histogram(&painter, plot, &y_of, profile, style);
    }
    for (_, value, line) in style.static_lines(profile) {
        let y = y_of(value);
        if line.visible && plot.y_range().contains(y) {
            canvas::horizontal(&painter, (plot.left(), plot.right()), y, appearance(line));
        }
    }
}

fn histogram(
    painter: &Painter,
    plot: Rect,
    y_of: impl Fn(f64) -> f32,
    profile: &Profile,
    style: &VisibleProfile,
) {
    let peak = match style.volume {
        ProfileVolume::Delta => profile
            .rows
            .iter()
            .map(|row| (row.up - row.down).abs())
            .fold(0., f64::max),
        _ => profile.peak(),
    };
    let width = plot.width() * f32::from(style.width.clamp(5, 100)) / 100.0;
    let (origin, direction) = if style.right {
        (plot.right(), -1.0)
    } else {
        (plot.left(), 1.0)
    };
    for (i, row) in profile.rows.iter().enumerate() {
        let (a, b) = (y_of(row.high), y_of(row.low));
        if !a.is_finite() || !b.is_finite() || row.total() <= 0. {
            continue;
        }
        let top = a.min(b);
        let bottom = (a.max(b) - 0.75).max(top + 0.75);
        if bottom < plot.top() || top > plot.bottom() {
            continue;
        }
        let area = (profile.value_area.0..=profile.value_area.1).contains(&i);
        let delta = row.up - row.down;
        let (up, down) = match style.volume {
            ProfileVolume::Total => (row.total(), 0.),
            ProfileVolume::UpDown => (row.up, row.down),
            ProfileVolume::Delta => (delta.max(0.), (-delta).max(0.)),
        };
        let mut x = origin;
        for (amount, positive) in [(up, true), (down, false)] {
            if amount <= 0. || peak <= 0. {
                continue;
            }
            let end = x + direction * width * (amount / peak) as f32;
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x.min(end), top), Pos2::new(x.max(end), bottom)),
                0.0,
                color(style.fill(positive, area)),
            );
            x = end;
        }
        if style.values && bottom - top >= 13. {
            let volume = |n| ValueFormat::Volume.text(Some(n));
            let text = match style.volume {
                ProfileVolume::Total => volume(row.total()),
                ProfileVolume::Delta => volume(delta),
                ProfileVolume::UpDown => format!("{} / {}", volume(up), volume(down)),
            };
            let galley =
                painter.layout_no_wrap(text, FontId::proportional(10.5), color(style.text_color));
            if galley.size().x + 8. <= width && galley.size().y <= bottom - top {
                let label_x = if style.right {
                    origin - galley.size().x - 4.
                } else {
                    origin + 4.
                };
                painter.galley(
                    Pos2::new(label_x, (top + bottom - galley.size().y) * 0.5),
                    galley,
                    Color32::WHITE,
                );
            }
        }
    }
}

/// Each change takes effect at its candle. Use steps so no interpolated intermediate
/// price looks like a traded volume level.
pub(in crate::ui) fn developing(
    painter: &Painter,
    plot: Rect,
    x_for: impl Fn(usize) -> f32,
    y_of: impl Fn(f64) -> f32,
    points: &[Levels],
    style: &VisibleProfile,
) {
    if points.len() < 2 {
        return;
    }
    let painter = painter.with_clip_rect(plot.intersect(painter.clip_rect()));
    let trace = |line: LevelLine, value: fn(&Levels) -> f64| {
        if !line.visible {
            return;
        }
        let line = appearance(line);
        let at = |p: &Levels| Pos2::new(x_for(p.index), y_of(value(p)));
        let mut first = at(&points[0]);
        for point in &points[1..] {
            let next = at(point);
            if first.y == next.y {
                continue;
            }
            let bend = Pos2::new(next.x, first.y);
            canvas::stroke_segment(&painter, first, bend, line);
            canvas::stroke_segment(&painter, bend, next, line);
            first = next;
        }
        let last = at(points.last().unwrap());
        if first != last {
            canvas::stroke_segment(&painter, first, last, line);
        }
    };
    trace(style.developing_poc, |p| p.poc);
    trace(style.developing_va, |p| p.high);
    trace(style.developing_va, |p| p.low);
}
