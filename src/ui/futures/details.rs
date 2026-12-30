use super::columns::{band, fit, rule};
use super::data::*;
use super::rows::{Intent, Leg, Role, Row};
use super::words::{self, DASH, MASK};
use crate::i18n::{tr, tr_c};
use crate::model::futures::{Contract, Reference, Sample};
use crate::ui::{kit, theme};
use eframe::egui::{self, Align2, Sense, Ui, vec2};

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Spec {
    pub front: std::sync::Arc<Contract>,
    pub margin: Option<Sample<Margin>>,
    pub pending: bool,
}

impl Spec {
    pub fn read(
        s: &Snapshot<'_>,
        root: &crate::model::futures::Root,
        wants: &mut Wants,
    ) -> Option<Self> {
        let chain = s.chain(root)?;
        let front = chain.front(s.now_ms)?;
        let (want, margin) = s.margin(front);
        wants.margin = want;
        Some(Self {
            front: front.clone(),
            margin,
            pending: want.is_some(),
        })
    }

    fn amounts(&self, s: &Snapshot<'_>, small: bool) -> String {
        if s.private {
            return MASK.into();
        }
        if matches!(s.state, State::ReadOnly(_)) {
            return tr!("Margin unavailable (read-only)").into();
        }
        match self.margin.as_ref().map(|m| &m.value) {
            Some(Margin::Reported {
                initial,
                maintenance,
                currency,
            }) => {
                let i = words::cash(Some(*initial), currency, false, small);
                let m = words::cash(Some(*maintenance), currency, false, small);
                if small {
                    tr!(
                        "Init {initial} / Maint {maintenance}",
                        initial = i,
                        maintenance = m
                    )
                } else {
                    tr!(
                        "Initial {initial} · Maintenance {maintenance}",
                        initial = i,
                        maintenance = m
                    )
                }
            }
            Some(Margin::Checking) => tr!("Checking…").into(),
            _ if self.pending => tr!("Checking…").into(),
            _ => tr!("Margin unavailable").into(),
        }
    }

    pub fn strip(&self, ui: &mut Ui, s: &Snapshot<'_>) -> Option<bool> {
        let area = band(ui, 26.0);
        if !ui.is_rect_visible(area) {
            return None;
        }
        let rect = area.shrink2(vec2(7.0, 1.0));
        let small = area.width() < 560.0;
        let multiplier = words::price(self.front.terms.multiplier, s.private);
        let m = if small {
            tr!("Mult {multiplier}", multiplier = multiplier)
        } else {
            tr!("Multiplier {multiplier}", multiplier = multiplier)
        };
        let margin = self.amounts(s, small);
        let label = if small {
            format!("{m}  ·  {margin}")
        } else {
            let tick = tr!(
                "Tick {size} ({value})",
                size = words::price(self.front.terms.tick(), s.private),
                value = words::cash(
                    self.front.terms.tick_value(),
                    self.front.root.currency(),
                    s.private,
                    false
                )
            );
            let name = words::name(&self.front, true);
            format!("{name}   ·   {m}   ·   {tick}   ·   {margin}")
        };
        let r = ui.interact(
            area,
            ui.scope_id()
                .with(("spec", self.front.con_id, s.generation, s.account)),
            Sense::click(),
        );
        if r.hovered() {
            ui.painter().rect_filled(area, 0.0, kit::primary(0.045));
        }
        let tint = theme::text_secondary();
        let g = fit(ui, &label, 11.0, tint, rect.width());
        ui.painter().galley(
            Align2::LEFT_CENTER
                .align_size_within_rect(g.size(), rect)
                .min,
            g,
            tint,
        );
        rule(ui, area);
        Some(
            r.on_hover_ui(|ui| {
                ui.label(words::name(&self.front, false));
                ui.label(tr!("1-contract margin (for your account)"));
                ui.label(self.amounts(s, false));
                if let Some(sample) = &self.margin
                    && !s.private
                {
                    ui.label(words::clock(sample.at_ms, &s.zone, true));
                }
            })
            .clicked(),
        )
    }
}

fn pair(ui: &mut Ui, label: &str, text: impl AsRef<str>) {
    let width = (ui.available_width() * 0.39).min(156.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.label(kit::text(
                label,
                11.0,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        });
        ui.add(
            egui::Label::new(kit::text(
                text.as_ref(),
                12.0,
                kit::REGULAR,
                theme::text_primary(),
            ))
            .wrap(),
        );
    });
}

fn observed(ui: &mut Ui, s: &Snapshot<'_>, label: &str, value: String, time: Option<i64>) {
    let text = if let Some(ms) = time.filter(|ms| *ms > 0 && *ms <= s.now_ms) {
        format!(
            "{value}  ·  {}",
            words::observation_time(ms, s.now_ms, &s.zone)
        )
    } else {
        DASH.into()
    };
    pair(ui, label, text);
}

fn quote(ui: &mut Ui, a: &Leg, s: &Snapshot<'_>) {
    let m = &a.month;
    let now = s.now_ms;
    let q = a.prices();
    if let Some(h) = &a.history
        && let Some(last) = h.days().last()
    {
        pair(ui, tr!("Daily history"), words::date(Some(last.day), false));
        pair(
            ui,
            tr_c!("price", "Close"),
            words::price(Some(last.close), s.private),
        );
        if let Some(n) = last.volume {
            pair(
                ui,
                tr!("Volume"),
                crate::format::group_thousands(&n.to_string()),
            );
        }
        ui.label(tr!(
            "received {when}",
            when = words::clock(h.at_ms, &s.zone, true)
        ));
    }
    if m.expired(now) {
        return;
    }
    let price = |p: Option<Sample<f64>>| words::price(p.map(|p| p.value), s.private);
    let last = q.and_then(|q| q.last_at(now));
    let (bid, ask) = q.map(|q| q.sides(now)).unwrap_or_default();
    if let Some(q) = q {
        pair(ui, tr!("Market data"), words::feed(q.feed));
    }
    for (label, p) in [
        (
            if q.is_some_and(|q| !q.trade_time_known) {
                tr!("Last price received")
            } else {
                tr!("Last")
            },
            last,
        ),
        (tr!("Bid"), bid),
        (tr_c!("order book", "Ask"), ask),
    ] {
        observed(ui, s, label, price(p), p.map(|p| p.at_ms));
    }
    if let Some(q) = q {
        let reference = q
            .reference
            .filter(|p| p.known(now) && m.hours.display_day(now) == Some(p.value.0));
        let close = reference.map(|r| r.value.1);
        let label = match close {
            Some(Reference::PreviousClose(_)) => tr!("Previous close"),
            _ => tr!("Settlement"),
        };
        observed(
            ui,
            s,
            label,
            words::price(close.map(Reference::value), s.private),
            reference.map(|p| p.at_ms),
        );
        let pct = q
            .change(m, now)
            .map(|(_, v)| format!("{v:+.2}%"))
            .unwrap_or_else(|| DASH.into());
        pair(ui, tr!("Change"), if s.private { MASK } else { &pct });
    }
    for (label, p) in [
        (tr!("Volume"), q.and_then(|q| q.volume_at(m, now))),
        (tr!("Open interest"), q.and_then(|q| q.open_interest)),
    ] {
        let value = p
            .map(|p| crate::format::group_thousands(&p.value.to_string()))
            .unwrap_or_default();
        observed(ui, s, label, value, p.map(|p| p.at_ms));
    }
    if let Some(last) = last {
        pair(
            ui,
            tr!("Contract value"),
            words::cash(
                m.terms.notional(last.value),
                m.root.currency(),
                s.private,
                false,
            ),
        );
    }
}

fn facts(ui: &mut Ui, a: &Leg, s: &Snapshot<'_>) {
    let m = &a.month;
    let now = s.now_ms;
    let currency = m.root.currency();
    pair(
        ui,
        tr!("Contract"),
        format!(
            "{} · {} · {} · {}",
            words::name(m, false),
            m.local_symbol,
            m.root.exchange(),
            currency
        ),
    );
    if m.roll_hint(now) {
        // Expiry alone can trigger a reminder. Never imply that a missing
        // first notice or last trading date was checked.
        let reminder = if m.first_notice.is_some() && m.last_trade.is_some() {
            tr!("Check the next month before first notice or the last trade.")
        } else {
            tr!("Check the next contract month.")
        };
        ui.colored_label(kit::ORANGE, reminder);
    }
    pair(
        ui,
        tr!("Last trading day"),
        words::date(m.last_trade, false),
    );
    if let Some(ms) = m.stops_ms {
        pair(
            ui,
            tr!("Last trade in local time"),
            words::clock(ms, &s.zone, true),
        );
    }
    pair(ui, tr!("Expires"), words::date(m.expiration, false));
    if let Some(days) = m.days_to_expiry(now).filter(|d| *d >= 0) {
        ui.label(tr!("Expires in {days}d", days = days));
    }
    pair(
        ui,
        tr!("First notice day"),
        match m.first_notice {
            Some(day) => words::date(Some(day), false),
            None => tr!("Unknown").to_owned(),
        },
    );
    pair(
        ui,
        tr!("Multiplier"),
        words::price(m.terms.multiplier, s.private),
    );
    pair(
        ui,
        tr!("Tick size"),
        words::price(m.terms.tick(), s.private),
    );
    pair(
        ui,
        tr!("Tick value"),
        words::cash(m.terms.tick_value(), currency, s.private, false),
    );
    if let Some(window) = m.hours.window(now) {
        let label = if window.is_open {
            tr!("Session in local time")
        } else {
            tr!("Next session in local time")
        };
        pair(ui, label, words::session(window.session, &s.zone, true));
        pair(
            ui,
            tr!("Daily break"),
            window
                .pause
                .map(|p| words::session(p, &s.zone, true))
                .unwrap_or_else(|| DASH.into()),
        );
    } else {
        pair(ui, tr!("Session in local time"), DASH);
    }
    pair(
        ui,
        tr!("Contract details"),
        words::clock(a.at_ms, &s.zone, true),
    );
}

/// The hover card fits alongside a small table. The inspector has all fields.
pub(super) fn summary(ui: &mut Ui, row: &Row, s: &Snapshot<'_>) {
    let Some(a) = &row.near else { return };
    ui.set_max_width((ui.ctx().content_rect().width() - 28.0).clamp(160.0, 350.0));
    ui.spacing_mut().item_spacing = vec2(6.0, 3.0);
    ui.label(kit::text(
        words::title(row, false),
        13.0,
        kit::SEMIBOLD,
        theme::text_primary(),
    ));
    if let Some(far) = &row.far {
        ui.label(tr!(
            "Indicative spread. The near month minus the far month."
        ));
        for leg in [a, far] {
            let last = leg.prices().and_then(|q| q.last_at(s.now_ms));
            observed(
                ui,
                s,
                &words::name(&leg.month, true),
                words::price(last.map(|p| p.value), s.private),
                last.map(|p| p.at_ms),
            );
        }
    } else {
        let m = &a.month;
        if m.expired(s.now_ms) {
            quote(ui, a, s);
        } else {
            ui.label(tr!(
                "Tick {size} ({value})",
                size = words::price(m.terms.tick(), s.private),
                value = words::cash(m.terms.tick_value(), m.root.currency(), s.private, false)
            ));
            if let Some(w) = m.hours.window(s.now_ms) {
                pair(
                    ui,
                    if w.is_open {
                        tr!("Session in local time")
                    } else {
                        tr!("Next session in local time")
                    },
                    words::session(w.session, &s.zone, false),
                );
                if let Some(pause) = w.pause {
                    pair(
                        ui,
                        tr!("Daily break"),
                        words::session(pause, &s.zone, false),
                    );
                }
            }
            if let Some(last) = a.prices().and_then(|q| q.last_at(s.now_ms)) {
                observed(
                    ui,
                    s,
                    tr!("Last"),
                    words::price(Some(last.value), s.private),
                    Some(last.at_ms),
                );
            }
            if let Some(position) = a.position {
                pair(
                    ui,
                    tr!("Open position"),
                    words::position(position.value, s.private),
                );
            }
        }
    }
    ui.label(kit::text(
        tr!("Double-click for contract details."),
        11.0,
        kit::REGULAR,
        theme::text_secondary(),
    ));
}

fn position(ui: &mut Ui, a: &Leg, row: &Row, s: &Snapshot<'_>, actions: &mut Vec<Action>) {
    let Some(p) = a.position else { return };
    ui.horizontal_wrapped(|ui| {
        let color = if words::protection(p.value).is_some() {
            kit::ORANGE
        } else {
            theme::text_primary()
        };
        ui.label(kit::text(
            tr!("Open position"),
            11.0,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        ui.colored_label(color, words::position(p.value, s.private));
        ui.label(kit::text(
            words::observation_time(p.at_ms, s.now_ms, &s.zone),
            11.0,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        let action = row.action(Intent::Check, s);
        if kit::push_button(ui, None, tr!("Check protection"), action.is_some()).clicked()
            && let Some(action) = action
        {
            actions.push(action);
        }
    });
}

fn spread(ui: &mut Ui, row: &Row, a: &Leg, b: &Leg, s: &Snapshot<'_>) {
    ui.label(tr!(
        "Indicative spread. The near month minus the far month."
    ));
    let spread = row.spread(s.now_ms);
    for (name, p) in [
        (tr!("Last"), spread.and_then(|v| v.last)),
        (tr!("Bid"), spread.and_then(|v| v.bid)),
        (tr_c!("order book", "Ask"), spread.and_then(|v| v.ask)),
    ] {
        observed(
            ui,
            s,
            name,
            words::price(p.map(|p| p.value), s.private),
            p.map(|p| p.at_ms),
        );
    }
    let leg = |ui: &mut Ui, leg: &Leg| {
        ui.separator();
        ui.label(kit::text(
            words::name(&leg.month, false),
            13.0,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        quote(ui, leg, s);
    };
    if ui.available_width() >= 700.0 {
        ui.columns(2, |cols| {
            leg(&mut cols[0], a);
            leg(&mut cols[1], b);
        });
    } else {
        leg(ui, a);
        leg(ui, b);
    }
}

fn inspection_body(
    ui: &mut Ui,
    row: &Row,
    a: &Leg,
    s: &Snapshot<'_>,
    spec: Option<&Spec>,
    actions: &mut Vec<Action>,
) {
    if let Some(b) = &row.far {
        spread(ui, row, a, b, s);
        return;
    }
    if row.role == Role::Continuous {
        ui.label(tr!(
            "Continuous (charts only — orders use {front})",
            front = words::name(&a.month, false)
        ));
    } else {
        if let Err(reason) = a.access {
            ui.colored_label(kit::ORANGE, words::reason(reason));
        }
        position(ui, a, row, s, actions);
    }
    if let Some(spec) = spec {
        let amounts = spec.amounts(s, false);
        let amounts = if let Some(m) = &spec.margin
            && !s.private
        {
            format!(
                "{amounts}  ·  {}",
                words::observation_time(m.at_ms, s.now_ms, &s.zone)
            )
        } else {
            amounts
        };
        pair(ui, tr!("1-contract margin (for your account)"), amounts);
    }
    ui.separator();
    if ui.available_width() >= 740.0 {
        ui.columns(2, |cols| {
            facts(&mut cols[0], a, s);
            quote(&mut cols[1], a, s);
        });
    } else {
        facts(ui, a, s);
        ui.separator();
        quote(ui, a, s);
    }
}

pub(super) fn inspector(
    ui: &mut Ui,
    row: Option<&Row>,
    s: &Snapshot<'_>,
    spec: Option<&Spec>,
    actions: &mut Vec<Action>,
) -> bool {
    use crate::ui::icons::Icon;
    let mut close = false;
    ui.spacing_mut().item_spacing = vec2(6.0, 4.0);
    let Some((row, a)) = row.and_then(|r| Some((r, r.near.as_ref()?))) else {
        let back = kit::push_button(ui, None, tr!("Back"), true).clicked();
        crate::ui::trade::notice::note(ui, tr!("The selected contract is unavailable."), false);
        return back;
    };
    // Keep the real month next to the actions even when details scroll.
    // An account or action change during a click invalidates the press.
    let identity = (row.key(), a.month.con_id, s.generation, s.account);
    ui.push_id(
        (
            identity,
            a.watched,
            a.position.map(|p| p.value),
            a.access.is_ok(),
        ),
        |ui| {
            let compact = ui.available_width() < 460.0;
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(6, 3))
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        close = kit::push_button(ui, None, tr!("Back"), true).clicked();
                        ui.add_space(3.0);
                        ui.label(kit::text(
                            words::title(row, compact),
                            13.0,
                            kit::SEMIBOLD,
                            theme::text_primary(),
                        ));
                        if !matches!(row.role, Role::Continuous | Role::Spread) {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                            let watch = row.action(Intent::Watch, s);
                            let (icon, tip) = if a.watched {
                                (Icon::WatchlistCheck, tr!("Remove from watchlist"))
                            } else {
                                (Icon::WatchlistAdd, tr!("Add to watchlist"))
                            };
                            if kit::hover_button(
                                ui,
                                rect,
                                ui.scope_id().with("watch"),
                                icon,
                                tip,
                                true,
                                watch.is_some(),
                            )
                            .clicked()
                                && let Some(action) = watch
                            {
                                actions.push(action);
                            }
                            let trade = row.action(Intent::Trade, s);
                            if kit::push_button(ui, None, tr!("Trade"), trade.is_some()).clicked()
                                && let Some(action) = trade
                            {
                                actions.push(action);
                            }
                        }
                    });
                });
            egui::ScrollArea::vertical()
                .id_salt(("contract", identity))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    egui::Frame::new().inner_margin(8).show(ui, |ui| {
                        inspection_body(ui, row, a, s, spec, actions);
                    });
                });
        },
    );
    close
}
