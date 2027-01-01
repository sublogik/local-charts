use super::*;
mod gestures;
mod grid;
mod rows;
use gestures::{Gesture, Hit};
use grid::{Grid, HeaderCache};
pub(super) use grid::{shown_columns, timed};
use rows::{CellGalleyPool, PaintRow, Rows};
use std::collections::HashMap;

const HEIGHT: f32 = 26.;
const MAX_CACHED_ROWS: usize = 512;

type RowKey = (u64, u64, i32, i32);

#[inline]
fn row_key(generation: u64, row: &Row) -> RowKey {
    (
        generation,
        row.strike.to_bits(),
        row.call.as_ref().map_or(0, |c| c.id),
        row.put.as_ref().map_or(0, |p| p.id),
    )
}

#[derive(Default)]
struct FilterCache {
    key: Option<(u64, u64, i64, usize, String)>,
    indices: Option<Vec<usize>>,
}

#[derive(Default)]
struct SpotPillCache {
    key: Option<(u64, u32, u64, bool, bool)>,
    galley: Option<Arc<egui::Galley>>,
}

#[derive(Default)]
pub(super) struct Table {
    /// Bounded cache of formatted row figures & galleys keyed by `(generation, strike, call_id, put_id)`,
    /// so scrolling 1 row or switching between cached expiries reuses 95–100% of existing galleys.
    row_cache: HashMap<RowKey, PaintRow>,
    galley_pool: CellGalleyPool,
    visible_keys: Vec<RowKey>,
    header_cache: HeaderCache,
    filter_cache: FilterCache,
    spot_pill_cache: SpotPillCache,
    dash_galley: Option<(u32, Arc<egui::Galley>)>,
    mp_galley: Option<(u32, Arc<egui::Galley>)>,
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
    fn hit(
        &self,
        visible_keys: &[RowKey],
        row_cache: &HashMap<RowKey, PaintRow>,
        p: egui::Pos2,
    ) -> Option<Hit> {
        let offset = p.y - self.grid.strike.bottom();
        if offset < 0. || self.marker.is_some_and(|r| r.contains(p)) {
            return None;
        }
        let key = visible_keys.get((offset / HEIGHT) as usize)?;
        let row = row_cache.get(key)?;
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
        analytics: ChainAnalytics,
        ctx: &WorkspaceContext<'_>,
        actions: &mut Vec<Action>,
        events: &mut Vec<ChainEvent>,
    ) -> Range<usize> {
        let analysis = s.mode == PanelMode::Analysis;
        let wings = (sides == Sides::Both && area.height() >= 176.).then(|| take(&mut area, 20.));
        let header = take(&mut area, 24.);
        let h = HEIGHT;
        let ppp = ui.ctx().pixels_per_point().to_bits();
        let key = (
            crate::i18n::revision(),
            ppp,
            area.width().to_bits(),
            sides,
        );
        if self.key != Some(key) {
            self.row_cache.clear();
            self.galley_pool.clear();
            self.visible_keys.clear();
            self.key = Some(key);
        }
        let chain = sel.expiry.as_ref().and_then(|e| s.chain(e));
        let Some(chain) = chain.filter(|c| !c.rows.is_empty()) else {
            self.visible_keys.clear();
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

        let has_filtered = if analysis && !sel.filter.trim().is_empty() {
            let fkey = (
                s.generation,
                s.revision,
                chain.expiry.day,
                chain.rows.len(),
                sel.filter.clone(),
            );
            if self.filter_cache.key.as_ref() != Some(&fkey) {
                self.filter_cache.indices = sel.filtered_indices(chain);
                self.filter_cache.key = Some(fkey);
            }
            self.filter_cache.indices.is_some()
        } else {
            if self.filter_cache.key.is_some() {
                self.filter_cache.key = None;
                self.filter_cache.indices = None;
            }
            false
        };
        if has_filtered
            && self
                .filter_cache
                .indices
                .as_ref()
                .is_some_and(Vec::is_empty)
        {
            self.visible_keys.clear();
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
        let range = if let Some(indices) = &self.filter_cache.indices {
            let cap = (area.height() / HEIGHT).floor() as usize;
            0..cap.min(indices.len())
        } else {
            self.navigate(ui, &response, &mut area, sel, s, chain)
        };
        if range.is_empty() {
            self.visible_keys.clear();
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

        grid.header(
            ui,
            header,
            wings,
            sides,
            shown,
            timed,
            analysis.then_some(analytics.atm_iv).flatten().map(|f| f.value),
            analysis
                .then_some(analytics.expected_move)
                .flatten()
                .map(|em| em.dollars),
            &mut self.header_cache,
        );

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
                .and_then(|last| last.hit(&self.visible_keys, &self.row_cache, origin))
        });

        // Build/reuse shared single-glyph galleys (`—` and `MP`) once per DPI.
        let dash = match &self.dash_galley {
            Some((p, g)) if *p == ppp => g.clone(),
            _ => {
                let g = kit::galley(
                    ui,
                    "—",
                    size::CALLOUT,
                    kit::REGULAR,
                    Color32::PLACEHOLDER,
                    f32::INFINITY,
                );
                self.dash_galley = Some((ppp, g.clone()));
                g
            }
        };
        let mp_galley = match &self.mp_galley {
            Some((p, g)) if *p == ppp => g.clone(),
            _ => {
                let g = kit::galley(
                    ui,
                    "MP",
                    size::CAPTION - 2.0,
                    kit::REGULAR,
                    Color32::PLACEHOLDER,
                    f32::INFINITY,
                );
                self.mp_galley = Some((ppp, g.clone()));
                g
            }
        };

        let mut spot_marker = None;
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(area));
        if matches!(s.state, State::Asleep | State::Lost(_)) {
            body.multiply_opacity(if s.state == State::Asleep { 0.72 } else { 0.65 });
        }

        let peak_oi = if analysis {
            analytics.peak_open_interest
        } else {
            0.0
        };
        let max_pain = if analysis { analytics.max_pain } else { None };

        // Keep row_cache bounded while preserving rows across scrolls & expiry switches.
        if self.row_cache.len() > MAX_CACHED_ROWS {
            let generation = s.generation;
            self.row_cache.retain(|k, _| k.0 == generation);
            if self.row_cache.len() > MAX_CACHED_ROWS {
                self.row_cache.clear();
            }
        }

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
            dash: &dash,
            mp_galley: &mp_galley,
        };

        self.visible_keys.clear();
        if let Some(indices) = &self.filter_cache.indices {
            for (i, &idx) in indices[range.clone()].iter().enumerate() {
                let Some(row) = chain.rows.get(idx) else {
                    continue;
                };
                let rkey = row_key(s.generation, row);
                self.visible_keys.push(rkey);
                let cache = self.row_cache.entry(rkey).or_default();
                let rect =
                    Rect::from_min_size(area.min + vec2(0., i as f32 * h), vec2(area.width(), h));
                rows.paint(row, cache, &mut self.galley_pool, rect, pointer);
            }
        } else {
            for (i, row) in chain.rows[range.clone()].iter().enumerate() {
                let rkey = row_key(s.generation, row);
                self.visible_keys.push(rkey);
                let cache = self.row_cache.entry(rkey).or_default();
                let rect =
                    Rect::from_min_size(area.min + vec2(0., i as f32 * h), vec2(area.width(), h));
                rows.paint(row, cache, &mut self.galley_pool, rect, pointer);
            }
        }

        // Expected Move 1-SD vertical bracket along the edges of the Strike column (Analysis mode).
        if analysis
            && !has_filtered
            && let Some(spot) = s.spot_price()
            && let Some(em) = analytics.expected_move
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
            && !has_filtered
        {
            let i = chain.rows.partition_point(|r| r.strike <= spot.value);
            if range.contains(&i) && i > range.start {
                let y = area.top() + (i - range.start) as f32 * h;
                body.painter()
                    .hline(area.x_range(), y, (1., theme::text_secondary()));
                let sp_key = (
                    crate::i18n::revision(),
                    ppp,
                    spot.value.to_bits(),
                    false,
                    false,
                );
                if self.spot_pill_cache.key != Some(sp_key) {
                    let pill_text = tr!("Spot {price}", price = price(spot.value));
                    self.spot_pill_cache.galley = Some(kit::galley(
                        &body,
                        &pill_text,
                        size::CAPTION,
                        kit::REGULAR,
                        Color32::PLACEHOLDER,
                        f32::INFINITY,
                    ));
                    self.spot_pill_cache.key = Some(sp_key);
                }
                let galley = self.spot_pill_cache.galley.as_ref().unwrap();
                let pill_w = if analysis {
                    (galley.size().x + 10.)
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
                if galley.size().x <= marker.width() {
                    let x = marker.center().x - galley.size().x * 0.5;
                    body.painter().galley(
                        pos2(x, marker.center().y - galley.size().y * 0.5),
                        galley.clone(),
                        theme::background(),
                    );
                } else {
                    let pill_text = tr!("Spot {price}", price = price(spot.value));
                    label(
                        &body,
                        marker,
                        &pill_text,
                        Align::Center,
                        size::CAPTION,
                        theme::background(),
                    );
                }
                if analysis
                    && let Some(iv) = analytics.atm_iv
                {
                    let resp =
                        body.interact(marker, body.scope_id().with("spot-pill"), Sense::hover());
                    if resp.hovered() {
                        resp.on_hover_text(tr!(
                            "Spot {price} · IV {iv}%",
                            price = price(spot.value),
                            iv = format!("{:.1}", iv.value * 100.)
                        ));
                    }
                }
            } else if analysis && active && area.height() >= 80. {
                let above = i <= range.start;
                let sp_key = (
                    crate::i18n::revision(),
                    ppp,
                    spot.value.to_bits(),
                    true,
                    above,
                );
                if self.spot_pill_cache.key != Some(sp_key) {
                    let jump_text = if above {
                        format!("↑ ATM {}", price(spot.value))
                    } else {
                        format!("↓ ATM {}", price(spot.value))
                    };
                    self.spot_pill_cache.galley = Some(kit::galley(
                        &body,
                        &jump_text,
                        size::CAPTION,
                        kit::MEDIUM,
                        Color32::PLACEHOLDER,
                        f32::INFINITY,
                    ));
                    self.spot_pill_cache.key = Some(sp_key);
                }
                let galley = self.spot_pill_cache.galley.as_ref().unwrap();
                let jump_w = (galley.size().x + 14.).min(area.width() - 12.);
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
                let x = jump_rect.center().x - galley.size().x * 0.5;
                body.painter().galley(
                    pos2(x, jump_rect.center().y - galley.size().y * 0.5),
                    galley.clone(),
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
        let mut hover = pointer.and_then(|p| painted.hit(&self.visible_keys, &self.row_cache, p));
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
