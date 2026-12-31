//! The buttons of a card's header in the grid, the same on a market chart and on a portfolio card:
//! the star beside the title and the cross in the top right corner.

use super::{ChartCardAction, WatchlistMembership};
use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use eframe::egui::{self, Color32, Vec2};

/// The centre of a header's first row, from the header's top. A market chart's drag handle, its
/// name and these buttons all stand on it.
pub(in crate::ui) const TITLE_LINE: f32 = 13.0;
/// The side of each button.
pub(in crate::ui) const SIZE: f32 = 22.0;
/// Between the corner and what stands left of it.
const AFTER: f32 = 4.0;
/// Right of the cross, and above it: the same, so the corner reads even.
const INSET: f32 = TITLE_LINE - SIZE / 2.0;

/// How far the corner reaches into a header from its right edge, the gap after it included.
pub(in crate::ui) fn corner_reach(closable: bool) -> f32 {
    corner_width(closable) + AFTER
}

/// Width reserved for the corner buttons (remove cross and/or multi-cell slot-options button).
pub(in crate::ui) fn corner_reach_with(closable: bool, has_slot_menu: bool) -> f32 {
    corner_width_with(closable, has_slot_menu) + AFTER
}

fn corner_width(closable: bool) -> f32 {
    corner_width_with(closable, false)
}

fn corner_width_with(closable: bool, has_slot_menu: bool) -> f32 {
    let count = usize::from(closable) + usize::from(has_slot_menu);
    INSET + count as f32 * SIZE
}

/// Draws the cross of a card that can be removed into a header's right-to-left end. Returns it,
/// when the card has one.
pub(in crate::ui) fn corner(ui: &mut egui::Ui, closable: bool) -> Option<egui::Response> {
    corner_with_slot(ui, closable, None).0
}

/// Draws the corner cross (when `closable`) and the multi-cell slot-options trigger (when
/// `slot_label` is `Some`) in the header's right-to-left corner.
pub(in crate::ui) fn corner_with_slot(
    ui: &mut egui::Ui,
    closable: bool,
    slot_label: Option<&str>,
) -> (Option<egui::Response>, Option<egui::Response>) {
    ui.spacing_mut().item_spacing.x = AFTER;
    let width = corner_width_with(closable, slot_label.is_some());
    ui.allocate_ui_with_layout(
        Vec2::new(width, ui.available_height()),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.add_space(INSET);
            ui.allocate_ui_with_layout(
                Vec2::new(width, SIZE),
                egui::Layout::right_to_left(egui::Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(INSET);
                    let cross = closable.then(|| {
                        icons::button(
                            ui,
                            Icon::Xmark,
                            SIZE,
                            theme::text_secondary(),
                            tr!("Remove Chart"),
                        )
                        // A header is drawn over the plot, whose crosshair cursor would show here.
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                    });
                    let slot = slot_label.map(|access| {
                        let response = icons::button(
                            ui,
                            Icon::ChartGrid,
                            SIZE,
                            theme::text_secondary(),
                            tr!("Slot options"),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                        crate::ui::accessibility::label(response, access)
                    });
                    (cross, slot)
                },
            )
            .inner
        },
    )
    .inner
}

/// The list beside a card's title: a click adds the card to the watchlist or takes it off, as `tip`
/// says, and a right-click picks the lists.
pub(in crate::ui) fn star(
    ui: &mut egui::Ui,
    is_favorite: bool,
    ink: Color32,
    tip: &str,
    watchlists: &[WatchlistMembership],
    action: &mut ChartCardAction,
) -> egui::Response {
    let (icon, color) = if is_favorite {
        (Icon::WatchlistCheck, ink)
    } else {
        (Icon::WatchlistAdd, theme::text_secondary())
    };
    let star =
        icons::button(ui, icon, SIZE, color, tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    star.context_menu(|ui| {
        ui.label(egui::RichText::new(tr!("Add to Watchlist")).small().weak());
        for list in watchlists {
            let mut included = list.contains_market;
            if ui.checkbox(&mut included, list.name.as_ref()).changed() {
                action.watchlist_change = Some((list.id, included));
                ui.close();
            }
        }
    });
    if star.clicked() {
        action.toggle_favorite = true;
    }
    star
}
