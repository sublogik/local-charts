//! Portfolio sheets share a scrollable body. The action row always stays in
//! the window, including at high display scales and with long translations.
use crate::i18n::tr;
use crate::ui::{kit, theme};
use eframe::egui::{self, Context, Margin, Ui, Vec2};

pub(super) fn size(ctx: &Context, preferred: Vec2) -> Vec2 {
    Vec2::new(
        preferred.x.min((ctx.content_rect().width() - 18.).max(1.)),
        kit::sheet::fit_height(ctx, preferred.y).max(1.),
    )
}

fn padding(ui: &Ui) -> i8 {
    if ui.available_width() < 420. {
        12
    } else {
        kit::sheet::INSET
    }
}

pub(super) fn heading(ui: &mut Ui, title: &str, subtitle: &str) {
    ui.add(
        egui::Label::new(kit::text(
            title,
            kit::size::TITLE2 + 1.,
            kit::SEMIBOLD,
            theme::text_primary(),
        ))
        .wrap(),
    );
    if !subtitle.is_empty() {
        ui.add_space(4.);
        ui.add(
            egui::Label::new(kit::text(
                subtitle,
                kit::size::BODY,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
    }
}

pub(super) enum Action {
    Accept,
    Cancel,
}

pub(super) struct Buttons<'a> {
    pub accept: &'a str,
    pub cancel: &'a str,
}

impl<'a> Buttons<'a> {
    pub fn new(accept: &'a str) -> Self {
        Self {
            accept,
            cancel: tr!("Cancel"),
        }
    }

    fn stacked(&self, ui: &Ui) -> bool {
        let width = |s: &str, weight| {
            kit::galley(
                ui,
                s,
                kit::size::BODY,
                weight,
                theme::text_primary(),
                f32::INFINITY,
            )
            .size()
            .x + 28.
        };
        width(self.accept, kit::SEMIBOLD)
            + width(self.cancel, kit::REGULAR)
            + 10.
            + 2. * padding(ui) as f32
            > ui.available_width()
    }

    pub fn height(&self, ui: &Ui) -> f32 {
        if self.stacked(ui) { 88. } else { 52. }
    }

    pub fn show(&self, ui: &mut Ui, enabled: bool, busy: bool) -> Option<Action> {
        let stacked = self.stacked(ui);
        let mut action = None;
        ui.separator();
        egui::Frame::new()
            .inner_margin(Margin::symmetric(padding(ui), 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let mut button = |ui: &mut Ui, primary: bool| {
                    let width = if stacked { ui.available_width() } else { 0. };
                    let (label, style, enabled) = if primary {
                        (self.accept, kit::FooterButton::Primary, enabled && !busy)
                    } else {
                        (self.cancel, kit::FooterButton::Secondary, !busy)
                    };
                    if kit::footer_button(ui, label, style, enabled, width).clicked() {
                        action = Some(if primary {
                            Action::Accept
                        } else {
                            Action::Cancel
                        });
                    }
                };
                if stacked {
                    button(ui, true);
                    ui.add_space(8.);
                    button(ui, false);
                } else {
                    ui.horizontal(|ui| {
                        button(ui, false);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            button(ui, true)
                        });
                    });
                }
            });
        action
    }
}

pub(super) fn body(ui: &mut Ui, height: f32, add: impl FnOnce(&mut Ui, f32)) {
    let inset = padding(ui);
    egui::ScrollArea::vertical()
        .min_scrolled_height(0.)
        .max_height(height.max(1.))
        .auto_shrink([false, true])
        .show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(Margin::symmetric(inset, 16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    add(ui, (height - 32.).max(1.));
                });
        });
}

/// Prefer names. Keep every category accessible as a bare icon where even the names won't fit.
pub(super) fn tabs<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: egui::Id,
    items: &[kit::TabItem<T>],
    selected: &mut T,
) {
    use crate::ui::{accessibility, icons};
    use egui::{Rect, Sense, Stroke, pos2, vec2};
    if items.is_empty() {
        return;
    }
    let labels: Vec<_> = items
        .iter()
        .map(|item| {
            kit::galley(
                ui,
                item.title,
                kit::size::SUBHEADLINE,
                kit::SEMIBOLD,
                egui::Color32::PLACEHOLDER,
                f32::INFINITY,
            )
        })
        .collect();
    let total: f32 = labels.iter().map(|label| label.size().x).sum();
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::hover());
    let room = (row.width() - total) / items.len() as f32;
    let icons_only = room < 12.;
    ui.painter().hline(
        row.x_range(),
        row.bottom() - 0.5,
        Stroke::new(1., theme::separator()),
    );
    let mut x = row.left();
    for (i, (item, label)) in items.iter().zip(labels).enumerate() {
        let width = if icons_only {
            row.width() / items.len() as f32
        } else {
            label.size().x + room
        };
        let rect = Rect::from_min_size(pos2(x, row.top()), vec2(width, row.height()));
        x = rect.right();
        let active = *selected == item.value;
        let response = accessibility::selected_as(
            ui.interact(rect, id.with(i), Sense::click()),
            egui::Role::Tab,
            item.title,
            active,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            *selected = item.value;
        }
        let color = if active || response.hovered() || response.has_focus() {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        if response.has_focus() || response.hovered() {
            ui.painter()
                .rect_filled(rect.shrink(2.), 4., theme::ink(14));
        }
        if icons_only {
            icons::paint(
                ui.painter(),
                Rect::from_center_size(rect.center(), Vec2::splat(16.)),
                item.icon,
                color,
            );
            response.on_hover_text(item.title);
        } else {
            ui.painter()
                .galley(rect.center() - label.size() / 2., label, color);
        }
        if active {
            ui.painter().hline(
                rect.x_range().shrink(4.),
                rect.bottom() - 1.,
                Stroke::new(2., color),
            );
        }
    }
}

pub(super) fn notice(ctx: &Context, id: egui::Id, title: &str, message: &str) -> bool {
    let size = size(ctx, Vec2::new(380., 440.));
    let (closed, escaped) = kit::sheet::show_escapable(ctx, id, size.x, |ui| {
        body(ui, size.y - 58., |ui, _| heading(ui, title, message));
        let mut clicked = false;
        kit::sheet::footer(ui, |ui| {
            clicked =
                kit::footer_button(ui, tr!("OK"), kit::FooterButton::Primary, true, 72.).clicked();
        });
        clicked
    });
    closed || escaped
}
