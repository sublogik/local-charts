//! Interactive only. The snapshot painter never needs a Ticket or its data.
mod captions;
mod lines;
mod menus;
mod movement;
#[cfg(test)]
pub(super) mod tests;

use super::controls::*;
use super::*;
use crate::i18n::{tr, tr_n};
use crate::ui::{chart::card::PriceScale, icons::Icon, kit::dialog, theme};
use egui::{Align2, Color32, Key, PointerButton, Rect, Sense, Stroke, pos2, vec2};
pub use lines::TradeBar;
use lines::{Line, Source};
use movement::Drag;

#[derive(Clone, Copy, Debug, Hash)]
enum MarkerButton {
    Cancel,
    Close,
    Add,
}

impl MarkerButton {
    fn hint(self) -> &'static str {
        match self {
            Self::Cancel => tr!("Cancel order"),
            Self::Close => tr!("Close position"),
            Self::Add => tr!("Add exits"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Visibility {
    pub enabled: bool,
    pub position: bool,
    pub entries: bool,
    pub stops: bool,
    pub targets: bool,
    pub trades: bool,
    pub quick: bool,
}

impl Default for Visibility {
    fn default() -> Self {
        Self {
            enabled: true,
            position: true,
            entries: true,
            stops: true,
            targets: true,
            trades: false,
            quick: true,
        }
    }
}

impl Visibility {
    fn visible(self, role: Role) -> bool {
        if !self.enabled {
            return false;
        }
        match role {
            Role::Stop(_) | Role::Master => self.stops,
            Role::Target(_) => self.targets,
            _ => self.entries,
        }
    }
}

#[derive(Default)]
pub(super) struct Overlay {
    cache: lines::Cache,
    captions: captions::Captions,
    drag: Option<Drag>,
    cancel: Option<(Arc<Book>, Working, bool)>,
    context: Option<(Arc<Market>, Option<Number>)>,
    anchors: Vec<Anchor>,
    levels: Vec<(i32, bool)>,
}

impl Overlay {
    pub(super) fn busy(&self) -> bool {
        self.cancel.is_some() || self.drag.is_some()
    }

    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }
    pub(super) fn interrupt(&mut self) {
        self.drag = None;
        self.cancel = None;
    }
    pub(super) fn ask_cancel(&mut self, s: &Snapshot, o: &Working, chart: bool) {
        if s.owned(o, false).is_ok() {
            self.cancel = Some((s.book.clone(), o.clone(), chart));
        }
    }
}

impl Ticket {
    pub fn visibility(&mut self) -> &mut Visibility {
        &mut self.visibility
    }

    pub(super) fn cancel_dialog(&mut self, ui: &mut Ui, s: &Snapshot, actions: &mut Vec<Action>) {
        let Some((before, order, chart)) = self.overlay.cancel.as_ref() else {
            return;
        };
        if !before.same_exposure(&s.book)
            || (*chart && (s.synthetic || !self.visibility.visible(order.role)))
            || s.owned(order, false).is_err()
        {
            self.notice = Some(Issue::Changed);
            self.overlay.cancel = None;
            return;
        }
        let text = if order.group.is_some() {
            tr!("IBKR will cancel the linked order too. The position may lose its stop.")
        } else {
            tr!("This order can still fill until IBKR confirms cancellation.")
        };
        let question = tr_n!(1usize, "Cancel this order?", "Cancel {count} orders?");
        let mut spec = dialog::Dialog::new(
            Icon::ArrowLeftRight,
            kit::ORANGE,
            &question,
            text,
            tr!("Cancel order"),
        );
        spec.cautious = true;
        spec.dismiss = tr!("Back");
        let id = kit::sheet::window_id(
            ui.ctx(),
            ui.scope_id().with(("ibkr_cancel", order.permanent_id)),
        );
        let keyboard = blocked(ui);
        let outcome = dialog::show(ui.ctx(), id, &spec, |ui| {
            badge(ui, s);
            title(ui, &labels::account(&s.book.identity.account));
            caption(
                ui,
                &format!(
                    "{} · {} {} {} · {}",
                    labels::role(order.role),
                    labels::side(order.side),
                    order.total,
                    s.market.contract.symbol,
                    labels::terms(order.terms)
                ),
            );
        });
        if let Some(result) = outcome {
            if result == dialog::Outcome::Accepted && !keyboard {
                actions.push(Action::Cancel {
                    book: s.book.clone(),
                    order: order.clone(),
                });
            }
            self.overlay.cancel = None;
        }
    }

    pub(in crate::ui) fn show_markers(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        plot: Rect,
        scale: &PriceScale,
        trade_x: impl Fn(Time) -> Option<super::TradeBar>,
    ) -> Vec<Action> {
        self.sync(s);
        let mut actions = vec![];
        if matches!(s.state, State::Off | State::Asleep)
            || s.privacy
            || s.market.contract.conid != s.book.conid
            || plot.width() < 80.
            || plot.height() < 30.
            || !plot.is_finite()
        {
            self.overlay.drag = None;
            return actions;
        }
        if self.overlay.drag.as_ref().is_some_and(|d| {
            !d.current(s, &self.draft, self.drag_on_chart, self.visibility)
                || !d.same_scale(plot, scale)
                || !ui.input(|i| i.focused)
        }) {
            self.overlay.drag = None;
            self.notice = Some(Issue::Changed);
        }
        if self.overlay.drag.is_some() && ui.input(|i| i.key_pressed(Key::Escape)) {
            kit::focus::take_escape(ui.ctx());
            self.overlay.drag = None;
        }
        let compact = plot.width() < 420.;
        let split = self.drag_on_chart && plot.width() > 290.;
        // The translated action and the price share this space. Use the same
        // fraction at any width and reserve the other column for active drafts.
        let cap = plot.width() * if split { 0.47 } else { 0.83 };
        self.overlay.captions.begin(ui, s, compact, cap);
        let unresolved = s.unconfirmed();
        if !self.visibility.enabled {
            self.overlay.cache = lines::Cache::default();
            self.overlay.captions.end();
            if unresolved {
                self.overlay.captions.unresolved(ui, s, plot, &mut actions);
            }
            return actions;
        }
        if self.visibility.trades {
            lines::trades(ui, s, plot, scale, trade_x);
        }
        self.overlay.anchors.clear();
        self.overlay.levels.clear();
        let mut space = plot;
        if unresolved {
            space.min.y += 22.;
        }
        let draft = self.drag_on_chart.then_some(&self.draft);
        let lines = self.overlay.cache.get(s, draft);
        let p = ui.painter_at(plot);
        // Paint every level first so that a later stop cannot strike out a label.
        let capacity = (space.height() / 22.) as usize;
        let mut used = [0, 0];
        for (index, line) in lines.iter().enumerate() {
            match line.source {
                Source::Position if !self.visibility.position => continue,
                Source::Working(i)
                    if !self.visibility.visible(line.role)
                        && s.book.orders[i].status != Status::Unconfirmed =>
                {
                    continue;
                }
                _ => (),
            }
            let y = scale.y(to_f64(line.price));
            if !y.is_finite() || y < plot.top() || y > plot.bottom() {
                continue;
            }
            let tint = line.color(s);

            let opacity = if matches!(s.state, State::Loading | State::Lost(_)) {
                0.55
            } else if line.draft() {
                0.7
            } else {
                1.
            };
            let ink = theme::with_alpha(tint, opacity);
            let left = split && line.draft();
            // A large set of orders at one tick still paints a single rule.
            let key = (y.round() as i32, line.draft());
            if !self.overlay.levels.contains(&key) {
                dashed(&p, plot, y, ink, line.draft());
                self.overlay.levels.push(key);
            }
            if let Some(pending) = line.order(s).and_then(|o| o.proposed) {
                dashed(&p, plot, scale.y(to_f64(pending)), kit::ORANGE, true);
            }
            if used[left as usize] < capacity {
                self.overlay.anchors.push(Anchor {
                    index,
                    left,
                    y,
                    center: y,
                    ink,
                });
                used[left as usize] += 1;
            }
        }
        place(&mut self.overlay.anchors, space, used);
        for j in 0..self.overlay.anchors.len() {
            let Anchor {
                index,
                left,
                y,
                center,
                ink,
            } = self.overlay.anchors[j];
            let line = &lines[index];
            let id = ui.scope_id().with((
                "ticket_line",
                line.key(s),
                s.market.contract.conid,
                s.book.identity.generation,
            ));
            let order = line.order(s);
            let position = matches!(line.source, Source::Position);
            let editable = line.editable(s);
            let cancel = !s.synthetic
                && line.others.is_empty()
                && order.is_some_and(|o| s.owned(o, false).is_ok());
            let close = position
                && !s.synthetic
                && s.writable(true).is_ok()
                && s.book.position.held.abs() >= Number::ONE;
            let add = close && s.available().is_ok();
            let primary = if close {
                Some(MarkerButton::Close)
            } else {
                cancel.then_some(MarkerButton::Cancel)
            };
            let mut padding = 12.;
            let buttons = [primary, add.then_some(MarkerButton::Add)].map(|button| {
                button.map(|button| {
                    let glyph = self.overlay.captions.button(ui, button, compact, cap);
                    let width = (glyph.size().x + 8.).max(20.);
                    padding += width;
                    (button, glyph, width)
                })
            });
            let width = (cap - padding).max(1.);
            let (galley, detail) = self.overlay.captions.get(ui, line, s, width, compact);
            let width = (galley.size().x + padding).min(plot.width() - 6.);
            let rect = Rect::from_center_size(
                pos2(
                    if left {
                        plot.left() + width / 2. + 3.
                    } else {
                        plot.right() - width / 2. - 3.
                    },
                    center,
                ),
                vec2(width, 20.),
            );
            if (center - y).abs() >= 1. {
                // Turn outside the entire column so the connector cannot
                // cross a neighbouring caption, even a much wider one.
                let (x, edge, dx) = if left {
                    (plot.left() + cap + 4., rect.right_center(), 4.)
                } else {
                    (plot.right() - cap - 4., rect.left_center(), -4.)
                };
                let elbow = pos2(x, center);
                let stroke = Stroke::new(1., ink);
                p.line_segment([pos2(x + dx, y), elbow], stroke);
                p.line_segment([elbow, edge], stroke);
            }
            p.rect_filled(rect, 5., theme::floating());
            p.rect_stroke(
                rect,
                5.,
                Stroke::new(
                    1.,
                    if s.book.identity.account.environment == Some(Environment::Live) {
                        kit::ORANGE
                    } else {
                        ink
                    },
                ),
                egui::StrokeKind::Inside,
            );
            p.galley(
                pos2(rect.left() + 6., center - galley.size().y / 2.),
                galley,
                ink,
            );
            let mut body = rect;
            for (button, glyph, width) in buttons.into_iter().flatten() {
                let hit = Rect::from_center_size(
                    pos2(body.right() - width / 2., center),
                    vec2(width, 20.),
                );
                body.max.x -= width;
                p.galley(hit.center() - glyph.size() / 2., glyph, ink);
                let x = ui.interact(hit, kit::child_button_id(id, button), Sense::click());
                let x =
                    crate::ui::accessibility::label(x, button.hint()).on_hover_text(button.hint());
                if explicit(&x) {
                    match button {
                        MarkerButton::Add => {
                            self.add_exits(s);
                            actions.push(Action::OpenTicket);
                        }
                        MarkerButton::Close => actions.push(Action::ClosePosition(s.book.clone())),
                        MarkerButton::Cancel => {
                            if let Some(o) = order {
                                self.overlay.ask_cancel(s, o, true);
                            }
                        }
                    }
                }
            }
            let response = ui.interact(
                body,
                id,
                if editable {
                    Sense::click_and_drag()
                } else {
                    Sense::hover()
                },
            );
            if editable {
                self.motion(s, line, plot, scale, &response, &mut actions);
                // A cancelled press can still be a click to egui on release.
                if explicit(&response)
                    && self
                        .overlay
                        .drag
                        .as_ref()
                        .is_some_and(|d| d.id == response.id)
                {
                    if let Some(o) = order {
                        actions.push(Action::Edit {
                            book: s.book.clone(),
                            order: o.clone(),
                            linked: line.members(s).skip(1).cloned().collect(),
                        });
                    } else {
                        self.form.focus = Some(line.role);
                        self.mode = Mode::Ticket;
                        self.initialized = true;
                        actions.push(Action::OpenTicket);
                    }
                }
            }
            if response.hovered() {
                if editable && !line.draft() {
                    response.on_hover_text(format!(
                        "{detail}\n{}",
                        tr!("Drag to modify · Esc to cancel")
                    ));
                } else {
                    response.on_hover_text(detail.as_ref());
                }
            }
        }
        self.overlay.captions.end();
        if unresolved {
            self.overlay.captions.unresolved(ui, s, plot, &mut actions);
        }
        if ui.input(|i| !i.pointer.primary_down()) {
            self.overlay.drag = None;
        }
        actions
    }
}

fn to_f64(n: Number) -> f64 {
    f64::try_from(n).unwrap_or(f64::NAN)
}

fn landing(bands: &[Band], price: f64) -> Option<Number> {
    if !price.is_finite() || price <= 0. {
        return None;
    }
    snap(bands, Number::try_from(price).ok()?.round_dp(10)).map(|p| p.normalize())
}

#[derive(Clone, Copy)]
struct Anchor {
    index: usize,
    left: bool,
    y: f32,
    center: f32,
    ink: Color32,
}

fn place(anchors: &mut [Anchor], space: Rect, mut remaining: [usize; 2]) {
    // Keep the price order on each side, including on inverted charts.
    anchors.sort_unstable_by(|a, b| a.y.total_cmp(&b.y).then(a.index.cmp(&b.index)));
    let mut top = [space.top() + 11.; 2];
    for point in anchors {
        let side = point.left as usize;
        remaining[side] -= 1;
        let bottom = space.bottom() - 11. - 22. * remaining[side] as f32;
        point.center = point.y.max(top[side]).min(bottom);
        top[side] = point.center + 22.;
    }
}

fn dashed(p: &egui::Painter, plot: Rect, y: f32, color: Color32, dotted: bool) {
    if !y.is_finite() || !(plot.top()..=plot.bottom()).contains(&y) {
        return;
    }
    let mut x = plot.left();
    let length = if dotted { 2. } else { 6. };
    while x < plot.right() {
        p.line_segment(
            [pos2(x, y), pos2((x + length).min(plot.right()), y)],
            Stroke::new(1., color),
        );
        x += length + 5.;
    }
}
