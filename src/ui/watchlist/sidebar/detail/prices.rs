//! History and portfolio measures. A price reaction uses adjacent regular
//! sessions around the release. Neither an incomplete bar nor a missing
//! session is allowed to stand in for a close.
use super::*;
use crate::model::{PriceFormat, chart::events::new_york};
use crate::ui::{
    fundamentals::date,
    kit::sparkline,
    watchlist::appearance::{Column, Field},
};
use local_charts_market_core::{
    Kline,
    market::{session, trend::Trend},
};

pub(super) fn direction(value: f64) -> Color32 {
    if value > 0. {
        theme::up()
    } else if value < 0. {
        theme::down()
    } else {
        theme::text_secondary()
    }
}

fn plot(ui: &mut Ui, values: &[f32], event: Option<usize>) {
    if values.len() < 2 || values.iter().any(|v| !v.is_finite()) {
        return;
    }
    let band = band(ui, if event.is_some() { 76. } else { 100. });
    let r = band.shrink2(vec2(4., 8.));
    let painter = ui.painter_at(band);
    for i in 0..=4 {
        let x = r.left() + r.width() * i as f32 / 4.;
        painter.vline(x, r.y_range(), Stroke::new(1., theme::ink(18)));
    }
    let points = sparkline::points(values, r);
    let Some(end) = points.last().copied() else {
        return;
    };
    let start = points[0];
    let ink = direction(f64::from(values[values.len() - 1] - values[0]));
    painter.hline(r.x_range(), start.y, Stroke::new(1., theme::ink(38)));
    if let Some(point) = event.and_then(|i| points.get(i)) {
        painter.rect_filled(r.with_min_x(point.x), 0., ink.gamma_multiply(0.08));
        painter.vline(
            point.x,
            r.y_range(),
            Stroke::new(1., theme::text_tertiary()),
        );
    }
    painter.add(egui::Shape::line(points.clone(), Stroke::new(1.4, ink)));
    painter.circle_filled(end, 2.6, ink);
    if let Some(position) = ui
        .interact(band, ui.scope_id().with("history-line"), Sense::hover())
        .hover_pos()
    {
        let i = (((position.x - r.left()) / r.width()).clamp(0., 1.) * (points.len() - 1) as f32)
            .round() as usize;
        let point = points[i];
        painter.vline(point.x, r.y_range(), Stroke::new(1., theme::ink(72)));
        painter.circle_filled(point, 2.5, ink);
        let value = PriceFormat::AUTO.format(f64::from(values[i]));
        let inset = (r.width() * 0.45).min(40.);
        let x = point.x.clamp(r.left() + inset, r.right() - inset);
        painter.text(
            pos2(
                x,
                if point.y > r.center().y {
                    r.top()
                } else {
                    r.bottom() - 12.
                },
            ),
            Align2::CENTER_TOP,
            value,
            egui::FontId::proportional(11.),
            theme::text_primary(),
        );
    }
}

pub(super) fn chart(ui: &mut Ui, card: &Card<'_>, month: bool) {
    let trend = card.reading.trend(if month { 30 } else { 1 });
    match trend.as_deref() {
        Some(Trend::Ready(points)) if points.len() > 1 => {
            plot(ui, points, None);
            let r = band(ui, 18.);
            let format = PriceFormat::quoted(card.id().source, &card.id().symbol);
            let start = format.format(f64::from(points[0]));
            let end = format.format(f64::from(points[points.len() - 1]));
            text(
                ui,
                r.with_max_x(r.center().x - 4.),
                &start,
                10.5,
                theme::text_secondary(),
                false,
            );
            text(
                ui,
                r.with_min_x(r.center().x + 4.),
                &end,
                10.5,
                theme::text_secondary(),
                true,
            );
        }
        Some(_) => caption(ui, tr!("Unavailable")),
        None => caption(ui, tr!("Loading…")),
    }
}

pub(super) fn ranges(ui: &mut Ui, card: &Card<'_>) {
    let reading = &card.reading;
    let last = reading.quote.and_then(|q| q.shown().last);
    let mut shown = false;
    if let Some(history) = reading.history() {
        let id = card.id();
        let format = PriceFormat::quoted(id.source, &id.symbol);
        let stamp = history.bars.last().map(|b| b.open_time);
        let ranges = [(1, tr!("Day")), (364, tr!("52 weeks"))];
        let label_width = if card.slim {
            0.
        } else {
            ranges
                .iter()
                .map(|(_, label)| {
                    kit::galley(
                        ui,
                        label,
                        10.5,
                        kit::REGULAR,
                        theme::text_secondary(),
                        f32::INFINITY,
                    )
                    .size()
                    .x
                    .ceil()
                        + 6.
                })
                .fold(0., f32::max)
        };
        for (days, label) in ranges {
            if card.slim && days != 1 {
                continue;
            }
            let Some((low, high)) = history.range(days) else {
                continue;
            };
            shown = true;
            let r = band(ui, 23.);
            let slim = r.width() < 211.;
            let name = if days == 1 && card.slim { "" } else { label };
            let name_width = label_width.min(r.width() * 0.38);
            let left = r.left() + name_width;
            text(
                ui,
                r.with_max_x(left - 2.),
                name,
                10.5,
                theme::text_secondary(),
                false,
            );
            let value_width = ((r.width() - name_width) * 0.35).min(76.);
            let lo = format.format(low);
            let hi = format.format(high);
            let edge = text(
                ui,
                r.with_min_x(left).with_max_x(left + value_width),
                &lo,
                if slim { 10. } else { 11. },
                theme::text_primary(),
                false,
            );
            let right = text(
                ui,
                r.with_min_x(r.right() - value_width),
                &hi,
                if slim { 10. } else { 11. },
                theme::text_primary(),
                true,
            );
            let x = edge.right() + 6.0..=right.left() - 6.;
            if !x.is_empty() {
                ui.painter()
                    .hline(x.clone(), r.center().y, Stroke::new(2.5, theme::ink(82)));
                if let Some(last) = last.filter(|p| high > low && (low..=high).contains(p)) {
                    let at = egui::lerp(x, ((last - low) / (high - low)) as f32);
                    ui.painter().vline(
                        at,
                        r.center().y - 4.0..=r.center().y + 4.,
                        Stroke::new(2.5, theme::text_primary()),
                    );
                }
            }
            let day = stamp
                .map(|at| {
                    date(degenview_fundamentals::Day::from_epoch_days(
                        id.source.market_grid(&id.symbol).trading_day(at) as i32,
                    ))
                })
                .unwrap_or_default();
            ui.interact(r, ui.scope_id().with(days), Sense::hover())
                .on_hover_text(format!("{label}  {lo} – {hi}\n{day}"));
        }
    }
    if !card.slim
        && let Some(volume) = reading.volume().filter(|v| {
            v.latest >= 0. && v.latest.is_finite() && v.average.is_finite() && v.average > 0.
        })
    {
        shown = true;
        let r = band(ui, 18.);
        text(
            ui,
            r.with_max_x(r.center().x - 3.),
            tr!("Volume"),
            11.,
            theme::text_secondary(),
            false,
        );
        text(
            ui,
            r.with_min_x(r.center().x + 3.),
            tr!("Avg. volume (30D)"),
            11.,
            theme::text_secondary(),
            true,
        );
        let r = band(ui, 23.);
        let a = text(
            ui,
            r.with_max_x(r.left() + r.width() * 0.36),
            &quote::spaced_number(volume.latest),
            12.,
            theme::text_primary(),
            false,
        );
        let b = text(
            ui,
            r.with_min_x(r.right() - r.width() * 0.36),
            &quote::spaced_number(volume.average),
            12.,
            theme::text_primary(),
            true,
        );
        let from = a.right() + 6.;
        let to = b.left() - 6.;
        let fraction = (volume.latest / (volume.average + volume.latest)) as f32;
        if to > from {
            ui.painter()
                .hline(from..=to, r.center().y, Stroke::new(3., theme::ink(40)));
            ui.painter().hline(
                from..=egui::lerp(from..=to, fraction),
                r.center().y,
                Stroke::new(3., theme::ink(119)),
            );
            ui.painter().vline(
                (from + to) * 0.5,
                r.center().y - 4.0..=r.center().y + 4.,
                Stroke::new(1., theme::text_primary()),
            );
        }
        ui.interact(r, ui.scope_id().with("rel-vol"), Sense::hover())
            .on_hover_text(format!("{:.2}×", volume.latest / volume.average));
    }
    if !shown {
        caption(ui, tr!("Unavailable"));
    }
}

pub(super) fn position(ui: &mut Ui, card: &Card<'_>) {
    let reading = &card.reading;
    let Some(pos) = reading.position() else {
        return;
    };
    let id = card.id();
    let currency = id.source.price_currency(&id.symbol);
    let format = PriceFormat::quoted(id.source, &id.symbol);
    if let Some(label) = pos.label() {
        pair(ui, tr!("IBKR account"), label);
    }
    if let Some(last) = reading.position_price() {
        if let Some(value) = pos.value(last) {
            pair(
                ui,
                tr!("Market value"),
                &crate::format::in_currency(&format.format(value), Some(&currency)),
            );
        }
        if pos.average().is_some() {
            let mut column = Column::new(Field::Profit, true);
            column.percent = false;
            let (profit, n) = reading.text(column);
            column.percent = true;
            let (percent, p) = reading.text(column);
            let r = band(ui, 22.);
            let value = if p.is_some() {
                format!("{profit} · {percent}")
            } else {
                profit
            };
            let fig = text(
                ui,
                r.with_min_x(r.left() + r.width() * 0.28),
                &value,
                12.,
                direction(n.unwrap_or_default()),
                true,
            );
            text(
                ui,
                r.with_max_x(fig.left() - 5.),
                tr!("Profit"),
                11.,
                theme::text_secondary(),
                false,
            );
        }
    }
    if let Some(average) = pos.average() {
        pair(ui, tr!("Average cost"), &format.format(average));
    }
    pair(ui, tr!("Quantity"), &pos.quantity.to_string());
}

struct Reaction {
    base: f64,
    open: Option<f64>,
    prices: Vec<f64>,
}

fn movement(from: f64, to: f64) -> Option<f64> {
    let value = (to / from - 1.) * 100.;
    (from > 0. && to > 0. && value.is_finite()).then_some(value)
}

fn measure(id: &InstrumentId, bars: &[Kline], public: i64, now: i64) -> Option<Reaction> {
    if public > now || !id.source.is_us_stock(&id.symbol) {
        return None;
    }
    let (day, after) = new_york(public);
    let mut first = i64::from(day.epoch_days()) + i64::from(after);
    while !session::is_trading_day(first) {
        first += 1;
    }
    let mut prior = first - 1;
    while !session::is_trading_day(prior) {
        prior -= 1;
    }
    let grid = id.source.market_grid(&id.symbol);
    let on = |day| {
        let pos = bars.partition_point(|c| grid.trading_day(c.open_time) < day);
        bars.get(pos)
            .filter(|bar| grid.trading_day(bar.open_time) == day)
    };
    let base = on(prior)?.close;
    let bar = on(first)?;
    let open = (public <= session::open_ms(first) && session::open_ms(first) <= now)
        .then(|| movement(base, bar.open))
        .flatten();
    let mut prices = vec![base];
    let mut day = first;
    while prices.len() <= 5 && session::close_ms(day) <= now {
        let Some(candle) = on(day) else {
            break;
        };
        if movement(base, candle.close).is_none() {
            break;
        }
        prices.push(candle.close);
        day += 1;
        while !session::is_trading_day(day) {
            day += 1;
        }
    }
    (open.is_some() || prices.len() > 1).then_some(Reaction { base, open, prices })
}

pub(super) fn reaction(ui: &mut Ui, card: &Card<'_>, selected: &mut Option<i64>) {
    let Some(company) = card.company.as_ref() else {
        return;
    };
    let Some(history) = card.reading.history() else {
        caption(ui, tr!("Unavailable"));
        return;
    };
    let reports = company.reports();
    let known: Vec<_> = reports
        .iter()
        .filter_map(|r| {
            let at = r.public_ms();
            let result = measure(card.id(), &history.bars, at, history.fetched_ms)?;
            let day = date(new_york(at).0);
            let label = if r.announcement.is_some() {
                tr!("Last earnings report")
            } else {
                tr!("Results filed")
            };
            Some((at, format!("{label} · {day}"), result))
        })
        .collect();
    if known.is_empty() {
        caption(ui, tr!("Not enough history"));
        return;
    }
    let names: Vec<_> = known.iter().map(|(_, label, _)| label.clone()).collect();
    let current = known
        .iter()
        .position(|(at, _, _)| Some(*at) == *selected)
        .unwrap_or_default();
    let pick = kit::menu_picker(ui, ui.available_width(), &names, current, known.len() > 1)
        .unwrap_or(current);
    *selected = Some(known[pick].0);
    let reaction = &known[pick].2;
    let prices = &reaction.prices;
    let points: Vec<f32> = prices.iter().map(|v| *v as f32).collect();
    plot(ui, &points, Some(0));
    for (name, value) in [
        (tr!("Open"), reaction.open),
        (
            tr!("1 day"),
            prices.get(1).and_then(|v| movement(reaction.base, *v)),
        ),
        (
            tr!("5 days"),
            prices.get(5).and_then(|v| movement(reaction.base, *v)),
        ),
    ] {
        if let Some(value) = value {
            pair(ui, name, &format!("{value:+.2}%"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_friday_after_the_close_needs_the_next_real_session_and_no_lookahead() {
        let day = i64::from(
            "2026-01-16"
                .parse::<degenview_fundamentals::Day>()
                .unwrap()
                .epoch_days(),
        );
        let id = InstrumentId::new(local_charts_market_core::DataSource::Alpaca, "AAPL");
        let bar = |n: i64, close: f64| Kline {
            open_time: session::open_ms(day + n),
            close_time: session::close_ms(day + n) - 1,
            open: close - 1.,
            low: close - 1.,
            high: close + 1.,
            close,
            volume: 100.,
        };
        let at = session::close_ms(day) + 200;
        let bars = [bar(0, 100.), bar(4, 104.), bar(5, 106.), bar(7, 107.)];
        assert!(measure(&id, &bars, at, at + 1).is_none());
        let begin = measure(&id, &bars, at, session::open_ms(day + 4) + 200).unwrap();
        assert_eq!(begin.open.unwrap().round(), 3.);
        assert_eq!(begin.prices, [100.]);
        let after = measure(&id, &bars, at, session::close_ms(day + 10)).unwrap();
        assert_eq!(after.prices, [100., 104., 106.]);
        assert!(measure(&id, &bars[1..], at, session::close_ms(day + 10)).is_none());
        assert!(
            measure(
                &id,
                &[bars[0].clone(), bars[2].clone()],
                at,
                session::close_ms(day + 10)
            )
            .is_none()
        );
    }
}
