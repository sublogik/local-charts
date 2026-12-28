//! Shortcuts to local saved screens and the built-in preset list. Opening a pin
//! changes the same controls as the menu and never initiates a scan.
use super::*;
use crate::model::screener::PinnedScreen;

pub(super) fn star(
    ui: &Ui,
    prefs: &mut Preferences,
    pin: PinnedScreen,
    rect: Rect,
    visible: bool,
    from_rail: bool,
) {
    let selected = prefs.pinned_screens.contains(&pin);
    let label = if selected {
        tr!("Unpin screen")
    } else {
        tr!("Pin screen")
    };
    let button = hit(ui, rect, ("star-screen", from_rail, &pin), label).on_hover_text(label);
    if visible || selected || button.hovered() || button.has_focus() {
        hover(ui, &button);
        let (glyph, ink) = if selected {
            (Icon::StarFill, theme::text_primary())
        } else {
            (Icon::Star, theme::text_secondary())
        };
        icon(ui, rect.center().x, rect.center().y, 15., glyph, ink);
    }
    if button.clicked() {
        prefs.toggle_screen_pin(pin);
    }
}

pub(in super::super) fn show(ui: &mut Ui, prefs: &mut Preferences, view: &mut View) {
    if prefs.pinned_screens.is_empty() {
        return;
    }
    let available = prefs
        .pinned_screens
        .iter()
        .filter_map(|pin| {
            let (label, current) = match pin {
                PinnedScreen::Saved(name) if prefs.saved.contains_key(name) => {
                    (name.as_str(), view.screens.current.as_ref() == Some(name))
                }
                PinnedScreen::Preset(p) => (
                    preset_name(*p),
                    view.screens.current.is_none() && prefs.preset == *p,
                ),
                _ => return None,
            };
            Some((pin, label, current))
        })
        .collect::<Vec<_>>();
    if available.is_empty() {
        return;
    }
    let bounds = strip(ui, 34.);
    let inner = bounds.shrink2(vec2(12., 0.));
    let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    bar.set_clip_rect(ui.clip_rect().intersect(inner));
    let mut open = None;
    let mut remove = None;
    egui::ScrollArea::horizontal()
        .id_salt("pinned-screens")
        .auto_shrink([false, true])
        .show(&mut bar, |ui| {
            ui.horizontal(|ui| {
                for (pin, label, active) in available {
                    let weight = if active { kit::SEMIBOLD } else { kit::MEDIUM };
                    let ink = if active {
                        theme::text_primary()
                    } else {
                        theme::text_secondary()
                    };
                    let text = kit::galley(ui, label, 12.5, weight, ink, 158.);
                    let (r, _) =
                        ui.allocate_exact_size(vec2(text.size().x + 41., 30.), Sense::hover());
                    let close = at(r.right() - 23., r.center().y, 21., 22.);
                    let item = hit(ui, r.with_max_x(close.left()), ("open-screen", pin), label);
                    if item.clicked() {
                        open = Some(pin.clone());
                    }
                    if text.elided {
                        item.clone().on_hover_text(label);
                    }
                    let x = hit(ui, close, ("unpin-screen", pin), tr!("Unpin screen"))
                        .on_hover_text(tr!("Unpin screen"));
                    if x.clicked() {
                        remove = Some(pin.clone());
                    }
                    if active || item.hovered() || item.has_focus() || x.hovered() {
                        ui.painter().rect_filled(
                            r.shrink(2.),
                            4.,
                            theme::ink(if active { 23 } else { 13 }),
                        );
                    }
                    let at = pos2(r.left() + 10., r.center().y - text.size().y * 0.5);
                    ui.painter().galley(at, text, ink);
                    icon(
                        ui,
                        close.center().x,
                        close.center().y,
                        11.,
                        if x.hovered() || x.has_focus() {
                            Icon::Xmark
                        } else {
                            Icon::StarFill
                        },
                        if x.hovered() {
                            theme::text_primary()
                        } else {
                            theme::text_tertiary()
                        },
                    );
                    ui.add_space(4.);
                }
            });
        });
    if let Some(pin) = remove {
        prefs.toggle_screen_pin(pin);
    }
    match open {
        Some(PinnedScreen::Preset(p)) => {
            view.screens.current = None;
            prefs.preset = p;
            view.desk = Default::default();
        }
        Some(PinnedScreen::Saved(name)) => {
            let entries = prefs.saved.clone();
            if let Some(screen) = entries.get(&name) {
                view.screens
                    .open(&name, screen, prefs, &mut view.desk, &mut view.section);
            }
        }
        None => {}
    }
    rule(ui, bounds);
}
