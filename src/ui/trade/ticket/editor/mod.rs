//! The order and exits editor. Text stays editable through incomplete states.
//! Projection and preview share the same parser and the same exchange rules.

mod choices;
mod exits;
mod form;
use super::controls::*;
use super::*;
use crate::i18n::tr;
use crate::i18n::tr_c;
use crate::ui::theme;
use choices::*;
use egui::{Color32, Sense, vec2};
use exits::exits;
pub(super) use form::Form;

pub(super) fn conversion(q: u32, c: &Conversion) -> String {
    tr!(
        "Whole shares {qty} at {price} · {left} USD unspent",
        qty = q,
        price = c.price,
        left = c.left
    )
}

fn order_fields(ui: &mut Ui, f: &mut Fields, route: &Route, start: Option<Number>, focus: bool) {
    let bands = &route.bands;
    if f.kind.trigger() {
        price(
            ui,
            &mut f.trigger,
            tr!("Trigger price"),
            bands,
            start,
            focus,
        );
    }
    if f.kind.limit() || f.kind == Kind::TrailLimit {
        price(
            ui,
            &mut f.limit,
            tr!("Limit price"),
            bands,
            start,
            focus && !f.kind.trigger(),
        );
    }
    if f.kind.trailing() {
        ui.horizontal(|ui| {
            caption(ui, tr!("Trail"));
            field(ui, &mut f.trail, ui.available_width() * 0.45, "—");
            segments(ui, &mut f.percent, &[(false, tr!("Amount")), (true, "%")]);
        });
    }
    if matches!(f.kind, Kind::TrailLimit | Kind::Relative) {
        price(ui, &mut f.offset, tr!("Offset"), bands, None, false);
    }
    if f.kind.trigger() && route.triggers.len() > 1 {
        ui.horizontal(|ui| {
            caption(ui, tr!("Trigger"));
            choice(
                ui,
                &mut f.trigger_method,
                &route.triggers,
                labels::trigger,
                ui.available_width(),
            );
        });
    }
}

pub(super) fn editor(
    ui: &mut Ui,
    s: &Snapshot,
    d: &mut Draft,
    drag: &mut bool,
    form: &mut Form,
    actions: &mut Vec<Action>,
) {
    if *drag && kit::focus::escape_below_popups(ui.ctx()) && kit::focus::take_escape(ui.ctx()) {
        *drag = false;
    }
    let routes = &s.market.routes;
    let focus = form.focus.take();
    let Some(route) = routes.get(d.route) else {
        form.advanced(ui, s, d, actions);
        caption(ui, issue(Issue::Route));
        return;
    };
    let start = s
        .bbo()
        .ok()
        .map(|(bid, ask)| if d.side == Side::Buy { ask } else { bid });
    if d.existing {
        let p = &s.book.position;
        caption(
            ui,
            &tr!(
                "Held {held} · Reserved {reserved} · Available {free}",
                held = p.held,
                reserved = p.committed(),
                free = s.available().unwrap_or(0)
            ),
        );
        if kit::push_button(ui, None, tr!("New order"), true).clicked() {
            *d = Draft::default();
            return;
        }
    } else {
        segments(
            ui,
            &mut d.side,
            &[
                (Side::Buy, tr_c!("side", "Buy")),
                (Side::Sell, tr_c!("side", "Sell")),
            ],
        );
        order_kind(ui, s, d, route);
        order_fields(ui, &mut d.fields, route, start, focus == Some(Role::Entry));
        if d.fields.kind.limit()
            && let Ok((bid, ask)) = s.bbo()
        {
            ui.horizontal(|ui| {
                let w = (ui.available_width() - ui.spacing().item_spacing.x * 2.) / 3.;
                for (label, v) in [
                    (tr!("Bid"), bid),
                    (tr!("Mid"), (bid + ask) / Number::TWO),
                    (tr_c!("order book", "Ask"), ask),
                ] {
                    if button(ui, label, w, None, true).clicked()
                        && let Some(p) = snap(&route.bands, v)
                    {
                        d.fields.limit = p.to_string();
                    }
                }
            });
        }
    }
    quantity(ui, s, d);
    let size = d.size(s, d.fields.terms(route).ok()).ok();
    if let Some((q, Some(c))) = &size {
        caption(ui, &conversion(*q, c));
    }
    duration(ui, s, d);
    ui.separator();
    kit::switch_row(ui, tr!("Drag on chart"), drag);
    exits(ui, s, d, route, size.map(|v| v.0), focus);
    form.advanced(ui, s, d, actions);
    if s.market.proof.staging && !d.existing {
        kit::switch_row(ui, tr!("Stage inactive at IBKR"), &mut d.stage);
    }
    let r = match form.projection(s, d) {
        Ok(r) => r,
        Err(why) => {
            line(ui, issue(why), kit::ORANGE);
            return;
        }
    };
    if r.short() {
        figures::short_stock(ui, s);
    }
    if r.entry.is_some() {
        figures::amount(ui, &r);
    }
    if let Some((reward, risk)) = r.reward_risk() {
        pair(
            ui,
            tr!("Target / stop · app estimates"),
            &format!("{reward:+} / {risk:+} {}", r.market.contract.currency),
        );
    }
    if let Some(m) = r.exits.master {
        pair(
            ui,
            tr!("Master stop"),
            &format!("{} × {}", r.quantity, labels::terms(m)),
        );
    }
    if let Some(p) = &s.reply
        && p.request == r
    {
        if p.decision == Decision::Accepted {
            figures::totals(ui, s, p);
            if let Err(why) = p.check(s, &r) {
                line(ui, issue(why), kit::ORANGE);
            }
        } else if p.decision == Decision::Waiting {
            ui.add(kit::loading::LoadingIndicator::new().size(14.));
        }
    }
}
