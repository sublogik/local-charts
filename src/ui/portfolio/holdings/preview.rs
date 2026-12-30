//! A glance at the selected listing. One outstanding request per selection.
//! Changing markets drops its receiver, so a late reply cannot paint another
//! asset's chart. Candle prices are in the market currency, not the ledger's.
use super::chart_symbol;
use crate::i18n::tr;
use crate::model::indicators::ema;
use crate::model::portfolio::{PortfolioAsset, PortfolioCurrency};
use crate::service::discovery::trend::Fetch;
use crate::service::notify::Notify;
use crate::service::system::timezone::local_utc_offset_secs;
use crate::service::work_queue::{self, Pending};
use crate::ui::{kit, theme};
use eframe::egui::{self, Align2, Color32, Rect, Stroke, Ui, pos2, vec2};
use local_charts_market::error::ErrorKind;
use local_charts_market_core::{InstrumentId, Kline, Timeframe};
use std::time::{Duration, Instant};

const REST: Duration = Duration::from_millis(150);
const REFRESH: Duration = Duration::from_secs(60);

struct Series {
    bars: Vec<Kline>,
    averages: [Vec<Option<f64>>; 2],
    timeframe: Timeframe,
}

impl Series {
    fn read(id: &InstrumentId, fetch: Fetch) -> Option<Self> {
        let read = |frame| fetch(id.source, &id.symbol, frame, 128);
        let mut timeframe = Timeframe::MINUTE_3;
        let bars = match read(timeframe) {
            Ok(bars) if !bars.is_empty() => bars,
            Err(e) if !matches!(e.kind, ErrorKind::Unsupported { .. }) => return None,
            _ => {
                timeframe = Timeframe::DAY_1;
                read(timeframe).ok()?
            }
        };
        if bars.is_empty()
            || bars.iter().any(|b| {
                [b.open, b.high, b.low, b.close, b.volume]
                    .iter()
                    .any(|n| !n.is_finite())
                    || b.low > b.open.min(b.close)
                    || b.high < b.open.max(b.close)
            })
        {
            return None;
        }
        Some(Self {
            averages: [ema(&bars, 9), ema(&bars, 21)],
            bars,
            timeframe,
        })
    }
}

pub(super) struct Preview {
    market: Option<InstrumentId>,
    target: crate::ui::portfolio::repaint::Destination,
    pending: Option<Pending<Option<Series>>>,
    series: Option<Series>,
    due: Instant,
    answered: bool,
    pub(super) fetch: Fetch,
}
impl Default for Preview {
    fn default() -> Self {
        #[cfg(not(test))]
        let fetch = crate::service::glance_klines;
        #[cfg(test)]
        let fetch: Fetch = |_, _, _, _| Ok(Vec::new());
        Self {
            market: None,
            target: Default::default(),
            pending: None,
            series: None,
            due: Instant::now(),
            answered: false,
            fetch,
        }
    }
}

impl Preview {
    #[cfg(test)]
    pub(super) fn seed(&mut self, asset: &PortfolioAsset, fetch: Fetch) {
        self.fetch = fetch;
        let id = InstrumentId::new(asset.source, chart_symbol(asset).unwrap());
        self.series = Some(Series::read(&id, fetch).unwrap());
        self.market = Some(id);
        self.due = Instant::now() + REFRESH;
        self.answered = true;
    }

    fn select(&mut self, market: Option<InstrumentId>, now: Instant) {
        if self.market != market {
            self.pending = None;
            self.series = None;
            self.answered = false;
            self.market = market;
            self.due = now + REST;
        }
    }
    fn update(&mut self, ctx: &egui::Context) {
        self.target.follow(ctx.viewport_id());
        let Some(id) = &self.market else {
            return;
        };
        let now = Instant::now();
        if let Some(pending) = &mut self.pending {
            let Some(answer) = pending.poll_or(|| None) else {
                return;
            };
            self.series = answer;
            self.answered = true;
            self.pending = None;
            self.due = now + REFRESH;
        }
        if now < self.due {
            ctx.request_repaint_after(self.due - now);
            return;
        }
        let fetch = self.fetch;
        let market = id.clone();
        let ctx = ctx.clone();
        let target = self.target.clone();
        let wake = Notify::new(move || target.repaint(&ctx));
        self.pending = Some(work_queue::start_for_market(
            id.source,
            &id.symbol,
            Some(wake),
            move || Series::read(&market, fetch),
        ));
    }

    pub(super) fn show(&mut self, ui: &mut Ui, asset: &PortfolioAsset, hidden: bool, rect: Rect) {
        let market = chart_symbol(asset)
            .filter(|_| !hidden)
            .map(|symbol| InstrumentId::new(asset.source, symbol));
        self.select(market, Instant::now());
        if ui.is_rect_visible(rect) {
            self.update(ui.ctx());
        }
        if let Some(series) = &self.series {
            paint(ui, rect, series, asset.quote_currency);
        } else if !self.answered && self.market.is_some() {
            kit::loading::message(ui, rect, tr!("Loading prices…"));
        } else {
            let reason = if hidden {
                tr!("Values hidden")
            } else {
                tr!("History Unavailable")
            };
            let words = kit::galley(
                ui,
                reason,
                kit::size::BODY,
                kit::REGULAR,
                theme::text_secondary(),
                rect.width(),
            );
            ui.painter().galley(
                rect.center() - words.size() / 2.,
                words,
                theme::text_secondary(),
            );
        }
    }
}

fn paint(ui: &Ui, rect: Rect, series: &Series, currency: PortfolioCurrency) {
    let area = rect.with_max_y(rect.bottom() - 38.);
    let chart = area.shrink2(vec2(6., 8.));
    let painter = ui.painter_at(rect);
    painter.rect_filled(area, 0., theme::background());
    let axis = (area.width() * 0.21).clamp(60., 96.);
    let plot = chart.with_max_x(chart.right() - axis);
    let limit = (plot.width() / 2.5).clamp(8., 100.) as usize;
    let start = series.bars.len().saturating_sub(limit);
    let bars = &series.bars[start..];
    let last = bars.last().expect("only nonempty series are painted");
    let low = bars.iter().map(|bar| bar.low).fold(f64::INFINITY, f64::min);
    let high = bars
        .iter()
        .map(|bar| bar.high)
        .fold(f64::NEG_INFINITY, f64::max);
    let volume = bars.iter().map(|bar| bar.volume).fold(0., f64::max);
    let bottom = if volume > 0. {
        plot.bottom() - plot.height() * 0.17
    } else {
        plot.bottom()
    };
    let prices = plot.with_max_y(bottom).shrink2(vec2(0., 7.));
    let y = |price: f64| {
        if low == high {
            prices.center().y
        } else {
            prices.bottom() - ((price - low) / (high - low)) as f32 * prices.height()
        }
    };
    let step = plot.width() / bars.len() as f32;
    let x = |index: usize| plot.left() + (index as f32 + 0.5) * step;
    let tag = Rect::from_center_size(
        pos2(plot.right() + axis / 2., y(last.close)),
        vec2(axis, 19.),
    );
    let grid = Stroke::new(1., theme::ink(19));
    for i in 0..=5 {
        painter.vline(
            plot.left() + plot.width() * i as f32 / 5.,
            plot.y_range(),
            grid,
        );
        let price = low + (high - low) * i as f64 / 5.;
        if i > 0 && low == high {
            continue;
        }
        let at = y(price);
        painter.hline(plot.x_range(), at, grid);
        if (at - tag.center().y).abs() > 18. {
            let label = kit::galley_fitted(
                ui,
                &currency.format_price(price),
                kit::size::CAPTION,
                kit::REGULAR,
                theme::text_secondary(),
                axis - 6.,
            );
            painter.galley(
                pos2(chart.right() - label.size().x, at - label.size().y / 2.),
                label,
                theme::text_secondary(),
            );
        }
    }
    let color = |bar: &Kline| {
        if bar.is_up() {
            theme::up()
        } else {
            theme::down()
        }
    };
    let half = (step * 0.32).clamp(0.65, 5.);
    for (i, bar) in bars.iter().enumerate() {
        let x = x(i);
        let ink = color(bar);
        painter.vline(x, y(bar.high)..=y(bar.low), Stroke::new(1., ink));
        let top = y(bar.open.max(bar.close));
        let base = y(bar.open.min(bar.close)).max(top + 1.);
        painter.rect_filled(
            Rect::from_min_max(pos2(x - half, top), pos2(x + half, base)),
            0.,
            ink,
        );
        if volume > 0. && bar.volume > 0. {
            let height = (plot.height() * 0.15 * (bar.volume / volume) as f32).max(1.);
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(x - half, plot.bottom() - height),
                    vec2(2. * half, height),
                ),
                0.,
                ink.gamma_multiply(0.46),
            );
        }
    }
    let lines = ui.painter_at(plot.with_max_y(bottom));
    for (values, ink) in series
        .averages
        .iter()
        .zip([theme::ORANGE, theme::text_secondary()])
    {
        let points: Vec<_> = values[start..]
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.map(|p| pos2(x(i), y(p))))
            .collect();
        if points.len() > 1 {
            lines.add(egui::Shape::line(points, Stroke::new(1.1, ink)));
        }
    }
    let ink = color(last);
    painter.extend(egui::Shape::dashed_line(
        &[pos2(plot.left(), tag.center().y), tag.left_center()],
        Stroke::new(1., ink.gamma_multiply(0.65)),
        3.,
        4.,
    ));
    painter.rect_filled(tag, 3., ink);
    let label = kit::galley_fitted(
        ui,
        &currency.format_price(last.close),
        kit::size::SUBHEADLINE,
        kit::SEMIBOLD,
        theme::text_on(ink),
        axis - 6.,
    );
    painter.galley(tag.center() - label.size() / 2., label, theme::text_on(ink));
    // The native candle close and time can differ from the live, converted
    // quote in the heading. Label both its currency and actual interval.
    let line = rect.with_min_y(area.bottom()).shrink2(vec2(5., 0.));
    let caption = format!("{}  ·  {}", currency.code(), series.timeframe.label());
    let time =
        kit::time_text::date_time_text(last.open_time, local_utc_offset_secs(last.open_time));
    for (value, anchor, room) in [
        (&caption, Align2::LEFT_CENTER, 0.39),
        (&time, Align2::RIGHT_CENTER, 0.6),
    ] {
        let words = kit::galley_fitted(
            ui,
            value,
            kit::size::SUBHEADLINE,
            kit::REGULAR,
            theme::text_secondary(),
            line.width() * room,
        );
        painter.galley(
            anchor.align_size_within_rect(words.size(), line).min,
            words,
            Color32::PLACEHOLDER,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::DataSource;
    #[test]
    fn changing_the_listing_drops_the_old_chart_and_late_results() {
        let mut preview = Preview::default();
        let now = Instant::now();
        let instrument = |symbol: &str| Some(InstrumentId::new(DataSource::Binance, symbol));
        preview.select(instrument("BTCUSDT"), now);
        let (sender, receiver) = std::sync::mpsc::channel();
        preview.pending = Some(Pending::from_receiver(receiver));
        preview.answered = true;
        preview.select(instrument("ETHUSDT"), now);
        assert!(
            sender.send(None).is_err(),
            "the previous market cannot deliver a reply"
        );
        assert!(!preview.answered);
        preview.select(None, now);
        assert!(preview.market.is_none());
    }
}
