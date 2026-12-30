//! Marker levels stay cheap. Only levels which get a visible slot request text.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Source {
    Position,
    Working(usize),
    Draft,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Line {
    pub source: Source,
    pub role: Role,
    pub price: Number,
    /// The Working index is the least favourable stop in a range. The
    /// remaining slices move by the same amount in a single proposal.
    pub others: Box<[usize]>,
}

impl Line {
    pub fn key(&self, s: &Snapshot) -> (u8, i64, Option<u128>, Role) {
        let (kind, id, plan) = match self.source {
            Source::Position => (0, 0, None),
            Source::Working(i) => {
                let o = &s.book.orders[i];
                (1, o.permanent_id, o.plan)
            }
            Source::Draft => (2, 0, None),
        };
        (kind, id, plan, self.role)
    }

    pub fn draft(&self) -> bool {
        self.source == Source::Draft
    }

    pub fn order<'a>(&self, s: &'a Snapshot) -> Option<&'a Working> {
        if let Source::Working(i) = self.source {
            s.book.orders.get(i)
        } else {
            None
        }
    }

    pub fn members<'a>(&'a self, s: &'a Snapshot) -> impl Iterator<Item = &'a Working> {
        self.order(s)
            .into_iter()
            .chain(self.others.iter().map(|&i| &s.book.orders[i]))
    }

    pub fn editable(&self, s: &Snapshot) -> bool {
        !s.synthetic
            && match self.source {
                Source::Position => false,
                Source::Draft => s.access().is_ok(),
                Source::Working(_) => self.members(s).all(|o| s.owned(o, true).is_ok()),
            }
    }

    pub fn color(&self, s: &Snapshot) -> Color32 {
        let p = &s.book.position;
        if self.source == Source::Position {
            return if p.committed() > p.held.abs() {
                kit::RED
            } else if p.protected < p.held.abs() {
                kit::ORANGE
            } else if p.held > Number::ZERO {
                theme::up()
            } else {
                theme::down()
            };
        }
        if let Some(o) = self.order(s) {
            match o.status {
                Status::PendingCancel
                | Status::Unconfirmed
                | Status::TriggeredUnfilled
                | Status::IgnoredHours => return kit::RED,
                Status::Held
                | Status::Inactive
                | Status::OutsideSession
                | Status::PendingChange => return kit::ORANGE,
                Status::Working if !o.owner => return theme::text_primary(),
                Status::Working => {}
            }
        }
        match self.role {
            Role::Target(_) => theme::up(),
            Role::Stop(_) | Role::Master => theme::down(),
            _ => theme::text_primary(),
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    orders: Option<Orders>,
    position: Option<Number>,
    draft: Option<Draft>,
    lines: Arc<[Line]>,
}

impl Cache {
    pub fn get(&mut self, s: &Snapshot, draft: Option<&Draft>) -> Arc<[Line]> {
        let p = &s.book.position;
        let position = p.average.filter(|n| !p.held.is_zero() && valid_price(*n));
        if self
            .orders
            .as_ref()
            .is_none_or(|orders| !orders.shared(&s.book.orders))
            || self.position != position
            || self.draft.as_ref() != draft
        {
            self.lines = build(position, &s.book.orders, draft).into();
            self.orders = Some(s.book.orders.clone());
            self.position = position;
            self.draft = draft.cloned();
        }
        self.lines.clone()
    }
}

fn build(position: Option<Number>, orders: &[Working], draft: Option<&Draft>) -> Vec<Line> {
    let mut lines = vec![];
    if let Some(price) = position {
        lines.push(Line {
            source: Source::Position,
            role: Role::Unknown,
            price,
            others: Box::default(),
        });
    }
    // Never merge two plans' SL1s or infer ownership from a displayed name.
    let mut groups = std::collections::HashMap::new();
    let key = |o: &Working| {
        let plan = o.plan.filter(|k| *k != 0)?;
        (o.terms.kind.trailing()
            && o.owner
            && o.status == Status::Working
            && matches!(o.role, Role::Stop(_))
            && o.terms.price().is_some_and(valid_price))
        .then_some((plan, o.role, o.side == Side::Buy))
    };
    for (i, o) in orders.iter().enumerate() {
        if let Some(k) = key(o) {
            groups.entry(k).or_insert_with(Vec::new).push(i);
        }
    }
    for (i, o) in orders.iter().enumerate() {
        let Some(price) = o.terms.price().filter(|n| valid_price(*n)) else {
            continue;
        };
        let mut line = Line {
            source: Source::Working(i),
            role: o.role,
            price,
            others: Box::default(),
        };
        if let Some(k) = key(o) {
            let Some(mut group) = groups.remove(&k) else {
                continue;
            };
            let mut anchor = 0;
            for (j, &idx) in group.iter().enumerate().skip(1) {
                let level = orders[idx].terms.price().unwrap_or(price);
                if (o.side == Side::Sell && level < line.price)
                    || (o.side == Side::Buy && level > line.price)
                {
                    anchor = j;
                    line.price = level;
                }
            }
            line.source = Source::Working(group.remove(anchor));
            line.others = group.into_boxed_slice();
        }
        lines.push(line);
    }
    if let Some(d) = draft {
        let mut ghost = |role, f: &Fields| {
            let raw = if f.kind.trigger() {
                &f.trigger
            } else if f.kind.limit() {
                &f.limit
            } else {
                return;
            };
            if let Some(price) = positive(raw) {
                lines.push(Line {
                    source: Source::Draft,
                    role,
                    price,
                    others: Box::default(),
                });
            }
        };
        if !d.existing {
            ghost(Role::Entry, &d.fields);
        }
        for (i, row) in d.targets.iter().take(15).enumerate() {
            ghost(Role::Target(i as u8 + 1), &row.fields);
        }
        for (i, row) in d.stops.iter().take(15).enumerate() {
            ghost(Role::Stop(i as u8 + 1), &row.fields);
        }
    }
    // Give warnings the first choice of a label when several lines meet.
    lines.sort_by_key(|l| match l.source {
        Source::Working(i) if orders[i].status == Status::Unconfirmed => 0,
        Source::Working(i)
            if matches!(
                orders[i].status,
                Status::PendingCancel | Status::TriggeredUnfilled | Status::IgnoredHours
            ) =>
        {
            1
        }
        Source::Position => 2,
        Source::Draft => 3,
        _ => 4,
    });
    lines
}

/// Candle bounds in native contract prices. The caller supplies only trades
/// intersecting the visible window and maps their timestamps to chart bars.
pub struct TradeBar {
    pub x: f32,
    pub low: f64,
    pub high: f64,
}

pub(super) fn trades(
    ui: &mut Ui,
    s: &Snapshot,
    plot: Rect,
    scale: &PriceScale,
    locate: impl Fn(Time) -> Option<TradeBar>,
) {
    let p = ui.painter_at(plot);
    for (i, t) in s.trades.iter().enumerate() {
        let Some(bar) = locate(t.at) else {
            continue;
        };
        let sign = if t.side == Side::Buy { 1. } else { -1. };
        let y = scale.y(if sign > 0. { bar.low } else { bar.high });
        let tip = pos2(bar.x, y + 3. * sign);
        if !plot.contains(tip) {
            continue;
        }
        let base = tip + vec2(0., sign * 7.);
        p.add(egui::Shape::convex_polygon(
            vec![tip, base - vec2(4., 0.), base + vec2(4., 0.)],
            side_color(t.side),
            Stroke::NONE,
        ));
        let hit = Rect::from_center_size(tip + vec2(0., sign * 4.), vec2(14., 14.));
        let response = ui.interact(
            hit,
            ui.scope_id().with(("ibkr_execution", t.at, i)),
            Sense::hover(),
        );
        if response.hovered() {
            response.on_hover_text(format!(
                "{} · {} {} @ {}\n{} · {}\n{} · {}",
                labels::local(s, t.at).unwrap_or_else(|| "—".into()),
                labels::side(t.side),
                t.quantity,
                t.price,
                tr!("Commission"),
                labels::money(t.commission.as_ref()),
                tr!("Realized P&L"),
                labels::money(t.realized.as_ref())
            ));
        }
    }
}
