use super::*;
use eframe::egui::pos2;
use std::sync::Arc;

const ROW: f32 = 22.;

#[derive(Default)]
pub(super) struct Settings {
    pub odd: bool,
    aggregate: bool,
    chart: Option<bool>,
    scroll: Scroll,
}

#[derive(Default)]
struct SideRows {
    venues: Vec<Line>,
    prices: Vec<Line>,
}

impl SideRows {
    fn update(&mut self, m: &Market, side: Side) {
        if m.depth_feed == DepthFeed::Level2 {
            m.book.project(side, false, &mut self.venues);
            m.book.project(side, true, &mut self.prices);
        } else {
            self.venues.clear();
            self.prices.clear();
            if m.depth_feed != DepthFeed::Resetting
                && let Some(level) = match side {
                    Side::Bid => m.quotes.bid.level(),
                    Side::Ask => m.quotes.ask.level(),
                }
            {
                self.venues.push(level.clone().into());
                self.prices.push(level.into());
            }
        }
    }

    fn table(&self, aggregate: bool) -> &[Line] {
        if aggregate {
            &self.prices
        } else {
            &self.venues
        }
    }

    fn total(&self) -> f64 {
        self.prices.last().map_or(0., |l| l.cumulative)
    }
}

#[derive(Default)]
pub(super) struct DepthView {
    pub settings: Settings,
    pub(super) ticket: Ticket,
    revision: Option<u64>,
    projected: Option<Depth>,
    bids: SideRows,
    asks: SideRows,
    venues: String,
}

impl DepthView {
    pub fn reset(&mut self) {
        self.ticket.clear();
        self.revision = None;
        self.projected = None;
        self.settings.scroll = Scroll::default();
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        mut area: Rect,
        s: &Snapshot<'_>,
        cells: &mut Cells,
        actions: &mut Vec<Action>,
    ) {
        let m = s.market;
        let small = area.width() < 420.;
        let chart = self.settings.chart.unwrap_or(area.height() >= 280.);
        let book = (m.depth_feed == DepthFeed::Level2).then_some(&m.book);
        let unchanged = match (book, &self.projected) {
            (Some(now), Some(old)) => now.shares_rows(old),
            (None, None) => self.revision == Some(m.revision),
            _ => false,
        };
        if !unchanged {
            self.projected = book.cloned();
            self.bids.update(m, Side::Bid);
            self.asks.update(m, Side::Ask);
            self.revision = Some(m.revision);
            let mut names: Vec<_> = self
                .bids
                .venues
                .iter()
                .chain(&self.asks.venues)
                .map(|row| row.level.venue.as_ref())
                .filter(|v| !v.is_empty())
                .collect();
            names.sort_unstable();
            names.dedup();
            self.venues = crate::i18n::join_list(&names);
        }
        let mut head = band(&mut area, 28.);
        let toggle = icon(
            ui,
            right(&mut head, 26.),
            "chart",
            Icon::ChartLine,
            tr!("Cumulative depth"),
            if chart { Ink::Normal } else { Ink::Soft },
        );
        if toggle.clicked() || key(ui, area, Key::C) {
            self.settings.chart = Some(!chart);
        }
        if icon(
            ui,
            right(&mut head, 26.),
            "aggregate",
            Icon::List,
            tr!("Group by price"),
            if self.settings.aggregate {
                Ink::Normal
            } else {
                Ink::Soft
            },
        )
        .clicked()
        {
            self.settings.aggregate = !self.settings.aggregate;
            self.settings.scroll = Scroll::default();
        }
        if matches!(m.contract.product, Product::Stock(_))
            && button(
                ui,
                right(&mut head, if small { 42. } else { 60. }),
                "odd",
                tr!("Odd lots"),
                if self.settings.odd {
                    Ink::Normal
                } else {
                    Ink::Soft
                },
                true,
            )
            .clicked()
        {
            self.settings.odd = !self.settings.odd;
        }
        route(ui, right(&mut head, 64.), m, actions);
        symbol_label(ui, head, m, kit::size::HEADLINE);
        let mut stats = band(&mut area, 22.);
        let b = self.bids.prices.first().map(|r| r.level.price);
        let a = self.asks.prices.first().map(|r| r.level.price);
        let d = s
            .grid
            .and_then(|g| b.or(a).map(|p| g.tick(p).decimals()))
            .unwrap_or(0);
        let mut mid = None;
        let mut spread = None;
        if let Some((b, a)) = b.zip(a) {
            let diff = a - b;
            mid = Some(midpoint(b, a, d));
            spread = Some(if small {
                price(diff, d)
            } else {
                format!(
                    "{} ({:.1} bp)",
                    price(diff, d),
                    diff.as_f64() / (a + b).as_f64() * 20000.
                )
            });
        }
        let w = stats.width() / if small { 4. } else { 4.7 };
        for (title, value, ink) in [
            (tr!("Bid"), b.map(|p| price(p, d)), Ink::Buy),
            (tr!("Mid"), mid, Ink::Normal),
            (
                tr_c!("order book", "Ask"),
                a.map(|p| price(p, d)),
                Ink::Sell,
            ),
            (
                tr!("Spread"),
                spread,
                if b.zip(a).is_some_and(|(b, a)| b >= a) {
                    Ink::Alert
                } else {
                    Ink::Soft
                },
            ),
        ] {
            let cell = if title == tr!("Spread") {
                stats
            } else {
                take(&mut stats, w)
            };
            center(
                ui,
                cell,
                &format!("{}  {}", title, value.as_deref().unwrap_or("—")),
                ink,
            );
        }
        let mut footer = area.with_min_y((area.bottom() - 22.).max(area.top()));
        area.set_bottom(footer.top());
        let slots = tr!("Depth {used}/{max}", used = s.depth_used, max = 3);
        let badge = right(&mut footer, if small { 76. } else { 100. });
        center(ui, badge, &slots, Ink::Soft);
        if m.depth_feed == DepthFeed::Full {
            if button(
                ui,
                right(&mut footer, 104.),
                "move",
                tr!("Move depth slot here"),
                Ink::Normal,
                true,
            )
            .clicked()
            {
                actions.push(Action::MoveDepth(m.contract.clone()));
            }
        }
        let summary = if m.depth_feed == DepthFeed::Level2 && !m.additional.is_empty() {
            tr!(
                "More venues available: {list}",
                list = crate::i18n::join_list(&m.additional)
            )
        } else if m.depth_feed == DepthFeed::NoPermission {
            tr!("Level 2 subscription required").to_owned()
        } else {
            self.venues.clone()
        };
        let status = mode(m);
        let text = if self.bids.venues.is_empty()
            && self.asks.venues.is_empty()
            && matches!(m.depth_feed, DepthFeed::Resetting | DepthFeed::Waiting)
        {
            // The status already appears with the loading indicator in the empty table.
            String::new()
        } else if summary.is_empty() {
            status.to_owned()
        } else {
            format!("{status}  ·  {summary}")
        };
        label(
            ui,
            footer,
            &text,
            if m.quotes.mode == Mode::Live {
                Ink::Soft
            } else {
                Ink::Warning
            },
            Align2::LEFT_CENTER,
            SMALL,
        );
        ui.interact(footer, ui.scope_id().with("coverage"), Sense::hover())
            .on_hover_text(format!(
                "{}\n{}\n{}",
                text,
                self.venues,
                clock(m.depth_at.unwrap_or(s.confirmed_at))
            ));
        let mut odd = [None, None];
        if self.settings.odd && matches!(m.contract.product, Product::Stock(_)) {
            odd = [
                m.quotes.odd_bid.level().map(Line::from),
                m.quotes.odd_ask.level().map(Line::from),
            ];
        }
        // Reserve the pinned line and two tradable rows before giving space to the curve.
        let pinned = odd.iter().any(Option::is_some);
        let spare = area.height() - 4. - 21. - ROW * if pinned { 3. } else { 2. };
        if chart
            && spare >= 28.
            && m.depth_feed == DepthFeed::Level2
            && b.zip(a).is_some_and(|(b, a)| b < a)
        {
            self.chart(ui, band(&mut area, spare.min(88.)), m, d);
        }
        let bid = self.bids.total();
        let ask = self.asks.total();
        let ratio = band(&mut area, 4.);
        if bid + ask > 0. {
            let x = ratio.left() + ratio.width() * (bid / (bid + ask)) as f32;
            ui.painter()
                .rect_filled(ratio.with_max_x(x), 0., theme::up());
            ui.painter()
                .rect_filled(ratio.with_min_x(x), 0., theme::down());
        }
        let header = band(&mut area, 21.);
        rule(ui, header);
        let pins = pinned.then(|| band(&mut area, ROW));
        let count = (area.height() / ROW) as usize;
        let aggregate = self.settings.aggregate;
        let len = self
            .bids
            .table(aggregate)
            .len()
            .max(self.asks.table(aggregate).len());
        self.settings.scroll.adjust(ui, area, ROW, len, count);
        if len == 0 && pins.is_none() {
            if matches!(m.depth_feed, DepthFeed::Waiting | DepthFeed::Resetting) {
                kit::loading::message(ui, area, status);
            } else {
                center(ui, area, tr!("No order book"), Ink::Soft);
            }
        }
        for (i, (side, rows, ink)) in [
            (Side::Bid, &self.bids, Ink::Buy),
            (Side::Ask, &self.asks, Ink::Sell),
        ]
        .into_iter()
        .enumerate()
        {
            let cols = Columns {
                side,
                venues: !small && !aggregate,
                ink,
                decimals: d,
                total: rows.total(),
            };
            let parts = cols.split(header);
            if cols.venues {
                cells.heading(ui, parts[0], tr!("Venue"), Ink::Soft);
            }
            cells.heading(ui, parts[1], tr!("Size"), Ink::Soft);
            cells.heading(
                ui,
                parts[2],
                if i == 0 {
                    tr!("Bid")
                } else {
                    tr_c!("order book", "Ask")
                },
                ink,
            );
            if let Some(pin) = pins
                && let Some(row) = &odd[i]
            {
                cols.row(ui, pin, row, true, s, cells, &mut self.ticket, actions);
            }
            for (j, row) in rows
                .table(aggregate)
                .iter()
                .skip(self.settings.scroll.first)
                .take(count)
                .enumerate()
            {
                let top = area.top() + j as f32 * ROW;
                cols.row(
                    ui,
                    area.with_min_y(top).with_max_y(top + ROW),
                    row,
                    false,
                    s,
                    cells,
                    &mut self.ticket,
                    actions,
                );
            }
        }
        if len != 0 || pinned {
            ui.painter().vline(
                area.center().x,
                header.top()..=area.bottom(),
                (1., theme::border()),
            );
        }
    }

    fn chart(&self, ui: &Ui, rect: Rect, m: &Market, d: u8) {
        let r = rect.shrink2(vec2(6., 6.));
        let (Some(bid), Some(ask)) = (self.bids.prices.first(), self.asks.prices.first()) else {
            return;
        };
        let double_mid = bid.level.price + ask.level.price;
        let distance = |p: Price| (p + p - double_mid).as_f64();
        let span = [self.bids.prices.last(), self.asks.prices.last()]
            .into_iter()
            .flatten()
            .map(|l| distance(l.level.price).abs())
            .fold(0., f64::max);
        if span <= 0. || bid.level.price >= ask.level.price {
            return;
        }
        let total = self.bids.total().max(self.asks.total());
        let paint = ui.painter();
        paint.vline(r.center().x, r.y_range(), (1., theme::border()));
        let response = ui.interact(r, ui.scope_id().with("curve"), Sense::hover());
        let mut selected = None;
        for (rows, ink, sign) in [(&self.bids, Ink::Buy, -1.), (&self.asks, Ink::Sell, 1.)] {
            let color = ink.color();
            let x = |p: Price| r.center().x + (r.width() * 0.46) * (distance(p) / span) as f32;
            let mut y = r.bottom();
            for (i, l) in rows.prices.iter().enumerate() {
                let start = x(l.level.price);
                let end = rows
                    .prices
                    .get(i + 1)
                    .map_or(r.center().x + sign * r.width() * 0.5, |next| {
                        x(next.level.price)
                    });
                let top = r.bottom() - r.height() * (l.cumulative / total) as f32;
                paint.vline(start, top..=y, (1.2, color));
                let step = Rect::from_two_pos(pos2(start, top), pos2(end, r.bottom()));
                paint.rect_filled(step, 0., theme::with_alpha(color, 0.13));
                paint.hline(step.x_range(), top, (1.2, color));
                y = top;
                if let Some(p) = response.hover_pos()
                    && step.x_range().contains(p.x)
                {
                    selected = Some((l, p.x));
                }
            }
        }
        if let Some((l, x)) = selected {
            paint.vline(x, r.y_range(), (1., theme::text_secondary()));
            response.on_hover_text(detail(l, m, d));
        }
    }
}

struct Columns {
    side: Side,
    venues: bool,
    ink: Ink,
    decimals: u8,
    total: f64,
}

impl Columns {
    fn split(&self, r: Rect) -> [Rect; 3] {
        let mut half = if self.side == Side::Bid {
            r.with_max_x(r.center().x)
        } else {
            r.with_min_x(r.center().x)
        };
        let w = half.width();
        let price = w * if self.venues { 0.40 } else { 0.53 };
        let size = if self.venues { w * 0.32 } else { w - price };
        let next = if self.side == Side::Bid { right } else { take };
        let p = next(&mut half, price);
        let s = next(&mut half, size);
        [half, s, p]
    }

    fn row(
        &self,
        ui: &Ui,
        r: Rect,
        line: &Line,
        odd: bool,
        s: &Snapshot<'_>,
        cells: &mut Cells,
        ticket: &mut Ticket,
        actions: &mut Vec<Action>,
    ) {
        let l = &line.level;
        let [venue, mut size, p] = self.split(r);
        let rect = p.union(size).union(venue);
        let id = ui
            .scope_id()
            .with(("level", self.side, l.price, odd, &l.venue));
        let response = ui.interact(rect, id, Sense::click());
        let alpha = if response.hovered() {
            0.21
        } else {
            [0.06, 0.16, 0.11][line.rank % 3]
        };
        ui.painter()
            .rect_filled(rect, 0., theme::with_alpha(self.ink.tint(), alpha));
        if odd {
            let tag = take(&mut size, 24.);
            center(ui, tag, tr!("Odd"), Ink::Warning);
        } else {
            bar(
                ui,
                size,
                line.cumulative / self.total,
                self.side == Side::Bid,
                self.ink,
            );
        }
        if self.venues {
            cells.put(
                ui,
                venue,
                Value::Code(Arc::clone(&l.venue)),
                Ink::Soft,
                Align2::CENTER_CENTER,
                SMALL,
            );
        }
        cells.size(ui, size, l.size, Ink::Normal);
        cells.put(
            ui,
            p,
            Value::Price(l.price, self.decimals),
            self.ink,
            Align2::RIGHT_CENTER,
            BODY,
        );
        ticket.row(ui, &response, s, l.price, l.at, actions);
        if response.hovered() {
            response.on_hover_text(detail(line, s.market, self.decimals));
        }
    }
}

// A half tick at the smallest representable step needs one more digit
// than a tradable price. This value is display-only.
pub(super) fn midpoint(bid: Price, ask: Price, d: u8) -> String {
    let sum = (bid + ask).units();
    let floor = Price::from_units(sum / 2);
    if sum % 2 == 0 {
        price(floor, d)
    } else {
        format!("{}5", price(floor, 12))
    }
}

fn detail(l: &Line, m: &Market, d: u8) -> String {
    tr!(
        "{venue} · {time}\nPrice {price} · Size {size}\nCumulative {total} · {value} {currency}",
        venue = &l.level.venue,
        time = clock(l.level.at),
        price = price(l.level.price, d),
        size = l.level.size,
        total = l.cumulative,
        value = format!("{:.2}", m.contract.notional(l.level.price, l.level.size)),
        currency = &m.contract.currency
    )
}
