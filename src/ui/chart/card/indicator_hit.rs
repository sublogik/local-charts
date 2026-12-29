//! How near a source is to a point. Its lines and marks are painted once more, by the chart's
//! own painters, into a painter that shows nothing, and the shapes left there are measured: what
//! can be hit is what is seen. Fills are not targets, as on TradingView.

use crate::ui::drawing::geometry as geo;
use eframe::egui::epaint::{ColorMode, PathStroke};
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke};

/// How far (px) from a line still counts.
const LINE_REACH: f32 = 5.0;
/// The same for a filled mark, which is a target as it is.
const SOLID_REACH: f32 = 2.0;
/// What a filled mark or a candle gives away to a line: a line this near is what the pointer
/// means, even where a candle covers it. Without it an average behind dense candles could not be
/// clicked.
const SOLID_PENALTY: f32 = 2.0;

/// What of a source's shapes can be hit, and how near the pointer has to come.
#[derive(Clone, Copy)]
pub(super) struct Targets {
    /// Whether the meshes painted count: a script's histogram and columns are meshes, and so are
    /// the tints inside Bollinger's bands and under an area chart, which are not targets.
    meshes: bool,
    reach: f32,
    solid_reach: f32,
    /// Everything counts as a filled mark, thin lines too.
    solid: bool,
}

impl Targets {
    /// An indicator's thin lines, which are given room.
    pub const LINES: Self = Self {
        meshes: false,
        reach: LINE_REACH,
        solid_reach: SOLID_REACH,
        solid: false,
    };
    /// The same where meshes are marks.
    pub const LINES_AND_MESHES: Self = Self {
        meshes: true,
        ..Self::LINES
    };
    /// The candles: only what they paint, or they would take every line that runs beside them.
    pub const SERIES: Self = Self {
        meshes: false,
        reach: 1.0,
        solid_reach: 0.5,
        solid: true,
    };
}

/// How a source was hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Hit {
    /// How far (px) past the edge of what is painted the point lies; 0 on it.
    distance: f32,
    /// A filled mark or a candle, not a line.
    solid: bool,
}

impl Hit {
    /// The lower, the more likely it is what the pointer means.
    pub fn score(self) -> f32 {
        self.distance + if self.solid { SOLID_PENALTY } else { 0.0 }
    }

    fn nearer(self, other: Self) -> Self {
        if other.score() < self.score() {
            other
        } else {
            self
        }
    }
}

/// The nearest to `at` of anything `paint` draws, if it is within reach.
pub(super) fn nearest(
    painter: &Painter,
    at: Pos2,
    targets: Targets,
    paint: impl FnOnce(&Painter),
) -> Option<Hit> {
    // An empty clip, which a narrower one inside `paint` cannot widen: nothing reaches the screen.
    let unseen = painter.with_clip_rect(Rect::NOTHING);
    let next = || {
        unseen.ctx().graphics(|layers| {
            layers
                .get(unseen.layer_id())
                .map_or(0, |list| list.next_idx().0)
        })
    };
    let start = next();
    paint(&unseen);
    unseen.ctx().graphics(|layers| {
        layers
            .get(unseen.layer_id())?
            .all_entries()
            .skip(start)
            .filter_map(|entry| hit(&entry.shape, at, targets))
            .reduce(Hit::nearer)
    })
}

/// A stroke nobody can see is no target.
fn seen(stroke: &Stroke) -> bool {
    stroke.width > 0.0 && stroke.color != Color32::TRANSPARENT
}

fn seen_path(stroke: &PathStroke) -> bool {
    stroke.width > 0.0 && stroke.color != ColorMode::Solid(Color32::TRANSPARENT)
}

fn hit(shape: &Shape, at: Pos2, targets: Targets) -> Option<Hit> {
    let line = |distance: f32, width: f32| {
        let distance = (distance - width / 2.0).max(0.0);
        (distance <= targets.reach).then_some(Hit {
            distance,
            solid: targets.solid,
        })
    };
    let solid = |distance: f32| {
        (distance <= targets.solid_reach).then_some(Hit {
            distance: distance.max(0.0),
            solid: true,
        })
    };
    let either = |a: Option<Hit>, b: Option<Hit>| match (a, b) {
        (Some(a), Some(b)) => Some(a.nearer(b)),
        (a, b) => a.or(b),
    };
    match shape {
        Shape::Vec(shapes) => shapes
            .iter()
            .filter_map(|shape| hit(shape, at, targets))
            .reduce(Hit::nearer),
        Shape::LineSegment { points, stroke } if seen(stroke) => line(
            geo::distance_to_segment(at, points[0], points[1]),
            stroke.width,
        ),
        Shape::Path(path) => {
            let edge = geo::distance_to_polyline(at, &path.points, path.closed);
            let filled = path.closed && path.fill != Color32::TRANSPARENT;
            let inside = filled && geo::polygon_contains(&path.points, at);
            either(
                filled
                    .then(|| solid(if inside { 0.0 } else { edge }))
                    .flatten(),
                seen_path(&path.stroke)
                    .then(|| line(edge, path.stroke.width))
                    .flatten(),
            )
        }
        Shape::Circle(circle) => {
            let edge = at.distance(circle.center) - circle.radius;
            if circle.fill != Color32::TRANSPARENT {
                solid(edge)
            } else if seen(&circle.stroke) {
                line(edge.abs(), circle.stroke.width)
            } else {
                None
            }
        }
        Shape::Rect(rect) if rect.fill != Color32::TRANSPARENT => {
            solid(rect.rect.distance_to_pos(at))
        }
        Shape::Rect(rect) if seen(&rect.stroke) => line(
            rect.rect.signed_distance_to_pos(at).abs(),
            rect.stroke.width,
        ),
        Shape::Text(_) => shape
            .visual_bounding_rect()
            .contains(at)
            .then(|| solid(0.0))
            .flatten(),
        Shape::Mesh(mesh) if targets.meshes => mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|triangle| {
                let corners = [0, 1, 2].map(|corner| mesh.vertices[triangle[corner] as usize]);
                if corners
                    .iter()
                    .all(|corner| corner.color == Color32::TRANSPARENT)
                {
                    return None;
                }
                let corners = corners.map(|corner| corner.pos);
                if geo::polygon_contains(&corners, at) {
                    solid(0.0)
                } else {
                    solid(geo::distance_to_polyline(at, &corners, true))
                }
            })
            .reduce(Hit::nearer),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{epaint::Mesh, pos2};

    const INK: Color32 = Color32::GREEN;

    #[test]
    fn a_thin_column_is_caught_just_beside_it() {
        let mut mesh = Mesh::default();
        mesh.add_colored_rect(Rect::from_min_max(pos2(10.0, 10.0), pos2(11.0, 90.0)), INK);
        let column = Shape::mesh(mesh);
        let hits = |at, targets| hit(&column, at, targets).is_some();
        assert!(hits(pos2(12.5, 50.0), Targets::LINES_AND_MESHES));
        assert!(!hits(pos2(16.0, 50.0), Targets::LINES_AND_MESHES));
        assert!(!hits(pos2(10.5, 50.0), Targets::LINES));
    }

    /// A thick line is hit all across its width and 5 px past its edge, at any screen scaling:
    /// everything here is in points.
    #[test]
    fn the_reach_of_a_line_starts_at_its_edge() {
        let line = |width| {
            Shape::line_segment(
                [pos2(0.0, 50.0), pos2(100.0, 50.0)],
                Stroke::new(width, INK),
            )
        };
        let distance =
            |shape: &Shape, y| hit(shape, pos2(50.0, y), Targets::LINES).map(|hit| hit.distance);
        assert_eq!(distance(&line(1.0), 55.5), Some(5.0));
        assert_eq!(distance(&line(1.0), 56.0), None);
        assert_eq!(distance(&line(8.0), 53.0), Some(0.0));
        assert_eq!(distance(&line(8.0), 58.0), Some(4.0));
    }

    #[test]
    fn what_has_no_visible_stroke_is_missed() {
        let at = pos2(50.0, 50.0);
        let points = [pos2(0.0, 50.0), pos2(100.0, 50.0)];
        for stroke in [Stroke::new(2.0, Color32::TRANSPARENT), Stroke::NONE] {
            assert_eq!(
                hit(&Shape::line_segment(points, stroke), at, Targets::LINES),
                None
            );
            assert_eq!(
                hit(&Shape::line(points.to_vec(), stroke), at, Targets::LINES),
                None
            );
        }
        // A filled triangle without an outline is a mark: no line's reach round it.
        let mark = Shape::convex_polygon(
            vec![pos2(50.0, 40.0), pos2(60.0, 60.0), pos2(40.0, 60.0)],
            INK,
            Stroke::NONE,
        );
        assert!(hit(&mark, at, Targets::LINES).is_some());
        assert!(hit(&mark, pos2(50.0, 61.5), Targets::LINES).is_some());
        assert!(hit(&mark, pos2(50.0, 64.0), Targets::LINES).is_none());
    }
}
