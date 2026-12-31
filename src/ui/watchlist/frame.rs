//! A single host for right-side panels. Only the placement changes. The view
//! continues to own its filters, selection, requests and close command.
//! Other lanes can use `panel` around their existing body and `head` inside it.
use crate::i18n::tr;
use crate::ui::{
    accessibility,
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Align, Id, Layout, Rect, Sense, Ui, Vec2, pos2, vec2};

const TAG: &str = "right-side-panel";
const OVERLAY_RECT_TAG: &str = "right-side-panel-overlay-rect";
const HEADER: f32 = 40.;
const BUTTON: f32 = 25.;

fn overlay_rect_key(parent: egui::ViewportId) -> Id {
    Id::unique((OVERLAY_RECT_TAG, parent))
}

/// Clears the recorded overlay sidebar rect for this viewport before drawing right-side panels.
pub(crate) fn reset_overlay_rect(ctx: &egui::Context) {
    let key = overlay_rect_key(ctx.viewport_id());
    ctx.data_mut(|data| data.remove::<Rect>(key));
}

/// Returns the union of all right-side overlay panel rects painted in this viewport during the
/// current frame, if any.
pub(crate) fn overlay_rect(ctx: &egui::Context) -> Option<Rect> {
    let key = overlay_rect_key(ctx.viewport_id());
    ctx.data(|data| data.get_temp::<Rect>(key))
}

fn record_overlay_rect(ctx: &egui::Context, rect: Rect) {
    if !rect.is_positive() {
        return;
    }
    let key = overlay_rect_key(ctx.viewport_id());
    ctx.data_mut(|data| {
        let merged = match data.get_temp::<Rect>(key) {
            Some(existing) => existing.union(rect),
            None => rect,
        };
        data.insert_temp(key, merged);
    });
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Place {
    #[default]
    Docked,
    Overlay,
    Window,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Transition {
    Detach,
    Dock,
}

/// Result of drawing a panel inside a tab's sidebar or overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome<R> {
    /// Kept in the tab (docked or overlay) and ran its body.
    Shown(R),
    /// User clicked "Open in a window". The sidebar placement has been reset to Docked.
    Detach(R),
    /// Overlay was dismissed outside its content (Escape or replaced by another overlay).
    Closed,
}

/// Result of drawing a panel inside its own detached tab/window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowOutcome<R> {
    /// Remained open in its detached tab/window.
    Shown(R),
    /// User clicked "Dock in sidebar" in the detached panel header.
    Dock(R),
}

/// One overlay at a time per parent viewport. A later overlay dismisses its
/// predecessor. Docked panels and detached windows can be open together.
#[derive(Clone, Copy)]
struct Host {
    key: Id,
    overlay: Id,
    place: Place,
    parent: egui::ViewportId,
}

impl Host {
    fn transition_key(self) -> Id {
        self.key.with("transition")
    }

    fn select(self, ctx: &egui::Context, place: Place) {
        let stored = match place {
            Place::Overlay => Place::Overlay,
            Place::Docked | Place::Window => Place::Docked,
        };
        ctx.data_mut(|data| {
            if stored == Place::Overlay {
                data.insert_temp(self.overlay, self.key);
            } else if data.get_temp::<Id>(self.overlay) == Some(self.key) {
                data.remove::<Id>(self.overlay);
            }
            data.insert_temp(self.key, stored);
        });
        ctx.request_repaint_of(self.parent);
    }

    fn request(self, ctx: &egui::Context, transition: Transition) {
        ctx.data_mut(|data| data.insert_temp(self.transition_key(), transition));
        ctx.request_repaint_of(self.parent);
    }

    fn clear_transition(self, ctx: &egui::Context) {
        ctx.data_mut(|data| data.remove::<Transition>(self.transition_key()));
    }

    fn take_transition(self, ctx: &egui::Context) -> Option<Transition> {
        ctx.data_mut(|data| {
            let transition = data.get_temp::<Transition>(self.transition_key());
            if transition.is_some() {
                data.remove::<Transition>(self.transition_key());
            }
            transition
        })
    }

    fn open(self, ctx: &egui::Context) -> bool {
        self.place != Place::Overlay
            || ctx.data(|d| d.get_temp::<Id>(self.overlay)) == Some(self.key)
    }
}

pub(crate) fn chrome() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::chrome())
        .inner_margin(egui::Margin::ZERO)
}

/// Widths here are the pane's preferred, minimum and maximum widths, excluding
/// the tool rail. Older panel ids remain valid so a saved resize survives.
pub(crate) fn dock(id: Id, [preferred, min, max]: [f32; 3]) -> egui::Panel {
    egui::Panel::right(id)
        .resizable(true)
        .default_size(preferred)
        .size_range(min..=max)
        .frame(chrome())
}

/// Renders a panel inside its own detached `TabWindow` tab (below the tab strip).
pub(crate) fn window<R>(
    ui: &mut Ui,
    id: Id,
    mut body: impl FnMut(&mut Ui) -> R,
) -> WindowOutcome<R> {
    let ctx = ui.ctx().clone();
    let parent = ctx.viewport_id();
    let host = Host {
        key: id.with(("window-placement", parent)),
        overlay: Id::NULL,
        place: Place::Window,
        parent,
    };
    host.clear_transition(&ctx);
    let inner = egui::CentralPanel::default()
        .frame(chrome())
        .show(ui, |ui| {
            let info = egui::UiStackInfo::default().with_tag_value(TAG, host);
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).ui_stack_info(info));
            child.set_clip_rect(child.clip_rect().intersect(child.max_rect()));
            child.set_min_size(child.available_size());
            body(&mut child)
        })
        .inner;
    if host.take_transition(&ctx) == Some(Transition::Dock) {
        WindowOutcome::Dock(inner)
    } else {
        WindowOutcome::Shown(inner)
    }
}

/// Draws a panel docked in the sidebar or floating as an overlay in the tab.
/// `Outcome::Detach` means the user clicked "Open in a window"; the caller
/// hands the panel off to the root-synced deferred viewport host and clears its
/// docked state. `Outcome::Closed` means an overlay was dismissed externally.
pub(crate) fn panel<R>(
    ui: &mut Ui,
    id: Id,
    sizes: [f32; 3],
    body: impl FnMut(&mut Ui) -> R,
) -> Outcome<R> {
    panel_with_width(ui, id, sizes, None, body).0
}

/// Like [`panel`], optionally forcing `exact_width` while docked (for per-list remembered widths)
/// and returning the docked panel's measured width (`None` while floating as an overlay).
pub(crate) fn panel_with_width<R>(
    ui: &mut Ui,
    id: Id,
    sizes: [f32; 3],
    exact_width: Option<f32>,
    mut body: impl FnMut(&mut Ui) -> R,
) -> (Outcome<R>, Option<f32>) {
    let ctx = ui.ctx().clone();
    let parent = ctx.viewport_id();
    let key = id.with(("placement", parent));
    let place = match ctx.data(|d| d.get_temp::<Place>(key)).unwrap_or_default() {
        Place::Overlay => Place::Overlay,
        Place::Docked | Place::Window => Place::Docked,
    };
    let host = Host {
        key,
        parent,
        overlay: Id::unique((TAG, "overlay", parent)),
        place,
    };
    if !host.open(&ctx) {
        host.select(&ctx, Place::Docked);
        return (Outcome::Closed, None);
    }
    host.clear_transition(&ctx);
    let mut draw = |ui: &mut Ui| {
        let info = egui::UiStackInfo::default().with_tag_value(TAG, host);
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(id).ui_stack_info(info));
        child.set_clip_rect(child.clip_rect().intersect(child.max_rect()));
        child.set_min_size(child.available_size());
        body(&mut child)
    };
    let (inner, escaped, measured_width, overlay_bounds) = match host.place {
        Place::Docked | Place::Window => {
            let mut panel = dock(id, sizes);
            if let Some(width) = exact_width {
                panel = panel.exact_size(width);
            }
            let out = panel.show(ui, |ui| {
                // The tagged child does not allocate in its parent. Claim
                // the resized width here so egui remembers it next frame.
                ui.take_available_width();
                draw(ui)
            });
            (out.inner, false, Some(out.response.rect.width()), None)
        }
        Place::Overlay => {
            let bounds = ui.available_rect_before_wrap();
            let size = vec2(
                sizes[0].max(340.).min(bounds.width().max(1.)),
                bounds.height().max(1.),
            );
            let origin = bounds.right_top() - vec2(size.x, 0.);
            let area_rect = Rect::from_min_size(origin, size);
            let area = egui::Area::new(key.with("overlay"))
                .order(egui::Order::Middle)
                .movable(false)
                .constrain(false)
                .fixed_pos(origin)
                .default_size(size);
            // egui releases text focus at the start of the Escape frame.
            // A focused field, menu or dialog gets the first Escape.
            let focus = key.with("has-focus");
            let occupied = || {
                egui::Popup::is_any_open(&ctx)
                    || ctx.egui_wants_keyboard_input()
                    || ctx.memory(|m| m.top_modal_layer().is_some())
            };
            let can_escape =
                !occupied() && !ctx.data(|d| d.get_temp::<bool>(focus).unwrap_or(false));
            let out = area.show(&ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                let rect = Rect::from_min_size(ui.min_rect().min, size);
                ui.painter().rect_filled(rect, 0., theme::chrome());
                ui.painter().vline(
                    rect.left(),
                    rect.y_range(),
                    egui::Stroke::new(1., theme::separator()),
                );
                draw(ui)
            });
            let busy = occupied();
            ctx.data_mut(|d| d.insert_temp(focus, busy));
            let escaped = can_escape
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
            (out.inner, escaped, None, Some(area_rect))
        }
    };
    if host.take_transition(&ctx) == Some(Transition::Detach) {
        // Reset sidebar placement so reopening in the sidebar always docks cleanly.
        host.select(&ctx, Place::Docked);
        return (Outcome::Detach(inner), measured_width);
    }
    if escaped {
        host.select(&ctx, Place::Docked);
        (Outcome::Closed, None)
    } else {
        if let Some(rect) = overlay_bounds {
            record_overlay_rect(&ctx, rect);
        }
        (Outcome::Shown(inner), measured_width)
    }
}

fn mounted(ui: &Ui) -> Option<Host> {
    ui.stack()
        .iter()
        .find_map(|s| s.tags().get_downcast::<Host>(TAG))
        .copied()
}

fn placement_buttons(ui: &Ui) -> usize {
    match mounted(ui).map(|h| h.place) {
        Some(Place::Window) => 1,
        Some(_) => 2,
        None => 0,
    }
}

/// Number of placement controls mounted for this view (0 when unmounted, 1 in a detached window,
/// 2 when docked or floating as an overlay).
pub(crate) fn controls_count(ui: &Ui) -> usize {
    placement_buttons(ui)
}

/// Extra room for the placement controls alongside an existing button.
pub(crate) fn controls_width(ui: &Ui) -> f32 {
    placement_buttons(ui) as f32 * (BUTTON + ui.spacing().item_spacing.x)
}

/// Draw just the placement controls alongside an existing mode selector.
/// A standalone view has no host and therefore no unavailable buttons.
pub(crate) fn controls(ui: &mut Ui) {
    controls_sized(ui, BUTTON);
}

/// Like [`controls`], sizing each icon button to `size` (for compact headers such as Watchlist).
pub(crate) fn controls_sized(ui: &mut Ui, size: f32) {
    let Some(host) = mounted(ui) else {
        return;
    };
    if host.place != Place::Window
        && icons::button(
            ui,
            Icon::ArrowUpRightSquare,
            size,
            theme::text_secondary(),
            tr!("Open in a window"),
        )
        .clicked()
    {
        host.request(ui.ctx(), Transition::Detach);
    }
    let pinned = host.place == Place::Docked;
    let label = if pinned {
        tr!("Show over chart")
    } else {
        tr!("Dock in sidebar")
    };
    if icons::button(
        ui,
        Icon::Pin,
        size,
        if pinned {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
        label,
    )
    .clicked()
    {
        if host.place == Place::Window {
            host.request(ui.ctx(), Transition::Dock);
        } else {
            host.select(
                ui.ctx(),
                if pinned {
                    Place::Overlay
                } else {
                    Place::Docked
                },
            );
        }
    }
}

/// The common title row. `tools` gets the right-to-left strip left over after
/// the close, window and dock buttons. Reserve what the view's own controls
/// need before clipping the title. The optional market has a row of its own.
pub(crate) fn head(
    ui: &mut Ui,
    icon: Icon,
    title: &str,
    close: &str,
    market: &str,
    tools_width: f32,
    tools: impl FnOnce(&mut Ui),
) -> bool {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), HEADER), Sense::hover());
    let right = r.right() - 7.;
    let count = 1 + placement_buttons(ui);
    let end = (right - count as f32 * BUTTON - tools_width).max(r.left() + 33.);
    let icon_rect = Rect::from_center_size(pos2(r.left() + 18., r.center().y), Vec2::splat(15.));
    icons::paint(ui.painter(), icon_rect, icon, theme::text_secondary());
    let label = r.with_min_x(icon_rect.right() + 5.).with_max_x(end - 4.);
    let g = kit::galley(
        ui,
        title,
        13.,
        kit::SEMIBOLD,
        theme::text_primary(),
        label.width().max(2.),
    );
    ui.painter_at(label).galley(
        pos2(label.left(), label.center().y - g.size().y / 2.),
        g,
        theme::text_primary(),
    );
    accessibility::label(
        ui.interact(label, ui.scope_id().with("side-title"), Sense::hover()),
        title,
    )
    .on_hover_text(title);
    let region = r.with_min_x(end).with_max_x(right);
    let mut strip = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(region)
            .layout(Layout::right_to_left(Align::Center)),
    );
    strip.spacing_mut().item_spacing.x = 0.;
    let closed = icons::button(
        &mut strip,
        Icon::Xmark,
        BUTTON,
        theme::text_secondary(),
        close,
    )
    .clicked();
    controls(&mut strip);
    tools(&mut strip);
    if !market.is_empty() {
        kit::panel_divider(ui);
        let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 31.), Sense::hover());
        let g = kit::galley(
            ui,
            market,
            11.5,
            kit::MEDIUM,
            theme::text_secondary(),
            (r.width() - 24.).max(2.),
        );
        ui.painter_at(r).galley(
            pos2(r.left() + 12., r.center().y - g.size().y / 2.),
            g,
            theme::text_secondary(),
        );
        response.on_hover_text(market);
    }
    closed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Clicker;
    use std::cell::Cell;

    #[test]
    fn placement_moves_the_same_view_and_only_a_free_escape_closes_an_overlay() {
        let mut screen = Clicker::new(vec2(780., 620.));
        let place = Cell::new(Place::Docked);
        let closed = Cell::new(false);
        let detached = Cell::new(false);
        let mut text = String::from("filter this panel");
        let mut view = |ui: &mut Ui| {
            if closed.get() {
                return;
            }
            if detached.get() {
                match window(ui, Id::unique("first"), |ui| {
                    place.set(mounted(ui).unwrap().place);
                    head(ui, Icon::List, "First", "Dismiss", "", 0., |_| {});
                    ui.text_edit_singleline(&mut text);
                }) {
                    WindowOutcome::Shown(()) => {}
                    WindowOutcome::Dock(()) => detached.set(false),
                }
                return;
            }
            match panel(ui, Id::unique("first"), [320., 220., 480.], |ui| {
                place.set(mounted(ui).unwrap().place);
                head(ui, Icon::List, "First", "Dismiss", "", 0., |_| {});
                ui.text_edit_singleline(&mut text);
                ui.menu_button("Options", |ui| {
                    ui.label("Choice");
                });
            }) {
                Outcome::Shown(()) => {}
                Outcome::Detach(()) => detached.set(true),
                Outcome::Closed => closed.set(true),
            }
        };
        // Let the screen settle before opening the dock. A repaint between
        // seeing the first frame and pressing its menu must not lose the hit.
        screen.frame(vec![], &mut |_| {});
        screen.frame(vec![], &mut view);
        let options = screen.rects_of("Options")[0].center();
        screen.frame(vec![], &mut view);
        screen.click_at(options, &mut view);
        assert!(screen.popup_open());
        screen.press_key(egui::Key::Escape, &mut view);
        assert!(!screen.popup_open());
        screen.press_key(egui::Key::Escape, &mut view);
        assert!(!closed.get());
        screen.click("Show over chart", &mut view);
        assert_eq!(place.get(), Place::Overlay);
        screen.click_text("filter this panel", &mut view);
        assert!(screen.context().egui_wants_keyboard_input());
        screen.press_key(egui::Key::Escape, &mut view);
        assert!(!closed.get());
        screen.click_text("Options", &mut view);
        assert!(screen.popup_open());
        screen.press_key(egui::Key::Escape, &mut view);
        assert!(!screen.popup_open());
        assert!(!closed.get());
        screen.click("Dock in sidebar", &mut view);
        assert_eq!(place.get(), Place::Docked);
        screen.click("Open in a window", &mut view);
        assert!(detached.get());
        screen.frame(vec![], &mut view);
        assert_eq!(place.get(), Place::Window);
        screen.click("Dock in sidebar", &mut view);
        assert!(!detached.get());
        screen.frame(vec![], &mut view);
        assert_eq!(place.get(), Place::Docked);
        screen.click("Show over chart", &mut view);
        screen.press_key(egui::Key::Escape, &mut view);
        assert!(closed.get());
        closed.set(false);
        screen.frame(vec![], &mut view);
        assert_eq!(place.get(), Place::Docked);
    }

    #[test]
    fn detaching_from_overlay_resets_sidebar_placement_to_docked() {
        let mut screen = Clicker::new(vec2(780., 620.));
        let place = Cell::new(Place::Docked);
        let detached = Cell::new(false);
        let mut view = |ui: &mut Ui| {
            if detached.get() {
                return;
            }
            match panel(ui, Id::unique("reset-test"), [320., 220., 480.], |ui| {
                place.set(mounted(ui).unwrap().place);
                head(ui, Icon::List, "First", "Dismiss", "", 0., |_| {});
            }) {
                Outcome::Detach(()) => detached.set(true),
                Outcome::Shown(()) | Outcome::Closed => {}
            }
        };
        screen.frame(vec![], &mut |_| {});
        screen.frame(vec![], &mut view);
        screen.click("Show over chart", &mut view);
        screen.frame(vec![], &mut view);
        assert_eq!(place.get(), Place::Overlay);
        screen.click("Open in a window", &mut view);
        assert!(detached.get());
        // Reopening in the sidebar must start docked, never stuck in overlay or window.
        detached.set(false);
        screen.frame(vec![], &mut view);
        assert_eq!(place.get(), Place::Docked);
    }

    #[test]
    fn replacing_an_overlay_dismisses_only_its_predecessor_in_that_viewport() {
        let ctx = egui::Context::default();
        let host = |key: &str, parent| Host {
            key: Id::unique((key, parent)),
            parent,
            overlay: Id::unique((TAG, "overlay", parent)),
            place: Place::Overlay,
        };
        let first = host("first", egui::ViewportId::ROOT);
        let other = host("first", egui::ViewportId::from_hash_of("other"));
        let second = host("second", egui::ViewportId::ROOT);
        first.select(&ctx, Place::Overlay);
        other.select(&ctx, Place::Overlay);
        assert!(first.open(&ctx));
        second.select(&ctx, Place::Overlay);
        assert!(!first.open(&ctx));
        first.select(&ctx, Place::Docked);
        assert!(second.open(&ctx));
        assert!(other.open(&ctx));
    }
}
