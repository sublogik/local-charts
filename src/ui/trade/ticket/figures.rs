//! Keep a refusal visible even when the reader could not construct a plan.
//! Identify the reply by order, account, market and time, not by the draft
//! that happens to be open while it arrives.

use super::controls::*;
use super::*;
use crate::i18n::{tr, tr_c};
use crate::model::broker::ticket::display;
use crate::ui::trade::notice;

pub(super) fn impact_rows(v: Impact) -> [(&'static str, Margin); 3] {
    [
        (tr!("Equity with loan"), v.equity),
        (tr!("Initial margin"), v.initial),
        (tr!("Maintenance margin"), v.maintenance),
    ]
}

pub(super) fn headings() -> [&'static str; 3] {
    [tr!("Now"), tr!("Change"), tr!("After")]
}

fn missing(ui: &mut Ui, session: &str, impact: Impact) {
    if impact.complete() {
        return;
    }
    caption(ui, session);
    for (name, m) in impact_rows(impact) {
        if !m.complete() {
            let cells = headings()
                .into_iter()
                .zip([m.now, m.change, m.after])
                .filter_map(|(column, value)| value.is_none().then_some(column))
                .collect::<Vec<_>>()
                .join(" · ");
            pair(ui, name, &cells);
        }
    }
}

pub(super) fn reply_notice(ui: &mut Ui, s: &Snapshot) {
    let Some(p) = &s.reply else { return };
    if p.request.identity != s.book.identity || p.request.market.contract != s.market.contract {
        return;
    }
    match &p.decision {
        Decision::Refused { code, reason } => {
            notice::note(ui, &format!("IBKR {code} · {reason}"), true)
        }
        Decision::WarningOnly(w) => notice::note(ui, w, true),
        Decision::Incomplete => notice::note(ui, issue(Issue::Incomplete), true),
        Decision::Accepted if p.check(s, &p.request) == Err(Issue::Incomplete) => {
            notice::note(ui, issue(Issue::Incomplete), true)
        }
        _ => return,
    }
    caption(
        ui,
        &format!(
            "{} · {}",
            confirmation::summary(&p.request),
            labels::clock(s, p.arrived)
        ),
    );
    for warning in p.warnings.iter() {
        notice::note(ui, warning, true);
    }
    if matches!(
        p.decision,
        Decision::Incomplete | Decision::Accepted | Decision::WarningOnly(_)
    ) {
        let c = &p.request.market.contract;
        if !p.regular.complete()
            || !p.extended.is_some_and(Impact::complete)
            || (p.request.entry.is_some() && p.commission.is_none())
            || (p.currency != c.currency && p.rate.is_none())
        {
            line(ui, tr!("Not provided by IBKR"), kit::ORANGE);
            missing(ui, tr_c!("trading session", "Regular"), p.regular);
            missing(ui, tr!("Extended hours"), p.extended.unwrap_or_default());
            if p.request.entry.is_some() && p.commission.is_none() {
                caption(ui, tr!("Commission"));
            }
            if p.currency != c.currency && p.rate.is_none() {
                caption(ui, tr!("Current FX rate · IBKR"));
            }
        }
    }
    ui.separator();
}

pub(super) fn amount(ui: &mut Ui, r: &Request) {
    pair(
        ui,
        tr!("Order value"),
        &format!("{} {}", display(r.notional), r.market.contract.currency),
    );
    if r.entry.is_some_and(|e| e.limit.is_none()) {
        caption(
            ui,
            &tr!(
                "App estimate at {price} {currency}. The fill price may differ.",
                price = r.reference,
                currency = r.market.contract.currency
            ),
        );
    }
}

pub(super) fn totals(ui: &mut Ui, s: &Snapshot, p: &Preview) {
    let r = &p.request;
    if r.entry.is_none() {
        return;
    }
    caption(ui, &format!("IBKR · {}", labels::clock(s, p.arrived)));
    pair(ui, tr!("Commission"), &labels::money(p.commission.as_ref()));
    pair(
        ui,
        tr!("Total"),
        &p.total()
            .map(|v| format!("{} {}", display(v), r.market.contract.currency))
            .unwrap_or_else(|| tr!("Not available").into()),
    );
}

pub(super) fn short_stock(ui: &mut Ui, s: &Snapshot) {
    if s.market.contract.product != Product::Stock {
        return;
    }
    for (label, datum, unit) in [
        (tr!("Shares available to short"), &s.quote.shortable, ""),
        (tr!("Borrow fee"), &s.quote.fee_percent, "%"),
    ] {
        let value = datum
            .as_ref()
            .filter(|_| s.quote.conid == s.market.contract.conid)
            .map(|v| format!("{}{unit} · {}", display(v.value), labels::clock(s, v.at)))
            .unwrap_or_else(|| tr!("Not provided by IBKR").into());
        pair(ui, label, &value);
    }
}

pub(super) fn expiry(ui: &mut Ui, s: &Snapshot, c: &Contract) {
    if let Some(end) = c.last_trade
        && end.saturating_sub(s.now) <= 5 * 86_400_000
    {
        line(
            ui,
            &tr!(
                "Expires {date}",
                date = labels::local(s, end).unwrap_or_default()
            ),
            kit::ORANGE,
        );
    }
}
