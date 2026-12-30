//! A compact trail on the list and the same observations at reading size.
use super::*;
use crate::model::watchlist::quote::{market_change_text, market_price_text};
use egui::{Color32, Galley, Shape, Stroke, pos2};
use std::sync::Arc;

pub(super) const WIDTH: f32 = 92.;

fn color(data: &Reaction<'_>) -> Color32 {
    if data.last > data.at {
        theme::up()
    } else if data.last < data.at {
        theme::down()
    } else {
        theme::text_secondary()
    }
}

fn percent(data: &Reaction<'_>) -> String {
    if data.percent.abs() < 0.005 {
        "0.00%".into()
    } else {
        format!("{:+.2}%", data.percent)
    }
}

/// Only a visible row keeps its percentage layout. The trail is drawn directly
/// from this frame's bars so corrections inside the interval are never missed.
pub(super) struct Move {
    percent: f64,
    delayed: bool,
    ink: Color32,
    label: Arc<Galley>,
}

pub(super) fn row(ui: &Ui, rect: Rect, data: &Reaction<'_>, cached: &mut Option<Move>) {
    let mut area = rect.with_min_x(rect.right() - WIDTH).shrink2(vec2(7., 3.));
    let y = area.top() + 7.;
    if data.prices.delayed {
        let badge = kit::paint_delay_badge(ui, ui.painter(), area.left(), y);
        area.min.x = badge.right() + 2.;
    }
    let ink = color(data);
    if cached.as_ref().is_none_or(|m| {
        m.percent != data.percent || m.delayed != data.prices.delayed || m.ink != ink
    }) {
        *cached = Some(Move {
            percent: data.percent,
            delayed: data.prices.delayed,
            ink,
            label: kit::galley_fitted(
                ui,
                &percent(data),
                kit::size::CAPTION,
                kit::SEMIBOLD,
                ink,
                area.width(),
            ),
        });
    }
    let label = &cached.as_ref().unwrap().label;
    ui.painter().galley(
        pos2(area.right() - label.size().x, y - label.size().y * 0.5),
        label.clone(),
        ink,
    );
    plot(ui, area.with_min_y(y + 9.), data);
}

/// Name the chart even on a story tagged with multiple listings.
pub(super) fn heading(ui: &mut Ui, data: &Reaction<'_>) {
    ui.horizontal(|ui| {
        ui.add_space(5.);
        ui.label(kit::text(
            data.prices.topic.ticker().unwrap_or_default(),
            kit::size::SUBHEADLINE,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        ui.label(kit::text(
            kit::time_text::clock_time_seconds(Some(data.close_ms)),
            kit::size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(4.);
            ui.label(kit::text(
                tr!("Since publication"),
                kit::size::CAPTION,
                kit::MEDIUM,
                theme::text_secondary(),
            ));
        });
    });
    kit::divider(ui);
}

pub(super) fn figures(ui: &mut Ui, data: &Reaction<'_>) {
    let market = &data.prices.instrument;
    let price = |v| market_price_text(market.source, &market.symbol, v);
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            data.prices.topic.ticker().unwrap_or_default(),
            kit::size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        let local = data.close_ms
            + crate::service::system::timezone::local_utc_offset_secs(data.close_ms) * 1_000;
        ui.label(kit::text(
            kit::time_text::date_text(local),
            kit::size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        ui.label(kit::text(
            kit::time_text::time_text(local),
            kit::size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        if data.prices.delayed {
            ui.label(kit::text(
                tr!("Delayed"),
                kit::size::CAPTION,
                kit::MEDIUM,
                kit::ORANGE,
            ));
        }
    });
    ui.columns(3, |columns| {
        for (ui, label) in columns.iter_mut().zip([
            tr!("At publication"),
            tr!("Latest"),
            tr!("Since publication"),
        ]) {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.label(kit::text(
                    label,
                    kit::size::CAPTION,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            });
        }
    });
    ui.columns(3, |columns| {
        let change = market_change_text(market.source, &market.symbol, data.last - data.at);
        for (ui, (value, ink)) in columns.iter_mut().zip([
            (price(data.at), theme::text_primary()),
            (price(data.last), theme::text_primary()),
            (format!("{change} ({})", percent(data)), color(data)),
        ]) {
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.label(kit::text(value, kit::size::BODY, kit::SEMIBOLD, ink));
            });
        }
    });
}

pub(super) fn reader(ui: &mut Ui, prices: &Prices, snap: &Snapshot, row: &Headline) {
    let Some(data) = prices.reaction(snap, row) else {
        if let Some(at) = prices.publication(snap, row) {
            let market = &prices.instrument;
            ui.horizontal_wrapped(|ui| {
                ui.label(kit::text(
                    prices.topic.ticker().unwrap_or_default(),
                    kit::size::BODY,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                ));
                ui.label(kit::text(
                    tr!("At publication"),
                    kit::size::CAPTION,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
                ui.label(kit::text(
                    market_price_text(market.source, &market.symbol, at),
                    kit::size::BODY,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                ));
            });
        }
        return;
    };
    egui::Frame::NONE
        .inner_margin(8.)
        .corner_radius(5.)
        .stroke(Stroke::new(1., theme::border()))
        .show(ui, |ui| {
            figures(ui, &data);
            let height = if ui.available_width() >= 440. {
                110.
            } else {
                48.
            };
            let (area, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
            plot(ui, area, &data);
        });
}

/// The first point is the exact opening observation. Every other point
/// is an actual close, sampled at most once per horizontal pixel.
fn plot(ui: &Ui, area: Rect, data: &Reaction<'_>) {
    let area = area.shrink(2.);
    if !area.is_positive() || !ui.is_rect_visible(area) {
        return;
    }
    let n = data.bars.len();
    let count = n.min(area.width().clamp(1., 512.) as usize);
    let samples = (0..=count).map(|i| {
        let index = i * n / count;
        (
            index,
            if index == 0 {
                data.at
            } else {
                data.bars[index - 1].close
            },
        )
    });
    let (low, high) = samples
        .clone()
        .fold((data.at, data.at), |(low, high), (_, p)| {
            (low.min(p), high.max(p))
        });
    let line: Vec<_> = samples
        .map(|(index, p)| {
            let y = if high == low {
                0.5
            } else {
                ((p - low) / (high - low)) as f32
            };
            pos2(
                area.left() + area.width() * index as f32 / n as f32,
                area.bottom() - area.height() * y,
            )
        })
        .collect();
    let ink = color(data);
    let painter = ui.painter_at(area.expand(2.));
    painter.hline(
        area.x_range(),
        line[0].y,
        Stroke::new(0.75, theme::border()),
    );
    painter.circle_filled(*line.last().unwrap(), 2., ink);
    painter.add(Shape::line(line, Stroke::new(1.35, ink)));
}
