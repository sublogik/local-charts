//! The Studio's window: a modal that previews the image, restyles and reframes it, and exports
//! it. Immediate mode: [`show`] is given what the workspace knows ([`Input`]) and answers with
//! what the user did ([`Action`]s) and how much room the preview had ([`Output`]); it keeps no
//! state of its own beyond what egui remembers (focus, a drag in progress), makes no thread and
//! never touches the configuration. The workspace applies the actions and draws again.
//!
//! The image keeps its own space. Options scroll independently beside it (below in a very
//! narrow window). The actual PNG dimensions and export actions stay in the footer.

mod footer;
mod preview;
mod swatches;
mod toolbar;

use crate::i18n::tr;
use crate::model::chart::snapshot::framing::{Dial, Step};
use crate::model::chart::snapshot::studio::{
    Area, AspectRatio, Background, Include, StudioConfig, Style,
};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, SEMIBOLD, sheet, size};
use crate::ui::theme;
use eframe::egui::{self, Id, TextureId, Vec2, pos2, vec2};

/// The widest the window gets, in points.
pub const MAX_WIDTH: f32 = 1120.0;
/// The tallest the window gets, in points.
pub const MAX_HEIGHT: f32 = 900.0;
/// The share of the screen the window may take across and down.
const SCREEN_SHARE: f32 = 0.92;
/// The margin inside the window at its left and right.
pub const PAD: f32 = 20.0;
/// The least the preview is given, however small the screen.
const MIN_PREVIEW: f32 = 140.0;
const HEADER_HEIGHT: f32 = 52.0;

/// How the image leaves the Studio.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Export {
    Download,
    CopyImage,
}

/// Something the user did that the workspace is to carry out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// The close button or Escape.
    Close,
    /// An area picked. Portion goes back to the chart to select (also when it is already the
    /// area); the others take a new picture of the live workspace.
    SetArea(Area),
    SetStyle(Style),
    SetSize(AspectRatio),
    SetBackground(Background),
    SetInclude(Include),
    /// A dial dragged to a value.
    DragDial(Dial, f64),
    /// A dial's drag ended: near 1× it lands on 1×.
    ReleaseDial,
    /// A key moved a dial one step up (`sign` positive) or down.
    StepDial(Dial, Step, i8),
    ResetDial(Dial),
    /// The preview dragged: how far the pointer has travelled since it went down, in points of
    /// the image (not of the screen).
    DragPreview(Vec2),
    ReleasePreview,
    /// An arrow key on the preview: the picture moves one step across (positive: right) and down
    /// (positive: down).
    NudgePreview {
        across: i8,
        down: i8,
    },
    /// Home, 0 or a double-click on the preview: the position goes back, the dials stay.
    ResetPosition,
    /// Reset view: the dials and the position.
    ResetView,
    Export(Export),
}

impl Action {
    /// Whether the action reframes the picture (the dials, the drag and Reset view), which only
    /// a single chart can have.
    pub fn is_framing(&self) -> bool {
        matches!(
            self,
            Self::DragDial(..)
                | Self::ReleaseDial
                | Self::StepDial(..)
                | Self::ResetDial(_)
                | Self::DragPreview(_)
                | Self::ReleasePreview
                | Self::NudgePreview { .. }
                | Self::ResetPosition
                | Self::ResetView
        )
    }
}

/// A picture of the image as the pipeline last made it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Image {
    pub texture: TextureId,
    /// Its size in pixels.
    pub pixels: [usize; 2],
    /// The size in points of the composition it shows, which is what a drag on it is measured in
    /// (the image may be from before the last change, so this is its own).
    pub composition: Vec2,
}

/// What stands in the preview.
#[derive(Clone, Copy, Debug)]
pub struct Preview<'a> {
    /// The latest picture; none until the first is made.
    pub image: Option<Image>,
    /// Why there will be none, in words; none while it is simply being made.
    pub failure: Option<&'a str>,
}

/// What the workspace tells the window each frame.
pub struct Input<'a> {
    pub symbol: Option<&'a str>,
    /// Wall-clock time of this capture, not the last bar or the last preview paint.
    pub frozen_at: i64,
    pub config: &'a StudioConfig,
    /// The areas on offer, in order.
    pub areas: &'a [Area],
    pub has_indicators: bool,
    pub has_drawings: bool,
    /// The dials and the drag act on this capture: one chart, not an arrangement of several.
    pub reframable: bool,
    pub preview: Preview<'a>,
    /// The summary line of the footer, or why there is no image to describe.
    pub summary: Result<&'a str, &'a str>,
    /// An export of this window's is being made, and which.
    pub exporting: Option<Export>,
    pub can_export: bool,
}

/// What a frame of the window reports.
#[derive(Debug, Default)]
pub struct Output {
    pub actions: Vec<Action>,
    /// A drag of the preview or of a ruler is under way: the preview may be drawn coarser until
    /// it ends.
    pub interacting: bool,
    /// The room the preview image may take, in pixels: what to draw it at to be crisp.
    pub preview_pixels: (u32, u32),
}

/// The window's size on a screen of `screen` points.
pub fn window_size(screen: Vec2) -> Vec2 {
    vec2(
        (screen.x * SCREEN_SHARE).min(MAX_WIDTH),
        (screen.y * SCREEN_SHARE).min(MAX_HEIGHT),
    )
}

/// Draws the window and says what the user did.
pub fn show(ctx: &egui::Context, id: Id, input: &Input<'_>) -> Output {
    let size = window_size(ctx.content_rect().size());
    let mut output = Output::default();
    let (_, escaped) = sheet::show_escapable(ctx, id, size.x, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        header(ui, size.x, input, &mut output);
        let height = (size.y - HEADER_HEIGHT - footer::BAR_HEIGHT).max(MIN_PREVIEW);
        let (body, _) = ui.allocate_exact_size(vec2(size.x, height), egui::Sense::hover());
        let mut well = body;
        let mut side = body;
        let line = egui::Stroke::new(1., theme::separator());
        ui.painter().hline(body.x_range(), body.top(), line);
        if size.x >= 660. {
            well.max.x -= toolbar::WIDTH;
            side.min.x = well.right();
            ui.painter().vline(side.left(), side.y_range(), line);
        } else {
            well.max.y = well.top() + (height * 0.52).max(MIN_PREVIEW).min(height - 60.);
            side.min.y = well.bottom();
            ui.painter().hline(body.x_range(), side.top(), line);
        }
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(well));
        preview::show(&mut child, input, well.width(), well.height(), &mut output);
        toolbar::show(ui, side.shrink2(vec2(PAD, 6.)), input, &mut output);
        footer::bar(ui, input, size.x, &mut output);
    });
    if escaped {
        output.actions.push(Action::Close);
    }
    output
}

fn header(ui: &mut egui::Ui, width: f32, input: &Input<'_>, output: &mut Output) {
    let (row, _) = ui.allocate_exact_size(vec2(width, HEADER_HEIGHT), egui::Sense::hover());
    let title = kit::galley(
        ui,
        tr!("Screenshot Studio"),
        size::TITLE2,
        SEMIBOLD,
        theme::text_primary(),
        f32::INFINITY,
    );
    let icon =
        egui::Rect::from_center_size(pos2(row.left() + PAD + 9., row.center().y), vec2(18., 18.));
    crate::ui::icons::paint(ui.painter(), icon, Icon::Camera, theme::text_primary());
    let x = icon.right() + 12.;
    let end = x + title.size().x + 20.;
    ui.painter().galley(
        pos2(x, row.center().y - title.size().y / 2.),
        title,
        theme::text_primary(),
    );
    let area = input.config.area.label();
    let detail = match input.symbol {
        Some(symbol) => format!("{symbol}   ·   {area}"),
        None => area.to_owned(),
    };
    let detail = kit::galley(
        ui,
        &detail,
        size::BODY,
        kit::REGULAR,
        theme::text_secondary(),
        f32::INFINITY,
    );
    if end + detail.size().x < row.right() - PAD - 40. {
        ui.painter().galley(
            pos2(end, row.center().y - detail.size().y / 2.),
            detail,
            theme::text_secondary(),
        );
    }
    let close = egui::Rect::from_center_size(
        pos2(row.right() - PAD + 4.0 - 14.0, row.center().y),
        vec2(28.0, 28.0),
    );
    if kit::hover_button(
        ui,
        close,
        Id::unique("studio-close"),
        Icon::Xmark,
        tr!("Close"),
        true,
        true,
    )
    .clicked()
    {
        output.actions.push(Action::Close);
    }
}

#[cfg(test)]
mod gallery_tests;
#[cfg(test)]
mod rig;
#[cfg(test)]
mod tests;
