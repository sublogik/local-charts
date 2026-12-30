//! Sizes and colours the watchlist panel shares, so its parts line up by construction.

use crate::model::watchlist::WatchlistFlag;
use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2};

/// Where left-aligned content starts, measured from the panel's left edge: asset logos,
/// section titles, the "Symbol" column title and the panel header share this one value.
/// It is narrower than the right edge so a flag's bookmark, which touches the border,
/// sits behind the logo.
pub const LEADING_INSET: f32 = 8.0;
/// Where right-aligned content ends, measured from the panel's right edge: column
/// values, column titles, chevrons and the header buttons.
pub const TRAILING_INSET: f32 = 7.0;
/// A flag is drawn from x = 0, touching the panel's left edge, and ends short of the logo.
pub const FLAG_SIZE: Vec2 = Vec2::new(6.0, 14.0);
pub const SECTION_HEIGHT: f32 = 26.0;
pub const EMPTY_HEIGHT: f32 = 34.0;
pub const MIN_WIDTH: f32 = 158.0;
/// The room the sidebar's scroll bars take: they are always shown.
pub const SCROLL_BAR: f32 = 7.0;
const BAR_WIDTH: f32 = 4.0;
const BAR_OUTER: f32 = 2.0;

/// Gives the scroll areas inside `ui` the sidebar's bar: gray, in room of its own.
pub fn scroll_bars(ui: &mut Ui) {
    crate::ui::kit::scroll::keep_bars_visible(ui);
    let bars = &mut ui.spacing_mut().scroll;
    bars.bar_width = BAR_WIDTH;
    bars.bar_outer_margin = BAR_OUTER;
    bars.bar_inner_margin = SCROLL_BAR - BAR_WIDTH - BAR_OUTER;
}

pub fn flag_color(flag: WatchlistFlag) -> Color32 {
    match flag {
        WatchlistFlag::Red => Color32::from_rgb(255, 69, 58),
        WatchlistFlag::Orange => Color32::from_rgb(255, 159, 10),
        WatchlistFlag::Yellow => Color32::from_rgb(255, 214, 10),
        WatchlistFlag::Green => Color32::from_rgb(48, 209, 88),
        WatchlistFlag::Blue => Color32::from_rgb(10, 132, 255),
        WatchlistFlag::Purple => Color32::from_rgb(191, 90, 242),
    }
}

/// The bookmark turned on its side: a flat end with softly rounded corners against the
/// panel's edge and a V cut into the tail, which points toward the logo. The V makes the
/// outline concave, and egui fills only convex polygons, so it comes as two halves
/// (upper, lower) that meet along the centre line.
pub fn flag_halves(left_top: Pos2, size: Vec2, notch_depth: f32) -> [Vec<Pos2>; 2] {
    let (width, height) = (size.x, size.y);
    let notch = notch_depth.min(width / 2.0);
    let radius = 1.5_f32.min(width.min(height) / 2.0);
    let at = |x: f32, y: f32| left_top + Vec2::new(x, y);
    let middle = height / 2.0;
    [
        vec![
            at(radius, 0.0),
            at(width, 0.0),
            at(width - notch, middle),
            at(0.0, middle),
            at(0.0, radius),
        ],
        vec![
            at(0.0, middle),
            at(width - notch, middle),
            at(width, height),
            at(radius, height),
            at(0.0, height - radius),
        ],
    ]
}

/// Paints a flag centred vertically on `y`, touching the left edge of `panel_left`.
pub fn paint_flag(painter: &Painter, panel_left: f32, y: f32, flag: WatchlistFlag) {
    let top_left = Pos2::new(panel_left, y - FLAG_SIZE.y / 2.0);
    for half in flag_halves(top_left, FLAG_SIZE, 2.5) {
        painter.add(Shape::convex_polygon(half, flag_color(flag), Stroke::NONE));
    }
}

/// A small flag mark for menus, in the flag's colour, within the 12-point square `rect`.
pub fn paint_swatch(painter: &Painter, rect: Rect, flag: WatchlistFlag) {
    crate::ui::icons::paint(
        painter,
        rect,
        crate::ui::icons::Icon::RibbonFill,
        flag_color(flag),
    );
}
