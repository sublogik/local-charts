//! Width-adaptive, strictly read-only Time & Sales (Live Tape / Taker Flow) grid panel view
//! (`PanelKind::TimeAndSales`).
//!
//! Reuses the shared `DepthHost` trade stream (zero duplicate sockets!), provides notional size
//! filtering (`All | >=$10K | >=$50K | >=$250K | Custom` via `kit::fitted_menu` & `kit::TextEdit`),
//! Pause toggle that stops live stream demand, cumulative delta / buy-sell volume ratio bar, and
//! Tier S (`Time | Price | Size`) -> Tier L (`Time | Price | Size | Notional | Side`) columns.

use crate::format::in_currency;
use crate::host::depth::DepthTapeSnapshot;
use crate::i18n::{tr, tr_c, tr_n};
use crate::model::labels;
use crate::model::panel::depth::DepthFeedTarget;
use crate::model::panel::tape::{MinNotional, TapeRow, TapeSettings, TapeStats, summarize_tape};
use crate::ui::accessibility;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, Tone, size};
use crate::ui::market_flow::money;
use crate::ui::panel::depth::{format_price, size_text};
use crate::ui::theme;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Rect, RectAlign, Sense, Stroke,
    Ui, pos2, vec2,
};
use local_charts_market_core::depth::{DepthMarket, Link, Price};
use local_charts_market_core::taker_flow::Taker;

const TOOLBAR_HEIGHT: f32 = 34.0;
const DELTA_HEIGHT: f32 = 42.0;
const HEADER_HEIGHT: f32 = 22.0;
const ROW_HEIGHT: f32 = 21.0;
const PAD: f32 = 10.0;
const FONT: f32 = 12.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TapeTier {
    /// `< 420 pt`: compact `Time | Price | Size` (320px 1/12 slot).
    Small,
    /// `>= 420 pt`: full `Time | Price | Size | Notional | Side`.
    Wide,
}

impl TapeTier {
    pub fn of(width: f32) -> Self {
        if width < 420.0 {
            Self::Small
        } else {
            Self::Wide
        }
    }
}

/// Interactive view state for one `PanelKind::TimeAndSales` grid slot.
#[derive(Clone, Debug, Default)]
pub struct TapeView {
    pub settings: TapeSettings,
    custom_input: String,
    custom_open: bool,
    custom_error: bool,
}

impl TapeView {
    pub fn with_settings(settings: TapeSettings) -> Self {
        let custom_input = match settings.min_notional {
            MinNotional::Custom(v) if v.is_finite() && v > 0.0 => format!("{v:.0}"),
            _ => String::new(),
        };
        Self {
            settings,
            custom_input,
            custom_open: false,
            custom_error: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TapeEvent {
    SettingsChanged,
}

impl TapeView {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        target: &DepthFeedTarget,
        snapshot: Option<&DepthTapeSnapshot>,
    ) -> Option<TapeEvent> {
        let mut changed = false;
        let tier = TapeTier::of(ui.available_width());

        match target {
            DepthFeedTarget::NoMarket => {
                kit::empty_state(
                    ui,
                    ui.available_rect_before_wrap(),
                    Icon::Waveform,
                    tr!("No linked market"),
                    tr!("Link this panel to a chart to follow its live trade tape."),
                );
                return None;
            }
            DepthFeedTarget::Unsupported { source, symbol } => {
                let title = tr!("No live tape for {symbol}", symbol = symbol);
                let detail = tr!(
                    "{source} does not publish a live trade stream. Switch the linked chart to Binance, Bybit, or Bitvavo to follow live prints.",
                    source = source.display_name()
                );
                kit::empty_state(
                    ui,
                    ui.available_rect_before_wrap(),
                    Icon::Waveform,
                    &title,
                    &detail,
                );
                return None;
            }
            DepthFeedTarget::Supported(market) => {
                changed |= self.show_toolbar(ui, market, tier);
                if self.custom_open {
                    kit::panel_divider(ui);
                    changed |= self.show_custom_filter_row(ui, market.quote.as_deref());
                }
                kit::panel_divider(ui);

                let Some(snap) = snapshot else {
                    if self.settings.paused {
                        if show_paused_empty(ui, market) {
                            self.settings.paused = false;
                            changed = true;
                        }
                    } else {
                        show_connecting(ui, market);
                    }
                    return changed.then_some(TapeEvent::SettingsChanged);
                };

                match snap.link {
                    Link::Connecting if snap.tape.trades.is_empty() => {
                        show_connecting(ui, market);
                        return changed.then_some(TapeEvent::SettingsChanged);
                    }
                    Link::Reconnecting if snap.tape.trades.is_empty() => {
                        let title = tr!(
                            "Reconnecting to {exchange}",
                            exchange = market.venue.exchange.name()
                        );
                        kit::empty_state(
                            ui,
                            ui.available_rect_before_wrap(),
                            Icon::Waveform,
                            &title,
                            tr!("The trade tape resumes automatically once reconnected."),
                        );
                        return changed.then_some(TapeEvent::SettingsChanged);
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
                            Icon::Waveform,
                            tr!("No live tape"),
                            &detail,
                        );
                        return changed.then_some(TapeEvent::SettingsChanged);
                    }
                    _ => {}
                }

                let (rows, stats) = summarize_tape(&snap.tape.trades, self.settings.min_notional);
                show_delta_header(
                    ui,
                    &stats,
                    market.quote.as_deref(),
                    self.settings.paused,
                    tier,
                );
                kit::panel_divider(ui);

                if snap.tape.trades.is_empty() {
                    kit::empty_state(
                        ui,
                        ui.available_rect_before_wrap(),
                        Icon::Waveform,
                        tr!("Waiting for trades"),
                        tr!("Live prints appear here as soon as they execute."),
                    );
                    return changed.then_some(TapeEvent::SettingsChanged);
                }

                if rows.is_empty() {
                    let area = ui.available_rect_before_wrap();
                    kit::empty_state(
                        ui,
                        area,
                        Icon::Filter,
                        tr!("No prints match filter"),
                        tr!("Lower the minimum notional threshold to show smaller trades."),
                    );
                    let btn_label = tr!("Show all prints");
                    let btn_w = kit::push_button_width(ui, None, btn_label);
                    let btn_rect = Rect::from_center_size(
                        pos2(area.center().x, (area.center().y + 68.0).min(area.bottom() - 18.0)),
                        vec2(btn_w, 24.0),
                    );
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(btn_rect));
                    if kit::push_button(&mut child, None, btn_label, true).clicked() {
                        self.settings.min_notional = MinNotional::All;
                        self.custom_open = false;
                        changed = true;
                    }
                    return changed.then_some(TapeEvent::SettingsChanged);
                }

                show_tape_table(ui, snap.tick, &rows, market.quote.as_deref(), tier);
            }
        }

        changed.then_some(TapeEvent::SettingsChanged)
    }

    fn show_toolbar(&mut self, ui: &mut Ui, market: &DepthMarket, tier: TapeTier) -> bool {
        let mut changed = false;
        let width = ui.available_width();
        let quote = market.quote.as_deref();

        ui.allocate_ui_with_layout(
            vec2(width, TOOLBAR_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(PAD);

                ui.label(kit::text(
                    &market.symbol,
                    size::BODY,
                    SEMIBOLD,
                    theme::text_primary(),
                ));
                if tier == TapeTier::Wide {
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
                    let (icon, tip) = if self.settings.paused {
                        (Icon::PlayFill, tr!("Resume live tape"))
                    } else {
                        (Icon::PauseFill, tr!("Pause live tape"))
                    };
                    let color = if self.settings.paused {
                        kit::ORANGE
                    } else {
                        theme::text_secondary()
                    };
                    if icons::button(ui, icon, 24.0, color, tip).clicked() {
                        self.settings.paused = !self.settings.paused;
                        changed = true;
                    }

                    // Min notional size filter via kit::fitted_menu
                    let current = min_notional_label(self.settings.min_notional, quote);
                    let btn = kit::sheet_button(ui, &current, false, true);
                    let preset_labels: Vec<String> = MinNotional::PRESETS
                        .iter()
                        .map(|&m| min_notional_label(m, quote))
                        .collect();
                    let custom_lbl = tr!("Custom min notional…").to_owned();
                    let mut all_refs: Vec<&str> =
                        preset_labels.iter().map(String::as_str).collect();
                    all_refs.push(&custom_lbl);

                    kit::fitted_menu(ui, &btn, RectAlign::BOTTOM_END, &all_refs, |ui| {
                        for (i, &preset) in MinNotional::PRESETS.iter().enumerate() {
                            let active = self.settings.min_notional == preset;
                            if kit::menu_row(
                                ui,
                                kit::MenuRow {
                                    checked: active,
                                    ..kit::MenuRow::new(&preset_labels[i])
                                },
                            )
                            .clicked()
                            {
                                self.settings.min_notional = preset;
                                self.custom_open = false;
                                self.custom_error = false;
                                changed = true;
                                ui.close();
                            }
                        }
                        kit::menu_separator(ui);
                        let custom_active = matches!(self.settings.min_notional, MinNotional::Custom(_));
                        if kit::menu_row(
                            ui,
                            kit::MenuRow {
                                checked: custom_active,
                                ..kit::MenuRow::new(&custom_lbl)
                            },
                        )
                        .clicked()
                        {
                            self.custom_open = !self.custom_open;
                            ui.close();
                        }
                    });
                });
            },
        );
        changed
    }

    fn show_custom_filter_row(&mut self, ui: &mut Ui, quote: Option<&str>) -> bool {
        let mut changed = false;
        let width = ui.available_width();
        ui.allocate_ui_with_layout(
            vec2(width, 32.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(PAD);
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(kit::text(
                    tr!("Min notional"),
                    size::CAPTION,
                    MEDIUM,
                    theme::text_secondary(),
                ));
                let hint = in_currency("25K", quote);
                let field_w = (ui.available_width() - 96.0).clamp(64.0, 140.0);
                let resp = ui.add_sized(
                    vec2(field_w, 22.0),
                    kit::TextEdit::singleline(&mut self.custom_input).hint_text(&hint),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if kit::sheet_button(ui, tr!("Apply"), false, true).clicked() || enter {
                    if let Some(parsed) = MinNotional::parse_custom(&self.custom_input) {
                        self.settings.min_notional = parsed;
                        self.custom_error = false;
                        self.custom_open = false;
                        changed = true;
                    } else {
                        self.custom_error = true;
                    }
                }
                if self.custom_error {
                    ui.label(kit::text(
                        tr!("Invalid"),
                        size::CAPTION,
                        MEDIUM,
                        kit::RED,
                    ));
                }
            },
        );
        changed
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
        "Live trade streaming is paused for {symbol}. Resume to reconnect.",
        symbol = market.symbol
    );
    kit::empty_state(ui, area, Icon::PauseFill, tr!("Tape paused"), &detail);
    let label = tr!("Resume live tape");
    let width = kit::push_button_width(ui, Some(Icon::PlayFill), label);
    let rect = Rect::from_center_size(
        pos2(area.center().x, (area.center().y + 72.0).min(area.bottom() - 18.0)),
        vec2(width, 24.0),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    kit::push_button(&mut child, Some(Icon::PlayFill), label, true).clicked()
}

fn show_delta_header(
    ui: &mut Ui,
    stats: &TapeStats,
    quote: Option<&str>,
    paused: bool,
    tier: TapeTier,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, DELTA_HEIGHT), Sense::hover());
    let painter = ui.painter_at(rect);

    let delta = stats.cumulative_delta_notional;
    let delta_sign = if delta > 0.0 {
        "+"
    } else if delta < 0.0 {
        "-"
    } else {
        ""
    };
    let delta_val = format!("{delta_sign}{}", money(delta, quote));
    let delta_color = if delta > 0.0 {
        theme::up()
    } else if delta < 0.0 {
        theme::down()
    } else {
        theme::text_secondary()
    };

    let top_y = rect.top() + 12.0;
    let delta_label = tr!("Cum. delta {value}", value = delta_val);
    let delta_g = kit::galley(ui, &delta_label, size::CAPTION, SEMIBOLD, delta_color, f32::INFINITY);
    painter.galley(
        pos2(rect.left() + PAD, top_y - delta_g.size().y * 0.5),
        delta_g,
        Color32::PLACEHOLDER,
    );

    let count_str = if stats.filtered_trades == stats.total_trades {
        tr_n!(stats.total_trades, "{count} print", "{count} prints")
    } else {
        tr!(
            "{shown}/{total} prints",
            shown = stats.filtered_trades,
            total = stats.total_trades
        )
    };
    let count_g = kit::galley(
        ui,
        &count_str,
        size::CAPTION,
        REGULAR,
        theme::text_tertiary(),
        f32::INFINITY,
    );
    painter.galley(
        pos2(rect.right() - PAD - count_g.size().x, top_y - count_g.size().y * 0.5),
        count_g,
        Color32::PLACEHOLDER,
    );

    // Buy / Sell volume ratio bar
    let bar_y = rect.bottom() - 12.0;
    let buy_lbl = if tier == TapeTier::Small {
        tr!("B {pct}%", pct = format!("{:.0}", stats.buy_ratio_pct))
    } else {
        tr!("Buy {pct}%", pct = format!("{:.0}", stats.buy_ratio_pct))
    };
    let sell_lbl = if tier == TapeTier::Small {
        tr!("S {pct}%", pct = format!("{:.0}", stats.sell_ratio_pct))
    } else {
        tr!("Sell {pct}%", pct = format!("{:.0}", stats.sell_ratio_pct))
    };
    let buy_g = kit::galley(ui, &buy_lbl, size::CAPTION, MEDIUM, theme::up(), f32::INFINITY);
    let sell_g = kit::galley(ui, &sell_lbl, size::CAPTION, MEDIUM, theme::down(), f32::INFINITY);
    painter.galley(
        pos2(rect.left() + PAD, bar_y - buy_g.size().y * 0.5),
        buy_g.clone(),
        Color32::PLACEHOLDER,
    );
    painter.galley(
        pos2(rect.right() - PAD - sell_g.size().x, bar_y - sell_g.size().y * 0.5),
        sell_g.clone(),
        Color32::PLACEHOLDER,
    );

    let bar_left = rect.left() + PAD + buy_g.size().x + 8.0;
    let bar_right = rect.right() - PAD - sell_g.size().x - 8.0;
    if bar_right > bar_left + 16.0 {
        let bar_rect = Rect::from_min_max(pos2(bar_left, bar_y - 2.5), pos2(bar_right, bar_y + 2.5));
        let frac = if stats.has_volume {
            (stats.buy_ratio_pct / 100.0).clamp(0.0, 1.0) as f32
        } else {
            0.5
        };
        let split_x = bar_rect.left() + bar_rect.width() * frac;
        let alpha = if paused { 0.45 } else { 0.72 };
        painter.rect_filled(
            Rect::from_min_max(bar_rect.min, pos2(split_x, bar_rect.max.y)),
            CornerRadius::same(2),
            theme::with_alpha(theme::up(), alpha),
        );
        painter.rect_filled(
            Rect::from_min_max(pos2(split_x, bar_rect.min.y), bar_rect.max),
            CornerRadius::same(2),
            theme::with_alpha(theme::down(), alpha),
        );
    }
}

struct TapeCols {
    time: (f32, f32),
    price: (f32, f32),
    size: (f32, f32),
    notional: Option<(f32, f32)>,
    side: Option<(f32, f32)>,
}

impl TapeCols {
    fn new(width: f32, tier: TapeTier) -> Self {
        let inner_w = (width - 2.0 * PAD).max(120.0);
        let mut x = PAD;
        let mut take = |w: f32| {
            let r = (x, x + w);
            x += w;
            r
        };
        match tier {
            TapeTier::Small => {
                let time_w = 62.0_f32.min(inner_w * 0.28);
                let size_w = (inner_w - time_w) * 0.44;
                let price_w = (inner_w - time_w - size_w).max(50.0);
                Self {
                    time: take(time_w),
                    price: take(price_w),
                    size: take(size_w),
                    notional: None,
                    side: None,
                }
            }
            TapeTier::Wide => {
                let time_w = 68.0;
                let side_w = 48.0;
                let rest = (inner_w - time_w - side_w).max(120.0);
                let price_w = rest * 0.36;
                let size_w = rest * 0.30;
                let notional_w = (rest - price_w - size_w).max(60.0);
                Self {
                    time: take(time_w),
                    price: take(price_w),
                    size: take(size_w),
                    notional: Some(take(notional_w)),
                    side: Some(take(side_w)),
                }
            }
        }
    }
}

fn show_tape_table(
    ui: &mut Ui,
    tick: Price,
    rows: &[TapeRow],
    quote: Option<&str>,
    tier: TapeTier,
) {
    let width = ui.available_width();
    let cols = TapeCols::new(width, tier);
    paint_tape_header(ui, width, &cols);

    let decimals = tick.decimals();
    egui::ScrollArea::vertical()
        .id_salt("time-and-sales-tape")
        .auto_shrink([false, false])
        .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for i in range {
                draw_tape_row(ui, &rows[i], decimals, quote, &cols);
            }
        });
}

fn paint_tape_header(ui: &mut Ui, width: f32, cols: &TapeCols) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEADER_HEIGHT), Sense::hover());
    let painter = ui.painter();
    let color = theme::text_tertiary();
    let y = rect.center().y;
    let put = |text: &str, x: f32, align: Align2| {
        painter.text(pos2(rect.left() + x, y), align, text, FontId::proportional(size::CAPTION), color);
    };
    put(tr!("Time"), cols.time.0, Align2::LEFT_CENTER);
    put(tr!("Price"), cols.price.1 - 6.0, Align2::RIGHT_CENTER);
    put(tr!("Size"), cols.size.1 - 6.0, Align2::RIGHT_CENTER);
    if let Some(n) = cols.notional {
        put(tr!("Notional"), n.1 - 6.0, Align2::RIGHT_CENTER);
    }
    if let Some(s) = cols.side {
        put(tr!("Side"), s.1, Align2::RIGHT_CENTER);
    }
    painter.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, theme::separator()),
    );
}

fn draw_tape_row(
    ui: &mut Ui,
    row: &TapeRow,
    decimals: u8,
    quote: Option<&str>,
    cols: &TapeCols,
) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let taker_col = match row.taker {
        Taker::Buy => theme::up(),
        Taker::Sell => theme::down(),
    };
    if row.is_block {
        ui.painter()
            .rect_filled(rect, 0.0, theme::with_alpha(taker_col, 0.13));
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 0.0, kit::primary(0.05));
    }

    let weight = if row.is_block { SEMIBOLD } else { REGULAR };
    let y = rect.center().y;
    let put = |text: &str, x: f32, align: Align2, color: Color32, w: f32| {
        let g = kit::galley(ui, text, FONT, w, color, f32::INFINITY);
        let left = match align {
            Align2::RIGHT_CENTER => rect.left() + x - g.size().x,
            _ => rect.left() + x,
        };
        ui.painter()
            .galley(pos2(left, y - g.size().y * 0.5), g, Color32::PLACEHOLDER);
    };

    let time_s = kit::time_text::clock_time_seconds(Some(row.time_ms));
    let px_s = format_price(row.price, decimals);
    let sz_s = size_text(row.size);
    let not_s = money(row.notional, quote);
    let side_s = match row.taker {
        Taker::Buy => tr_c!("side", "Buy"),
        Taker::Sell => tr_c!("side", "Sell"),
    };

    put(&time_s, cols.time.0, Align2::LEFT_CENTER, theme::text_tertiary(), REGULAR);
    put(&px_s, cols.price.1 - 6.0, Align2::RIGHT_CENTER, taker_col, weight);
    put(&sz_s, cols.size.1 - 6.0, Align2::RIGHT_CENTER, theme::text_primary(), weight);
    if let Some(n) = cols.notional {
        put(&not_s, n.1 - 6.0, Align2::RIGHT_CENTER, theme::text_secondary(), weight);
    }
    if let Some(s) = cols.side {
        put(side_s, s.1, Align2::RIGHT_CENTER, taker_col, MEDIUM);
    }

    let desc = match row.taker {
        Taker::Buy => tr!(
            "{time}: buy {amount} at {price}, {worth}",
            time = time_s,
            amount = sz_s,
            price = px_s,
            worth = not_s
        ),
        Taker::Sell => tr!(
            "{time}: sell {amount} at {price}, {worth}",
            time = time_s,
            amount = sz_s,
            price = px_s,
            worth = not_s
        ),
    };
    accessibility::label_as(response, egui::Role::Label, desc.clone()).on_hover_text(desc);
}

fn min_notional_label(min: MinNotional, quote: Option<&str>) -> String {
    match min {
        MinNotional::All => tr!("All sizes").to_owned(),
        MinNotional::TenK => tr!("≥ {amount}", amount = in_currency("10K", quote)),
        MinNotional::FiftyK => tr!("≥ {amount}", amount = in_currency("50K", quote)),
        MinNotional::TwoFiftyK => tr!("≥ {amount}", amount = in_currency("250K", quote)),
        MinNotional::Custom(v) => tr!("≥ {amount}", amount = money(v, quote)),
    }
}
