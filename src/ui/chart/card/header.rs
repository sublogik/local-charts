//! The header row drawn over the top of the plot: the market, its bar's change and its price,
//! the indicator legend and the header's buttons.

use super::*;
use crate::i18n::tr;
use crate::ui::paper::chart_trading::QUICK_TRADE_HEIGHT;

/// The height of the title row, so that its middle is the header's title line.
const TITLE_ROW: f32 = 2.0 * header_buttons::TITLE_LINE;
/// Chevron and the small gap before it, included in the title's fit calculation.
const CONTRACT_ARROW: f32 = 14.0;

pub(super) fn contract_button(
    ui: &mut egui::Ui,
    words: String,
    color: Color32,
    tip: &str,
) -> Response {
    let text = ui
        .painter()
        .layout_no_wrap(words.clone(), FontId::proportional(12.), color);
    let size = Vec2::new(text.size().x + CONTRACT_ARROW, text.size().y.max(18.));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let response = crate::ui::accessibility::label(response, words)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip);
    if response.hovered() {
        ui.painter().rect_filled(
            rect.expand2(Vec2::new(2., 0.)),
            4.,
            color.gamma_multiply(0.12),
        );
    }
    ui.painter().galley(
        Pos2::new(rect.left(), rect.center().y - text.size().y * 0.5),
        text,
        color,
    );
    crate::ui::icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.right_center() - Vec2::new(5., 0.), Vec2::splat(10.)),
        crate::ui::icons::Icon::ChevronDown,
        color,
    );
    response
}

/// How far the star's own margins eat into the row's gaps, on each side of it.
const STAR_TUCK: f32 = 3.0;

impl ChartCard {
    /// How high the header stands: two rows for an index series, which writes its value under
    /// its title, and one for every other market, whatever bar the pointer is on.
    pub fn header_height(&self) -> f32 {
        if self.header_wraps.get() {
            HEADER_TWO_ROWS
        } else {
            HEADER_HEIGHT
        }
    }

    /// Header row. Reordering has its own handle so clicking the market title
    /// never moves its icon and text into egui's drag preview layer.
    #[allow(clippy::too_many_arguments)]
    pub fn header(
        &self,
        ui: &mut egui::Ui,
        symbol: &str,
        source: DataSource,
        candles: &[Kline],
        replaying: bool,
        is_favorite: bool,
        watchlists: &[WatchlistMembership],
        action: &mut ChartCardAction,
        drag_id: u64,
    ) {
        let header_width = ui.available_width();
        let mut controls = self.header_controls.borrow_mut();
        controls.clear();
        // The body sets the card's own copy; the header is drawn from the market it is given.
        let places = source.quoted_decimals(symbol);
        let status = self.appearance.canvas.status_line;
        let title = status.symbol_title || self.preview || source == DataSource::CoinMarketCap;
        let logo = status.logo || self.preview || source == DataSource::CoinMarketCap;
        let status_menu = !self.preview && source != DataSource::CoinMarketCap;
        // Charts leave through the layout, the context menu or their settings. Only a
        // CoinMarketCap gauge, which has neither of the last two, keeps a cross.
        let closable = source == DataSource::CoinMarketCap;
        let has_slot_menu = !self.preview && self.slot_menu.is_some();
        let corner_end = header_buttons::corner_reach_with(closable, has_slot_menu);
        let currency = self.axis_currency();
        let corner_end = corner_end + currency.map_or(0., |unit| unit.width(ui) + 4.);
        let paper_price = if status.trade_buttons && self.paper.trading_enabled {
            candles
                .last()
                .map(|last| self.price_format().format(last.close))
        } else {
            None
        };
        let live_pills = status.trade_buttons && self.live.pills_visible();
        // The title ends before the price axis, or before the corner where that reaches further.
        let reserved = self.axis_clearance().max(corner_end)
            + paper_price.as_deref().map_or(0.0, |price_text| {
                chart_trading::quick_trade_width(ui, price_text) + 8.0
            })
            + if live_pills {
                crate::ui::broker::chart_trading::quick_trade_width(
                    ui,
                    self.live.bid.as_deref(),
                    self.live.ask.as_deref(),
                ) + 8.0
            } else {
                0.0
            };
        // On the left the scale sits under the title, not the trade
        // controls. Leave room for it before allocating the title row.
        let inset = if self.appearance.canvas.scale_left {
            self.axis_width
                .min((header_width - reserved - 96.0).max(0.0))
        } else {
            0.0
        };
        let title_block_width = (header_width - reserved - inset).max(96.0);
        // What the title is painted on.
        let ink = theme::text_on(CanvasStyle::resolve(&self.appearance.canvas).fill.head());
        let title_content_width = title_block_width - 18.0;
        let show_replay_badge = replaying && header_width >= 430.0;
        let continuous = source.is_continuous_future(symbol);
        let choose_contract = continuous && !replaying && !self.preview;
        let session_badge =
            if !replaying && !self.preview && self.appearance.canvas.status_line.market_session {
                market_hours::Badge::new(
                    ui,
                    source,
                    symbol,
                    self.session(),
                    current_time_ms(),
                    ink,
                    title_content_width - if continuous { 150.0 } else { 130.0 },
                )
            } else {
                None
            };
        // The bar's change, longest first: price and percent where a price difference means
        // something, and the percent alone where it does not or the room is too tight.
        let change = self
            .bar_change
            .filter(|_| self.appearance.canvas.status_line.bar_change);
        let priced = !source.is_prediction_market() && source != DataSource::CoinMarketCap;
        let texts = |change: BarChange| {
            priced
                .then(|| {
                    let pinned = self.appearance.price_format();
                    change.text(Some(PriceFormat {
                        decimals: pinned.decimals.or(places),
                        in_units: source.quoted_in_units(symbol),
                        ..pinned
                    }))
                })
                .into_iter()
                .chain([change.text(None)])
                .collect::<Vec<_>>()
        };
        let mut inline_change = None;
        ui.allocate_ui_with_layout(
            Vec2::new(ui.available_width(), self.header_height()),
            // Top-aligned: what shares the title line is placed on it, however tall the header is.
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                if inset > 0.0 {
                    ui.add_space(inset);
                }
                if !self.preview {
                    controls.push(self.drag_handle(ui, drag_id));
                }
                ui.vertical(|ui| {
                    ui.set_width(title_content_width);
                    ui.spacing_mut().item_spacing.y = -3.0;
                    let row = Vec2::new(title_content_width, TITLE_ROW);
                    let along = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(row, along, |ui| {
                        ui.set_min_height(TITLE_ROW);
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if logo {
                            let (icon_rect, icon_response) =
                                ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                            crate::ui::kit::chart_icon_with_label(
                                ui,
                                icon_rect,
                                symbol,
                                self.title.as_deref().unwrap_or(symbol),
                                source,
                                true,
                            );
                            controls.push(icon_response.rect);
                            if status_menu && icon_response.secondary_clicked() {
                                action.status_menu = icon_response.interact_pointer_pos();
                            }
                            if icon_response.settings_tip(source, self.preview).clicked() {
                                action.settings_requested = source != DataSource::CoinMarketCap;
                            }
                        }
                        // The star keeps its place however narrow the card: the words make room.
                        let star_width = if self.preview || !title {
                            0.0
                        } else {
                            ui.spacing().item_spacing.x + header_buttons::SIZE - 2.0 * STAR_TUCK
                        };
                        let title_max_width = (title_content_width
                            - if logo { 26.0 } else { 0.0 }
                            - star_width
                            - if show_replay_badge { 72.0 } else { 0.0 }
                            - session_badge
                                .as_ref()
                                .map_or(0.0, |badge| badge.width() + ui.spacing().item_spacing.x))
                        .max(20.0);
                        // What follows the name is dropped step by step (exchange, then
                        // timeframe) before the name itself is cut short to make room.
                        let mut name = if title {
                            self.header_name(symbol, source)
                        } else {
                            String::new()
                        };
                        let measure = |ui: &egui::Ui, text: &str, size: f32| {
                            ui.painter()
                                .layout_no_wrap(
                                    text.to_owned(),
                                    egui::FontId::proportional(size),
                                    theme::text_primary(),
                                )
                                .size()
                                .x
                        };
                        let mut name_width = measure(ui, &name, 13.0);
                        if title && name_width > title_max_width
                            && status.title_format == crate::model::chart::canvas::TitleFormat::SymbolAndName
                            && !source.is_opaque(symbol) && !source.is_prediction_market()
                        {
                            // Keep the full ticker on narrow charts before truncating both.
                            name = source.display_symbol(symbol);
                            name_width = measure(ui, &name, 13.0);
                        }
                        let gap = ui.spacing().item_spacing.x;
                        // The dot is a label of its own, so each part costs a gap.
                        let dot_width = if title { measure(ui, "·", 12.0) + gap * 2.0 } else { 0.0 };
                        let mut contexts = self.header_contexts(symbol, source);
                        // A context costs its dot too.
                        let context_widths: Vec<f32> = contexts
                            .iter()
                            .map(|context| dot_width + measure(ui, context, 12.0))
                            .collect();
                        // A late price, or one of the user's series gone quiet, which has no
                        // letter of its own and is always said in words.
                        let taken = self.shows_taken();
                        // Old data is said before anything else it is besides.
                        let stale = self.shown_stale() && !taken;
                        let delayed = if continuous || taken || stale {
                            None
                        } else {
                            self.shown_delay(symbol, source)
                        };
                        // A continuous future says what it is, and is marked late beside it.
                        let late_future = self.shown_delay(symbol, source).filter(|_| continuous && !taken && !stale);
                        let no_live_data = |badge: egui::Response| {
                            if self.feed_delay.is_some() && !taken {
                                badge.on_hover_text(tr!("Your Interactive Brokers login has no live data for this market. Add its market data subscription to get live prices."));
                            }
                        };
                        let settlement_badge = self.close_basis.is_settlement()
                            && self
                                .timeframe
                                .is_some_and(|tf| !tf.is_intraday())
                            && source.supports_settlement_close(symbol);
                        let back_adjusted =
                            continuous && self.continuous_adjustment.is_back_adjusted();
                        let show_status =
                            continuous || taken || delayed.is_some() || stale || settlement_badge;
                        let delay = show_status.then(|| {
                            let words = delayed.map_or_else(
                                || {
                                    if taken {
                                        tr!("Live data in use elsewhere").to_owned()
                                    } else if stale {
                                        tr!("Stale").to_owned()
                                    } else if continuous {
                                        let mut text = if back_adjusted {
                                            format!(
                                                "{} · {}",
                                                tr!("Continuous"),
                                                crate::model::labels::continuous_adjustment_tag(
                                                    self.continuous_adjustment
                                                )
                                            )
                                        } else {
                                            tr!("Continuous").to_owned()
                                        };
                                        if settlement_badge {
                                            text.push_str(" · ");
                                            text.push_str(crate::model::labels::close_basis_tag(
                                                self.close_basis,
                                            ));
                                        }
                                        text
                                    } else {
                                        crate::model::labels::close_basis_tag(self.close_basis)
                                            .to_owned()
                                    }
                                },
                                crate::model::labels::data_delay,
                            );
                            let word_width = gap
                                + measure(ui, &words, 12.0)
                                + if choose_contract { CONTRACT_ARROW } else { 0. }
                                + late_future.map_or(0.0, |_| {
                                    gap + crate::ui::kit::delay_badge_size(ui).x
                                });
                            let widths = DelayWidths {
                                words: word_width,
                                badge: delayed.map_or(word_width, |_| {
                                    gap + crate::ui::kit::delay_badge_size(ui).x
                                }),
                            };
                            (delayed, words, widths)
                        });
                        let fit = fit_title(
                            title_max_width - name_width,
                            &context_widths,
                            delay.as_ref().map(|(_, _, widths)| *widths),
                        );
                        let context = fit.context.map(|index| contexts.swap_remove(index));
                        let delay_width = match (fit.delay, &delay) {
                            (Some(DelayMark::Words), Some((_, _, widths))) => widths.words,
                            (Some(DelayMark::Badge), Some((_, _, widths))) => widths.badge,
                            _ => 0.0,
                        };
                        // The bar's change follows the title in the longest form the row holds.
                        // It never takes a row of its own: it follows the crosshair, so a row
                        // that came and went with its length would move the whole chart.
                        let before_change = name_width
                            + fit.context.map_or(0.0, |index| context_widths[index])
                            + delay_width;
                        if let Some(change) = change
                            && let Some(text) = texts(change).into_iter().find(|text| {
                                before_change + gap + measure(ui, text, 12.0) <= title_max_width
                            })
                        {
                            inline_change = Some((text, change.color));
                        }
                        // With nothing but the badge after it, the name leaves it its room.
                        let name_max_width =
                            if context.is_some() || fit.delay == Some(DelayMark::Words) {
                                name_width + 4.0
                            } else {
                                (title_max_width - delay_width).max(20.0)
                            };
                        if title {
                            let name_response = ui
                                .scope(|ui| {
                                    ui.set_max_width(name_max_width);
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(name).size(13.0).color(ink),
                                        )
                                        .truncate()
                                        .sense(Sense::click()),
                                    )
                                })
                                .inner;
                            controls.push(name_response.rect);
                            if status_menu && name_response.secondary_clicked() {
                                action.status_menu = name_response.interact_pointer_pos();
                            }
                            if name_response.settings_tip(source, self.preview).clicked() {
                                action.settings_requested = source != DataSource::CoinMarketCap;
                            }
                        }
                        if let Some(context) = context {
                            if title {
                                ui.label(
                                    egui::RichText::new("·")
                                        .size(12.0)
                                        .color(theme::text_secondary()),
                                );
                            }
                            ui.label(
                                egui::RichText::new(context)
                                    .size(12.0)
                                    .color(theme::text_secondary()),
                            );
                        }
                        if title && !self.preview {
                            ui.add_space(-STAR_TUCK);
                            let tip = if is_favorite {
                                tr!("Remove from watchlist")
                            } else {
                                tr!("Add to watchlist")
                            };
                            let star =
                                header_buttons::star(ui, is_favorite, ink, tip, watchlists, action);
                            controls.push(star.rect);
                            ui.add_space(-STAR_TUCK);
                        }
                        match (fit.delay, delay) {
                            (Some(DelayMark::Badge), Some((Some(delayed), _, _))) => {
                                no_live_data(crate::ui::kit::delay_badge(ui, delayed));
                            }
                            (Some(_), Some((_, words, _))) if choose_contract && !taken => {
                                let (color, tip) = if stale {
                                    (
                                        crate::ui::kit::Tone::Warning.text(),
                                        tr!("No new data for longer than expected"),
                                    )
                                } else {
                                    (
                                        ink.gamma_multiply(0.86),
                                        if back_adjusted {
                                            tr!("Back-adjusted across contract rolls")
                                        } else {
                                            tr!("Follows the front contract through each roll")
                                        },
                                    )
                                };
                                let button = contract_button(ui, words, color, tip);
                                controls.push(button.rect);
                                action.contracts_requested |= button.clicked();
                            }
                            (Some(_), Some((delayed, words, _))) => {
                                let color = if (continuous || settlement_badge) && !taken && !stale {
                                    ink.gamma_multiply(0.86)
                                } else {
                                    crate::ui::kit::Tone::Warning.text()
                                };
                                no_live_data(ui.label(egui::RichText::new(words).size(12.0).color(color))
                                .on_hover_text(match delayed {
                                    Some(_) => tr!("Data is delayed"),
                                    None if taken => tr!("Interactive Brokers gives its live data to another app signed in with your login, such as TWS, IBKR Desktop or the phone app. Prices and the candles missed meanwhile come back by themselves."),
                                    None if back_adjusted && !stale => {
                                        tr!("Back-adjusted across contract rolls")
                                    }
                                    None if continuous && !stale => {
                                        tr!("Follows the front contract through each roll")
                                    }
                                    None if settlement_badge && !stale => {
                                        tr!("Daily bars closed on official exchange settlement")
                                    }
                                    None => tr!("No new data for longer than expected"),
                                }));
                            }
                            _ => {}
                        }
                        if fit.delay.is_some() && let Some(late) = late_future {
                            no_live_data(crate::ui::kit::delay_badge(ui, late));
                        }
                        if show_replay_badge {
                            // The size and fill of an indicator pill (chart_indicator_strip).
                            let label = crate::ui::kit::galley(
                                ui,
                                tr!("Replay"),
                                10.0,
                                crate::ui::kit::MEDIUM,
                                crate::ui::kit::primary(0.7),
                                f32::INFINITY,
                            );
                            let (rect, response) = ui.allocate_exact_size(
                                Vec2::new(8.0 + 9.0 + 4.0 + label.size().x + 8.0, 20.0),
                                Sense::hover(),
                            );
                            ui.painter()
                                .rect_filled(rect, 10.0, crate::ui::kit::primary(0.06));
                            crate::ui::icons::paint(
                                ui.painter(),
                                Rect::from_center_size(
                                    Pos2::new(rect.left() + 8.0 + 4.5, rect.center().y),
                                    Vec2::splat(9.0),
                                ),
                                crate::ui::icons::Icon::ClockArrow,
                                theme::REPLAY,
                            );
                            ui.painter().galley(
                                Pos2::new(
                                    rect.left() + 21.0,
                                    rect.center().y - label.size().y / 2.0,
                                ),
                                label,
                                crate::ui::kit::primary(0.7),
                            );
                            response.on_hover_text(tr!("Historical replay"));
                        }
                        if let Some(session) = session_badge {
                            let id =
                                ui.make_persistent_id(("market-session", drag_id, source, symbol));
                            controls.push(session.paint(ui, id, action));
                        }
                        if let Some((text, color)) = &inline_change {
                            ui.label(egui::RichText::new(text).size(12.0).color(*color));
                        }
                        // This last control never pushes a quote, a session badge or
                        // the watchlist star out from under a moving pointer.
                        if status_menu
                            && (title || logo)
                            && ui.available_width() >= header_buttons::SIZE
                            && ui.rect_contains_pointer(ui.max_rect())
                        {
                            let more = crate::ui::icons::button(
                                ui,
                                crate::ui::icons::Icon::Ellipsis,
                                header_buttons::SIZE,
                                theme::text_secondary(),
                                tr!("Symbol actions"),
                            ).on_hover_cursor(egui::CursorIcon::PointingHand);
                            controls.push(more.rect);
                            if more.clicked() {
                                action.symbol_menu = Some(more.rect.left_bottom());
                            } else if more.secondary_clicked() {
                                action.status_menu = more.interact_pointer_pos();
                            }
                        }
                    });
                    // A second row only for the value of an index series, written on its 0–100
                    // scale. A gauge card writes its reading itself.
                    let index = candles
                        .last()
                        .filter(|_| {
                            source == DataSource::CoinMarketCap
                                && !body::draws_gauge(symbol, source)
                        })
                        .map(|last| format!("{:.0} / 100", last.close));
                    self.header_wraps.set(index.is_some());
                    if let Some(index) = index {
                        ui.label(
                            egui::RichText::new(index)
                                .size(11.0)
                                .color(theme::text_secondary()),
                        );
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let slot_access = has_slot_menu.then(|| {
                        tr!(
                            "Slot options: {symbol}",
                            symbol = source.display_symbol(symbol)
                        )
                    });
                    let (cross, slot_button) =
                        header_buttons::corner_with_slot(ui, closable, slot_access.as_deref());
                    if let Some(cross) = cross {
                        controls.push(cross.rect);
                        action.remove_requested |= cross.clicked();
                    }
                    if let (Some(slot_button), Some((horizontal, expand))) =
                        (slot_button, self.slot_menu.as_ref())
                    {
                        controls.push(slot_button.rect);
                        if let Some(pick) = crate::ui::panel::bar::cell_corner_menu(
                            ui,
                            &slot_button,
                            *horizontal,
                            expand,
                        ) {
                            action.slot_pick = Some(pick);
                        }
                    }
                    if let Some(unit) = currency {
                        controls.push(unit.show(ui, ink, self.beside_others, action));
                    }
                    if paper_price.is_some() || live_pills {
                        // The header is drawn over the plot, so the pills would cover the price
                        // axis: move them left until they end a gap before it.
                        let used = ui.max_rect().right() - ui.cursor().max.x;
                        let missing = self.axis_clearance() - used;
                        if missing > 0.0 {
                            ui.add_space(missing);
                        }
                    }
                    if let Some(price_text) = &paper_price
                        && let Some(side) = pills_on_title_line(
                            ui,
                            chart_trading::quick_trade_width(ui, price_text),
                            &mut controls,
                            |ui| chart_trading::quick_trade_buttons(ui, price_text),
                        )
                    {
                        action.quick_trade = Some(side);
                    }
                    if live_pills && let Some(entry) = self.live.order_entry
                        // Live pills: the broker's own bid and ask, never the chart's last price.
                        && let Some(side) = pills_on_title_line(
                            ui,
                            crate::ui::broker::chart_trading::quick_trade_width(
                                ui,
                                self.live.bid.as_deref(),
                                self.live.ask.as_deref(),
                            ),
                            &mut controls,
                            |ui| {
                                crate::ui::broker::chart_trading::quick_trade_buttons(
                                    ui,
                                    &self.live.broker_name,
                                    self.live.bid.as_deref(),
                                    self.live.ask.as_deref(),
                                    entry,
                                )
                            },
                        )
                    {
                        action.live_trade = Some(side);
                    }
                });
            },
        );
    }
}

impl ChartCard {
    /// The grip a chart is dragged by to another place in its grid.
    fn drag_handle(&self, ui: &mut egui::Ui, drag_id: u64) -> Rect {
        ui.dnd_drag_source(egui::Id::unique(("chart-drag", drag_id)), drag_id, |ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, TITLE_ROW), Sense::hover());
            let color = theme::text_secondary().gamma_multiply(0.7);
            for x in [-2.0, 2.0] {
                for y in [-4.0, 0.0, 4.0] {
                    ui.painter()
                        .circle_filled(rect.center() + Vec2::new(x, y), 1.0, color);
                }
            }
        })
        .response
        .on_hover_text(tr!("Drag to reorder charts"))
        .rect
    }
}

/// The gap between the trade pills and the price axis they must stay left of.
const AXIS_GAP: f32 = 8.0;

impl ChartCard {
    /// Where the header's buttons stood last frame, for tests that hover them.
    #[cfg(test)]
    pub fn header_control_rects(&self) -> Vec<Rect> {
        self.header_controls.borrow().clone()
    }

    /// Whether the pointer is on a button over the plot, other than the legend's and the overlay
    /// card's, which answer for themselves.
    pub(super) fn control_has_pointer(&self, ctx: &egui::Context) -> bool {
        ctx.pointer_latest_pos().is_some_and(|at| {
            let header = self.header_controls.borrow();
            header
                .iter()
                .chain(&self.plot_controls)
                .any(|rect| rect.contains(at))
        })
    }

    /// How far from the header's right edge the trade pills must end: the price axis the header is
    /// drawn over, and a gap. Zero before a plot has been drawn, which leaves the pills at the corner.
    fn axis_clearance(&self) -> f32 {
        if !self.appearance.canvas.scale_left && self.axis_width > 0.0 {
            self.axis_width + AXIS_GAP
        } else {
            0.0
        }
    }
}

/// Draws a group of quick-trade pills in the header's right-to-left end, level with the header's
/// buttons on the title line. `width` is the pills' own, so the group takes exactly its
/// room and nothing after it is pushed.
fn pills_on_title_line<R>(
    ui: &mut egui::Ui,
    width: f32,
    controls: &mut Vec<Rect>,
    pills: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let drawn = ui.allocate_ui_with_layout(
        Vec2::new(width, ui.available_height()),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.add_space(header_buttons::TITLE_LINE - QUICK_TRADE_HEIGHT / 2.0);
            pills(ui)
        },
    );
    controls.push(drawn.response.rect);
    drawn.inner
}

/// What says a market is late, after its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DelayMark {
    /// `15 min delayed`.
    Words,
    /// The "D" alone, where the words have no room.
    Badge,
}

/// What each [`DelayMark`] takes of the title row, the gap before it included.
#[derive(Clone, Copy, Debug)]
pub(super) struct DelayWidths {
    pub words: f32,
    pub badge: f32,
}

/// What follows the name in the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TitleFit {
    /// Which of the contexts, if any.
    pub context: Option<usize>,
    pub delay: Option<DelayMark>,
}

/// Fits what follows the name into `room`. `contexts` are widths, longest first. A late market is
/// always marked: its context gets shorter before the words become the badge, and the badge stays
/// where nothing else does (the name is then cut to keep it).
pub(super) fn fit_title(room: f32, contexts: &[f32], delay: Option<DelayWidths>) -> TitleFit {
    let fits = |extra: f32| contexts.iter().position(|width| width + extra <= room);
    let Some(delay) = delay else {
        return TitleFit {
            context: fits(0.0),
            delay: None,
        };
    };
    let with_words = fits(delay.words);
    if with_words.is_some() || (contexts.is_empty() && delay.words <= room) {
        return TitleFit {
            context: with_words,
            delay: Some(DelayMark::Words),
        };
    }
    TitleFit {
        context: contexts
            .last()
            .filter(|width| *width + delay.badge <= room)
            .map(|_| contexts.len() - 1),
        delay: Some(DelayMark::Badge),
    }
}

/// The hover hint of the market's icon and name: "Chart settings", or the preview's market search, except where a chart has no settings to open.
trait SettingsTip {
    fn settings_tip(self, source: DataSource, preview: bool) -> Self;
}

impl SettingsTip for egui::Response {
    fn settings_tip(self, source: DataSource, preview: bool) -> Self {
        if source == DataSource::CoinMarketCap {
            self
        } else {
            // The plot's crosshair cursor is set before the header is drawn over it.
            self.on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(if preview {
                    tr!("Search symbol")
                } else {
                    tr!("Chart settings")
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::editor_theme::{Rgba, contrast::contrast_ratio};
    use crate::ui::render_tests::Screen;
    use eframe::egui::{Color32, Shape, vec2};

    /// The colour the header writes `words` in.
    fn ink_of(card: &ChartCard, words: &str) -> Color32 {
        fn find(shape: &Shape, words: &str) -> Option<Color32> {
            match shape {
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, words)),
                Shape::Text(text) if text.galley.text() == words => {
                    let own = text.galley.job.sections.first().map(|s| s.format.color);
                    text.override_text_color
                        .or(own.filter(|color| *color != Color32::PLACEHOLDER))
                        .or(Some(text.fallback_color))
                }
                _ => None,
            }
        }
        let mut screen = Screen::new(vec2(800.0, 100.0));
        let mut draw = |ui: &mut egui::Ui| {
            card.header(
                ui,
                words,
                DataSource::Binance,
                &[],
                false,
                true,
                &[],
                &mut ChartCardAction::default(),
                1,
            );
        };
        screen.run(Vec::new(), &mut draw);
        let output = screen.run(Vec::new(), &mut draw);
        output
            .shapes
            .iter()
            .find_map(|clipped| find(&clipped.shape, words))
            .unwrap_or_else(|| panic!("{words} is not written"))
    }

    #[test]
    fn the_symbol_name_can_be_read_on_whatever_the_chart_is_painted() {
        for background in [[255, 255, 255, 255], [0, 0, 0, 255], [128, 128, 128, 255]] {
            let mut card = ChartCard::default();
            card.appearance_mut().canvas.background.solid = Some(background);
            let ink = ink_of(&card, "BTCUSDT");
            let rgba = |[r, g, b, a]: [u8; 4]| Rgba::new(r, g, b, a);
            let contrast = contrast_ratio(rgba(ink.to_array()), rgba(background));
            assert!(contrast >= 3.0, "{ink:?} on {background:?}: {contrast}");
        }
    }
}
