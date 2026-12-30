//! The initial stop is one broker order. Show what it becomes in its own
//! pair, separate from what goes out with the entry. Only the visible lines
//! need drawing. This cache lives exactly as long as the immutable review.
use super::*;
use crate::i18n::{self, Locale};
use egui::{Color32, Galley, Sense, pos2, vec2};

#[derive(Default)]
pub(super) struct Table {
    key: Option<(f32, f32, Locale)>,
    rows: Vec<Row>,
}

enum Row {
    Heading(Arc<Galley>),
    Order {
        target: bool,
        role: Arc<Galley>,
        terms: Arc<Galley>,
        estimate: Arc<Galley>,
    },
}

impl Table {
    pub fn show(&mut self, ui: &mut Ui, p: &Preview) {
        let width = ui.available_width().max(1.);
        let key = (width, ui.ctx().pixels_per_point(), i18n::current());
        let slim = width < 460.;
        let leading = if slim { 86. } else { 106. };
        let tail = if slim { 0. } else { width * 0.36 };
        if self.key != Some(key) {
            self.rows.clear();
            self.key = Some(key);
            let text = |s: &str, width: f32| {
                kit::paragraph(
                    ui,
                    s,
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    Color32::PLACEHOLDER,
                    width.max(1.),
                )
            };
            let heading = |label: &str| Row::Heading(text(label, width));
            let row = |role: Role, label: &str, terms: &str, price: Option<Number>, qty: u32| {
                Row::Order {
                    target: matches!(role, Role::Target(_)),
                    role: text(label, leading - 5.),
                    terms: text(terms, width - leading - tail - 5.),
                    estimate: text(
                        &estimate(p, price, qty),
                        if slim { width - leading } else { tail },
                    ),
                }
            };
            let instruction = |side, quantity, terms| {
                format!(
                    "{} {} · {}",
                    labels::side(side),
                    quantity,
                    labels::terms(terms)
                )
            };
            let master = p.layout.master;
            let mut timing = None;
            for leg in p
                .layout
                .legs
                .iter()
                .filter(|l| !matches!(l.role, Role::Entry | Role::Sale))
            {
                if timing != Some(leg.timing) {
                    let method = match leg.timing {
                        Timing::Initial => labels::method(p.request.exits.method),
                        Timing::Deferred => tr!("After entry ends"),
                        Timing::AfterFill => tr!("New review after fill"),
                    };
                    self.rows.push(heading(method));
                    timing = Some(leg.timing);
                }
                let mut label = labels::role(leg.role);
                if leg.paired {
                    label.push_str(&format!(" · OCA-2 #{}", leg.pair));
                }
                self.rows.push(row(
                    leg.role,
                    &label,
                    &instruction(leg.side, leg.quantity, leg.terms),
                    leg.terms.price(),
                    leg.quantity,
                ));
            }
            if let Some(m) = master
                && (m.retained != p.request.quantity
                    || p.request.exits.master != Some(m.final_terms))
            {
                self.rows.push(heading(&tr!(
                    "Retained stop · {role} · #{pair}",
                    role = labels::role(m.role),
                    pair = m.pair
                )));
                // This describes a change in place, never another stop to add.
                self.rows.push(row(
                    m.role,
                    &format!("OCA-2 #{}", m.pair),
                    &instruction(p.request.side.opposite(), m.retained, m.final_terms),
                    m.final_terms.price(),
                    m.retained,
                ));
            }
            for alert in p.layout.alerts.iter() {
                self.rows.push(row(
                    alert.role,
                    &format!("{} · {}", labels::role(alert.role), tr!("Alert")),
                    &format!(
                        "{} × {}",
                        alert.quantity,
                        labels::number(alert.terms.price())
                    ),
                    alert.terms.price(),
                    alert.quantity,
                ));
            }
        }
        for row in &self.rows {
            match row {
                Row::Heading(label) => {
                    let (r, _) =
                        ui.allocate_exact_size(vec2(width, label.size().y), Sense::hover());
                    if ui.is_rect_visible(r) {
                        ui.painter()
                            .galley(r.min, label.clone(), theme::text_secondary());
                    }
                }
                Row::Order {
                    target,
                    role,
                    terms,
                    estimate,
                } => {
                    let first = role.size().y.max(terms.size().y);
                    let height = if slim {
                        first + estimate.size().y
                    } else {
                        first.max(estimate.size().y)
                    };
                    let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let tint = if *target { theme::up() } else { theme::down() };
                    ui.painter().galley(r.min, role.clone(), tint);
                    ui.painter().galley(
                        pos2(r.left() + leading, r.top()),
                        terms.clone(),
                        theme::text_primary(),
                    );
                    ui.painter().galley(
                        pos2(
                            r.right() - estimate.size().x,
                            r.bottom() - estimate.size().y,
                        ),
                        estimate.clone(),
                        tint,
                    );
                }
            }
        }
    }
}
fn estimate(p: &Preview, price: Option<Number>, qty: u32) -> String {
    let Some(amount) = price.and_then(|v| p.request.estimate(v, qty)) else {
        return "—".into();
    };
    let c = &p.request.market.contract;
    let mut value = format!("{amount:+} {}", c.currency);
    if c.currency != p.currency {
        let base = p
            .rate
            .as_ref()
            .and_then(|fx| amount.checked_mul(fx.value))
            .map(|n| n.round_dp(2));
        value.push_str(&format!(" / {} {}", labels::number(base), p.currency));
    }
    value
}
