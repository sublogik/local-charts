use super::*;

impl Ladder {
    pub(super) fn toolbar(
        &mut self,
        ui: &Ui,
        mut head: Rect,
        s: &Snapshot<'_>,
        focus: Option<Price>,
        counts: (usize, usize),
        actions: &mut Vec<Action>,
    ) {
        let small = head.width() < 420.;
        if s.account.is_some_and(|a| a.live) {
            ui.painter()
                .hline(head.x_range(), head.top() + 1., (2., kit::ORANGE));
        }
        let enabled = s.entry().is_ok() && self.settings.quantity.is_some();
        let mode = right(&mut head, if small { 64. } else { 84. });
        let (label, tip, ink) = if self.armed {
            (tr!("Instant ON"), tr!("Instant send ON"), Ink::Warning)
        } else {
            (tr!("Instant OFF"), tr!("Instant send OFF"), Ink::Normal)
        };
        let control = button(ui, mode, "instant", label, ink, enabled).on_hover_text(tip);
        if enabled && panel_pressed(ui, &control) {
            self.arming = Some(s.revision);
        }
        if enabled
            && clicked(ui, &control)
            && (self.armed || self.arming.take() == Some(s.revision))
        {
            self.armed = !self.armed;
            self.pressed = None;
        }
        if !small {
            let settings = icon(
                ui,
                right(&mut head, 24.),
                "settings",
                Icon::Sliders,
                tr!("Settings"),
                Ink::Soft,
            );
            let labels = [tr!("Volume at price")];
            kit::fitted_menu(ui, &settings, egui::RectAlign::BOTTOM_END, &labels, |ui| {
                if check(ui, labels[0], self.settings.traded) {
                    self.settings.traded = !self.settings.traded;
                    ui.close();
                }
            });
        }
        let (up, down) = counts;
        let mut home = right(
            &mut head,
            if up + down > 0 {
                if small { 57. } else { 78. }
            } else {
                26.
            },
        );
        if up + down > 0 {
            let badge = right(&mut home, if small { 35. } else { 52. });
            center(ui, badge, &format!("▲{up} ▼{down}"), Ink::Normal);
        }
        if icon(
            ui,
            home,
            "home",
            Icon::Target,
            tr!("Re-centre"),
            Ink::Normal,
        )
        .clicked()
        {
            self.settings.locked = None;
            self.fraction = 0.;
        }
        let locked = self.settings.locked.is_some();
        if icon(
            ui,
            right(&mut head, 23.),
            "lock",
            if locked {
                Icon::LockFill
            } else {
                Icon::LockOpen
            },
            if locked {
                tr!("Follow price")
            } else {
                tr!("Lock ladder")
            },
            if locked { Ink::Normal } else { Ink::Soft },
        )
        .clicked()
        {
            self.settings.locked = if locked { None } else { focus };
        }
        if icon(
            ui,
            right(&mut head, 22.),
            "in",
            Icon::Plus,
            tr!("Zoom in"),
            Ink::Normal,
        )
        .clicked()
        {
            self.zoom(-1);
        }
        let tick = right(&mut head, if small { 39. } else { 56. });
        let tick_text = s
            .grid
            .zip(self.settings.locked.or(focus))
            .map(|(g, p)| {
                let step = g.tick(p);
                price(
                    Price::from_units(step.units() * i128::from(GROUPS[self.settings.zoom])),
                    step.decimals(),
                )
            })
            .unwrap_or_else(|| "—".into());
        center(ui, tick, &tick_text, Ink::Normal);
        ui.interact(tick, ui.scope_id().with("tick"), Sense::hover())
            .on_hover_text(tick_text);
        if icon(
            ui,
            right(&mut head, 22.),
            "out",
            Icon::Minus,
            tr!("Zoom out"),
            Ink::Normal,
        )
        .clicked()
        {
            self.zoom(1);
        }
        route(
            ui,
            right(&mut head, if small { 58. } else { 80. }),
            s.market,
            actions,
        );
        let active = s.accounts.iter().find(|c| Some(c.account) == s.account);
        let title = if s.private {
            "••••"
        } else {
            active.map_or(tr!("Account"), |a| a.label)
        };
        let account = button(
            ui,
            head,
            "account",
            title,
            if s.account.is_some_and(|a| a.live) {
                Ink::Warning
            } else {
                Ink::Normal
            },
            !s.private && !s.accounts.is_empty(),
        );
        if !s.private && !s.accounts.is_empty() {
            let rows: Vec<_> = s
                .accounts
                .iter()
                .map(|c| {
                    (
                        c.label,
                        Some(if c.account.live {
                            tr!("Live")
                        } else {
                            tr!("Paper")
                        }),
                    )
                })
                .collect();
            kit::fitted_menu_rows(ui, &account, egui::RectAlign::BOTTOM_START, &rows, |ui| {
                for (c, (_, shortcut)) in s.accounts.iter().zip(&rows) {
                    let checked = Some(c.account) == s.account;
                    let row = kit::MenuRow {
                        checked,
                        shortcut: *shortcut,
                        ..kit::MenuRow::new(c.label)
                    };
                    if kit::menu_row(ui, row).clicked() {
                        if !checked {
                            self.disarm();
                            actions.push(Action::Account(c.account));
                        }
                        ui.close();
                    }
                }
            });
        }
    }

    pub(super) fn quotes(
        &self,
        ui: &Ui,
        mut quotes: Rect,
        ratio: Rect,
        mut status: Rect,
        s: &Snapshot<'_>,
    ) {
        let m = s.market;
        let q = &m.quotes;
        let w = quotes.width() / 3.;
        let mut at = m.depth_at;
        for (name, quote, ink) in [
            (tr!("Bid"), &q.bid, Ink::Buy),
            (tr!("Last"), &q.last, Ink::Normal),
            (tr_c!("order book", "Ask"), &q.ask, Ink::Sell),
        ] {
            let cell = take(&mut quotes, w);
            let p = quote.price.map_or_else(
                || "—".into(),
                |p| price(p.value, s.grid.map_or(0, |g| g.tick(p.value).decimals())),
            );
            let size = quote.size.map_or_else(|| "—".into(), |v| amount(v.value));
            center(ui, cell, &format!("{name} {p} × {size}"), ink);
            at = at
                .max(quote.price.map(|v| v.at))
                .max(quote.size.map(|v| v.at));
            let hover = ui.interact(cell, ui.scope_id().with(("quote", name)), Sense::hover());
            if hover.hovered() {
                hover.on_hover_text(format!(
                    "{name} {p}  ·  {}\n× {size}  ·  {}",
                    clock(quote.price.map_or(0, |v| v.at)),
                    clock(quote.size.map_or(0, |v| v.at))
                ));
            }
        }
        let share = match m.depth_feed {
            DepthFeed::Level2 => m.book.bid_share(),
            DepthFeed::Resetting => None,
            _ => q
                .bid
                .level()
                .zip(q.ask.level())
                .map(|(b, a)| b.size / (b.size + a.size)),
        };
        let small = status.width() < 420.;
        let time = right(&mut status, 60.);
        center(ui, time, &clock(at.unwrap_or(0)), Ink::Soft);
        if let Some(share) = share {
            let x = ratio.left() + share as f32 * ratio.width();
            ui.painter()
                .rect_filled(ratio.with_max_x(x), 0., theme::up());
            ui.painter()
                .rect_filled(ratio.with_min_x(x), 0., theme::down());
            let bid = (share * 100.).round() as i32;
            center(
                ui,
                right(&mut status, if small { 58. } else { 75. }),
                &format!("{bid}% / {}%", 100 - bid),
                Ink::Soft,
            );
        }
        if let Some(pos) = s.position
            && !s.private
        {
            let value = amount(pos.value.units);
            let text = tr!("Pos {qty}", qty = value);
            let r = right(&mut status, if small { 55. } else { 96. });
            center(ui, r, &text, Ink::Normal);
            let hover = ui.interact(r, ui.scope_id().with("position"), Sense::hover());
            if hover.hovered() {
                hover.on_hover_text(format!(
                    "{} @ {} · {}",
                    value,
                    pos.value
                        .average
                        .map_or_else(|| "—".into(), |p| price(p, 2)),
                    clock(pos.at)
                ));
            }
        }
        let symbol = take(&mut status, if small { 61. } else { 98. });
        symbol_label(ui, symbol, m, SMALL);
        let text = if m.quotes.mode == Mode::Live && q.live_pair(s.now).is_none() {
            tr!("Check quote")
        } else {
            mode(m)
        };
        center(
            ui,
            status,
            text,
            if s.entry().is_ok() {
                Ink::Soft
            } else {
                Ink::Warning
            },
        );
    }

    fn preset(&mut self, quantity: u32) {
        self.settings.quantity = Some(quantity);
        self.custom.clear();
        self.disarm();
    }

    pub(super) fn footer(
        &mut self,
        ui: &Ui,
        mut foot: Rect,
        s: &Snapshot<'_>,
        actions: &mut Vec<Action>,
    ) {
        let small = foot.width() < 420.;
        let w = foot.width();
        let presets = if matches!(s.market.contract.product, Product::Stock(_)) {
            [10, 50, 100, 500]
        } else {
            [1, 2, 5, 10]
        };
        let title = match self.settings.quantity {
            Some(qty) if small => format!("{qty} ▾"),
            Some(qty) => tr!("Qty {qty} ▾", qty = qty),
            None => tr!("Qty").to_owned(),
        };
        let inline = w >= 500.;
        let choose = button(
            ui,
            take(
                &mut foot,
                if inline {
                    90.
                } else if small {
                    w * 0.17
                } else {
                    w * 0.21
                },
            ),
            "quantity",
            &title,
            Ink::Normal,
            true,
        );
        let labels = presets.map(|n| n.to_string());
        if inline {
            let width = (w * 0.072).min(50.);
            for (n, label) in presets.into_iter().zip(&labels) {
                let ink = if self.settings.quantity == Some(n) {
                    Ink::Normal
                } else {
                    Ink::Soft
                };
                if button(ui, take(&mut foot, width), label, label, ink, true).clicked() {
                    self.preset(n);
                }
            }
        }
        let menu = [
            &*labels[0],
            &labels[1],
            &labels[2],
            &labels[3],
            tr!("Custom quantity"),
        ];
        let choices = if inline { &menu[4..] } else { &menu[..] };
        editor_menu(ui, &choose, egui::RectAlign::TOP_START, choices, |ui| {
            if !inline {
                for (n, label) in presets.into_iter().zip(&labels) {
                    if check(ui, label, self.settings.quantity == Some(n)) {
                        self.preset(n);
                        ui.close();
                    }
                }
                kit::menu_separator(ui);
            }
            kit::menu_heading(ui, menu[4]);
            let response = ui.add(
                kit::TextEdit::singleline(&mut self.custom)
                    .hint_text(tr!("Qty"))
                    .id_salt("quantity-edit")
                    .desired_width(ui.available_width()),
            );
            if response.changed() {
                self.disarm();
                self.settings.quantity = self
                    .custom
                    .parse()
                    .ok()
                    .filter(|&q| q != 0 && self.custom.bytes().all(|b| b.is_ascii_digit()));
            }
            if !self.custom.is_empty() && self.settings.quantity.is_none() {
                invalid_number(ui, tr!("Enter a positive whole number"));
            }
        });
        let cancel = right(
            &mut foot,
            if inline {
                (w * 0.18).min(140.)
            } else if small {
                w * 0.235
            } else {
                w * 0.25
            },
        );
        let width = foot.width() / 2.;
        for (side, name, ink, quote, key) in [
            (
                Side::Bid,
                tr!("Buy Market"),
                Ink::Buy,
                &s.market.quotes.ask,
                "buy",
            ),
            (
                Side::Ask,
                tr!("Sell Market"),
                Ink::Sell,
                &s.market.quotes.bid,
                "sell",
            ),
        ] {
            let intent = self
                .settings
                .quantity
                .zip(quote.price)
                .and_then(|(q, p)| s.intent(side, OrderKind::Market, p.value, q, self.armed));
            let mut resp = button(ui, take(&mut foot, width), key, name, ink, intent.is_some());
            if intent.is_none() {
                resp = resp.on_hover_text(reason(s));
            }
            self.click(ui, resp, intent, actions);
        }
        let seen = s
            .seen()
            .ok()
            .filter(|_| !s.private && s.orders.iter().any(|o| s.owned(o)));
        let label = tr!("Cancel all");
        let response = button(ui, cancel, "cancel-all", label, Ink::Normal, seen.is_some());
        let response = match s.state {
            State::ReadOnly(cause) | State::Lost(cause) => response.on_hover_text(cause),
            _ => response.on_hover_text(tr!(
                "Cancel {symbol} orders",
                symbol = &*s.market.contract.symbol
            )),
        };
        let owned = || s.orders.iter().filter(|o| s.owned(o)).copied();
        if panel_pressed(ui, &response) {
            self.cancel = seen.clone().map(|seen| (seen, owned().collect()));
        }
        if clicked(ui, &response)
            && let Some(now) = seen
            && let Some((seen, orders)) = self.cancel.take()
            && seen.same_account_read(&now)
            && owned().eq(orders.iter().copied())
        {
            actions.push(Action::ReviewCancel { seen, orders });
        }
    }
}
