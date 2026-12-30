use super::*;
use crate::i18n::tr_c;
use crate::model::broker::ticket::display;
use egui::{Align, vec2};

pub(in crate::ui::trade::ticket) fn summary(r: &Request) -> String {
    let c = &r.market.contract;
    let side = r.order_side();
    let terms = r
        .entry
        .map(labels::terms)
        .unwrap_or_else(|| labels::method(r.exits.method).into());
    tr!(
        "{side} {qty} {symbol} · {terms} · {ccy} · {route}",
        side = labels::side(side),
        qty = r.quantity,
        symbol = c.symbol,
        terms = format!(
            "{} · {} · {}",
            terms,
            labels::tif(r.tif),
            labels::session(r.session)
        ),
        ccy = c.currency,
        route = r.route
    )
}

pub(super) fn show(ui: &mut Ui, s: &Snapshot, review: &mut Review) {
    let p = &review.plan;
    let r = &p.request;
    let c = &r.market.contract;
    warnings(ui, s, p);
    if ui.available_width() >= 490. {
        ui.columns(2, |cols| {
            terms(&mut cols[0], s, r);
            history::show(&mut cols[1], s, r, &mut review.period, &mut review.trace);
        });
    } else {
        terms(ui, s, r);
        history::show(ui, s, r, &mut review.period, &mut review.trace);
    }
    ui.separator();
    if r.entry.is_none() || !r.exits.coverage.slices.is_empty() {
        title(ui, tr!("Exits · app estimates"));
        caption(
            ui,
            &format!(
                "{} · {} · {}",
                labels::session(r.session),
                labels::duration(s, r.exits.tif),
                labels::clock(s, p.arrived)
            ),
        );
        review.exits.show(ui, p);
        ui.separator();
    }
    if r.entry.is_some() {
        figures::amount(ui, r);
        figures::totals(ui, s, p);
    }
    if p.currency != c.currency {
        let fx = p.rate.as_ref().map(|v| {
            format!(
                "1 {} = {} {} · {}",
                c.currency,
                v.value,
                p.currency,
                labels::clock(s, v.at)
            )
        });
        pair(
            ui,
            tr!("Current FX rate · IBKR"),
            fx.as_deref().unwrap_or(tr!("Not provided by IBKR")),
        );
    }
    ui.separator();
    title(
        ui,
        &format!(
            "{} · {} · IBKR · {}",
            tr!("Margin impact"),
            p.currency,
            labels::clock(s, p.arrived)
        ),
    );
    segments(
        ui,
        &mut review.extended,
        &[
            (false, tr_c!("trading session", "Regular")),
            (true, tr!("Extended hours")),
        ],
    );
    let impact = if review.extended {
        p.extended.unwrap_or_default()
    } else {
        p.regular
    };
    margin(ui, impact, r);
    caption(
        ui,
        if r.entry.is_some() {
            tr!("Position assumes a full fill before any attached exits.")
        } else {
            tr!("Position assumes each covered unit exits once.")
        },
    );
    if s.book.identity == r.identity {
        let b = s.account_balances();
        caption(
            ui,
            &format!(
                "IBKR · {} · {}",
                p.currency,
                labels::clock(s, b.map_or(0, |v| v.at))
            ),
        );
        for (name, value) in [
            (tr!("Buying power"), b.and_then(|v| v.buying_power)),
            (tr!("Excess liquidity"), b.and_then(|v| v.excess)),
        ] {
            pair(
                ui,
                name,
                &value
                    .map(display)
                    .unwrap_or_else(|| tr!("Not provided by IBKR").into()),
            );
        }
        caption(
            ui,
            tr!("IBKR does not preview buying power or excess liquidity after the order."),
        );
    }
    if review.void.is_none() {
        let left = (p.arrived.saturating_add(60_000).saturating_sub(s.now)) / 1000;
        caption(ui, &tr!("Preview valid for {seconds} s", seconds = left));
    }
}

fn warnings(ui: &mut Ui, s: &Snapshot, p: &Preview) {
    let r = &p.request;
    let a = &r.identity.account;
    if let Some(other) = &s.header_account
        && other != &a.code
    {
        notice::note(
            ui,
            &tr!(
                "The selected account {selected} differs from this order’s account {order}.",
                selected = labels::masked(other),
                order = labels::account(a)
            ),
            true,
        );
    }
    figures::expiry(ui, s, &r.market.contract);
    if r.short() {
        line(
            ui,
            tr!("This sale opens or increases a short position."),
            kit::ORANGE,
        );
    }
    if r.sale() && r.reserved.max(r.protected) > Number::ZERO {
        line(
            ui,
            tr!(
                "Reduce exits first, wait for IBKR, then close and restore exits for the remaining position."
            ),
            kit::ORANGE,
        );
    }
    if r.sale() && !r.held.fract().is_zero() {
        line(ui, issue(Issue::Fraction), kit::ORANGE);
    }
    let risk = QuoteRisk::for_order(s, r);
    if risk.missing {
        line(ui, issue(Issue::Quote), kit::ORANGE);
    }
    if risk.crosses {
        line(ui, tr!("This limit may fill immediately."), kit::ORANGE);
    }
    if risk.distant {
        line(
            ui,
            tr!("The order price is over 5% from the market."),
            kit::ORANGE,
        );
    }
    if r.session != Session::Regular {
        line(
            ui,
            tr!("A stop limit may trigger without filling. Early hours accept limit orders only."),
            kit::ORANGE,
        );
    }
    if r.exits.method == Method::Master && !r.exits.targets.is_empty() {
        line(
            ui,
            tr!("Targets wait until the entry ends. The master stop covers the first fills."),
            kit::ORANGE,
        );
    }
    if r.exits.method == Method::Alerts {
        line(
            ui,
            tr!("Targets are alerts only. They cannot sell your position."),
            kit::ORANGE,
        );
    }
    if p.layout
        .legs
        .iter()
        .filter(|l| l.terms.kind.trailing())
        .count()
        > 1
    {
        line(
            ui,
            tr!("Each trailing stop starts separately."),
            kit::ORANGE,
        );
    }
    if r.stage {
        line(ui, tr!("Stage inactive at IBKR"), kit::ORANGE);
    }
    let impacts = [Some(p.regular), p.extended].into_iter().flatten();
    let remaining =
        impacts.filter_map(|v| Some((v.available(a.securities).after?, v.equity.after?)));
    if remaining.clone().any(|(n, _)| n < Number::ZERO) {
        notice::note(ui, issue(Issue::Margin), true);
    } else if remaining
        .clone()
        .any(|(n, equity)| n <= equity / Number::from(20))
    {
        line(
            ui,
            tr!("Available funds fall to 5% of equity or less."),
            kit::ORANGE,
        );
    }
    for warning in p.warnings.iter() {
        notice::note(ui, warning, true);
    }
}

fn terms(ui: &mut Ui, s: &Snapshot, r: &Request) {
    let c = &r.market.contract;
    title(ui, &labels::account(&r.identity.account));
    caption(
        ui,
        &format!(
            "{} · {} · {} · #{}",
            c.symbol, c.exchange, c.currency, c.conid
        ),
    );
    if let Some(expiry) = &c.expiry {
        line(ui, &format!("{expiry} × {}", c.multiplier), kit::ORANGE);
    }
    if let Some(usd) = &r.conversion {
        caption(
            ui,
            &tr!(
                "{amount} USD at {price} · {left} USD unspent",
                amount = usd.dollars,
                price = usd.price,
                left = usd.left
            ),
        );
    }
    line(
        ui,
        &format!(
            "{} · {}",
            labels::duration(s, r.tif),
            labels::session(r.session)
        ),
        theme::text_primary(),
    );
    caption(ui, &labels::hours(s, r.window));
    if r.market != s.market || r.identity != s.book.identity || s.book.conid != c.conid {
        return;
    }
    caption(
        ui,
        &format!(
            "{} {} · IBKR · {}",
            tr!("Current position"),
            s.book.position.held,
            labels::clock(s, s.book.position.at)
        ),
    );
    if r.short() {
        figures::short_stock(ui, s);
    }
    let current = s.quote.conid == c.conid;
    for (label, datum, unit) in [
        (
            tr_c!("option chain column", "Last"),
            &s.quote.last,
            c.currency.as_ref(),
        ),
        (tr!("Change %"), &s.quote.change_percent, "%"),
    ] {
        let value = datum
            .as_ref()
            .filter(|_| current)
            .map(|v| format!("{} {unit} · {}", display(v.value), labels::clock(s, v.at)))
            .unwrap_or_else(|| tr!("Not provided by IBKR").into());
        caption(ui, &format!("{label}  {value}"));
    }
    for (label, level) in [
        (tr!("Bid"), &s.quote.bid),
        (tr_c!("order book", "Ask"), &s.quote.ask),
    ] {
        let value = level
            .as_ref()
            .filter(|_| current)
            .map(|v| {
                format!(
                    "{} × {} · {}",
                    v.price,
                    v.size
                        .map(display)
                        .unwrap_or_else(|| tr!("Not provided by IBKR").into()),
                    labels::clock(s, v.at)
                )
            })
            .unwrap_or_else(|| tr!("Not provided by IBKR").into());
        caption(ui, &format!("{label}  {value}"));
    }
}

fn margin(ui: &mut Ui, v: Impact, r: &Request) {
    let securities = r.identity.account.securities;
    let rows = figures::impact_rows(v).into_iter().chain([
        (tr!("Available funds"), v.available(securities)),
        (tr!("Position"), r.position_if_filled()),
    ]);
    let width = ui.available_width();
    egui::Grid::new(ui.scope_id().with("impact"))
        .num_columns(4)
        .min_col_width(1.)
        .spacing(vec2(6., 4.))
        .show(ui, |ui| {
            let left = (width * 0.34).min(158.);
            let cell = ((width - left - 18.) / 3.).max(1.);
            let column = |ui: &mut Ui, label: &str, w: f32, align: Align, tint| {
                ui.allocate_ui_with_layout(vec2(w, 15.), egui::Layout::top_down(align), |ui| {
                    ui.set_width(w);
                    line(ui, label, tint);
                });
            };
            column(ui, "", left, Align::Min, theme::text_secondary());
            for h in figures::headings() {
                column(ui, h, cell, Align::Max, theme::text_secondary());
            }
            ui.end_row();
            for (name, m) in rows {
                column(ui, name, left, Align::Min, theme::text_secondary());
                for n in [m.now, m.change, m.after] {
                    column(
                        ui,
                        &labels::number(n),
                        cell,
                        Align::Max,
                        theme::text_primary(),
                    );
                }
                ui.end_row();
            }
        });
    if !v.complete() {
        caption(ui, tr!("— Not provided by IBKR"));
    }
    caption(
        ui,
        if securities {
            tr!("Available funds are calculated from IBKR equity with loan minus initial margin.")
        } else {
            tr!("Available funds are unavailable for this account type.")
        },
    );
}
