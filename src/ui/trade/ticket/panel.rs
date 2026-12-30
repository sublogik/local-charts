use super::controls::*;
use super::*;
use crate::i18n::tr;
use crate::i18n::tr_c;
use crate::ui::{
    theme,
    trade::{fields, notice},
};
use egui::vec2;

impl Ticket {
    pub(super) fn panel(&mut self, ui: &mut Ui, s: &Snapshot, sidebar: bool) -> Vec<Action> {
        self.sync(s);
        if s.state == State::Off {
            return vec![];
        }
        let mut actions = vec![];
        if !self.initialized {
            if ui.available_height() < 275. && ui.available_width() < 420. {
                self.mode = Mode::Quick;
            }
            self.initialized = true;
        }
        let cold = self.kept.take().filter(|k| k.matches(s));
        let waking = cold.as_ref();
        let market = &s.market.contract;
        ui.push_id(
            ("ibkr_ticket", market.conid, s.book.identity.generation),
            |ui| {
                ui.set_max_width(ui.available_width().min(440.));
                let small = ui.available_height() < 270. && ui.available_width() < 420.;
                ui.spacing_mut().item_spacing = vec2(5., if small { 2. } else { 4. });
                mode_rule(ui, s);
                ui.horizontal(|ui| {
                    let open =
                        if s.privacy || s.book.conid != market.conid || s.book.orders.is_empty() {
                            tr!("Open orders").to_owned()
                        } else {
                            format!("{} ({})", tr!("Open orders"), s.book.orders.len())
                        };
                    let contents = [
                        (Mode::Ticket, tr!("Order")),
                        (Mode::Quick, tr!("Quick")),
                        (Mode::Open, open.as_str()),
                    ];
                    let w = ui.available_width() - if sidebar { 33. } else { 0. };
                    ui.allocate_ui(vec2(w, 24.), |ui| segments(ui, &mut self.mode, &contents));
                    if sidebar
                        && button(ui, "×", 26., None, true)
                            .on_hover_text(tr!("Close"))
                            .clicked()
                    {
                        actions.push(Action::CloseSidebar);
                    }
                });
                ui.horizontal(|ui| {
                    badge(ui, s);
                    if s.privacy {
                        caption(ui, "••••");
                        return;
                    }
                    let options = s.accounts.iter().map(labels::account).collect::<Vec<_>>();
                    let current = s
                        .accounts
                        .iter()
                        .position(|a| a == &s.book.identity.account)
                        .unwrap_or(options.len());
                    let compact_arm = small && self.mode == Mode::Quick && !sidebar;
                    let width = ui.available_width()
                        - if sidebar {
                            62.
                        } else if compact_arm {
                            106.
                        } else {
                            0.
                        };
                    if let Some(i) = picker(
                        ui,
                        width,
                        &options,
                        current,
                        !options.is_empty(),
                        tr!("Account"),
                    ) {
                        self.disarming = self.armed;
                        self.armed = false;
                        self.pending = None;
                        actions.push(Action::SelectAccount(s.accounts[i].clone()));
                    }
                    if compact_arm {
                        self.arm(ui, s, &mut actions);
                        if button(ui, "…", 20., None, true)
                            .on_hover_text(tr!("Configure…"))
                            .clicked()
                        {
                            self.quick.configure = !self.quick.configure;
                        }
                    }
                    if sidebar
                        && button(
                            ui,
                            if self.pinned {
                                tr!("Pinned")
                            } else {
                                tr!("Follow")
                            },
                            56.,
                            None,
                            true,
                        )
                        .clicked()
                    {
                        self.pinned = !self.pinned;
                        actions.push(Action::Pin(self.pinned.then(|| s.market.clone())));
                    }
                });
                if s.privacy {
                    title(ui, &market.symbol);
                    caption(ui, issue(Issue::Privacy));
                    return;
                }
                if s.book.conid != market.conid {
                    self.rows.clear();
                    title(ui, &market.symbol);
                    caption(ui, issue(Issue::Position));
                    return;
                }
                if let Some(k) = waking {
                    ui.set_opacity(0.72);
                    caption(
                        ui,
                        &tr!("Snapshot · {time}", time = labels::clock(s, k.as_of)),
                    );
                    hero(ui, s, &k.quote, &k.position, true, None);
                    rows::snapshot(ui, s, &k.orders);
                    if matches!(s.state, State::Ready | State::ReadOnly(_)) {
                        ui.ctx().request_repaint();
                    }
                    return;
                }
                if s.state == State::Loading || s.state == State::Asleep {
                    ui.horizontal(|ui| {
                        ui.add(kit::loading::LoadingIndicator::new().size(14.));
                        caption(
                            ui,
                            &tr!(
                                "Snapshot · {time}",
                                time = labels::clock(s, s.book.complete_at)
                            ),
                        );
                    });
                }
                if self.armed && !(small && self.mode == Mode::Quick && !sidebar) {
                    line(
                        ui,
                        tr!("Instant sending is on for bid and ask."),
                        kit::ORANGE,
                    );
                }
                if let Some(why) = self.notice {
                    ui.horizontal_wrapped(|ui| {
                        line(ui, issue(why), kit::RED);
                        if button(ui, "×", 22., None, true).clicked() {
                            self.notice = None;
                        }
                    });
                }
                let footer = self.mode == Mode::Ticket;
                let reserve = if footer { 36. } else { 0. } + if sidebar { 23. } else { 0. };
                let height = (ui.available_height() - reserve).max(32.);
                let enabled = s.access().is_ok() && self.review.is_none() && self.pending.is_none();
                let compact = small;
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(("ticket_body", self.mode as u8))
                    .auto_shrink([false, false])
                    .max_height(height);
                if std::mem::take(&mut self.restore_scroll) {
                    scroll = scroll.vertical_scroll_offset(self.scroll);
                }
                if self.mode != Mode::Open {
                    self.rows.clear();
                }
                let area = scroll.show(ui, |ui| {
                    if let State::Lost(reason) | State::ReadOnly(reason) = &s.state {
                        notice::note(ui, reason, true);
                        caption(
                            ui,
                            &tr!(
                                "Last confirmed · {time}",
                                time = labels::clock(s, s.book.complete_at)
                            ),
                        );
                        if matches!(s.state, State::Lost(_))
                            && kit::push_button(ui, None, tr!("Reconnect"), true).clicked()
                        {
                            actions.push(Action::Reconnect);
                        }
                    }
                    if let Err(why) = s.access()
                        && why != Issue::State
                    {
                        notice::note(ui, issue(why), true);
                        if why == Issue::Canadian
                            && let Some(other) = &s.us_listing
                            && other.listing == Listing::Us
                            && other.check_listing().is_ok()
                            && !other.currency.trim().is_empty()
                            && !other.symbol.trim().is_empty()
                            && other.product == market.product
                            && other.conid > 0
                            && other.conid != market.conid
                        {
                            let label = tr!(
                                "Trade {symbol} ({exchange}, {ccy})",
                                symbol = other.symbol,
                                exchange = other.exchange,
                                ccy = other.currency
                            );
                            if ui
                                .add(
                                    egui::Label::new(
                                        kit::text(
                                            label,
                                            kit::size::BODY,
                                            kit::REGULAR,
                                            theme::text_secondary(),
                                        )
                                        .underline(),
                                    )
                                    .sense(egui::Sense::click()),
                                )
                                .clicked()
                            {
                                actions.push(Action::SelectContract(other.clone()));
                            }
                        }
                    }
                    if s.unconfirmed() {
                        notice::note(ui, issue(Issue::Unconfirmed), true);
                        if kit::push_button(ui, None, tr!("Check"), true).clicked() {
                            actions.push(Action::Check(s.book.clone()));
                        }
                    }
                    figures::reply_notice(ui, s);
                    if matches!(s.state, State::Lost(_) | State::Asleep) {
                        ui.set_opacity(0.65);
                    }
                    let p = &s.book.position;
                    let edit = (self.mode == Mode::Ticket && enabled && !self.draft.existing)
                        .then_some(&mut self.draft);
                    hero(ui, s, &s.quote, p, compact, edit);
                    if p.committed() > p.held.abs() {
                        if kit::push_button(ui, None, tr!("Adjust exits"), enabled).clicked() {
                            actions.push(Action::AdjustExits(s.book.clone()));
                        }
                    } else if !p.held.is_zero()
                        && p.protected < p.held.abs()
                        && kit::push_button(
                            ui,
                            None,
                            tr!("Add exits"),
                            enabled && s.available().is_ok(),
                        )
                        .clicked()
                    {
                        self.add_exits(s);
                    }
                    if self.pending.is_some() {
                        ui.horizontal(|ui| {
                            ui.add(kit::loading::LoadingIndicator::new().size(14.));
                            caption(ui, tr!("Waiting for IBKR preview…"));
                            if kit::push_button(ui, None, tr!("Cancel"), true).clicked() {
                                self.pending = None;
                            }
                        });
                    }
                    match self.mode {
                        Mode::Open => self.open_rows(ui, s, &mut actions),
                        Mode::Quick => self.quick_panel(ui, s, compact && !sidebar, &mut actions),
                        Mode::Ticket => {
                            ui.add_enabled_ui(enabled, |ui| {
                                editor::editor(
                                    ui,
                                    s,
                                    &mut self.draft,
                                    &mut self.drag_on_chart,
                                    &mut self.form,
                                    &mut actions,
                                )
                            });
                        }
                    }
                });
                self.scroll = area.state.clamped_offset().y;
                kit::scroll::fade_page(ui, &area, theme::chrome());
                if footer {
                    self.footer(ui, s, enabled, &mut actions);
                }
                if sidebar {
                    caption(
                        ui,
                        &format!(
                            "{}  {} {} · {}",
                            tr!("Available funds"),
                            s.account_balances()
                                .and_then(|b| b.available)
                                .map(|v| labels::number(Some(v)))
                                .unwrap_or_else(|| tr!("Not provided by IBKR").into()),
                            s.book.identity.account.currency,
                            labels::clock(s, s.account_balances().map_or(0, |b| b.at))
                        ),
                    );
                }
            },
        );
        if matches!(s.state, State::Loading | State::Asleep) {
            self.kept = cold;
        }
        actions
    }

    fn footer(&mut self, ui: &mut Ui, s: &Snapshot, enabled: bool, actions: &mut Vec<Action>) {
        let request = self.form.projection(s, &self.draft);
        let can_review = request.as_ref().is_ok_and(|r| {
            s.reply.as_ref().is_some_and(|p| {
                self.fresh_preview(p)
                    && p.check(s, r).is_ok()
                    && !self.used.iter().any(|(id, _)| *id == p.id)
            })
        });
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 2. * ui.spacing().item_spacing.x) * 0.219;
            if button(ui, tr!("Save"), w, None, enabled).clicked() {
                actions.push(Action::Save {
                    market: s.market.clone(),
                    identity: s.book.identity.clone(),
                    draft: self.draft.clone(),
                });
            }
            let preview = button(ui, tr!("Preview"), w, None, enabled && request.is_ok());
            let side = if self.draft.existing {
                self.draft.side.opposite()
            } else {
                self.draft.side
            };
            let caption = if let Ok(r) = &request {
                tr!(
                    "Review {side} {qty} {symbol}",
                    side = labels::side(side),
                    qty = r.quantity,
                    symbol = s.market.contract.symbol
                )
            } else {
                format!("{} · {}", tr!("Review"), s.market.contract.symbol)
            };
            let review = button(
                ui,
                &caption,
                ui.available_width(),
                Some(side_color(side)),
                enabled && can_review,
            );
            if let Ok(r) = request {
                if explicit(&review) {
                    self.review(s, r, actions);
                } else if preview.clicked() {
                    actions.push(Action::Preview(r));
                }
            } else if let Err(why) = request {
                preview.on_hover_text(issue(why));
            }
        });
    }
}

fn hero(
    ui: &mut Ui,
    s: &Snapshot,
    q: &Quote,
    p: &Position,
    compact: bool,
    edit: Option<&mut Draft>,
) {
    let c = &s.market.contract;
    let valid = q.conid == c.conid;
    let last = valid.then_some(&q.last).and_then(|v| v.as_ref());
    let symbol = if let Some(month) = &c.expiry {
        format!("{} {month}", c.symbol)
    } else {
        c.symbol.to_string()
    };
    if compact {
        ui.horizontal_wrapped(|ui| {
            title(ui, &symbol);
            caption(
                ui,
                &format!(
                    "{} {} · {} {}",
                    labels::number(last.map(|l| l.value)),
                    c.currency,
                    tr!("Current position"),
                    p.held
                ),
            );
        });
    } else {
        fields::market_hero(
            ui,
            &fields::Hero {
                symbol: &symbol,
                source: None,
                subtitle: Some(format!(
                    "{} · {} · {}",
                    c.exchange,
                    c.currency,
                    labels::clock(s, last.map_or(0, |l| l.at))
                )),
                price: Some(labels::number(last.map(|l| l.value))),
                change: q
                    .change_percent
                    .as_ref()
                    .filter(|_| valid)
                    .map(|v| (format!("{:+}%", v.value), v.value >= Number::ZERO)),
            },
        );
        if valid {
            quotes(ui, s, q, edit);
        }
        caption(
            ui,
            &format!(
                "{} {} @ {} · {}",
                tr!("Current position"),
                p.held,
                labels::number(p.average),
                labels::clock(s, p.at)
            ),
        );
    }
    if q.delayed || q.halted {
        line(ui, issue(Issue::Quote), kit::ORANGE);
    }
    if p.protected != p.held.abs() || p.reserved > p.held.abs() || !compact {
        protection(ui, s, p);
    }
    if !p.held.fract().is_zero() {
        caption(ui, issue(Issue::Fraction));
    }
    if c.product == Product::Future {
        if let Some(b) = s.account_balances()
            && b.margin_conid == Some(c.conid)
            && let Some(v) = b
                .futures_margin
                .as_ref()
                .filter(|v| v.at > 0 && v.at <= s.now)
        {
            caption(
                ui,
                &format!(
                    "{} {} · {} {} · {} · {}",
                    tr!("Initial margin"),
                    v.value.0,
                    tr!("Maintenance margin"),
                    v.value.1,
                    s.book.identity.account.currency,
                    labels::clock(s, v.at)
                ),
            );
        } else {
            caption(ui, tr!("Futures margin not provided by IBKR"));
        }
    }
    figures::expiry(ui, s, c);
}

fn quotes(ui: &mut Ui, s: &Snapshot, q: &Quote, mut edit: Option<&mut Draft>) {
    let live = s.bbo().is_ok();
    ui.columns(2, |cols| {
        for (ui, (label, level)) in cols
            .iter_mut()
            .zip([(tr!("Bid"), &q.bid), (tr_c!("order book", "Ask"), &q.ask)])
        {
            let Some(l) = level else {
                caption(ui, &format!("{label} —"));
                continue;
            };
            let title = format!("{label} {}", l.price);
            if let Some(d) = edit.as_deref_mut()
                && (d.fields.kind.limit() || d.fields.kind.trigger())
            {
                let px = s
                    .market
                    .routes
                    .get(d.route)
                    .and_then(|r| snap(&r.bands, l.price))
                    .filter(|_| live);
                if explicit(&button(
                    ui,
                    &title,
                    ui.available_width(),
                    None,
                    px.is_some(),
                )) && let Some(price) = px
                {
                    if d.fields.kind.limit() {
                        d.fields.limit = price.to_string();
                    } else {
                        d.fields.trigger = price.to_string();
                    }
                }
            } else {
                caption(ui, &title);
            }
            let detail = format!(
                "{} {} · {}",
                labels::number(l.size),
                l.venue,
                labels::clock(s, l.at)
            );
            let g = kit::galley_fitted(
                ui,
                &detail,
                kit::size::SUBHEADLINE,
                kit::REGULAR,
                theme::text_secondary(),
                ui.available_width().max(1.),
            );
            let (rect, _) = ui.allocate_exact_size(g.size(), egui::Sense::hover());
            ui.painter().galley(rect.min, g, theme::text_secondary());
        }
    });
}
