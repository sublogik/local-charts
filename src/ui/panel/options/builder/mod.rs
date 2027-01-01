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
    legs_cache: legs::LegsCache,
}

/// Only changes to the drawer's own legs and spot can move the curve.
struct Summary {
    spot: Option<Figure>,
    book: Vec<Option<(Figures, bool, bool)>>,
    net: Option<(math::Spread, i64)>,
    analysis_net: Option<(f64, i64, bool)>,
    payoff_summary: Option<math::PayoffSummary>,
    pop: Option<f64>,
    extrinsic: Option<f64>,
    greeks: [Option<Figure>; 4],
    plot: Option<payoff::Plot>,
    // Cached Analysis-mode rendered lines keyed by (i18n_rev, ppp, width_bits, wide_greeks).
    analysis_cache: std::cell::RefCell<Option<AnalysisLineCache>>,
}

struct AnalysisLineCache {
    key: (u64, u32, u32, bool),
    line1_text: String,
    line2_text: String,
    line1_galley: Arc<egui::Galley>,
    line2_galley: Arc<egui::Galley>,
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
    fn new(s: &Snapshot, basket: &Basket, analytics: ChainAnalytics) -> Self {
        let net = basket.price(s);
        let analysis_net = (s.mode == PanelMode::Analysis)
            .then(|| basket.analysis_net_with_estimate(s))
            .flatten();
        let entry_price = if s.mode == PanelMode::Analysis {
            analysis_net
                .map(|(v, _, _)| v)
                .or_else(|| net.map(|(sp, _)| (sp.bid + sp.ask) * 0.5))
        } else {
            net.map(|(sp, _)| sp.ask)
        };

        // Compute every leg's Black–Scholes figures ONCE instead of 20+ times across
        // payoff_legs, t0_legs, pop, extrinsic, and all 4 Greeks.
        let leg_figures = basket.leg_figures(s);
        let payoff_legs = leg_figures
            .as_deref()
            .and_then(|lf| basket.payoff_legs_from_figures(s, lf));
        let payoff_summary = entry_price.and_then(|entry| {
            let spot = s.spot_price()?.value;
            let legs = payoff_legs.as_deref()?;
            let mult = basket.legs().first()?.contract.expiry.series.multiplier;
            math::payoff_summary(legs, entry, mult, spot)
        });
        let pop = entry_price.and_then(|entry| {
            let legs = payoff_legs.as_deref()?;
            basket.pop_with_legs(s, entry, legs, payoff_summary.as_ref(), analytics.atm_iv)
        });
        let plot = entry_price.and_then(|entry| {
            let legs = payoff_legs?;
            let lf = leg_figures.as_deref()?;
            payoff::Plot::new_with(
                basket,
                s,
                entry,
                legs,
                payoff_summary.as_ref(),
                lf,
            )
        });
        let extrinsic = leg_figures
            .as_deref()
            .and_then(|lf| basket.extrinsic_from_figures(lf));
        let greeks = match leg_figures.as_deref() {
            Some(lf) => GREEKS.map(|(c, _)| basket.greek_from_figures(lf, c)),
            None => [None; 4],
        };
        Self {
            spot: s.spot_price(),
            book: inputs(s, basket).collect(),
            net,
            analysis_net,
            payoff_summary,
            pop,
            extrinsic,
            greeks,
            plot,
            analysis_cache: std::cell::RefCell::new(None),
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

    fn paint_analysis(&self, ui: &mut Ui, area: Rect, s: &Snapshot) {
        let Some((entry, time, estimated_entry)) = self.analysis_net.or_else(|| {
            self.net
                .map(|(sp, t)| ((sp.bid + sp.ask) * 0.5, t, false))
        }) else {
            label(
                ui,
                area,
                tr!("Waiting for option quotes"),
                Align::Center,
                size::SUBHEADLINE,
                theme::text_secondary(),
            );
            return;
        };

        let plot_width = (area.width() * 0.36).clamp(130., 400.);
        let show_plot = area.width() >= 340.;
        let (mut data, plot_rect) = if show_plot {
            let (l, r) = area.split_left_right_at_x(area.right() - plot_width);
            (l, Some(r))
        } else {
            (area, None)
        };
        data = data.shrink2(vec2(5., 0.));

        let h = (data.height() * 0.5).min(24.);
        let row1 = take(&mut data, h);
        let wide_greeks = data.width() >= 280.;
        let cache_key = (
            crate::i18n::revision(),
            ui.ctx().pixels_per_point().to_bits(),
            data.width().to_bits(),
            wide_greeks,
        );
        let mut cache_ref = self.analysis_cache.borrow_mut();
        if cache_ref.as_ref().is_none_or(|c| c.key != cache_key) {
            // Line 1: Net Debit / Credit · Max Profit · Max Loss · Breakeven(s)
            let net_label = if entry >= 0.0 {
                tr!("Net debit ${amount}", amount = price(entry))
            } else {
                tr!("Net credit ${amount}", amount = price(entry.abs()))
            };
            let mut line1 = net_label;
            if let Some(sum) = &self.payoff_summary {
                let max_p = sum
                    .max_profit
                    .map_or_else(|| tr!("Unlimited").to_owned(), |v| format!("${v:.0}"));
                let max_l = sum
                    .max_loss
                    .map_or_else(|| tr!("Unlimited").to_owned(), |v| format!("-${:.0}", v.abs()));
                line1.push_str(&format!(
                    "   ·   {} {max_p}   ·   {} {max_l}",
                    tr!("Max profit"),
                    tr!("Max loss")
                ));
                if !sum.breakevens.is_empty() {
                    let bes: Vec<String> = sum.breakevens.iter().map(|b| price(*b)).collect();
                    line1.push_str(&format!("   ·   B/E {}", bes.join(" / ")));
                }
            }

            // Line 2: PoP % · EXT $ · Net Delta · Theta · Gamma · Vega
            let mut parts = Vec::with_capacity(6);
            if let Some(pop) = self.pop {
                parts.push(format!("PoP {:.0}%", pop * 100.));
            }
            if let Some(ext) = self.extrinsic {
                parts.push(format!("EXT {:+.2}", ext));
            }
            for ((col, sym), fig) in GREEKS
                .into_iter()
                .zip(self.greeks)
                .take(if wide_greeks { 4 } else { 2 })
            {
                if let Some(f) = fig {
                    parts.push(format!("{sym} {}", number(col, f.value)));
                }
            }
            let line2 = parts.join("   ·   ");
            let max_w = data.width().max(0.);
            let line1_galley = kit::galley(
                ui,
                &line1,
                size::SUBHEADLINE,
                kit::REGULAR,
                Color32::PLACEHOLDER,
                max_w,
            );
            let line2_galley = kit::galley(
                ui,
                &line2,
                size::CAPTION,
                kit::REGULAR,
                Color32::PLACEHOLDER,
                max_w,
            );
            *cache_ref = Some(AnalysisLineCache {
                key: cache_key,
                line1_text: line1,
                line2_text: line2,
                line1_galley,
                line2_galley,
            });
        }
        if let Some(c) = cache_ref.as_ref() {
            ui.painter().galley(
                pos2(row1.left(), row1.center().y - c.line1_galley.size().y * 0.5),
                c.line1_galley.clone(),
                theme::text_primary(),
            );
            ui.painter().galley(
                pos2(data.left(), data.center().y - c.line2_galley.size().y * 0.5),
                c.line2_galley.clone(),
                theme::text_secondary(),
            );
            let resp = ui.interact(
                row1.union(data),
                ui.scope_id().with("analysis-net"),
                Sense::hover(),
            );
            if resp.hovered() {
                resp.on_hover_ui(|ui| {
                    ui.label(&c.line1_text);
                    if !c.line2_text.is_empty() {
                        ui.label(&c.line2_text);
                    }
                    if estimated_entry {
                        ui.label(tr!("Market closed · Last prices"));
                    }
                    ui.label(tr!("Read-only payoff estimate · before commissions"));
                });
            }
        }

        if let Some(plot_rect) = plot_rect {
            if let Some(chart) = &self.plot {
                chart.paint(ui, plot_rect.shrink2(vec2(5., 1.)), s, time);
            } else {
                label(
                    ui,
                    plot_rect,
                    tr!("Not available"),
                    Align::Center,
                    size::CAPTION,
                    theme::text_secondary(),
                );
            }
        }
    }

    fn paint(&self, ui: &mut Ui, area: Rect, s: &Snapshot, status: &str) {
        if s.mode == PanelMode::Analysis {
            self.paint_analysis(ui, area, s);
            return;
        }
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
        analytics: ChainAnalytics,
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
        let analysis = s.mode == PanelMode::Analysis;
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

        if analysis {
            self.draw_analysis_toolbar(ui, top, sel, s, enabled);
            if sel.basket.legs().is_empty() {
                let message = if sel.failed_preset {
                    tr!("These legs are not listed.")
                } else if sel.calendar.is_some() {
                    tr!("Loading…")
                } else {
                    tr!("Pick a preset above or click Ask (Buy) / Bid (Sell) to build a strategy.")
                };
                label(
                    ui,
                    area,
                    message,
                    Align::Center,
                    size::CALLOUT,
                    theme::text_secondary(),
                );
                return;
            }
            let legs_area = take(&mut area, if short { 22. } else { 26. });
            if legs::draw(ui, legs_area, sel, s, enabled, &mut self.legs_cache) {
                sel.edited_legs();
                self.reset_selection(sel);
                return;
            }
            if !self
                .summary
                .as_ref()
                .is_some_and(|v| v.matches(s, &sel.basket))
            {
                self.summary = Some(Summary::new(s, &sel.basket, analytics));
            }
            if let Some(summary) = &self.summary {
                summary.paint(ui, area, s, tr!("Read-only analysis"));
            }
            return;
        }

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
        if legs::draw(ui, legs_area, sel, s, enabled, &mut self.legs_cache) {
            sel.edited_legs();
            self.reset_selection(sel);
            return;
        }
        if !self
            .summary
            .as_ref()
            .is_some_and(|v| v.matches(s, &sel.basket))
        {
            self.summary = Some(Summary::new(s, &sel.basket, analytics));
        }
        if let Some(summary) = &self.summary {
            summary.paint(ui, area, s, status);
        }
    }

    fn draw_analysis_toolbar(
        &mut self,
        ui: &mut Ui,
        top: Rect,
        sel: &mut Selection,
        s: &Snapshot,
        enabled: bool,
    ) {
        let mut row = strip(ui, top, "analysis-strategy-bar");
        row.spacing_mut().item_spacing.x = 4.;
        let wide = top.width() >= 760.;

        // Quick 1-click strategy presets on wide panels, or dropdown picker on narrower slots.
        if wide {
            for strat in Strategy::QUICK {
                let active = sel.preset == Some(strat);
                if preset_pill(&mut row, words::strategy_short(strat), active, enabled).clicked() {
                    sel.record_basket();
                    self.choose(sel, s, strat);
                }
            }
            // Overflow dropdown for Calendar, Risk Reversal, Custom.
            let more = kit::picker_trigger(&mut row, 74., 22., Some(tr!("More")), "", enabled);
            if enabled && controls::wants_menu(&row, &more) {
                let extras = [Strategy::Calendar, Strategy::RiskReversal, Strategy::Custom];
                let labels = extras.map(words::strategy);
                kit::fitted_menu(&row, &more, egui::RectAlign::TOP_START, &labels, |ui| {
                    for (strat, text) in extras.into_iter().zip(labels) {
                        if kit::menu_row(
                            ui,
                            kit::MenuRow {
                                checked: sel.preset == Some(strat),
                                ..kit::MenuRow::new(text)
                            },
                        )
                        .clicked()
                        {
                            sel.record_basket();
                            self.choose(sel, s, strat);
                            ui.close();
                        }
                    }
                });
            }
        } else {
            self.chooser(&mut row, sel, s, enabled);
        }

        // 1-click Strategy Adjusters (`▲`/`▼` Shift Strikes, Narrow/Widen, `−`/`+` Qty, `⇄` Flip, Undo/Redo/Clear).
        let has_legs = !sel.basket.legs().is_empty();
        let multi_leg = sel.basket.legs().len() >= 2;
        if row.available_width() > 210. {
            row.add_space(4.);
            if icon(&mut row, Icon::ArrowUp, tr!("Shift strikes up"), enabled && has_legs).clicked()
            {
                sel.record_basket();
                if sel.basket.shift_strikes(s, 1) {
                    sel.edited_legs();
                    self.reset_selection(sel);
                }
            }
            if icon(&mut row, Icon::ArrowDown, tr!("Shift strikes down"), enabled && has_legs)
                .clicked()
            {
                sel.record_basket();
                if sel.basket.shift_strikes(s, -1) {
                    sel.edited_legs();
                    self.reset_selection(sel);
                }
            }
            if preset_pill(&mut row, tr!("Narrow"), false, enabled && multi_leg).clicked() {
                sel.record_basket();
                if sel.basket.widen_spread(s, -1) {
                    sel.edited_legs();
                    self.reset_selection(sel);
                }
            }
            if preset_pill(&mut row, tr!("Widen"), false, enabled && multi_leg).clicked() {
                sel.record_basket();
                if sel.basket.widen_spread(s, 1) {
                    sel.edited_legs();
                    self.reset_selection(sel);
                }
            }
            if icon(&mut row, Icon::Minus, tr!("Decrease quantity"), enabled && has_legs).clicked() {
                sel.record_basket();
                if sel.basket.scale_qty(-1) {
                    sel.edited_legs();
                    self.reset_selection(sel);
                }
            }
            if icon(&mut row, Icon::Plus, tr!("Increase quantity"), enabled && has_legs).clicked() {
                sel.record_basket();
                if sel.basket.scale_qty(1) {
                    sel.edited_legs();
                    self.reset_selection(sel);
                }
            }
            if icon(&mut row, Icon::Switch, tr!("Flip Buy / Sell"), enabled && has_legs).clicked() {
                sel.record_basket();
                if sel.basket.invert() {
                    sel.edited_legs();
                    self.reset_selection(sel);
                }
            }
        }

        if row.available_width() > 74. {
            if icon(
                &mut row,
                Icon::Undo,
                tr!("Undo"),
                enabled && !sel.basket_undo.is_empty(),
            )
            .clicked()
            {
                if sel.undo_basket() {
                    self.reset_selection(sel);
                }
            }
            if icon(
                &mut row,
                Icon::Redo,
                tr!("Redo"),
                enabled && !sel.basket_redo.is_empty(),
            )
            .clicked()
            {
                if sel.redo_basket() {
                    self.reset_selection(sel);
                }
            }
        }

        if wide
            && icon(
                &mut row,
                Icon::Trash,
                tr!("Clear"),
                enabled && (has_legs || sel.calendar.is_some() || sel.failed_preset),
            )
            .clicked()
        {
            sel.record_basket();
            sel.basket = Basket::default();
            sel.edited_legs();
            *self = Self::default();
        }

        // Right-aligned calm read-only label (ZERO live order submission).
        let rest = row.available_rect_before_wrap();
        if rest.width() >= 96. {
            label(
                &row,
                rest,
                tr!("Read-only analysis"),
                Align::Max,
                size::CAPTION,
                theme::text_tertiary(),
            );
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
        let remaining = (row.available_width() - 34.).clamp(70., 170.);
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
                        sel.record_basket();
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
            sel.record_basket();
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

fn preset_pill(ui: &mut Ui, text: &str, active: bool, enabled: bool) -> Response {
    let g = kit::galley(
        ui,
        text,
        size::CAPTION,
        if active { kit::MEDIUM } else { kit::REGULAR },
        Color32::PLACEHOLDER,
        f32::INFINITY,
    );
    let w = g.size().x + 12.;
    let (rect, resp) = ui.allocate_exact_size(
        vec2(w, 22.),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let fill = if active {
        theme::selected_plate()
    } else if resp.hovered() && enabled {
        theme::ink(14)
    } else {
        theme::card_fill(false)
    };
    let ink = if !enabled {
        theme::text_tertiary()
    } else if active {
        theme::on_selected_plate()
    } else {
        theme::text_secondary()
    };
    ui.painter().rect_filled(rect, 5., fill);
    ui.painter().rect_stroke(
        rect,
        5.,
        (1., theme::card_border(resp.hovered() && enabled)),
        egui::StrokeKind::Inside,
    );
    let x = rect.center().x - g.size().x * 0.5;
    ui.painter()
        .galley(pos2(x, rect.center().y - g.size().y * 0.5), g, ink);
    resp
}
