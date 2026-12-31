//! Price alerts on the chart, as TradingView shows them. At rest an alert is a small triangle where
//! the plot meets the price axis, pointing at the prices, and (while "Alert lines" is on) a thin
//! dashed line across the plot at its level. Under the pointer it opens: its price as a label on
//! the axis, and beside it, over the plot, a pill that says what the alert waits for, with a bin
//! that deletes it.
//!
//! The pointer may travel from the triangle to the pill; it closes a moment after leaving both. A
//! click on the triangle or the label pins it open, a click on the pill's words opens the editor,
//! a right-click on any of them opens the alert's menu, and dragging any of them moves the level.
//!
//! Marks sit on the chart's own price scale, so they stay on their level through zooms and axis
//! drags. Pure view: it reports what was done, the workspace acts. Which alerts are pinned is the
//! card's (`ChartCard::alert_open`), so a snapshot shows what the chart shows; what is only open
//! under the pointer is not in one.
//!
//! Two passes: [`paint_marks`] runs before the axis' labels, which lie over the triangles, and
//! [`show`] (or [`paint_open`] where nothing answers a pointer) after everything else.

use crate::i18n::tr;
use crate::model::PriceFormat;
use crate::model::alert::line::{AlertLine, dropped_level, way_after_drag};
use crate::model::alert::{AlertId, Way};
use crate::model::chart::alert_look::{self, AlertLook};
use crate::ui::chart::canvas::{self, CanvasStyle};
use crate::ui::chart::card::PriceScale;
use crate::ui::chart::price_text::{self, PriceAxis};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::RED;
use crate::ui::{accessibility, theme};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, Response, Sense, Shape,
    Stroke, Vec2,
};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// How tall the pill is.
const HEIGHT: f32 = 22.0;
/// The triangle: how far it reaches into the axis, and half its height.
const MARK: Vec2 = Vec2::new(6.0, 5.0);
/// The side of the square on the axis that answers for the triangle.
const HIT: f32 = 16.0;
/// Alerts nearer than this open together, their pills one under the other: their triangles
/// cannot be told apart by a pointer.
const NEAR: f32 = 12.0;
/// From one pill to the next where they would overlap.
const STEP: f32 = HEIGHT + 3.0;
/// The dashes between the axis and the pill. The axis' plus button fits on them.
const LEAD: f32 = 34.0;
const PAD: f32 = 8.0;
const ICON: f32 = 14.0;
const BIN_WIDTH: f32 = 26.0;
const PILL_RADIUS: f32 = 6.0;
const DASH: f32 = 5.0;
const GAP: f32 = 5.0;
/// How long an alert stays open once the pointer has left it.
const LINGER_SECONDS: f64 = 0.35;
/// The longest a dropped tag waits at its new level for the alert list to show it. The app drains
/// saves about once a second, and a background agent that owns the alerts takes longer; a save
/// that never lands sends the tag back after this.
const HOLD_SECONDS: f64 = 10.0;

/// An alert that was right-clicked, and where.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LineMenu {
    pub id: AlertId,
    pub at: Pos2,
}

/// An alert that was dropped on a new level. `price` is in the chart's prices (USD), on the tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AlertMove {
    pub id: AlertId,
    pub price: f64,
}

/// What the alerts reported this frame.
#[derive(Default)]
pub(in crate::ui) struct Shown {
    pub menu: Option<LineMenu>,
    pub moves: Vec<AlertMove>,
    /// Triangles and labels clicked: each is pinned open, or no longer.
    pub toggled: Vec<AlertId>,
    /// Bins clicked.
    pub deleted: Vec<AlertId>,
    /// Pills clicked: the alert to edit.
    pub edited: Option<AlertId>,
    /// The pointer is on an open pill or label, so nothing else marks its level.
    pub has_pointer: bool,
    /// Bounding rects of open alert pills this frame, so adjacent position labels avoid them.
    pub open_rects: Vec<Rect>,
}

/// The chart the alerts are drawn on.
#[derive(Clone, Copy)]
pub(in crate::ui) struct Chart<'a> {
    /// Tells the marks of two charts of one market apart.
    pub id: u64,
    pub plot: Rect,
    /// The plot with its price axis.
    pub rect: Rect,
    pub scale: &'a PriceScale,
    pub style: &'a CanvasStyle,
    /// The market as the pill names it.
    pub symbol: &'a str,
    pub format: PriceFormat,
    pub market: Market,
    pub lines: &'a [AlertLine],
    /// The alerts pinned open.
    pub open: &'a HashSet<AlertId>,
}

/// The market a tag is dragged on: the last price decides which way the alert then watches, and
/// the tick is where a drop lands.
#[derive(Clone, Copy, Debug, Default)]
pub struct Market {
    pub last: Option<f64>,
    pub tick: f64,
    /// The chart's price places: a drop lands on a price the chart can write, not on the
    /// hundred-millionth the pointer happened to be over.
    pub format: PriceFormat,
    /// An alert here can be at zero and below.
    pub signed: bool,
}

impl Market {
    /// `price` on the tick and on the chart's places; `None` unless an alert can have it.
    fn snap(self, price: f64) -> Option<f64> {
        let level = dropped_level(price, self.tick, self.signed)?;
        let written = self.format.plain(level).parse::<f64>().ok()?;
        (self.signed || written > 0.0).then_some(written)
    }
}

/// A dropped tag held at its new level until the alert list catches up with the save. `from` is
/// the level the alert had, so a different level in the list means the save arrived.
#[derive(Clone, Copy, Debug)]
struct Hold {
    price: f64,
    way: Way,
    from: f64,
    until: f64,
}

/// What the alert waits for, in words: on the pill, and what a screen reader says of it.
fn caption(line: &AlertLine, symbol: &str, format: PriceFormat) -> String {
    let price = format.format(line.price);
    let words = match (line.way, line.percent) {
        (Way::Both, _) => tr!("{symbol} Crossing {price}", symbol = symbol, price = price),
        (Way::Up, false) => tr!(
            "{symbol} Crossing up {price}",
            symbol = symbol,
            price = price
        ),
        (Way::Down, false) => tr!(
            "{symbol} Crossing down {price}",
            symbol = symbol,
            price = price
        ),
        (Way::Up, true) => tr!("{symbol} Rising to {price}", symbol = symbol, price = price),
        (Way::Down, true) => tr!(
            "{symbol} Falling to {price}",
            symbol = symbol,
            price = price
        ),
    };
    if line.paused {
        tr!("{alert} · paused", alert = words)
    } else {
        words
    }
}

/// The colour of an alert's triangle, line and label: the user's, else that of text on the chart's
/// own background. A paused alert is dimmed.
fn ink(line: &AlertLine, look: AlertLook, style: &CanvasStyle) -> Color32 {
    let color = match look.color {
        Some([r, g, b, a]) => Color32::from_rgba_unmultiplied(r, g, b, a),
        None => theme::text_on(style.fill.foot()),
    };
    if line.paused {
        color.gamma_multiply(0.45)
    } else {
        color
    }
}

/// The colour picker of all alerts, pointing at `anchor`, with the way back to the standard colour.
/// Returns whether it was dismissed.
pub fn alerts_color_popover(ctx: &egui::Context, anchor: Rect, look: &mut AlertLook) -> bool {
    use crate::ui::kit::{self, color_picker};
    const PADDING: i8 = 12;
    kit::popover::show(
        ctx,
        Id::unique("alerts-color"),
        anchor,
        color_picker::WIDTH + 2.0 * f32::from(PADDING),
        PADDING,
        true,
        |ui| {
            let mut color = look
                .color
                .unwrap_or_else(|| theme::text_primary().to_srgba_unmultiplied());
            // Of its own ui: the picker places its fields itself and leaves the cursor at them.
            let picked = ui
                .vertical(|ui| {
                    color_picker::show(ui, &mut color, egui::color_picker::Alpha::OnlyBlend)
                })
                .inner;
            if picked {
                look.color = Some(color);
            }
            ui.add_space(10.0);
            if kit::push_button(
                ui,
                Some(Icon::ResetView),
                tr!("Standard color"),
                look.color.is_some(),
            )
            .clicked()
            {
                look.color = None;
            }
        },
    )
}

// MARK: Where things are

/// The words of an open alert and its bin.
#[derive(Clone)]
struct Pill {
    body: Rect,
    bin: Rect,
    words: Arc<egui::Galley>,
}

/// An alert on the plot this frame.
struct Placed<'a> {
    /// As the alert list has it.
    line: &'a AlertLine,
    /// As it is drawn: at the level it is dragged over or was just dropped on.
    drawn: AlertLine,
    y: f32,
    dragged: bool,
}

fn drag_key(chart: u64, alert: AlertId) -> Id {
    Id::unique(("alert-drag", chart, alert))
}

/// The dropped level is the alert's, so every chart of its market shows it.
fn hold_key(alert: AlertId) -> Id {
    Id::unique(("alert-hold", alert))
}

fn hover_key(chart: u64) -> Id {
    Id::unique(("alert-hover", chart))
}

/// A tag being dragged: how far from the level it was taken hold of, and the height it is over.
#[derive(Clone, Copy, Debug)]
struct Drag {
    grab: f32,
    y: f32,
}

/// The alerts on the plot, from the top down. One whose level is off it shows nothing.
fn placed<'a>(ctx: &egui::Context, chart: &Chart<'a>) -> Vec<Placed<'a>> {
    let now = ctx.input(|input| input.time);
    let market = Market {
        format: chart.format,
        ..chart.market
    };
    let mut all: Vec<Placed> = chart
        .lines
        .iter()
        .filter_map(|line| {
            let drag = ctx.data(|data| data.get_temp::<Drag>(drag_key(chart.id, line.id)));
            let key = hold_key(line.id);
            let hold = ctx.data(|data| data.get_temp::<Hold>(key));
            let live = hold.filter(|hold| hold.from == line.price && now < hold.until);
            if hold.is_some() && live.is_none() {
                ctx.data_mut(|data| data.remove::<Hold>(key));
            }
            let dragged = drag.and_then(|drag| {
                landed(line, chart.scale, chart.plot, drag.y, market)
                    .map(|drawn| (drawn, clamped_y(chart.plot, drag.y)))
            });
            let is_dragged = dragged.is_some();
            let (drawn, y) = dragged.unwrap_or_else(|| {
                let drawn = match live {
                    Some(hold) => AlertLine {
                        price: hold.price,
                        way: hold.way,
                        ..line.clone()
                    },
                    None => line.clone(),
                };
                let y = chart.scale.y(drawn.price);
                (drawn, y)
            });
            if live.is_some() {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            (y.is_finite() && chart.plot.y_range().contains(y)).then_some(Placed {
                line,
                drawn,
                y,
                dragged: is_dragged,
            })
        })
        .collect();
    all.sort_by(|a, b| a.y.total_cmp(&b.y));
    all
}

/// The runs of heights (from the top down) too near each other to be pointed at one by one.
fn clusters(ys: &[f32]) -> Vec<std::ops::Range<usize>> {
    let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
    for (index, y) in ys.iter().enumerate() {
        match runs.last_mut() {
            Some(run) if y - ys[index - 1] < NEAR => run.end = index + 1,
            _ => runs.push(index..index + 1),
        }
    }
    runs
}

/// The square on the axis that answers for each triangle. Neighbours share the room between them
/// evenly, so each has a part of its own even where two lie on one level.
fn hits(ys: &[f32], axis: PriceAxis, bounds: Rect) -> Vec<Rect> {
    let across = if axis.on_left() {
        egui::Rangef::new(axis.inner - HIT, axis.inner)
    } else {
        egui::Rangef::new(axis.inner, axis.inner + HIT)
    };
    let mut hits = Vec::with_capacity(ys.len());
    let runs = clusters(ys);
    for (index, run) in runs.iter().enumerate() {
        let (first, last) = (ys[run.start], ys[run.end - 1]);
        // Two runs may still stand less than a square apart.
        let above = index
            .checked_sub(1)
            .map_or(f32::NEG_INFINITY, |above| ys[runs[above].end - 1]);
        let below = runs
            .get(index + 1)
            .map_or(f32::INFINITY, |run| ys[run.start]);
        let top = (first - HIT / 2.0).max((above + first) / 2.0);
        let bottom = (last + HIT / 2.0).min((last + below) / 2.0);
        let each = (bottom - top) / run.len() as f32;
        for place in 0..run.len() {
            let from = top + each * place as f32;
            hits.push(
                Rect::from_x_y_ranges(across, egui::Rangef::new(from, from + each))
                    .intersect(bounds),
            );
        }
    }
    hits
}

/// Where the pills of alerts at `ys` (from the top down) stand: each at its level, moved as little
/// as it takes for none to overlap and all to be on the plot.
fn stacked(ys: &[f32], top: f32, bottom: f32) -> Vec<f32> {
    let (low, high) = (top + HEIGHT / 2.0, bottom - HEIGHT / 2.0);
    let steps = ys.len().saturating_sub(1) as f32;
    let step = if steps > 0.0 {
        STEP.min((high - low).max(0.0) / steps)
    } else {
        STEP
    };
    // Runs that touch share their mean offset from an even ladder.
    let mut runs: Vec<(f32, usize)> = Vec::new();
    for (index, y) in ys.iter().enumerate() {
        let mut run = (y - step * index as f32, 1);
        while let Some(&(sum, count)) = runs.last() {
            if sum / count as f32 <= run.0 / run.1 as f32 {
                break;
            }
            run = (run.0 + sum, run.1 + count);
            runs.pop();
        }
        runs.push(run);
    }
    let last = (high - step * steps).max(low);
    runs.iter()
        .flat_map(|&(sum, count)| std::iter::repeat_n(sum / count as f32, count))
        .enumerate()
        .map(|(index, offset)| offset.clamp(low, last) + step * index as f32)
        .collect()
}

/// An open alert's label on the axis: as every price label, but from the very border of the plot,
/// so that it takes the place of the triangle.
fn label_rect(painter: &egui::Painter, chart: &Chart, y: f32, text: &str) -> Rect {
    let half = chart.style.tag_half_height();
    let axis = PriceAxis::new(chart.plot, chart.rect);
    let tag = price_text::axis_tag(
        painter,
        axis,
        (y - half, y + half),
        &[text],
        &chart.style.price_font(),
    );
    if axis.on_left() {
        tag.with_max_x(tag.right().max(axis.inner - 0.5))
    } else {
        tag.with_min_x(tag.left().min(axis.inner + 0.5))
    }
}

fn pill(painter: &egui::Painter, chart: &Chart, line: &AlertLine, y: f32) -> Pill {
    let axis = PriceAxis::new(chart.plot, chart.rect);
    let room = chart.plot.width() - LEAD - 2.0 * PAD - BIN_WIDTH - 4.0;
    let words = crate::ui::kit::galley_on(
        painter,
        &caption(line, chart.symbol, chart.format),
        12.0,
        crate::ui::kit::REGULAR,
        Color32::PLACEHOLDER,
        room.max(24.0),
    );
    let width = PAD + words.size().x + PAD + BIN_WIDTH;
    let left = if axis.on_left() {
        axis.inner + LEAD
    } else {
        axis.inner - LEAD - width
    };
    let body = Rect::from_min_size(Pos2::new(left, y - HEIGHT / 2.0), Vec2::new(width, HEIGHT));
    let bin = body.with_min_x(body.right() - BIN_WIDTH);
    Pill { body, bin, words }
}

// MARK: Painting

/// Draws what every alert shows at rest: its triangle, and its line across the plot while the
/// chart's "Alert lines" is on. Before the axis' labels, which lie over the triangles.
pub(in crate::ui) fn paint_marks(painter: &egui::Painter, chart: &Chart) {
    if chart.lines.is_empty() {
        return;
    }
    let look = alert_look::active();
    let axis = PriceAxis::new(chart.plot, chart.rect);
    let toward = if axis.on_left() { -1.0 } else { 1.0 };
    for alert in placed(painter.ctx(), chart) {
        let color = ink(&alert.drawn, look, chart.style);
        if chart.style.alert_lines || alert.dragged {
            dashes(
                painter,
                chart.plot,
                axis.inner,
                if axis.on_left() {
                    chart.plot.right()
                } else {
                    chart.plot.left()
                },
                alert.y,
                color,
            );
        }
        let base = axis.inner + toward * 0.5;
        painter.add(Shape::convex_polygon(
            vec![
                Pos2::new(base + toward * MARK.x, alert.y),
                Pos2::new(base, alert.y + toward * MARK.y),
                Pos2::new(base, alert.y - toward * MARK.y),
            ],
            color,
            Stroke::NONE,
        ));
    }
}

/// A dashed line from the axis to `to`. From the axis, so that a short one lies on a long one.
fn dashes(painter: &egui::Painter, plot: Rect, from: f32, to: f32, y: f32, color: Color32) {
    painter.with_clip_rect(plot).extend(canvas::dashed(
        &[Pos2::new(from, y), Pos2::new(to, y)],
        plot,
        Stroke::new(1.0, color),
        DASH,
        GAP,
    ));
}

/// Draws one open alert at `y`: its label, the dashes to its pill, and the pill.
fn paint_one(
    painter: &egui::Painter,
    chart: &Chart,
    alert: &Placed,
    (y, label, pill): (f32, Rect, &Pill),
    text: &str,
    on_bin: bool,
) {
    let look = alert_look::active();
    let color = ink(&alert.drawn, look, chart.style);
    let axis = PriceAxis::new(chart.plot, chart.rect);
    // The line across the plot is already there.
    if !((chart.style.alert_lines || alert.dragged) && (y - alert.y).abs() < 0.5) {
        let to = if axis.on_left() {
            pill.body.left()
        } else {
            pill.body.right()
        };
        dashes(painter, chart.plot, axis.inner, to, y, color);
    }

    // Opaque under a dimmed or see-through colour: nothing below shows through the figures.
    let backdrop = chart.style.fill.foot();
    painter.rect_filled(label, 3.0, backdrop);
    painter.rect_filled(label, 3.0, color);
    price_text::paint(
        painter,
        label.center(),
        Align2::CENTER_CENTER,
        text,
        chart.style.price_font(),
        theme::text_on(over(color, backdrop)),
    );

    let ground = theme::text_on(backdrop);
    painter.rect_filled(pill.body, PILL_RADIUS, backdrop);
    if on_bin {
        painter.rect_filled(
            pill.bin.shrink(1.0),
            CornerRadius {
                nw: 0,
                sw: 0,
                ne: PILL_RADIUS as u8 - 1,
                se: PILL_RADIUS as u8 - 1,
            },
            theme::with_alpha(RED, 0.16),
        );
    }
    painter.rect_stroke(
        pill.body,
        PILL_RADIUS,
        Stroke::new(1.0, color),
        egui::StrokeKind::Inside,
    );
    painter.vline(
        pill.bin.left(),
        egui::Rangef::new(pill.body.top() + 1.0, pill.body.bottom() - 1.0),
        Stroke::new(1.0, ground.gamma_multiply(0.25)),
    );
    let words = if alert.drawn.paused {
        ground.gamma_multiply(0.6)
    } else {
        ground
    };
    painter.galley(
        Pos2::new(pill.body.left() + PAD, y - pill.words.size().y / 2.0),
        pill.words.clone(),
        words,
    );
    icons::paint(
        painter,
        Rect::from_center_size(pill.bin.center(), Vec2::splat(ICON)),
        Icon::Trash,
        if on_bin { RED } else { words },
    );
}

/// `color` as it looks on `under`.
fn over(color: Color32, under: Color32) -> Color32 {
    under.blend(color)
}

/// Where each of `alerts` (from the top down) opens: its height, label and pill.
fn opened(
    painter: &egui::Painter,
    chart: &Chart,
    alerts: &[&Placed],
) -> Vec<(f32, Rect, Pill, String)> {
    let ys: Vec<f32> = alerts.iter().map(|alert| alert.y).collect();
    stacked(&ys, chart.plot.top(), chart.plot.bottom())
        .into_iter()
        .zip(alerts)
        .map(|(y, alert)| {
            let text = chart.scale.tag_label(chart.format, alert.drawn.price);
            (
                y,
                label_rect(painter, chart, y, &text),
                pill(painter, chart, &alert.drawn, y),
                text,
            )
        })
        .collect()
}

/// Draws the alerts that are pinned open and nothing that answers a pointer: what a snapshot
/// shows, and the chart while a drawing is being placed. Returns the bounding rects of painted
/// open alert pills so adjacent position labels stay clear of them identically to live frames.
pub(in crate::ui) fn paint_open(painter: &egui::Painter, chart: &Chart) -> Vec<Rect> {
    if chart.open.is_empty() {
        return Vec::new();
    }
    let all = placed(painter.ctx(), chart);
    let pinned: Vec<&Placed> = all
        .iter()
        .filter(|alert| chart.open.contains(&alert.line.id))
        .collect();
    let painter = painter.with_clip_rect(chart.rect.intersect(painter.clip_rect()));
    let mut rects = Vec::with_capacity(pinned.len());
    for (alert, (y, label, pill, text)) in pinned.iter().zip(opened(&painter, chart, &pinned)) {
        rects.push(pill.body);
        paint_one(&painter, chart, alert, (y, label, &pill), &text, false);
    }
    rects
}

// MARK: The pointer

/// Keeps a dragged tag's centre where the whole tag stays on the plot.
fn clamped_y(plot: Rect, y: f32) -> f32 {
    crate::ui::kit::fit::keep_within(y, plot.top() + HEIGHT / 2.0, plot.bottom() - HEIGHT / 2.0)
}

/// The line as it is when dropped at `y`: the level under the tag, on the tick, and the side that
/// level is on. `None` when that is not a price an alert can have.
fn landed(
    line: &AlertLine,
    scale: &PriceScale,
    plot: Rect,
    y: f32,
    market: Market,
) -> Option<AlertLine> {
    let price = market.snap(scale.price(clamped_y(plot, y)))?;
    Some(AlertLine {
        price,
        way: way_after_drag(line.way, price, market.last),
        ..line.clone()
    })
}

/// The alerts open under the pointer, and when it was last on them.
#[derive(Clone, Debug, Default)]
struct Hovered {
    ids: Vec<AlertId>,
    seen: f64,
}

/// What an alert's parts answered this frame.
struct Parts {
    label: Response,
    body: Response,
    bin: Response,
}

fn part_id(chart: u64, alert: AlertId, part: &str) -> Id {
    Id::unique(("alert-line", chart, alert)).with(part)
}

/// Draws the open alerts and returns what the user did to any of them this frame.
pub(in crate::ui) fn show(ui: &mut egui::Ui, chart: &Chart) -> Shown {
    let mut shown = Shown::default();
    if chart.lines.is_empty() {
        return shown;
    }
    let painter = ui.painter().with_clip_rect(chart.rect);
    let all = placed(ui.ctx(), chart);
    let ys: Vec<f32> = all.iter().map(|alert| alert.y).collect();
    let axis = PriceAxis::new(chart.plot, chart.rect);
    let hits = hits(
        &ys,
        axis,
        chart
            .rect
            .with_min_y(chart.plot.top())
            .with_max_y(chart.plot.bottom()),
    );
    let hovered = hovered(ui, chart, &all, &hits);

    let focused = ui.memory(|memory| memory.focused());
    let is_open = |alert: &Placed| {
        let id = alert.line.id;
        alert.dragged
            || chart.open.contains(&id)
            || hovered.contains(&id)
            || focused.is_some_and(|focus| {
                ["mark", "label", "body", "bin"]
                    .iter()
                    .any(|part| part_id(chart.id, id, part) == focus)
            })
    };
    let open: Vec<&Placed> = all.iter().filter(|alert| is_open(alert)).collect();
    let places = opened(&painter, chart, &open);
    keep_open(ui, chart, &open, &places, &all, &hits, &hovered);

    // The labels and pills first: a triangle keeps its square under a neighbour's label.
    let sense = |line: &AlertLine| {
        if line.editable {
            Sense::click_and_drag()
        } else {
            Sense::click()
        }
    };
    let parts: Vec<Parts> = open
        .iter()
        .zip(&places)
        .map(|(alert, (_, label, pill, _))| {
            let line = alert.line;
            let words = caption(&alert.drawn, chart.symbol, chart.format);
            let part = |rect: Rect, part: &str, sense: Sense| {
                ui.interact(
                    rect.intersect(chart.rect),
                    part_id(chart.id, line.id, part),
                    sense,
                )
            };
            Parts {
                label: accessibility::label(
                    part(*label, "label", sense(line)),
                    toggle_words(chart.open.contains(&line.id), &words),
                ),
                body: accessibility::label(
                    part(pill.body, "body", sense(line)),
                    tr!("Edit alert, {caption}", caption = words),
                ),
                bin: accessibility::label(
                    part(pill.bin, "bin", Sense::click()),
                    tr!(
                        "Delete alert at {price}",
                        price = chart.format.format(line.price)
                    ),
                ),
            }
        })
        .collect();
    let marks: Vec<Response> = all
        .iter()
        .zip(&hits)
        .map(|(alert, hit)| {
            accessibility::label(
                ui.interact(
                    *hit,
                    part_id(chart.id, alert.line.id, "mark"),
                    sense(alert.line),
                ),
                toggle_words(
                    chart.open.contains(&alert.line.id),
                    &caption(&alert.drawn, chart.symbol, chart.format),
                ),
            )
        })
        .collect();

    // The one under the pointer over the others.
    let on = |parts: &Parts| {
        [&parts.label, &parts.body, &parts.bin]
            .iter()
            .any(|part| part.hovered() || part.dragged())
    };
    let mut order: Vec<usize> = (0..open.len()).collect();
    order.sort_by_key(|&index| open[index].dragged || on(&parts[index]));
    for index in order {
        let (y, label, pill, text) = &places[index];
        shown.open_rects.push(pill.body);
        paint_one(
            &painter,
            chart,
            open[index],
            (*y, *label, pill),
            text,
            parts[index].bin.hovered(),
        );
    }

    for (alert, mark) in all.iter().zip(&marks) {
        if mark.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        answer(ui, mark, alert.line, chart, &mut shown);
        if mark.clicked() {
            shown.toggled.push(alert.line.id);
        }
        // The second click takes back the pin of the first.
        if mark.double_clicked() {
            shown.edited = Some(alert.line.id);
        }
    }
    for (alert, parts) in open.iter().zip(parts) {
        shown.has_pointer |= on(&parts);
        if parts.body.hovered() || parts.bin.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        } else if parts.label.hovered() {
            ui.ctx().set_cursor_icon(if alert.line.editable {
                CursorIcon::ResizeVertical
            } else {
                CursorIcon::PointingHand
            });
        }
        answer(ui, &parts.label, alert.line, chart, &mut shown);
        answer(ui, &parts.body, alert.line, chart, &mut shown);
        if parts.label.clicked() {
            shown.toggled.push(alert.line.id);
        }
        if parts.body.clicked() || parts.label.double_clicked() {
            shown.edited = Some(alert.line.id);
        }
        if parts.bin.clicked() {
            shown.deleted.push(alert.line.id);
        }
        parts.bin.on_hover_text(tr!("Delete alert"));
    }
    if all.iter().any(|alert| alert.dragged) {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
    }
    if !shown.toggled.is_empty() || !shown.deleted.is_empty() || shown.edited.is_some() {
        // The card reads it next frame.
        ui.ctx().request_repaint();
    }
    shown
}

fn toggle_words(pinned: bool, caption: &str) -> String {
    if pinned {
        tr!("Hide details, {caption}", caption = caption)
    } else {
        tr!("Show details, {caption}", caption = caption)
    }
}

/// The alerts open because the pointer is on them, or was a moment ago.
fn hovered(ui: &egui::Ui, chart: &Chart, all: &[Placed], hits: &[Rect]) -> Vec<AlertId> {
    let key = hover_key(chart.id);
    let now = ui.input(|input| input.time);
    let last = ui.data(|data| data.get_temp::<Hovered>(key));
    // A press that began elsewhere (a pan, a drag of the axis or of another alert) opens nothing
    // on its way.
    let pressed_at = ui.input(|input| {
        let pointer = &input.pointer;
        pointer.any_down().then(|| pointer.press_origin()).flatten()
    });
    let on = hits.iter().position(|hit| {
        pressed_at.is_none_or(|at| hit.contains(at)) && ui.rect_contains_pointer(*hit)
    });
    if let Some(index) = on {
        let ys: Vec<f32> = all.iter().map(|alert| alert.y).collect();
        let run = clusters(&ys)
            .into_iter()
            .find(|run| run.contains(&index))
            .unwrap_or(index..index + 1);
        let ids: Vec<AlertId> = all[run].iter().map(|alert| alert.line.id).collect();
        ui.data_mut(|data| {
            data.insert_temp(
                key,
                Hovered {
                    ids: ids.clone(),
                    seen: now,
                },
            );
        });
        return ids;
    }
    match last {
        Some(last) if now - last.seen < LINGER_SECONDS => last.ids,
        Some(_) => {
            ui.data_mut(|data| data.remove::<Hovered>(key));
            Vec::new()
        }
        None => Vec::new(),
    }
}

/// Keeps what is open under the pointer open while it is anywhere between the triangle and the far
/// end of the pill, or in the menu it opened; else asks for the frame that closes it.
fn keep_open(
    ui: &egui::Ui,
    chart: &Chart,
    open: &[&Placed],
    places: &[(f32, Rect, Pill, String)],
    all: &[Placed],
    hits: &[Rect],
    hovered: &[AlertId],
) {
    if hovered.is_empty() {
        return;
    }
    let mut area = Rect::NOTHING;
    for (alert, (_, label, pill, _)) in open.iter().zip(places) {
        if hovered.contains(&alert.line.id) {
            area = area.union(*label).union(pill.body);
        }
    }
    for (alert, hit) in all.iter().zip(hits) {
        if hovered.contains(&alert.line.id) {
            area = area.union(*hit);
        }
    }
    if ui.rect_contains_pointer(area.expand(2.0))
        || crate::ui::chart::context_menu::is_open(ui.ctx())
    {
        let now = ui.input(|input| input.time);
        ui.data_mut(|data| {
            data.insert_temp(
                hover_key(chart.id),
                Hovered {
                    ids: hovered.to_vec(),
                    seen: now,
                },
            );
        });
    }
    ui.ctx()
        .request_repaint_after(Duration::from_secs_f64(LINGER_SECONDS));
}

/// What the triangle, the label and the pill all answer: a drag moves the level, a right-click
/// opens the menu. Esc puts a dragged tag back: egui ends the drag on it and reports the stop like
/// a release, which must not save.
fn answer(ui: &egui::Ui, response: &Response, line: &AlertLine, chart: &Chart, shown: &mut Shown) {
    let ctx = ui.ctx();
    if response.secondary_clicked()
        && let Some(at) = response.interact_pointer_pos()
    {
        shown.menu = Some(LineMenu { id: line.id, at });
        ctx.request_repaint();
    }
    if !line.editable {
        return;
    }
    let key = drag_key(chart.id, line.id);
    let grabbed = ctx.data(|data| data.get_temp::<Drag>(key));
    if response.dragged_by(egui::PointerButton::Primary) {
        if let Some(pos) = response.interact_pointer_pos() {
            // Held where it was taken, so that a pill standing off its level does not jump.
            let grab = grabbed.map_or_else(
                || {
                    ctx.input(|input| input.pointer.press_origin())
                        .map_or(0.0, |origin| origin.y - chart.scale.y(line.price))
                },
                |drag| drag.grab,
            );
            let y = pos.y - grab;
            ctx.data_mut(|data| data.insert_temp(key, Drag { grab, y }));
            ctx.request_repaint();
        }
    } else if response.drag_stopped()
        && let Some(drag) = grabbed
    {
        ctx.data_mut(|data| data.remove::<Drag>(key));
        // The press is spent on the drag: nothing else answers it.
        if crate::ui::kit::focus::take_escape(ctx) {
            return;
        }
        let Some(pos) = response.interact_pointer_pos() else {
            return;
        };
        let market = Market {
            format: chart.format,
            ..chart.market
        };
        let Some(drop) = landed(line, chart.scale, chart.plot, pos.y - drag.grab, market) else {
            return;
        };
        // Let go where it started: nothing to save.
        if Some(drop.price) == market.snap(line.price) {
            return;
        }
        let until = ctx.input(|input| input.time) + HOLD_SECONDS;
        ctx.data_mut(|data| {
            data.insert_temp(
                hold_key(line.id),
                Hold {
                    price: drop.price,
                    way: drop.way,
                    from: line.price,
                    until,
                },
            );
        });
        shown.moves.push(AlertMove {
            id: line.id,
            price: drop.price,
        });
    }
}

#[cfg(test)]
#[path = "lines_tests.rs"]
mod tests;
