mod header;

use super::controls::*;
use super::*;
use crate::i18n::tr;
use crate::i18n::tr_c;
use crate::ui::{icons::Icon, kit::dialog};

fn presets(product: Product) -> [u32; 8] {
    match product {
        Product::Stock => [10, 25, 50, 100, 200, 300, 400, 500],
        Product::Future | Product::Option => [1, 2, 3, 5, 10, 15, 20, 25],
    }
}

#[derive(Clone, Copy)]
pub(super) struct Options {
    visible: [bool; 4],
    recent: [Option<(Number, bool)>; 3],
}

impl Default for Options {
    fn default() -> Self {
        Self {
            visible: [true; 4],
            recent: [None; 3],
        }
    }
}

/// Capture the last displayed terms, before egui dispatches a pointer press.
/// Check again on release, including changes during a long press.
#[derive(Clone, PartialEq, Eq)]
struct Seen {
    identity: Identity,
    contract: Arc<Market>,
    revision: u64,
    period: TradingPeriod,
    held: Number,
    reserved: Number,
    protected: Number,
    orders: Orders,
    selected: Option<Text>,
    bid: Number,
    ask: Number,
    amount: Number,
    dollars: bool,
    armed: bool,
    at: Time,
}

impl Seen {
    fn capture(s: &Snapshot, amount: &str, dollars: bool, armed: bool) -> Result<Self, Issue> {
        s.writable(false)?;
        if s.synthetic {
            return Err(Issue::Synthetic);
        }
        let (bid, ask) = s.bbo()?;
        let amount = positive(amount).ok_or(Issue::Size)?;
        if dollars && !s.market.contract.usd_sizing() {
            return Err(Issue::Dollars);
        }
        if !dollars && whole(amount).is_none() {
            return Err(Issue::Size);
        }
        Ok(Self {
            identity: s.book.identity.clone(),
            contract: s.market.clone(),
            revision: s.book.revision,
            period: s.book.period,
            held: s.book.position.held,
            reserved: s.book.position.reserved,
            protected: s.book.position.protected,
            orders: s.book.orders.clone(),
            selected: s.header_account.clone(),
            bid,
            ask,
            amount,
            dollars,
            armed,
            at: s.now,
        })
    }

    fn matches(&self, latest: &Self) -> bool {
        let mut now = latest.clone();
        now.at = self.at;
        fresh(self.at, latest.at, 10_000) && *self == now
    }
}

#[derive(Default)]
struct Guard {
    last: Option<Seen>,
    press: Option<(Id, Seen)>,
}

impl Guard {
    fn pressed(&mut self, r: &egui::Response, seen: &Result<Seen, Issue>) -> Result<bool, Issue> {
        let (pressed, down) = r
            .ctx
            .input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down()));
        if blocks_input(&r.ctx) {
            self.press = None;
            return Ok(false);
        }
        if pressed && (r.is_pointer_button_down_on() || explicit(r)) {
            self.press = self.last.clone().map(|old| (r.id, old));
        }
        if self
            .press
            .as_ref()
            .is_some_and(|(id, old)| *id == r.id && !seen.as_ref().is_ok_and(|v| old.matches(v)))
        {
            self.press = None;
            return Err(Issue::Moved);
        }
        if explicit(r) {
            return if self.press.take().is_some_and(|(id, _)| id == r.id) {
                Ok(true)
            } else {
                Err(Issue::Moved)
            };
        }
        if !down && self.press.as_ref().is_some_and(|(id, _)| *id == r.id) {
            self.press = None;
        }
        Ok(false)
    }
}

#[derive(Default)]
pub(super) struct Quick {
    pub(super) options: Options,
    pub(super) quantity: String,
    pub(super) dollars: bool,
    pub(super) configure: bool,
    edit: Option<header::QuantityEdit>,
    header: Guard,
    panel: Guard,
}

impl Quick {
    pub(super) fn with(options: Options) -> Self {
        Self {
            options,
            ..Default::default()
        }
    }
    pub(super) fn interrupt(&mut self) {
        self.panel = Guard::default();
        self.clear_header();
    }

    fn clear_header(&mut self) {
        self.header = Guard::default();
        self.edit = None;
    }

    pub(super) fn still_matches(&self, s: &Snapshot, r: &Request) -> bool {
        let Some((bid, ask, at)) = r.quick else {
            return false;
        };
        let amount = r
            .conversion
            .as_ref()
            .map_or(Number::from(r.quantity), |c| c.dollars);
        !s.synthetic
            && fresh(at, s.now, 10_000)
            && s.bbo() == Ok((bid, ask))
            && self.dollars == r.conversion.is_some()
            && positive(&self.quantity) == Some(amount)
    }

    pub(super) fn clear(&mut self) {
        *self = Self::with(self.options);
    }
}

const BUTTONS: [(Side, Kind); 4] = [
    (Side::Buy, Kind::Market),
    (Side::Sell, Kind::Market),
    (Side::Buy, Kind::Limit),
    (Side::Sell, Kind::Limit),
];

fn price(s: &Snapshot, side: Side) -> Option<Number> {
    if s.market.contract.conid != s.quote.conid {
        return None;
    }
    let q = match side {
        Side::Buy => &s.quote.ask,
        Side::Sell => &s.quote.bid,
    };
    q.as_ref().map(|v| v.price)
}

fn label(s: &Snapshot, side: Side, kind: Kind, compact: bool) -> String {
    if kind == Kind::Market {
        return match side {
            Side::Buy => tr!("Buy market"),
            Side::Sell => tr!("Sell market"),
        }
        .into();
    }
    let px = labels::number(price(s, side));
    match (side, compact) {
        (Side::Buy, true) => format!("{} {px}", tr_c!("badge", "BUY")),
        (Side::Sell, true) => format!("{} {px}", tr_c!("badge", "SELL")),
        (Side::Buy, false) => tr!("Buy ask {price}", price = px),
        (Side::Sell, false) => tr!("Sell bid {price}", price = px),
    }
}

impl Ticket {
    pub(super) fn arm(&mut self, ui: &mut Ui, s: &Snapshot, actions: &mut Vec<Action>) {
        self.arm_button(ui, s, actions, 76.);
    }

    fn arm_button(&mut self, ui: &mut Ui, s: &Snapshot, actions: &mut Vec<Action>, width: f32) {
        let (text, hint) = if self.armed {
            (
                tr!("Instant ON"),
                tr!("Instant sending is on for bid and ask."),
            )
        } else {
            (tr!("Instant OFF"), tr!("Instant send OFF"))
        };
        if explicit(
            &button(
                ui,
                text,
                width,
                self.armed.then_some(kit::ORANGE),
                self.can_arm(s),
            )
            .on_hover_text(hint),
        ) {
            self.toggle_arm(s, actions);
        }
    }

    fn can_arm(&self, s: &Snapshot) -> bool {
        self.armed
            || (s.access().is_ok()
                && !s.synthetic
                && self.pending.is_none()
                && self.review.is_none()
                && !self.disarming)
    }

    fn toggle_arm(&mut self, s: &Snapshot, actions: &mut Vec<Action>) {
        self.quick.interrupt();
        if self.armed {
            self.disarming = true;
            self.armed = false;
            actions.push(Action::Arm {
                identity: s.book.identity.clone(),
                enabled: false,
            });
        } else {
            self.arming = true;
        }
    }

    pub(super) fn arm_dialog(&mut self, ui: &mut Ui, s: &Snapshot, actions: &mut Vec<Action>) {
        if !self.arming {
            return;
        }
        if !self.can_arm(s) {
            self.arming = false;
            return;
        }
        let text = tr!(
            "Bid and ask buttons can send limit orders immediately for {account}. Market orders, USD amounts, short sales and changes to exits still require review. Reconnecting or switching accounts turns this off.",
            account = labels::account(&s.book.identity.account)
        );
        let mut spec = dialog::Dialog::new(
            Icon::ArrowLeftRight,
            kit::ORANGE,
            tr!("Enable instant sending?"),
            &text,
            tr!("Enable"),
        );
        spec.cautious = true;
        let id = kit::sheet::window_id(ui.ctx(), ui.scope_id().with("ibkr_arm"));
        let keyboard = blocked(ui);
        if let Some(outcome) = dialog::show(ui.ctx(), id, &spec, |ui| badge(ui, s)) {
            self.arming = false;
            if outcome == dialog::Outcome::Accepted && !keyboard {
                actions.push(Action::Arm {
                    identity: s.book.identity.clone(),
                    enabled: true,
                });
            }
        }
    }

    fn quick_button(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        index: usize,
        width: f32,
        header: bool,
        actions: &mut Vec<Action>,
    ) {
        let (side, kind) = BUTTONS[index];
        let dollars = self.quick.dollars;
        let raw = &self.quick.quantity;
        let seen = Seen::capture(s, raw, dollars, self.armed);
        let enabled = seen.is_ok()
            && self.quick.edit.is_none()
            && (!header || self.notice.is_none())
            && self.pending.is_none()
            && self.review.is_none()
            && !self.arming
            && s.market
                .routes
                .first()
                .is_some_and(|r| s.market.allows(r, kind, Tif::Day, Session::Regular).is_ok());
        // The side is part of the widget id even when an earlier
        // configurable button has disappeared since the press.
        let r = ui
            .push_id(("ibkr_quick", header, index), |ui| {
                button_with_quote(
                    ui,
                    &label(s, side, kind, header),
                    width,
                    Some(side_color(side)),
                    enabled,
                    header,
                )
            })
            .inner;
        if s.book.identity.account.environment == Some(Environment::Live) {
            ui.painter().rect_stroke(
                r.rect,
                6.,
                egui::Stroke::new(1., kit::ORANGE),
                egui::StrokeKind::Inside,
            );
        }
        let guard = if header {
            &mut self.quick.header
        } else {
            &mut self.quick.panel
        };
        let pressed = guard.pressed(&r, &seen);
        if !enabled {
            if guard.press.as_ref().is_some_and(|(id, _)| *id == r.id) {
                guard.press = None;
            }
            if r.hovered() {
                let text = match &s.state {
                    State::Lost(why) | State::ReadOnly(why) => why.as_ref(),
                    State::Loading => tr!("Syncing"),
                    _ if s.quote.delayed => tr!("Delayed"),
                    _ if self.pending.is_some() => tr!("Waiting for IBKR preview…"),
                    _ => issue(seen.err().unwrap_or(Issue::Type)),
                };
                r.on_hover_text(text);
            }
            if pressed.is_err() {
                self.notice = Some(Issue::Moved);
            }
            return;
        }
        if r.hovered() {
            r.on_hover_ui(|ui| {
                let contract = &s.market.contract;
                let symbol = &contract.symbol;
                let expiry = contract.expiry.as_deref().unwrap_or("");
                caption(
                    ui,
                    &format!(
                        "{} · {}",
                        labels::environment(s),
                        labels::account(&s.book.identity.account)
                    ),
                );
                caption(
                    ui,
                    &format!(
                        "{symbol} {expiry} · {} · {}",
                        contract.exchange, contract.currency
                    ),
                );
                caption(
                    ui,
                    &format!(
                        "{} · {} · {}",
                        labels::tif(Tif::Day),
                        labels::session(Session::Regular),
                        label(s, side, kind, false)
                    ),
                );
                if let Some(q) = if side == Side::Buy {
                    &s.quote.ask
                } else {
                    &s.quote.bid
                } {
                    caption(ui, &format!("{} · {}", q.venue, labels::clock(s, q.at)));
                }
                if self.armed && kind == Kind::Limit {
                    line(
                        ui,
                        tr!("Instant sending is on for bid and ask."),
                        kit::ORANGE,
                    );
                }
            });
        }
        match pressed {
            Err(why) => self.notice = Some(why),
            Ok(false) => (),
            Ok(true) => {
                let limit = if kind == Kind::Limit {
                    price(s, side)
                        .map(|p| p.normalize().to_string())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let d = Draft {
                    side,
                    amount: raw.clone(),
                    dollars,
                    fields: Fields {
                        kind,
                        limit,
                        ..Default::default()
                    },
                    ..Draft::default()
                };
                match d.request(s, true) {
                    Ok(r) => {
                        self.notice = None;
                        self.review(s, Arc::new(r), actions);
                    }
                    Err(why) => self.notice = Some(why),
                }
            }
        }
    }

    pub(super) fn quick_panel(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        small: bool,
        actions: &mut Vec<Action>,
    ) {
        ui.horizontal(|ui| {
            caption(ui, tr!("Qty"));
            let w = ui.available_width();
            let stock = s.market.contract.usd_sizing();
            field(
                ui,
                &mut self.quick.quantity,
                if stock { w * 0.42 } else { w },
                "—",
            );
            if stock {
                segments(
                    ui,
                    &mut self.quick.dollars,
                    &[(false, tr!("Shares")), (true, "USD")],
                );
            }
        });
        if self.quick.dollars
            && let Ok((bid, ask)) = s.bbo()
        {
            let visible = self.quick.options.visible;
            let d = Draft {
                amount: self.quick.quantity.clone(),
                dollars: true,
                ..Draft::default()
            };
            for (show, label, price) in [
                (
                    visible[..3].iter().any(|b| *b),
                    tr!("Market orders and buys at the ask"),
                    ask,
                ),
                (visible[3], tr!("Sells at the bid"), bid),
            ] {
                if show {
                    let text = match d.quantity(&s.market.contract, price) {
                        Ok((q, Some(c))) => super::editor::conversion(q, &c),
                        _ => issue(Issue::Size).to_owned(),
                    };
                    caption(ui, &format!("{label} · {text}"));
                }
            }
        }
        for row in presets(s.market.contract.product)
            .chunks_exact(4)
            .take(if small && !self.quick.configure { 1 } else { 2 })
        {
            ui.horizontal(|ui| {
                let w = (ui.available_width() - ui.spacing().item_spacing.x * 3.) / 4.;
                for qty in row {
                    if button(ui, &qty.to_string(), w, None, true).clicked() {
                        self.quick.quantity = qty.to_string();
                    }
                }
            });
        }
        for row in [[0, 1], [2, 3]] {
            ui.horizontal(|ui| {
                let w = (ui.available_width() - ui.spacing().item_spacing.x) / 2.;
                for i in row {
                    if self.quick.options.visible[i] {
                        self.quick_button(ui, s, i, w, false, actions);
                    }
                }
            });
        }
        self.quick.panel.last =
            Seen::capture(s, &self.quick.quantity, self.quick.dollars, self.armed).ok();
        if !small {
            ui.horizontal(|ui| {
                self.arm(ui, s, actions);
                if kit::push_button(ui, None, tr!("Configure…"), true).clicked() {
                    self.quick.configure = !self.quick.configure;
                }
            });
        }
        if self.quick.configure {
            for (i, (side, kind)) in BUTTONS.into_iter().enumerate() {
                kit::switch_row(
                    ui,
                    &label(s, side, kind, false),
                    &mut self.quick.options.visible[i],
                );
            }
        }
    }
}
