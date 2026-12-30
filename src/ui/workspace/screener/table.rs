//! Dense stock results. Freeze the symbol on horizontal scroll, keep the
//! header in place on vertical scroll and draw only visible rows and cells.
use super::ma;
use crate::i18n::tr;
use crate::model::screener::Preferences;
use crate::ui::icons::{self, Icon};
use crate::ui::{kit, theme};
use eframe::egui::{self, Color32, Rect, Sense, Stroke, Ui, pos2, vec2};
use local_charts_market_core::calendar::civil_from_days;
use local_charts_market_core::screener::{Cap as MarketCap, Row};
use local_charts_market_core::screener::{
    Distance, Field, Filters, MaSelection, Metric, Performance, Preset, ProximityUnit,
};
use std::cmp::Ordering;

pub(super) use crate::model::screener::{Column, Section};
use Column::*;

impl Section {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Overview => tr!("Overview"),
            Self::Averages => tr!("MA distance"),
            Self::Performance => tr!("Performance"),
            Self::Hours => tr!("Extended hours"),
            Self::All => tr!("All columns"),
        }
    }
    pub(super) fn all(extended: bool) -> impl Iterator<Item = Self> {
        [
            Self::Overview,
            Self::Averages,
            Self::Performance,
            Self::Hours,
            Self::All,
        ]
        .into_iter()
        .filter(move |s| extended || *s != Self::Hours)
    }
    fn columns(self, extended: bool) -> Vec<Column> {
        let mut out = match self {
            Self::Overview => vec![
                Ticker, Trend, Price, Change, Volume, Relative, Adr, Cap, Gain, Closest, Level,
                Percent, Dollars,
            ],
            Self::Averages => vec![Ticker, Price, Closest, Level, Percent, Dollars],
            Self::Performance => vec![
                Ticker, Price, Change, Gain, Below, Trend, Gap, Rsi, Adr, Atr, Cap, Volume, Day,
            ],
            Self::Hours => vec![
                Ticker, Price, PreChange, Pre, Post, AtTime, Volume, Average, Relative, Gap,
                Change, Day,
            ],
            Self::All => vec![
                Ticker, Price, Change, Volume, Average, Relative, AtTime, Pre, Post, PreChange,
                Cap, Adr, Atr, Gain, Below, Gap, Rsi, Day, Closest, Level, Percent, Dollars,
            ],
        };
        if self == Self::Averages {
            out.extend((0..12).map(Sma));
        }
        if !extended {
            out.retain(|c| !matches!(c, AtTime | Pre | Post | PreChange));
        }
        out
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Sort {
    column: Column,
    ascending: bool,
    selected: u16,
    dollars: bool,
    group: Option<(MaSelection, f64)>,
    synced: Option<(Option<Column>, Option<bool>, bool)>,
    reset_section: bool,
}

impl Column {
    pub(super) fn title(self, preset: Preset, filters: &Filters) -> String {
        let period = |id| filters.period(preset, id);
        let units = |id: Metric| {
            filters
                .rule(preset, id)
                .unwrap_or_else(|| id.suggested(preset))
                .interval
                .suffix()
        };
        match self {
            Ticker => tr!("Symbol"),
            Trend => "30D",
            Adr => {
                return if period(Metric::Adr) == 20 {
                    "ADR %".into()
                } else {
                    format!("ADR {} %", period(Metric::Adr))
                };
            }
            Atr => return format!("ATR {}{}", period(Metric::Atr), units(Metric::Atr)),
            Average => {
                return format!(
                    "Avg vol {}{}",
                    period(Metric::AverageVolume),
                    units(Metric::AverageVolume)
                );
            }
            Relative => {
                return if period(Metric::Relative) == 10 && units(Metric::Relative) == "D" {
                    "RVol".into()
                } else {
                    format!(
                        "RVol {}{}",
                        period(Metric::Relative),
                        units(Metric::Relative)
                    )
                };
            }
            AtTime => "RVol @",
            Volume => tr!("Volume"),
            Pre => "Pre vol",
            Post => "Post vol",
            Cap => tr!("Mkt cap"),
            Price => tr!("Price"),
            PreChange => "Pre %",
            Change => tr!("Change"),
            Gain => {
                return filters
                    .rule(preset, Metric::Return)
                    .unwrap_or_else(|| Metric::Return.suggested(preset))
                    .horizon();
            }
            ReturnAt(i) => return Performance::LABELS[i].to_owned(),
            Below => {
                return format!(
                    "{} {}",
                    filters
                        .rule(preset, Metric::BelowHigh)
                        .unwrap_or_else(|| Metric::BelowHigh.suggested(preset))
                        .horizon(),
                    tr!("From high")
                );
            }
            Gap => "Gap %",
            Rsi => return format!("RSI {}{}", period(Metric::Rsi), units(Metric::Rsi)),
            Day => tr!("Date"),
            Closest => tr!("Closest MA"),
            Level => "SMA",
            Dollars => "Δ USD",
            Percent => "Δ %",
            Sma(i) => return format!("{} SMA", ma::name(i)),
            MatchingMas => tr!("Matching MAs"),
            Study(key) => return super::controls::criteria::title(key.metric, key.rule(preset)),
        }
        .to_owned()
    }
    fn width(self) -> f32 {
        match self {
            Ticker => 198.0,
            Trend => 94.0,
            Day => 104.0,
            Cap => 85.0,
            Average | Volume | Pre | Post | Price => 86.0,
            Relative | Rsi | Adr | Atr => 68.0,
            Below | Closest => 107.0,
            Dollars | Percent | Level => 75.0,
            MatchingMas | Sma(_) => 130.0,
            Study(_) => 99.0,
            Gain | ReturnAt(_) => 82.0,
            _ => 78.0,
        }
    }
    fn value(self, row: &Row, sort: &Sort) -> Option<f64> {
        let (m, e) = (&row.data, &row.extended);
        match self {
            Trend => m.trend.as_ref().map(|s| s[29] / s[0] - 1.0),
            Closest | Level | Percent | Dollars => {
                let d = m.averages.closest(sort.selected, sort.dollars)?;
                Some(match self {
                    Closest => d.index as f64,
                    Level => d.level,
                    Dollars => d.dollars,
                    _ => d.percent,
                })
            }
            Sma(i) => m
                .averages
                .distance(i)
                .map(|d| if sort.dollars { d.dollars } else { d.percent }),
            Ticker => None,
            MatchingMas => {
                let (group, limit) = sort.group?;
                let mask = group.hits(&m.averages, limit);
                let dollars = group.proximity.unit == ProximityUnit::Dollars;
                let d = m.averages.closest(mask, dollars)?;
                Some(if dollars {
                    d.dollars.abs()
                } else {
                    d.percent.abs()
                })
            }
            Study(key) => key
                .metric
                .reading(m, row.stock.cap, key.rule(Preset::SixMonths)),
            ReturnAt(i) => m.performance.value(i, m.price),
            Adr => m.adr,
            Atr => m.atr,
            Average => m.average,
            Relative => m.relative,
            AtTime => e.relative_at_time,
            Volume => Some(m.volume),
            Pre => e.pre_volume,
            Post => e.post_volume,
            Cap => row.stock.cap.value(),
            Price => Some(m.price),
            PreChange => e.pre_change,
            Change => m.change,
            Gain => m.gain,
            Below => m.below_high,
            Gap => m.gap,
            Rsi => m.rsi,
            Day => Some(m.day as f64),
        }
    }

    fn text(self, row: &Row, sort: &Sort) -> (String, Color32) {
        let Some(value) = self.value(row, sort) else {
            return ("—".into(), theme::text_tertiary());
        };
        let color = match self {
            Change | Gap | Gain | PreChange | Percent | Dollars | ReturnAt(_) => ma::ink(value),
            Study(key) if key.metric.signed() => ma::ink(value),
            Closest => ma::color(value as usize),
            _ => theme::text_primary(),
        };
        let text = match self {
            Closest => ma::name(value as usize),
            Study(Field {
                metric: Metric::Candle,
                ..
            }) => "✓".into(),
            Study(Field {
                metric: Metric::CrossEma | Metric::CrossSma,
                ..
            }) => {
                if value > 0. {
                    "↑".into()
                } else {
                    "↓".into()
                }
            }
            Study(key) => crate::model::screener::amount::caption(
                key.metric,
                (value * 10_000.).round() / 10_000.,
            ),
            Dollars => ma::signed(value),
            Percent => format!("{}%", ma::signed(value)),
            Price | Level => ma::money(value),
            Cap => {
                let prefix = if matches!(row.stock.cap, MarketCap::AtLeast(_)) {
                    "≥ "
                } else {
                    ""
                };
                format!("{prefix}{}", compact(value * 1_000_000.0))
            }
            Average | Volume | Pre | Post => compact(value),
            Change | Gap | Gain | PreChange | ReturnAt(_) => format!("{value:+.2}%"),
            Adr | Below => format!("{value:.2}%"),
            Day => {
                let (y, m, d) = civil_from_days(row.data.day);
                format!("{y}-{m:02}-{d:02}")
            }
            _ => format!("{value:.2}"),
        };
        (text, color)
    }
}

pub(super) fn compact(value: f64) -> String {
    for (scale, suffix) in [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")] {
        if value >= scale {
            let v = value / scale;
            return if v.fract().abs() < 1e-6 {
                format!("{v:.0}{suffix}")
            } else {
                format!("{v:.2}{suffix}")
            };
        }
    }
    format!("{value:.0}")
}

impl Sort {
    fn section_default(section: Section, dollars: bool) -> (Column, bool) {
        let column = match section {
            Section::Averages => {
                if dollars {
                    Dollars
                } else {
                    Percent
                }
            }
            Section::Hours => PreChange,
            _ => Gain,
        };
        (column, section == Section::Averages)
    }
    fn sync_fields(&mut self, prefs: &Preferences) {
        self.selected = prefs.selected_mas;
        self.group = prefs.overrides.get(&prefs.preset).and_then(|f| {
            Some((
                f.ma_selection()?,
                f.rule(prefs.preset, Metric::MaSelected)?.value,
            ))
        });
    }
    fn validate_column(&mut self, section: Section, prefs: &Preferences, extended: bool) {
        if !with_columns(prefs, section, &prefs.filters(), extended).contains(&self.column) {
            self.reset_keeping_basis(section);
        }
    }
    pub(super) fn prepare(&mut self, section: Section, prefs: &Preferences, extended: bool) {
        self.sync_fields(prefs);
        let incoming = (prefs.sort_column, prefs.sort_ascending, prefs.ma_dollars);
        if self.reset_section {
            self.reset_section = false;
            self.dollars = prefs.ma_dollars;
            if section == Section::Averages {
                self.column = if self.dollars { Dollars } else { Percent };
            }
        } else if self.synced != Some(incoming) {
            self.dollars = prefs.ma_dollars;
            if let Some(column) = prefs.sort_column {
                self.column = column;
                if let Some(ascending) = prefs.sort_ascending {
                    self.ascending = ascending;
                }
            } else if self.synced.is_some() && !matches!(self.column, Study(_)) {
                (self.column, self.ascending) = Self::section_default(section, self.dollars);
            }
            self.synced = Some(incoming);
        }
        self.validate_column(section, prefs, extended);
    }
    pub(super) fn write_to(&mut self, prefs: &mut Preferences) {
        prefs.ma_dollars = self.dollars;
        if matches!(self.column, Study(_)) {
            prefs.sort_column = None;
            prefs.sort_ascending = None;
        } else {
            prefs.sort_column = Some(self.column);
            prefs.sort_ascending = Some(self.ascending);
        }
        self.synced = Some((prefs.sort_column, prefs.sort_ascending, prefs.ma_dollars));
    }
    pub(super) fn sync_from(&mut self, section: Section, prefs: &Preferences, extended: bool) {
        self.reset_section = false;
        self.sync_fields(prefs);
        self.dollars = prefs.ma_dollars;
        if let Some(column) = prefs.sort_column {
            self.column = column;
            if let Some(ascending) = prefs.sort_ascending {
                self.ascending = ascending;
            } else {
                (_, self.ascending) = Self::section_default(section, self.dollars);
            }
        } else {
            (self.column, self.ascending) = Self::section_default(section, self.dollars);
        }
        self.synced = Some((prefs.sort_column, prefs.sort_ascending, prefs.ma_dollars));
        self.validate_column(section, prefs, extended);
    }
    pub(super) fn is_study(&self) -> bool {
        matches!(self.column, Study(_))
    }
    pub(super) fn prepare_unload(&mut self) -> bool {
        let had_reset = std::mem::take(&mut self.reset_section);
        had_reset || !matches!(self.column, Study(_))
    }
    pub(super) fn reset(&mut self, section: Section) {
        (self.column, self.ascending) = Self::section_default(section, false);
        self.dollars = false;
        self.reset_section = true;
    }
    fn reset_keeping_basis(&mut self, section: Section) {
        (self.column, self.ascending) = Self::section_default(section, self.dollars);
        self.reset_section = false;
    }
    fn select(&mut self, column: Column) {
        self.ascending = if self.column == column {
            !self.ascending
        } else {
            matches!(
                column,
                Ticker | Below | Percent | Dollars | Closest | Sma(_) | MatchingMas
            )
        };
        if matches!(column, Dollars | Percent) {
            self.dollars = column == Dollars;
        }
        self.column = column;
    }
    fn compare(&self, a: &Row, b: &Row) -> Ordering {
        let ticker = a.stock.ticker.cmp(&b.stock.ticker);
        let order = if self.column == Ticker {
            ticker
        } else {
            match (self.column.value(a, self), self.column.value(b, self)) {
                (Some(a), Some(b)) if matches!(self.column, Dollars | Percent | Sma(_)) => {
                    a.abs().total_cmp(&b.abs())
                }
                (Some(a), Some(b)) => a.total_cmp(&b),
                (Some(_), None) => return Ordering::Less,
                (None, Some(_)) => return Ordering::Greater,
                (None, None) => return ticker,
            }
        };
        (if self.ascending {
            order
        } else {
            order.reverse()
        })
        .then(ticker)
    }
}

fn cell(rect: Rect, left: f32, width: f32) -> Rect {
    Rect::from_min_size(rect.min + vec2(left, 0.0), vec2(width, rect.height()))
}

/// A local daily file can contain thousands of matches. Re-rank only when
/// its parameters change. Streaming lists stay on their small, uncached path.
#[derive(Default)]
pub(super) struct Ranked {
    key: Option<(Sort, String, i64, usize)>,
    order: Vec<usize>,
}
impl Ranked {
    pub(super) fn daily<'a>(
        &mut self,
        rows: &'a [Row],
        query: &str,
        sort: &Sort,
        stamp: i64,
    ) -> Vec<&'a Row> {
        let key = (*sort, query.trim().to_lowercase(), stamp, rows.len());
        if self.key.as_ref() != Some(&key) {
            self.order.clear();
            self.order.extend(
                rows.iter()
                    .enumerate()
                    .filter(|(_, r)| {
                        key.1.is_empty()
                            || r.stock.ticker.to_lowercase().contains(&key.1)
                            || r.stock.name.to_lowercase().contains(&key.1)
                    })
                    .map(|(i, _)| i),
            );
            self.order
                .sort_unstable_by(|&a, &b| sort.compare(&rows[a], &rows[b]));
            self.key = Some(key);
        }
        self.order.iter().map(|&index| &rows[index]).collect()
    }
}
pub(super) fn matching<'a>(rows: &'a [Row], query: &str, sort: &Sort) -> Vec<&'a Row> {
    let q = query.trim().to_lowercase();
    let mut displayed: Vec<_> = rows
        .iter()
        .filter(|r| {
            q.is_empty()
                || r.stock.ticker.to_lowercase().contains(&q)
                || r.stock.name.to_lowercase().contains(&q)
        })
        .collect();
    displayed.sort_by(|a, b| sort.compare(a, b));
    displayed
}

fn trend(ui: &Ui, rect: Rect, history: Option<&[f64; 30]>) {
    let Some(h) = history else {
        ma::label(
            ui,
            rect,
            "—",
            true,
            theme::text_tertiary(),
            12.0,
            kit::REGULAR,
        );
        return;
    };
    let high = h.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let low = h.iter().copied().fold(f64::INFINITY, f64::min);
    let mut r = rect.shrink2(vec2(6.0, 7.0));
    r = r
        .with_max_y(r.center().y + 9.0)
        .with_min_y(r.center().y - 9.0);
    let color = ma::ink(h[29] - h[0]);
    let line: Vec<_> = h
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let y = if high == low {
                0.5
            } else {
                ((v - low) / (high - low)) as f32
            };
            pos2(
                r.left() + r.width() * i as f32 / 29.0,
                r.bottom() - r.height() * y,
            )
        })
        .collect();
    let mut mesh = egui::Mesh::default();
    for (i, &p) in line.iter().enumerate() {
        mesh.colored_vertex(p, theme::with_alpha(color, 0.23));
        mesh.colored_vertex(pos2(p.x, r.bottom() + 1.0), Color32::TRANSPARENT);
        if i > 0 {
            let j = 2 * i as u32;
            mesh.add_triangle(j - 2, j - 1, j);
            mesh.add_triangle(j, j - 1, j + 1);
        }
    }
    let painter = ui.painter().with_clip_rect(rect);
    painter.add(egui::Shape::mesh(mesh));
    painter.add(egui::Shape::line(line, Stroke::new(1.25, color)));
}
fn ticker(ui: &Ui, r: Rect, row: &Row) {
    let symbol = &row.stock.ticker;
    let name = &row.stock.name;
    let width = kit::galley(
        ui,
        symbol,
        13.0,
        kit::SEMIBOLD,
        theme::text_primary(),
        f32::INFINITY,
    )
    .size()
    .x
    .ceil();
    let inset = 16.0;
    let can_fit = r.width() - 2.0 * inset;
    let available = (can_fit - width - 12.0).max(0.0);
    let label_width = width.max(56.0).min(can_fit);
    ma::label(
        ui,
        cell(r, inset, can_fit),
        symbol,
        false,
        theme::text_primary(),
        13.0,
        kit::SEMIBOLD,
    );
    if available > 32.0 && !name.is_empty() && name != symbol {
        let x = inset + label_width + 10.0;
        let name_rect = cell(r, x, (r.width() - x - 10.0).max(0.0));
        let text = kit::galley(
            ui,
            name,
            12.5,
            kit::REGULAR,
            theme::text_secondary(),
            name_rect.width(),
        );
        ui.painter().with_clip_rect(name_rect).galley(
            pos2(name_rect.left(), name_rect.center().y - text.size().y * 0.5),
            text,
            theme::text_secondary(),
        );
    }
}

pub(super) fn dollar_gap(d: Distance) -> String {
    let mut gap = ma::gap(d, true);
    gap.insert(usize::from(gap.starts_with(['+', '-'])), '$');
    gap
}

fn gaps(ui: &Ui, pad: Rect, d: Distance) {
    let bottom = pad.with_min_y(pad.center().y - 3.);
    let gaps = format!("{}  {}", dollar_gap(d), ma::gap(d, false));
    ma::label(
        ui,
        bottom,
        &gaps,
        true,
        ma::ink(d.dollars),
        11.,
        kit::MEDIUM,
    );
}

fn values(ui: &Ui, rect: Rect, col: Column, row: &Row, sort: &Sort, hits: u16) {
    let pad = rect.shrink2(vec2(10.0, 0.0));
    match col {
        Trend => trend(ui, pad, row.data.trend.as_ref()),
        Ticker => ticker(ui, rect, row),
        MatchingMas => {
            if let Some((group, _)) = sort.group
                && let Some(d) = row
                    .data
                    .averages
                    .closest(hits, group.proximity.unit == ProximityUnit::Dollars)
            {
                let top = pad.with_max_y(pad.center().y);
                let tally = format!("{}/{}", hits.count_ones(), group.mask.count_ones());
                ma::label(
                    ui,
                    top,
                    &tally,
                    false,
                    theme::text_secondary(),
                    12.,
                    kit::REGULAR,
                );
                ma::label(
                    ui,
                    top,
                    &ma::name(d.index),
                    true,
                    ma::color(d.index),
                    12.5,
                    kit::SEMIBOLD,
                );
                gaps(ui, pad, d);
            } else {
                ma::label(
                    ui,
                    pad,
                    "—",
                    true,
                    theme::text_tertiary(),
                    12.75,
                    kit::REGULAR,
                );
            }
        }
        Sma(i) if row.data.averages.distance(i).is_some() => {
            let d = row.data.averages.distance(i).unwrap();
            let top = pad.with_max_y(pad.center().y);
            let value = ma::money(d.level);
            if hits & (1 << i) != 0 {
                let width = kit::galley(
                    ui,
                    &value,
                    12.5,
                    kit::MEDIUM,
                    theme::text_primary(),
                    f32::INFINITY,
                )
                .size()
                .x;
                let mark = Rect::from_center_size(
                    pos2(top.right() - width - 10., top.center().y),
                    vec2(11., 11.),
                );
                icons::paint(
                    &ui.painter().with_clip_rect(top),
                    mark,
                    Icon::Check,
                    ma::color(i),
                );
            }
            ma::label(
                ui,
                top,
                &value,
                true,
                theme::text_primary(),
                12.5,
                kit::MEDIUM,
            );
            gaps(ui, pad, d);
        }
        _ => {
            let (value, color) = col.text(row, sort);
            let weight = if matches!(col, Closest | Price) {
                kit::SEMIBOLD
            } else {
                kit::REGULAR
            };
            ma::label(ui, pad, &value, true, color, 12.75, weight);
        }
    }
}

/// Keep horizons side by side in calendar order. A configured return sharing
/// one of those horizons uses the same column, including the default sort.
fn result_columns(
    section: Section,
    extended: bool,
    preset: Preset,
    filters: &Filters,
) -> Vec<Column> {
    let mut fields = section.columns(extended);
    let group = fields.iter().position(|c| *c == Gain);
    let current = filters
        .rule(preset, Metric::Return)
        .unwrap_or_else(|| Metric::Return.suggested(preset));
    if let Some(index) = group {
        let selected = Performance::index(current);
        let mut returns = (0..Performance::LABELS.len())
            .map(|i| {
                if selected == Some(i) {
                    Gain
                } else {
                    ReturnAt(i)
                }
            })
            .collect::<Vec<_>>();
        if selected.is_none() {
            returns.push(Gain);
        }
        fields.splice(index..=index, returns);
    }
    let mut extra = Vec::new();
    let active = filters.active(preset).collect::<Vec<_>>();
    let mut counts = std::collections::BTreeMap::new();
    for &(id, _) in &active {
        *counts.entry(id).or_insert(0_usize) += 1;
    }
    for (id, r) in active {
        let key = r.field(id);
        let repeated = filters
            .rule(preset, id)
            .is_some_and(|base| base.field(id) != key);
        if id == Metric::Return && group.is_some() && (!repeated || Performance::index(r).is_some())
        {
            continue;
        }
        let other_interval = counts[&id] > 1;
        let native = match id {
            Metric::Rsi => Some(Rsi),
            Metric::Atr => Some(Atr),
            Metric::Adr => Some(Adr),
            Metric::AverageVolume => Some(Average),
            Metric::BelowHigh => Some(Below),
            Metric::Relative => Some(Relative),
            _ => None,
        };
        if other_interval && let Some(column) = native {
            fields.retain(|c| *c != column);
        }
        if matches!(id, Metric::MaSelected | Metric::MaDistance)
            || id.extra()
            || repeated
            || other_interval
        {
            extra.push(key);
        }
    }
    extra.sort_by_key(|k| (k.metric, k.interval, k.period));
    let start = if section == Section::Performance {
        fields.iter().rposition(|c| matches!(c, ReturnAt(_) | Gain))
    } else {
        fields.iter().position(|c| *c == Price)
    }
    .unwrap_or(0)
        + 1;
    let applied = extra
        .into_iter()
        .filter_map(|key| match key.metric {
            Metric::MaSelected => Some(MatchingMas),
            Metric::MaDistance => {
                let column = Sma(usize::from(key.period));
                (!fields.contains(&column)).then_some(column)
            }
            _ => Some(Study(key)),
        })
        .collect::<Vec<_>>();
    fields.splice(start..start, applied);
    fields
}

/// Only offer fields the existing result set can display. Dynamic studies come
/// from the applied filters. Changing the grid never creates a supplier request.
pub(super) fn choices(prefs: &Preferences, section: Section, extended: bool) -> Vec<Column> {
    let filters = prefs.filters();
    choices_with_filters(prefs, section, &filters, extended)
}

fn choices_with_filters(
    prefs: &Preferences,
    section: Section,
    filters: &Filters,
    extended: bool,
) -> Vec<Column> {
    let base = result_columns(section, extended, prefs.preset, filters);
    let mut choices = Vec::new();
    for page in Section::all(extended) {
        for col in result_columns(page, extended, prefs.preset, filters) {
            if !matches!(col, Ticker | Study(_)) && !base.contains(&col) && !choices.contains(&col)
            {
                choices.push(col);
            }
        }
    }
    choices
}

fn with_columns(
    prefs: &Preferences,
    section: Section,
    filters: &Filters,
    extended: bool,
) -> Vec<Column> {
    let mut fields = result_columns(section, extended, prefs.preset, filters);
    if !prefs.columns.is_empty() {
        // Validate stored column IDs against the catalog, including SMA and return indices.
        let choices = choices_with_filters(prefs, section, filters, extended);
        let mut position = fields.iter().position(|c| *c == Price).unwrap_or(0) + 1;
        for &column in &prefs.columns {
            if choices.contains(&column) && !fields.contains(&column) {
                fields.insert(position, column);
                position += 1;
            }
        }
    }
    fields
}

#[derive(Default)]
pub(super) struct Selection {
    pub(super) cursor: Option<String>,
    group: kit::row_keys::Selection<String>,
    /// The rows in view in the last frame, from the top.
    pub(super) seen: Vec<String>,
}

impl Selection {
    pub(super) fn contains(&self, ticker: &String) -> bool {
        self.group.contains(self.cursor.as_ref(), ticker)
    }

    /// A press on a row makes it the current one. It opens the row's chart too where one click
    /// does that, and on the second click of a double-click anywhere else: a second click on the
    /// same row, as a live sort can put another one under the pointer in between.
    pub(super) fn click(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        ticker: &String,
        reach: Reach,
    ) -> Option<super::Action> {
        if !response.clicked() {
            return None;
        }
        if ui.input(|i| i.modifiers.command) {
            self.group.toggle(&mut self.cursor, ticker.clone());
            return None;
        }
        self.group.clear();
        let was_current = self.cursor.replace(ticker.clone()).as_ref() == Some(ticker);
        (reach.click_opens || was_current && response.double_clicked())
            .then(|| super::Action::Chart(ticker.clone()))
    }

    /// The menu of a right-click on a row. The row is the current one from then on, unless it is
    /// part of the selection, which stays.
    pub(super) fn menu(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        ticker: &String,
        displayed: &[&Row],
        add: Option<&str>,
    ) -> Option<super::Action> {
        if response.secondary_clicked() && !self.contains(ticker) {
            self.group.clear();
            self.cursor = Some(ticker.clone());
        }
        super::controls::place::row_menu(ui, response, ticker, add, || self.tickers(displayed))
    }

    fn tickers(&self, displayed: &[&Row]) -> Vec<String> {
        displayed
            .iter()
            .filter(|row| self.contains(&row.stock.ticker))
            .map(|row| row.stock.ticker.clone())
            .collect()
    }

    pub(super) fn keys(
        &mut self,
        ui: &Ui,
        displayed: &[&Row],
        reach: Reach,
    ) -> (Option<super::Action>, Option<usize>) {
        use kit::row_keys::Intent;
        if !reach.keys || !kit::focus::chords_reach(ui) || kit::focus::any_menu_open(ui.ctx()) {
            return (None, None);
        }
        let pos = |cursor: Option<&String>| {
            cursor.and_then(|symbol| displayed.iter().position(|r| r.stock.ticker == *symbol))
        };
        if ui.input_mut(|i| crate::ui::shortcut::OPEN_ROW.consume_once(i)) {
            return (
                pos(self.cursor.as_ref())
                    .map(|i| super::Action::Chart(displayed[i].stock.ticker.clone())),
                None,
            );
        }
        let Some(intent) = Intent::take(ui, true, true) else {
            return (None, None);
        };
        if intent == Intent::Flag {
            let tickers = self.tickers(displayed);
            return (
                (!tickers.is_empty()).then_some(super::Action::Flag(tickers)),
                None,
            );
        }
        let order: Vec<_> = displayed.iter().map(|r| r.stock.ticker.clone()).collect();
        let before = self.cursor.clone();
        self.group.apply(intent, &mut self.cursor, &order);
        let plain = matches!(intent, Intent::Move { extend: false, .. });
        let opened = self
            .cursor
            .clone()
            .filter(|_| plain && reach.follow && self.cursor != before)
            .map(super::Action::Browse);
        (opened, pos(self.cursor.as_ref()))
    }
}

/// Only two complete batches, keyed by request and then ticker. File scans can
/// hold 50k rows so never retain copies for this short animation.
#[derive(Default)]
pub(super) struct Flashes {
    latest: Option<(u64, Vec<Row>)>,
    previous: std::collections::HashMap<String, Row>,
    started: f64,
}

impl Flashes {
    pub(super) fn complete(&mut self, key: u64, rows: &[Row], now: f64) {
        self.cancel();
        if rows.len() > crate::service::screener::LIMIT {
            self.latest = None;
            return;
        }
        if let Some((old_key, old_rows)) = self.latest.replace((key, rows.to_vec()))
            && key == old_key
        {
            self.previous.extend(
                old_rows
                    .into_iter()
                    .map(|row| (row.stock.ticker.clone(), row)),
            );
            self.started = now;
        }
    }
    pub(super) fn cancel(&mut self) {
        self.previous.clear();
    }

    fn opacity(&mut self, now: f64) -> f32 {
        let weight = 1.0 - ((now - self.started).max(0.) / 0.9) as f32;
        if weight <= 0. {
            self.cancel();
        }
        if self.previous.is_empty() { 0. } else { weight }
    }

    fn movement(col: Column, row: &Row, prev: &Row, sort: &Sort) -> Option<f64> {
        match col {
            Ticker
            | Closest
            | Day
            | Trend
            | MatchingMas
            | Study(Field {
                metric: Metric::Candle | Metric::CrossEma | Metric::CrossSma,
                ..
            }) => return None,
            Level | Percent | Dollars if Closest.value(row, sort) != Closest.value(prev, sort) => {
                return None;
            }
            Cap if !matches!(
                (row.stock.cap, prev.stock.cap),
                (MarketCap::Millions(_), MarketCap::Millions(_))
            ) =>
            {
                return None;
            }
            _ => (),
        }
        let delta = col.value(row, sort)? - col.value(prev, sort)?;
        if delta == 0. || !delta.is_finite() {
            return None;
        }
        // Never suggest the number changed when it rounds to the same label.
        if !matches!(col, Sma(_)) && col.text(row, sort).0 == col.text(prev, sort).0 {
            return None;
        }
        Some(delta)
    }
}

/// What the rows may do this frame, with the keyboard and in their menu.
#[derive(Clone, Copy)]
pub(super) struct Reach<'a> {
    pub keys: bool,
    /// One click opens a row; otherwise it only selects it.
    pub click_opens: bool,
    /// The arrows open the row they reach.
    pub follow: bool,
    /// [`super::Spot::add_label`].
    pub add: Option<&'a str>,
}

/// Brings price, change and the column sorted by to the front where the table is narrow, or
/// where the column sorted by would be out of view. Only the order drawn changes; the columns the
/// person keeps are not touched. Returns whether it did.
fn lead_with_the_essentials(
    columns: &mut [(Column, f32, String)],
    sorted: Column,
    viewport: f32,
) -> bool {
    let mut end = 0.0;
    let in_view = columns.iter().any(|(column, width, _)| {
        end += width;
        *column == sorted && end <= viewport
    });
    if in_view && viewport >= super::controls::place::NARROW {
        return false;
    }
    let lead = [Ticker, Price, Change, sorted];
    columns.sort_by_key(|(column, ..)| {
        lead.iter()
            .position(|first| first == column)
            .unwrap_or(lead.len())
    });
    true
}

pub(super) fn show(
    ui: &mut Ui,
    displayed: Vec<&Row>,
    view: &mut super::View,
    prefs: &mut Preferences,
    flags: Option<&crate::model::watchlist::layout::Flags>,
    reach: Reach,
    mut daily_sort: Option<Sort>,
) -> Option<super::Action> {
    let section = view.shown_section();
    let daily = view.daily;
    let sort = match &mut daily_sort {
        Some(sort) => sort,
        None => &mut view.sort,
    };
    let mut clicked_sort = None;
    let selection = &mut view.selection;
    let flashes = &mut view.flashes;
    let resorted = &mut view.resorted;
    let opacity = flashes.opacity(ui.input(|i| i.time));
    let (mut pick, scroll_to) = selection.keys(ui, &displayed, reach);
    let viewport = ui.available_width();
    let filters = prefs.filters();
    let compact = viewport < 1070.0;
    let extended = prefs.extended && !daily;
    let fields = with_columns(prefs, section, &filters, extended);
    if !fields.contains(&sort.column) {
        sort.reset_keeping_basis(section);
        if !daily {
            sort.write_to(prefs);
        }
    }
    let mut columns: Vec<_> = fields
        .into_iter()
        .map(|col| {
            let title = col.title(prefs.preset, &filters);
            let label = kit::galley(
                ui,
                &title,
                12.0,
                kit::MEDIUM,
                theme::text_secondary(),
                f32::INFINITY,
            );
            let width = if col == Ticker && compact {
                96.0
            } else {
                col.width().max(label.size().x.ceil() + 30.0)
            };
            (col, width, title)
        })
        .collect();
    let leads = lead_with_the_essentials(&mut columns, sort.column, viewport);
    let minimum = columns.iter().map(|c| c.1).sum::<f32>();
    let width = minimum.max(viewport);
    let extra = (width - minimum).max(0.0);
    let share = (extra * 0.30).min(104.0);
    columns[0].1 += share;
    let rest = (extra - share) / (columns.len() - 1) as f32;
    for cell in &mut columns[1..] {
        cell.1 += rest;
    }
    let height = if section == Section::Averages {
        48.0
    } else {
        34.0
    };
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    let line = Stroke::new(1.0, theme::ink(22));
    let left_edge = ui.cursor().left();
    let mut sideways = egui::ScrollArea::horizontal()
        .id_salt(("stocks-x", section))
        .auto_shrink([false, false]);
    if std::mem::take(resorted) && leads {
        // The heading clicked is at the front now.
        sideways = sideways.horizontal_scroll_offset(0.0);
    }
    sideways.show(ui, |ui| {
        ui.set_min_width(width);
        let (head, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
        let pinned = left_edge.max(head.left());
        let frozen = columns[0].1;
        let scrolled = pinned > head.left() + 1.0;
        ui.painter().rect_filled(head, 0.0, theme::ink(6));
        let mut offset = 0.0;
        for (col, w, title) in &columns {
            let fixed = *col == Ticker;
            let rect = cell(head, if fixed { pinned - head.left() } else { offset }, *w);
            offset += w;
            let clip = if fixed {
                rect
            } else {
                rect.with_min_x(rect.left().max(pinned + frozen))
            };
            if !clip.is_positive() || !ui.is_rect_visible(clip) {
                continue;
            }
            let hit = ui
                .interact(
                    clip,
                    ui.scope_id().with(("stock-head", col)),
                    Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if hit.clicked() {
                sort.select(*col);
                sort.write_to(prefs);
                if daily {
                    clicked_sort = Some(*sort);
                }
                *resorted = true;
            }
            let active = *col == sort.column;
            if hit.hovered() {
                ui.painter().rect_filled(clip, 0.0, theme::ink(11));
            }
            let color = if let Sma(i) = col {
                ma::color(*i)
            } else if active || hit.hovered() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            };
            hit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title));
            let right = rect.right() - 10.0;
            let left = rect.left() + 16.0;
            let label = kit::galley(ui, title, 12.0, kit::MEDIUM, color, f32::INFINITY);
            let x = if fixed {
                left
            } else if *col == Trend {
                rect.center().x - label.size().x / 2.0
            } else {
                right - label.size().x
            };
            let painter = ui.painter().with_clip_rect(clip);
            if active {
                let cx = if fixed || *col == Trend {
                    x + label.size().x + 10.0
                } else {
                    x - 10.0
                };
                icons::paint(
                    &painter,
                    Rect::from_center_size(pos2(cx, rect.center().y), vec2(12.0, 12.0)),
                    if sort.ascending {
                        Icon::ArrowUp
                    } else {
                        Icon::ArrowDown
                    },
                    color,
                );
            }
            painter.galley(
                pos2(x, rect.center().y - label.size().y * 0.5),
                label,
                color,
            );
            if fixed && scrolled {
                painter.vline(rect.right() - 1.0, rect.y_range(), line);
            }
        }
        ui.painter().hline(head.x_range(), head.bottom(), line);
        egui::ScrollArea::vertical()
            .id_salt(("stocks-y", section))
            .auto_shrink([false, false])
            .show_rows(ui, height, displayed.len(), |ui, range| {
                if let Some(index) = scroll_to {
                    let top = ui.cursor().top() + (index as f32 - range.start as f32) * height;
                    ui.scroll_to_rect(
                        Rect::from_min_size(pos2(pinned, top), vec2(frozen, height)),
                        None,
                    );
                }
                for i in range {
                    let row = displayed[i];
                    selection.seen.push(row.stock.ticker.clone());
                    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
                    let hit = ui
                        .interact(
                            rect,
                            ui.scope_id().with(("stock", &row.stock.ticker)),
                            Sense::click(),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    hit.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, &row.stock.ticker)
                    });
                    let ticker_id = &row.stock.ticker;
                    let selected = selection.contains(ticker_id);
                    let prior = flashes.previous.get(ticker_id);
                    if selected || hit.hovered() || hit.has_focus() {
                        ui.painter().rect_filled(
                            rect,
                            0.0,
                            theme::ink(if selected { 27 } else { 13 }),
                        );
                    }
                    if let Some(chosen) = selection.click(ui, &hit, ticker_id, reach) {
                        pick = Some(chosen);
                    }
                    if let Some(chosen) = selection.menu(ui, &hit, ticker_id, &displayed, reach.add)
                    {
                        pick = Some(chosen);
                    }
                    ui.painter().hline(rect.x_range(), rect.bottom(), line);
                    let old = ui.clip_rect();
                    ui.set_clip_rect(old.intersect(old.with_min_x(pinned + frozen)));
                    let hits = sort
                        .group
                        .map_or(0, |(group, limit)| group.hits(&row.data.averages, limit));
                    let mut x = frozen;
                    for (c, w, _) in &columns[1..] {
                        let r = cell(rect, x, *w);
                        if ui.is_rect_visible(r) {
                            if let Some(prev) = prior
                                && let Some(change) = Flashes::movement(*c, row, prev, sort)
                            {
                                ui.painter().rect_filled(
                                    r.shrink(1.),
                                    2.,
                                    ma::ink(change).gamma_multiply(opacity * 0.29),
                                );
                                ui.ctx()
                                    .request_repaint_after(std::time::Duration::from_millis(33));
                            }
                            values(ui, r, *c, row, sort, hits);
                            if hits != 0
                                && *c == MatchingMas
                                && hit
                                    .hover_pos()
                                    .is_some_and(|p| r.contains(p) && ui.clip_rect().contains(p))
                            {
                                let lines = (0..12)
                                    .filter(|&i| hits & (1 << i) != 0)
                                    .filter_map(|i| row.data.averages.distance(i))
                                    .map(|d| {
                                        format!(
                                            "{}   ${}   Δ {}   {}",
                                            ma::name(d.index),
                                            ma::money(d.level),
                                            dollar_gap(d),
                                            ma::gap(d, false)
                                        )
                                    })
                                    .collect::<Vec<_>>();
                                hit.clone().on_hover_text(lines.join("\n"));
                            }
                        }
                        x += w;
                    }
                    ui.set_clip_rect(old);
                    let identity = cell(rect, pinned - rect.left(), frozen);
                    ticker(ui, identity, row);
                    if let Some(flags) = flags
                        && !flags.is_empty()
                        && let Some(flag) = flags.get(
                            &local_charts_market_core::InstrumentId::new(prefs.source, ticker_id)
                                .key(),
                        )
                    {
                        crate::ui::watchlist::style::paint_flag(
                            ui.painter(),
                            identity.left(),
                            identity.center().y,
                            *flag,
                        );
                    }
                    if scrolled {
                        ui.painter().vline(identity.right(), rect.y_range(), line);
                    }
                    if !row.stock.name.is_empty()
                        && hit.hover_pos().is_some_and(|p| identity.contains(p))
                    {
                        hit.on_hover_text(format!("{} · {}", row.stock.ticker, row.stock.name));
                    }
                }
            });
    });
    if let Some(updated) = clicked_sort {
        view.sort = updated;
    }
    pick
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::Kline;
    use local_charts_market_core::screener::{Candidate, Metrics, MovingAverages};

    #[test]
    fn ma_columns_sort_by_closeness_and_leave_missing_values_last_in_both_directions() {
        let mut sort = Sort::default();
        sort.reset(Section::Averages);
        assert_eq!(sort.column, Percent);
        assert!(sort.ascending);
        sort.select(Dollars);
        assert!(sort.dollars && sort.ascending);
        sort.select(Dollars);
        assert!(!sort.ascending);
        sort.select(Percent);
        assert!(!sort.dollars && sort.ascending);
    }

    #[test]
    fn closest_ma_agrees_with_moving_averages_in_percent_and_dollar_modes() {
        let bars: Vec<Kline> = (1..=30)
            .map(|i| Kline {
                open_time: i * 86_400_000,
                close_time: (i + 1) * 86_400_000 - 1,
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.0,
                volume: 100_000.0,
            })
            .collect();
        let mut data = Metrics::calculate(&bars, 6).unwrap();
        let mut levels = [None; 12];
        levels[0] = Some(99.0);
        levels[1] = Some(101.01);
        let averages = MovingAverages {
            day: 20_620,
            close: 100.0,
            levels,
        };
        data.day = averages.day;
        data.price = averages.close;
        data.averages = averages;
        let row = Row {
            stock: Candidate {
                ticker: "TEST".into(),
                name: "Test Corp".into(),
                cap: MarketCap::Millions(500.0),
            },
            data,
            extended: Default::default(),
        };
        let selected = 0b11;
        let mut sort = Sort {
            selected,
            ..Sort::default()
        };
        sort.dollars = false;
        assert_eq!(
            Closest.value(&row, &sort),
            Some(averages.closest(selected, false).unwrap().index as f64)
        );
        assert_eq!(Closest.value(&row, &sort), Some(1.0));
        sort.dollars = true;
        assert_eq!(
            Closest.value(&row, &sort),
            Some(averages.closest(selected, true).unwrap().index as f64)
        );
        assert_eq!(Closest.value(&row, &sort), Some(0.0));

        // The group has its own basis, side and eligible levels. A filter sort ranks
        // the closest qualifying gap even if Closest MA is set to something else.
        let id = Metric::MaSelected;
        let p = Preset::Liquid;
        let rule = id.suggested(p);
        let column = MatchingMas;
        let mut filters = p.defaults();
        assert!(filters.set(p, id, Some(rule)));
        let cols = result_columns(Section::Overview, false, p, &filters);
        assert!(cols.contains(&column) && cols.contains(&Closest));
        let single = Metric::MaDistance;
        let level = single.suggested(p);
        assert!(filters.set(p, single, Some(level)));
        let primary = Sma(usize::from(level.period));
        for section in [Section::Overview, Section::Averages] {
            let cols = result_columns(section, false, p, &filters);
            assert_eq!(cols.iter().filter(|&&c| c == primary).count(), 1);
        }
        let mut prefs = Preferences {
            preset: p,
            ..Default::default()
        };
        prefs.set_filters(filters);
        for selected in [primary, MatchingMas] {
            let mut saved = Sort::default();
            saved.select(selected);
            saved.write_to(&mut prefs);
            let mut restored = Sort::default();
            restored.prepare(Section::Overview, &prefs, prefs.extended);
            assert_eq!(restored.column, selected);
            assert!(restored.ascending);
        }
        let mut group = MaSelection {
            mask: selected,
            ..Default::default()
        };
        sort.group = Some((group, 2.));
        sort.select(column);
        assert!(sort.ascending);
        assert_eq!(
            column.value(&row, &sort),
            Some(averages.distance(1).unwrap().percent.abs())
        );
        group.proximity.side = local_charts_market_core::screener::ProximitySide::Above;
        sort.group = Some((group, 2.));
        assert_eq!(
            column.value(&row, &sort),
            Some(averages.distance(0).unwrap().percent.abs())
        );
        sort.group = Some((group, 0.25));
        assert_eq!(column.value(&row, &sort), None);
        assert_eq!(Closest.value(&row, &sort), Some(0.0));
    }

    #[test]
    fn flashes_only_compare_available_values_for_matching_symbols_and_requests() {
        let mut rows = super::super::tests::sample_rows();
        let mut flashes = Flashes::default();
        flashes.complete(1, &rows, 0.);
        assert_eq!(flashes.opacity(0.), 0.);
        rows.reverse();
        rows[0].data.price += 1.;
        rows[0].extended.pre_change = Some(4.);
        flashes.complete(1, &rows, 2.);
        let sort = Sort::default();
        assert!(flashes.opacity(2.1) > 0.);
        let prior = &flashes.previous["ABC"];
        assert_eq!(prior.stock.ticker, "ABC");
        assert_eq!(Flashes::movement(Price, &rows[0], prior, &sort), Some(1.));
        assert_eq!(Flashes::movement(PreChange, &rows[0], prior, &sort), None);
        assert_eq!(
            Flashes::movement(Price, &rows[1], &flashes.previous["XYZ"], &sort),
            None
        );
        assert_eq!(flashes.opacity(3.), 0.);
        assert!(flashes.previous.is_empty());
        flashes.complete(2, &rows, 4.);
        assert_eq!(flashes.opacity(4.), 0.);
    }
}
