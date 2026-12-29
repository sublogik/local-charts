//! The Indicators page: the built-in indicators and their settings.

use super::ChartSettingsContext;
use super::style::{color_sub_row, number_field, switch_row};
use crate::i18n::tr;
use crate::model::{EMA_LENGTHS, VOLUME_FOLLOW_ALPHA};
use crate::ui::chart::settings::rows as card;
use crate::ui::icons::Icon;
use crate::ui::kit;
use crate::ui::theme;
use eframe::egui::Ui;

pub(super) fn indicators_page(
    ui: &mut Ui,
    c: &mut ChartSettingsContext,
) -> Option<super::ChartSettingsAction> {
    use crate::model::BuiltIn;
    let mut action = None;
    card::section_title(
        ui,
        tr!("Indicators"),
        Some(tr!(
            "Add context to the chart without changing its underlying data."
        )),
    );
    ui.spacing_mut().item_spacing.y = card::SPACING;
    let source = c.source;
    let has_volume = c.card.has_volume(source);
    let appearance = c.card.appearance();
    let config = &mut *c.indicators;
    // Line sources report one price per timestamp and no turnover at all.
    if !source.is_line_chart() {
        let hint = if has_volume {
            tr!("Turnover per candle, drawn along the bottom of the chart.").to_owned()
        } else if source.reports_volume() {
            tr!("This market has no volume at this timeframe").to_owned()
        } else {
            tr!(
                "{market} doesn't report per-candle volume, so bars aren't available for this chart.",
                market = source.display_name()
            )
        };
        let ([br, bg, bb], [er, eg, eb]) = theme::candle_colors(&appearance);
        // The colours follow the candles' until one is picked. They have a line of their own
        // under the text, and only while the bars are on.
        let colours = (has_volume && config.show_volume).then_some(|ui: &mut Ui| {
            color_sub_row(
                ui,
                tr!("Rising volume"),
                &mut config.volume_up,
                [br, bg, bb, VOLUME_FOLLOW_ALPHA],
            );
            color_sub_row(
                ui,
                tr!("Falling volume"),
                &mut config.volume_down,
                [er, eg, eb, VOLUME_FOLLOW_ALPHA],
            );
        });
        // Left visible rather than hidden: a greyed-out switch with a reason reads better than a
        // setting that silently does nothing.
        let mut show_volume = config.show_volume;
        card::card_below(
            ui,
            Icon::BarChart,
            tr!("Volume Bars"),
            Some(&hint),
            card::CONTROL_RESERVE,
            |ui| {
                card::switch_enabled(ui, &mut show_volume, has_volume);
            },
            colours,
        );
        if show_volume != config.show_volume {
            BuiltIn::Volume.set_applied(config, show_volume);
        }
        if !has_volume {
            card::note(ui, &hint);
        }
        if has_volume {
            card::card(
                ui,
                Icon::BarChart,
                tr!("Visible range volume profile"),
                Some(tr!(
                    "Estimate up and down volume by price from the visible bars."
                )),
                |ui| {
                    let mut on = config.visible_volume_profile;
                    if card::switch(ui, &mut on) {
                        BuiltIn::Vrvp.set_applied(config, on);
                    }
                    if config.visible_volume_profile
                        && kit::push_button(ui, Some(Icon::Sliders), tr!("Settings…"), true)
                            .clicked()
                    {
                        action = Some(super::ChartSettingsAction::ConfigureVolumeProfile);
                    }
                },
            );
            switch_row(
                ui,
                Icon::BarChart,
                tr!("Color based on previous close"),
                tr!(
                    "Colors a bar's volume by its close against the previous close, not against its own open."
                ),
                &mut config.volume_by_previous_close,
            );
        }
    }
    card::card(
        ui,
        Icon::ChartLine,
        tr!("EMA"),
        Some(tr!(
            "Exponential moving average over the closes, drawn on the price scale."
        )),
        |ui| {
            let mut on = config.show_ema;
            if card::switch(ui, &mut on) {
                BuiltIn::Ema.set_applied(config, on);
            }
            ui.add_space(4.0);
            let id = ui.make_persistent_id("ema-length");
            let (first, last) = (*EMA_LENGTHS.start() as f64, *EMA_LENGTHS.end() as f64);
            ui.add_enabled_ui(config.show_ema, |ui| {
                ui.horizontal(|ui| {
                    let period = config.ema_period as f64;
                    if let Some(length) = number_field(ui, id, period, 1.0, first..=last, 0) {
                        config.ema_period = length.round() as usize;
                    }
                });
            });
        },
    );
    card::card(
        ui,
        Icon::Bands,
        tr!("Bollinger Bands"),
        Some(&tr!(
            "{period}-period average with bands {multiplier} standard deviations either side — wide when volatile, tight when calm.",
            period = config.bands.length(),
            multiplier = config.bands.factor()
        )),
        |ui| {
            let mut on = config.show_bollinger;
            if card::switch(ui, &mut on) {
                BuiltIn::Bollinger.set_applied(config, on);
            }
        },
    );
    card::card(
        ui,
        Icon::Cycle,
        tr!("Trend Flips"),
        Some(&tr!(
            "Bullish and bearish markers from {period}-period ATR × {multiplier}. Signals appear after the candle closes and can whipsaw in sideways markets.",
            period = config.trend.length(),
            multiplier = config.trend.factor()
        )),
        |ui| {
            let mut on = config.show_trend_flips;
            if card::switch(ui, &mut on) {
                BuiltIn::TrendFlips.set_applied(config, on);
            }
        },
    );
    action
}
