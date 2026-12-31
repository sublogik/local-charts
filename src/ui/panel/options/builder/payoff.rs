use super::*;

/// Exact strike corners for a single expiry. Only a calendar needs samples
/// between them, since a deferred leg still has time value at the front date.
pub(super) struct Plot {
    legs: Vec<math::PayoffLeg>,
    t0_legs: Option<Vec<(math::Model, f64, i32)>>,
    net: f64,
    multiplier: f64,
    spot: Figure,
    at_ms: i64,
    low: f64,
    high: f64,
    top: f64,
    bottom: f64,
    points: Vec<(f64, f64)>,
    t0_points: Vec<(f64, f64)>,
    breakevens: Vec<f64>,
}

impl Plot {
    pub(super) fn new(basket: &Basket, s: &Snapshot, net: f64) -> Option<Self> {
        let spot = s.spot_price()?;
        let legs = basket.payoff_legs(s)?;
        let t0_legs = (s.mode == PanelMode::Analysis)
            .then(|| basket.t0_legs(s))
            .flatten();
        let multiplier = basket.legs().first()?.contract.expiry.series.multiplier;
        let mut min = spot.value;
        let mut max = min;
        let mut size = 0;
        let mut at_ms = spot.at_ms;
        for (leg, position) in legs.iter().zip(basket.legs()) {
            min = min.min(leg.strike);
            max = max.max(leg.strike);
            size += leg.quantity.unsigned_abs();
            if leg.remaining.is_some() {
                let iv = s.quote(&position.contract)?.figures(s.spot_price())[Column::Iv]?;
                at_ms = at_ms.min(iv.at_ms);
            }
        }
        let span = (spot.value * 0.08)
            .max(net.abs() * 1.5 / f64::from(size.max(1)))
            .max((max - min) * 0.33);
        let low = (min - span).max(0.);
        let high = max + span;
        if high <= low || !high.is_finite() {
            return None;
        }
        let mut xs = vec![low, high];
        xs.extend(legs.iter().map(|l| l.strike));
        if legs.iter().any(|l| l.remaining.is_some()) {
            xs.extend((1..64).map(|i| low + (high - low) * i as f64 / 64.));
        }
        xs.sort_unstable_by(f64::total_cmp);
        xs.dedup();
        let points = xs
            .into_iter()
            .map(|x| Some((x, math::payoff(&legs, net, multiplier, x)?)))
            .collect::<Option<Vec<_>>>()?;

        let t0_points = if let Some(ref t0) = t0_legs {
            (0..=48)
                .filter_map(|i| {
                    let x = low + (high - low) * (i as f64 / 48.);
                    let y = math::payoff_t0(t0, net, multiplier, x)?;
                    Some((x, y))
                })
                .collect()
        } else {
            Vec::new()
        };

        let mut bottom = points.iter().map(|(_, v)| *v).fold(0., f64::min);
        let mut top = points.iter().map(|(_, v)| *v).fold(0., f64::max);
        for &(_, v) in &t0_points {
            bottom = bottom.min(v);
            top = top.max(v);
        }
        let breakevens = math::payoff_summary(&legs, net, multiplier, spot.value)
            .map(|sum| sum.breakevens)
            .unwrap_or_default();

        (top - bottom).is_finite().then_some(Self {
            legs,
            t0_legs,
            net,
            multiplier,
            spot,
            at_ms,
            low,
            high,
            top,
            bottom,
            points,
            t0_points,
            breakevens,
        })
    }

    pub(super) fn paint(&self, ui: &mut Ui, mut area: Rect, s: &Snapshot, net_ms: i64) {
        let model = self.legs.iter().any(|l| l.remaining.is_some());
        let name = if model {
            tr!("First expiry · estimated")
        } else if !self.t0_points.is_empty() {
            tr!("Expiry & T+0 P&L")
        } else {
            tr!("Expiry P&L")
        };
        let wide = area.width() >= 180. && area.height() >= 56.;
        let caption = if wide {
            format!("{name} · {}", s.underlying.currency)
        } else {
            name.to_owned()
        };
        let (top, rest) = if area.height() < 28. {
            area.split_left_right_at_x(area.left() + 32.)
        } else {
            area.split_top_bottom_at_y(area.top() + 13.)
        };
        label(
            ui,
            top,
            if area.height() < 28. {
                tr!("P&L")
            } else {
                &caption
            },
            Align::Min,
            size::CAPTION,
            theme::text_secondary(),
        );
        area = rest;
        let mut chart = area.shrink2(vec2(2., 3.));
        if wide {
            let labels = chart.split_left_right_at_x(chart.left() + 48.);
            chart = labels.1;
            let bounds = labels.0;
            for (y, value) in [
                (bounds.top(), self.top),
                (bounds.bottom() - 12., self.bottom),
            ] {
                let r = Rect::from_min_size(pos2(bounds.left(), y), vec2(bounds.width() - 4., 12.));
                label(
                    ui,
                    r,
                    &format!("{value:.0}"),
                    Align::Max,
                    size::CAPTION,
                    theme::text_secondary(),
                );
            }
        }
        if !chart.is_positive() {
            return;
        }
        let point = |x: f64, y: f64| {
            pos2(
                chart.left() + chart.width() * ((x - self.low) / (self.high - self.low)) as f32,
                chart.bottom()
                    - chart.height()
                        * ((y - self.bottom) / (self.top - self.bottom).max(0.01)) as f32,
            )
        };
        let zero = point(self.spot.value, 0.);
        let p = ui.painter();
        p.hline(chart.x_range(), zero.y, (1., theme::border()));
        p.vline(zero.x, chart.y_range(), (1., theme::border()));

        // Breakeven vertical ticks on the zero line.
        for &be in &self.breakevens {
            if be >= self.low && be <= self.high {
                let bpt = point(be, 0.);
                p.vline(
                    bpt.x,
                    (bpt.y - 4.).max(chart.top())..=(bpt.y + 4.).min(chart.bottom()),
                    (1.5, theme::text_secondary()),
                );
            }
        }

        // Dashed T+0 Black-Scholes curve (drawn under the solid Expiration curve).
        if self.t0_points.len() >= 2 {
            let t0_color = theme::with_alpha(theme::text_secondary(), 0.72);
            for (idx, pair) in self.t0_points.windows(2).enumerate() {
                if idx % 2 == 0 {
                    let a = point(pair[0].0, pair[0].1);
                    let b = point(pair[1].0, pair[1].1);
                    p.line_segment([a, b], (1.2, t0_color));
                }
            }
        }

        let tint = |y| if y >= 0. { theme::up() } else { theme::down() };
        for pair in self.points.windows(2) {
            let (x1, y1) = pair[0];
            let (x2, y2) = pair[1];
            let (a, b) = (point(x1, y1), point(x2, y2));
            if y1 * y2 < 0. {
                let crossing = point(x1 + (x2 - x1) * (-y1) / (y2 - y1), 0.);
                p.line_segment([a, crossing], (1.6, tint(y1)));
                p.line_segment([crossing, b], (1.6, tint(y2)));
            } else {
                p.line_segment([a, b], (1.6, tint(y1 + y2)));
            }
        }
        let response = ui.interact(area, ui.scope_id().with("payoff"), Sense::hover());
        if let Some(pos) = response.hover_pos() {
            let x = self.low
                + (self.high - self.low)
                    * f64::from(((pos.x - chart.left()) / chart.width()).clamp(0., 1.));
            if let Some(y) = math::payoff(&self.legs, self.net, self.multiplier, x) {
                let t0_y = self
                    .t0_legs
                    .as_ref()
                    .and_then(|t0| math::payoff_t0(t0, self.net, self.multiplier, x));
                p.circle_filled(point(x, y), 2.5, theme::text_primary());
                if let Some(ty) = t0_y {
                    p.circle_filled(point(x, ty), 2.0, theme::text_secondary());
                }
                response.on_hover_ui(|ui| {
                    ui.label(tr!(
                        "At {spot} · {pnl} {currency} before fees",
                        spot = format!("{x:.2}"),
                        pnl = format!("{y:+.2}"),
                        currency = s.underlying.currency.as_ref()
                    ));
                    if let Some(ty) = t0_y {
                        ui.label(tr!(
                            "T+0 estimate · {pnl} {currency}",
                            pnl = format!("{ty:+.2}"),
                            currency = s.underlying.currency.as_ref()
                        ));
                    }
                    ui.label(format!(
                        "{} · {} · {}",
                        words::column(Column::Ask),
                        price(self.net),
                        clock(Some(net_ms.min(self.at_ms)))
                    ));
                    if model || t0_y.is_some() {
                        ui.label(tr!("European estimate · 4% rate · no dividends"));
                    }
                });
            }
        }
    }
}
