//! One frame of the plot, drawn the same way for the live chart and for a snapshot.
//!
//! [`ChartCard::frame_layout`] fixes where everything goes (panes, axis, plot) and
//! [`ChartCard::paint_frame`] paints it, bottom to top. Neither touches input or the card's own
//! state, so a snapshot runs them on a throwaway painter. What only the live chart does (the
//! drawing tools' selection toolbar, pane buttons, interactive alert tags and paper markers, the
//! navigation pill, a replay pick) comes in through [`Overlays`] at the exact points the live
//! chart draws it, so the live layering is unchanged.

use super::events::Placed as PlacedEvent;
use super::indicator_hit::Targets;
use super::overlays::OverlayFrame;
use super::scripts::shows_values;
use super::*;
use crate::i18n::tr;
use crate::model::BuiltIn;
use crate::model::chart::canvas::PaneHeights;
use crate::model::labels;
use crate::ui::chart::brand_mark;
use crate::ui::chart::legend as legend_ui;
use crate::ui::chart::time_tag;
use crate::ui::pine::chart_render::{NearBars, hover_targets_in_order, target_at};
use local_charts_market_core::market::bucket::Grid;

/// A script's output, how it is ordered against the chart, and the instance it belongs to.
pub(super) type Placed = (Arc<VisualOutput>, VisualOrder, u64);

/// A script with a scale of its own (its pane, or `scale.none`) may send some of its visuals to
/// the main chart (`force_overlay`): they become an output of their own on the price scale, in the
/// script's place.
pub(super) fn split_forced_overlays(placed: Vec<Placed>, line: bool) -> Vec<Placed> {
    placed
        .into_iter()
        .flat_map(|(output, order, id)| {
            if !line && !output.on_price_scale() && output.has_forced_overlay() {
                let (pane, forced) = output.split_forced_overlay();
                vec![(Arc::new(pane), order, id), (Arc::new(forced), order, id)]
            } else {
                vec![(output, order, id)]
            }
        })
        .collect()
}

/// What one frame is drawn from.
pub(super) struct FrameData<'a> {
    pub symbol: &'a str,
    pub source: DataSource,
    pub line: bool,
    pub chart_type: ChartType,
    pub scale_mode: PriceScaleMode,
    /// Whether prices grow downward on the price scale.
    pub scale_inverted: bool,
    /// The market's candles (replay-cut).
    pub candles: &'a [Kline],
    /// What the chart draws: the constructed bars of a price-based type, else the candles.
    pub bars: &'a [Kline],
    pub constructed: Option<&'a ConstructedSeries>,
    pub outputs: &'a [Placed],
    /// What the panes that have no output drew while their scripts had one, by instance id: a
    /// hidden or failed script has none, and its pane's drawings are laid on the scale of this.
    pub held_panes: &'a HashMap<u64, Arc<VisualOutput>>,
    pub indicators: &'a IndicatorConfig,
    /// The scripts the legend names when not the card's own: a picture's, frozen or left out.
    /// A picture has none still being set up.
    pub scripts: Option<&'a [PineInstance]>,
    /// What a frozen picture's scripts declared, by instance id. `None` asks the card.
    pub frozen_declared: Option<&'a HashMap<u64, Arc<ScriptDeclaration>>>,
    /// The time the forming bar has left, resolved once for the frame (a snapshot's is the one
    /// it was taken with). `None` when there is nothing to promise.
    pub countdown: Option<Countdown>,
    /// The extended-hours price (a snapshot's is the one it was taken with).
    pub extended: Option<ExtendedQuote>,
    /// A single snapshot from the same instant as the candles, absent during replay.
    pub broker_levels: Option<BrokerLevels>,
    /// How late the market is published, for the "D" beside its price.
    pub delay: Option<std::time::Duration>,
}

impl FrameData<'_> {
    pub(super) fn synthetic(&self) -> Option<&[SyntheticBar]> {
        self.constructed.map(|built| built.series.bars.as_slice())
    }
}

/// Where a frame's parts go.
pub(super) struct FrameLayout<'a> {
    /// What the chart draws, all of it: a script pane's scale reads the bars in view.
    pub bars: &'a [Kline],
    pub style: CanvasStyle,
    /// The whole card.
    pub full_rect: Rect,
    /// The card above its script panes.
    pub rect: Rect,
    pub plot: Rect,
    /// What the header covers of the plot's top (see `ChartCard::set_top_inset`).
    pub top_inset: f32,
    pub heights: PaneHeights,
    pub pane_specs: Vec<PaneSpec>,
    pub pane_rects: Vec<Rect>,
    pub pane_outputs: Vec<(u64, &'a Arc<VisualOutput>)>,
    pub overlay_outputs: Vec<(&'a Arc<VisualOutput>, VisualOrder, u64)>,
    pub bar_color_outputs: Vec<&'a Arc<VisualOutput>>,
    /// The pane that fills the chart, if it still exists.
    pub maximized: Option<u64>,
    /// Whether the price chart has room to be drawn; if not only its time axis stays.
    pub main_visible: bool,
    /// Where the market cuts its buckets: the date a bar of a day or longer is written as.
    pub grid: Grid,
}

impl FrameLayout<'_> {
    /// Where the chart's foot is: the lowest pane's plot, which the DegenView mark and the
    /// navigation buttons stand in. `above` is what the price chart's foot gives to something else.
    pub(super) fn foot(&self, above: f32) -> Rect {
        match self.mark_pane() {
            Some(index) => {
                Rect::from_x_y_ranges(self.plot.x_range(), self.pane_rects[index].y_range())
            }
            None => self.plot.with_max_y(self.plot.bottom() - above),
        }
    }

    /// The script pane that stands lowest and has room to show its values: the one that carries the
    /// DegenView mark. `None` when the price chart is the lowest pane there is.
    pub(super) fn mark_pane(&self) -> Option<usize> {
        self.pane_rects.iter().rposition(|pane| shows_values(*pane))
    }
}

/// What only some frames show.
pub(super) struct Decor<'a> {
    pub chart_id: u64,
    /// The watermark names the replay.
    pub replay_active: bool,
    pub time_lock: bool,
    pub crosshair: Option<&'a CrosshairInfo>,
}

/// One script pane, as its overlay hook sees it.
pub(super) struct PaneSlot<'a> {
    pub index: usize,
    pub count: usize,
    pub id: u64,
    pub rect: Rect,
    pub collapsed: bool,
    pub maximized: bool,
    /// The corner the pane's legend row takes, which the pane's buttons keep clear of.
    pub legend: Rect,
    /// Where the script's tables stand in the pane.
    pub tables: &'a [Rect],
}

/// Where the frame wrote on the plot, which what is added last keeps clear of.
pub(super) struct Written<'a> {
    /// Where the scripts' tables stand.
    pub tables: &'a [Rect],
    /// Where the DegenView mark stands, in the lowest pane.
    pub brand_mark: Option<Rect>,
    /// How far down the status line and the legend reach.
    pub readouts_bottom: f32,
    /// Horizontal pixel span `[left, right]` of the newest visible candle on the plot.
    pub latest_bar_span: Option<(f32, f32)>,
}

/// What the live chart adds to a frame, in the places it adds it.
pub(super) trait Overlays {
    /// After the drawings: the selection toolbar and the drawing menu.
    fn after_drawings(
        &mut self,
        _layer: &mut DrawingLayer,
        _projection: &Projection,
        _drawing: &mut DrawingFrame,
        _layout: &FrameLayout,
    ) {
    }

    /// After a script pane's drawings: what floats over the drawing the selection, the menu or
    /// the text editor is about, when it is one of this pane's.
    fn pane_overlay(
        &mut self,
        _layer: &mut DrawingLayer,
        _projection: &Projection,
        _drawing: &mut DrawingFrame,
    ) {
    }

    /// After the script tables: a replay pick and the replay badge.
    fn after_tables(
        &mut self,
        _main_painter: &egui::Painter,
        _data: &FrameData,
        _layout: &FrameLayout,
        _view: &View,
    ) {
    }

    /// The indicator legend, over the plot and the panes. A picture has it at rest.
    fn legend(&mut self, painter: &egui::Painter, plan: &legend_ui::Plan, look: legend_ui::Look) {
        legend_ui::paint(painter, plan, look);
    }

    /// For each script pane, once its contents and axis edge are painted.
    fn pane(&mut self, _painter: &egui::Painter, _layout: &FrameLayout, _slot: &PaneSlot) {}

    /// Where the pointer is, when script tooltips should be looked for under it; a snapshot has
    /// no pointer, so it measures nothing.
    fn pointer(&self) -> Option<Pos2> {
        None
    }

    /// The selected indicator, painted over the rest.
    fn selected_indicator(&self) -> Option<IndicatorKey> {
        None
    }

    /// Lifts the source under the pointer over the rest: picks it from `stack`, whose order
    /// stands as without it. `_prices` is the range the price scale shows.
    fn raised(
        &mut self,
        _stack: &Stack,
        _painter: &egui::Painter,
        _plot: Rect,
        _prices: (f64, f64),
    ) -> Option<Source> {
        None
    }

    /// The pointer, when it may be on what the script `_source` draws in its own pane.
    fn pane_hover(&self, _source: Source) -> Option<PaneHover> {
        None
    }

    /// Whether it is, and what that was looked for in.
    fn hovered_in_pane(&mut self, _source: Source, _look: Look, _hit: bool) {}

    /// A click that is for whichever indicator lies under it.
    fn indicator_click(&self) -> Option<(Pos2, Click)> {
        None
    }

    /// The source that click, made at `_at`, was on.
    fn clicked_source(&mut self, _source: Source, _at: Pos2, _click: Click) {}

    /// The tooltip a script gave the label or table cell under the pointer.
    fn pine_tooltip(&mut self, _target: &HoverTarget) {}

    /// Last, over the whole plot: alert lines, trading markers, the navigation pill.
    fn finish(
        &mut self,
        _data: &FrameData,
        _layout: &FrameLayout,
        _view: &View,
        _overlays: &OverlayFrame,
        _events: &[PlacedEvent],
        _written: Written,
    ) {
    }
}

impl ChartCard {
    /// Splits `rect` into the price chart, the script panes under it and the axes.
    pub(super) fn frame_layout<'a>(
        &self,
        data: &FrameData<'a>,
        framing: Framing,
        rect: Rect,
        top_inset: f32,
        painter: &egui::Painter,
        style: &CanvasStyle,
    ) -> FrameLayout<'a> {
        let (line, bars, candles, scale_mode, chart_type) = (
            data.line,
            data.bars,
            data.candles,
            data.scale_mode,
            data.chart_type,
        );
        let full_rect = rect;
        // The axis is measured on the view the zoom is going to; the column's width eases.
        let (framing, eased) = (
            Framing {
                eased: None,
                ..framing
            },
            framing.eased,
        );
        // A pane without an output keeps the one it drew last, for the scale its drawings stand on.
        let pane_outputs: Vec<(u64, &Arc<VisualOutput>)> = data
            .outputs
            .iter()
            .filter(|(output, _, _)| !output.overlay && !line)
            .map(|(output, _, id)| (*id, data.held_panes.get(id).unwrap_or(output)))
            .collect();
        let overlay_outputs: Vec<(&Arc<VisualOutput>, VisualOrder, u64)> = data
            .outputs
            .iter()
            .filter(|(output, _, _)| output.overlay || line)
            .map(|(output, order, id)| (output, *order, *id))
            .collect();
        // `barcolor()` colours the main chart's bars from wherever the script runs, in its own
        // pane too; the first script (in the order they were applied) that colours a bar wins.
        let bar_color_outputs: Vec<&Arc<VisualOutput>> = if line {
            Vec::new()
        } else {
            data.outputs.iter().map(|(output, _, _)| output).collect()
        };
        let mut pane_specs: Vec<PaneSpec> = pane_outputs
            .iter()
            .map(|(id, _)| {
                let pane = self
                    .instances
                    .iter()
                    .find(|instance| instance.id == *id)
                    .map(|instance| instance.pane);
                PaneSpec::of(*id, pane.unwrap_or_default())
            })
            .collect();
        let maximized = self
            .pane_focus
            .script()
            .filter(|id| pane_specs.iter().any(|pane| pane.id == *id));
        let time_axis_height = style.time_axis_height();
        // What stays above a maximized pane: the header, drawn over the card's top, and the time
        // axis under it.
        let heights =
            self.pane_focus
                .heights(rect.height(), &mut pane_specs, top_inset + time_axis_height);
        let pane_total: f32 = heights.panes.iter().sum();
        let pane_area_top = rect.max.y - pane_total;
        let rect = Rect::from_min_max(rect.min, Pos2::new(rect.max.x, pane_area_top));
        let mut pane_top = pane_area_top;
        let pane_rects: Vec<Rect> = heights
            .panes
            .iter()
            .map(|height| {
                let pane = Rect::from_min_max(
                    Pos2::new(rect.min.x, pane_top),
                    Pos2::new(rect.max.x, pane_top + height),
                );
                pane_top += height;
                pane
            })
            .collect();
        let plot_bottom = (rect.max.y - time_axis_height).max(rect.min.y);
        // Under a maximized pane the price chart has no height: what is above its time axis is
        // the header's, and takes none of the price chart's input.
        let plot_top = if heights.main_collapsed {
            plot_bottom
        } else {
            rect.min.y
        };
        // The axis is as wide as the widest label it holds. The scale does not depend on the
        // plot's width, so a plot of the final height and any width gives the labels' range.
        let axis_width = {
            let provisional = Rect::from_min_max(
                Pos2::new(rect.min.x, plot_top),
                Pos2::new(rect.max.x, plot_bottom),
            );
            let font = style.price_font();
            // By the shape of the label, not its digits, so a price that ticks does not move
            // the plot.
            let measure_as = |text: &str, bold: bool| {
                let text = price_text::widest_digits(painter, text, &font);
                price_text::PriceText::weighted(
                    painter,
                    &text,
                    font.clone(),
                    style.text_color,
                    bold,
                )
                .size()
                .x
            };
            let measure = |text: &str| measure_as(text, false);
            let mut widest = 0.0f32;
            if let Some(view) = self.view_with(
                framing,
                bars,
                (provisional, top_inset),
                (scale_mode, data.scale_inverted),
                chart_type,
            ) {
                let scale = &view.scale;
                let AxisTicks { prices, bold, step } = scale.axis_ticks(style.price_label_gap());
                let format = self.price_format();
                for (price, bold) in prices.iter().zip(&bold) {
                    widest = widest.max(measure_as(&scale.tick_label(format, *price, step), *bold));
                }
                // The tags that stay: the last closes, in the range or off it, written in full
                // wherever they are. What follows the pointer takes the room it needs when it
                // is drawn (`price_text::axis_tag`).
                let tagged = bars.last().into_iter().chain(candles.last());
                for price in tagged.map(|bar| bar.close) {
                    widest = widest.max(measure(&scale.tag_label(format, price)));
                }
                // Optional tags read in the active price scale too. Their short
                // names sit outside the price column and need no extra axis width.
                for level in self
                    .price_levels(data, &bars[view.start..view.end], style)
                    .into_iter()
                    .flatten()
                    .filter(|level| level.label && level.price.is_finite())
                {
                    widest = widest.max(measure(&scale.tag_label(format, level.price)));
                }
                // And the last values of the lines compared on this scale, which read as a price
                // of their own (Regular, Logarithmic) or as their own change (Percent, Indexed).
                for text in self.overlay_tag_texts(bars, &view, chart_type) {
                    widest = widest.max(measure(&text));
                }
                for (pane_rect, (id, pine)) in pane_rects.iter().zip(&pane_outputs) {
                    // A pane without an output writes no axis labels.
                    if data.held_panes.contains_key(id) {
                        continue;
                    }
                    let height = (pane_rect.height() - 16.0).max(0.0);
                    for (_, label, bold) in pane_labels(
                        pine,
                        view.visible,
                        &bars[view.start..view.end],
                        height,
                        view.slot_width,
                        style,
                    ) {
                        widest = widest.max(measure_as(&label, bold));
                    }
                }
            }
            let corner = if self.scale_menu {
                scale_menu::WIDTH
                    + self
                        .session_button(data.symbol, data.source)
                        .map_or(0.0, |button| session_menu::width(painter, &button) + 2.0)
            } else {
                0.0
            };
            chart::canvas::axis_width(
                widest,
                style.min_axis_width(PRICE_AXIS_WIDTH).max(corner),
                148.0 * (style.price_size / 10.0).max(1.0),
            )
        };
        let axis_width = eased.map_or(axis_width, |eased| {
            eased.axis_width(axis_width, rect.width())
        });
        // Split a single column from the card. All other geometry reads the
        // actual plot and card, even during a zoom or a frozen snapshot.
        let (left, right) = if style.scale_left {
            (rect.left() + axis_width, rect.right())
        } else {
            (rect.left(), rect.right() - axis_width)
        };
        let plot = Rect::from_min_max(Pos2::new(left, plot_top), Pos2::new(right, plot_bottom));
        // A pane maximized over the chart, a card too short to plot in, or one narrower than
        // its price axis (the plot is then inside out, and clamping into it panics) leaves the
        // price chart nothing to draw or to take input: only its time axis (under the header,
        // for a maximized pane) stays.
        let main_visible = plot.height() >= MIN_PLOT_HEIGHT && plot.width() > 0.0;
        FrameLayout {
            bars,
            style: *style,
            full_rect,
            rect,
            plot,
            top_inset,
            heights,
            pane_specs,
            pane_rects,
            pane_outputs,
            overlay_outputs,
            bar_color_outputs,
            maximized,
            main_visible,
            grid: self.grid(data.symbol, data.source),
        }
    }

    /// Paints the frame: grid, series, indicators, scripts, drawings, axes and panes.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_frame(
        &self,
        painter: &egui::Painter,
        data: &FrameData,
        layout: &FrameLayout,
        view: &View,
        layer: &mut DrawingLayer,
        drawing: &mut DrawingFrame,
        decor: &Decor,
        overlays: &mut dyn Overlays,
    ) {
        let (line, bars, candles, chart_type) =
            (data.line, data.bars, data.candles, data.chart_type);
        let (style, plot, rect, full_rect) =
            (&layout.style, layout.plot, layout.rect, layout.full_rect);
        let main_visible = layout.main_visible;
        let colors = self.bar_colors(chart_type);
        let main_painter = if main_visible {
            painter.clone()
        } else {
            painter.with_clip_rect(Rect::NOTHING)
        };
        let synthetic_bars = data.synthetic();
        let previous_close = view.start.checked_sub(1).map(|index| bars[index].close);
        let shown = &bars[view.start..view.end];
        let shown_synthetic = synthetic_bars.map(|all| &all[view.start..view.end]);
        let (scale, slot_width) = (&view.scale, view.slot_width);
        let slots = view.slots(plot);
        // Both count from the first bar shown.
        let at = |index: i64| view.start as f64 + index as f64;
        let x_for = |index: usize| slots.centre(at(index as i64));
        let x_for_index = |index: i64| slots.centre(at(index));
        let width_for = |index: usize| slots.width_of(at(index as i64));
        let width_for_index = |index: i64| slots.width_of(at(index));
        // Bars lying after the last one shown: the scripts' series are indexed from the end.
        let tail = bars.len() - view.end;
        // An overlay on `scale.none` maps its values on a hidden scale of its own; every other
        // overlay reads the price scale.
        let own_scales: Vec<Option<PriceScale>> = layout
            .overlay_outputs
            .iter()
            .map(|(pine, _, _)| {
                pine.scale_none.then(|| {
                    own_scale(
                        pine,
                        view.visible,
                        self.appearance.canvas.margins,
                        scale,
                        view.slot_width,
                    )
                })
            })
            .collect();
        let y_fors: Vec<_> = own_scales
            .iter()
            .map(|own| {
                let scale = own.as_ref().unwrap_or(scale);
                move |price: f64| scale.y(price)
            })
            .collect();
        let price_y = |price: f64| scale.y(price);
        let margins = self.appearance.canvas.margins.sanitized();
        let of_scale = |percent: u8| scale.height * f32::from(percent) / 100.0;
        let margin_lines = egui::Rangef::new(
            scale.top + of_scale(margins.top),
            scale.top + scale.height - of_scale(margins.bottom),
        );
        let pine_layers: Vec<(PineLayer, bool, u64)> = layout
            .overlay_outputs
            .iter()
            .zip(&y_fors)
            .map(|((pine, order, id), y_for)| {
                (
                    PineLayer {
                        pine,
                        candles: shown,
                        tail,
                        in_pane: false,
                        plot,
                        margins: margin_lines,
                        slot_width,
                        x_for_index: &x_for_index,
                        width_for: &width_for_index,
                        y_for,
                        price_y: &price_y,
                        inverted: scale.inverted,
                        near: None,
                    },
                    order.behind(pine.behind_chart),
                    *id,
                )
            })
            .collect();

        // The time labels, and the vertical grid that stands on them.
        let grid = self.grid(data.symbol, data.source);
        let calendar = self.bar_calendar(data.chart_type, (data.symbol, data.source));
        let time_labels = self.time_labels(painter, style, bars, view, plot, calendar, grid);
        let tick_xs: Vec<f32> = time_labels.iter().map(|label| x_for(label.index)).collect();
        let areas: Vec<Rect> = main_visible
            .then_some(plot)
            .into_iter()
            .chain(
                layout
                    .pane_rects
                    .iter()
                    .map(|pane| Rect::from_x_y_ranges(plot.x_range(), pane.y_range())),
            )
            .collect();
        let column = |index: usize| {
            let half = width_for(index) / 2.0;
            (x_for(index) - half, x_for(index) + half)
        };
        self.paint_session_shade(painter, &areas, shown, &column);
        self.draw_grid(&main_painter, plot, rect, scale, style, &tick_xs);
        let price_axis = price_text::PriceAxis::new(plot, rect);
        canvas::paint_scale_lines(painter, plot, full_rect, style.scale_line);
        if self
            .appearance
            .canvas
            .watermark
            .mode
            .shows(decor.replay_active)
        {
            let title = self.display_title(data.symbol, data.source);
            let mut subtitle = match self.timeframe {
                Some(timeframe) => tr!(
                    "{timeframe} · {source}",
                    timeframe = timeframe.label(),
                    source = labels::chart_feed(data.source, data.symbol, timeframe, self.session)
                ),
                None => data.source.name_beside(data.symbol).to_owned(),
            };
            if decor.replay_active {
                subtitle = tr!("{subtitle} · Replay", subtitle = subtitle);
            }
            canvas::paint_watermark(&main_painter, plot, &title, &subtitle, style.watermark);
        }
        // A bar the pan cuts at the plot's edge, or a price panned off the plot, stops there: it
        // must not run over the axes.
        let clipped = main_painter.with_clip_rect(plot);
        for (pine_layer, _, _) in &pine_layers {
            pine_layer.draw_background(&clipped);
        }
        let overlay_frame = self.overlay_frame(
            bars,
            view.start,
            view.end,
            chart_type,
            chart::price_scale::reference_from(shown[0].close),
        );
        let drawn_indicators = data.indicators.drawn_on(self.timeframe);
        // Over every bar: the legend reads one that may be panned out of view.
        let all_series = self
            .indicator_cache
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .series(bars, &drawn_indicators, || {
                let series = self.pine_series(data.symbol, data.source, self.timeframe, candles);
                self.pine.indicator_bars(&series, bars)
            });
        let series = all_series.window(view.start, view.start + shown.len());
        // The first script that recolours a bar wins it, in the order the scripts were applied.
        let recolour = |index: usize| {
            layout
                .bar_color_outputs
                .iter()
                .find_map(|pine| chart_render::bar_color_at(pine, shown.len(), tail, index))
        };

        // Compute once over precisely the visible replay-cut window. Reuse the same
        // distribution for hit testing, painting and the legend's price-row readout.
        let profile = if main_visible
            && !line
            && drawn_indicators.visible_volume_profile
            && self.has_volume(data.source)
        {
            let price = shown.last().unwrap().close;
            let settings = drawn_indicators.profile;
            let tick = data.source.price_step(data.symbol, price).or_else(|| {
                (settings.layout == crate::model::forecast::style::RowsLayout::Ticks)
                    .then(|| crate::model::PriceFormat::AUTO.tick_size(price))
            });
            self.profile_cache
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(shown, settings, tick)
        } else {
            None
        };
        // The order they are painted in; `source_order` says why.
        let mut stack = Stack::new(&slots, view.start);
        let built_in = |kind| Source::Indicator(IndicatorKey::BuiltIn(kind));
        if let Some(profile) = &profile {
            stack.push(built_in(BuiltIn::Vrvp), Targets::LINES, move |painter| {
                crate::ui::volume_profile::paint(
                    painter,
                    plot,
                    |value| scale.y(value),
                    &profile.profile,
                    &drawn_indicators.profile,
                );
                crate::ui::volume_profile::developing(
                    painter,
                    plot,
                    x_for,
                    |value| scale.y(value),
                    &profile.developing,
                    &drawn_indicators.profile,
                );
            });
        }
        if !line && drawn_indicators.show_volume {
            let draw = |painter: &egui::Painter, near: Option<NearBars<'_>>| {
                self.draw_volume(
                    painter,
                    plot,
                    &x_for,
                    &width_for,
                    VolumeBars::new(shown, previous_close, colors, &drawn_indicators),
                    near,
                );
            };
            stack.push_partly_hit(
                built_in(BuiltIn::Volume),
                Targets::LINES,
                move |painter| draw(painter, None),
                move |painter, near| draw(painter, Some(near)),
            );
        }
        let script = |id| Source::Indicator(IndicatorKey::Script(id));
        for (pine_layer, _, id) in pine_layers.iter().rev().filter(|(_, behind, _)| *behind) {
            stack.push_partly_hit(
                script(*id),
                Targets::LINES_AND_MESHES,
                |painter| pine_layer.draw_behind(painter),
                |painter, near| pine_layer.reaching(near).draw_targets(painter),
            );
        }
        if drawn_indicators.show_ema {
            let draw = |painter: &egui::Painter, near: Option<NearBars<'_>>| {
                self.draw_ema(painter, &x_for, scale, &series.ema, near);
            };
            stack.push_partly_hit(
                built_in(BuiltIn::Ema),
                Targets::LINES,
                move |painter| draw(painter, None),
                move |painter, near| draw(painter, Some(near)),
            );
        }
        if let Some(bands) = &series.bollinger {
            let draw = |painter: &egui::Painter, near: Option<NearBars<'_>>| {
                self.draw_bollinger(painter, &x_for, scale, bands, near);
            };
            stack.push_partly_hit(
                built_in(BuiltIn::Bollinger),
                Targets::LINES,
                move |painter| draw(painter, None),
                move |painter, near| draw(painter, Some(near)),
            );
        }
        if !series.trend_flips.is_empty() {
            stack.push(built_in(BuiltIn::TrendFlips), Targets::LINES, |painter| {
                self.draw_trend_flips(
                    painter,
                    plot,
                    &x_for,
                    scale,
                    shown,
                    &series.trend_flips,
                    colors,
                );
            });
        }
        self.overlay_layers(&mut stack, &overlay_frame, view, &x_for);
        stack.push(Source::Series, Targets::SERIES, |painter| {
            if line && self.series.is_empty() {
                self.draw_line(painter, shown, &x_for, scale, colors);
            } else if line {
                self.draw_series(painter, plot, shown, &x_for, scale);
            } else {
                let bar_color: Option<&dyn Fn(usize) -> Option<Color32>> =
                    (!layout.bar_color_outputs.is_empty()).then_some(&recolour);
                series::paint(&SeriesFrame {
                    painter,
                    plot,
                    bars: shown,
                    synthetic: shown_synthetic,
                    box_size: data.constructed.and_then(|built| built.series.size),
                    previous_close,
                    slot_width,
                    width_for: &width_for,
                    x_for: &x_for,
                    scale,
                    palette: theme::candle_palette(&self.appearance),
                    style: &self.appearance.style,
                    chart_type,
                    recolor: bar_color,
                    price_format: self.price_format(),
                });
            }
        });
        for (pine_layer, _, id) in pine_layers.iter().filter(|(_, behind, _)| !*behind) {
            stack.push_partly_hit(
                script(*id),
                Targets::LINES_AND_MESHES,
                |painter| pine_layer.draw_behind(painter),
                |painter, near| pine_layer.reaching(near).draw_targets(painter),
            );
        }

        // A strategy's trades are painted after the stack, whatever its plots lie behind.
        for (pine_layer, _, id) in &pine_layers {
            if pine_layer.pine.strategy.is_some() {
                stack.push_over(script(*id), Targets::LINES_AND_MESHES, |painter, _| {
                    pine_layer.draw_trades_in_front(painter);
                });
            }
        }

        if let Some(selected) = overlays.selected_indicator() {
            stack.raise(Source::Indicator(selected));
        }
        let prices = (scale.minimum, scale.maximum);
        let raised = main_visible
            .then(|| overlays.raised(&stack, &clipped, plot, prices))
            .flatten();
        if let Some(raised) = raised {
            stack.raise(raised);
        }
        let event_markers = if main_visible {
            self.event_markers(data, view, plot)
        } else {
            Vec::new()
        };
        self.paint_release_breaks(&clipped, &event_markers, plot);
        stack.paint(&clipped);
        // A strategy's trades stay in front, wherever its plots are.
        for (pine_layer, _, _) in &pine_layers {
            pine_layer.draw_trades_in_front(&clipped);
        }
        // Painted below, over the drawings and the event markers.
        let mut mark = None;

        let click = overlays.indicator_click();
        if let Some((at, click)) = click.filter(|(at, _)| main_visible && plot.contains(*at)) {
            // Tables lie over everything the scripts and the chart paint.
            let table = pine_layers
                .iter()
                .rev()
                .filter(|_| click.takes_tables())
                .find(|(pine_layer, _, _)| pine_layer.table_at(&clipped, at));
            let hit = match table {
                Some((_, _, id)) => Some(script(*id)),
                None => stack.under(&clipped, at, raised),
            };
            if let Some(source) = hit {
                overlays.clicked_source(source, at, click);
            }
        }

        let format = self.price_format();
        let mut projection =
            view.projection(plot, bars, data.candles, format, calendar, painter.ctx());
        // The header covers the plot's top and the values line stands under it, both painted
        // over the drawings.
        let values_line = self.has_values_line(data, layout);
        if values_line {
            projection.header_bottom += values_line::LINE_HEIGHT;
        }
        layer.begin_paint();
        drawing.pane = None;
        // A plot with no room can be inside out, which the drawings' geometry is not made for.
        if main_visible {
            layer.paint_pane(&clipped, &projection, drawing, Pass::All);
            self.paint_event_markers(&clipped, &event_markers, style.fill.foot());
        }
        // The mark and the navigation group float over everything else on the plot's foot: the
        // event markers stand under them and never lift them.
        if layout.mark_pane().is_none() {
            mark = brand_mark::paint(&clipped, layout.foot(0.0), style);
        }
        overlays.after_drawings(layer, &projection, drawing, layout);
        let tables: Vec<Rect> = pine_layers
            .iter()
            .flat_map(|(pine_layer, _, _)| pine_layer.draw_tables(&clipped))
            .collect();
        overlays.after_tables(&main_painter, data, layout, view);
        // Script tooltips: only looked for while the pointer is over the plot.
        let pointer = overlays.pointer();
        let mut tooltip = pointer
            .filter(|pointer| plot.contains(*pointer))
            .and_then(|pointer| {
                let painted: Vec<&PineLayer> = stack
                    .sources()
                    .filter_map(|source| {
                        pine_layers
                            .iter()
                            .find(|(_, _, id)| source == script(*id))
                            .map(|(pine_layer, _, _)| pine_layer)
                    })
                    .collect();
                let targets = hover_targets_in_order(&painted, &main_painter);
                target_at(&targets, pointer).cloned()
            });

        let symbol = style
            .symbol_price_name
            .then(|| data.source.display_symbol(data.symbol));
        // Under every label of the axis.
        lines::paint_marks(
            &main_painter,
            &self.alert_chart(
                decor.chart_id,
                &data.source.display_symbol(data.symbol),
                layout,
                scale,
            ),
        );
        let last_price_tag = self.draw_last_price(
            &main_painter,
            plot,
            rect,
            scale,
            candles,
            symbol.as_deref(),
            shown_synthetic.and_then(|_| bars.last()),
            data.countdown.filter(|_| style.bar_countdown),
            style,
            colors,
        );
        let level_tags = self.draw_levels(
            &main_painter,
            plot,
            scale,
            self.price_levels(data, shown, style),
            TagBand::room(plot, style, last_price_tag),
        );
        // The band of a late market's price, which its "D" stands beside.
        let delayed_tag = last_price_tag.filter(|_| data.delay.is_some());
        if let (Some(tag), Some(last)) = (delayed_tag, candles.last()) {
            Self::paint_delay_chip(&main_painter, price_axis, tag, scale.y(last.close), style);
        }
        self.paint_overlay_tags(
            &main_painter,
            &clipped,
            plot,
            rect,
            &overlay_frame,
            data,
            &series,
            profile.as_ref().map(|range| &range.profile),
            tail,
            view,
            style,
            last_price_tag,
            level_tags,
            delayed_tag,
        );
        self.draw_time_axis(painter, rect, &time_labels, &x_for, plot, style);
        // The tags of the lines at a price or a time sit on the axes, which the drawings'
        // clipped painter cannot reach.
        let time_text =
            |time_ms| time_tag::text(time_ms, self.timeframe, grid, moment_format::active());
        if main_visible {
            layer.paint_tags(&main_painter, rect, plot, &projection, style, &time_text);
        }
        // The bar under the crosshair, or else the last one: what the values line and the legend
        // name.
        let named_bar = decor
            .crosshair
            .filter(|_| self.cursor.caps().readout)
            .and_then(|crosshair| {
                self.crosshair_bar(
                    Some(crosshair),
                    decor.chart_id,
                    (data.symbol, data.source),
                    plot,
                    view,
                    bars,
                )
            })
            .or_else(|| bars.len().checked_sub(1));
        // The header covers the plot's top, so the status line and the legend start under it.
        let below_header = Rect::from_min_max(
            Pos2::new(
                plot.left(),
                (plot.top() + layout.top_inset).min(plot.bottom()),
            ),
            plot.max,
        );
        let legend_top = below_header.top()
            + if values_line {
                values_line::LINE_HEIGHT
            } else {
                0.0
            };
        let profile_readout = profile.as_ref().map(|profile| {
            let price = decor
                .crosshair
                .filter(|hair| hair.owner_id == decor.chart_id && self.cursor.caps().readout)
                .and_then(|hair| match hair.level {
                    Some(HoverLevel::Price(level)) => Some(level),
                    _ => None,
                })
                .unwrap_or_else(|| shown[shown.len() - 1].close);
            (&profile.profile, price)
        });
        let mut legend = self.legend_plan(
            data,
            layout,
            named_bar,
            &all_series,
            legend_top,
            profile_readout,
        );
        let legend_look = self.legend_look(data, style);
        for (index, (pane_rect, (id, pine))) in layout
            .pane_rects
            .iter()
            .zip(&layout.pane_outputs)
            .enumerate()
        {
            let collapsed = layout.pane_specs[index].collapsed;
            let maximized = layout.maximized == Some(*id);
            if index > 0 || !layout.heights.main_collapsed || pane_rect.top() > rect.bottom() {
                // The line between this pane and what lies above it.
                if let Some(separator) = style.separator {
                    canvas::horizontal(
                        painter,
                        (pane_rect.left(), pane_rect.right()),
                        pane_rect.top(),
                        separator,
                    );
                }
            }
            // A strip (folded, or squeezed beside a maximized pane) has no room for a chart. A
            // script that still waits for its inputs has drawn nothing: not even a scale.
            let mut pane_tables = Vec::new();
            // Asked of the frame's own scripts: a picture's are frozen, whatever the live
            // ones have done since, and it has none waiting.
            let hidden = data
                .scripts
                .unwrap_or(&self.instances)
                .iter()
                .any(|script| script.id == *id && !script.visible);
            let waiting = data.scripts.is_none() && self.pending_script(*id).is_some();
            // Shown but with no output (it failed, or has not answered since it was edited): the
            // pane stands on the scale it last had.
            let held = data.held_panes.contains_key(id);
            let hover = overlays.pane_hover(script(*id));
            // The pane's drawings, which a script shown or not keeps: they are the user's.
            let mut pane_drawings =
                |pass: Pass, painter: &egui::Painter, area: Rect, scale: &PriceScale| {
                    let projection = view.projection_on(
                        Some(*id),
                        area,
                        scale,
                        pane_price_format(pine, scale),
                        bars,
                        data.candles,
                        calendar,
                        painter.ctx(),
                    );
                    drawing.pane = Some(*id);
                    layer.paint_pane(painter, &projection, drawing, pass);
                    if pass == Pass::Over {
                        layer.paint_tags(painter, rect, plot, &projection, style, &time_text);
                        overlays.pane_overlay(layer, &projection, drawing);
                    }
                };
            if shows_values(*pane_rect)
                && (hidden || waiting || held)
                && *id != PREVIEW_INSTANCE
                && let Some(scale) =
                    readable_pane_scale(pine, view.visible, shown, plot, *pane_rect, slot_width)
            {
                let area = super::scripts::pane_plot(plot, *pane_rect);
                pane_drawings(Pass::Under, painter, area, &scale);
                pane_drawings(Pass::Over, painter, area, &scale);
            }
            if shows_values(*pane_rect) && !hidden && !waiting && !held {
                let drawn = draw_script_pane(
                    painter,
                    *pane_rect,
                    plot,
                    pine,
                    shown,
                    view.visible,
                    slot_width,
                    &x_for_index,
                    &width_for_index,
                    style,
                    &tick_xs,
                    pointer,
                    click,
                    script(*id),
                    hover,
                    &slots,
                    view.start,
                    &mut pane_drawings,
                );
                if let Some((at, click)) =
                    click.filter(|_| drawn.clicked && !layer.is_over_drawing())
                {
                    overlays.clicked_source(script(*id), at, click);
                }
                if let Some((look, hit)) = drawn.hovered {
                    overlays.hovered_in_pane(script(*id), look, hit);
                }
                tooltip = tooltip.or(drawn.tooltip);
                pane_tables = drawn.tables;
            }
            if layout.mark_pane() == Some(index) {
                mark = brand_mark::paint(painter, layout.foot(0.0), style);
            }
            // The price axis' edge runs on through the pane.
            canvas::vertical(
                painter,
                price_axis.inner,
                (pane_rect.top(), pane_rect.bottom()),
                canvas::solid(style.scale_line),
            );
            if *id != PREVIEW_INSTANCE {
                let reach = legend
                    .stacks
                    .iter()
                    .find(|stack| stack.pane == Some(*id))
                    .map_or(Rect::NOTHING, |stack| {
                        legend_ui::row_reach(painter, stack, legend_look)
                    });
                overlays.pane(
                    painter,
                    layout,
                    &PaneSlot {
                        index,
                        count: layout.pane_rects.len(),
                        id: *id,
                        rect: *pane_rect,
                        collapsed,
                        maximized,
                        legend: reach,
                        tables: &pane_tables,
                    },
                );
            }
        }
        drawing.pane = None;
        layer.end_paint(drawing);

        if let Some(target) = &tooltip {
            overlays.pine_tooltip(target);
        }

        if decor.time_lock {
            self.draw_time_lock(
                painter,
                &projection,
                plot,
                rect,
                &layout.pane_rects,
                style,
                main_visible,
                grid,
            );
        }
        if decor.time_lock {
            self.draw_logs_range(
                painter,
                &projection,
                plot,
                &layout.pane_rects,
                style,
                main_visible,
            );
        }
        if decor.time_lock {
            self.draw_bar_marker(
                painter,
                &projection,
                plot,
                rect,
                &layout.pane_rects,
                style,
                main_visible,
                grid,
            );
        }
        let show_volume = self.has_volume(data.source);
        let info = CrosshairBars {
            calendar,
            chart_type,
            synthetic: shown_synthetic,
            previous_close,
            source_candles: candles,
            pine: pine_layers
                .iter()
                .map(|(pine_layer, _, _)| pine_layer.pine)
                .collect(),
            shown_len: shown.len(),
            tail,
            overlays: (&overlay_frame, view),
            grid,
            indicators: &series,
            indicator_config: &drawn_indicators,
            // What a pane without an output remembers is a scale, not values to read.
            pane_pine: layout
                .pane_outputs
                .iter()
                .filter(|(id, _)| !data.held_panes.contains_key(id))
                .map(|(_, output)| &***output)
                .collect(),
        };
        let hovered_slot = decor.crosshair.and_then(|crosshair| {
            let column = self.crosshair_column(
                crosshair,
                decor.chart_id,
                (data.symbol, data.source),
                plot,
                view.geometry(plot, bars.len()).slots(),
                bars,
            );
            self.draw_crosshair(
                painter,
                plot,
                rect,
                &layout.pane_rects,
                &layout.pane_outputs,
                view.visible,
                crosshair,
                decor.chart_id,
                column,
                scale,
                shown,
                slot_width,
                &slots,
                view.start,
                style,
                main_visible,
                &info,
            )
            .map(|index| (crosshair, index))
        });

        // The line says the volume only while no legend row does.
        let volume_listed = !legend.collapsed
            && legend.stacks.iter().any(|stack| {
                stack.rows.iter().any(|row| {
                    row.key == IndicatorKey::BuiltIn(BuiltIn::Volume) && !row.values.is_empty()
                })
            });
        let mut status_bottom = below_header.top() - 4.0;
        if let Some(index) = named_bar.filter(|_| values_line) {
            // All the bars, so the last one can be named while it is panned out of view.
            let whole = CrosshairBars {
                synthetic: synthetic_bars,
                previous_close: None,
                shown_len: bars.len(),
                tail: 0,
                ..info.clone()
            };
            let previous = index.checked_sub(1).map(|before| bars[before].close);
            let bottom = self.paint_values_line(
                &main_painter,
                below_header,
                style,
                &whole,
                (index, &bars[index], previous),
                (
                    self.appearance.canvas.volume_readout() && show_volume && !volume_listed,
                    self.latest_day_change(data, layout.grid),
                ),
            );
            status_bottom = status_bottom.max(bottom);
        }
        legend.stacks.retain(|stack| !stack.rows.is_empty());
        overlays.legend(painter, &legend, legend_look);
        status_bottom = status_bottom.max(legend_ui::bottom(&legend));
        if let Some((crosshair, index)) = hovered_slot {
            overlay_card::remember(painter.ctx(), decor.chart_id, index, status_bottom);
            if self.shows_values_tooltip()
                && crosshair.owner_id == decor.chart_id
                && !crosshair.frozen
            {
                let previous = match index.checked_sub(1) {
                    Some(before) => Some(shown[before].close),
                    None => info.previous_close,
                };
                self.draw_values_tooltip(
                    painter,
                    plot,
                    &info,
                    (index, &shown[index], previous),
                    show_volume,
                );
            }
        }

        if let Some(crosshair) = decor.crosshair {
            let plot_area = main_visible.then_some(plot);
            let areas = plot_area.into_iter().chain(
                layout
                    .pane_rects
                    .iter()
                    .map(|pane| Rect::from_x_y_ranges(plot.x_range(), pane.y_range())),
            );
            self.paint_dot(painter, areas, decor.chart_id, crosshair);
        }

        if main_visible {
            let latest_bar_span = shown.len().checked_sub(1).map(|last| {
                let cx = x_for(last);
                let half = width_for(last) * 0.5;
                (cx - half, cx + half)
            });
            overlays.finish(
                data,
                layout,
                view,
                &overlay_frame,
                &event_markers,
                Written {
                    tables: &tables,
                    brand_mark: mark,
                    readouts_bottom: status_bottom,
                    latest_bar_span,
                },
            );
        }
    }
}
