//! Only visible rows own text layouts. The immutable order book stays with
//! the reader. A row's display cache never grants permission to edit it.
use super::*;
use crate::i18n::{self, Locale, tr};
use crate::ui::theme;
use controls::{caption, explicit, side_color};
use egui::{Align2, Color32, Galley, Rect, Sense, pos2, vec2};

const STRIDE: f32 = 46.;

struct Row {
    index: usize,
    order: Working,
    text: Arc<Galley>,
    status: Arc<Galley>,
}

#[derive(Default)]
pub(super) struct Cache {
    rows: Vec<Row>,
    #[cfg(test)]
    pub(super) prepared: usize,
    layout: Option<(f32, f32, Locale, jiff::tz::TimeZone)>,
    cancel: Option<Arc<Galley>>,
}

fn label(o: &Working) -> String {
    let name = if o.owner {
        labels::role(o.role)
    } else {
        "EXT".into()
    };
    format!(
        "{name} · {} {} / {} · {}",
        labels::side(o.side),
        o.filled,
        o.total,
        labels::terms(o.terms)
    )
}

impl Cache {
    pub fn visible(&self) -> impl Iterator<Item = &Working> {
        self.rows.iter().map(|r| &r.order)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn prepare(&mut self, ui: &Ui, s: &Snapshot, rect: Rect) {
        let key = (
            rect.width(),
            ui.ctx().pixels_per_point(),
            i18n::current(),
            s.zone.clone(),
        );
        if self.layout.as_ref() != Some(&key) {
            self.clear();
            self.layout = Some(key);
        }
        let clip = rect.intersect(ui.clip_rect());
        if !clip.is_positive() {
            self.rows.clear();
            return;
        }
        let first = ((clip.top() - rect.top()) / STRIDE).floor() as usize;
        let end =
            (((clip.bottom() - rect.top()) / STRIDE).ceil() as usize).min(s.book.orders.len());
        self.rows
            .retain(|r| (first..end).contains(&r.index) && s.book.orders[r.index] == r.order);
        let width = rect.width();
        let galley = |label: &str, width: f32| {
            kit::galley_fitted(
                ui,
                label,
                kit::size::CALLOUT,
                kit::MEDIUM,
                Color32::PLACEHOLDER,
                width.max(1.),
            )
        };
        let cancel = self
            .cancel
            .get_or_insert_with(|| galley(tr!("Cancel order"), width * 0.4));
        let cancel_width = cancel.size().x + 12.;
        for i in first..end {
            if let Err(insert) = self.rows.binary_search_by_key(&i, |r| r.index) {
                #[cfg(test)]
                {
                    self.prepared += 1;
                }
                let order = &s.book.orders[i];
                let description = format!(
                    "{} · {} · {} · {}",
                    labels::status(order.status),
                    labels::duration(s, order.tif),
                    labels::session(order.session),
                    labels::clock(s, order.at)
                );
                self.rows.insert(
                    insert,
                    Row {
                        index: i,
                        order: order.clone(),
                        text: galley(&label(order), width - cancel_width - 15.),
                        status: galley(&description, width - 4.),
                    },
                );
            }
        }
    }
}

impl Ticket {
    pub(super) fn open_rows(&mut self, ui: &mut Ui, s: &Snapshot, actions: &mut Vec<Action>) {
        let b = &s.book;
        ui.horizontal_wrapped(|ui| {
            if kit::push_button(
                ui,
                None,
                tr!("Close position"),
                s.writable(true).is_ok() && b.position.held.abs() >= Number::ONE,
            )
            .clicked()
            {
                actions.push(Action::ClosePosition(b.clone()));
            }
            if kit::push_button(ui, None, tr!("All orders…"), true).clicked() {
                actions.push(Action::AllOrders);
            }
        });
        if b.orders.is_empty() {
            self.rows.clear();
            caption(ui, tr!("No open orders"));
            return;
        }
        let (rect, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), b.orders.len() as f32 * STRIDE),
            Sense::hover(),
        );
        self.rows.prepare(ui, s, rect);
        let Some(cancel) = self.rows.cancel.as_ref() else {
            return;
        };
        let cancel_width = cancel.size().x + 12.;
        let p = ui.painter_at(rect);
        for row in &self.rows.rows {
            let o = &row.order;
            let id = ui
                .scope_id()
                .with(("ibkr_order", o.permanent_id, row.index));
            let y = rect.top() + row.index as f32 * STRIDE;
            let top = Rect::from_min_size(
                pos2(rect.left(), y),
                vec2((rect.width() - cancel_width - 5.).max(1.), 25.),
            );
            let edit = s.owned(o, true).is_ok();
            let color = if o.owner {
                side_color(o.side)
            } else {
                theme::text_secondary()
            };
            let resp = ui.interact(top, id, if edit { Sense::click() } else { Sense::hover() });
            resp.widget_info(|| {
                egui::WidgetInfo::labeled(egui::Role::Button, edit, row.text.text())
            });
            p.rect_filled(
                top,
                5.,
                theme::with_alpha(color, if edit && resp.hovered() { 0.18 } else { 0.08 }),
            );
            p.galley(
                Align2::CENTER_CENTER
                    .anchor_size(top.center(), row.text.size())
                    .min,
                row.text.clone(),
                color,
            );
            let alert = matches!(
                o.status,
                Status::PendingCancel
                    | Status::TriggeredUnfilled
                    | Status::Unconfirmed
                    | Status::IgnoredHours
            );
            p.galley(
                pos2(top.left() + 1., y + 27.),
                row.status.clone(),
                if alert {
                    kit::RED
                } else {
                    theme::text_secondary()
                },
            );
            if edit && explicit(&resp) {
                actions.push(Action::Edit {
                    book: s.book.clone(),
                    order: o.clone(),
                    linked: vec![],
                });
            }
            if s.owned(o, false).is_ok() {
                let hit = Rect::from_min_size(
                    pos2(rect.right() - cancel_width, y),
                    vec2(cancel_width, 25.),
                );
                let x = ui.interact(hit, id.with("cancel"), Sense::click());
                x.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Button, true, tr!("Cancel order"))
                });
                p.galley(
                    Align2::CENTER_CENTER
                        .anchor_size(hit.center(), cancel.size())
                        .min,
                    cancel.clone(),
                    if x.hovered() {
                        kit::RED
                    } else {
                        theme::text_primary()
                    },
                );
                if explicit(&x) {
                    self.overlay.ask_cancel(s, o, false);
                }
                if x.hovered() {
                    x.on_hover_text(tr!("Cancel order"));
                }
            }
        }
    }
}

pub(super) fn snapshot(ui: &mut Ui, s: &Snapshot, rows: &[Working]) {
    for order in rows {
        if ui.cursor().top() >= ui.clip_rect().bottom() {
            break;
        }
        caption(ui, &label(order));
        caption(
            ui,
            &format!(
                "{} · {}",
                labels::status(order.status),
                labels::clock(s, order.at)
            ),
        );
    }
}
