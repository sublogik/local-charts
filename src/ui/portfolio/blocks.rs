//! Shared amounts, statistics sections and their aligned value rows.
//! Fixed-height rows keep the table steady as new quotes arrive.
use crate::model::portfolio::format::Tone;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, REGULAR, SEMIBOLD};
use crate::ui::portfolio::overview::hero::text;
use crate::ui::portfolio::table::tone_option;
use crate::ui::theme;
use eframe::egui::{
    self, Align2, Color32, Galley, Pos2, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, pos2, vec2,
};
use std::sync::Arc;

pub(super) const CARD_HEIGHT: f32 = 82.;
pub(super) const WIDE_MIN: f32 = 940.;
pub(super) const SIDE_WIDTH: f32 = 400.;

/// A panel's padding, its title row and the gap under it.
const PANEL_PADDING: f32 = 16.0;
const PANEL_HEADER: f32 = 27.0;
const PANEL_GAP: f32 = 12.0;
/// The least space between a panel's title and what its header holds.
const PANEL_HEADER_GAP: f32 = 12.0;

/// One line of text at an SF weight, laid out so it can be measured before it is placed.
pub(super) fn line(ui: &Ui, text: &str, size: f32, weight: f32, color: Color32) -> Arc<Galley> {
    kit::galley(ui, text, size, weight, color, 4_000.0)
}

pub(super) fn draw(ui: &Ui, at: Pos2, galley: &Arc<Galley>) {
    ui.painter()
        .galley(at, galley.clone(), Color32::PLACEHOLDER);
}

/// Paints `text` anchored at `pos`; returns the rect it covers.
pub(super) fn text_at(
    ui: &Ui,
    pos: Pos2,
    anchor: Align2,
    text: &str,
    size: f32,
    weight: f32,
    color: Color32,
) -> Rect {
    let galley = line(ui, text, size, weight, color);
    let rect = anchor.anchor_size(pos, galley.size());
    draw(ui, rect.min, &galley);
    rect
}

pub(super) fn caption_color() -> Color32 {
    theme::text_secondary()
}

/// The tone's colour, or `fallback` when there is none (zero, unknown, or values hidden).
pub(crate) fn tone_or(tone: Option<Tone>, fallback: Color32) -> Color32 {
    tone_option(tone).unwrap_or(fallback)
}

fn dividers(ui: &Ui, rect: Rect) {
    let stroke = Stroke::new(1., theme::separator());
    ui.painter()
        .hline(rect.x_range(), rect.bottom() - 0.5, stroke);
    ui.painter()
        .vline(rect.right() - 0.5, rect.y_range(), stroke);
}

/// A panel: fixed outer height, a title row with an optional trailing control, then content.
/// Because the height is given, two panels in a row end level whatever they hold.
pub(super) fn panel(
    ui: &mut Ui,
    content_height: f32,
    icon: Icon,
    title: &str,
    content: impl FnOnce(&mut Ui, &mut Ui),
) {
    let height = panel_height(content_height);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    dividers(ui, rect);
    let inner = rect.shrink(PANEL_PADDING);
    let header = inner.with_max_y(inner.top() + PANEL_HEADER);
    let icon_area = Rect::from_center_size(
        pos2(header.left() + 8., header.center().y),
        Vec2::splat(16.),
    );
    icons::paint(ui.painter(), icon_area, icon, theme::text_secondary());
    let title = kit::galley_fitted(
        ui,
        title,
        kit::size::HEADLINE,
        SEMIBOLD,
        theme::text_primary(),
        (header.width() * 0.58 - 20.).max(1.),
    );
    let start = pos2(
        icon_area.right() + 8.,
        header.center().y - title.size().y / 2.,
    );
    let title = {
        let bounds = Rect::from_min_size(start, title.size());
        draw(ui, start, &title);
        bounds
    };
    // What the header holds sits right of the title and never over it: its room is what is left.
    let mut header_ui = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(
                pos2(title.right() + PANEL_HEADER_GAP, header.top()),
                header.right_bottom(),
            ))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let body = Rect::from_min_size(
        pos2(inner.left(), header.bottom() + PANEL_GAP),
        vec2(inner.width(), content_height),
    );
    let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body));
    body_ui.set_clip_rect(
        body.expand2(vec2(PANEL_PADDING, 0.0))
            .intersect(ui.clip_rect()),
    );
    content(&mut header_ui, &mut body_ui);
}

/// The outer height of a [`panel`] whose content is `content_height` tall.
pub(super) fn panel_height(content_height: f32) -> f32 {
    PANEL_PADDING * 2.0 + PANEL_HEADER + PANEL_GAP + content_height
}

pub(super) fn band(ui: &mut Ui, height: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    dividers(ui, rect);
    rect
}

/// Two columns of the given widths, tops level, with `gap` between. Both share `shared`, which
/// each takes in turn.
pub(super) fn split<T>(
    ui: &mut Ui,
    widths: [f32; 2],
    gap: f32,
    shared: &mut T,
    left: impl FnOnce(&mut Ui, &mut T),
    right: impl FnOnce(&mut Ui, &mut T),
) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            vec2(widths[0], 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(widths[0]);
                left(ui, shared);
            },
        );
        ui.allocate_ui_with_layout(
            vec2(widths[1], 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(widths[1]);
                right(ui, shared);
            },
        );
    });
}

pub struct StatCard<'a> {
    pub title: &'a str,
    pub value: String,
    pub tone: Option<Tone>,
    pub caption: Option<String>,
    /// Quieter value when there is nothing to report yet.
    pub placeholder: bool,
    pub icon: Option<Icon>,
}

impl<'a> StatCard<'a> {
    pub fn new(title: &'a str, value: String) -> Self {
        Self {
            title,
            value,
            tone: None,
            caption: None,
            placeholder: false,
            icon: None,
        }
    }

    pub fn tone(mut self, tone: Option<Tone>) -> Self {
        self.tone = tone;
        self
    }

    pub fn caption(mut self, caption: Option<String>) -> Self {
        self.caption = caption;
        self
    }

    pub fn placeholder(mut self, placeholder: bool) -> Self {
        self.placeholder = placeholder;
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
}

fn stat_card(ui: &mut Ui, card: &StatCard) {
    let rect = band(ui, CARD_HEIGHT);
    let area = rect.shrink2(vec2(if rect.width() > 230. { 20. } else { 12. }, 10.));
    let quiet = caption_color();
    let mut heading = area;
    if area.width() >= 170.
        && let Some(icon) = card.icon
    {
        let icon_rect = Rect::from_min_size(area.left_top(), Vec2::splat(14.));
        icons::paint(ui.painter(), icon_rect, icon, quiet);
        heading.min.x += 20.;
    }
    text(
        ui,
        heading,
        Align2::LEFT_TOP,
        card.title,
        kit::size::SUBHEADLINE,
        REGULAR,
        quiet,
    );
    let ink = if card.placeholder {
        quiet
    } else {
        tone_or(card.tone, theme::text_primary())
    };
    text(
        ui,
        area,
        Align2::LEFT_CENTER,
        &card.value,
        18.,
        SEMIBOLD,
        ink,
    );
    if let Some(caption) = &card.caption {
        text(
            ui,
            area,
            Align2::LEFT_BOTTOM,
            caption,
            kit::size::CAPTION,
            REGULAR,
            tone_or(card.tone, quiet),
        );
    }
    ui.interact(rect, ui.scope_id().with(card.title), Sense::hover())
        .on_hover_ui(|ui| {
            ui.weak(card.title);
            ui.strong(&card.value);
            if let Some(caption) = &card.caption {
                ui.label(caption);
            }
        });
}

pub(super) fn grid(ui: &mut Ui, cards: &[StatCard]) {
    let across = if ui.available_width() < 710. { 2 } else { 4 };
    ui.columns(across, |columns| {
        for (index, card) in cards.iter().enumerate() {
            stat_card(&mut columns[index % across], card);
        }
    });
}
