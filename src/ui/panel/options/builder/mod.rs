use super::*;

mod legs;
mod payoff;

const GREEKS: [(Column, &str); 4] = [
    (Column::Delta, "Δ"),
    (Column::Theta, "Θ"),
    (Column::Gamma, "Γ"),
    (Column::Vega, "ν"),
];

#[derive(Default)]
pub(super) struct Builder {
    selected: Basket,
    reviewing: Option<Action>,
    summary: Option<Summary>,
}

/// Only changes to the drawer's own legs and spot can move the curve.
struct Summary {
    spot: Option<Figure>,
    book: Vec<Option<(Figures, bool, bool)>>,
    net: Option<(math::Spread, i64)>,
    greeks: [Option<Figure>; 4],
    plot: Option<payoff::Plot>,
}

fn inputs<'a>(
    s: &'a Snapshot,
    basket: &'a Basket,
) -> impl Iterator<Item = Option<(Figures, bool, bool)>> + 'a {
    basket.legs().iter().map(|leg| {
        s.quote(&leg.contract)
            .map(|q| (q.data, q.model_ms.is_some(), s.live(q)))
    })
}

impl Summary {
    fn new(s: &Snapshot, basket: &Basket) -> Self {
        let net = basket.price(s);
        let plot = net.and_then(|(spread, _)| payoff::Plot::new(basket, s, spread.ask));
        Self {
            spot: s.spot_price(),
            book: inputs(s, basket).collect(),
            net,
            greeks: GREEKS.map(|(c, _)| basket.greek(s, c)),
            plot,
        }
    }
    fn matches(&self, s: &Snapshot, basket: &Basket) -> bool {
        s.spot_price() == self.spot && inputs(s, basket).eq(self.book.iter().copied())
    }

    fn same_prices(&self, s: &Snapshot, basket: &Basket) -> bool {
        self.book.iter().zip(basket.legs()).all(|(previous, leg)| {
            let Some((data, _, _)) = previous else {
                return false;
            };
            let Some(q) = s.quote(&leg.contract) else {
                return false;
            };
            [Column::Bid, Column::Ask]
                .into_iter()
                .all(|col| data[col] == q.data[col])
        })
    }

    fn paint(&self, ui: &mut Ui, area: Rect, s: &Snapshot, status: &str) {
        let Some((net, time)) = self.net else {
            label(
                ui,
                area,
                tr!("Waiting for a valid bid and ask"),
                Align::Center,
                size::SUBHEADLINE,
                theme::text_secondary(),
            );
            return;
        };
        let plot_width = (area.width() * 0.36).min(435.);
        let (mut data, plot) = area.split_left_right_at_x(area.right() - plot_width);
        data = data.shrink2(vec2(5., 0.));
        let text = tr!(
            "Net {bid} / {ask}",
            bid = price(net.bid),
            ask = price(net.ask)
        );
        let h = (data.height() * 0.5).min(26.);
        let header = take(&mut data, h);
        let full = format!(
            "{}  {}  ·  {}",
            text,
            s.underlying.currency,
            clock(Some(time))
        );
        let values = if header.width() > 295. { &full } else { &text };
        let color = if s.state == State::Ready
            && self.book.iter().all(|b| matches!(b, Some((_, _, true))))
            && (0..=5000).contains(&s.now_ms.saturating_sub(time))
        {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        let compact = area.height() < 28.;
        label(
            ui,
            header,
            values,
            Align::Min,
            if compact {
                size::CAPTION
            } else {
                size::CALLOUT
            },
            color,
        );

        let mut values = String::new();
        for ((col, name), v) in GREEKS
            .into_iter()
            .zip(self.greeks)
            .take(if data.width() >= 255. { 4 } else { 2 })
        {
            if !values.is_empty() {
                values.push_str("   ");
            }
            values.push_str(name);
            values.push(' ');
            if v.is_some_and(|v| v.estimated) {
                values.push('≈');
            }
            values.push_str(&v.map_or_else(|| "—".to_owned(), |f| number(col, f.value)));
        }
        label(
            ui,
            data,
            &values,
            Align::Min,
            if compact {
                size::CAPTION
            } else {
                size::SUBHEADLINE
            },
            theme::text_secondary(),
        );
        ui.interact(
            data.union(header),
            ui.scope_id().with("net"),
            Sense::hover(),
        )
        .on_hover_ui(|ui| {
            ui.label(full);
            for ((col, _), v) in GREEKS.into_iter().zip(self.greeks) {
                let n = v.map_or_else(|| "—".to_owned(), |f| number(col, f.value));
                ui.label(format!(
                    "{}  {n} · {}",
                    words::column(col),
                    clock(v.map(|f| f.at_ms))
                ));
            }
            if self.greeks.iter().flatten().any(|v| v.estimated) {
                ui.label(tr!("European estimate · 4% rate · no dividends"));
            }
            ui.label(status);
        });
        if let Some(chart) = &self.plot {
            chart.paint(ui, plot.shrink2(vec2(5., 1.)), s, time);
        } else {
            label(
                ui,
                plot,
                tr!("Not available"),
                Align::Center,
                size::CAPTION,
                theme::text_secondary(),
            );
        }
    }
}

impl Builder {
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        mut area: Rect,
        sel: &mut Selection,
        s: &Snapshot,
        actions: &mut Vec<Action>,
    ) {
        if s.masked {
            *self = Self::default();
            label(
                ui,
                area,
                "••••",
                Align::Center,
                size::BODY,
                theme::text_secondary(),
            );
            return;
        }
        let enabled = !sel.paused && !matches!(s.state, State::Asleep | State::Lost(_));
        if self.selected != sel.basket {
            self.reset_selection(sel);
        }
        if enabled && let Some(next) = &sel.calendar {
            if !s.has_expiry(next) && s.catalog_ms.is_some() {
                sel.calendar = None;
                sel.failed_preset = true;
            } else if s.chain(next).is_some() {
                self.fill(sel, s, Strategy::Calendar);
            }
        }
        ui.painter()
            .hline(area.x_range(), area.top(), (1., theme::border()));
        let short = area.height() < 96.;
        let top = take(&mut area, if short { 26. } else { 30. }).shrink2(vec2(5., 0.));
        let caption = if kit::push_button_width(ui, None, tr!("Review combo")) > top.width() * 0.43
        {
            tr!("Preview")
        } else {
            tr!("Review combo")
        };
        let width = kit::push_button_width(ui, None, caption).min(top.width() * 0.49);
        let (buttons, review_area) = top.split_left_right_at_x(top.right() - width);
        let mut row = strip(ui, buttons, "strategy");
        self.chooser(&mut row, sel, s, enabled);
        let check = s.reviewable(&sel.basket);
        let review = check
            .ok()
            .filter(|_| enabled && sel.calendar.is_none() && !sel.failed_preset);
        let can_review = review.is_some();
        let kind = if sel
            .expiry
            .as_ref()
            .is_some_and(|e| e.series.exchange.as_ref() == "SMART")
        {
            tr!("SMART combo legs may fill separately")
        } else {
            tr!("Guaranteed combo")
        };
        let status = if sel.failed_preset {
            tr!("These legs are not listed.")
        } else if sel.calendar.is_some() {
            tr!("Loading…")
        } else if let Err(block) = check {
            words::reason(s, block)
        } else {
            kind
        };
        let mut right = strip(ui, review_area, "combo");
        let button = kit::push_button(&mut right, None, caption, can_review);
        self.handle_review(&button, review, sel, s, actions);
        button.on_hover_ui(|ui| {
            ui.label(tr!("Review combo"));
            ui.label(status);
            if status != tr!("Guaranteed combo") {
                ui.label(tr!("Guaranteed combo"));
            }
            if status != kind && kind != tr!("Guaranteed combo") {
                ui.label(kind);
            }
        });
        let inline = row.available_rect_before_wrap().shrink2(vec2(5., 0.));
        let show_above = inline.width() > 270.;
        let alert = sel.failed_preset
            || matches!(
                check,
                Err(Block::Canadian | Block::UnknownListing | Block::Stale | Block::Feed)
            );
        let color = if alert {
            kit::ORANGE
        } else {
            theme::text_secondary()
        };
        if sel.basket.legs().is_empty() {
            let message = if sel.failed_preset || sel.calendar.is_some() {
                status
            } else {
                tr!("Select an ask to buy or a bid to sell.")
            };
            label(ui, area, message, Align::Center, size::CALLOUT, color);
            return;
        }
        let already_explained = !sel.failed_preset && s.needs_opra && check == Err(Block::Feed);
        if show_above || area.height() >= 76. || (alert && !already_explained) {
            let mut note = if show_above {
                inline
            } else {
                take(&mut area, if short { 13. } else { 16. }).shrink2(vec2(5., 0.))
            };
            if note.width() > 466. && kind != tr!("Guaranteed combo") && can_review {
                let (indicator, rest) = note.split_left_right_at_x(note.left() + 153.);
                label(
                    ui,
                    indicator,
                    tr!("Guaranteed combo"),
                    Align::Min,
                    size::SUBHEADLINE,
                    theme::text_primary(),
                );
                note = rest;
            }
            label(ui, note, status, Align::Min, size::SUBHEADLINE, color);
            ui.interact(note, ui.scope_id().with("strategy-status"), Sense::hover())
                .on_hover_text(status);
        }
        // One complete line of legs when they fit. At smaller widths the
        // chooser exposes all legs, including those outside the current month.
        let legs_area = take(&mut area, if short { 22. } else { 24. });
        if legs::draw(
            ui,
            legs_area,
            &mut sel.basket,
            &mut sel.selected_leg,
            enabled,
        ) {
            sel.edited_legs();
            self.reset_selection(sel);
            return;
        }
        if !self
            .summary
            .as_ref()
            .is_some_and(|v| v.matches(s, &sel.basket))
        {
            self.summary = Some(Summary::new(s, &sel.basket));
        }
        if let Some(summary) = &self.summary {
            summary.paint(ui, area, s, status);
        }
    }

    fn handle_review(
        &mut self,
        button: &Response,
        review: Option<math::Spread>,
        sel: &Selection,
        s: &Snapshot,
        actions: &mut Vec<Action>,
    ) {
        let Some(price) = review else {
            self.reviewing = None;
            return;
        };
        let (pressed, released) = button
            .ctx
            .input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released()));
        if pressed {
            self.reviewing = if (button.is_pointer_button_down_on() || button.clicked())
                && self
                    .summary
                    .as_ref()
                    .is_some_and(|previous| previous.same_prices(s, &sel.basket))
            {
                s.review(&sel.basket).ok()
            } else {
                None
            };
        }
        // A quote can move and return to its old value before release. Invalidate
        // the press as soon as a frame differs, even if the net hasn't moved.
        if let Some(Action::ReviewCombo { legs, net }) = &self.reviewing {
            let current = sel.basket.legs();
            let same = *net == price
                && legs.len() == current.len()
                && legs
                    .iter()
                    .zip(current)
                    .all(|(a, b)| s.seen(b).is_ok_and(|now| a.unchanged(&now)));
            if !same {
                self.reviewing = None;
            } else if button.clicked()
                && let Ok(review) = s.review(&sel.basket)
            {
                actions.push(review);
            }
        }
        if released {
            self.reviewing = None;
        }
    }

    fn chooser(&mut self, row: &mut Ui, sel: &mut Selection, s: &Snapshot, enabled: bool) {
        let current = sel.preset.unwrap_or(Strategy::Custom);
        let remaining = (row.available_width() - 34.).min(170.);
        let r = kit::picker_trigger(
            row,
            remaining,
            24.,
            Some(words::strategy(current)),
            "",
            enabled,
        );
        if enabled && controls::wants_menu(row, &r) {
            let labels = Strategy::ALL.map(words::strategy);
            kit::fitted_menu(row, &r, egui::RectAlign::TOP_START, &labels, |ui| {
                for (strategy, text) in Strategy::ALL.into_iter().zip(labels) {
                    if kit::menu_row(
                        ui,
                        kit::MenuRow {
                            checked: current == strategy,
                            ..kit::MenuRow::new(text)
                        },
                    )
                    .clicked()
                    {
                        self.choose(sel, s, strategy);
                        ui.close();
                    }
                }
            });
        }
        if icon(
            row,
            Icon::Trash,
            tr!("Clear"),
            enabled
                && (!sel.basket.legs().is_empty() || sel.calendar.is_some() || sel.failed_preset),
        )
        .clicked()
        {
            sel.basket = Basket::default();
            sel.edited_legs();
            *self = Self::default();
        }
    }

    fn reset_selection(&mut self, sel: &Selection) {
        self.reviewing = None;
        self.selected = sel.basket.clone();
        self.summary = None;
    }

    pub(super) fn choose(&mut self, sel: &mut Selection, s: &Snapshot, strategy: Strategy) {
        sel.calendar = None;
        sel.failed_preset = false;
        if strategy == Strategy::Custom {
            sel.preset = None;
            return;
        }
        if strategy == Strategy::Calendar
            && let Some(front) = &sel.expiry
        {
            sel.calendar = s
                .dates(&front.series)
                .iter()
                .find(|e| e.day > front.day)
                .cloned();
            if sel.calendar.as_ref().is_some_and(|e| s.chain(e).is_none()) {
                return;
            }
        }
        self.fill(sel, s, strategy);
    }

    fn fill(&mut self, sel: &mut Selection, s: &Snapshot, strategy: Strategy) {
        let back = sel.calendar.take().and_then(|e| s.chain(&e));
        let basket = sel
            .expiry
            .as_ref()
            .and_then(|e| s.chain(e))
            .and_then(|front| Basket::preset(strategy, front, s.spot_price()?, back));
        sel.failed_preset = basket.is_none();
        if let Some(basket) = basket {
            sel.basket = basket;
            self.reset_selection(sel);
            sel.preset = Some(strategy);
            sel.selected_leg = 0;
        }
    }
}
