//! Width-adaptive, strictly read-only Market Depth (Order Book / Level 2 DOM) grid panel view
//! (`PanelKind::Depth`).
//!
//! Flat monochrome chrome (never blue), semantic colour strictly for bid/ask liquidity and state,
//! tick-grouping picker via `kit::fitted_menu`, collapsible cumulative depth mini-chart via
//! `egui::Painter`, Pause toggle that stops live stream demand, and clean Tier S (320px) to
//! Tier L (cumulative/split ladder) adaptation.

use crate::i18n::{tr, tr_c};
use crate::model::panel::depth::{DepthBreakdown, DepthCurvePoint, DepthFeedTarget, DepthSettings, analyze_ladder};
use crate::model::{PriceFormat, SmallPrices, labels};
use crate::ui::accessibility;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::market_flow::money;
use crate::ui::theme;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Pos2, Rect, RectAlign, Sense,
    Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};
use local_charts_market_core::depth::{DepthMarket, DepthSnapshot, Ladder, Link, Price, Row, View};
use local_charts_market_core::taker_flow::Taker;

const TOOLBAR_HEIGHT: f32 = 34.0;
const METRICS_HEIGHT: f32 = 42.0;
const CHART_HEIGHT: f32 = 76.0;
const HEADER_HEIGHT: f32 = 22.0;
const ROW_HEIGHT: f32 = 20.0;
const PAD: f32 = 10.0;
const FONT: f32 = 12.0;
const FIRST_ROWS: usize = 18;

/// Responsive layout tier for the Depth panel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DepthTier {
    /// `< 420 pt`: compact `Bid | Price | Ask` ladder (320px 1/12 slot).
    Small,
    /// `420..640 pt`: cumulative `Cum Bid | Bid | Price | Ask | Cum Ask`.
    Medium,
    /// `>= 640 pt`: full `Cum Bid | Bid | Price | Ask | Cum Ask | Traded`.
    Large,
}

impl DepthTier {
    pub fn of(width: f32) -> Self {
        if width < 420.0 {
            Self::Small
        } else if width < 640.0 {
            Self::Medium
        } else {
            Self::Large
        }
    }
}

/// Interactive view state for one `PanelKind::Depth` grid slot.
#[derive(Clone, Debug)]
pub struct DepthView {
    pub settings: DepthSettings,
    pub centre: Option<Price>,
    pub rows: usize,
    scrolled: f32,
    market: Option<DepthMarket>,
}

impl Default for DepthView {
    fn default() -> Self {
        Self {
            settings: DepthSettings::default(),
            centre: None,
            rows: FIRST_ROWS,
            scrolled: 0.0,
            market: None,
        }
    }
}

impl DepthView {
    pub fn with_settings(settings: DepthSettings) -> Self {
        Self {
            settings,
            ..Self::default()
        }
    }

    /// Resets per-market price choices (grouping & scroll centre) when switching from one followed
    /// market to another, while preserving a restored `group_units` on initial mount. Returns
    /// whether `self.settings` actually changed (so callers only emit `Keep` on real edits).
    pub fn follow(&mut self, market: Option<&DepthMarket>) -> bool {
        if self.market.as_ref() != market {
            let switching_from_market = self.market.is_some();
            self.market = market.cloned();
            self.centre = None;
            self.scrolled = 0.0;
            if switching_from_market && self.settings.group_units.take().is_some() {
                return true;
            }
        }
        false
    }

    /// View parameters requested from `DepthHost::watch`.
    pub fn request_view(&self) -> View {
        View {
            group: self.settings.group_price(),
            centre: self.centre,
            rows: self.rows.max(1),
        }
    }
}

/// Events emitted by [`DepthView::show`] back to its workspace panel adapter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DepthEvent {
    SettingsChanged,
}

impl DepthView {
    /// Renders the complete Market Depth panel. Returns whether settings changed.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        target: &DepthFeedTarget,
        snapshot: Option<&DepthSnapshot>,
    ) -> Option<DepthEvent> {
        let mut changed = false;
        let width = ui.available_width();
        let tier = DepthTier::of(width);

        match target {
            DepthFeedTarget::NoMarket => {
                kit::empty_state(
                    ui,
                    ui.available_rect_before_wrap(),
                    Icon::Books,
                    tr!("No linked market"),
                    tr!("Link this panel to a chart to inspect its live Level 2 order book."),
                );
                return None;
            }
            DepthFeedTarget::Unsupported { source, symbol } => {
                let title = tr!("No Level 2 depth for {symbol}", symbol = symbol);
                let detail = tr!(
                    "{source} does not publish a live Level 2 order book. Switch the linked chart to Binance, Bybit, or Bitvavo to stream live depth.",
                    source = source.display_name()
                );
                kit::empty_state(
                    ui,
                    ui.available_rect_before_wrap(),
                    Icon::Books,
                    &title,
                    &detail,
                );
                return None;
            }
            DepthFeedTarget::Supported(market) => {
                let snap = snapshot;
                let ladder = snap.map(|s| &s.ladder);
                changed |= self.show_toolbar(ui, market, ladder, tier);
                kit::panel_divider(ui);

                let Some(snap) = snap else {
                    if self.settings.paused {
                        if show_paused_empty(ui, market) {
                            self.settings.paused = false;
                            changed = true;
                        }
                    } else {
                        show_connecting(ui, market);
                    }
                    return changed.then_some(DepthEvent::SettingsChanged);
                };

                match snap.link {
                    Link::Connecting if snap.ladder.rows.is_empty() => {
                        show_connecting(ui, market);
                        return changed.then_some(DepthEvent::SettingsChanged);
                    }
                    Link::Reconnecting if snap.ladder.rows.is_empty() => {
                        let title = tr!(
                            "Reconnecting to {exchange}",
                            exchange = market.venue.exchange.name()
                        );
                        kit::empty_state(
                            ui,
                            ui.available_rect_before_wrap(),
                            Icon::Books,
                            &title,
                            tr!("The order book returns automatically once reconnected."),
                        );
                        return changed.then_some(DepthEvent::SettingsChanged);
                    }
                    Link::Unlisted => {
                        let detail = tr!(
                            "{exchange} does not list {symbol}.",
                            exchange = labels::exchange_market(market.venue),
                            symbol = market.symbol
                        );
                        kit::empty_state(
                            ui,
                            ui.available_rect_before_wrap(),
                            Icon::Books,
                            tr!("No order book"),
                            &detail,
                        );
                        return changed.then_some(DepthEvent::SettingsChanged);
                    }
                    _ => {}
                }

                let breakdown = analyze_ladder(&snap.ladder);
                let decimals = snap.ladder.group.decimals().max(snap.tick.decimals());
                show_metrics_strip(ui, &breakdown, decimals, self.settings.paused, tier);
                kit::panel_divider(ui);

                let remaining_h = ui.available_height();
                if self.settings.show_chart
                    && remaining_h >= 240.0
                    && (!breakdown.bids.is_empty() || !breakdown.asks.is_empty())
                {
                    show_cumulative_chart(ui, &breakdown, decimals, market.quote.as_deref());
                    kit::panel_divider(ui);
                }

                self.show_ladder(ui, snap, &breakdown, market.quote.as_deref(), tier);
            }
        }

        changed.then_some(DepthEvent::SettingsChanged)
    }

    fn show_toolbar(
        &mut self,
        ui: &mut Ui,
        market: &DepthMarket,
        ladder: Option<&Ladder>,
        tier: DepthTier,
    ) -> bool {
        let mut changed = false;
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(width, TOOLBAR_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(PAD);

                // Symbol + venue badge
                ui.label(kit::text(
                    &market.symbol,
                    size::BODY,
                    SEMIBOLD,
                    theme::text_primary(),
                ));
                if tier != DepthTier::Small {
                    let venue = labels::exchange_market(market.venue);
                    kit::status_badge(ui, &venue, Tone::Neutral);
                }
                if self.settings.paused {
                    kit::status_badge(ui, tr!("Paused"), Tone::Warning);
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(PAD);
                    ui.spacing_mut().item_spacing.x = 4.0;

                    // Pause / Resume toggle
                    let (pause_icon, pause_tip) = if self.settings.paused {
                        (Icon::PlayFill, tr!("Resume live depth"))
                    } else {
                        (Icon::PauseFill, tr!("Pause live depth"))
                    };
                    let pause_color = if self.settings.paused {
                        kit::ORANGE
                    } else {
                        theme::text_secondary()
                    };
                    if icons::button(ui, pause_icon, 24.0, pause_color, pause_tip).clicked() {
                        self.settings.paused = !self.settings.paused;
                        changed = true;
                    }

                    // Cumulative depth chart toggle
                    let chart_color = if self.settings.show_chart {
                        theme::text_primary()
                    } else {
                        theme::text_tertiary()
                    };
                    if icons::button(
                        ui,
                        Icon::BarChart,
                        24.0,
                        chart_color,
                        tr!("Toggle cumulative depth chart"),
                    )
                    .clicked()
                    {
                        self.settings.show_chart = !self.settings.show_chart;
                        changed = true;
                    }

                    // Re-centre button (only shown when user scrolled away from mid)
                    if self.centre.is_some()
                        && icons::button(
                            ui,
                            Icon::Target,
                            24.0,
                            theme::text_secondary(),
                            tr!("Centre on the market"),
                        )
                        .clicked()
                    {
                        self.centre = None;
                    }

                    // Tick-grouping picker via kit::fitted_menu
                    if let Some(ladder) = ladder
                        && !ladder.group_choices.is_empty()
                    {
                        let current_label = match self.settings.group_price() {
                            Some(g) => format_price(g, g.decimals()),
                            None => format_price(ladder.group, ladder.group.decimals()),
                        };
                        let btn = kit::sheet_button(ui, &current_label, false, true);
                        let mut labels_vec = Vec::with_capacity(ladder.group_choices.len() + 1);
                        labels_vec.push(tr!("Auto").to_owned());
                        for g in &ladder.group_choices {
                            labels_vec.push(format_price(*g, g.decimals()));
                        }
                        let refs: Vec<&str> = labels_vec.iter().map(String::as_str).collect();
                        kit::fitted_menu(ui, &btn, RectAlign::BOTTOM_END, &refs, |ui| {
                            let auto_active = self.settings.group_price().is_none();
                            if kit::menu_row(
                                ui,
                                kit::MenuRow {
                                    checked: auto_active,
                                    ..kit::MenuRow::new(tr!("Auto"))
                                },
                            )
                            .clicked()
                            {
                                self.settings.set_group_price(None);
                                changed = true;
                                ui.close();
                            }
                            kit::menu_separator(ui);
                            for (i, &g) in ladder.group_choices.iter().enumerate() {
                                let active = self.settings.group_price() == Some(g);
                                if kit::menu_row(
                                    ui,
                                    kit::MenuRow {
                                        checked: active,
                                        ..kit::MenuRow::new(&labels_vec[i + 1])
                                    },
                                )
                                .clicked()
                                {
                                    self.settings.set_group_price(Some(g));
                                    changed = true;
                                    ui.close();
                                }
                            }
                        });
                    }
                });
            },
        );
        changed
    }

    fn show_ladder(
        &mut self,
        ui: &mut Ui,
        snapshot: &DepthSnapshot,
        breakdown: &DepthBreakdown,
        quote: Option<&str>,
        tier: DepthTier,
    ) {
        let ladder = &snapshot.ladder;
        let height = ui.available_height().max(HEADER_HEIGHT + ROW_HEIGHT);
        let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let painter = ui.painter_at(area);
        let decimals = ladder.group.decimals();

        let widest_px = ladder.rows.first().map_or(56.0, |row| {
            kit::galley(
                ui,
                &format_price(row.price, decimals),
                FONT,
                REGULAR,
                Color32::WHITE,
                f32::INFINITY,
            )
            .size()
            .x
                + 14.0
        });
        let cols = LadderCols::new(area, widest_px.clamp(60.0, 96.0), tier);
        paint_ladder_header(ui, &painter, area, &cols, tier);

        let body = Rect::from_min_max(pos2(area.left(), area.top() + HEADER_HEIGHT), area.max);
        let capacity = ((body.height() / ROW_HEIGHT).floor() as usize).max(1);
        if self.rows != capacity {
            self.rows = capacity;
            ui.ctx().request_repaint();
        }

        let scale = ladder.scale();
        let last_trade = ladder.last_trade_row().zip(snapshot.tape.last_trade());
        let lines = build_lines(ladder, capacity);

        for (index, line) in lines.into_iter().enumerate() {
            let rect = Rect::from_min_size(
                pos2(body.left(), body.top() + index as f32 * ROW_HEIGHT),
                vec2(body.width(), ROW_HEIGHT),
            );
            match line {
                LadderLine::Row(r) => {
                    let level = &ladder.rows[r];
                    let cum_bid = breakdown.row_cum_bid.get(r).copied().unwrap_or(0.0);
                    let cum_ask = breakdown.row_cum_ask.get(r).copied().unwrap_or(0.0);
                    let marked = last_trade
                        .filter(|(at, _)| *at == r)
                        .map(|(_, trade)| taker_color(trade.taker));
                    draw_ladder_row(
                        ui,
                        &painter,
                        rect,
                        &cols,
                        tier,
                        level,
                        cum_bid,
                        cum_ask,
                        breakdown.max_row_cum,
                        scale.size,
                        scale.traded,
                        decimals,
                        quote,
                        marked,
                    );
                }
                LadderLine::Spread => {
                    draw_spread_row(&painter, rect, ladder, snapshot.tick);
                }
            }
        }

        // Scroll wheel shifts price centre smoothly
        if ui.rect_contains_pointer(area) {
            let delta = ui.input(|i| i.smooth_scroll_delta.y);
            if delta.abs() > 0.0 && ladder.group > Price::ZERO {
                self.scrolled += delta;
                let steps = (self.scrolled / ROW_HEIGHT).trunc() as i64;
                if steps != 0 {
                    self.scrolled -= steps as f32 * ROW_HEIGHT;
                    if let Some(base) = self.centre.or_else(|| ladder.centre()) {
                        self.centre = Some(base + ladder.group.times(steps));
                        ui.ctx().request_repaint();
                    }
                }
            }
        }
    }
}

fn show_connecting(ui: &mut Ui, market: &DepthMarket) {
    let area = ui.available_rect_before_wrap();
    let msg = tr!(
        "Connecting to {exchange} ({symbol})…",
        exchange = market.venue.exchange.name(),
        symbol = market.symbol
    );
    kit::loading::message(ui, area, &msg);
}

fn show_paused_empty(ui: &mut Ui, market: &DepthMarket) -> bool {
    let area = ui.available_rect_before_wrap();
    let detail = tr!(
        "Live order-book streaming is paused for {symbol}. Resume to reconnect.",
        symbol = market.symbol
    );
    kit::empty_state(ui, area, Icon::PauseFill, tr!("Depth paused"), &detail);
    let label = tr!("Resume live depth");
    let width = kit::push_button_width(ui, Some(Icon::PlayFill), label);
    let rect = Rect::from_center_size(
        pos2(area.center().x, (area.center().y + 72.0).min(area.bottom() - 18.0)),
        vec2(width, 24.0),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    kit::push_button(&mut child, Some(Icon::PlayFill), label, true).clicked()
}

fn show_metrics_strip(
    ui: &mut Ui,
    breakdown: &DepthBreakdown,
    decimals: u8,
    paused: bool,
    tier: DepthTier,
) {
    let m = &breakdown.metrics;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, METRICS_HEIGHT), Sense::hover());
    let painter = ui.painter_at(rect);

    let mid_str = m
        .mid_price
        .map(|v| format_f64_price(v, decimals))
        .unwrap_or_else(|| "—".to_owned());
    let spr_str = match (m.spread, m.spread_bps) {
        (Some(s), Some(bps)) => format!("{} ({bps:.1} bps)", format_f64_price(s, decimals)),
        (Some(s), None) => format_f64_price(s, decimals),
        _ => "—".to_owned(),
    };

    let top_y = rect.top() + 12.0;
    let top_text = if tier == DepthTier::Small {
        tr!(
            "Mid {mid} · Spr {spread}",
            mid = mid_str,
            spread = spr_str
        )
    } else {
        let bid_s = m
            .best_bid
            .map(|p| format_price(p, decimals))
            .unwrap_or_else(|| "—".to_owned());
        let ask_s = m
            .best_ask
            .map(|p| format_price(p, decimals))
            .unwrap_or_else(|| "—".to_owned());
        tr!(
            "Bid {bid} · Mid {mid} · Ask {ask} · Spr {spread}",
            bid = bid_s,
            mid = mid_str,
            ask = ask_s,
            spread = spr_str
        )
    };
    let top_galley = kit::galley(
        ui,
        &top_text,
        size::CAPTION,
        MEDIUM,
        if paused {
            theme::text_secondary()
        } else {
            theme::text_primary()
        },
        (rect.width() - 2.0 * PAD).max(40.0),
    );
    painter.galley(
        pos2(rect.left() + PAD, top_y - top_galley.size().y / 2.0),
        top_galley,
        Color32::PLACEHOLDER,
    );

    // Imbalance bar & labels (`Bid 58% · Ask 42%`)
    let bar_y = rect.bottom() - 12.0;
    let bid_lbl = tr!("Bid {pct}%", pct = format!("{:.0}", m.bid_imbalance_pct));
    let ask_lbl = tr!("Ask {pct}%", pct = format!("{:.0}", m.ask_imbalance_pct));
    let bid_g = kit::galley(ui, &bid_lbl, size::CAPTION, MEDIUM, theme::up(), f32::INFINITY);
    let ask_g = kit::galley(ui, &ask_lbl, size::CAPTION, MEDIUM, theme::down(), f32::INFINITY);
    painter.galley(
        pos2(rect.left() + PAD, bar_y - bid_g.size().y / 2.0),
        bid_g.clone(),
        Color32::PLACEHOLDER,
    );
    painter.galley(
        pos2(rect.right() - PAD - ask_g.size().x, bar_y - ask_g.size().y / 2.0),
        ask_g.clone(),
        Color32::PLACEHOLDER,
    );

    let bar_left = rect.left() + PAD + bid_g.size().x + 8.0;
    let bar_right = rect.right() - PAD - ask_g.size().x - 8.0;
    if bar_right > bar_left + 16.0 {
        let bar_rect = Rect::from_min_max(
            pos2(bar_left, bar_y - 2.5),
            pos2(bar_right, bar_y + 2.5),
        );
        let frac = if m.has_liquidity {
            (m.bid_imbalance_pct / 100.0).clamp(0.0, 1.0) as f32
        } else {
            0.5
        };
        let split_x = bar_rect.left() + bar_rect.width() * frac;
        let bid_bar = Rect::from_min_max(bar_rect.min, pos2(split_x, bar_rect.max.y));
        let ask_bar = Rect::from_min_max(pos2(split_x, bar_rect.min.y), bar_rect.max);
        let alpha = if paused { 0.45 } else { 0.72 };
        painter.rect_filled(bid_bar, CornerRadius::same(2), theme::with_alpha(theme::up(), alpha));
        painter.rect_filled(ask_bar, CornerRadius::same(2), theme::with_alpha(theme::down(), alpha));
    }
}

fn show_cumulative_chart(
    ui: &mut Ui,
    breakdown: &DepthBreakdown,
    decimals: u8,
    quote: Option<&str>,
) {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, CHART_HEIGHT), Sense::hover());
    let painter = ui.painter_at(rect);
    let inner = rect.shrink2(vec2(PAD, 6.0));
    if inner.width() < 40.0 || inner.height() < 20.0 {
        return;
    }

    let max_cum = breakdown.max_row_cum;
    if max_cum <= 0.0 || !max_cum.is_finite() {
        return;
    }

    let mid_x = inner.center().x;
    let half_w = inner.width() * 0.5 - 2.0;

    // Subtle horizontal mid-grid hairline
    painter.hline(
        inner.x_range(),
        inner.center().y,
        Stroke::new(1.0, theme::with_alpha(theme::separator(), 0.5)),
    );
    painter.vline(mid_x, inner.y_range(), Stroke::new(1.0, theme::separator()));

    // Paint Bids step curve (right-to-left from mid_x toward inner.left())
    paint_side_step_curve(
        &painter,
        &breakdown.bids,
        max_cum,
        inner,
        mid_x,
        -half_w,
        theme::up(),
    );
    // Paint Asks step curve (left-to-right from mid_x toward inner.right())
    paint_side_step_curve(
        &painter,
        &breakdown.asks,
        max_cum,
        inner,
        mid_x,
        half_w,
        theme::down(),
    );

    // Interactive hover tooltip
    if let Some(pointer) = response.hover_pos()
        && inner.contains(pointer)
    {
        let on_bid = pointer.x <= mid_x;
        let side = if on_bid { &breakdown.bids } else { &breakdown.asks };
        if !side.is_empty() {
            let frac = ((pointer.x - mid_x).abs() / half_w.max(1.0)).clamp(0.0, 1.0);
            let idx = ((frac * (side.len() - 1) as f32).round() as usize).min(side.len() - 1);
            let pt = side[idx];
            painter.vline(
                pointer.x,
                inner.y_range(),
                Stroke::new(1.0, theme::text_tertiary()),
            );
            let tip = tr!(
                "{price} · Size {size} · Cum {cum} ({worth})",
                price = format_price(pt.price, decimals),
                size = size_text(pt.size),
                cum = size_text(pt.cumulative),
                worth = money(pt.cumulative_notional, quote)
            );
            response.on_hover_text(tip);
        }
    }
}

fn paint_side_step_curve(
    painter: &egui::Painter,
    points: &[DepthCurvePoint],
    max_cum: f64,
    inner: Rect,
    origin_x: f32,
    span_x: f32,
    color: Color32,
) {
    if points.is_empty() {
        return;
    }
    let n = points.len().max(1);
    let mut line_pts: Vec<Pos2> = Vec::with_capacity(n * 2);
    for (i, pt) in points.iter().enumerate() {
        let t0 = i as f32 / n as f32;
        let t1 = (i + 1) as f32 / n as f32;
        let y = inner.bottom() - ((pt.cumulative / max_cum).clamp(0.0, 1.0) as f32) * inner.height();
        let x0 = origin_x + span_x * t0;
        let x1 = origin_x + span_x * t1;
        line_pts.push(pos2(x0, y));
        line_pts.push(pos2(x1, y));

        let bar = Rect::from_min_max(
            pos2(x0.min(x1), y),
            pos2(x0.max(x1), inner.bottom()),
        );
        painter.rect_filled(bar, 0.0, theme::with_alpha(color, 0.14));
    }
    if line_pts.len() >= 2 {
        painter.add(Shape::line(
            line_pts,
            Stroke::new(1.25, theme::with_alpha(color, 0.85)),
        ));
    }
}

struct LadderCols {
    cum_bid: Option<(f32, f32)>,
    bid: (f32, f32),
    price: (f32, f32),
    ask: (f32, f32),
    cum_ask: Option<(f32, f32)>,
    traded: Option<(f32, f32)>,
}

impl LadderCols {
    fn new(area: Rect, price_w: f32, tier: DepthTier) -> Self {
        let inner = area.shrink2(vec2(PAD, 0.0));
        let rest = (inner.width() - price_w).max(0.0);
        let mut x = inner.left();
        let mut take = |w: f32| {
            let r = (x, x + w);
            x += w;
            r
        };
        match tier {
            DepthTier::Small => {
                let side = rest * 0.5;
                Self {
                    cum_bid: None,
                    bid: take(side),
                    price: take(price_w),
                    ask: take(rest - side),
                    cum_ask: None,
                    traded: None,
                }
            }
            DepthTier::Medium => {
                let cum = rest * 0.22;
                let side = rest * 0.28;
                Self {
                    cum_bid: Some(take(cum)),
                    bid: take(side),
                    price: take(price_w),
                    ask: take(side),
                    cum_ask: Some(take((rest - cum - 2.0 * side).max(0.0))),
                    traded: None,
                }
            }
            DepthTier::Large => {
                let cum = rest * 0.18;
                let side = rest * 0.24;
                let traded = (rest - 2.0 * (cum + side)).max(0.0);
                Self {
                    cum_bid: Some(take(cum)),
                    bid: take(side),
                    price: take(price_w),
                    ask: take(side),
                    cum_ask: Some(take(cum)),
                    traded: Some(take(traded)),
                }
            }
        }
    }
}

fn paint_ladder_header(
    ui: &Ui,
    painter: &egui::Painter,
    area: Rect,
    cols: &LadderCols,
    tier: DepthTier,
) {
    let color = theme::text_tertiary();
    let y = area.top() + HEADER_HEIGHT / 2.0;
    let put = |text: &str, x: f32, align: Align2, room: f32| {
        let g = kit::galley_fitted(ui, text, size::CAPTION, REGULAR, color, room.max(20.0));
        let left = match align {
            Align2::RIGHT_CENTER => x - g.size().x,
            Align2::CENTER_CENTER => x - g.size().x * 0.5,
            _ => x,
        };
        painter.galley(pos2(left, y - g.size().y * 0.5), g, Color32::PLACEHOLDER);
    };
    if let Some(c) = cols.cum_bid {
        put(tr!("Cum"), c.1 - 6.0, Align2::RIGHT_CENTER, c.1 - c.0 - 4.0);
    }
    put(
        tr!("Bid"),
        cols.bid.1 - 6.0,
        Align2::RIGHT_CENTER,
        cols.bid.1 - cols.bid.0 - 6.0,
    );
    put(
        tr!("Price"),
        (cols.price.0 + cols.price.1) * 0.5,
        Align2::CENTER_CENTER,
        cols.price.1 - cols.price.0,
    );
    put(
        tr_c!("order book", "Ask"),
        cols.ask.0 + 6.0,
        Align2::LEFT_CENTER,
        cols.ask.1 - cols.ask.0 - 6.0,
    );
    if let Some(c) = cols.cum_ask {
        put(tr!("Cum"), c.0 + 6.0, Align2::LEFT_CENTER, c.1 - c.0 - 4.0);
    }
    if tier == DepthTier::Large
        && let Some(t) = cols.traded
    {
        put(
            tr!("Traded"),
            t.1 - 4.0,
            Align2::RIGHT_CENTER,
            t.1 - t.0 - 4.0,
        );
    }
    painter.hline(
        area.x_range(),
        area.top() + HEADER_HEIGHT - 0.5,
        Stroke::new(1.0, theme::separator()),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_ladder_row(
    ui: &Ui,
    painter: &egui::Painter,
    rect: Rect,
    cols: &LadderCols,
    tier: DepthTier,
    row: &Row,
    cum_bid: f64,
    cum_ask: f64,
    max_cum: f64,
    max_size: f64,
    max_traded: f64,
    decimals: u8,
    quote: Option<&str>,
    last_trade_color: Option<Color32>,
) {
    let response = ui.interact(
        rect,
        ui.scope_id().with(("depth-grid-row", row.price.units())),
        Sense::hover(),
    );
    if response.hovered() {
        painter.rect_filled(rect, 0.0, kit::primary(0.05));
    }

    // Cumulative subtle depth bar across Cum + Side columns
    if cum_bid > 0.0 && max_cum > 0.0 {
        let left_bound = cols.cum_bid.map_or(cols.bid.0, |c| c.0);
        let span = (cols.bid.1 - left_bound).max(0.0);
        let w = span * ((cum_bid / max_cum).clamp(0.0, 1.0) as f32);
        painter.rect_filled(
            Rect::from_min_max(pos2(cols.bid.1 - w, rect.top() + 1.0), pos2(cols.bid.1, rect.bottom() - 1.0)),
            0.0,
            theme::with_alpha(theme::up(), 0.09),
        );
    }
    if cum_ask > 0.0 && max_cum > 0.0 {
        let right_bound = cols.cum_ask.map_or(cols.ask.1, |c| c.1);
        let span = (right_bound - cols.ask.0).max(0.0);
        let w = span * ((cum_ask / max_cum).clamp(0.0, 1.0) as f32);
        painter.rect_filled(
            Rect::from_min_max(pos2(cols.ask.0, rect.top() + 1.0), pos2(cols.ask.0 + w, rect.bottom() - 1.0)),
            0.0,
            theme::with_alpha(theme::down(), 0.09),
        );
    }

    // Level size bar inside Bid / Ask cell
    if row.bid > 0.0 && max_size > 0.0 {
        let span = (cols.bid.1 - cols.bid.0).max(0.0);
        let w = span * ((row.bid / max_size).clamp(0.0, 1.0) as f32);
        painter.rect_filled(
            Rect::from_min_max(pos2(cols.bid.1 - w, rect.top() + 2.0), pos2(cols.bid.1, rect.bottom() - 2.0)),
            0.0,
            theme::with_alpha(theme::up(), 0.22),
        );
    }
    if row.ask > 0.0 && max_size > 0.0 {
        let span = (cols.ask.1 - cols.ask.0).max(0.0);
        let w = span * ((row.ask / max_size).clamp(0.0, 1.0) as f32);
        painter.rect_filled(
            Rect::from_min_max(pos2(cols.ask.0, rect.top() + 2.0), pos2(cols.ask.0 + w, rect.bottom() - 2.0)),
            0.0,
            theme::with_alpha(theme::down(), 0.22),
        );
    }

    let y = rect.center().y;
    let put = |text: &str, x: f32, align: Align2, color: Color32, weight: f32| {
        let g = kit::galley(ui, text, FONT, weight, color, f32::INFINITY);
        let left = match align {
            Align2::RIGHT_CENTER => x - g.size().x,
            Align2::CENTER_CENTER => x - g.size().x * 0.5,
            _ => x,
        };
        painter.galley(pos2(left, y - g.size().y * 0.5), g, Color32::PLACEHOLDER);
    };

    if let Some(c) = cols.cum_bid
        && cum_bid > 0.0
    {
        put(
            &size_text(cum_bid),
            c.1 - 6.0,
            Align2::RIGHT_CENTER,
            theme::text_tertiary(),
            REGULAR,
        );
    }
    if row.bid > 0.0 {
        put(
            &size_text(row.bid),
            cols.bid.1 - 6.0,
            Align2::RIGHT_CENTER,
            theme::up(),
            MEDIUM,
        );
    }

    // Price cell
    let px_str = format_price(row.price, decimals);
    let px_color = if row.bid > 0.0 {
        theme::text_primary()
    } else if row.ask > 0.0 {
        theme::text_primary()
    } else {
        theme::text_tertiary()
    };
    put(
        &px_str,
        (cols.price.0 + cols.price.1) * 0.5,
        Align2::CENTER_CENTER,
        px_color,
        if last_trade_color.is_some() { SEMIBOLD } else { REGULAR },
    );

    if let Some(c) = last_trade_color {
        let px_rect = Rect::from_x_y_ranges(cols.price.0..=cols.price.1, rect.y_range()).shrink(1.0);
        painter.rect_stroke(px_rect, 2.0, Stroke::new(1.0, c), StrokeKind::Inside);
    }

    if row.ask > 0.0 {
        put(
            &size_text(row.ask),
            cols.ask.0 + 6.0,
            Align2::LEFT_CENTER,
            theme::down(),
            MEDIUM,
        );
    }
    if let Some(c) = cols.cum_ask
        && cum_ask > 0.0
    {
        put(
            &size_text(cum_ask),
            c.0 + 6.0,
            Align2::LEFT_CENTER,
            theme::text_tertiary(),
            REGULAR,
        );
    }

    // Traded volume split bar in Tier L
    if tier == DepthTier::Large
        && let Some(t) = cols.traded
    {
        let total = row.bought + row.sold;
        if total > 0.0 && max_traded > 0.0 {
            let span = (t.1 - t.0 - 4.0).max(0.0);
            let w = span * ((total / max_traded).clamp(0.0, 1.0) as f32);
            let buy_w = w * ((row.bought / total).clamp(0.0, 1.0) as f32);
            let sell_w = w - buy_w;
            let bar_right = t.1 - 2.0;
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(bar_right - w, rect.top() + 3.0),
                    pos2(bar_right - sell_w, rect.bottom() - 3.0),
                ),
                0.0,
                theme::with_alpha(theme::up(), 0.25),
            );
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(bar_right - sell_w, rect.top() + 3.0),
                    pos2(bar_right, rect.bottom() - 3.0),
                ),
                0.0,
                theme::with_alpha(theme::down(), 0.25),
            );
            put(
                &size_text(total),
                bar_right - 2.0,
                Align2::RIGHT_CENTER,
                theme::text_secondary(),
                REGULAR,
            );
        }
    }

    if response.hovered() && (row.bid > 0.0 || row.ask > 0.0) {
        let px = row.price.as_f64();
        let (size, cum) = if row.bid > 0.0 {
            (row.bid, cum_bid)
        } else {
            (row.ask, cum_ask)
        };
        let tip = tr!(
            "{price} · Size {size} ({worth}) · Cum {cum}",
            price = px_str,
            size = size_text(size),
            worth = money(size * px, quote),
            cum = size_text(cum)
        );
        accessibility::label_as(response, egui::Role::Label, tip.clone()).on_hover_text(tip);
    }
}

fn draw_spread_row(painter: &egui::Painter, rect: Rect, ladder: &Ladder, tick: Price) {
    painter.rect_filled(rect, 0.0, theme::with_alpha(theme::separator(), 0.35));
    let label = match ladder.spread() {
        Some(spr) => tr!(
            "Spread {spread}",
            spread = format_price(spr, tick.decimals().max(ladder.group.decimals()))
        ),
        None => tr!("Spread").to_owned(),
    };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(size::CAPTION),
        theme::text_secondary(),
    );
}

#[derive(Clone, Copy)]
enum LadderLine {
    Row(usize),
    Spread,
}

fn build_lines(ladder: &Ladder, capacity: usize) -> Vec<LadderLine> {
    let spread_above = ladder.best_bid_row().filter(|&row| row > 0);
    let mut lines = Vec::with_capacity(ladder.rows.len() + 1);
    for index in 0..ladder.rows.len() {
        if spread_above == Some(index) {
            lines.push(LadderLine::Spread);
        }
        lines.push(LadderLine::Row(index));
    }
    lines.truncate(capacity);
    lines
}

fn taker_color(taker: Taker) -> Color32 {
    match taker {
        Taker::Buy => theme::up(),
        Taker::Sell => theme::down(),
    }
}

pub(crate) fn format_price(price: Price, decimals: u8) -> String {
    format_f64_price(price.as_f64(), decimals)
}

fn format_f64_price(value: f64, decimals: u8) -> String {
    PriceFormat {
        decimals: Some(decimals),
        small: SmallPrices::Decimals,
        in_units: false,
    }
    .format(value)
}

pub(crate) fn size_text(size: f64) -> String {
    let size = size.abs();
    if !size.is_finite() {
        return "—".to_owned();
    }
    if size >= 1_000_000_000.0 {
        format!("{:.1}B", size / 1_000_000_000.0)
    } else if size >= 100_000_000.0 {
        format!("{:.0}M", size / 1_000_000.0)
    } else if size >= 1_000_000.0 {
        format!("{:.1}M", size / 1_000_000.0)
    } else if size >= 10_000.0 {
        format!("{:.0}K", size / 1_000.0)
    } else if size >= 1_000.0 {
        format!("{:.1}K", size / 1_000.0)
    } else if size >= 100.0 {
        format!("{size:.0}")
    } else if size >= 10.0 {
        format!("{size:.1}")
    } else if size >= 1.0 {
        format!("{size:.2}")
    } else if size >= 0.001 {
        format!("{size:.3}")
    } else if size > 0.0 {
        "<0.001".to_owned()
    } else {
        "0".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ladder_columns_stay_within_panel_bounds_across_all_widths() {
        for width in [320.0, 420.0, 500.0, 640.0, 780.0, 920.0] {
            let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 400.0));
            let tier = DepthTier::of(width);
            let cols = LadderCols::new(area, 72.0, tier);
            let right_limit = area.right() - PAD + 0.05;
            let left_limit = area.left() + PAD - 0.05;

            let rightmost = cols
                .traded
                .or(cols.cum_ask)
                .unwrap_or(cols.ask)
                .1;
            let leftmost = cols.cum_bid.unwrap_or(cols.bid).0;
            assert!(
                leftmost >= left_limit,
                "width {width} ({tier:?}): leftmost {leftmost} < {left_limit}"
            );
            assert!(
                rightmost <= right_limit,
                "width {width} ({tier:?}): rightmost {rightmost} > {right_limit}"
            );
            assert!(cols.bid.1 <= cols.price.0 + 0.01);
            assert!(cols.price.1 <= cols.ask.0 + 0.01);
        }
    }
}
