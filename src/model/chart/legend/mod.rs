//! The indicator legend: what each row of a chart says, apart from how it is drawn. Both kinds of
//! indicator, built-ins and scripts, are written as the same [`Row`].

#[cfg(test)]
mod tests;

use crate::model::chart::ib_desk::HistoryStudy;
use crate::model::chart::value_format::ValueFormat;
use crate::model::{BuiltIn, IndicatorConfig, IndicatorKey, IndicatorSeries, PriceFormat};
use local_charts_market_core::Kline;
use local_charts_pine::compiler::program::{InputSchema, InputValue, VisualOutput};
use local_charts_pine::outputs::{DISPLAY_STATUS_LINE, series_index};
use std::collections::HashMap;

/// How long an input's text may be before it is cut.
const INPUT_CHARS: usize = 20;

/// The colour a value is written in: its plot's own, or one the theme holds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ink {
    /// A script's colour, as its output holds it.
    Plot(u32),
    Text,
    Ema,
    Bollinger,
    /// The chart's rising and falling bar colours.
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub text: String,
    pub ink: Ink,
}

/// What a row says about its script beside the name.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mark {
    /// The last run failed.
    Warning,
    /// A slow run is in progress.
    Busy,
    /// A fixed-period study is still calculating, possibly over a prior preview.
    /// The tooltip is immediate but quick runs should never flash a spinner.
    LoadingHistory {
        show_spinner: bool,
    },
    /// An error, distinct from a successful run with an empty plot.
    HistoryUnavailable,
    /// No usable volume in the visible bars.
    NoVolume,
    HiddenOnTimeframe,
    /// Only the visible plots that lack a value at the displayed bar.
    HistoryNeeded(HistoryStudy, [usize; 4]),
}

/// These exact built-ins declare one length input per plot, in plot order.
/// Keep the unfiltered position when Style hides a plot. The requested series
/// can have a very different length from the chart, so never estimate its size
/// from the number of chart bars or assume a listing date.
pub fn history_mark(
    study: HistoryStudy,
    schema: &InputSchema,
    inputs: &HashMap<String, InputValue>,
    output: &VisualOutput,
    bars: usize,
    index: usize,
) -> Option<Mark> {
    let mut needed = [0; 4];
    for ((plot, input), slot) in output.plots.iter().zip(&schema.inputs).zip(&mut needed) {
        if plot.display & DISPLAY_STATUS_LINE == 0 {
            continue;
        }
        let Some(at) = series_index(plot.values.len(), bars, index) else {
            continue;
        };
        if !plot.draws(at) || plot.drawn_value(at).is_some_and(f64::is_finite) {
            continue;
        }
        if let Some(InputValue::Int(length)) = schema.held(&input.id, inputs)
            && let Ok(length) = usize::try_from(length)
        {
            *slot = length;
        }
    }
    needed
        .iter()
        .any(|&period| period > 0)
        .then_some(Mark::HistoryNeeded(study, needed))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: IndicatorKey,
    pub title: String,
    /// The whole name, for the tooltip.
    pub full_title: String,
    /// The inputs after the name, separated by spaces.
    pub inputs: String,
    pub values: Vec<Value>,
    pub visible: bool,
    /// The script waits for its inputs and is not on the chart yet: it can only be taken off.
    pub pending: bool,
    pub mark: Option<Mark>,
    pub has_settings: bool,
    /// Whether its source can be opened in the editor.
    pub has_source: bool,
    /// Whether it can be taken off the chart, and so has the bin and the menu. Pine Studio's
    /// preview script cannot.
    pub removable: bool,
}

/// A built-in indicator's row, reading the bar at `index` of `series` (which covers every bar).
/// `bar` is that bar and whether it rose; `None` where there is no bar to read.
pub fn built_in_row(
    kind: BuiltIn,
    config: &IndicatorConfig,
    series: &IndicatorSeries,
    index: Option<usize>,
    bar: Option<(&Kline, bool)>,
    price: PriceFormat,
) -> Row {
    let at = |values: &[Option<f64>]| index.and_then(|index| values.get(index).copied().flatten());
    let value = |reading: Option<f64>, ink: Ink| Value {
        text: ValueFormat::Price(price).text(reading),
        ink,
    };
    let visible = !kind.hidden(config);
    let values = match kind {
        _ if !visible => Vec::new(),
        BuiltIn::Volume => bar
            .map(|(candle, rose)| Value {
                text: ValueFormat::Volume.text(Some(candle.volume)),
                ink: if rose { Ink::Up } else { Ink::Down },
            })
            .into_iter()
            .collect(),
        BuiltIn::Ema => vec![value(at(&series.ema), Ink::Ema)],
        BuiltIn::Bollinger => series
            .bollinger
            .as_ref()
            .map(|bands| {
                [&bands.middle, &bands.upper, &bands.lower]
                    .map(|line| value(at(line), Ink::Bollinger))
                    .to_vec()
            })
            .unwrap_or_default(),
        BuiltIn::TrendFlips | BuiltIn::Vrvp => Vec::new(),
    };
    Row {
        key: IndicatorKey::BuiltIn(kind),
        title: kind.legend_title().to_owned(),
        full_title: kind.display_title().to_owned(),
        inputs: kind.legend_inputs(config),
        values,
        visible,
        pending: false,
        mark: None,
        has_settings: kind.has_settings(),
        has_source: false,
        removable: true,
    }
}

impl Row {
    /// The eye records a manual choice. The name and screen reader describe
    /// what is actually drawn at this interval.
    pub fn shown(&self) -> bool {
        self.visible && self.mark != Some(Mark::HiddenOnTimeframe)
    }

    /// The horizontal profile reads a price bucket, independent of a candle's time.
    /// A pointer outside the histogram's range is distinct from missing volume data.
    pub fn read_profile(
        &mut self,
        reading: Option<(&crate::model::forecast::volume_profile::Profile, f64)>,
        style: &crate::model::indicators::VisibleProfile,
    ) {
        self.values.clear();
        self.mark = None;
        let Some((profile, price)) = reading else {
            self.mark = Some(Mark::NoVolume);
            return;
        };
        let i = profile.rows.partition_point(|row| row.low <= price);
        let Some(row) = i
            .checked_sub(1)
            .and_then(|i| profile.rows.get(i))
            .filter(|row| price <= row.high)
        else {
            return;
        };
        if !style.status_values {
            return;
        }
        let mut put = |volume: f64, ink| {
            self.values.push(Value {
                text: ValueFormat::Volume.text(Some(volume)),
                ink,
            })
        };
        let up = Ink::Plot(u32::from_be_bytes(style.up));
        let down = Ink::Plot(u32::from_be_bytes(style.down));
        use crate::model::forecast::style::ProfileVolume;
        match style.volume {
            ProfileVolume::UpDown => {
                put(row.up, up);
                put(row.down, down);
                put(row.total(), Ink::Text);
            }
            ProfileVolume::Total => put(row.total(), Ink::Text),
            ProfileVolume::Delta => put(
                row.up - row.down,
                if row.up >= row.down { up } else { down },
            ),
        }
    }
}

/// The inputs a script lists beside its name, in the order it declares them, each as it holds it.
pub fn inputs_text(schema: &InputSchema, stored: &HashMap<String, InputValue>) -> String {
    let mut parts = Vec::new();
    for input in &schema.inputs {
        if input.display & DISPLAY_STATUS_LINE == 0 {
            continue;
        }
        // The definition is in hand: no search by id, which `InputSchema::held` does.
        let held = stored
            .get(&input.id)
            .unwrap_or(&input.default_value)
            .clone()
            .typed(input.kind);
        // A choice reads by its title where the choices have titles of their own (an enum).
        let titled = input.options.as_ref().and_then(|options| {
            let chosen = options.iter().position(|option| *option == held)?;
            input.option_titles.as_ref()?.get(chosen).cloned()
        });
        let text = titled.unwrap_or_else(|| match held {
            InputValue::Int(value) => value.to_string(),
            InputValue::Float(value) => value.to_string(),
            InputValue::Bool(value) => value.to_string(),
            InputValue::String(value) => value,
            InputValue::Source(name) => name,
            InputValue::Color(color) => format!("#{color:08X}"),
        });
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        parts.push(if text.chars().count() > INPUT_CHARS {
            let kept: String = text.chars().take(INPUT_CHARS - 1).collect();
            format!("{kept}…")
        } else {
            text.to_owned()
        });
    }
    parts.join(" ")
}

/// The values a script's output lists for the bar at `index` of the chart's `bars` bars: its
/// `plot()`s, `plotarrow()`s and its own candles, where their `display` asks for the status line.
pub fn script_values(
    output: &VisualOutput,
    bars: usize,
    index: usize,
    format: ValueFormat,
) -> Vec<Value> {
    let listed = |display: u32| display & DISPLAY_STATUS_LINE != 0;
    let slot = |len: usize| series_index(len, bars, index);
    let mut values = Vec::new();
    for plot in output.plots.iter().filter(|plot| listed(plot.display)) {
        let slot = slot(plot.values.len());
        let color = slot
            .and_then(|slot| plot.colors.at(slot))
            .unwrap_or(plot.color);
        values.push(Value {
            text: format.text(slot.and_then(|slot| plot.drawn_value(slot))),
            ink: Ink::Plot(color),
        });
    }
    for arrow in output.arrows.iter().filter(|arrow| listed(arrow.display)) {
        let slot = slot(arrow.values.len());
        let value = slot.and_then(|slot| arrow.values[slot]);
        let colors = if value.is_some_and(|value| value < 0.0) {
            &arrow.down_colors
        } else {
            &arrow.up_colors
        };
        let color = slot.and_then(|slot| colors.get(slot).copied().flatten());
        values.push(Value {
            text: format.text(value),
            ink: color.map_or(Ink::Up, Ink::Plot),
        });
    }
    for candles in output.candles.iter().filter(|c| listed(c.display)) {
        let Some(bar) = slot(candles.bars.len()).and_then(|slot| candles.bars[slot].as_ref())
        else {
            continue;
        };
        let ink = bar.color.map_or(
            if bar.close >= bar.open {
                Ink::Up
            } else {
                Ink::Down
            },
            Ink::Plot,
        );
        values.extend([bar.open, bar.high, bar.low, bar.close].map(|value| Value {
            text: format.text(Some(value)),
            ink,
        }));
    }
    values
}
