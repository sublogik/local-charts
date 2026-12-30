//! Scroll changes are applied at the end of an egui pass. Credit only the
//! viewport that was painted, never the offset requested for the next pass.
use super::*;
use egui::{Rect, Vec2};

#[derive(Default)]
pub(super) struct Progress {
    layout: Vec2,
    read: Vec<(f32, f32)>,
    jump: Option<f32>,
    max_offset: f32,
}

impl Progress {
    pub fn rewind(&mut self) {
        self.read.clear();
        self.jump = Some(0.);
    }

    pub fn scroll(&mut self, scroll: egui::ScrollArea) -> egui::ScrollArea {
        if let Some(offset) = self.jump.take() {
            scroll.vertical_scroll_offset(offset)
        } else {
            scroll
        }
    }

    pub fn record(&mut self, painted: Rect, content: Vec2) -> bool {
        self.max_offset = (content.y - painted.height()).max(0.);
        let layout = egui::vec2(painted.width(), content.y).round();
        if layout != self.layout {
            self.layout = layout;
            self.read.clear();
        }
        // The scrollbar can jump several pages in one event, then come back.
        let top = painted.top().max(0.);
        let bottom = painted.bottom().min(content.y);
        if top >= bottom || !painted.is_finite() {
            return false;
        }
        let mut a = top;
        let mut b = bottom;
        self.read.retain(|&(l, r)| {
            if l > b + 1. || r + 1. < a {
                true
            } else {
                a = a.min(l);
                b = b.max(r);
                false
            }
        });
        if self.read.len() >= 64 {
            self.read.clear();
        }
        self.read.push((a, b));
        a <= 1. && b + 1. >= content.y
    }

    pub fn help(&mut self, ui: &mut Ui) {
        if button(
            ui,
            tr!("Read the full review to continue."),
            ui.available_width(),
            None,
            true,
        )
        .clicked()
        {
            let last = self.read.iter().find(|r| r.0 <= 1.).map_or(0., |r| r.1);
            self.jump = Some((last - 24.).clamp(0., self.max_offset));
        }
    }
}

/// The bar already uses the next offset by the time the scroll area closes.
/// Both the fade and reading credit must use the page actually painted. Keep
/// the obscured lines out of the progress intervals, even on a tiny screen.
fn page(mut painted: Rect, content: Vec2) -> (Rect, f32, kit::scroll::Beyond) {
    let beyond = kit::scroll::Beyond::of(painted.top(), content.y, painted.height());
    let fade = (painted.height() / 10.).min(12.);
    if beyond.above {
        painted.min.y += fade;
    }
    if beyond.below {
        painted.max.y -= fade;
    }
    (painted, fade, beyond)
}

pub(super) fn readable(ui: &Ui, area: &egui::scroll_area::ScrollAreaOutput<Rect>) -> Rect {
    let (visible, fade, beyond) = page(area.inner, area.content_size);
    let rect = area.inner_rect;
    let mut band = rect;
    if beyond.above {
        band.max.y = rect.top() + 2. * fade;
        kit::scroll::fade_edges(
            ui.painter(),
            band,
            theme::floating(),
            kit::scroll::Beyond {
                above: true,
                below: false,
            },
        );
    }
    if beyond.below {
        band = rect;
        band.min.y = rect.bottom() - 2. * fade;
        kit::scroll::fade_edges(
            ui.painter(),
            band,
            theme::floating(),
            kit::scroll::Beyond {
                above: false,
                below: true,
            },
        );
    }
    visible
}

#[test]
fn paging_past_obscured_lines_leaves_a_gap_until_they_have_been_seen() {
    let mut progress = Progress::default();
    let content = egui::vec2(250., 400.);
    let see = |offset| {
        page(
            Rect::from_min_size(egui::pos2(0., offset), egui::vec2(250., 200.)),
            content,
        )
        .0
    };
    let top = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(250., 200.));
    let bottom = top.translate(egui::vec2(0., 200.));
    for (a, b) in [(top, see(200.)), (see(0.), bottom)] {
        let mut half = Progress::default();
        assert!(!half.record(a, content));
        assert!(!half.record(b, content));
    }
    assert!(!progress.record(see(0.), content));
    assert!(!progress.record(see(200.), content));
    assert!(progress.record(see(100.), content));
    // A reflow may have moved an instruction into a new, unread page.
    assert!(!progress.record(see(0.), egui::vec2(250., 600.)));
}
