use super::*;
mod gestures;
mod grid;
mod rows;
use gestures::{Gesture, Hit};
use grid::Grid;
pub(super) use grid::{shown_columns, timed};
use rows::{PaintRow, Rows};

const HEIGHT: f32 = 26.;

#[derive(Default)]
pub(super) struct Table {
    cached: Vec<PaintRow>,
    painted: Option<Painted>,
    gesture: Gesture,
    wheel: f32,
    key: Option<(u64, u32, u32, Sides)>,
    context_hit: Option<Arc<Contract>>,
}

// A press refers to what was on the screen before processing this
// frame's ticks, even when movement, down and up arrive in one frame.
struct Painted {
    grid: Grid,
    sides: Sides,
    builder: bool,
    marker: Option<Rect>,
}

impl Painted {
    fn hit(&self, rows: &[PaintRow], p: egui::Pos2) -> Option<Hit> {
        let offset = p.y - self.grid.strike.bottom();
        if offset < 0. || self.marker.is_some_and(|r| r.contains(p)) {
            return None;
        }
        let row = rows.get((offset / HEIGHT) as usize)?;
        let strike = self.grid.strike;
        if strike.x_range().contains(p.x) {
            let side = if self.sides == Sides::Calls
                || self.sides == Sides::Both && p.x < strike.center().x
            {
                Right::Call
            } else {
                Right::Put
            };
            row.hit(side, None)
        } else {
            let (side, col, _) = self
                .grid
                .columns
                .iter()
                .find(|(_, _, r)| r.x_range().contains(p.x))?;
            row.hit(*side, Some(*col))
        }
    }
}

impl Table {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &mut self,
        ui: &mut Ui,
        mut area: Rect,
        sel: &mut Selection,
        sides: Sides,
        s: &Snapshot,
        ctx: &WorkspaceContext<'_>,
        actions: &mut Vec<Action>,
        events: &mut Vec<ChainEvent>,
    ) -> Range<usize> {
        let analysis = s.mode == PanelMode::Analysis;
        let wings = (sides == Sides::Both && area.height() >= 176.).then(|| take(&mut area, 20.));
        let header = take(&mut area, 24.);
        let h = HEIGHT;
        let key = (
            crate::i18n::revision(),
            ui.ctx().pixels_per_point().to_bits(),
            area.width().to_bits(),
            sides,
        );
        if self.key != Some(key) {
            self.cached.clear();
            self.key = Some(key);
        }
        let chain = sel.expiry.as_ref().and_then(|e| s.chain(e));
        let Some(chain) = chain.filter(|c| !c.rows.is_empty()) else {
            self.cached.clear();
            self.gesture = Gesture::default();
            if s.state == State::Loading
                || sel.expiry.is_some() && chain.is_none() && !matches!(s.state, State::Lost(_))
            {
                kit::loading::message(ui, area, tr!("Loading…"));
            } else {
                label(
                    ui,
                    area,
                    tr!("No listed options"),
                    Align::Center,
                    size::BODY,
                    theme::text_secondary(),
                );
            }
            return 0..0;
        };

        let filtered = analysis.then(|| sel.filtered_indices(chain)).flatten();
        if let Some(indices) = &filtered
            && indices.is_empty()
        {
            self.cached.clear();
            self.gesture = Gesture::default();
            label(
                ui,
                area,
                tr!("No strikes match this filter"),
                Align::Center,
                size::BODY,
                theme::text_secondary(),
            );
            return 0..0;
        }

        let id = ui.scope_id().with("chain-table");
        let sense = if analysis {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let response = ui.interact(area, id, sense);
        let range = if let Some(indices) = &filtered {
            let cap = (area.height() / HEIGHT).floor() as usize;
            0..cap.min(indices.len())
        } else {
            self.navigate(ui, &response, &mut area, sel, s, chain)
        };
        if range.is_empty() {
            self.cached.clear();
            self.gesture = Gesture::default();
            return range;
        }
        let active = !sel.paused && !matches!(s.state, State::Asleep | State::Lost(_));
        let timed = timed(s);
        let shown = shown_columns(sel, sides, header.width(), timed);
        let grid = Grid::new(
            Rect::from_min_max(header.min, pos2(area.right(), header.bottom())),
            sides,
            shown,
            timed,
        );

        let atm_iv_header = analysis
            .then(|| sel.expiry.as_ref())
            .flatten()
            .and_then(|exp| {
                let iv = s.atm_iv(exp)?;
                Some(if let Some(em) = s.expected_move(exp) {
                    format!("IV {:.1}% (±${:.2})", iv.value * 100., em.dollars)
                } else {
                    format!("IV {:.1}%", iv.value * 100.)
                })
            });
        grid.header(ui, header, wings, atm_iv_header.as_deref());

        let pointer = response.hover_pos();
        let press = ui.input(|i| {
            i.events.iter().find_map(|event| match event {
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    ..
                } => Some(*pos),
                _ => None,
            })
        });
        let prior = press.and_then(|origin| {
            self.painted
                .as_ref()
                .filter(|last| last.builder == sel.builder)
                .and_then(|last| last.hit(&self.cached, origin))
        });

        let visible_rows: Vec<&Row> = if let Some(indices) = &filtered {
            indices[range.clone()]
                .iter()
                .filter_map(|&idx| chain.rows.get(idx))
                .collect()
        } else {
            chain.rows[range.clone()].iter().collect()
        };

        self.cached.resize_with(visible_rows.len(), PaintRow::default);
        let mut spot_marker = None;
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(area));
        if matches!(s.state, State::Asleep | State::Lost(_)) {
            body.multiply_opacity(if s.state == State::Asleep { 0.72 } else { 0.65 });
        }

        let peak_oi = if analysis {
            sel.expiry
                .as_ref()
                .map_or(0.0, |exp| s.peak_open_interest(exp))
        } else {
            0.0
        };
        let max_pain = if analysis {
            sel.expiry.as_ref().and_then(|exp| s.max_pain(exp))
        } else {
            None
        };

        let rows = Rows {
            ui: &body,
            snapshot: s,
            selection: sel,
            grid: &grid,
            sides,
            active,
            at_ms: chain.at_ms,
            peak_oi,
            max_pain,
        };
        for (i, (&row, cache)) in visible_rows.iter().zip(&mut self.cached).enumerate() {
            let rect =
                Rect::from_min_size(area.min + vec2(0., i as f32 * h), vec2(area.width(), h));
            rows.paint(row, cache, rect, pointer);
        }

        // Expected Move 1-SD vertical bracket along the edges of the Strike column (Analysis mode).
        if analysis
            && filtered.is_none()
            && let Some(spot) = s.spot_price()
            && let Some(exp) = &sel.expiry
            && let Some(em) = s.expected_move(exp)
        {
            let lo_strike = spot.value - em.dollars;
            let hi_strike = spot.value + em.dollars;
            let lo_idx = chain.rows.partition_point(|r| r.strike < lo_strike);
            let hi_idx = chain.rows.partition_point(|r| r.strike <= hi_strike);
            let vis_lo = lo_idx.max(range.start).min(range.end);
            let vis_hi = hi_idx.max(range.start).min(range.end);
            if vis_hi > vis_lo {
                let y0 = area.top() + (vis_lo - range.start) as f32 * h;
                let y1 = area.top() + (vis_hi - range.start) as f32 * h;
                let stroke = (2.0, theme::with_alpha(theme::text_secondary(), 0.55));
                let p = body.painter();
                for x in [grid.strike.left() + 1., grid.strike.right() - 1.] {
                    p.vline(x, y0..=y1, stroke);
                }
                if lo_idx >= range.start && lo_idx <= range.end {
                    p.hline(grid.strike.left()..=grid.strike.left() + 6., y0, stroke);
                    p.hline(grid.strike.right() - 6.0..=grid.strike.right(), y0, stroke);
                }
                if hi_idx >= range.start && hi_idx <= range.end {
                    p.hline(grid.strike.left()..=grid.strike.left() + 6., y1, stroke);
                    p.hline(grid.strike.right() - 6.0..=grid.strike.right(), y1, stroke);
                }
            }
        }

        // Spot price horizontal divider (and clickable `↑ ATM` / `↓ ATM` jump pill when off-screen).
        if let Some(spot) = s.spot_price()
            && filtered.is_none()
        {
            let i = chain.rows.partition_point(|r| r.strike <= spot.value);
            if range.contains(&i) && i > range.start {
                let y = area.top() + (i - range.start) as f32 * h;
                body.painter()
                    .hline(area.x_range(), y, (1., theme::text_secondary()));
                let pill_text = tr!("Spot {price}", price = price(spot.value));
                let pill_hover = if analysis
                    && let Some(iv) = sel.expiry.as_ref().and_then(|e| s.atm_iv(e))
                {
                    Some(tr!(
                        "Spot {price} · IV {iv}%",
                        price = price(spot.value),
                        iv = format!("{:.1}", iv.value * 100.)
                    ))
                } else {
                    None
                };
                let pill_w = if analysis {
                    (kit::galley(
                        &body,
                        &pill_text,
                        size::CAPTION,
                        kit::REGULAR,
                        theme::background(),
                        f32::INFINITY,
                    )
                    .size()
                    .x + 10.)
                        .clamp(grid.strike.width() - 2., grid.strike.width().max(76.))
                } else {
                    grid.strike.width()
                };
                let cx = grid
                    .strike
                    .center()
                    .x
                    .clamp(area.left() + pill_w * 0.5 + 2., area.right() - pill_w * 0.5 - 2.);
                let marker = Rect::from_center_size(
                    pos2(cx, y),
                    vec2(pill_w, if analysis { 13. } else { 11. }),
                );
                spot_marker = Some(marker);
                body.painter()
                    .rect_filled(marker, 3., theme::text_primary());
                label(
                    &body,
                    marker,
                    &pill_text,
                    Align::Center,
                    size::CAPTION,
                    theme::background(),
                );
                if let Some(tip) = pill_hover {
                    body.interact(marker, body.scope_id().with("spot-pill"), Sense::hover())
                        .on_hover_text(tip);
                }
            } else if analysis && active && area.height() >= 80. {
                let above = i <= range.start;
                let jump_text = if above {
                    format!("↑ ATM {}", price(spot.value))
                } else {
                    format!("↓ ATM {}", price(spot.value))
                };
                let jump_w = (kit::galley(
                    &body,
                    &jump_text,
                    size::CAPTION,
                    kit::MEDIUM,
                    theme::text_primary(),
                    f32::INFINITY,
                )
                .size()
                .x + 14.)
                    .min(area.width() - 12.);
                let jump_y = if above {
                    area.top() + 12.
                } else {
                    area.bottom() - 12.
                };
                let jump_rect =
                    Rect::from_center_size(pos2(grid.strike.center().x, jump_y), vec2(jump_w, 18.));
                spot_marker = Some(jump_rect);
                let jump_resp = ui.interact(
                    jump_rect,
                    kit::child_button_id(id, "jump-atm"),
                    Sense::click(),
                );
                body.painter().rect_filled(
                    jump_rect,
                    9.,
                    if jump_resp.hovered() {
                        theme::selected_plate()
                    } else {
                        theme::floating()
                    },
                );
                body.painter().rect_stroke(
                    jump_rect,
                    9.,
                    (1., theme::card_border(jump_resp.hovered())),
                    egui::StrokeKind::Inside,
                );
                label(
                    &body,
                    jump_rect,
                    &jump_text,
                    Align::Center,
                    size::CAPTION,
                    theme::text_primary(),
                );
                if jump_resp.clicked() {
                    sel.first = None;
                }
            }
        }

        let painted = Painted {
            grid,
            sides,
            builder: sel.builder,
            marker: spot_marker,
        };
        let mut hover = pointer.and_then(|p| painted.hit(&self.cached, p));
        if press.is_some() && hover != prior {
            hover = None;
        }
        self.painted = Some(painted);

        // Right-click context menu & Drag-and-Drop onto any grid chart (Analysis mode).
        if analysis {
            if response.secondary_clicked() {
                self.context_hit = hover.as_ref().map(|h| h.contract.clone());
            }
            if response.drag_started()
                && let Some(hit) = &hover
            {
                let source = s.source.unwrap_or(DataSource::Yahoo);
                let label = contract_short_label(&hit.contract);
                response.dnd_set_drag_payload(DraggedOptionContract {
                    source,
                    symbol: hit.contract.local_symbol.to_string(),
                    label,
                });
            }
            if let Some(contract) = self.context_hit.clone() {
                self.row_context_menu(ui, &response, &contract, ctx, sel, events);
            }
        }

        self.gesture
            .interact(response, hover, s, sel, chain, actions, events);
        range
    }

    fn row_context_menu(
        &self,
        ui: &Ui,
        response: &Response,
        contract: &Arc<Contract>,
        ctx: &WorkspaceContext<'_>,
        sel: &mut Selection,
        events: &mut Vec<ChainEvent>,
    ) {
        let open_label = if ctx.linked {
            tr!("Open in linked chart")
        } else {
            tr!("Open in active chart")
        };
        let open_chart_label = tr!("Open in chart");
        let new_tab_label = tr!("Open in new tab");
        let buy_leg_label = tr!("Buy (+1) in Strategy Builder");
        let sell_leg_label = tr!("Sell (−1) in Strategy Builder");
        let watchlist_label = tr!("Add to Watchlist");
        let copy_label = tr!("Copy symbol");

        let mut rows: Vec<(&str, Option<&str>)> = vec![
            (open_label, None),
            (new_tab_label, None),
            (buy_leg_label, None),
            (sell_leg_label, None),
            (watchlist_label, None),
            (copy_label, None),
        ];
        if !ctx.charts.is_empty() {
            rows.push((open_chart_label, None));
        }

        kit::fitted_context_menu(ui, response, &rows, |ui| {
            if kit::menu_item(ui, Icon::ChartLine, open_label, true, false) {
                events.push(ChainEvent::Open(contract.clone()));
                ui.close();
            }
            if !ctx.charts.is_empty() {
                let chart_labels: Vec<&str> =
                    ctx.charts.iter().map(|c| c.label.as_str()).collect();
                kit::menu_submenu(
                    ui,
                    kit::MenuRow {
                        icon: Some(Icon::ChartGrid),
                        ..kit::MenuRow::new(open_chart_label)
                    },
                    0.0,
                    |ui| {
                        kit::menu_fit(ui, &chart_labels);
                        for target in ctx.charts {
                            if kit::menu_item(ui, Icon::ChartLine, &target.label, true, false) {
                                events.push(ChainEvent::OpenInChart {
                                    chart_id: target.chart_id,
                                    contract: contract.clone(),
                                });
                                ui.close();
                            }
                        }
                    },
                );
            }
            if kit::menu_item(ui, Icon::ArrowUpRight, new_tab_label, true, false) {
                events.push(ChainEvent::OpenInNewTab(contract.clone()));
                ui.close();
            }
            kit::menu_separator(ui);
            if kit::menu_item(ui, Icon::Plus, buy_leg_label, true, false) {
                sel.builder = true;
                sel.record_basket();
                sel.basket.adjust(contract, 1);
                sel.edited_legs();
                ui.close();
            }
            if kit::menu_item(ui, Icon::Minus, sell_leg_label, true, false) {
                sel.builder = true;
                sel.record_basket();
                sel.basket.adjust(contract, -1);
                sel.edited_legs();
                ui.close();
            }
            kit::menu_separator(ui);
            if kit::menu_item(ui, Icon::WatchlistAdd, watchlist_label, true, false) {
                events.push(ChainEvent::AddToWatchlist(contract.clone()));
                ui.close();
            }
            if kit::menu_item(ui, Icon::CopyDoc, copy_label, true, false) {
                ui.ctx().copy_text(contract.local_symbol.to_string());
                ui.close();
            }
        });
    }

    fn navigate(
        &mut self,
        ui: &mut Ui,
        response: &Response,
        area: &mut Rect,
        sel: &mut Selection,
        s: &Snapshot,
        chain: &Chain,
    ) -> Range<usize> {
        let capacity = (area.height() / HEIGHT).floor() as usize;
        let mut range = sel.visible(s, capacity);
        if range.is_empty() {
            return range;
        }
        let length = chain.rows.len();
        let active = !sel.paused && !matches!(s.state, State::Asleep | State::Lost(_));
        let h = HEIGHT;

        let id = response.id;
        if response.hovered() && !kit::focus::any_menu_open(ui.ctx()) {
            let mut delta = 0isize;
            if !ui.ctx().egui_wants_keyboard_input() {
                ui.input_mut(|i| {
                    let mut consume = |k| i.consume_key(egui::Modifiers::NONE, k);
                    if consume(Key::Space) {
                        sel.paused = !sel.paused;
                    }
                    if active {
                        if consume(Key::C) {
                            sel.first = None;
                        }
                        if consume(Key::ArrowDown) {
                            delta += 1;
                        }
                        if consume(Key::ArrowUp) {
                            delta -= 1;
                        }
                    }
                });
            }
            if active {
                self.wheel -= ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y));
                let rows = (self.wheel / h).trunc();
                self.wheel -= rows * h;
                delta += rows as isize;
                if delta != 0 {
                    sel.first = Some(
                        range
                            .start
                            .saturating_add_signed(delta)
                            .min(length - range.len()),
                    );
                }
                range = sel.visible(s, capacity);
            }
        }
        if length > range.len() && active {
            let track = Rect::from_min_max(pos2(area.right() - 8., area.top()), area.max);
            area.max.x -= 8.;
            let scroll = ui.interact(
                track,
                kit::child_button_id(id, "scroll"),
                Sense::click_and_drag(),
            );
            let height = (track.height() * range.len() as f32 / length as f32).max(15.);
            let travel = (track.height() - height).max(1.);
            let total = length - range.len();
            if let Some(pos) = scroll.interact_pointer_pos()
                && (scroll.clicked() || scroll.dragged())
            {
                sel.first = Some(
                    (((pos.y - track.top() - height / 2.) / travel).clamp(0., 1.) * total as f32)
                        .round() as usize,
                );
                range = sel.visible(s, capacity);
            }
            let y = track.top() + travel * range.start as f32 / total as f32;
            ui.painter().rect_filled(
                Rect::from_min_size(pos2(track.left() + 2., y), vec2(4., height)),
                2.,
                theme::ink(if scroll.hovered() { 105 } else { 55 }),
            );
        }
        range
    }
}

fn contract_short_label(contract: &Contract) -> String {
    let side = if contract.right == Right::Call { "C" } else { "P" };
    let strike = local_charts_market_core::market::option::strike_text(contract.strike);
    format!(
        "{} {} {strike}{side}",
        contract.expiry.series.underlying.symbol,
        words::date(contract.expiry.day)
    )
}
