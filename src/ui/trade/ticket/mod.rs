//! The same IBKR ticket fits a panel or sidebar. Give each chart its own Ticket
//! for quick controls and overlays. Draw dialogs once, after the chart and panel.
//! This module returns data only. Never translate an intent into an API call here.

mod chart;
mod confirmation;
mod controls;
mod editor;
mod figures;
mod labels;
mod panel;
mod quick;
mod rows;
mod sleep;
pub use sleep::Kept;

use crate::model::ticket::*;
use crate::ui::kit;
pub use chart::{TradeBar, Visibility};
use eframe::egui::{self, Id, Ui};
use labels::issue;
use std::sync::Arc;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Ticket,
    Quick,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approval {
    ShowConfirmation,
    /// The dispatcher must build and recheck the very same plan. It may only
    /// proceed while this session is still armed. Not a confirmation.
    Instant,
}

pub enum Action {
    Preview(Arc<Request>),
    Review {
        request: Arc<Request>,
        approval: Approval,
    },
    SendConfirmed(confirmation::Confirmed),
    /// Proposals open the command review. The broker order stays unchanged.
    Change {
        book: Arc<Book>,
        before: Working,
        after: Terms,
        /// Other slices of this exact trailing stop, to review as one change.
        linked: Vec<(Working, Terms)>,
    },
    Cancel {
        book: Arc<Book>,
        order: Working,
    },
    Edit {
        book: Arc<Book>,
        order: Working,
        linked: Vec<Working>,
    },
    ClosePosition(Arc<Book>),
    AdjustExits(Arc<Book>),
    Check(Arc<Book>),
    Save {
        market: Arc<Market>,
        identity: Identity,
        draft: Draft,
    },
    SavePreset(Preset),
    SelectAccount(Account),
    SelectContract(Arc<Contract>),
    Arm {
        identity: Identity,
        enabled: bool,
    },
    Pin(Option<Arc<Market>>),
    AllOrders,
    Reconnect,
    CloseSidebar,
    ShowQuickEverywhere(bool),
    OpenTicket,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wants {
    pub conid: i32,
    pub quote: bool,
    pub market_rules: bool,
    pub orders: bool,
    pub trades: bool,
    pub shortable: bool,
    pub history: Option<Period>,
}

struct Pending {
    request: Arc<Request>,
    since: Time,
    // A refresh must replace the original plan, even on the same clock tick.
    replacing: Option<u128>,
}

#[derive(Default)]
pub struct Ticket {
    mode: Mode,
    initialized: bool,
    identity: Option<Identity>,
    contract: Option<Arc<Market>>,
    draft: Draft,
    form: editor::Form,
    drag_on_chart: bool,
    pinned: bool,
    visibility: Visibility,
    quick: quick::Quick,
    overlay: chart::Overlay,
    review: Option<confirmation::Review>,
    pending: Option<Pending>,
    arming: bool,
    armed: bool,
    disarming: bool,
    notice: Option<Issue>,
    kept: Option<Box<sleep::Frozen>>,
    rows: rows::Cache,
    preview_after: Option<Time>,
    restore_scroll: bool,
    scroll: f32,
    used: Vec<(u128, Time)>,
}

impl Ticket {
    /// Keep a review or command in the foreground. If the host is forced to
    /// discard it, sleep still drops every approval and in-flight gesture.
    pub fn can_sleep(&self) -> bool {
        self.review.is_none() && self.pending.is_none() && !self.arming && !self.overlay.busy()
    }

    pub fn wants(&self, s: &Snapshot) -> Option<Wants> {
        if s.privacy || matches!(s.state, State::Off | State::Asleep | State::Lost(_)) {
            return None;
        }
        Some(Wants {
            conid: s.market.contract.conid,
            quote: true,
            market_rules: s.access().is_ok(),
            orders: true,
            trades: self.visibility.enabled && self.visibility.trades,
            shortable: self.draft.side == Side::Sell && s.market.contract.product == Product::Stock,
            history: self
                .review
                .as_ref()
                .filter(|r| r.current(s).is_ok())
                .map(|r| r.period),
        })
    }

    pub fn load(&mut self, s: &Snapshot, draft: Draft) {
        self.sync(s);
        self.mode = Mode::Ticket;
        self.initialized = true;
        self.pending = None;
        self.review = None;
        self.form = editor::Form::default();
        self.draft = draft;
    }

    pub fn show(&mut self, ui: &mut Ui, s: &Snapshot) -> Vec<Action> {
        self.panel(ui, s, false)
    }

    pub fn sidebar(&mut self, ui: &mut Ui, s: &Snapshot) -> Vec<Action> {
        self.panel(ui, s, true)
    }

    pub fn sidebar_shortcut(ui: &Ui) -> bool {
        !ui.ctx().egui_wants_keyboard_input()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::T))
    }

    fn sync(&mut self, s: &Snapshot) {
        let identity = &s.book.identity;
        let changed = self.identity.as_ref() != Some(identity);
        let symbol = self
            .contract
            .as_ref()
            .is_none_or(|m| m.contract != s.market.contract);
        if s.instant.is_none() {
            self.disarming = false;
        } else if (changed && self.identity.is_some())
            || s.state != State::Ready
            || !s.account_ok()
            || s.privacy
            || s.replay
        {
            self.disarming = true;
        }
        self.armed = !self.disarming && s.instant.as_ref() == Some(identity) && s.access().is_ok();
        if changed || symbol {
            self.draft = Draft::default();
            self.form = editor::Form::default();
            self.quick.clear();
            self.drag_on_chart = false;
            self.rows.clear();
            if self.identity.is_none() {
                self.restore(s);
            } else {
                self.kept = None;
                self.scroll = 0.;
            }
            self.contract = Some(s.market.clone());
            self.identity = Some(identity.clone());
            self.pending = None;
            self.notice = None;
        }
        if let Some(old) = &self.contract
            && !Arc::ptr_eq(old, &s.market)
        {
            if let Some(route) = old.routes.get(self.draft.route) {
                self.draft.route = sleep::route_index(s, &route.name);
            }
            self.contract = Some(s.market.clone());
        }
        if s.state != State::Ready || s.privacy || s.replay {
            self.preview_after = Some(s.now);
        }
        if s.state == State::Off || s.privacy {
            self.kept = None;
            self.rows.clear();
        }
        if changed || s.state != State::Ready || !s.account_ok() || s.privacy || s.replay {
            self.quick.interrupt();
            self.arming = false;
            self.pending = None;
        }
        if changed || symbol || s.privacy || matches!(s.state, State::Off | State::Asleep) {
            self.overlay.clear();
        } else if s.access().is_err() {
            self.overlay.interrupt();
        }
        if let Some(r) = &mut self.review {
            r.invalidate(s);
        }
        if let Some(wait) = &self.pending {
            let request = &wait.request;
            let valid = request.current(s).is_ok();
            if !valid || !fresh(wait.since, s.now, 60_000) {
                self.pending = None;
                self.notice = Some(if valid { Issue::Stale } else { Issue::Changed });
            } else if request.quick.is_some() && !self.quick.still_matches(s, request) {
                self.pending = None;
                self.notice = Some(Issue::Moved);
            } else if let Some(p) = &s.reply
                && p.request == *request
                && p.requested >= wait.since
                && (p.decision != Decision::Accepted || wait.replacing != Some(p.id))
                && p.decision != Decision::Waiting
            {
                self.open(s, p.clone(), request.clone());
                self.pending = None;
            }
        }
        self.used
            .retain(|(_, at)| s.now <= at.saturating_add(60_000));
    }

    fn open(&mut self, s: &Snapshot, p: Arc<Preview>, expected: Arc<Request>) {
        if !self.fresh_preview(&p) {
            self.notice = Some(Issue::Stale);
        } else if self.used.iter().any(|(id, _)| *id == p.id) {
            self.notice = Some(Issue::Duplicate);
        } else {
            match confirmation::Review::new(s, p, expected) {
                Ok(review) => {
                    self.review = Some(review);
                    self.notice = None;
                }
                Err(reason) => self.notice = Some(reason),
            }
        }
    }

    fn review(&mut self, s: &Snapshot, r: Arc<Request>, actions: &mut Vec<Action>) {
        let instant = self.armed
            && r.quick.is_some()
            && r.period == TradingPeriod::Regular
            && s.header_account
                .as_ref()
                .is_none_or(|code| *code == r.identity.account.code)
            && r.entry.is_some_and(|e| e.kind == Kind::Limit)
            && r.conversion.is_none()
            && !r.short()
            // A reduction with a fraction, an existing order, or protection
            // to resize needs its own closing plan and explicit review.
            && (!r.sale() || (r.held.fract().is_zero()
                && r.reserved.is_zero() && r.protected.is_zero() && r.orders.is_empty()));
        let request = r;
        let approval = if instant {
            Approval::Instant
        } else {
            Approval::ShowConfirmation
        };
        if !instant {
            if let Some(p) = &s.reply
                && self.fresh_preview(p)
                && p.check(s, &request).is_ok()
            {
                self.open(s, p.clone(), request.clone());
            } else {
                self.pending = Some(Pending {
                    request: request.clone(),
                    since: s.now,
                    replacing: s.reply.as_ref().map(|p| p.id),
                });
            }
        }
        actions.push(Action::Review { request, approval });
    }

    fn add_exits(&mut self, s: &Snapshot) {
        let side = if s.book.position.held.is_sign_negative() {
            Side::Sell
        } else {
            Side::Buy
        };
        self.load(
            s,
            Draft {
                existing: true,
                side,
                method: Method::Existing,
                amount: s.available().map(|n| n.to_string()).unwrap_or_default(),
                ..Draft::default()
            },
        );
    }
}

#[cfg(test)]
mod gallery;
#[cfg(test)]
mod lifecycle;
#[cfg(test)]
mod tests;
