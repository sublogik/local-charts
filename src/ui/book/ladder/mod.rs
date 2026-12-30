use super::*;
use eframe::egui::{Response, Stroke, StrokeKind};
use paint::Ink;
mod controls;
mod orders;

const ROW: f32 = 20.;
const SPREAD: f32 = 16.;
const GROUPS: [u32; 5] = [1, 2, 5, 10, 20];

pub(super) struct Settings {
    zoom: usize,
    locked: Option<Price>,
    pub(super) quantity: Option<u32>,
    pub traded: bool,
    pub shows_volume: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            zoom: 0,
            locked: None,
            quantity: None,
            traded: true,
            shows_volume: false,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Half {
    size: f64,
    at: Option<i64>,
    order: Option<Working>,
    count: usize,
}

struct Row {
    price: Price,
    bid: Half,
    ask: Half,
    volume: f64,
    rect: Rect,
}

impl Row {
    fn half(&mut self, side: Side) -> &mut Half {
        match side {
            Side::Bid => &mut self.bid,
            Side::Ask => &mut self.ask,
        }
    }
}

#[derive(Default)]
pub(super) struct Ladder {
    pub settings: Settings,
    drag: Option<(egui::Id, Seen, Working)>,
    menu: Option<(usize, Seen, Working)>,
    pressed: Option<Intent>,
    cancel: Option<(Seen, Vec<Working>)>,
    armed: bool,
    arming: Option<u64>,
    custom: String,
    fraction: f32,
    rows: Vec<Row>,
    divider: Option<(Rect, Price, u8)>,
}

impl Ladder {
    pub fn reset(&mut self, relink: bool) {
        self.disarm();
        self.settings.quantity = None;
        self.custom.clear();
        self.settings.locked = None;
        self.fraction = 0.;
        self.rows.clear();
        if relink {
            self.settings.zoom = 0;
        }
    }

    pub fn disarm(&mut self) {
        self.armed = false;
        self.arming = None;
        self.menu = None;
        self.pressed = None;
        self.drag = None;
        self.cancel = None;
    }

    fn zoom(&mut self, by: isize) {
        self.settings.zoom = self
            .settings
            .zoom
            .saturating_add_signed(by)
            .min(GROUPS.len() - 1);
        self.pressed = None;
        self.drag = None;
    }

    fn navigate(&mut self, ui: &Ui, area: Rect, grid: &Grid, focus: Price) {
        let home = key(ui, area, Key::Space) || key(ui, area, Key::Home);
        if home {
            self.settings.locked = None;
            self.fraction = 0.;
        }
        if key(ui, area, Key::Plus) || key(ui, area, Key::Equals) {
            self.zoom(-1);
        }
        if key(ui, area, Key::Minus) {
            self.zoom(1);
        }
        self.fraction += wheel(ui, area) / ROW;
        let mut steps = self.fraction.trunc() as i32;
        self.fraction -= steps as f32;
        if key(ui, area, Key::ArrowUp) {
            steps = steps.saturating_add(1);
        }
        if key(ui, area, Key::ArrowDown) {
            steps = steps.saturating_sub(1);
        }
        if steps != 0
            && let Some(p) = grid.shift(
                self.settings.locked.unwrap_or(focus),
                steps,
                GROUPS[self.settings.zoom],
            )
        {
            self.settings.locked = Some(p);
            self.pressed = None;
            self.drag = None;
        }
    }

    fn prepare(&mut self, r: Rect, s: &Snapshot<'_>, grid: &Grid, focus: Price) -> (usize, usize) {
        self.rows.clear();
        let group = GROUPS[self.settings.zoom];
        let m = s.market;
        let center = self.settings.locked.unwrap_or(focus);
        // A locked ladder must stay still when the quote moves. Only split
        // the auto-centred rows, and always leave at least four price cells.
        self.divider = None;
        let split = m
            .quotes
            .bid
            .price
            .zip(m.quotes.ask.price)
            .filter(|(b, a)| {
                self.settings.locked.is_none()
                    && r.height() >= ROW * 4. + SPREAD
                    && valid_price(b.value)
                    && valid_price(a.value)
                    && b.value < a.value
            })
            .and_then(|(b, a)| {
                Some((
                    grid.bucket(focus, Side::Bid, group)?,
                    a.value - b.value,
                    grid.tick(b.value).decimals(),
                ))
            });
        let gap = if split.is_some() { SPREAD } else { 0. };
        let n = ((r.height() - gap) / ROW) as i32;
        let pad = (n - 1) / 2;
        // Near zero, move the viewport up instead of repeating the lowest price.
        let bottom = grid
            .shift(center, -pad, group)
            .unwrap_or_else(|| grid.first());
        let mut y = r.top();
        for i in (0..n).rev() {
            let Some(p) = grid.shift(bottom, i, group) else {
                continue;
            };
            if let Some((boundary, value, d)) = split
                && boundary == p
                && !self.rows.is_empty()
            {
                self.divider = Some((r.with_min_y(y).with_max_y(y + SPREAD), value, d));
                y += SPREAD;
            }
            let volume = if self.settings.shows_volume && self.settings.traded {
                let end = grid
                    .shift(p, 1, group)
                    .map_or(p, |p| p - Price::from_units(1));
                m.tape.volume_between(p, end)
            } else {
                0.
            };
            self.rows.push(Row {
                price: p,
                bid: Half::default(),
                ask: Half::default(),
                volume,
                rect: r.with_min_y(y).with_max_y(y + ROW),
            });
            y += ROW;
        }
        let mut assign = |p: Price, size: f64, at: i64, side| {
            let Some(bucket) = grid.bucket(p, side, group) else {
                return;
            };
            if let Ok(i) = self.rows.binary_search_by(|row| bucket.cmp(&row.price)) {
                let h = self.rows[i].half(side);
                h.size += size;
                h.at = Some(h.at.map_or(at, |t| t.min(at)));
            }
        };
        for (side, quote) in [(Side::Bid, &m.quotes.bid), (Side::Ask, &m.quotes.ask)] {
            if m.depth_feed == DepthFeed::Level2 {
                for l in m.book.rows(side) {
                    assign(l.price, l.size, l.at, side);
                }
            } else if m.depth_feed != DepthFeed::Resetting
                && let Some(l) = quote.level()
            {
                assign(l.price, l.size, l.at, side);
            }
        }
        let mut above = 0;
        let mut below = 0;
        if !s.private {
            for o in s.orders {
                let Some(bucket) = grid.bucket(o.price, o.side, group) else {
                    continue;
                };
                match self.rows.binary_search_by(|row| bucket.cmp(&row.price)) {
                    Ok(i) => {
                        let half = self.rows[i].half(o.side);
                        half.order.get_or_insert(*o);
                        half.count += 1;
                    }
                    Err(0) => above += 1,
                    Err(_) => below += 1,
                }
            }
        }
        (above, below)
    }

    /// Both ends of a physical click must name the same decision. The widget id
    /// guards a moving ladder; the intent guards quote, quantity and account changes.
    fn click(
        &mut self,
        ui: &Ui,
        response: Response,
        intent: Option<Intent>,
        actions: &mut Vec<Action>,
    ) {
        let Some(intent) = intent else {
            return;
        };
        if panel_pressed(ui, &response) {
            self.pressed = Some(intent.clone());
        }
        if clicked(ui, &response)
            && let Some(old) = self.pressed.take()
            && old.same_decision(intent)
        {
            actions.push(Action::Review(old));
        }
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
        if s.entry().is_err() {
            self.arming = None;
            self.armed = false;
            self.pressed = None;
            self.drag = None;
        }
        let head = band(&mut area, 28.);
        let quotes = band(&mut area, 21.);
        let ratio = band(&mut area, 4.);
        let status = band(&mut area, 20.);
        let foot = area.with_min_y((area.bottom() - 32.).max(area.top()));
        area.set_bottom(foot.top());
        if let Some(message) = s.warning_text() {
            let mut warning = area.with_min_y((area.bottom() - 22.).max(area.top()));
            area.set_bottom(warning.top());
            if button(
                ui,
                right(&mut warning, 55.),
                "check",
                tr!("Check"),
                Ink::Normal,
                true,
            )
            .clicked()
            {
                actions.push(Action::Check);
            }
            notice(ui, warning, message, Ink::Alert);
        }
        let header = band(&mut area, 19.);
        let focus = match (m.quotes.bid.price, m.quotes.ask.price) {
            (Some(b), Some(a)) => Some(Price::from_units((b.value + a.value).units() / 2)),
            (b, a) => m.quotes.last.price.or(b).or(a).map(|v| v.value),
        }
        .or_else(|| {
            m.book
                .rows(Side::Bid)
                .first()
                .or(m.book.rows(Side::Ask).first())
                .map(|l| l.price)
        })
        .filter(|p| valid_price(*p));
        if let Some((grid, p)) = s.grid.zip(focus) {
            self.navigate(ui, area, grid, p);
        }
        let counts = s
            .grid
            .zip(focus)
            .map_or((0, 0), |(g, p)| self.prepare(area, s, g, p));
        let framing = |s: &Settings| (s.zoom, s.locked, s.traded);
        let drawn = framing(&self.settings);
        self.toolbar(ui, head, s, focus, counts, actions);
        if drawn != framing(&self.settings)
            && let Some((g, p)) = s.grid.zip(focus)
        {
            self.prepare(area, s, g, p);
        }
        self.quotes(ui, quotes, ratio, status, s);
        self.footer(ui, foot, s, actions);
        if let Some((grid, _)) = s.grid.zip(focus) {
            self.draw(ui, header, area, s, grid, cells, actions);
        } else {
            center(
                ui,
                area,
                if s.grid.is_none() {
                    tr!("Waiting for price increments")
                } else {
                    tr!("Waiting for prices")
                },
                Ink::Soft,
            );
        }
        if ui.input(|i| i.pointer.primary_released() || !i.pointer.primary_down()) {
            self.arming = None;
            self.pressed = None;
            self.drag = None;
            self.cancel = None;
            self.menu = None;
        }
        if self.armed {
            ui.painter().rect_stroke(
                head.union(foot),
                0.,
                Stroke::new(1., kit::ORANGE),
                StrokeKind::Inside,
            );
        }
    }

    fn draw(
        &mut self,
        ui: &Ui,
        header: Rect,
        r: Rect,
        s: &Snapshot<'_>,
        grid: &Grid,
        cells: &mut Cells,
        actions: &mut Vec<Action>,
    ) {
        let group = GROUPS[self.settings.zoom];
        let m = s.market;
        let last = m
            .quotes
            .last
            .price
            .and_then(|v| grid.shift(v.value, 0, group));
        let bid = m
            .quotes
            .bid
            .price
            .and_then(|v| grid.bucket(v.value, Side::Bid, group));
        let scale = self
            .rows
            .iter()
            .map(|l| l.bid.size.max(l.ask.size))
            .fold(1., f64::max);
        let traded = self.rows.iter().map(|l| l.volume).fold(1., f64::max);
        let wide = self.settings.shows_volume;
        let vol = wide && self.settings.traded;
        let parts = |row: Rect| {
            let mut row = row;
            let w = row.width();
            let trade = right(&mut row, if vol { w * 0.14 } else { 0. });
            let own = if wide { w * 0.125 } else { 0. };
            let buy = take(&mut row, own);
            let sell = right(&mut row, own);
            let side = (row.width() - if wide { w * 0.19 } else { 80. }).max(0.) * 0.5;
            let b = take(&mut row, side);
            let a = right(&mut row, side);
            [buy, b, row, a, sell, trade]
        };
        for (r, text) in parts(header).into_iter().zip([
            tr!("My buy"),
            tr!("Bid"),
            tr!("Price"),
            tr_c!("order book", "Ask"),
            tr!("My sell"),
            tr!("Traded"),
        ]) {
            cells.heading(ui, r, text, Ink::Soft);
        }
        if vol {
            ui.interact(
                parts(header)[5],
                ui.scope_id().with("traded"),
                Sense::hover(),
            )
            .on_hover_text(tr!("Volume at each price in the latest 5,000 trades"));
        }
        rule(ui, header);
        if let Some((rect, value, d)) = self.divider {
            let middle = parts(rect)[2];
            for range in [rect.left()..=middle.left(), middle.right()..=rect.right()] {
                ui.painter()
                    .hline(range, rect.center().y, (1., theme::border()));
            }
            cells.put(
                ui,
                middle,
                Value::Spread(value, d),
                Ink::Soft,
                Align2::CENTER_CENTER,
                SMALL,
            );
        }
        let released = ui.input(|i| i.pointer.primary_released());
        let modifiers = primary(ui, false)
            .or_else(|| primary(ui, true))
            .map_or_else(|| ui.input(|i| i.modifiers), |(_, m)| m);
        let kind = if modifiers.ctrl || modifiers.command {
            OrderKind::Stop
        } else {
            OrderKind::Limit
        };
        for i in 0..self.rows.len() {
            let Row {
                bid: b,
                ask: a,
                price: p,
                volume,
                rect,
            } = self.rows[i];
            let [buy, mut left, price_cell, mut right_cell, sell, trade] = parts(rect);
            if self.divider.is_none() && Some(p) == bid {
                ui.painter()
                    .hline(rect.x_range(), rect.top(), (1., theme::text_tertiary()));
            }
            if Some(p) == last {
                ui.painter()
                    .rect_filled(price_cell, 3., theme::selected_tint(true));
                ui.painter().rect_stroke(
                    price_cell,
                    3.,
                    (1., theme::text_secondary()),
                    StrokeKind::Inside,
                );
            }
            let decimals = grid.tick(p).decimals();
            cells.put(
                ui,
                price_cell,
                Value::Price(p, decimals),
                Ink::Normal,
                Align2::CENTER_CENTER,
                BODY,
            );
            if ui.rect_contains_pointer(price_cell) {
                ui.interact(price_cell, ui.scope_id().with(("price", p)), Sense::hover())
                    .on_hover_text(price(p, decimals));
            }
            if vol && volume > 0. {
                bar(ui, trade, volume / traded, false, Ink::Soft);
                cells.size(ui, trade, volume, Ink::Soft);
            }
            for (side, half, cell, outer, ink) in [
                (Side::Bid, b, &mut left, buy, Ink::Buy),
                (Side::Ask, a, &mut right_cell, sell, Ink::Sell),
            ] {
                if let Some(order) = half.order {
                    let chip = if wide {
                        outer
                    } else if side == Side::Bid {
                        take(cell, 44.)
                    } else {
                        right(cell, 44.)
                    };
                    self.chip(ui, chip, s, cells, order, half.count, actions);
                }
                if half.size > 0. {
                    bar(ui, *cell, half.size / scale, side == Side::Bid, ink);
                    cells.size(ui, *cell, half.size, ink);
                }
                let response = ui.interact(
                    *cell,
                    ui.scope_id().with(("level", side, p.units())),
                    Sense::click(),
                );
                if response.hovered() || response.is_pointer_button_down_on() || response.clicked()
                {
                    let intent = self
                        .settings
                        .quantity
                        .filter(|_| half.at.is_none_or(|at| at <= s.now))
                        .and_then(|q| s.intent(side, kind, p, q, self.armed))
                        .map(|mut order| {
                            order.level = Some(DisplayedLevel {
                                feed: m.depth_feed,
                                ticks: group,
                                size: half.at.map(|at| Timed {
                                    value: half.size,
                                    at,
                                }),
                            });
                            order
                        });
                    let color = if intent.is_some() {
                        ink.color()
                    } else {
                        theme::text_tertiary()
                    };
                    ui.painter()
                        .rect_stroke(*cell, 2., (1., color), StrokeKind::Inside);
                    if let Some(o) = &intent {
                        let text = preview(o, decimals);
                        response.clone().on_hover_text(text);
                    } else {
                        response.clone().on_hover_text(reason(s));
                    }
                    self.click(ui, response, intent, actions);
                }
            }
            if let Some((id, seen, o)) = &self.drag
                && ui.rect_contains_pointer(rect)
            {
                ui.painter()
                    .rect_stroke(rect, 2., (1., theme::text_primary()), StrokeKind::Inside);
                if released
                    && ui.ctx().drag_stopped_id() == Some(*id)
                    && released_over(ui, rect)
                    && grid.bucket(o.price, o.side, group) != Some(p)
                    && s.entry().is_ok_and(|now| seen.same_entry(now))
                    && s.owned(o)
                    && grid.contains(p)
                {
                    actions.push(Action::Edit {
                        seen: seen.clone(),
                        order: *o,
                        to: Some(p),
                    });
                }
            }
        }
        if self.rows.is_empty() {
            center(ui, r, tr!("Waiting for prices"), Ink::Soft);
        }
    }
}

fn reason<'a>(s: &Snapshot<'a>) -> &'a str {
    match s.state {
        State::ReadOnly(r) | State::Lost(r) => r,
        _ if s.pending() => tr!("Unconfirmed order"),
        _ if s.listing == Listing::Canadian => tr!("IBKR blocks orders on Canadian exchanges"),
        _ => match s.entry() {
            Err(Block::Stale | Block::Account) => tr!("Waiting for current account data"),
            Err(Block::Listing) => tr!("Listing not verified"),
            Err(Block::Grid) => tr!("Waiting for price increments"),
            Err(Block::Crossed) => tr!("Best bid must be below best ask"),
            Err(Block::Quote) => tr!("Waiting for a current live quote"),
            Err(Block::Depth) => tr!("Waiting for current depth"),
            Err(Block::Updating) => tr!("Updating"),
            Err(Block::State) => tr!("Loading…"),
            Err(Block::Pending) => tr!("Unconfirmed order"),
            Ok(_) => tr!("Enter a quantity"),
        },
    }
}

fn preview(o: &Intent, d: u8) -> String {
    let p = price(o.price, d);
    match (o.side, o.kind) {
        (Side::Bid, OrderKind::Stop) => {
            tr!("Buy stop {qty} @ {price}", qty = o.quantity, price = p)
        }
        (Side::Ask, OrderKind::Stop) => {
            tr!("Sell stop {qty} @ {price}", qty = o.quantity, price = p)
        }
        (Side::Bid, _) => tr!("Buy limit {qty} @ {price}", qty = o.quantity, price = p),
        (Side::Ask, _) => tr!("Sell limit {qty} @ {price}", qty = o.quantity, price = p),
    }
}
