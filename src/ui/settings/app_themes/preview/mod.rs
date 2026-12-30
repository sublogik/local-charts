//! A small read-only sample of the focused chart, in the current app palette.
//! It owns just the visible tail needed to paint. There is no feed, timer or cache.
use crate::i18n::tr;
use crate::model::app_theme::AppColor;
use crate::model::chart::{moment_format, name_mark};
use crate::model::tab::title::{self, Detail, TabChart, TabTitleStyle};
use crate::model::timezone;
use crate::model::watchlist::quote::{Direction, WatchlistQuote, market_price_text};
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Color32, Rect, Stroke, Ui, pos2, vec2};
use local_charts_market_core::{Kline, Timeframe};

pub struct Preview {
    tab: TabChart,
    timeframe: Timeframe,
    candles: Vec<Kline>,
    pub(crate) quote: Option<WatchlistQuote>,
}

impl Preview {
    pub(crate) fn new(tab: TabChart, timeframe: Timeframe, visible: &[Kline]) -> Self {
        let start = visible.len().saturating_sub(86);
        let candles = visible[start..]
            .iter()
            .filter(|bar| {
                [bar.open, bar.high, bar.low, bar.close]
                    .iter()
                    .all(|price| price.is_finite())
                    && bar.low <= bar.open.min(bar.close)
                    && bar.high >= bar.open.max(bar.close)
            })
            .cloned()
            .collect();
        Self {
            tab,
            timeframe,
            candles,
            quote: None,
        }
    }

    fn price(&self, value: f64) -> String {
        market_price_text(self.tab.source, &self.tab.symbol, value)
    }

    fn tab_title(&self, style: TabTitleStyle) -> String {
        let segments = title::compose(style, &self.tab, self.quote.as_ref(), Detail::Layout);
        let mut text = segments.text;
        if let Some(price) = segments.price.filter(|p| !p.stale) {
            text.push_str("   ");
            text.push_str(&price.price);
            if let Some(change) = price.change {
                text.push_str("  ");
                text.push_str(&change);
            }
        }
        if let Some(layout) = segments.layout {
            text.push_str(" / ");
            text.push_str(&layout);
        }
        text
    }

    fn time(&self, ms: i64) -> String {
        let grid = self.tab.source.market_grid(&self.tab.symbol);
        let offset = timezone::active_timezone().chart_offset_secs(grid, ms);
        let seconds = ms.div_euclid(1000) + offset;
        let format = moment_format::active();
        if self.timeframe.is_intraday() {
            let day = seconds.rem_euclid(86_400) as u32;
            format.time_text(
                day / 3600,
                day / 60 % 60,
                (self.timeframe.nominal_ms() < 60_000).then_some(day % 60),
            )
        } else {
            let (year, month, day) =
                local_charts_market_core::calendar::civil_from_days(seconds.div_euclid(86_400));
            format.date_text(year, month, day)
        }
    }
}

pub(in crate::ui::settings) fn show(ui: &mut Ui, data: Option<&Preview>, style: TabTitleStyle) {
    let width = ui.available_width();
    let height = if data.is_none_or(|chart| chart.candles.is_empty()) {
        74.
    } else {
        (width * 0.42).clamp(185., 240.)
    };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let paint = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    let ink = theme::color(AppColor::ChartText);
    let background = theme::color(AppColor::ChartBackground);
    paint.rect_filled(rect, 7., background);
    paint.rect_stroke(
        rect,
        7.,
        Stroke::new(1., theme::separator()),
        egui::StrokeKind::Inside,
    );
    let Some((chart, last)) = data.and_then(|d| d.candles.last().map(|bar| (d, bar))) else {
        let hint = if data.is_some() {
            tr!("The preview chart has no bars yet.")
        } else {
            tr!("No market in focus")
        };
        let message = kit::paragraph(ui, hint, kit::size::BODY, kit::REGULAR, ink, width - 24.);
        paint.galley(rect.center() - message.size() * 0.5, message, ink);
        return;
    };
    let tab = rect.shrink(1.).with_max_y(rect.top() + 30.);
    paint.rect_filled(
        tab,
        egui::CornerRadius {
            nw: 6,
            ne: 6,
            ..Default::default()
        },
        theme::color(AppColor::TabStrip),
    );
    icons::paint(
        &paint,
        Rect::from_center_size(pos2(tab.left() + 17., tab.center().y), vec2(15., 15.)),
        Icon::ChartLine,
        theme::text_secondary(),
    );
    let strip = kit::galley(
        ui,
        &chart.tab_title(style),
        kit::size::CALLOUT,
        kit::MEDIUM,
        theme::text_primary(),
        width - 48.,
    );
    paint.galley(
        pos2(tab.left() + 34., tab.center().y - strip.size().y / 2.),
        strip,
        theme::text_primary(),
    );

    let quote = title::price_block(chart.tab.source, &chart.tab.symbol, chart.quote.as_ref())
        .filter(|q| !q.stale);
    let close = quote
        .as_ref()
        .map_or_else(|| chart.price(last.close), |q| q.price.clone());
    let y = tab.bottom() + 17.;
    let mut edge = rect.right() - 12.;
    if let Some(quote) = quote
        && let Some(change) = quote.change
    {
        let color = match quote.direction {
            Direction::Up => theme::up(),
            Direction::Down => theme::down(),
            Direction::Flat => ink,
        };
        let label = kit::digits(
            ui,
            &change,
            kit::size::CALLOUT,
            kit::SEMIBOLD,
            color,
            width * 0.23,
        );
        edge -= label.size().x;
        paint.galley(pos2(edge, y - label.size().y / 2.), label, color);
        edge -= 10.;
    }
    let price = kit::digits(ui, &close, kit::size::BODY, kit::SEMIBOLD, ink, width * 0.3);
    edge -= price.size().x;
    let title = format!("{}   ·   {}", chart.tab.title, chart.timeframe.label());
    let label = kit::galley(
        ui,
        &title,
        kit::size::BODY,
        kit::SEMIBOLD,
        ink,
        edge - rect.left() - 24.,
    );
    paint.galley(pos2(rect.left() + 12., y - label.size().y / 2.), label, ink);
    paint.galley(pos2(edge, y - price.size().y / 2.), price, ink);

    let area = rect
        .shrink(2.)
        .with_min_y(tab.bottom() + 35.)
        .with_max_y(rect.bottom() - 24.);
    plot(ui, &paint, area, chart, last);
}

fn plot(ui: &Ui, paint: &egui::Painter, area: Rect, chart: &Preview, last: &Kline) {
    let width = area.width();
    let ink = theme::color(AppColor::ChartText);
    let grid = theme::color(AppColor::ChartGrid);
    let close = chart.price(last.close);
    let bars = &chart.candles;
    let high = bars
        .iter()
        .map(|c| c.high)
        .fold(f64::NEG_INFINITY, f64::max);
    let low = bars.iter().map(|c| c.low).fold(f64::INFINITY, f64::min);
    let range = high - low;
    if !range.is_finite() {
        return;
    }
    let volume = bars
        .iter()
        .map(|c| c.volume)
        .filter(|v| v.is_finite())
        .fold(0_f64, f64::max);
    let color = |bar: &Kline| {
        theme::color(if bar.is_up() {
            AppColor::CandleUp
        } else {
            AppColor::CandleDown
        })
    };
    let tick = |text: &str, color: Color32| {
        kit::digits(
            ui,
            text,
            kit::size::CAPTION + 0.5,
            kit::REGULAR,
            color,
            width * 0.4,
        )
    };
    let axis = [high, low, last.close]
        .into_iter()
        .map(|v| tick(&chart.price(v), ink).size().x)
        .fold(0_f32, f32::max)
        + 14.;
    let plot = area.with_max_x(area.right() - axis);
    let prices = plot.shrink2(vec2(0., 8.)).with_max_y(
        plot.bottom()
            - if volume > 0. {
                plot.height() * 0.17
            } else {
                8.
            },
    );
    let y = |value: f64| {
        if range > 0. {
            prices.bottom() - ((value - low) / range) as f32 * prices.height()
        } else {
            prices.center().y
        }
    };
    let step = (plot.width() - 8.) / bars.len() as f32;
    let bar_width = (step * 0.72).clamp(1., 12.);
    let x = |i: usize| plot.left() + 4. + (i as f32 + 0.5) * step;
    let current_y = y(last.close);
    for part in 0..=3 {
        let price = low + range * (part as f64 / 3.);
        let at = y(price);
        paint.hline(plot.x_range(), at, Stroke::new(1., grid));
        if (current_y - at).abs() > 17. {
            let label = tick(&chart.price(price), ink);
            paint.galley(
                pos2(plot.right() + 6., at - label.size().y / 2.),
                label,
                ink,
            );
        }
    }
    let mut next = plot.left();
    for (index, bar) in bars.iter().enumerate() {
        let at = x(index);
        if at >= next {
            let label = tick(&chart.time(bar.open_time), ink);
            if at + label.size().x < plot.right() {
                paint.vline(at, plot.y_range(), Stroke::new(1., grid));
                next = at + label.size().x + 25.;
                paint.galley(pos2(at, plot.bottom() + 4.), label, ink);
            }
        }
        let c = color(bar);
        paint.vline(at, y(bar.high)..=y(bar.low), Stroke::new(1., c));
        let body = Rect::from_center_size(
            pos2(at, (y(bar.open) + y(bar.close)) / 2.),
            vec2(bar_width, (y(bar.open) - y(bar.close)).abs().max(1.)),
        );
        paint.rect_filled(body, 0., c);
        if volume > 0. && bar.volume.is_finite() && bar.volume > 0. {
            let h = (bar.volume / volume) as f32 * plot.height() * 0.14;
            paint.rect_filled(
                Rect::from_min_size(
                    pos2(at - bar_width / 2., plot.bottom() - h),
                    vec2(bar_width, h),
                ),
                0.,
                theme::with_alpha(c, 0.46),
            );
        }
    }
    if name_mark::shown() {
        let mark = kit::galley(
            ui,
            crate::build_info::PICTURE_NAME,
            kit::size::SUBHEADLINE,
            kit::MEDIUM,
            theme::with_alpha(ink, 0.55),
            plot.width() - 8.,
        );
        paint.galley(
            pos2(plot.left() + 6., plot.bottom() - mark.size().y - 2.),
            mark,
            ink,
        );
    }
    let last_ink = color(last);
    paint.hline(
        plot.x_range(),
        current_y,
        Stroke::new(1., theme::with_alpha(last_ink, 0.55)),
    );
    let tag = Rect::from_min_size(pos2(plot.right(), current_y - 9.), vec2(axis, 18.));
    paint.rect_filled(tag, 3., last_ink);
    let tag_text = tick(&close, theme::text_on(last_ink));
    paint.galley(
        tag.center() - tag_text.size() / 2.,
        tag_text,
        theme::text_on(last_ink),
    );
}

#[cfg(test)]
pub(in crate::ui::settings) fn sample() -> Preview {
    let tab = TabChart {
        source: local_charts_market_core::DataSource::Alpaca,
        symbol: "DEMO".into(),
        title: "DEMO".into(),
        layout: Some("Example".into()),
        custom_title: None,
    };
    let mut price = 75.0;
    let bars: Vec<_> = (0..100)
        .map(|n| {
            let open_time = 1_700_000_000_000 + n * 60_000;
            let open = price;
            let phase = n as f64;
            price += 0.07 + (phase / 4.2).cos() * 0.23 + (phase * 2.9).sin() * 0.4;
            Kline {
                open_time,
                close_time: open_time + 59_999,
                open,
                close: price,
                high: price.max(open) + 0.14,
                low: price.min(open) - 0.11,
                volume: 300. + 80. * (phase * 1.15).cos() + 175. * (phase * 0.17).sin(),
            }
        })
        .collect();
    let mut chart = Preview::new(tab, Timeframe::MINUTE_1, &bars);
    chart.quote = Some(WatchlistQuote {
        last: Some(price),
        change: Some(price - 78.),
        change_percent: Some((price / 78. - 1.) * 100.),
        freshness: crate::model::watchlist::quote::Freshness::Live,
        ..Default::default()
    });
    chart
}

#[cfg(test)]
mod tests;
