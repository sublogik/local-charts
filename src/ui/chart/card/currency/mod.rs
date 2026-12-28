//! Price-axis currency. The button always names the scale that was actually drawn.

use super::{ChartCard, ChartCardAction, PriceScale, PriceScaleMode, header_buttons};
use crate::i18n::{datetime, tr};
use crate::model::chart::currency::{self, Conversion, DisplayCurrency, DisplayRates, FIAT};
use crate::model::portfolio::PortfolioCurrency as Fiat;
use crate::ui::icons::{self, Icon};
use crate::ui::{kit, theme};
use eframe::egui::{self, Color32, Rect, Sense, Ui, pos2, vec2};
use local_charts_market_core::DataSource;
use local_charts_market_core::calendar::civil_from_days;

#[cfg(test)]
mod tests;

/// The button is kept narrow: it stands on the price axis and must not ask for a wider one.
const FONT: f32 = 11.;
const BEFORE: f32 = 3.;
/// The chevron, and the gap before it.
const AFTER: f32 = 12.;

#[derive(Default, Clone, Copy)]
enum State {
    #[default]
    Native,
    Waiting,
    Unavailable,
    Converted(Conversion),
    Relative,
}

#[derive(Default, Clone, Copy)]
pub(super) struct AxisCurrency {
    from: Option<Fiat>,
    display: DisplayCurrency,
    state: State,
}

impl AxisCurrency {
    pub(super) fn resolve(
        source: DataSource,
        symbol: &str,
        display: DisplayCurrency,
        rates: DisplayRates,
        mode: PriceScaleMode,
        now: i64,
    ) -> Self {
        let from = currency::native(source, symbol);
        let state = match (from, display.0) {
            _ if mode.is_relative() => State::Relative,
            (_, None) => State::Native,
            (Some(native), Some(to)) if native == to => State::Native,
            (Some(native), Some(to)) if FIAT.contains(&to) => match rates {
                DisplayRates::Loading => State::Waiting,
                DisplayRates::Ready(table) => table
                    .conversion(native, to, now)
                    .map_or(State::Unavailable, State::Converted),
                DisplayRates::Unavailable => State::Unavailable,
            },
            _ => State::Unavailable,
        };
        Self {
            from,
            display,
            state,
        }
    }

    pub(super) fn factor(self, mode: PriceScaleMode) -> f64 {
        match self.state {
            State::Converted(rate) if !mode.is_relative() => rate.factor,
            _ => 1.,
        }
    }

    fn code(self) -> &'static str {
        let shown = match self.state {
            State::Converted(_) => self.display.0,
            _ => self.from,
        };
        shown.map_or("FX", Fiat::code)
    }

    fn note(self) -> String {
        match (self.state, self.from, self.display.0) {
            (State::Converted(rate), Some(from), Some(to)) => {
                let (y, m, d) = civil_from_days(rate.day_ms.div_euclid(86_400_000));
                let value = format!("{:.8}", rate.factor);
                let shown = value.trim_end_matches('0').trim_end_matches('.');
                format!(
                    "Frankfurter · {}\n1 {} = {} {}",
                    datetime::date(y, m, d),
                    from.code(),
                    shown,
                    to.code()
                )
            }
            (State::Waiting, Some(from), Some(to)) => tr!(
                "Loading {target} rates. Showing {native}.",
                target = to.code(),
                native = from.code()
            ),
            (State::Unavailable, Some(from), Some(to)) => tr!(
                "No recent {target} rate. Showing {native}.",
                target = to.code(),
                native = from.code()
            ),
            (State::Unavailable, None, _) => {
                tr!("No currency conversion for this market.").to_owned()
            }
            _ => tr!("Daily reference rates from Frankfurter").to_owned(),
        }
    }
}

impl ChartCard {
    pub(crate) fn set_display_rates(&mut self, rates: DisplayRates) {
        self.display_rates = rates;
    }

    /// The currency button at the top of the price axis, where the chart has one.
    pub(super) fn axis_currency(&self) -> Option<AxisCurrency> {
        (!self.preview && self.scale_menu && self.currency.visible()).then_some(self.currency)
    }

    /// The highest a price may be written on the axis: under the currency button, which stands
    /// on a right-hand axis, and else the plot's own top.
    pub(super) fn axis_labels_top(&self, plot: Rect, scale: &PriceScale) -> f32 {
        if self.axis_currency().is_some() && !self.appearance.canvas.scale_left {
            scale.top.clamp(plot.top(), plot.bottom().max(plot.top()))
        } else {
            plot.top()
        }
    }

    pub(crate) fn display_currency(&self) -> DisplayCurrency {
        self.appearance.display_currency
    }

    pub(crate) fn display_rates(&self) -> DisplayRates {
        self.display_rates
    }
}

impl AxisCurrency {
    pub(super) fn visible(self) -> bool {
        !matches!(self.state, State::Relative) && (self.from.is_some() || !self.display.is_native())
    }

    fn words(self) -> String {
        let suffix = match self.state {
            State::Waiting => "…",
            State::Unavailable => " !",
            _ => "",
        };
        format!("{}{suffix}", self.code())
    }

    pub(super) fn width(self, ui: &Ui) -> f32 {
        kit::galley(
            ui,
            &self.words(),
            FONT,
            kit::MEDIUM,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x
        .ceil()
            + BEFORE
            + AFTER
    }

    pub(super) fn show(
        self,
        ui: &mut Ui,
        ink: Color32,
        multiple: bool,
        action: &mut ChartCardAction,
    ) -> Rect {
        let color = if matches!(self.state, State::Unavailable) {
            kit::ORANGE
        } else {
            ink
        };
        // On the title's line, however tall the header is.
        let size = vec2(self.width(ui), 20.);
        let (rect, button) = ui
            .allocate_ui_with_layout(
                vec2(size.x, ui.available_height()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    ui.add_space(header_buttons::TITLE_LINE - size.y / 2.);
                    ui.allocate_exact_size(size, Sense::click())
                },
            )
            .inner;
        let button = crate::ui::accessibility::label(button, tr!("Price scale currency"))
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&button));
        if open || button.hovered() {
            ui.painter()
                .rect_filled(rect, 4., color.gamma_multiply(0.12));
        }
        let text = kit::galley(ui, &self.words(), FONT, kit::MEDIUM, color, f32::INFINITY);
        ui.painter().galley(
            pos2(rect.left() + BEFORE, rect.center().y - text.size().y / 2.),
            text,
            color,
        );
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.right_center() - vec2(6., 0.), vec2(8., 8.)),
            Icon::ChevronDown,
            color,
        );
        if !open && !button.clicked() {
            button.on_hover_ui(|ui| {
                ui.label(self.note());
            });
            return rect;
        }
        let native = tr!("Original currency");
        let apply = (multiple && matches!(self.state, State::Converted(_)))
            .then(|| tr!("Apply {currency} to charts…", currency = self.code()));
        let restore = multiple.then(|| tr!("Restore original currencies…"));
        let mut rows: Vec<(&str, Option<&str>)> = Vec::with_capacity(FIAT.len() + 2);
        rows.push((native, self.from.map(Fiat::code)));
        for unit in FIAT {
            if self.from.is_some_and(|from| from != unit) {
                rows.push((unit.display_name(), Some(unit.code())));
            }
        }
        let unit_count = rows.len();
        for label in [apply.as_deref(), restore].into_iter().flatten() {
            rows.push((label, None));
        }
        kit::fitted_menu_rows(ui, &button, egui::RectAlign::BOTTOM_END, &rows, |ui| {
            kit::menu_heading(ui, tr!("Price scale currency"));
            for (index, &(title, shortcut)) in rows[..unit_count].iter().enumerate() {
                let choice = DisplayCurrency(if index == 0 {
                    None
                } else {
                    shortcut.and_then(Fiat::of_code)
                });
                let checked = if index == 0 {
                    self.display.is_native() || self.display.0 == self.from
                } else {
                    self.display == choice
                };
                let row = kit::menu_row(
                    ui,
                    kit::MenuRow {
                        checked,
                        shortcut,
                        ..kit::MenuRow::new(title)
                    },
                );
                if row.clicked() {
                    action.display_currency = Some(choice);
                    ui.close();
                }
                if index == 0 {
                    kit::menu_separator(ui);
                }
            }
            if self.from.is_some() {
                kit::menu_separator(ui);
            }
            if multiple {
                if let Some(label) = apply.as_deref()
                    && kit::menu_row(ui, kit::MenuRow::new(label)).clicked()
                {
                    action.apply_currency = Some(self.display);
                    ui.close();
                }
                if let Some(label) = restore
                    && kit::menu_row(ui, kit::MenuRow::new(label)).clicked()
                {
                    action.apply_currency = Some(DisplayCurrency::default());
                    ui.close();
                }
                kit::menu_separator(ui);
            }
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(kit::text(
                            self.note(),
                            kit::size::SUBHEADLINE,
                            kit::MEDIUM,
                            theme::text_secondary(),
                        ))
                        .wrap(),
                    );
                    if self.from.is_some() {
                        ui.add_space(4.);
                        ui.add(
                            egui::Label::new(kit::text(
                                tr!("Display only. Orders and alerts keep their original units."),
                                kit::size::SUBHEADLINE,
                                kit::REGULAR,
                                theme::text_secondary(),
                            ))
                            .wrap(),
                        );
                    }
                });
        });
        rect
    }
}
