//! The reader owns the full series. Retain the first point, last point
//! and both extremes of each time bucket in their original order.
use super::*;
use egui::{Align2, FontId, Sense, Stroke, pos2, vec2};
use std::sync::Weak;

#[derive(Default)]
pub(super) struct Trace {
    source: Weak<History>,
    width: usize,
    reduced: Vec<Timed<Number>>,
    #[cfg(test)]
    scans: usize,
}

impl Trace {
    fn series(&mut self, h: &Arc<History>, width: usize) -> &[Timed<Number>] {
        if self.source.as_ptr() != Arc::as_ptr(h) || self.width != width {
            self.source = Arc::downgrade(h);
            self.width = width;
            self.reduced.clear();
            #[cfg(test)]
            {
                self.scans += 1;
            }
            if !reduce(&h.samples, width, &mut self.reduced) {
                self.reduced.clear();
            }
        }
        &self.reduced
    }
}

fn reduce(samples: &[Timed<Number>], width: usize, out: &mut Vec<Timed<Number>>) -> bool {
    let (Some(first), Some(last)) = (samples.first(), samples.last()) else {
        return false;
    };
    if first.at <= 0 || first.at > last.at || width == 0 {
        return false;
    }
    let span = i128::from(last.at - first.at) + 1;
    let mut start = 0;
    let mut low = 0;
    let mut high = 0;
    let mut bucket = 0;
    let mut previous = 0;
    let mut append = |start: usize, low: usize, high: usize, end: usize| {
        let mut indices = [start, low, high, end];
        indices.sort_unstable();
        let mut emitted = None;
        for i in indices {
            if Some(i) != emitted {
                out.push(samples[i].clone());
                emitted = Some(i);
            }
        }
    };
    for (i, p) in samples.iter().enumerate() {
        if p.at <= previous || p.at > last.at || !valid_price(p.value) {
            return false;
        }
        previous = p.at;
        let ix = i128::from(p.at - first.at) * width as i128 / span;
        if ix != bucket {
            append(start, low, high, i - 1);
            start = i;
            low = i;
            high = i;
            bucket = ix;
        } else if p.value < samples[low].value {
            low = i;
        } else if p.value > samples[high].value {
            high = i;
        }
    }
    append(start, low, high, samples.len() - 1);
    true
}

pub(super) fn show(ui: &mut Ui, s: &Snapshot, r: &Request, period: &mut Period, trace: &mut Trace) {
    segments(
        ui,
        period,
        &[
            (Period::Today, tr!("Today")),
            (Period::Week, "1W"),
            (Period::Month, "1M"),
            (Period::Year, "1Y"),
            (Period::FiveYears, "5Y"),
        ],
    );
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 150.), Sense::hover());
    let area = rect.shrink2(vec2(6., 10.));
    let left = area.left();
    let right = area.right() - (area.width() * 0.28).clamp(48., 80.);
    let visible = ui.is_rect_visible(rect);
    let h = s.history.as_ref().filter(|h| {
        h.conid == r.market.contract.conid
            && h.period == *period
            && h.samples.last().is_some_and(|v| v.at > 0 && v.at <= s.now)
    });
    let samples = h.map_or(&[][..], |h| {
        if visible {
            trace.series(h, (right - left).ceil().clamp(1., 1024.) as usize)
        } else {
            &h.samples
        }
    });
    if let Some(v) = samples.last() {
        caption(
            ui,
            &format!(
                "IBKR · {}",
                labels::local(s, v.at).unwrap_or_else(|| "—".into())
            ),
        );
    } else {
        caption(ui, tr!("No data"));
    }
    if !visible || right <= left {
        return;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6., theme::card_fill(false));
    let levels = std::iter::once((r.reference, theme::text_primary()))
        .chain(
            r.exits
                .stops
                .iter()
                .filter_map(|v| v.price().map(|p| (p, theme::down()))),
        )
        .chain(
            r.exits
                .targets
                .iter()
                .filter_map(|v| v.price().map(|p| (p, theme::up()))),
        );
    let mut min = r.reference;
    let mut max = min;
    for price in levels
        .clone()
        .map(|v| v.0)
        .chain(samples.iter().map(|v| v.value))
    {
        min = min.min(price);
        max = max.max(price);
    }
    // Subtract before converting, so two high but adjacent prices stay distinct.
    let range = f64::try_from(max - min).unwrap_or_default();
    let y = |price: Number| {
        if range == 0. {
            return area.center().y;
        }
        let t = f64::try_from(price - min).unwrap_or_default() / range;
        area.bottom() - t as f32 * area.height()
    };
    match samples {
        [] => {
            painter.text(
                area.center(),
                Align2::CENTER_CENTER,
                tr!("No data"),
                FontId::proportional(kit::size::CALLOUT),
                theme::text_secondary(),
            );
        }
        [p] => {
            painter.circle_filled(pos2(right, y(p.value)), 2., theme::text_secondary());
        }
        [first, .., last] => {
            let span = (last.at - first.at) as f64;
            let pts = samples
                .iter()
                .map(|p| {
                    let t = ((p.at - first.at) as f64 / span) as f32;
                    pos2(egui::lerp(left..=right, t), y(p.value))
                })
                .collect();
            painter.add(egui::Shape::line(
                pts,
                Stroke::new(1.3, theme::text_secondary()),
            ));
        }
    }
    // The table below always names every level. Where labels would collide,
    // keep the reference then the first leg at that height.
    let mut printed = [f32::NEG_INFINITY; 31];
    let mut count = 0;
    for (price, color) in levels {
        let y = y(price);
        let mut x = left;
        while x < right {
            painter.line_segment(
                [pos2(x, y), pos2((x + 4.).min(right), y)],
                Stroke::new(1., color),
            );
            x += 7.;
        }
        if count == printed.len()
            || printed[..count]
                .iter()
                .any(|other| (y - *other).abs() < kit::size::CAPTION + 3.)
        {
            continue;
        }
        printed[count] = y;
        count += 1;
        let galley = kit::galley_fitted(
            ui,
            &price.to_string(),
            kit::size::CAPTION,
            kit::MEDIUM,
            color,
            area.right() - right - 4.,
        );
        let pos = Align2::RIGHT_CENTER
            .anchor_size(pos2(area.right(), y), galley.size())
            .min;
        painter.galley(pos, galley, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_price_spike_and_dip_in_one_bucket_survive_once_in_time_order() {
        let dot = |at: i64, value: i32| Timed {
            at,
            value: value.into(),
        };
        let mut h = Arc::new(History {
            conid: 7,
            period: Period::FiveYears,
            samples: (1..=100_000)
                .map(|i| {
                    dot(
                        i,
                        match i {
                            1744 => 250,
                            1745 => 10,
                            _ => 100,
                        },
                    )
                })
                .collect(),
        });
        let mut trace = Trace::default();
        let line = trace.series(&h, 180);
        assert_eq!(line.first(), h.samples.first());
        assert_eq!(line.last(), h.samples.last());
        assert!(line.windows(2).all(|w| w[0].at < w[1].at));
        assert!(
            line.windows(2)
                .any(|w| w == [dot(1744, 250), dot(1745, 10)])
        );
        assert!(line.len() <= 4 * 180);
        for _ in 0..100 {
            assert!(!trace.series(&h, 180).is_empty());
        }
        assert_eq!(trace.scans, 1);
        assert_eq!(
            trace.series(&h, 1),
            &[dot(1, 100), dot(1744, 250), dot(1745, 10), dot(100000, 100)]
        );
        assert_eq!(trace.scans, 2);
        Arc::make_mut(&mut h).samples = vec![dot(1, 2), dot(2, 5), dot(3, 1), dot(4, 3)].into();
        assert_eq!(trace.series(&h, 1), h.samples.as_ref());
        for row in [
            vec![dot(0, 12)],
            vec![dot(1, 1), dot(2, 0)],
            vec![dot(1, 1), dot(1, 2)],
            vec![dot(1, 1), dot(3, 2), dot(2, 3)],
        ] {
            Arc::make_mut(&mut h).samples = row.into();
            assert!(trace.series(&h, 1).is_empty());
        }
        // The preview must not retain another copy of a released price series.
        assert_eq!(Arc::strong_count(&h), 1);
        drop(h);
        assert!(trace.source.upgrade().is_none());
    }
}
