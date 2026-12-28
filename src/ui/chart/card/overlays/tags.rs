//! The last visible value of each indicator drawn on the main price scale.
//! The plotted series are already sliced for replay, hidden outputs and the viewport.
use super::{
    AxisLabel, AxisTag, CanvasStyle, ChartCard, Color32, FrameData, IndicatorSeries, Rect, View,
    theme,
};
use crate::i18n::tr;
use crate::model::BuiltIn;
use local_charts_pine::outputs::DISPLAY_PRICE_SCALE;

impl ChartCard {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn add_study_tags(
        &self,
        axis: &mut Vec<AxisTag<AxisLabel>>,
        data: &FrameData<'_>,
        series: &IndicatorSeries,
        profile: Option<&crate::model::forecast::volume_profile::Profile>,
        tail: usize,
        view: &View,
        plot: Rect,
        style: &CanvasStyle,
        room: usize,
    ) {
        let mut add = |value: Option<f64>, fill: Color32, name: &dyn Fn() -> String| {
            let Some(value) = value.filter(|value| value.is_finite()) else {
                return;
            };
            if fill.a() == 0 || axis.len() >= room {
                return;
            }
            let y = view.scale.y(value);
            if !plot.y_range().contains(y) {
                return;
            }
            let price = || view.scale.tag_label(self.price_format(), value);
            let label = if style.indicator_price_names {
                AxisLabel::Named {
                    name: name(),
                    price: style.indicator_price_values.then(price),
                    delayed: false,
                }
            } else {
                AxisLabel::Price(price())
            };
            axis.push((y, fill, label));
        };

        // The native indicator cache omits hidden rows. Volume and trend flips
        // have no price of their own and so do not take a slot on this axis.
        let last = |values: &[Option<f64>]| values.last().copied().flatten();
        add(last(&series.ema), theme::EMA, &|| {
            BuiltIn::Ema.chip_title(data.indicators)
        });
        if let Some(bands) = &series.bollinger {
            add(last(&bands.upper), theme::BOLLINGER, &|| {
                tr!("BB upper").to_owned()
            });
            add(last(&bands.middle), theme::BOLLINGER, &|| {
                tr!("BB basis").to_owned()
            });
            add(last(&bands.lower), theme::BOLLINGER, &|| {
                tr!("BB lower").to_owned()
            });
        }

        let profile_style = data.indicators.profile;
        if let Some(profile) = profile.filter(|_| profile_style.axis_labels) {
            for (name, value, line) in profile_style.static_lines(profile) {
                if line.visible {
                    let [r, g, b, a] = line.color;
                    add(
                        Some(value),
                        Color32::from_rgba_unmultiplied(r, g, b, a),
                        &|| format!("VRVP {name}"),
                    );
                }
            }
        }

        // An overlay on a hidden scale cannot be read in units of the main
        // price axis. Forced overlays have already been split into their own
        // output. Use the frozen script list for snapshots when one is present.
        for (output, _, id) in data
            .outputs
            .iter()
            .filter(|(out, _, _)| out.on_price_scale())
        {
            for line in &output.plots {
                if line.display & DISPLAY_PRICE_SCALE == 0 {
                    continue;
                }
                let Some(index) = line.values.len().checked_sub(tail + 1) else {
                    continue;
                };
                let ink = crate::ui::pine::geometry::rgba(
                    line.colors
                        .get(index)
                        .copied()
                        .flatten()
                        .unwrap_or(line.color),
                );
                add(line.drawn_value(index), ink, &|| {
                    line.title
                        .as_deref()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .or_else(|| {
                            data.scripts
                                .unwrap_or(&self.instances)
                                .iter()
                                .find(|instance| instance.id == *id)
                                .map(|instance| instance.name.trim())
                                .filter(|name| !name.is_empty())
                        })
                        .unwrap_or_else(|| tr!("Plot"))
                        .to_owned()
                });
            }
        }
    }
}
