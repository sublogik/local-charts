use super::{
    labels::{duration, icon, name},
    *,
};
use crate::{
    i18n::{tr, tr_n},
    model::{
        PriceFormat,
        bottom_bar::{Block, Change, Side},
        chart::moment_format,
        labels::session_button,
        timezone,
    },
    ui::{
        icons::{self, Icon},
        kit, theme,
    },
};
use egui::{Color32, Rect, Sense, pos2, vec2};
use local_charts_market_core::market::session::clock::Phase;

#[derive(Default)]
pub(super) struct Rotation {
    since: Option<f64>,
    current: usize,
    region: Option<(egui::LayerId, Rect)>,
}

impl Rotation {
    fn index(ui: &Ui, state: &mut State, b: &Block, data: &Snapshot) -> usize {
        if !b.rotate {
            return 0;
        }
        let rot = state.rotation.entry(b.id).or_default();
        let hovered = rot
            .region
            .is_some_and(|(layer, area)| ui.ctx().rect_contains_pointer(layer, area));
        rot.at(ui.input(|i| i.time), hovered, count(b, data))
    }

    fn track(ui: &Ui, state: &mut State, b: &Block, row: Rect, from: f32, to: f32) {
        if let Some(rot) = state.rotation.get_mut(&b.id) {
            let area = Rect::from_min_max(pos2(from, row.top()), pos2(to, row.bottom()));
            rot.region = Some((ui.layer_id(), area.intersect(ui.clip_rect())));
        }
    }

    fn at(&mut self, now: f64, hover: bool, count: usize) -> usize {
        let since = *self.since.get_or_insert(now);
        if hover || now < since {
            self.since = Some(now);
        } else if now - since >= 5. {
            self.current = (self.current + 1) % count.max(1);
            self.since = Some(now);
        }
        self.current % count.max(1)
    }
}

pub(super) fn ink(direction: i8) -> Color32 {
    match direction.cmp(&0) {
        std::cmp::Ordering::Greater => theme::up(),
        std::cmp::Ordering::Less => theme::down(),
        _ => theme::text_primary(),
    }
}

pub(super) fn time(zone: ChartTimezone, grid: Grid, now: i64, seconds: bool) -> String {
    let s = (now.div_euclid(1_000) + zone.chart_offset_secs(grid, now)).rem_euclid(86400) as u32;
    moment_format::active().time_text(s / 3600, s / 60 % 60, seconds.then_some(s % 60))
}

fn zone_tag(zone: ChartTimezone, grid: Grid, now: i64) -> String {
    use ChartTimezone::*;
    match zone {
        NewYork => "ET".into(),
        Chicago => "CT".into(),
        LosAngeles => "PT".into(),
        Tokyo => "JST".into(),
        Exchange if grid.is_us_session() => "ET".into(),
        _ => {
            let minutes = zone.chart_offset_secs(grid, now) / 60;
            if minutes == 0 {
                return "UTC".into();
            }
            format!(
                "UTC{}{:02}:{:02}",
                if minutes < 0 { "−" } else { "+" },
                minutes.abs() / 60,
                minutes.abs() % 60
            )
        }
    }
}

pub(super) fn spark(ui: &Ui, rect: Rect, prices: &[f64], color: Color32) {
    if prices.len() < 2 || prices.iter().any(|p| !p.is_finite()) {
        return;
    }
    let min = prices.iter().copied().fold(f64::INFINITY, f64::min);
    let max = prices.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !(max - min).is_finite() {
        return;
    }
    let points: Vec<_> = prices
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let y = if max > min {
                ((p - min) / (max - min)) as f32
            } else {
                0.5
            };
            pos2(
                rect.left() + rect.width() * i as f32 / (prices.len() - 1) as f32,
                rect.bottom() - rect.height() * y,
            )
        })
        .collect();
    let mut fill = egui::Mesh::default();
    for (i, &point) in points.iter().enumerate() {
        let tint = theme::with_alpha(color, 0.105);
        fill.colored_vertex(point, tint);
        fill.colored_vertex(pos2(point.x, rect.bottom()), tint);
        if i > 0 {
            let a = 2 * i as u32;
            fill.add_triangle(a - 2, a - 1, a);
            fill.add_triangle(a, a - 1, a + 1);
        }
    }
    let painter = ui
        .painter()
        .with_clip_rect(rect.expand(1.).intersect(ui.clip_rect()));
    painter.add(fill);
    painter.add(egui::Shape::line(points, egui::Stroke::new(1.25, color)));
}

enum Click {
    Open,
    Direct(Action),
    Quote(usize),
}

struct Cell<'a> {
    title: String,
    price: String,
    detail: String,
    icon: Option<Icon>,
    color: Color32,
    detail_color: Color32,
    spark: &'a [f64],
    mark: Option<&'a InstrumentId>,
    galleys: [Option<Arc<egui::Galley>>; 3],
    active: bool,
    click: Click,
    width: f32,
}

impl<'a> Cell<'a> {
    fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            price: String::new(),
            detail: String::new(),
            icon: None,
            color: theme::text_primary(),
            detail_color: theme::text_secondary(),
            spark: &[],
            mark: None,
            galleys: [None, None, None],
            active: false,
            click: Click::Open,
            width: 0.,
        }
    }
    fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    fn detail(mut self, text: impl Into<String>) -> Self {
        self.detail = text.into();
        self
    }
    fn button(mut self, action: Action, active: bool) -> Self {
        self.click = Click::Direct(action);
        self.active = active;
        self
    }
    fn picked(&self) -> bool {
        self.active && matches!(self.click, Click::Direct(Action::Range(_)))
    }

    fn parts(&self) -> [(&str, Color32); 3] {
        [
            (
                &self.title,
                if self.picked() {
                    theme::chrome()
                } else {
                    self.color
                },
            ),
            (&self.price, theme::text_primary()),
            (&self.detail, self.detail_color),
        ]
    }
    fn measure(&mut self, ui: &Ui) {
        let mut width = 10.;
        if self.icon.is_some() || self.mark.is_some() {
            width += if self.title.is_empty() { 16. } else { 20. };
        }
        let mut galleys = [None, None, None];
        for (index, (text, color)) in self.parts().into_iter().enumerate() {
            if text.is_empty() {
                continue;
            }
            let glyphs = kit::galley(
                ui,
                text,
                kit::size::CALLOUT,
                if self.picked() || matches!(self.click, Click::Quote(_)) && index != 1 {
                    kit::SEMIBOLD
                } else {
                    kit::REGULAR
                },
                color,
                f32::INFINITY,
            );
            width += glyphs.size().x.ceil();
            galleys[index] = Some(glyphs);
            if index != 0 {
                width += 5.;
            }
        }
        self.galleys = galleys;
        if self.spark.len() > 1 {
            width += 39.;
        }
        self.width = width;
    }
    fn paint(&self, ui: &Ui, rect: Rect, hovered: bool) {
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        if self.active || hovered {
            painter.rect_filled(
                rect.shrink2(vec2(0., 3.)),
                4.,
                if self.picked() {
                    theme::text_primary()
                } else {
                    theme::selected_tint(self.active)
                },
            );
        }
        let mut x = rect.left() + 5.;
        let y = rect.center().y;
        let mark = Rect::from_center_size(pos2(x + 8., y), vec2(16., 16.));
        let show_spark = self.spark.len() > 1 && self.width <= rect.width();
        let compact = self.width - if self.spark.len() > 1 { 39. } else { 0. };
        if let Some(market) = self.mark
            && compact <= rect.width()
        {
            self::mark(ui, mark, market);
            x += 20.;
        } else if let Some(icon) = self.icon {
            icons::paint(&painter, mark, icon, self.color);
            x += 20.;
        }
        for (i, (s, color)) in self.parts().into_iter().enumerate() {
            if i == 1 && show_spark && x + 39. < rect.right() {
                spark(
                    ui,
                    Rect::from_min_size(pos2(x, y - 6.), vec2(34., 12.)),
                    self.spark,
                    self.detail_color,
                );
                x += 39.;
            }
            let Some(galley) = &self.galleys[i] else {
                continue;
            };
            let remaining = rect.right() - x - 3.;
            if remaining <= 1. {
                break;
            }
            // A compact or rotating block may have a fixed space. A clipped
            // price, sign or percentage is worse than omitting the figure.
            if i != 0 && galley.size().x > remaining {
                break;
            }
            let galley = if galley.size().x <= remaining {
                galley.clone()
            } else {
                kit::galley(ui, s, kit::size::CALLOUT, kit::REGULAR, color, remaining)
            };
            let origin = pos2(x, y - galley.size().y / 2.);
            x += galley.size().x.ceil() + 5.;
            painter.galley(origin, galley, color);
        }
    }
}

pub(super) fn mark(ui: &Ui, rect: Rect, market: &InstrumentId) {
    if !cfg!(test) {
        kit::ticker_icon(ui, rect, &market.symbol, &market.symbol, market.source);
    } else {
        kit::monogram_on(
            ui.painter(),
            rect,
            &market.symbol,
            0.43,
            Some(kit::SEMIBOLD),
        );
    }
}

pub(super) fn direction(v: f64) -> i8 {
    if v > 0. {
        1
    } else if v < 0. {
        -1
    } else {
        0
    }
}

impl Portfolio {
    pub(super) fn ranked(&self, b: Option<&Block>) -> impl Iterator<Item = &Mover> {
        use crate::model::bottom_bar::Direction;
        let order = b.map_or(Direction::Both, |b| b.direction);
        let money = b.is_some_and(|b| b.change == Change::Price);
        let value = |x: &Mover| if money { x.amount } else { x.percent };
        let mut ranked = self
            .movers
            .iter()
            .filter(|v| match order {
                Direction::Up => value(v) > 0.,
                Direction::Down => value(v) < 0.,
                Direction::Both => true,
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|a, b| value(b).abs().total_cmp(&value(a).abs()));
        ranked.into_iter()
    }
}

pub(super) fn quote_change(q: &Quote, change: Change) -> String {
    let pct = q.percent.map(|p| format!("{p:+.2}%")).unwrap_or_default();
    let delta = q.change.map(|c| format!("{c:+.2}")).unwrap_or_default();
    match change {
        Change::Percent => pct,
        Change::Price => delta,
        Change::Both => format!("{delta} {pct}"),
    }
}

pub(super) fn quote_price(q: &Quote) -> String {
    q.last.map_or_else(
        || "—".into(),
        |p| PriceFormat::quoted(q.instrument.source, &q.instrument.symbol).format(p),
    )
}

fn quote_cell<'a>(b: &Block, q: &'a Quote, index: usize, small: bool) -> Cell<'a> {
    let mut title = q.instrument.source.display_symbol(&q.instrument.symbol);
    if !q.live() || q.last.is_none() {
        title = format!("{} {title}", q.status());
    }
    let mut cell = Cell::new(title);
    if b.price {
        cell.price = quote_price(q);
    }
    if b.movement {
        cell.detail = quote_change(q, b.change);
    }
    cell.click = Click::Quote(index);
    if b.spark {
        cell.spark = &q.spark;
    }
    if b.mark && !small {
        cell.mark = Some(&q.instrument);
    }
    if b.movement || b.spark {
        cell.detail_color = ink(direction(q.percent.or(q.change).unwrap_or(0.)));
    }
    if q.delayed {
        cell.color = kit::Tone::Warning.text();
    }
    cell
}

pub(super) fn sessions(b: &Block) -> impl Iterator<Item = (&InstrumentId, Hours)> {
    b.picks
        .iter()
        .filter_map(|i| Hours::for_market(i.source, &i.symbol).map(|h| (i, h)))
}

pub(super) fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Closed => tr!("Closed"),
        Phase::Open => tr!("Market open"),
        Phase::Extended(s) => crate::model::labels::extended_tag(s),
    }
}

fn cells<'a>(b: &Block, data: &'a Snapshot, small: bool, at: usize) -> Vec<Cell<'a>> {
    use Kind::*;
    let now = data.now;
    let focus = data.focus.as_ref();
    let grid = focus.map_or(Grid::Utc, |f| f.grid);
    let fallback = || Cell::new(if small { "" } else { name(b.kind) }).icon(icon(b.kind));
    let cell = match b.kind {
        Ranges => {
            let chosen = focus.and_then(|f| f.range);
            if small {
                return vec![
                    Cell::new(chosen.map_or("1D", labels::range)).button(
                        Action::Range(chosen.unwrap_or(Range::Day)),
                        chosen.is_some(),
                    ),
                    Cell::new("").icon(Icon::ChevronDown),
                ];
            }
            return Range::ALL
                .into_iter()
                .map(|r| Cell::new(labels::range(r)).button(Action::Range(r), chosen == Some(r)))
                .collect();
        }
        Date => Cell::new("").icon(Icon::Calendar),
        Scale => {
            let Some(f) = focus else { return vec![] };
            let mut cells = vec![Cell::new("%").button(
                Action::Scale(f.mode.toggled(PriceScaleMode::Percent)),
                f.mode == PriceScaleMode::Percent,
            )];
            if !small {
                cells.push(Cell::new(tr!("Log")).button(
                    Action::Scale(f.mode.toggled(PriceScaleMode::Logarithmic)),
                    f.mode == PriceScaleMode::Logarithmic,
                ));
                cells.push(Cell::new(tr!("Auto")).button(Action::Auto, f.auto));
            }
            cells.push(Cell::new("").icon(Icon::ChevronDown));
            return cells;
        }
        Clock => {
            let zone = timezone::active_timezone();
            Cell::new(time(zone, grid, now, b.seconds)).detail(zone_tag(zone, grid, now))
        }
        Sessions => {
            let markets = sessions(b).collect::<Vec<_>>();
            if markets.is_empty() {
                fallback().button(Action::Edit(b.id), false)
            } else {
                return markets
                    .iter()
                    .cycle()
                    .skip(at)
                    .take(if b.rotate || small {
                        1
                    } else {
                        markets.len().min(b.count as usize)
                    })
                    .map(|(instrument, hours)| {
                        let phase = hours.phase(now);
                        Cell::new(instrument.source.display_symbol(&instrument.symbol))
                            .icon(if phase == Phase::Closed {
                                Icon::MoonFill
                            } else {
                                Icon::CloudSun
                            })
                            .detail(phase_label(phase))
                    })
                    .collect();
            }
        }
        World if !b.zones.is_empty() => {
            return b
                .zones
                .iter()
                .cycle()
                .skip(at)
                .take(if b.rotate || small {
                    1
                } else {
                    b.zones.len().min(b.count as usize)
                })
                .map(|&z| {
                    Cell::new(crate::ui::settings::timezone_label(z))
                        .detail(time(z, grid, now, b.seconds))
                })
                .collect();
        }
        Alerts => {
            let Some(a) = &data.alerts else { return vec![] };
            Cell::new(if small {
                a.unseen.to_string()
            } else {
                tr_n!(a.unseen, "{count} new", "{count} new")
            })
            .icon(Icon::Bell)
            .detail(format!("· {}", a.active.len()))
        }
        Calendar => {
            if let Some(e) = data.calendar.as_ref().and_then(|e| e.get(at)) {
                let title = format!(
                    "{} {}",
                    e.country.to_uppercase(),
                    e.name
                        .chars()
                        .take(if small { 8 } else { 15 })
                        .collect::<String>()
                );
                Cell::new(title)
                    .icon(Icon::BarChart)
                    .detail(duration(e.at_ms - now))
            } else {
                fallback()
            }
        }
        Company | Dividend => {
            let event = if b.kind == Dividend {
                data.dividend.as_ref()
            } else {
                data.companies.get(at)
            };
            let Some(e) = event else { return vec![] };
            let days = e.day - now.div_euclid(86_400_000);
            Cell::new(&e.instrument.symbol)
                .icon(icon(b.kind))
                .detail(if days == 0 {
                    tr!("Today").into()
                } else {
                    tr!("{days}d", days = days)
                })
        }
        Feeds => {
            let Some(feed) = data.warning().or_else(|| data.feeds.first()) else {
                return vec![];
            };
            let title = labels::source(feed.instrument.source);
            let age = feed
                .at
                .map(|t| duration(now.saturating_sub(t)))
                .unwrap_or_default();
            let sources = data
                .feeds
                .iter()
                .enumerate()
                .filter(|(index, f)| {
                    !data.feeds[..*index]
                        .iter()
                        .any(|other| other.instrument.source == f.instrument.source)
                })
                .count();
            let mut cell = Cell::new(if feed.trouble || feed.delayed || feed.at.is_none() {
                format!("{} {}", title, feed.label)
            } else if sources > 1 {
                tr!("Feeds · {count}", count = sources)
            } else {
                title.to_owned()
            })
            .icon(if feed.trouble {
                Icon::Triangle
            } else {
                Icon::BarChart
            })
            .detail(age);
            if feed.trouble || feed.delayed {
                cell.color = kit::Tone::Warning.text();
                cell.detail_color = cell.color;
            }
            if feed.trouble && !small {
                return vec![cell, Cell::new(tr!("Retry")).button(Action::Retry, false)];
            }
            cell
        }
        Session => {
            let Some(f) = focus else { return vec![] };
            let mut cell = Cell::new(session_button(f.session.shown)).icon(Icon::CircleDashed);
            if let Some((hours, timeline)) = &f.timeline {
                let phase = hours.phase(now);
                if *hours == Hours::Continuous {
                    cell = Cell::new(tr!("Market open")).icon(Icon::Circle);
                } else if phase == Phase::Closed {
                    cell = Cell::new(tr!("Closed")).icon(Icon::MoonFill);
                } else if let Phase::Extended(s) = phase {
                    cell =
                        Cell::new(crate::model::labels::extended_tag(s)).icon(Icon::of_session(s));
                }
                if let Some((t, _)) = timeline.next {
                    let left = duration(t - now);
                    cell.detail = if small {
                        left
                    } else if phase == Phase::Closed {
                        tr!("Opens in {time}", time = left)
                    } else {
                        tr!("Closes in {time}", time = left)
                    };
                }
            } else if f.session.offered.is_empty() {
                cell = Cell::new(tr!("Events")).icon(Icon::Calendar);
            }
            let mut tags = Vec::new();
            if let Some(adj) = f.continuous_adjustment
                && adj.is_back_adjusted()
            {
                tags.push(crate::model::labels::continuous_adjustment_tag(adj));
            }
            if let Some(basis) = f.close_basis
                && basis.is_settlement()
            {
                tags.push(crate::model::labels::close_basis_tag(basis));
            }
            if !tags.is_empty() {
                let badge = tags.join(" · ");
                if cell.detail.is_empty() {
                    cell.detail = badge;
                } else {
                    cell.detail = format!("{badge} · {}", cell.detail);
                }
            }
            cell
        }
        Replay => Cell::new(name(Replay)).icon(Icon::PlayCircle).detail(
            data.replay
                .as_ref()
                .and_then(|r| r.speed)
                .map_or("", |s| s.label()),
        ),
        Layout => Cell::new(if data.layout_error {
            tr!("Save failed")
        } else if data.layout_dirty || data.layout.is_none() {
            tr!("Unsaved")
        } else {
            tr!("Saved")
        })
        .icon(Icon::Layers),
        Version => Cell::new(crate::build_info::VERSION).icon(Icon::Download),
        Quotes | Watchlist | Sectors | Breadth => {
            let list = data.quotes.get(&b.id).map_or(&[][..], Vec::as_slice);
            let coverage = data.lists_used.get(&b.id);
            let stamp = coverage
                .filter(|c| c.scanned)
                .and_then(|c| c.at)
                .map(|at| kit::time_text::date_time_text(at, timezone::effective_offset_secs(at)));
            if b.kind == Sectors && coverage.is_some_and(|c| !c.complete()) {
                let mut cell = fallback();
                if let Some(c) = coverage {
                    cell.detail = format!("{} / {}", c.up + c.down + c.unchanged, c.total);
                }
                return vec![cell];
            }
            if b.kind == Breadth {
                if let Some(c) = coverage
                    && c.up + c.down + c.unchanged > 0
                {
                    let mut cell =
                        Cell::new(format!("↑ {}   ↓ {}", c.up, c.down)).icon(Icon::BarChart);
                    if !c.complete() {
                        cell.title.push_str(&format!(
                            "  ({} / {})",
                            c.up + c.down + c.unchanged,
                            c.total
                        ));
                    }
                    if let Some(at) = stamp {
                        cell.detail = at;
                    } else if list.iter().any(|q| q.delayed) {
                        cell.detail = tr!("Delayed").into();
                    }
                    return vec![cell];
                }
            } else if !list.is_empty() {
                let mut entries = list
                    .iter()
                    .enumerate()
                    .cycle()
                    .skip(at)
                    .take(if small || b.rotate {
                        1
                    } else {
                        list.len().min(b.count as usize)
                    })
                    .map(|(i, q)| quote_cell(b, q, i, small))
                    .collect::<Vec<_>>();
                if b.kind == Watchlist
                    && let Some(c) = coverage.filter(|c| !c.complete())
                {
                    entries.insert(
                        0,
                        Cell::new(format!("{} / {}", c.up + c.down + c.unchanged, c.total)),
                    );
                }
                if let Some(at) = stamp {
                    entries.insert(0, Cell::new(at).icon(Icon::Clock));
                }
                return entries;
            }
            if b.kind == Quotes {
                Cell::new(if small { "" } else { tr!("Quote") })
                    .icon(Icon::Plus)
                    .button(Action::Edit(b.id), false)
            } else {
                fallback()
            }
        }
        Profit | Portfolio | Positions | Holdings => {
            let mut result = Vec::new();
            if matches!(b.kind, Profit | Positions)
                && let Some(a) = &data.account
            {
                let mut cell = Cell::new(if a.paper { tr!("Paper") } else { tr!("Live") });
                cell.detail = if b.kind == Profit {
                    a.profit.clone().unwrap_or_default()
                } else if a.masked_orders {
                    crate::model::portfolio::format::MASK.to_owned()
                } else {
                    let mut fields = Vec::new();
                    if let Some(n) = a.positions {
                        fields.push(format!("{} {n}", tr!("Positions")));
                    }
                    if let Some(n) = a.orders {
                        fields.push(tr_n!(n, "{count} working", "{count} working"));
                    }
                    fields.join(" · ")
                };
                if b.kind == Profit {
                    cell.detail_color = ink(a.direction);
                }
                result.push(cell);
            } else if let Some(p) = &data.portfolio {
                let delayed = if p.delayed {
                    format!("{} ", tr!("Delayed"))
                } else {
                    String::new()
                };
                if b.kind == Portfolio || data.private {
                    let mut cell = Cell::new(format!("{delayed}{}", p.value))
                        .detail(&p.day)
                        .icon(icon(b.kind));
                    cell.detail_color = ink(p.direction);
                    result.push(cell);
                } else {
                    let ranked = p.ranked(Some(b)).collect::<Vec<_>>();
                    for Mover {
                        symbol: title,
                        amount: change,
                        percent: pct,
                        ..
                    } in ranked
                        .iter()
                        .copied()
                        .cycle()
                        .skip(at)
                        .take(if b.rotate || small {
                            1
                        } else {
                            ranked.len().min(b.count as usize)
                        })
                    {
                        let mut cell = Cell::new(format!("{delayed}{title}"));
                        cell.detail = if b.change == Change::Percent {
                            format!("{pct:+.2}%")
                        } else {
                            format!("{change:+.2} {}", p.currency)
                        };
                        cell.detail_color = ink(direction(*change));
                        result.push(cell);
                    }
                }
            }
            if result.is_empty() {
                result.push(fallback());
            }
            result.push(
                Cell::new("")
                    .icon(if data.private {
                        Icon::EyeSlash
                    } else {
                        Icon::Eye
                    })
                    .button(Action::SetPrivacy(!data.private), false),
            );
            return result;
        }
        Countdown => Cell::new(
            focus
                .and_then(|f| f.countdown.as_deref())
                .unwrap_or_default(),
        )
        .icon(Icon::ClockArrow),
        Headlines => {
            let Some(row) = data.headlines.as_ref().and_then(|rows| rows.get(at)) else {
                return vec![];
            };
            if small {
                fallback()
            } else {
                Cell::new(row.title.as_ref()).icon(Icon::News)
            }
        }
        Note => Cell::new(data.note.as_deref().unwrap_or(name(Note)))
            .icon(Icon::Pencil)
            .button(Action::Note, false),
        _ => fallback(),
    };
    vec![cell]
}

pub(super) fn sample(ui: &mut Ui, block: &Block, data: &Snapshot) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    ui.painter().rect_filled(rect, 4., theme::chrome());
    let mut x = rect.left() + 4.;
    for mut cell in cells(block, data, false, 0) {
        cell.measure(ui);
        // A preview can leave out the next entry. Never cut a number in half.
        if x + cell.width > rect.right() && x > rect.left() + 4. {
            break;
        }
        cell.paint(
            ui,
            Rect::from_min_size(
                pos2(x, rect.top()),
                vec2(cell.width.min(rect.right() - x), rect.height()),
            ),
            false,
        );
        x += cell.width;
    }
}

struct Group<'a> {
    block: &'a Block,
    cells: Vec<Cell<'a>>,
    width: f32,
    at: usize,
    warning: bool,
}

impl Group<'_> {
    fn measure(&mut self, ui: &Ui) {
        self.width = 8.;
        for cell in &mut self.cells {
            cell.measure(ui);
            self.width += cell.width;
        }
        if self.block.kind == Kind::Headlines {
            self.width = self.width.min(300.);
        } else if self.block.rotate {
            self.width = match self.block.kind {
                Kind::Calendar | Kind::Watchlist => 265.,
                Kind::Company => 158.,
                _ => 224.,
            };
        }
    }
}

/// Reuse the redacted text of the strip in More. Never reconstruct figures
/// from a portfolio, alert or account in the overflow menu.
pub(super) fn summary(b: &Block, data: &Snapshot) -> String {
    use Kind::*;
    match b.kind {
        Date => return crate::ui::shortcut::GO_TO_DATE.label(),
        Ranges => {
            return data
                .focus
                .as_ref()
                .and_then(|f| f.range)
                .map_or_else(String::new, |r| labels::range(r).into());
        }
        Scale => {
            return data
                .focus
                .as_ref()
                .map_or_else(String::new, |f| f.mode.label().into());
        }
        Layout => return data.layout.as_deref().unwrap_or(tr!("Unnamed")).to_owned(),
        Replay if data.replay.is_none() => return String::new(),
        _ => {}
    }
    let mut texts = Vec::new();
    let limit = if matches!(b.kind, Watchlist | Breadth) {
        3
    } else {
        1
    };
    for cell in cells(b, data, false, 0).into_iter().take(limit) {
        for value in [cell.title, cell.price, cell.detail] {
            if !value.is_empty() && value != name(b.kind) {
                texts.push(value);
            }
        }
    }
    texts.join(" ")
}

fn count(b: &Block, data: &Snapshot) -> usize {
    match b.kind {
        Kind::World => b.zones.len(),
        Kind::Sessions => sessions(b).count(),
        Kind::Company => data.companies.len(),
        Kind::Headlines => data.headlines.as_ref().map_or(0, |rows| rows.len()),
        Kind::Calendar => data.calendar.as_ref().map_or(0, |e| e.len()),
        Kind::Holdings => data
            .portfolio
            .as_ref()
            .map_or(0, |p| p.ranked(Some(b)).count()),
        _ => data.quotes.get(&b.id).map_or(0, Vec::len),
    }
}

struct Line<'a> {
    bar: &'a Bar,
    data: &'a Snapshot,
    overflow: &'a [&'a Block],
}

impl Line<'_> {
    fn cell(
        &self,
        ui: &Ui,
        state: &mut State,
        b: &Block,
        (index, cell): (usize, Cell<'_>),
        area: Rect,
        focus: Option<bool>,
    ) -> Option<Action> {
        let Self {
            bar,
            data,
            overflow,
        } = *self;
        let mut action = None;
        let response = ui
            .interact(
                area,
                ui.scope_id().with(("bar", b.id, b.kind, index)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let description = match cell.click {
            Click::Direct(Action::SetPrivacy(false)) => tr!("Show figures"),
            Click::Direct(Action::SetPrivacy(true)) => tr!("Hide figures"),
            Click::Direct(Action::Retry) => tr!("Retry"),
            Click::Direct(Action::Auto) => tr!("Auto"),
            Click::Direct(Action::Scale(mode)) => mode.label(),
            Click::Direct(Action::Range(range)) => labels::range(range),
            Click::Quote(_) => cell.title.as_str(),
            _ if b.kind == Kind::Headlines && !cell.title.is_empty() => &cell.title,
            _ => name(b.kind),
        };
        let response = crate::ui::accessibility::label(response, description);
        let focused = focus.is_some();
        let key = focus == Some(true);
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
        cell.paint(ui, area, response.hovered() || focused || open);
        let activated = response.clicked() || key;
        match cell.click {
            Click::Direct(a) => {
                if activated {
                    action = Some(a)
                }
            }
            Click::Open | Click::Quote(_) => {
                if activated {
                    state.details.selected_quote = match cell.click {
                        Click::Quote(index) => data
                            .quotes
                            .get(&b.id)
                            .and_then(|entries| entries.get(index))
                            .map(|q| (b.id, q.instrument.clone())),
                        _ => None,
                    };
                }
                if let Some(a) =
                    popovers::show(ui, &response, state, data, bar, Some(b), overflow, key)
                {
                    action = Some(a);
                }
            }
        }
        if b.id != 0
            && let Some(a) = popovers::context(ui, &response, bar, b)
        {
            action = Some(a);
        }
        if !open {
            response.on_hover_text(description);
        }

        action
    }
}

/// Compact extra lines reuse the actual strip controls, including direct
/// actions, popovers, instrument selection and block context menus.
pub(super) fn quick(
    ui: &mut Ui,
    mut state: Option<&mut State>,
    bar: &Bar,
    data: &Snapshot,
    blocks: &[&Block],
    height: f32,
) -> Option<Action> {
    let line = Line {
        bar,
        data,
        overflow: &[],
    };
    let mut action = None;
    let mut groups = Vec::new();
    for &b in blocks {
        let at = state
            .as_deref_mut()
            .map_or(0, |s| Rotation::index(ui, s, b, data));
        let entries = if data.available(b.kind) {
            let mut entries = cells(b, data, false, at);
            // Distinguish adjacent lists even when they share symbols.
            if let Some(title) = tray::quick_title(b, data)
                && entries
                    .first()
                    .is_some_and(|cell| cell.title != name(b.kind))
            {
                entries.insert(0, Cell::new("").detail(title));
            }
            for cell in &mut entries {
                if let Click::Quote(i) = cell.click
                    && let Some(q) = data.quotes.get(&b.id).and_then(|list| list.get(i))
                    && let Some(short) = tray::markets::quick_symbol(b.kind, q)
                {
                    cell.title = short.into();
                }
            }
            entries
        } else {
            vec![
                Cell::new(name(b.kind))
                    .icon(icon(b.kind))
                    .button(Action::Edit(b.id), false),
            ]
        };
        let mut group = Group {
            block: b,
            cells: entries,
            width: 0.,
            at,
            warning: false,
        };
        group.measure(ui);
        groups.push(group);
    }
    let width = groups.iter().map(|g| g.width).sum::<f32>();
    let extra = (ui.available_width() - width).max(0.) / groups.len().max(1) as f32;
    let (row, _) = ui.allocate_exact_size(
        vec2(width + extra * groups.len() as f32, height),
        Sense::hover(),
    );
    let mut left = row.left();
    for group in groups {
        let b = group.block;
        let entries = group.cells.len();
        let end = left + group.width + extra;
        if let Some(state) = state.as_deref_mut() {
            Rotation::track(ui, state, b, row, left, end);
        }
        if left > row.left() {
            ui.painter().vline(
                left,
                row.top() + 7. ..=row.bottom() - 7.,
                egui::Stroke::new(1., theme::separator()),
            );
        }
        let mut x = left + extra * 0.5 + 4.;
        for (index, cell) in group.cells.into_iter().enumerate() {
            let width = cell.width.min((end - x - 4.).max(0.));
            if width < 1. {
                break;
            }
            let area = Rect::from_min_size(pos2(x, row.top()), vec2(width, height));
            x += width;
            if ui.is_rect_visible(area) {
                let Some(state) = state.as_deref_mut() else {
                    cell.paint(ui, area, false);
                    continue;
                };
                state.tray.show(b, entries);
                action = line
                    .cell(ui, state, b, (index, cell), area, None)
                    .or(action);
            }
        }
        left = end;
    }
    action
}

pub(super) fn draw(
    ui: &mut Ui,
    state: &mut State,
    bar: &Bar,
    data: &Snapshot,
    preview: bool,
) -> Option<Action> {
    let rect = ui.max_rect();
    state.rotation.retain(|id, _| {
        bar.blocks
            .iter()
            .any(|b| b.id == *id && b.rotate && b.shown(data.tray.open) && !bar.hidden)
    });
    let warning = data.warning().is_some();
    let force = Block::new(Kind::Feeds, 0);
    let forced = warning
        && (bar.hidden
            || !bar
                .blocks
                .iter()
                .any(|b| b.shown(false) && b.kind == Kind::Feeds));
    state.tray.shown.clear();
    state.tray.limited.clear();
    let more = rect.width().min(32.);
    let arrow = if bar.hidden {
        0.
    } else {
        (rect.width() - more).min(38.)
    };
    let available = rect.width() - more - arrow;
    let mut groups = Vec::new();
    let mut assigned = false;
    for b in bar
        .blocks
        .iter()
        .filter(|b| !bar.hidden && b.shown(false) && data.available(b.kind))
        .chain(forced.then_some(&force))
    {
        let is_warning = warning && b.kind == Kind::Feeds && !assigned;
        assigned |= is_warning;
        let at = Rotation::index(ui, state, b, data);
        let mut group = Group {
            block: b,
            cells: cells(b, data, false, at),
            width: 0.,
            at,
            warning: is_warning,
        };
        group.measure(ui);
        groups.push(group);
    }
    let mut used = groups.iter().map(|g| g.width).sum::<f32>();
    if used > available {
        let mut order = (0..groups.len()).collect::<Vec<_>>();
        order.sort_by_key(|&i| match groups[i].block.kind {
            Kind::Quotes
            | Kind::Holdings
            | Kind::Sectors
            | Kind::Watchlist
            | Kind::World
            | Kind::Sessions => 0,
            Kind::Session | Kind::Alerts => 1,
            Kind::Scale => 3,
            Kind::Ranges => 4,
            _ => 2,
        });
        for index in order {
            if used <= available {
                break;
            }
            let group = &mut groups[index];
            if (group.block.kind == Kind::Ranges && !bar.group_ranges)
                || (group.block.kind != Kind::Ranges && !bar.shorten)
            {
                continue;
            }
            let old = group.width;
            group.cells = cells(group.block, data, true, group.at);
            group.measure(ui);
            used += group.width - old;
        }
    }
    let mut overflow = Vec::new();
    while used > available {
        let Some((index, _)) = groups
            .iter()
            .enumerate()
            .filter(|(_, g)| !g.warning)
            .min_by_key(|(_, g)| (g.block.pinned, g.block.kind.priority()))
        else {
            break;
        };
        let removed = groups.remove(index);
        used -= removed.width;
        overflow.push(removed.block);
    }
    let spare = (available - used).max(0.);
    let mut x = rect.left();
    let mut previous = Side::Left;
    let mut action = None;
    let mut i = 0;
    let end = rect.right() - more - arrow;
    let has_middle = groups.iter().any(|g| g.block.side == Side::Middle);
    for group in &mut groups {
        let mut remaining = group.width.min(available) - 4.;
        group.cells.retain(|cell| {
            let fits = remaining >= 1.;
            remaining -= cell.width;
            fits
        });
    }
    let more_index = groups.iter().map(|g| g.cells.len()).sum::<usize>();
    let buttons = more_index + 1 + usize::from(!bar.hidden);
    if let Some(index) = &mut state.focus {
        if *index == usize::MAX {
            *index = buttons - 1;
        } else {
            *index %= buttons;
        }
    }
    let enter = std::mem::take(&mut state.enter);
    let line = Line {
        bar,
        data,
        overflow: &overflow,
    };
    for group in groups {
        let b = group.block;
        state.tray.show(b, group.cells.len());
        if b.side != previous {
            x += if has_middle { spare * 0.5 } else { spare };
            previous = b.side;
        }
        let left = x;
        let limit = (left + group.width).min(end);
        Rotation::track(ui, state, b, rect, left, limit);
        if x > rect.left() + 1. && !matches!(b.kind, Kind::Date | Kind::Company | Kind::Clock) {
            ui.painter().vline(
                x,
                rect.top() + 7. ..=rect.bottom() - 7.,
                egui::Stroke::new(1., theme::separator()),
            );
        }
        x += 4.;
        for (index, cell) in group.cells.into_iter().enumerate() {
            let w = cell.width.min((limit - x).max(0.));
            if w < 1. {
                continue;
            }
            let area = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
            x += w;
            if preview {
                cell.paint(ui, area, false);
                continue;
            }
            let focus = (state.focus == Some(i)).then_some(enter);
            action = line
                .cell(ui, state, b, (index, cell), area, focus)
                .or(action);
            i += 1;
        }
        x = limit;
    }
    let area = Rect::from_min_size(pos2(end, rect.top()), vec2(more, rect.height()));
    if !bar.hidden {
        let expanded_only = bar
            .blocks
            .iter()
            .filter(|b| b.visible && b.expanded_only)
            .count();
        let open = if preview {
            expanded_only > 0
        } else {
            data.tray.open
        };
        tray::arrow(
            ui,
            state,
            Rect::from_min_max(area.right_top(), rect.max),
            more_index + 1,
            open,
            overflow.len() + expanded_only,
            preview,
        );
        if !preview {
            action = tray::draw(ui, state, bar, data, &overflow).or(action);
        }
    }
    let cell = Cell::new("").icon(Icon::Ellipsis);
    if preview {
        cell.paint(ui, area, false);
        return None;
    }
    let response = ui
        .interact(area, ui.scope_id().with("bar-more"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::label(response, tr!("Status bar"));
    let focused = state.focus == Some(more_index);
    let key = focused && enter;
    cell.paint(ui, area, response.hovered() || focused);
    popovers::show(ui, &response, state, data, bar, None, &overflow, key).or(action)
}
