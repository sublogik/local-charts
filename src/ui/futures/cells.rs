//! Cache the text layout and trace of each visible row. The painter gets
//! shared galleys and line segments, including when a row just moves.
use super::columns::{Column, Columns, Field, fit};
use super::data::*;
use super::rows::{Role, Row};
use super::words::{self, DASH};
use crate::i18n::{tr, tr_c};
use crate::model::futures::{Feed, Reference, Sample, Spread};
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{Align2, Color32, Galley, Pos2, Rect, Stroke, Ui, Vec2, pos2, vec2};
use jiff::civil::Date;
use std::sync::Arc;

struct Text {
    offset: Vec2,
    galley: Arc<Galley>,
    tint: Color32,
}

#[derive(Default)]
struct Trace {
    points: Vec<Pos2>,
    tint: Color32,
}

impl Trace {
    fn new(
        points: impl ExactSizeIterator<Item = f64> + DoubleEndedIterator + Clone,
        area: Rect,
    ) -> Option<Self> {
        if points.len() < 2 {
            return None;
        }
        let (min, max) = points.clone().fold((f64::MAX, f64::MIN), |(min, max), p| {
            (min.min(p), max.max(p))
        });
        if !(max - min).is_finite() {
            return None;
        }
        let tint = direction(points.clone().next_back()? - points.clone().next()?);
        let dx = area.width() / (points.len() - 1) as f32;
        let points = points
            .enumerate()
            .map(|(i, p)| {
                let ratio = if min == max {
                    0.5
                } else {
                    ((p - min) / (max - min)) as f32
                };
                pos2(
                    area.left() + dx * i as f32,
                    area.bottom() - ratio * area.height(),
                )
            })
            .collect();
        Some(Self { points, tint })
    }
}

fn direction(amount: f64) -> Color32 {
    if amount > 0.0 {
        theme::up()
    } else if amount < 0.0 {
        theme::down()
    } else {
        theme::text_secondary()
    }
}

/// Rotating lines always show age. An absent reading is different from a
/// fresh one even if neither needs an age caption on a live line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Ord, PartialOrd)]
enum Age {
    #[default]
    Missing,
    Fresh,
    Elapsed(i64),
}

impl Age {
    fn at(now: i64, stamp: Option<i64>, rotating: bool) -> Self {
        let Some(ms) = stamp else {
            return Self::Missing;
        };
        let seconds = match now.saturating_sub(ms) {
            ..=30_000 if !rotating => return Self::Fresh,
            diff @ ..60_000 => diff / 1000,
            diff @ ..3_600_000 => diff / 60_000 * 60,
            diff @ ..86_400_000 => diff / 3_600_000 * 3600,
            diff => diff / 86_400_000 * 86_400,
        };
        Self::Elapsed(seconds)
    }

    fn label(self) -> Option<String> {
        match self {
            Self::Elapsed(seconds) => Some(words::age(seconds * 1000, 0)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Time {
    day: Option<Date>,
    expired: bool,
    active: bool,
    roll: bool,
    ages: [Age; 5],
    live_points: usize,
    change: Option<(Reference, f64)>,
    spread: Option<Spread>,
}

impl Time {
    fn at(row: &Row, now: i64) -> Self {
        let Some(a) = &row.near else {
            return Self::default();
        };
        let m = &a.month;
        let q = a.prices();
        let ages = q
            .map(|q| {
                let (bid, ask) = q.sides(now);
                [
                    q.last_at(now).map(|p| p.at_ms),
                    bid.map(|p| p.at_ms),
                    ask.map(|p| p.at_ms),
                    q.volume_at(m, now).map(|p| p.at_ms),
                    q.open_interest.filter(|v| v.known(now)).map(|p| p.at_ms),
                ]
                .map(|ms| Age::at(now, ms, row.priority == Priority::Rotate))
            })
            .unwrap_or_default();
        Self {
            day: m.hours.date(now),
            expired: m.expired(now),
            active: m.active(now),
            roll: m.roll_hint(now),
            ages,
            live_points: q.map_or(0, |q| q.trend.through(now).len()),
            change: q.and_then(|q| q.change(m, now)),
            spread: row.spread(now),
        }
    }
}

#[derive(Default)]
pub(super) struct Cells {
    pub row: Option<Row>,
    time: Time,
    text: Vec<Text>,
    trace: Option<Trace>,
    pub name: String,
    pub trade: Option<Rect>,
    pub watch: Option<Rect>,
    pub badge: Option<Rect>,
    pub more: Option<Rect>,
    pub can_trade: bool,
    pub can_watch: bool,
    #[cfg(test)]
    pub builds: usize,
}

impl Cells {
    pub fn update(&mut self, ui: &Ui, row: Row, cols: &Columns, s: &Snapshot<'_>) {
        let time = Time::at(&row, s.now_ms);
        if self.row.as_ref() == Some(&row) && self.time == time {
            return;
        }
        #[cfg(test)]
        {
            self.builds += 1;
        }
        self.time = time;
        self.text.clear();
        self.trace = None;
        self.trade = None;
        self.watch = None;
        self.badge = None;
        self.more = None;
        let dated = !matches!(row.role, Role::Continuous | Role::Spread);
        let enabled = matches!(s.state, State::Ready | State::ReadOnly(_))
            && dated
            && row.near.as_ref().is_some_and(|a| a.current);
        self.can_trade = enabled
            && s.state == State::Ready
            && self.time.active
            && row.near.as_ref().is_some_and(|a| a.access.is_ok());
        self.can_watch = enabled && !self.time.expired;
        self.name = words::title(&row, false);
        for &col in &cols.cells {
            self.column(ui, &row, s, cols, col);
        }
        self.row = Some(row);
    }

    #[cfg(test)]
    pub fn shows_trend(&self) -> bool {
        self.trace.is_some()
    }

    pub fn draw(&self, ui: &Ui, origin: Pos2) {
        let painter = ui.painter();
        for t in &self.text {
            painter.galley(origin + t.offset, Arc::clone(&t.galley), t.tint);
        }
        if let Some(rect) = self.watch
            && let Some(contract) = self.row.as_ref().and_then(|row| row.near.as_ref())
        {
            let (icon, color) = if contract.watched {
                (Icon::WatchlistCheck, theme::text_primary())
            } else {
                (Icon::WatchlistAdd, theme::text_tertiary())
            };
            icons::paint(
                painter,
                Rect::from_center_size(origin + rect.center().to_vec2(), Vec2::splat(16.)),
                icon,
                color,
            );
        }
        if let Some(t) = &self.trace {
            for pair in t.points.windows(2) {
                painter.line_segment(
                    [pair[0] + origin.to_vec2(), pair[1] + origin.to_vec2()],
                    Stroke::new(1.2, t.tint),
                );
            }
        }
    }

    fn add(&mut self, g: Arc<Galley>, rect: Rect, align: Align2, tint: Color32) {
        let offset = align.align_size_within_rect(g.size(), rect).min.to_vec2();
        self.text.push(Text {
            offset,
            galley: g,
            tint,
        });
    }

    fn column(&mut self, ui: &Ui, row: &Row, s: &Snapshot<'_>, cols: &Columns, col: Column) {
        let whole = col.rect(Rect::from_min_size(
            Pos2::ZERO,
            vec2(cols.width, cols.height),
        ));
        let rect = whole.shrink2(vec2(4.0, 0.0));
        let size = if cols.width < 416.0 { 11.0 } else { 12.0 };
        let primary = theme::text_primary();
        let quiet = theme::text_secondary();
        let muted = theme::text_tertiary();
        let now = s.now_ms;
        let Some(a) = &row.near else {
            if col.field == Field::Name {
                self.label(ui, row, cols, rect, size, s.private);
            } else if !matches!(col.field, Field::Watch | Field::Trade | Field::Trend) {
                self.add(
                    fit(ui, DASH, size, muted, rect.width()),
                    rect,
                    Align2::RIGHT_CENTER,
                    muted,
                );
            }
            return;
        };
        let month = &a.month;
        let prices = a.prices();
        let daily = a.history.as_ref().and_then(|h| h.days().last());
        let spread = self.time.spread;
        let mut color = if self.time.expired || !a.current {
            quiet
        } else {
            primary
        };
        let mut secondary = None;
        let mut sub_color = quiet;
        let money = |v: Option<Sample<f64>>| words::price(v.map(|p| p.value), s.private);
        let ages = self.time.ages;
        let value = match col.field {
            Field::Name => {
                self.label(ui, row, cols, rect, size, s.private);
                return;
            }
            Field::End => {
                if let Some(b) = &row.far {
                    secondary = Some(words::date(b.month.last_trade, true));
                } else if self.time.expired {
                    secondary = Some(tr!("Expired").to_owned());
                } else if let Some(n) = month.days_to_expiry(now) {
                    secondary = Some(if self.time.roll {
                        tr!("Roll · {days}d", days = n)
                    } else {
                        tr!("{days}d", days = n)
                    });
                } else if self.time.roll {
                    secondary = Some(tr!("Roll").into());
                }
                if self.time.roll && row.far.is_none() {
                    sub_color = kit::ORANGE;
                }
                words::date(month.last_trade, col.width < 99.0 || row.far.is_some())
            }
            Field::Last if self.time.expired => {
                if let Some(last) = daily {
                    secondary = Some(tr_c!("price", "Close").into());
                    words::price(Some(last.close), s.private)
                } else {
                    DASH.into()
                }
            }
            Field::Last => {
                let p = if row.far.is_some() {
                    spread.and_then(|v| v.last)
                } else {
                    prices.and_then(|q| q.last_at(now))
                };
                secondary = if !a.current {
                    Some(tr!("Stale").to_owned())
                } else if let Some(q) = prices
                    && q.feed != Feed::Live
                {
                    sub_color = kit::ORANGE;
                    Some(words::feed(q.feed).into())
                } else if row.far.is_some() {
                    None
                } else {
                    ages[0].label()
                };
                if secondary.is_some() {
                    color = quiet;
                }
                money(p)
            }
            Field::Change => {
                if s.private {
                    words::MASK.into()
                } else if let Some((basis, v)) = self.time.change {
                    color = direction(v);
                    let mark = if matches!(basis, Reference::PreviousClose(_)) {
                        "*"
                    } else {
                        ""
                    };
                    format!("{v:+.2}%{mark}")
                } else {
                    DASH.into()
                }
            }
            Field::Sides => {
                let (bid, ask) = if row.far.is_some() {
                    spread.map(|v| (v.bid, v.ask)).unwrap_or_default()
                } else {
                    prices.map(|q| q.sides(now)).unwrap_or_default()
                };
                if row.far.is_none() {
                    secondary = ages[1].max(ages[2]).label();
                }
                if s.private {
                    words::MASK.into()
                } else if bid.is_none() && ask.is_none() {
                    DASH.into()
                } else {
                    format!("{} / {}", money(bid), money(ask))
                }
            }
            Field::Volume if self.time.expired => {
                if let Some((day, n)) = daily.and_then(|p| Some((p.day, p.volume?))) {
                    secondary = Some(words::date(Some(day), true));
                    words::short(n as f64)
                } else {
                    DASH.into()
                }
            }
            Field::Volume | Field::Interest => {
                let volume = col.field == Field::Volume;
                let p = prices
                    .and_then(|q| {
                        if volume {
                            q.volume_at(month, now)
                        } else {
                            q.open_interest
                        }
                    })
                    .filter(|p| p.known(now));
                secondary = ages[if volume { 3 } else { 4 }].label();
                p.map(|p| words::short(p.value as f64))
                    .unwrap_or_else(|| DASH.into())
            }
            Field::Trend if s.private => DASH.into(),
            Field::Trend => {
                if let Some(q) = prices {
                    let live = &q.trend.points()[..self.time.live_points];
                    self.trace =
                        Trace::new(live.iter().map(|p| p.value), rect.shrink2(vec2(4.0, 8.0)));
                }
                if self.trace.is_none()
                    && let Some(history) = &a.history
                {
                    self.trace = Trace::new(
                        history.days().iter().map(|d| d.close),
                        top(rect).shrink2(vec2(4.0, 4.0)),
                    );
                    if self.trace.is_some() {
                        self.add(
                            fit(ui, tr!("Daily"), 10.0, quiet, rect.width()),
                            bottom(rect),
                            Align2::RIGHT_CENTER,
                            quiet,
                        );
                    }
                }
                if self.trace.is_some() {
                    return;
                }
                DASH.into()
            }
            Field::Watch | Field::Trade if row.role == Role::Continuous => return,
            Field::Watch => {
                self.watch = Some(whole);
                return;
            }
            Field::Trade => {
                self.trade = Some(whole);
                let color = if self.can_trade { primary } else { muted };
                self.add(
                    fit(ui, tr!("Trade"), 11.0, color, rect.width()),
                    rect,
                    Align2::CENTER_CENTER,
                    color,
                );
                return;
            }
        };
        let main = if secondary.is_some() { top(rect) } else { rect };
        let mut digits = kit::digits(ui, &value, size, kit::REGULAR, color, col.room());
        if digits.elided {
            digits = fit(ui, &value, size, color, col.room());
            // Never present only the leading digits of a price.
            if digits.elided {
                digits = fit(ui, DASH, size, muted, col.room());
            }
        }
        self.add(digits, main, Align2::RIGHT_CENTER, color);
        if let Some(extra) = secondary {
            let mut note = fit(ui, &extra, 10.0, sub_color, rect.width());
            if note.elided
                && col.field == Field::End
                && row.far.is_none()
                && let Some(n) = month.days_to_expiry(now)
                && self.time.roll
            {
                note = fit(ui, &tr!("{days}d", days = n), 10.0, sub_color, rect.width());
            }
            self.add(note, bottom(rect), Align2::RIGHT_CENTER, sub_color);
        }
    }

    fn label(
        &mut self,
        ui: &Ui,
        row: &Row,
        cols: &Columns,
        mut rect: Rect,
        size: f32,
        private: bool,
    ) {
        let tint = theme::text_primary();
        let quiet = theme::text_secondary();
        if cols.overview && row.role == Role::Front {
            let arrow = Rect::from_min_size(rect.min, vec2(13.0, rect.height()));
            self.more = Some(arrow.expand2(vec2(4.0, 0.0)));
            self.add(
                fit(ui, "›", 16.0, quiet, 13.0),
                arrow,
                Align2::LEFT_CENTER,
                quiet,
            );
            rect.min.x += 13.0;
        }
        let short = rect.width() < if row.far.is_some() { 200.0 } else { 115.0 };
        let name = words::title(row, short);
        let pos = row
            .near
            .as_ref()
            .and_then(|a| a.position)
            .filter(|_| !matches!(row.role, Role::Continuous | Role::Spread));
        let (sub, sub_color) = if let Some(p) = pos {
            self.badge = Some(bottom(rect));
            let ink = if words::protection(p.value).is_some() {
                kit::ORANGE
            } else {
                quiet
            };
            (Some(words::position(p.value, private)), ink)
        } else {
            let sub = match row.role {
                Role::Continuous => Some(tr!("Charts only")),
                Role::Front => Some(tr!("Front")),
                Role::Next => Some(tr!("Next month")),
                Role::Spread => Some(tr!("Indicative")),
                Role::Month => None,
            };
            (sub.map(str::to_owned), quiet)
        };
        let main = if sub.is_some() { top(rect) } else { rect };
        let mut g = fit(ui, &name, size, tint, rect.width());
        if g.elided && !short {
            g = fit(ui, &words::title(row, true), size, tint, rect.width());
        }
        if g.elided && row.near.is_some() {
            let narrow = words::narrow_title(row, cols.overview);
            g = fit(ui, &narrow, size, tint, rect.width());
        }
        self.add(g, main, Align2::LEFT_CENTER, tint);
        if let Some(text) = sub {
            let mut badge = fit(ui, &text, 10.0, sub_color, rect.width());
            if badge.elided
                && let Some(p) = pos
                && let Some(w) = words::protection(p.value)
            {
                // The full explanation and exact quantity are in the inspector.
                badge = fit(ui, words::warning(w), 10.0, sub_color, rect.width());
            }
            self.add(badge, bottom(rect), Align2::LEFT_CENTER, sub_color);
        }
    }
}

fn top(mut rect: Rect) -> Rect {
    rect.max.y = rect.center().y + 2.0;
    rect
}
fn bottom(mut rect: Rect) -> Rect {
    rect.min.y = rect.center().y;
    rect
}
