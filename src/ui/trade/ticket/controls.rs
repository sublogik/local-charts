use super::*;
use crate::i18n::tr;
use crate::ui::{accessibility, theme};
use egui::{Align2, Color32, Key, PointerButton, Response, Sense, vec2};

pub(super) fn title(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(kit::text(
            text,
            kit::size::HEADLINE,
            kit::SEMIBOLD,
            theme::text_primary(),
        ))
        .wrap(),
    );
}

pub(super) fn caption(ui: &mut Ui, text: &str) {
    line(ui, text, theme::text_secondary());
}

pub(super) fn line(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(egui::Label::new(kit::text(text, kit::size::CALLOUT, kit::REGULAR, color)).wrap());
}

pub(super) fn pair(ui: &mut Ui, name: &str, value: &str) {
    ui.columns(2, |cols| {
        caption(&mut cols[0], name);
        cols[1].with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
            line(ui, value, theme::text_primary())
        });
    });
}

/// A tight, equal-width button for header quotes and presets. Keep the whole
/// number visible even where the enclosing panel is narrower than a sheet.
pub(super) fn button(
    ui: &mut Ui,
    label: &str,
    width: f32,
    tint: Option<Color32>,
    enabled: bool,
) -> Response {
    button_with_quote(ui, label, width, tint, enabled, false)
}

/// The chart quotes can use a second line within their existing hit area.
pub(super) fn button_with_quote(
    ui: &mut Ui,
    label: &str,
    width: f32,
    tint: Option<Color32>,
    enabled: bool,
    compact_quote: bool,
) -> Response {
    let enabled = enabled && ui.is_enabled();
    let size = vec2(width.max(1.), if tint.is_some() { 26. } else { 23. });
    let (rect, response) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let response = accessibility::label(response, label).on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::NotAllowed
    });
    if ui.is_rect_visible(rect) {
        let color = tint.unwrap_or_else(theme::text_primary);
        let strength = if response.is_pointer_button_down_on() {
            0.24
        } else if response.hovered() && enabled {
            0.18
        } else if tint.is_some() {
            0.11
        } else {
            0.06
        };
        ui.painter()
            .rect_filled(rect, 6., theme::with_alpha(color, strength));
        let color = if enabled {
            color
        } else {
            theme::text_tertiary()
        };
        let mut galley = kit::galley_fitted(
            ui,
            label,
            kit::size::CALLOUT,
            kit::MEDIUM,
            color,
            (width - 6.).max(1.),
        );
        if compact_quote
            && galley.size().y < kit::size::CALLOUT
            && let Some((_, price)) = label.rsplit_once(' ')
        {
            // Keep the same spoken name. Never wrap in the middle of a number
            // or let a partial price displace the complete one-line quote.
            for font in [kit::size::CAPTION, 9., 8.] {
                let lines =
                    kit::galley_rows(ui, label, font, kit::MEDIUM, color, (width - 4.).max(1.), 2);
                if !lines.elided
                    && lines.size().y <= rect.height()
                    && lines.rows.len() == 2
                    && lines.rows[1]
                        .glyphs
                        .iter()
                        .map(|glyph| glyph.chr)
                        .eq(price.chars())
                {
                    galley = lines;
                    break;
                }
            }
        }
        let pos = Align2::CENTER_CENTER
            .anchor_size(rect.center(), galley.size())
            .min;
        ui.painter().galley(pos, galley, color);
        if response.has_focus() {
            kit::focus::paint_ring(ui.painter(), rect, 6.);
        }
    }
    response
}

pub(super) fn blocks_input(ctx: &egui::Context) -> bool {
    ctx.input(|i| {
        !i.focused
            || i.raw.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: Key::Enter | Key::Escape,
                        pressed: true,
                        ..
                    }
                )
            })
    })
}

pub(super) fn blocked(ui: &Ui) -> bool {
    blocks_input(ui.ctx())
}

pub(super) fn explicit(response: &Response) -> bool {
    response.enabled()
        && response.clicked_by(PointerButton::Primary)
        && !blocks_input(&response.ctx)
}

/// A full-width field can have a short list of choices. Size the popup
/// from the choices, independent of the space left on the form.
pub(super) fn picker(
    ui: &mut Ui,
    width: f32,
    labels: &[impl AsRef<str>],
    selected: usize,
    enabled: bool,
    hint: &str,
) -> Option<usize> {
    let enabled = enabled && ui.is_enabled() && !labels.is_empty();
    let response = kit::picker_trigger(
        ui,
        width.max(1.),
        kit::outline::HEIGHT,
        labels.get(selected).map(AsRef::as_ref),
        hint,
        enabled,
    );
    let id = egui::Popup::default_response_id(&response);
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    if !enabled || !(open || response.clicked()) {
        return None;
    }
    let mut chosen = None;
    kit::fitted_menu(ui, &response, egui::RectAlign::BOTTOM_START, labels, |ui| {
        egui::ScrollArea::vertical()
            .max_height((ui.ctx().content_rect().height() - 22.).clamp(32., 320.))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (i, label) in labels.iter().enumerate() {
                    let row = kit::menu_row(
                        ui,
                        kit::MenuRow {
                            checked: selected == i,
                            ..kit::MenuRow::new(label.as_ref())
                        },
                    );
                    if selected == i && !open {
                        row.scroll_to_me(Some(egui::Align::Center));
                    }
                    if row.clicked() {
                        chosen = Some(i);
                        ui.close();
                    }
                }
            });
    });
    chosen
}

pub(super) fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    selected: &mut T,
    options: &[T],
    label: fn(T) -> &'static str,
    width: f32,
) -> bool {
    let labels = options.iter().map(|v| label(*v)).collect::<Vec<_>>();
    let index = options
        .iter()
        .position(|v| v == selected)
        .unwrap_or(options.len());
    if let Some(i) = picker(
        ui,
        width,
        &labels,
        index,
        !options.is_empty(),
        label(*selected),
    ) {
        *selected = options[i];
        return true;
    }
    false
}

pub(super) fn segments<T: Copy + PartialEq>(ui: &mut Ui, selected: &mut T, items: &[(T, &str)]) {
    let width = ui.available_width();
    let cell = (width - 4.) / items.len().max(1) as f32;
    let fits = items.iter().all(|(_, label)| {
        kit::galley(
            ui,
            label,
            kit::size::SUBHEADLINE + 1.,
            kit::SEMIBOLD,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x + 5.
            <= cell
    });
    if fits {
        kit::segmented_filling(ui, ui.next_auto_id(), items, selected, width);
    } else {
        // Long translations can exceed an equal share even when the control fits.
        let choices = items
            .iter()
            .map(|(v, t)| kit::Segment::new(*v, t))
            .collect::<Vec<_>>();
        if kit::segments_width(ui, &choices) <= width {
            kit::segmented(ui, ui.next_auto_id(), items, selected);
        } else {
            let labels = items.iter().map(|(_, text)| *text).collect::<Vec<_>>();
            let current = items
                .iter()
                .position(|(value, _)| value == selected)
                .unwrap_or(items.len());
            if let Some(i) = picker(ui, width, &labels, current, !items.is_empty(), "") {
                *selected = items[i].0;
            }
        }
    }
}

pub(super) fn field(ui: &mut Ui, value: &mut String, width: f32, hint: &str) -> Response {
    let edit = kit::TextEdit::singleline(value)
        .char_limit(32)
        .hint_text(hint.to_owned())
        .desired_width((width - 10.).max(1.))
        .min_size(vec2((width - 10.).max(1.), 22.));
    let response = ui.add(edit);
    // Arrow keys step this field. Without the filter egui also transfers
    // focus to a nearby button, so the next Return could change order type.
    if response.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                },
            )
        });
    }
    response
}

pub(super) fn price(
    ui: &mut Ui,
    raw: &mut String,
    label: &str,
    bands: &[Band],
    start: Option<Number>,
    focus: bool,
) {
    ui.horizontal(|ui| {
        let spacing = ui.spacing().item_spacing.x;
        let room = ui.available_width();
        let w = room * 0.34;
        ui.allocate_ui(vec2(w, 23.), |ui| caption(ui, label));
        let response = field(ui, raw, room - w - 48. - 3. * spacing, "—");
        if focus {
            response.request_focus();
            response.scroll_to_me(Some(egui::Align::Center));
        }
        let key = |key| response.has_focus() && ui.input(|i| i.key_pressed(key));
        let down = key(Key::ArrowDown);
        let up = key(Key::ArrowUp);
        let minus = button(ui, "−", 24., None, true).clicked();
        let plus = button(ui, "+", 24., None, true).clicked();
        if down || up || minus || plus {
            let value = if raw.is_empty() {
                start.and_then(|n| snap(bands, n))
            } else {
                positive(raw).and_then(|n| step(bands, n, plus || up))
            };
            if let Some(n) = value {
                *raw = n.normalize().to_string();
            }
        }
    });
}

pub(super) fn side_color(side: Side) -> Color32 {
    match side {
        Side::Buy => theme::up(),
        Side::Sell => theme::down(),
    }
}

pub(super) fn protection(ui: &mut Ui, s: &Snapshot, p: &Position) {
    let exits = p.committed();
    let over = exits > p.held.abs();
    let short = p.protected < p.held.abs();
    let text = if over {
        tr!(
            "Exits {exits} exceed position {held}",
            exits = exits,
            held = p.held.abs()
        )
    } else {
        tr!(
            "Protected {covered} / {held}",
            covered = p.protected,
            held = p.held.abs()
        )
    };
    let color = if over {
        kit::RED
    } else if short {
        kit::ORANGE
    } else {
        theme::text_secondary()
    };
    line(ui, &format!("{text} · {}", labels::clock(s, p.at)), color);
}

pub(super) fn mode_rule(ui: &mut Ui, s: &Snapshot) {
    if s.book.identity.account.environment == Some(Environment::Live) {
        crate::ui::broker::badge::rule(ui);
    }
}

pub(super) fn badge(ui: &mut Ui, s: &Snapshot) {
    let color = if s.book.identity.account.environment == Some(Environment::Live) {
        kit::ORANGE
    } else {
        theme::text_secondary()
    };
    ui.label(kit::text(
        labels::environment(s),
        kit::size::SUBHEADLINE,
        kit::BOLD,
        color,
    ));
}
