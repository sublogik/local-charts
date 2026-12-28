//! The Auto toggle and price-scale menu where the axes meet. Both read the live
//! price viewport, including changes from gestures and the right-click menu.
use crate::i18n::{tr, tr_c};
use crate::model::chart::price_scale::PriceScaleMode;
use crate::ui::icons::{self, Icon};
use crate::ui::{accessibility, theme};
use eframe::egui::{
    Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rect, Role, Sense, Ui, Vec2,
};

const BUTTON: f32 = 20.0;
/// Space kept between the button and the axes' lines.
const MARGIN: f32 = 2.0;
/// The corner is left empty below this: the button would crowd the axes.
const MIN_CELL: f32 = 18.0;

/// The id of a chart's button, which the menu it opens hangs from.
pub fn id(chart_id: u64) -> Id {
    Id::unique(("scale-menu", chart_id))
}

/// The corner cell under the price scale, above the script panes.
pub fn corner(plot: Rect, main: Rect) -> Option<Rect> {
    let cell = super::price_text::PriceAxis::new(plot, main).band(plot.bottom(), main.bottom());
    (cell.width() >= MIN_CELL && cell.height() >= MIN_CELL && plot.width() > 0.0).then_some(cell)
}

/// Where the button sits in `cell`: centred, and shrunk with a cell that is smaller than it.
fn button_rect(cell: Rect) -> Rect {
    let side = BUTTON
        .min(cell.width() - 2.0 * MARGIN)
        .min(cell.height() - 2.0 * MARGIN);
    Rect::from_center_size(cell.center(), Vec2::splat(side.max(0.0)))
}

pub enum Pick {
    Menu(Pos2),
    ToggleAuto,
}

const AUTO_FONT: f32 = 10.5;

fn auto_label() -> &'static str {
    tr_c!("price scale button", "Auto")
}

/// Reserve both hit areas when laying out the price labels. Sessions keep
/// their own width next to the plot. Neither button covers a time label.
pub fn width(painter: &Painter) -> f32 {
    let label = painter.layout_no_wrap(
        auto_label().to_owned(),
        FontId::proportional(AUTO_FONT),
        Color32::WHITE,
    );
    label.size().x.ceil() + 8.0 + BUTTON + 2.0 * MARGIN
}

/// The menu always stays on the outside edge. If space runs out during a
/// resize, leave the complete menu accessible even without its shortcut.
pub(super) fn split(cell: Rect, left: bool) -> (Option<Rect>, Rect) {
    let inner = cell.shrink(MARGIN);
    if inner.width() < BUTTON + 16.0 {
        return (None, button_rect(cell));
    }
    let mut auto = inner;
    let x = if left {
        auto.set_left(inner.left() + BUTTON);
        inner.left() + BUTTON * 0.5
    } else {
        auto.set_right(inner.right() - BUTTON);
        inner.right() - BUTTON * 0.5
    };
    let h = BUTTON.min(inner.height());
    let auto = Rect::from_center_size(auto.center(), Vec2::new(auto.width(), h));
    let gear = Rect::from_center_size(Pos2::new(x, inner.center().y), Vec2::new(BUTTON, h));
    (Some(auto), gear)
}

fn auto_help(on: bool, free: bool) -> &'static str {
    if !on {
        tr!(
            "Auto is off. Drag in any direction. Click Auto or double-click the price scale to fit the visible bars again."
        )
    } else if free {
        tr!(
            "Auto is on. Prices fit the visible bars. Free panning is enabled, so dragging vertically switches to manual scaling."
        )
    } else {
        tr!(
            "Auto is on. Prices fit the visible bars as you pan horizontally. Drag the price scale or click Auto to pan freely."
        )
    }
}

fn auto_button(ui: &mut Ui, id: Id, rect: Rect, on: bool, free: bool) -> bool {
    let help = auto_help(on, free);
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_ui(|ui| {
            ui.set_max_width(254.0);
            ui.label(help);
        });
    let response = accessibility::selected_as(response, Role::CheckBox, help, on);
    let hover = response.hovered() || response.has_focus();
    let fill = if response.is_pointer_button_down_on() || (hover && on) {
        theme::ink(40)
    } else if on || hover {
        theme::ink(22)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    let ink = if on || hover {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let font = FontId::proportional(AUTO_FONT);
    let label = if ui
        .painter()
        .layout_no_wrap(auto_label().to_owned(), font.clone(), ink)
        .size()
        .x
        <= rect.width()
    {
        auto_label()
    } else {
        tr_c!("short price scale button", "A")
    };
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, label, font, ink);
    response.clicked()
}

/// What the button says about the scale it is for.
pub struct ScaleButton {
    /// The mode chosen for the chart.
    pub mode: PriceScaleMode,
    /// Whether prices grow downward on the chart.
    pub inverted: bool,
    /// Whether the frame is drawn on a logarithmic map. A chosen Logarithmic that is not could
    /// not be: the view holds a price at or below zero, which has no logarithm.
    pub logarithmic_drawn: bool,
}

impl ScaleButton {
    fn waiting_for_prices(&self) -> bool {
        self.mode.is_logarithmic() && !self.logarithmic_drawn
    }

    fn tooltip(&self) -> String {
        if self.waiting_for_prices() {
            tr!("Price scale: Logarithmic, shown linear while a price is at or below zero")
                .to_owned()
        } else {
            tr!("Price scale: {mode}", mode = self.mode.label())
        }
    }
}

pub fn show(
    ui: &mut Ui,
    id: Id,
    cell: Rect,
    state: &ScaleButton,
    left: bool,
    auto: bool,
    free: bool,
) -> Option<Pick> {
    let (toggle, rect) = split(cell, left);
    let toggled = toggle.is_some_and(|r| auto_button(ui, id.with("auto"), r, auto, free));
    if rect.width() < 12.0 {
        return None;
    }
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(state.tooltip());
    let response = accessibility::label(response, state.tooltip());
    let fill = if response.has_focus() || response.is_pointer_button_down_on() {
        theme::ink(26)
    } else if response.hovered() {
        theme::ink(14)
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 5.0, fill);
    // A scale other than the plain one is set apart by a stronger ink, not by a colour: the
    // accent belongs to selection and data, and this is a control.
    let ink = if state.mode == PriceScaleMode::Regular && !state.inverted {
        theme::text_secondary()
    } else {
        theme::text_primary()
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(rect.width() * 0.66)),
        Icon::PriceScale,
        ink,
    );

    if toggled {
        Some(Pick::ToggleAuto)
    } else {
        response.clicked().then_some(Pick::Menu(rect.center()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    fn plot() -> Rect {
        Rect::from_min_size(Pos2::new(0.0, 0.0), vec2(700.0, 400.0))
    }

    fn main() -> Rect {
        Rect::from_min_max(Pos2::ZERO, Pos2::new(760.0, 428.0))
    }

    #[test]
    fn a_corner_too_small_for_the_button_is_left_empty_or_shrinks_it() {
        // A hairline of axis, a chart without a plot, a time axis squeezed to nothing.
        let narrow = Rect::from_min_max(Pos2::ZERO, Pos2::new(708.0, 428.0));
        assert!(corner(plot(), narrow).is_none());
        let flat = Rect::from_min_max(Pos2::ZERO, Pos2::new(760.0, 404.0));
        assert!(corner(plot(), flat).is_none());
        assert!(corner(Rect::from_min_size(Pos2::ZERO, Vec2::ZERO), main()).is_none());
        // Just fitting: the button shrinks with the cell, never past it.
        let tight = Rect::from_min_max(Pos2::new(700.0, 400.0), Pos2::new(730.0, 420.0));
        let button = button_rect(tight);
        assert!(tight.contains_rect(button));
        assert!(button.width() < BUTTON);
    }

    #[test]
    fn a_logarithmic_choice_that_cannot_be_drawn_says_so() {
        let ok = ScaleButton {
            mode: PriceScaleMode::Logarithmic,
            inverted: false,
            logarithmic_drawn: true,
        };
        assert!(!ok.waiting_for_prices());
        assert_eq!(ok.tooltip(), "Price scale: Logarithmic");
        let blocked = ScaleButton {
            logarithmic_drawn: false,
            ..ok
        };
        assert!(blocked.waiting_for_prices());
        assert!(blocked.tooltip().contains("linear"));
        // Only a logarithm can wait for prices.
        let percent = ScaleButton {
            mode: PriceScaleMode::Percent,
            inverted: false,
            logarithmic_drawn: false,
        };
        assert!(!percent.waiting_for_prices());
    }
}
