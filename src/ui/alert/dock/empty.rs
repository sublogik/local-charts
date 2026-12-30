//! First alert in the narrow panel. The picture uses the focused chart's
//! own candles, with the bell at the last close.
use super::{Action, Destination};
use crate::i18n::tr;
use crate::ui::{
    icons::{self, Icon},
    kit::{self, hints},
    shortcut, theme,
};
use eframe::egui::{self, Align, Layout, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};
use local_charts_market_core::Kline;

pub(super) fn show(
    ui: &mut Ui,
    candles: &[Kline],
    unavailable: Option<&str>,
    action: &mut Option<Action>,
) {
    let add = tr!("Create Alert");
    let script = tr!("Create Script Alert");
    let pair =
        kit::neutral_button_width(ui, add, 0.) + kit::neutral_button_width(ui, script, 0.) + 8.;
    let beside = pair + 16. <= ui.available_width();
    let message = unavailable.unwrap_or(tr!(
        "Choose a price on a chart and get notified when the market reaches it."
    ));
    let detail = kit::centered_paragraph(
        ui,
        message,
        if !beside && ui.available_height() < 150. {
            kit::size::SUBHEADLINE
        } else {
            kit::size::CALLOUT
        },
        kit::REGULAR,
        theme::text_secondary(),
        (ui.available_width() - 32.).clamp(1., 300.),
    );
    // The minimum window still has to leave both actions reachable below a
    // wrapped message. Give them the kit's smaller control size before scrolling.
    let normal = 84. + detail.size().y + if beside { 0. } else { 40. };
    let compact = ui.available_height() < normal;
    let (height, gap) = if compact { (24., 5.) } else { (32., 8.) };
    let buttons = if beside { height } else { height * 2. + gap };
    let required = if compact {
        35. + detail.size().y + buttons
    } else {
        normal
    };
    let mut spare = (ui.available_height() - required).max(0.);
    let shortcut = shortcut::ADD_ALERT.label();
    let keys = [shortcut.as_str()];
    let hint = [hints::Hint::new(
        &keys,
        tr!("Open the alert editor from the chart"),
    )];
    let hint_width = hints::hints_width(ui, &hint, kit::size::SUBHEADLINE);
    let show_hint = unavailable.is_none()
        && !shortcut.is_empty()
        && hint_width <= ui.available_width() - 16.
        && spare >= 132.;
    if show_hint {
        spare -= 32.;
    }
    let art = if spare >= 78. { spare.min(138.) } else { 0. };
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space((spare - art) * 0.5);
            if art > 0. {
                let (rect, _) = ui
                    .allocate_exact_size(vec2(ui.available_width().min(300.), art), Sense::hover());
                illustration(ui, rect.shrink2(vec2(16., 15.)), candles);
            }
            ui.label(kit::text(
                tr!("No alerts yet"),
                if compact {
                    kit::size::HEADLINE
                } else {
                    kit::size::TITLE2
                },
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.add_space(if compact { 3. } else { 5. });
            let (r, _) = ui.allocate_exact_size(detail.size(), Sense::hover());
            ui.painter()
                .galley(r.center_top(), detail, theme::text_secondary());
            ui.add_space(if compact { 6. } else { 14. });
            let layout = if beside {
                Layout::left_to_right(Align::Center)
            } else {
                Layout::top_down(Align::Center)
            };
            let size = if beside {
                vec2(pair, buttons)
            } else {
                vec2(ui.available_width(), buttons)
            };
            ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.spacing_mut().item_spacing = vec2(8., gap);
                let mut button = |label, icon, primary, enabled| {
                    if compact {
                        kit::push_button(ui, Some(icon), label, enabled)
                    } else {
                        kit::neutral_button(ui, label, primary, enabled, false, 0.)
                    }
                    .clicked()
                };
                if button(add, Icon::Plus, true, unavailable.is_none()) {
                    *action = Some(Action::Create);
                }
                if button(script, Icon::AngleBrackets, false, true) {
                    *action = Some(Action::Open(Destination::CreateScript));
                }
            });
            if show_hint {
                ui.add_space(12.);
                let (rect, _) = ui.allocate_exact_size(vec2(hint_width, 20.), Sense::hover());
                hints::hint_row(ui, rect, Vec::from(hint), kit::size::SUBHEADLINE, &[]);
            }
        });
    });
}

fn illustration(ui: &Ui, area: Rect, candles: &[Kline]) {
    let bars = &candles[candles.len().saturating_sub(28)..];
    let painter = ui.painter();
    let ink = theme::text_secondary();
    let low = bars.iter().map(|bar| bar.low).fold(f64::INFINITY, f64::min);
    let high = bars
        .iter()
        .map(|bar| bar.high)
        .fold(f64::NEG_INFINITY, f64::max);
    if bars.len() < 2 || area.width() < 56. || !(high - low).is_finite() || high <= low {
        icons::paint(
            painter,
            Rect::from_center_size(area.center(), vec2(26., 26.)),
            Icon::Bell,
            ink,
        );
        return;
    }
    for step in 1..5 {
        let t = step as f32 / 5.;
        painter.hline(
            area.x_range(),
            egui::lerp(area.y_range(), t),
            (1., theme::separator()),
        );
        painter.vline(
            egui::lerp(area.x_range(), t),
            area.y_range(),
            (1., theme::separator()),
        );
    }
    let y = |price: f64| egui::lerp(area.y_range(), ((high - price) / (high - low)) as f32);
    let step = (area.width() - 32.) / bars.len() as f32;
    for (i, bar) in bars.iter().enumerate() {
        let x = area.left() + (i as f32 + 0.5) * step;
        let color = if bar.close >= bar.open {
            theme::up()
        } else {
            theme::down()
        };
        painter.vline(x, y(bar.high)..=y(bar.low), (1., color));
        let (open, close) = (y(bar.open), y(bar.close));
        let body = Rect::from_center_size(
            pos2(x, (open + close) / 2.),
            vec2((step * 0.72).min(6.), (open - close).abs().max(1.)),
        );
        painter.rect_filled(body, 0., color);
    }
    let level = y(bars[bars.len() - 1].close);
    painter.extend(Shape::dashed_line(
        &[pos2(area.left(), level), pos2(area.right() - 24., level)],
        Stroke::new(1., ink),
        4.,
        4.,
    ));
    icons::paint(
        painter,
        Rect::from_center_size(pos2(area.right() - 10., level), vec2(18., 18.)),
        Icon::Bell,
        theme::text_primary(),
    );
}
