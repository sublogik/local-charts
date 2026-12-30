//! The header is one left-to-right row even when the chart lays its
//! controls out from the right edge. Quantity editing never doubles as a buy.
use super::*;
use crate::ui::theme;
use egui::{Align, Key, Layout, Rect, Sense, vec2};

pub(super) struct QuantityEdit {
    amount: String,
    dollars: bool,
    focus: bool,
}

fn index(product: Product) -> usize {
    match product {
        Product::Stock => 0,
        Product::Future => 1,
        Product::Option => 2,
    }
}

impl Ticket {
    pub fn quick_header(&mut self, ui: &mut Ui, s: &Snapshot) -> Vec<Action> {
        self.sync(s);
        let mut actions = vec![];
        if !self.visibility.enabled
            || !self.visibility.quick
            || matches!(s.state, State::Off | State::Asleep)
            || s.privacy
        {
            self.quick.clear_header();
            return actions;
        }
        let room = ui.available_width().min(520.);
        let spread = room >= 380.;
        let show_arm = room >= 265. || self.armed;
        let label = labels::environment(s);
        let account_width = if room < 260. { 32. } else { 45. };
        let edit_width = if self.quick.dollars {
            64.
        } else if room >= 290. {
            50.
        } else {
            40.
        };
        let spacing = if room < 290. { 2. } else { 4. };
        let arm = if show_arm {
            // Keep the bid, ask, quantity and permission state distinct on compact charts.
            (room - account_width - edit_width - 4. * spacing - 72.).clamp(52., 76.)
        } else {
            0.
        };
        let fixed = account_width
            + edit_width
            + 3. * spacing
            + if arm > 0. { arm + spacing } else { 0. }
            + if spread { 42. + spacing } else { 0. };
        let w = ((room - fixed) * 0.5).clamp(36., 139.);
        let live = s.book.identity.account.environment == Some(Environment::Live);
        let id = ui.scope_id().with((
            "ibkr_quick_header",
            s.market.contract.conid,
            s.book.identity.generation,
        ));
        let row = ui.allocate_ui_with_layout(
            vec2(room, 26.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = spacing;
                let color = if live {
                    kit::ORANGE
                } else {
                    theme::text_secondary()
                };
                let env = kit::galley_fitted(
                    ui,
                    label,
                    kit::size::SUBHEADLINE,
                    kit::BOLD,
                    color,
                    account_width,
                );
                let (rect, b) = ui.allocate_exact_size(vec2(account_width, 24.), Sense::hover());
                ui.painter()
                    .galley(rect.center() - env.size() / 2., env, color);
                if b.hovered() {
                    b.on_hover_text(labels::account(&s.book.identity.account));
                }

                self.quick_button(ui, s, 3, w, true, &mut actions);
                if spread {
                    let value = labels::number(s.bbo().ok().map(|(bid, ask)| ask - bid));
                    let g = kit::galley_fitted(
                        ui,
                        &value,
                        kit::size::SUBHEADLINE,
                        kit::REGULAR,
                        theme::text_secondary(),
                        42.,
                    );
                    let (rect, b) = ui.allocate_exact_size(vec2(42., 24.), Sense::hover());
                    ui.painter()
                        .galley(rect.center() - g.size() / 2., g, theme::text_secondary());
                    if b.hovered() {
                        b.on_hover_text(tr!("Spread"));
                    }
                }
                let mut amount = self.quick.quantity.clone();
                if amount.trim().is_empty() {
                    amount = tr!("Qty").into();
                }
                if self.quick.dollars {
                    amount = format!("USD {amount}");
                }
                let qty = button(
                    ui,
                    &amount,
                    edit_width,
                    None,
                    s.access().is_ok()
                        && !s.synthetic
                        && self.pending.is_none()
                        && self.review.is_none()
                        && !self.arming,
                );
                if explicit(&qty) {
                    self.quick.header = Guard::default();
                    if self.quick.edit.is_some() {
                        self.quick.edit = None;
                    } else {
                        self.notice = None;
                        self.quick.edit = Some(QuantityEdit {
                            amount: self.quick.quantity.clone(),
                            dollars: self.quick.dollars,
                            focus: true,
                        });
                    }
                }
                self.quick_button(ui, s, 2, w, true, &mut actions);
                if show_arm {
                    self.arm_button(ui, s, &mut actions, arm);
                }
                qty.rect
            },
        );
        if self.quick.edit.is_some() {
            self.quantity_popover(ui, id.with("quantity"), row.inner, s, &mut actions);
        } else if self.review.is_none() && !self.arming {
            self.feedback(ui, id.with("feedback"), row.response.rect, s);
        }
        self.quick.header.last =
            Seen::capture(s, &self.quick.quantity, self.quick.dollars, self.armed).ok();
        actions
    }

    fn feedback(&mut self, ui: &Ui, id: Id, anchor: Rect, s: &Snapshot) {
        let pending = self
            .pending
            .as_ref()
            .is_some_and(|v| v.request.quick.is_some());
        if self.notice.is_none() && !pending {
            return;
        }
        let mut close = false;
        let dismiss = kit::popover::show(ui.ctx(), id, anchor, 270., 9, true, |ui| {
            if pending {
                ui.horizontal_wrapped(|ui| {
                    caption(ui, tr!("Waiting for IBKR preview…"));
                    close = kit::push_button(ui, None, tr!("Cancel"), true).clicked();
                });
            } else if let Some(why) = self.notice {
                egui::ScrollArea::vertical()
                    .max_height(
                        (kit::popover::max_height(ui.ctx().content_rect().height()) - 50.).max(42.),
                    )
                    .show(ui, |ui| {
                        line(ui, issue(why), kit::RED);
                        if matches!(why, Issue::Refused | Issue::Incomplete | Issue::Margin) {
                            figures::reply_notice(ui, s);
                        }
                    });
                close = kit::push_button(ui, None, tr!("Close"), true).clicked();
            }
        });
        if close || dismiss {
            if pending {
                self.pending = None;
            }
            self.notice = None;
        }
    }

    fn quantity_popover(
        &mut self,
        ui: &Ui,
        id: Id,
        anchor: Rect,
        s: &Snapshot,
        actions: &mut Vec<Action>,
    ) {
        let Some(mut edit) = self.quick.edit.take() else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        let idx = index(s.market.contract.product);
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        let dismissed = kit::popover::show(ui.ctx(), id, anchor, 246., 8, true, |ui| {
            ui.spacing_mut().item_spacing = vec2(4., 4.);
            let c = &s.market.contract;
            ui.horizontal(|ui| {
                badge(ui, s);
                caption(
                    ui,
                    &format!(
                        "{} · {}",
                        c.symbol,
                        labels::account(&s.book.identity.account)
                    ),
                );
            });
            ui.horizontal(|ui| {
                let unit = if c.product == Product::Stock {
                    tr!("Shares")
                } else {
                    tr!("Contracts")
                };
                let width = ui.available_width();
                let can_convert = c.usd_sizing();
                let response = field(
                    ui,
                    &mut edit.amount,
                    if can_convert {
                        width * 0.42
                    } else {
                        width * 0.55
                    },
                    tr!("Qty"),
                );
                if edit.focus {
                    response.request_focus();
                    edit.focus = false;
                }
                if can_convert {
                    segments(ui, &mut edit.dollars, &[(false, unit), (true, "USD")]);
                } else {
                    caption(ui, unit);
                }
            });
            let presets = presets(c.product);
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 16.) / 5.;
                for i in [0, 1, 2, 3, 7] {
                    let raw = presets[i].to_string();
                    if explicit(&button(ui, &raw, w, None, true)) {
                        edit.amount = raw;
                        save = true;
                    }
                }
            });
            let valid = positive(&edit.amount).is_some_and(|q| {
                if edit.dollars {
                    c.usd_sizing()
                } else {
                    whole(q).is_some()
                }
            });
            if let Some((last, dollars)) = self.quick.options.recent[idx]
                && dollars == edit.dollars
                && positive(&edit.amount) != Some(last)
            {
                let last = last.to_string();
                let label = tr!("Previous quantity · {qty}", qty = last);
                if explicit(&button(ui, &label, ui.available_width(), None, true)) {
                    edit.amount = last;
                    save = true;
                }
            }
            ui.horizontal(|ui| {
                cancel = kit::push_button(ui, None, tr!("Cancel"), true).clicked();
                save |= valid && ui.input(|i| i.key_pressed(Key::Enter));
                save |= explicit(&button(ui, tr!("Apply"), 62., None, valid));
                self.arm(ui, s, actions);
            });
        });
        if dismissed || cancel || escape || self.arming || !ui.input(|i| i.focused) {
            self.quick.header = Guard::default();
        } else if save {
            if let Some(q) = positive(&edit.amount) {
                self.quick.quantity = q.normalize().to_string();
                self.quick.dollars = edit.dollars;
                self.quick.options.recent[idx] = Some((q, edit.dollars));
                self.quick.header = Guard::default();
                self.quick.panel = Guard::default();
            }
        } else {
            self.quick.edit = Some(edit);
        }
    }
}
