//! Select portion: choosing which part of the charts a snapshot shows.
//!
//! A mode of the workspace, modelled on Zoom In but owned by the snapshot state, since the
//! rectangle belongs to the grid and not to a chart: it may start on any chart and cross into the
//! next. While it is on a layer over the grid (`ui::workspace::portion_overlay`) takes the pointer
//! from everything under it, and the cards stand back (`ChartCard::set_snapshot_select`: no
//! pan, wheel, drawing hover or pick).
//!
//! Release lets the user adjust the crop. Only confirmation takes a picture. Nothing is written while it runs and nothing when it
//! ends: no undo step, no layout save, no drawing, no change of view. A selection that ends well
//! freezes what it covers (read-only, on the UI thread) into a [`StudioSession`].

use super::studio::StudioSession;
use super::*;
use crate::i18n::tr;
use crate::model::Tool;
use crate::model::chart::snapshot::SnapshotOptions;
use crate::model::chart::snapshot::selection::{self, MIN_SIDE};
use crate::ui::snapshot_studio::capture::{
    Capture, ChartCapture, LayoutCapture, cached_logo_image,
};
use crate::ui::workspace::portion_overlay;
use eframe::egui::{Pos2, Rect};

/// The mode waits for a press, tracks the drag, then lets the user adjust or confirm it.
#[derive(Default)]
pub(super) struct Selecting {
    drag: Option<Drag>,
    pub(super) review: Option<Rect>,
    controls: Option<Rect>,
    geometry: Vec<(u64, Rect)>,
    /// The frame the mode was last driven in, to notice it went unseen (another tab).
    seen: Option<u64>,
}

/// The rectangle being dragged, in window points.
#[derive(Clone, Copy, Debug)]
struct Drag {
    origin: Pos2,
    to: Pos2,
    edit: Option<(selection::Grip, Rect)>,
}

/// What a frame's input says to the selection.
pub(super) struct Input {
    /// The frame's number, to notice one that was skipped.
    pub(super) frame: u64,
    pub(super) focused: bool,
    pub(super) escape: bool,
    /// A second button is, or was just, pressed.
    pub(super) secondary: bool,
    /// Where the primary button went down this frame.
    pub(super) pressed: Option<Pos2>,
    pub(super) released: bool,
    pub(super) down: bool,
    pub(super) pointer: Option<Pos2>,
    /// The pointer is over the grid and nothing is above it.
    pub(super) over_grid: bool,
}

impl Input {
    fn read(ctx: &Context, over_grid: bool) -> Self {
        let frame = ctx.cumulative_frame_nr();
        ctx.input(|input| Self {
            frame,
            focused: input.focused,
            escape: input.key_pressed(egui::Key::Escape),
            secondary: input.pointer.secondary_down(),
            pressed: input
                .pointer
                .button_pressed(egui::PointerButton::Primary)
                .then(|| input.pointer.press_origin().or(input.pointer.latest_pos()))
                .flatten(),
            released: input.pointer.button_released(egui::PointerButton::Primary),
            down: input.pointer.primary_down(),
            pointer: input.pointer.latest_pos(),
            over_grid,
        })
    }
}

/// What a frame did to the selection.
#[derive(Debug, PartialEq)]
pub(super) enum Step {
    /// Nothing is being dragged yet.
    Waiting,
    /// The rectangle so far, inside the area.
    Dragging(Rect),
    /// Escape, a second button, a lost window, a skipped frame or a selection too small ended it.
    Cancelled,
    /// A crop ready for review, until it is adjusted, cancelled or confirmed.
    Review(Rect),
}

impl Selecting {
    /// One frame of the pointer. `bodies` are the charts' bodies, where a press may begin the
    /// rectangle, and `area` is the union of those bodies, which it is kept inside.
    pub(super) fn step(&mut self, input: &Input, bodies: &[Rect], area: Rect) -> Step {
        let unseen = self.seen.is_some_and(|seen| input.frame > seen + 1);
        self.seen = Some(input.frame);
        if unseen || !input.focused || input.escape || input.secondary {
            return Step::Cancelled;
        }
        if self.drag.is_none() {
            let Some(origin) = input.pressed.filter(|p| {
                input.over_grid
                    && (bodies.iter().any(|body| body.contains(*p))
                        || self
                            .review
                            .is_some_and(|rect| selection::Grip::hit(rect, *p).is_some()))
            }) else {
                return self.review.map_or(Step::Waiting, Step::Review);
            };
            let edit = self
                .review
                .take()
                .and_then(|rect| selection::Grip::hit(rect, origin).map(|grip| (grip, rect)));
            self.drag = Some(Drag {
                origin,
                to: origin,
                edit,
            });
        }
        let drag = self.drag.as_mut().expect("a press starts the drag");
        if let Some(pointer) = input.pointer {
            drag.to = pointer;
        }
        let adjusted = drag
            .edit
            .map(|(grip, rect)| grip.adjust(rect, drag.to - drag.origin, area));
        // A button that went up outside the window ends the drag as a release does.
        if input.released || !input.down {
            self.review = adjusted.or_else(|| selection::released(drag.origin, drag.to, area));
            self.drag = None;
            return self.review.map_or(Step::Cancelled, Step::Review);
        }
        Step::Dragging(adjusted.unwrap_or_else(|| selection::dragged(drag.origin, drag.to, area)))
    }
}

/// A market chart as the selection sees it.
pub(super) struct Region {
    /// Its place in `ChartWorkspace::charts`.
    pub(super) index: usize,
    /// The whole body, header strip included: where a press may begin.
    pub(super) body: Rect,
    /// What a snapshot of the chart shows, on the window.
    pub(super) frame: Rect,
}

/// The smallest rectangle holding every rectangle given.
fn union(rects: impl IntoIterator<Item = Rect>) -> Rect {
    rects.into_iter().reduce(Rect::union).unwrap_or(Rect::ZERO)
}

/// Whether the rectangles share any area.
fn overlaps(a: Rect, b: Rect) -> bool {
    a.intersect(b).is_positive()
}

impl ChartWorkspace {
    /// Turns Select portion on. It takes the pointer from the drawing tools and Zoom In, as they
    /// take it from each other.
    pub(in crate::workspace) fn begin_portion_selection(&mut self) {
        if self.snapshot_busy() {
            self.say(tr!("A snapshot is already being made."), true);
            return;
        }
        if self.market_charts() == 0 {
            self.say(tr!("There is no chart to take a picture of yet."), true);
            return;
        }
        self.tools.put_down();
        self.snapshot.selecting = Some(Selecting::default());
    }

    /// Whether Select portion is on.
    pub(in crate::workspace) fn is_selecting_portion(&self) -> bool {
        self.snapshot.selecting.is_some()
    }

    /// Select portion and the tools are one choice: whichever was picked last holds the pointer,
    /// so an armed drawing tool or Zoom In puts the selection down.
    pub(in crate::workspace) fn give_pointer_to_tool_over_selection(&mut self) {
        if self.tools.active_tool() != Tool::Cursor || self.tools.is_zoom_armed() {
            self.snapshot.selecting = None;
        }
    }

    /// The market charts that were drawn at the last frame.
    pub(super) fn portion_regions(&self) -> Vec<Region> {
        self.charts
            .iter()
            .enumerate()
            .filter(|(_, chart)| {
                chart.is_market()
                    && !self.is_behind(chart.id)
                    && chart.chart.body_rect().is_positive()
            })
            .map(|(index, chart)| Region {
                index,
                body: chart.chart.body_rect(),
                frame: chart.chart.snapshot_frame(),
            })
            .collect()
    }

    /// One frame of Select portion over `grid`, the area the charts are drawn in: lays the layer
    /// over it, follows the pointer, paints the rectangle, and on confirmation freezes what it covers.
    /// Returns whether an Escape was spent ending the mode, so the workspace's own Escape does
    /// not also act.
    pub(in crate::workspace) fn drive_portion_selection(
        &mut self,
        ctx: &Context,
        grid: Rect,
    ) -> bool {
        if self.snapshot.selecting.is_none() {
            return false;
        }
        let regions = self.portion_regions();
        if regions.is_empty() {
            self.snapshot.selecting = None;
            return false;
        }
        let id = Id::unique(("snapshot-select", self.id));
        let layer = portion_overlay::shield(ctx, id, grid);
        let bodies: Vec<Rect> = regions.iter().map(|region| region.body).collect();
        let area = union(bodies.iter().copied());
        let selecting = self.snapshot.selecting.as_mut().expect("selecting");
        let over_bar = selecting.controls.is_some_and(|rect| {
            ctx.pointer_hover_pos()
                .is_some_and(|pos| rect.contains(pos))
        });
        let input = Input::read(ctx, layer.hovered() && !over_bar);
        let geometry: Vec<_> = regions
            .iter()
            .map(|region| (self.charts[region.index].id, region.body))
            .collect();
        if !selecting.geometry.is_empty() && selecting.geometry != geometry {
            // Neither a resize nor a replacement plot should make confirmation capture a different area.
            self.snapshot.selecting = None;
            return input.escape;
        }
        let step = selecting.step(&input, &bodies, area);
        if selecting.geometry.is_empty() && matches!(step, Step::Dragging(_) | Step::Review(_)) {
            selecting.geometry = geometry;
        }
        let painter = &ctx.layer_painter(layer.layer_id);
        selecting.controls = None;
        let mut cursor = egui::CursorIcon::Crosshair;
        match step {
            Step::Waiting => portion_overlay::paint(painter, grid, area, None),
            Step::Dragging(rect) => {
                portion_overlay::paint(painter, grid, area, Some(rect));
                if let Some((grip, _)) = selecting.drag.and_then(|d| d.edit) {
                    cursor = portion_overlay::cursor(grip);
                }
            }
            Step::Cancelled => {
                self.snapshot.selecting = None;
                return input.escape;
            }
            Step::Review(rect) => {
                portion_overlay::paint(painter, grid, area, Some(rect));
                if let Some(grip) = input
                    .pointer
                    .and_then(|pos| selection::Grip::hit(rect, pos))
                {
                    cursor = portion_overlay::cursor(grip);
                }
                let (controls, action) =
                    portion_overlay::review(ctx, id.with("review"), grid, rect);
                selecting.controls = Some(controls);
                if let Some(open) = action {
                    self.snapshot.selecting = None;
                    if open {
                        self.finish_portion(ctx, rect, &regions);
                    }
                    return input.escape;
                }
            }
        }
        if input.over_grid || selecting.drag.is_some() {
            ctx.set_cursor_icon(cursor);
        }
        input.escape
    }

    /// Freezes what `selection` covers and keeps it for the Studio; says why when it cannot.
    fn finish_portion(&mut self, ctx: &Context, selection: Rect, regions: &[Region]) {
        match self.capture_portion(ctx, selection, regions) {
            Ok(capture) => {
                let look = self.snapshot_prefs().studio;
                self.snapshot.studio = Some(StudioSession::portion(capture, &look));
            }
            Err(error) => self.say(error.to_string(), true),
        }
    }

    /// Freezes chart `index`, all of it or `portion` (a rectangle in points from its snapshot
    /// frame's corner), with the market's logo if the icon cache has it already.
    fn freeze_chart(
        &self,
        ctx: &Context,
        index: usize,
        portion: Option<Rect>,
        options: SnapshotOptions,
    ) -> Result<ChartCapture, CaptureError> {
        let mut parts =
            self.chart_parts(ctx, index, options.include_trading, crate::clock::now_ms());
        parts.logo = cached_logo_image(ctx, &parts.symbol, parts.source);
        ChartCapture::new(
            &self.charts[index].chart,
            parts,
            options.scale.factor(),
            portion,
        )
        .map_err(CaptureError::Scene)
    }

    /// Freezes `hit` (some of the charts on screen, `regions`) as they are arranged, from the
    /// corner of the union of all of them, headers included; the image shows `crop` of it, or all of it.
    fn freeze_layout(
        &self,
        ctx: &Context,
        hit: &[&Region],
        regions: &[Region],
        crop: Option<Rect>,
        options: SnapshotOptions,
    ) -> Result<Capture, CaptureError> {
        let origin = union(regions.iter().map(|region| region.body));
        let shift = -origin.min.to_vec2();
        let charts = hit
            .iter()
            .map(|region| {
                Ok((
                    self.freeze_chart(ctx, region.index, None, options)?,
                    region.frame.translate(shift),
                ))
            })
            .collect::<Result<Vec<_>, CaptureError>>()?;
        let focused = self.resolved_focused_id();
        Ok(Capture::Layout(LayoutCapture {
            charts,
            size: origin.size(),
            crop: crop.map(|crop| crop.translate(shift)),
            focused: hit
                .iter()
                .position(|region| Some(self.charts[region.index].id) == focused)
                .unwrap_or(0),
        }))
    }

    /// Freezes the part of the charts `selection` (in window points) covers. Within one chart it
    /// is that chart's portion: the selection counted from the snapshot frame's corner, which the
    /// capture clamps to the plot (the axes are always drawn, so a selection that takes in an
    /// axis keeps it and one that does not still shows it, inside the same size). Across charts
    /// it is the layout, with the selection as its crop. Runs on the UI thread and only reads the
    /// workspace.
    pub(super) fn capture_portion(
        &self,
        ctx: &Context,
        selection: Rect,
        regions: &[Region],
    ) -> Result<Capture, CaptureError> {
        let options = self.snapshot_prefs().options();
        let hit: Vec<&Region> = regions
            .iter()
            .filter(|region| overlaps(region.frame, selection))
            .collect();
        match hit.as_slice() {
            [] => Err(CaptureError::NothingSelected),
            [only] => {
                let covered = selection.intersect(only.frame);
                if covered.width() < MIN_SIDE || covered.height() < MIN_SIDE {
                    return Err(CaptureError::NothingSelected);
                }
                let portion = covered.translate(-only.frame.min.to_vec2());
                self.freeze_chart(ctx, only.index, Some(portion), options)
                    .map(Capture::Single)
            }
            several => self.freeze_layout(ctx, several, regions, Some(selection), options),
        }
    }

    /// Freezes the whole of chart `chart_id`: the Studio's Full chart.
    pub(super) fn capture_full(
        &self,
        ctx: &Context,
        chart_id: u64,
    ) -> Result<Capture, CaptureError> {
        let index = self.chart_index(chart_id).ok_or(CaptureError::NoChart)?;
        if !self.charts[index].is_market() {
            return Err(CaptureError::NoMarketChart);
        }
        self.freeze_chart(ctx, index, None, self.snapshot_prefs().options())
            .map(Capture::Single)
    }

    /// Freezes every market chart as the window arranges them: the Studio's Entire layout.
    pub(super) fn capture_layout(&self, ctx: &Context) -> Result<Capture, CaptureError> {
        let regions = self.portion_regions();
        if regions.is_empty() {
            return Err(CaptureError::NotLaidOut);
        }
        let all: Vec<&Region> = regions.iter().collect();
        self.freeze_layout(ctx, &all, &regions, None, self.snapshot_prefs().options())
    }

    /// Freezes the whole of chart `index` with its title above it.
    pub(super) fn capture_titled(
        &self,
        ctx: &Context,
        index: usize,
        options: SnapshotOptions,
    ) -> Result<Capture, CaptureError> {
        let regions = self.portion_regions();
        let region = regions
            .iter()
            .find(|region| region.index == index)
            .ok_or(CaptureError::NotLaidOut)?;
        let only = std::slice::from_ref(region);
        self.freeze_layout(ctx, &[region], only, None, options)
    }
}
