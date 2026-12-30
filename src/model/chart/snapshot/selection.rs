//! The rectangle the user drags over a chart to say which portion to capture (Select portion).
//!
//! Everything is in points, in the coordinates of the area the drag may cover, so a HiDPI screen
//! changes nothing here: pixels appear only when the composition is fitted to an image.

use eframe::egui::{Pos2, Rect};

/// The shortest side, in points, of a selection that counts. A smaller one is a click or a slip
/// of the hand, and the selection is cancelled.
pub const MIN_SIDE: f32 = 24.0;

/// The rectangle between the press and the pointer, dragged in any direction and kept inside
/// `area`: what is drawn while the drag is under way, however small. A corner that is not a
/// number counts as the area's top-left.
pub fn dragged(from: Pos2, to: Pos2, area: Rect) -> Rect {
    let inside = |point: Pos2| {
        if point.x.is_finite() && point.y.is_finite() {
            point.clamp(area.min, area.max)
        } else {
            area.min
        }
    };
    Rect::from_two_pos(inside(from), inside(to))
}

/// The selection the release makes: [`dragged`], unless it is under [`MIN_SIDE`] on a side (or
/// `area` is empty), which cancels it.
pub fn released(from: Pos2, to: Pos2, area: Rect) -> Option<Rect> {
    if !area.is_positive() {
        return None;
    }
    let rect = dragged(from, to, area);
    (rect.width() >= MIN_SIDE && rect.height() >= MIN_SIDE).then_some(rect)
}

/// One of the eight resize handles, or the interior for moving the whole selection.
/// The axes say which end moves (-1 for the leading edge, +1 for the trailing edge).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grip(i8, i8);

impl Grip {
    pub const HANDLES: [Self; 8] = [
        Self(-1, -1),
        Self(0, -1),
        Self(1, -1),
        Self(1, 0),
        Self(1, 1),
        Self(0, 1),
        Self(-1, 1),
        Self(-1, 0),
    ];
    pub const MOVE: Self = Self(0, 0);

    pub fn at(self, rect: Rect) -> Pos2 {
        rect.center() + rect.size() * eframe::egui::vec2(self.0 as f32, self.1 as f32) * 0.5
    }

    pub fn hit(rect: Rect, point: Pos2) -> Option<Self> {
        Self::HANDLES
            .into_iter()
            .find(|grip| grip.at(rect).distance(point) <= 7.)
            .or_else(|| rect.contains(point).then_some(Self::MOVE))
    }

    /// Adjust relative to the original press, even after overshooting an edge and returning.
    pub fn adjust(self, rect: Rect, delta: eframe::egui::Vec2, area: Rect) -> Rect {
        if !delta.is_finite() || !area.contains_rect(rect) {
            return rect;
        }
        if self == Self::MOVE {
            return rect.translate(delta.max(area.min - rect.min).min(area.max - rect.max));
        }
        let mut changed = rect;
        if self.0 < 0 {
            changed.min.x = (rect.min.x + delta.x).clamp(area.min.x, rect.max.x - MIN_SIDE);
        }
        if self.0 > 0 {
            changed.max.x = (rect.max.x + delta.x).clamp(rect.min.x + MIN_SIDE, area.max.x);
        }
        if self.1 < 0 {
            changed.min.y = (rect.min.y + delta.y).clamp(area.min.y, rect.max.y - MIN_SIDE);
        }
        if self.1 > 0 {
            changed.max.y = (rect.max.y + delta.y).clamp(rect.min.y + MIN_SIDE, area.max.y);
        }
        changed
    }
    pub fn axes(self) -> (i8, i8) {
        (self.0, self.1)
    }
}
