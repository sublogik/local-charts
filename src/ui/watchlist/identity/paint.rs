//! Paint the same identity in a row, the company header and the editors.
use super::Identity;
use crate::i18n::tr;
use crate::model::watchlist::WatchlistInstrument;
use crate::ui::watchlist::{company::Company, values::Reading};
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Color32, Rect, Ui, Vec2, pos2};

#[derive(Clone, Copy)]
pub(in crate::ui::watchlist) enum Place {
    Row { live: bool },
    Company { pinned: bool, chart: bool },
}

/// Paint a single label in the space still available. The next piece starts
/// after the label's actual end, including any ellipsis.
fn word(ui: &Ui, area: Rect, text: &str, size: f32, weight: f32, color: Color32) -> f32 {
    if area.width() < 10.0 || text.is_empty() {
        return area.left();
    }
    let words = kit::galley(
        ui,
        text,
        size.min((area.height() - 1.).max(10.)),
        weight,
        color,
        area.width(),
    );
    let next = area.left() + words.size().x + 4.;
    ui.painter_at(area).galley(
        pos2(area.left(), area.center().y - words.size().y * 0.5),
        words,
        color,
    );
    next
}

impl Identity {
    pub fn fit_width(&self, ui: &Ui, item: &WatchlistInstrument) -> f32 {
        let labels = self.names(item, None);
        let size = f32::from(self.font_size);
        let width = |s: &str, font, weight| {
            kit::galley(ui, s, font, weight, theme::text_primary(), f32::INFINITY)
                .size()
                .x
        };
        let icons = [
            self.position,
            self.alert,
            self.earnings,
            self.dividend,
            self.status,
        ]
        .into_iter()
        .filter(|&show| show)
        .count();
        let first = width(&labels.first, size, kit::SEMIBOLD) + 13. * icons as f32;
        let extra = [labels.second.as_deref(), labels.exchange]
            .into_iter()
            .flatten()
            .map(|s| 4. + width(s, (size - 1.5).max(10.), kit::REGULAR))
            .sum::<f32>();
        self.slot()
            + 6.
            + if self.subtitle {
                first.max(extra)
            } else {
                first + extra
            }
    }

    /// Rows, the company header and their previews share the same labels,
    /// clipping rules and marks. The caller provides only the data on hand.
    pub(in crate::ui::watchlist) fn paint(
        &self,
        ui: &Ui,
        mut room: Rect,
        reading: &Reading<'_>,
        company: Option<&Company<'_>>,
        place: Place,
        alpha: f32,
    ) {
        use crate::ui::fundamentals::date;
        let names = self.names(reading.item, company.and_then(Company::name));
        let primary = theme::text_primary().gamma_multiply(alpha);
        let secondary = theme::text_secondary().gamma_multiply(alpha);
        let font = f32::from(self.font_size);
        let small = (font - 1.5).max(10.);
        if matches!(place, Place::Company { chart: true, .. })
            && room.width() >= 90.
            && let Some(trend) = reading.trend(30)
        {
            let chart = room.with_min_x(room.right() - (room.width() * 0.25).clamp(32., 62.));
            kit::sparkline::paint_trail(
                ui.painter(),
                chart.shrink2(egui::vec2(1., 5.)),
                Some(&trend),
            );
            room.max.x = chart.left() - 6.;
        }
        let two = self.subtitle && (names.second.is_some() || names.exchange.is_some());
        let top = if two {
            room.with_max_y(room.center().y)
        } else {
            room
        };
        let bottom = room.with_min_y(room.center().y);
        let status = match place {
            Place::Row { live } => {
                if let Some(extended) = reading.quote.and_then(|q| q.extended) {
                    Some(theme::extended_session(extended.session))
                } else {
                    (self.status && live).then(theme::up)
                }
            }
            Place::Company { .. } => None,
        };
        // Keep room for the session marker, even alongside a long name.
        let labels = if status.is_some() && top.width() >= 24. {
            top.with_max_x(top.right() - 10.)
        } else {
            top
        };
        let side = !two && names.second.is_some();
        let first = if side {
            labels.with_max_x(labels.left() + (labels.width() * 0.56).max(32.).min(labels.width()))
        } else {
            labels
        };
        let mut x = word(ui, first, &names.first, font, kit::SEMIBOLD, primary);
        let mut line = top;
        if side && let Some(other) = names.second.as_deref() {
            x = word(
                ui,
                labels.with_min_x(x),
                other,
                small,
                kit::REGULAR,
                secondary,
            );
        }
        if let Some(color) = status
            && x + 6. <= top.right()
        {
            ui.painter().circle_filled(
                pos2(x + 2., top.center().y),
                2.5,
                color.gamma_multiply(alpha),
            );
            x += 9.;
        }
        // No inferred dates. An actual report today and an expected event
        // in the calendar have distinct labels.
        let expected = reading
            .input
            .extra
            .expected
            .and_then(|map| map.get(&reading.key))
            .copied()
            .filter(|day| *day >= reading.input.today);
        let mut mark = |icon, label: &str, index: u8| {
            if x + 10. > top.right() {
                return;
            }
            let rect = Rect::from_center_size(pos2(x + 5., top.center().y), Vec2::splat(10.));
            icons::paint(ui.painter(), rect, icon, secondary);
            let id = ui.scope_id().with(("sidebar-mark", reading.item.id, index));
            let response = ui.interact(rect, id, egui::Sense::hover());
            crate::ui::accessibility::label_as(response, egui::accesskit::Role::Image, label)
                .on_hover_text(label);
            x += 13.;
        };
        if self.position && reading.position().is_some() {
            mark(Icon::Briefcase, tr!("My position"), 0);
        }
        if self.alert && reading.active_alerts() != 0 {
            mark(Icon::Bell, tr!("Alert"), 1);
        }
        if self.earnings {
            if let Some(day) = expected {
                mark(
                    Icon::Calendar,
                    &tr!(
                        "{label}: {value}",
                        label = tr!("Expected earnings"),
                        value = date(day)
                    ),
                    2,
                );
            } else if company.is_some_and(Company::reported_today) {
                mark(
                    Icon::Calendar,
                    &tr!(
                        "{label}: {value}",
                        label = tr!("Last earnings report"),
                        value = date(reading.input.today)
                    ),
                    2,
                );
            }
        }
        if self.dividend
            && let Some(day) = company.and_then(Company::next_ex_date)
        {
            mark(
                Icon::Banknote,
                &tr!(
                    "{label}: {value}",
                    label = tr!("Next ex-dividend date"),
                    value = date(day)
                ),
                3,
            );
        }
        if matches!(place, Place::Company { pinned: true, .. }) {
            let pinned = tr!("Pinned");
            let label = kit::galley(ui, pinned, 10., kit::MEDIUM, secondary, f32::INFINITY);
            if x + label.size().x + 20. < top.right() {
                line.max.x -= label.size().x + 5.;
                let origin = pos2(line.right(), top.center().y - label.size().y / 2.);
                let chip = Rect::from_min_size(origin, label.size()).expand2(egui::vec2(3., 1.));
                ui.painter().rect_stroke(
                    chip,
                    3.,
                    egui::Stroke::new(1., theme::separator()),
                    egui::StrokeKind::Outside,
                );
                ui.painter().galley(origin, label, secondary);
                line.max.x -= 7.;
            }
        }
        if two {
            if let Some(second) = names.second.as_deref() {
                let after = word(ui, bottom, second, small, kit::REGULAR, secondary);
                if bottom.right() - after > line.right() - x {
                    line = bottom;
                    x = after;
                }
            } else {
                line = bottom;
                x = bottom.left();
            }
        }
        if let Some(venue) = names.exchange
            && venue != names.first.as_ref()
            && (line.left() == x
                || kit::galley(
                    ui,
                    venue,
                    small.min(11.),
                    kit::REGULAR,
                    secondary,
                    f32::INFINITY,
                )
                .size()
                .x <= line.right() - x)
        {
            word(
                ui,
                line.with_min_x(x),
                venue,
                small.min(11.),
                kit::REGULAR,
                secondary,
            );
        }
    }
}
