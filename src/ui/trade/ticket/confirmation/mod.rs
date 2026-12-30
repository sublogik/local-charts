//! Only this module can construct a confirmed intent. A new preview starts
//! with a fresh sheet, no consent and no default action.
mod details;
pub(super) use details::summary;
mod exits;
mod history;
mod reading;
#[cfg(test)]
mod tests;

use super::controls::*;
use super::*;
use crate::i18n::tr;
use crate::ui::{theme, trade::notice};
use egui::{Key, PointerButton};

pub struct Confirmed {
    plan: Arc<Preview>,
    consent: Consent,
}

impl Confirmed {
    pub fn plan(&self) -> &Preview {
        &self.plan
    }
    pub fn accepted_gap(&self) -> Option<(u32, u32)> {
        self.consent
            .gap
            .then_some((self.plan.maximum_gap, self.plan.request.quantity))
    }
    pub fn accepted_master(&self) -> bool {
        self.consent.master
    }
    pub fn accepted_unprotected(&self) -> bool {
        self.consent.unprotected
    }
}

#[derive(Default, Clone, Copy)]
struct Consent {
    gap: bool,
    master: bool,
    unprotected: bool,
}

fn unprotected(r: &Request) -> bool {
    !r.sale() && (r.exits.method == Method::AfterFill || r.exits.coverage.uncovered > 0)
}

impl Consent {
    fn complete(self, r: &Request) -> bool {
        (r.exits.gap() == 0 || self.gap)
            && (!r.exits.different_stops || self.master)
            && (!unprotected(r) || self.unprotected)
    }

    fn show(&mut self, ui: &mut Ui, r: &Request) {
        let gap = r.exits.gap();
        if gap > 0 {
            let percent = gap_percent(gap, r.quantity);
            let text = tr!(
                "I accept that up to {gap} of {total} ({percent}%) may have no stop between replies. An interruption can prolong this gap.",
                gap = gap,
                total = r.quantity,
                percent = percent
            );
            kit::switch_row(ui, &text, &mut self.gap);
        }
        if r.exits.different_stops
            && let Some(m) = r.exits.master
        {
            let text = tr!(
                "I accept the closest stop for all {qty} units at {price} until the other stops are in place.",
                qty = r.quantity,
                price = labels::number(m.trigger)
            );
            kit::switch_row(ui, &text, &mut self.master);
        }
        if unprotected(r) {
            let count = if r.exits.method == Method::AfterFill {
                r.quantity
            } else {
                r.exits.coverage.uncovered
            };
            let text = tr!(
                "I understand that {qty} units have no stop until protected separately.",
                qty = count
            );
            kit::switch_row(ui, &text, &mut self.unprotected);
        }
    }
}

/// Immediate fills and a distant limit are warnings, not prohibitions. Do
/// not let a new warning appear above the viewport on the frame of assent.
#[derive(Clone, Copy, Default)]
struct QuoteRisk {
    missing: bool,
    crosses: bool,
    distant: bool,
}

impl QuoteRisk {
    fn for_order(s: &Snapshot, r: &Request) -> Self {
        let Some(t) = r.entry else {
            return Self::default();
        };
        let Some((bid, ask)) = s.bbo().ok().filter(|_| s.market == r.market) else {
            return Self {
                missing: true,
                ..Self::default()
            };
        };
        let buy = r.side == Side::Buy;
        let mark = if buy { ask } else { bid };
        Self {
            missing: false,
            crosses: t.kind == Kind::Limit
                && t.limit.is_some_and(|n| n == mark || (n > mark) == buy),
            distant: (r.reference - mark).abs() > mark / Number::from(20),
        }
    }
    fn adds_warning(self, old: Self) -> bool {
        (self.missing && !old.missing)
            || (self.crosses && !old.crosses)
            || (self.distant && !old.distant)
    }
}

pub(super) struct Review {
    plan: Arc<Preview>,
    expected: Arc<Request>,
    selected: Option<Text>,
    risk: QuoteRisk,
    consent: Consent,
    void: Option<Issue>,
    trace: history::Trace,
    exits: exits::Table,
    reading: reading::Progress,
    shown: Option<u64>,
    pub(super) period: Period,
    extended: bool,
}

#[derive(PartialEq, Eq)]
enum Event {
    None,
    Back,
    Cancel,
    Refresh,
    Confirm,
}

impl Review {
    pub(super) fn new(
        s: &Snapshot,
        plan: Arc<Preview>,
        expected: Arc<Request>,
    ) -> Result<Self, Issue> {
        plan.check(s, &expected)?;
        let extended = expected.session != Session::Regular;
        Ok(Self {
            plan,
            selected: s.header_account.clone(),
            risk: QuoteRisk::for_order(s, &expected),
            expected,
            consent: Consent::default(),
            void: None,
            trace: history::Trace::default(),
            exits: exits::Table::default(),
            reading: reading::Progress::default(),
            shown: None,
            period: Period::Today,
            extended,
        })
    }

    pub(super) fn current(&self, s: &Snapshot) -> Result<(), Issue> {
        if let Some(reason) = self.void {
            return Err(reason);
        }
        self.plan.check(s, &self.expected)?;
        if self.selected != s.header_account
            || QuoteRisk::for_order(s, &self.expected).adds_warning(self.risk)
            || s.reply.as_deref() != Some(self.plan.as_ref())
        {
            return Err(Issue::Changed);
        }
        Ok(())
    }

    pub(super) fn invalidate(&mut self, s: &Snapshot) {
        if let Err(reason) = self.current(s) {
            self.void = Some(reason);
            self.shown = None;
            self.consent = Consent::default();
        }
    }

    fn allowed(&self, s: &Snapshot, frame: u64) -> bool {
        self.shown.is_some_and(|seen| seen < frame)
            && self.current(s).is_ok()
            && self.consent.complete(&self.expected)
    }

    fn show(&mut self, ui: &mut Ui, s: &Snapshot, waiting: bool) -> Event {
        self.invalidate(s);
        let ctx = ui.ctx();
        let id = kit::sheet::window_id(ctx, ui.scope_id().with(("ibkr_review", self.plan.id)));
        let window = ctx.content_rect();
        let width = (window.width() - 16.).clamp(200., 560.);
        let compact = window.height() < 370.;
        let frame = ctx.cumulative_frame_nr();
        let blocked_key = blocked(ui);
        let (event, escape) = kit::sheet::show_escapable(ctx, id, width, |ui| {
            mode_rule_for_plan(ui, &self.plan);
            egui::Frame::new()
                .inner_margin(if compact { 8 } else { 14 })
                .show(ui, |ui| {
                    let padding = if compact { 16. } else { 28. };
                    ui.set_width((width - padding).max(1.));
                    ui.spacing_mut().item_spacing = egui::vec2(6., if compact { 3. } else { 5. });
                    if s.privacy {
                        notice::note(ui, issue(Issue::Privacy), false);
                        return if kit::sheet_button(ui, tr!("Close"), false, true).clicked() {
                            Event::Back
                        } else {
                            Event::None
                        };
                    }
                    let live =
                        self.plan.request.identity.account.environment == Some(Environment::Live);
                    ui.horizontal(|ui| {
                        line(
                            ui,
                            if live {
                                tr!("Review live order")
                            } else {
                                tr!("Review paper order")
                            },
                            if live {
                                kit::ORANGE
                            } else {
                                theme::text_secondary()
                            },
                        );
                        caption(
                            ui,
                            &format!("IBKR · {}", labels::clock(s, self.plan.arrived)),
                        );
                    });
                    let r = &self.plan.request;
                    if !compact {
                        title(ui, &details::summary(r));
                    }
                    let mut close_only = false;
                    if let Some(reason) = self.void {
                        close_only = s.state != State::Ready
                            || self.expected.identity != s.book.identity
                            || self.expected.market != s.market
                            || s.replay;
                        if let State::Lost(why) | State::ReadOnly(why) = &s.state {
                            line(ui, why, kit::RED);
                        }
                        if waiting && !close_only {
                            ui.horizontal_wrapped(|ui| {
                                ui.add(kit::loading::LoadingIndicator::new().size(14.));
                                caption(ui, tr!("Waiting for IBKR preview…"));
                            });
                        } else {
                            line(
                                ui,
                                if close_only {
                                    tr!("This review is void. Nothing was sent.")
                                } else {
                                    issue(reason)
                                },
                                kit::RED,
                            );
                        }
                    }
                    let remaining = if compact {
                        window.height() - 102.
                    } else {
                        window.height() * 0.86 - 92.
                    };
                    let height = (remaining - ui.min_rect().height()).max(50.);
                    kit::scroll::keep_bars_visible(ui);
                    let scroll = egui::ScrollArea::vertical()
                        .id_salt("review_terms")
                        // Use the window budget immediately. Otherwise the modal
                        // grows by its footer on each frame, moving click targets.
                        .min_scrolled_height(height)
                        .max_height(height)
                        .auto_shrink([false, true]);
                    let area = self
                        .reading
                        .scroll(scroll)
                        .show_viewport(ui, |ui, painted| {
                            if compact {
                                title(ui, &details::summary(&self.expected));
                            }
                            if !waiting && self.void.is_some() && !close_only {
                                figures::reply_notice(ui, s);
                            }
                            details::show(ui, s, self);
                            if self.void.is_none() {
                                self.consent.show(ui, &self.plan.request);
                            }
                            painted
                        });
                    let readable = reading::readable(ui, &area);
                    let visible = ui.is_visible()
                        && !ui.is_sizing_pass()
                        && !ctx.will_discard()
                        && window.contains_rect(area.inner_rect)
                        && ctx.memory(|m| m.top_modal_layer() == Some(ui.layer_id()))
                        && ctx.input(|i| i.focused);
                    if visible && self.void.is_none() {
                        if self.reading.record(readable, area.content_size) {
                            if self.shown.is_none() {
                                self.shown = Some(frame);
                                ctx.request_repaint();
                            }
                        } else {
                            self.shown = None;
                        }
                    }
                    let ready = self.allowed(s, frame);
                    let mut result = Event::None;
                    if self.shown.is_none() && self.void.is_none() {
                        self.reading.help(ui);
                    }
                    ui.horizontal_wrapped(|ui| {
                        let action = |ui: &mut Ui, key: &str, label: &str, primary, enabled| {
                            kit::sheet_button_focusable(
                                ui,
                                id.with(key),
                                true,
                                label,
                                primary,
                                enabled,
                            )
                        };
                        if close_only {
                            if action(ui, "close", tr!("Close"), false, true).clicked() {
                                result = Event::Back;
                            }
                            return;
                        }
                        if action(ui, "back", tr!("Back"), false, true).clicked() {
                            result = Event::Back;
                        }
                        if action(ui, "cancel", tr!("Cancel"), false, true).clicked() {
                            result = Event::Cancel;
                        }
                        if self.void.is_some() {
                            if !waiting
                                && s.writable(self.expected.entry.is_none() || self.expected.sale())
                                    .is_ok()
                                && self.expected.market == s.market
                                && self.expected.identity == s.book.identity
                                && self.expected.quick.is_none()
                                && action(ui, "refresh", tr!("Refresh preview"), true, true)
                                    .clicked()
                            {
                                result = Event::Refresh;
                            }
                            return;
                        }
                        if compact && self.shown.is_none() {
                            return;
                        }
                        let label = if self.expected.stage {
                            tr!("Stage inactive at IBKR")
                        } else if live {
                            tr!("Transmit live order")
                        } else {
                            tr!("Transmit paper order")
                        };
                        let response = action(ui, "transmit", label, true, ready);
                        // A held key must not activate Transmit when Tab
                        // moves the focus or when a shortcut is pressed.
                        let space = response.has_focus()
                            && !response.gained_focus()
                            && response.clicked()
                            && ctx.input(|i| i.raw.events.iter().any(|ev| matches!(ev,
                                egui::Event::Key { key: Key::Space, pressed: true, repeat: false, modifiers, .. }
                                if modifiers.is_none()
                            )));
                        if ready
                            && visible
                            && ui.is_rect_visible(response.rect)
                            && window.contains_rect(response.rect)
                            && (response.clicked_by(PointerButton::Primary) || space)
                            && !blocked_key
                        {
                            result = Event::Confirm;
                        }
                    });
                    result
                })
                .inner
        });
        if escape { Event::Back } else { event }
    }
}

fn mode_rule_for_plan(ui: &mut Ui, p: &Preview) {
    if p.request.identity.account.environment == Some(Environment::Live) {
        crate::ui::broker::badge::rule(ui);
    }
}

impl Ticket {
    pub fn dialogs(&mut self, ui: &mut Ui, s: &Snapshot) -> Vec<Action> {
        self.sync(s);
        let mut actions = vec![];
        if s.state == State::Off {
            self.review = None;
            return actions;
        }
        let Some(mut review) = self.review.take() else {
            self.arm_dialog(ui, s, &mut actions);
            self.cancel_dialog(ui, s, &mut actions);
            return actions;
        };
        match review.show(ui, s, self.pending.is_some()) {
            Event::None => self.review = Some(review),
            Event::Back => self.pending = None,
            Event::Cancel => {
                self.pending = None;
                if review.expected.quick.is_none() {
                    self.draft = Draft::default();
                    self.drag_on_chart = false;
                }
            }
            Event::Refresh => match self.draft.request(s, false) {
                Ok(r) => {
                    let request = Arc::new(r);
                    self.pending = Some(Pending {
                        request: request.clone(),
                        since: s.now,
                        replacing: Some(review.plan.id),
                    });
                    actions.push(Action::Preview(request));
                    review.reading.rewind();
                    self.review = Some(review);
                }
                Err(why) => self.notice = Some(why),
            },
            Event::Confirm => {
                if let Some(confirmed) = review.finish(s, ui.ctx().cumulative_frame_nr()) {
                    self.used.push((confirmed.plan.id, confirmed.plan.arrived));
                    actions.push(Action::SendConfirmed(confirmed));
                }
            }
        }
        actions
    }
}

impl Review {
    fn finish(self, s: &Snapshot, frame: u64) -> Option<Confirmed> {
        self.allowed(s, frame).then_some(Confirmed {
            plan: self.plan,
            consent: self.consent,
        })
    }
}
