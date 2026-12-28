//! The line above a chart of a layout, where the window has its header: the logo, the market's
//! name, the interval and the last bar's change, at the sizes the header has.

use super::super::capture::ChartCapture;
use super::styled;
use crate::model::labels;
use crate::ui::chart::brand_mark::ink_on;
use crate::ui::chart::canvas::{CanvasStyle, Fill, paint_background};
use crate::ui::chart::card::{ChartCard, SnapshotFrame};
use crate::ui::kit::{self, MEDIUM};
use eframe::egui::{Color32, Galley, Painter, Rect, pos2, vec2};
use std::sync::Arc;

/// The header's sizes, in points.
const LOGO: f32 = 20.0;
const NAME: f32 = 13.0;
const TEXT: f32 = 12.0;
const GAP: f32 = 6.0;
const PAD: f32 = 8.0;
/// One line of the header: a strip with room for two has the change under the name.
const LINE: f32 = 18.0;

/// Paints the title of `chart` in `strip`, `scale` times the header's size. What does not fit is
/// left out from the end; the name is cut last.
pub fn paint(painter: &Painter, strip: Rect, scale: f32, chart: &ChartCapture, card: &ChartCard) {
    let style = CanvasStyle::resolve(&card.appearance().canvas);
    let fill = styled::top_color(style.fill);
    let painter = painter.with_clip_rect(strip.intersect(painter.clip_rect()));
    paint_background(&painter, strip, Fill::Solid(fill));
    let Some(title) = card.snapshot_title(&chart.input(SnapshotFrame::default())) else {
        return;
    };
    if strip.height() < LINE * scale {
        return;
    }
    let (gap, end) = (GAP * scale, strip.right() - PAD * scale);
    let text = |words: &str, size: f32, weight: f32, color: Color32, room: f32| {
        kit::galley_on(&painter, words, size * scale, weight, color, room)
    };
    let put = |galley: Arc<Galley>, left: f32, middle: f32| {
        let size = galley.size();
        painter.galley(pos2(left, middle - size.y / 2.0), galley, Color32::WHITE);
        left + size.x + gap
    };
    let two_lines = strip.height() >= 2.0 * LINE * scale && !title.changes.is_empty();
    let middle = if two_lines {
        (strip.center().y - LINE * scale / 2.0).max(strip.top() + (LOGO / 2.0 + 2.0) * scale)
    } else {
        strip.center().y
    };
    let logo = Rect::from_center_size(
        pos2(strip.left() + (PAD + LOGO / 2.0) * scale, middle),
        vec2(LOGO, LOGO) * scale,
    );
    styled::paint_logo(&painter, logo, chart, &style);
    let start = logo.right() + gap;
    let ink = ink_on(fill);
    let mut names: Vec<_> = title
        .names
        .iter()
        .map(|name| text(name, NAME, MEDIUM, ink, f32::INFINITY))
        .collect();
    let name = names
        .iter()
        .position(|name| start + name.size().x <= end)
        .map(|index| names.swap_remove(index))
        .or_else(|| {
            let shortest = title.names.last()?;
            Some(text(shortest, NAME, MEDIUM, ink, (end - start).max(1.0)))
        });
    let Some(name) = name else {
        return;
    };
    let mut left = put(name, start, middle);
    let mut follow = |words: &[(String, Color32)]| {
        let fitting = words
            .iter()
            .map(|(words, color)| text(words, TEXT, MEDIUM, *color, f32::INFINITY))
            .find(|galley| left + galley.size().x <= end);
        if let Some(galley) = fitting {
            left = put(galley, left, middle);
        }
    };
    if let Some(delay) = title.delay {
        let warning = kit::Tone::Warning.text();
        follow(&[
            (labels::data_delay(delay), warning),
            (labels::delay_badge().to_owned(), warning),
        ]);
    }
    let contexts: Vec<_> = title
        .contexts
        .iter()
        .map(|context| (format!("· {context}"), style.text_color))
        .collect();
    follow(&contexts);
    if !two_lines {
        follow(&title.changes);
        return;
    }
    let change = title
        .changes
        .iter()
        .map(|(words, color)| text(words, TEXT, MEDIUM, *color, f32::INFINITY))
        .find(|galley| start + galley.size().x <= end);
    if let Some(change) = change {
        put(change, start, middle + LINE * scale);
    }
}
