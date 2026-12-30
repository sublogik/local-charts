//! Staged edits and inline changes share one amount parser and validation path.
use super::*;
use crate::model::screener::amount::{self, caption};
use crate::model::screener::financial;
use crate::ui::fundamentals::labels;
use Comparison::*;
use Metric::*;
use local_charts_market_core::screener::{
    Comparison, Field, Filters, MaProximity, MaRequirement, MaSelection, Metric, Performance,
    ProximitySide, ProximityUnit, Rule,
};
pub(super) mod editor;
mod ribbon;

#[derive(Default)]
pub(in crate::ui::workspace::screener) struct Desk {
    pub presets_hidden: bool,
    pub collapsed: bool,
    pub browse: bool,
    pub daily: bool,
    pub search: String,
    pub draft: Option<Draft>,
    quick: Option<Quick>,
    focus_search: bool,
    matches: Option<Catalog>,
}
struct Catalog {
    query: String,
    revision: u64,
    preset: local_charts_market_core::screener::Preset,
    ids: std::sync::Arc<[(Metric, Option<Field>)]>,
}
pub(in crate::ui::workspace::screener) struct Draft {
    id: Metric,
    original: Option<Field>,
    custom_horizon: bool,
    rule: Rule,
    selection: MaSelection,
    period: String,
    value: String,
    upper: String,
}
impl Draft {
    fn sibling(
        &self,
        filters: &Filters,
        preset: local_charts_market_core::screener::Preset,
    ) -> Option<Rule> {
        use local_charts_market_core::screener::Interval::*;
        let id = self.id;
        let available = |r: &Rule| id.valid(*r) && !filters.contains(preset, r.field(id));
        if id.months() {
            let first = Performance::MONTHS.into_iter().map(|n| Rule {
                period: n.max(1),
                interval: if n == 0 { Week } else { Day },
                ..self.rule
            });
            return first
                .chain((1..=60).map(|period| Rule {
                    period,
                    interval: Day,
                    ..self.rule
                }))
                .find(available);
        }
        if id.intervals()
            && let Some(r) = [Day, Week, Month]
                .into_iter()
                .map(|interval| Rule {
                    interval,
                    ..self.rule
                })
                .find(available)
        {
            return Some(r);
        }
        let periods = [20, 50, 100, 200, 5, 10, 14, 21].into_iter().chain(0..=250);
        periods
            .filter(|&n| n != 0 || !matches!(id, Growth(_)))
            .map(|period| Rule {
                period,
                ..self.rule
            })
            .find(available)
    }
}
struct Quick {
    id: Metric,
    key: Field,
    unit: ProximityUnit,
    value: String,
    focus: bool,
}

pub(in crate::ui::workspace::screener) fn name(id: Metric) -> &'static str {
    match id {
        Adr => "ADR",
        Atr => "ATR",
        AverageVolume => tr!("Average volume"),
        BelowHigh => tr!("From high"),
        Breakout => tr!("Breakout"),
        Change => tr!("Change"),
        Gap => tr!("Gap"),
        MarketCap => tr!("Market cap"),
        PostVolume => tr!("Post-market volume"),
        PreChange => tr!("Pre-market change"),
        PreVolume => tr!("Pre-market volume"),
        Price => tr!("Price"),
        Turnover => tr!("Price × Volume"),
        Pullback => tr!("Pullback"),
        Range => tr!("Range"),
        Relative => tr!("Relative volume"),
        RelativeAtTime => tr!("Relative volume at time"),
        Return => tr!("Return"),
        Rsi => "RSI",
        Volume => tr!("Volume"),
        Open => tr!("Open"),
        High => tr!("High"),
        Low => tr!("Low"),
        Previous => tr!("Previous close"),
        ChangeUsd => "Δ USD",
        VolumeChange => "Δ Volume %",
        HighN => "HHV",
        LowN => "LLV",
        FromLow => tr!("From low"),
        Ytd => "YTD %",
        Roc => "ROC",
        TrueRange => "TR",
        AtrPercent => "ATR %",
        Sma => "SMA",
        VsSma => "Δ SMA %",
        Ema => "EMA",
        VsEma => "Δ EMA %",
        Wma => "WMA",
        VsWma => "Δ WMA %",
        Vwma => "VWMA",
        VsVwma => "Δ VWMA %",
        Rma => "RMA",
        VsRma => "Δ RMA %",
        Hma => "HMA",
        VsHma => "Δ HMA %",
        Dema => "DEMA",
        VsDema => "Δ DEMA %",
        Tema => "TEMA",
        VsTema => "Δ TEMA %",
        CrossSma => "Price × SMA",
        CrossEma => "Price × EMA",
        Macd => "MACD 12/26",
        MacdSignal => "MACD 12/26/9",
        MacdHist => "MACD Δ 12/26/9",
        BbTop => "BB +2σ",
        BbBottom => "BB −2σ",
        BbPercent => "BB %B",
        BbWidth => "BB Width %",
        KcTop => "KC +2 ATR",
        KcBottom => "KC −2 ATR",
        Donchian => "Donchian %",
        StandardDeviation => "σ Close",
        Volatility => "HV %",
        Momentum => tr!("Momentum"),
        Cci => "CCI",
        Mfi => "MFI",
        Cmf => "CMF",
        StochK => "Stoch %K",
        StochD => "Stoch %D",
        StochRsi => "Stoch RSI",
        Williams => "Williams %R",
        AroonUp => "Aroon ↑",
        AroonDown => "Aroon ↓",
        Ao => "AO 5/34",
        Uo => "UO 7/14/28",
        Adx => "ADX",
        DiPlus => "DI+",
        DiMinus => "DI−",
        Bop => "BOP",
        Candle => tr!("Candlestick pattern"),
        BullRun => tr!("Consecutive up bars"),
        BearRun => tr!("Consecutive down bars"),
        DistanceHigh52 => "52W High Δ %",
        DistanceLow52 => "52W Low Δ %",
        MaSelected => tr!("Near selected MAs"),
        MaDistance => tr!("MA distance"),
        Report(i) | Growth(i) => financial::field(i)
            .map(labels::metric)
            .unwrap_or_else(|| tr!("Unavailable")),
        Valuation(i) => financial::valuation(i)
            .map(labels::valuation)
            .unwrap_or_else(|| tr!("Unavailable")),
    }
}
pub(in crate::ui::workspace::screener) fn title(id: Metric, r: Rule) -> String {
    let name = match id {
        Relative => "RVol",
        RelativeAtTime => "RVol @",
        Turnover => "Price × Vol",
        MarketCap => tr!("Mkt cap"),
        AverageVolume => "Avg vol",
        PreVolume => "Pre vol",
        PostVolume => "Post vol",
        PreChange => "Pre %",
        _ => name(id),
    };
    if id.financial() {
        let period = match r.period {
            1 => " FY",
            2 => " FQ",
            3 => " FH",
            4 => " TTM",
            _ => "",
        };
        let change = if matches!(id, Growth(_)) { " YoY" } else { "" };
        format!("{name}{change}{period}")
    } else if id == Candle {
        let pattern = local_charts_market_core::screener::PATTERNS
            .get(usize::from(r.period))
            .copied()
            .unwrap_or(name);
        format!("{pattern} {}", r.interval.suffix())
    } else if id.days() {
        format!("{} {}{}", name, r.period, r.interval.suffix())
    } else if id.intervals() {
        format!("{name} {}", r.interval.suffix())
    } else if id.months() {
        format!("{} {}", name, r.horizon())
    } else if id == MaDistance {
        format!("Δ {} SMA", ma::name(usize::from(r.period).min(11)))
    } else {
        name.into()
    }
}
fn operator(op: Comparison) -> &'static str {
    match op {
        AtLeast => "≥",
        Above => ">",
        AtMost => "≤",
        Below => "<",
        Between => "↔",
    }
}
/// Proximity rules follow their chosen unit in the editor, ribbon and inline input.
fn amount_metric(id: Metric, unit: ProximityUnit) -> Metric {
    if matches!(id, MaSelected | MaDistance) && unit == ProximityUnit::Dollars {
        Price
    } else {
        id
    }
}

fn limits(id: Metric, r: Rule, unit: ProximityUnit) -> String {
    let id = amount_metric(id, unit);
    if id == Candle {
        return "✓".to_owned();
    }
    let left = caption(id, r.value);
    if r.comparison == Between {
        format!("{} – {}", left, caption(id, r.upper))
    } else {
        left
    }
}
fn normalized(id: Metric, mut r: Rule, unit: ProximityUnit, v: &str, upper: &str) -> Option<Rule> {
    let amount = amount_metric(id, unit);
    r.value = amount::parse(amount, v)?;
    if r.comparison == Between {
        r.upper = amount::parse(amount, upper)?;
    }
    id.valid(r).then_some(r)
}
fn apply_with_proximity(
    prefs: &mut Preferences,
    daily: bool,
    id: Metric,
    old: Option<Field>,
    rule: Option<Rule>,
    selection: Option<MaSelection>,
) {
    let p = prefs.preset;
    let mut f = prefs.filters();
    if let Some(r) = rule
        && id == MarketCap
        && !prefs.using_list()
        && !daily
        && (r.value == 0. || r.comparison != AtLeast)
    {
        return;
    }
    if f.edit(p, id, old, rule) {
        if let (Some(r), Some(group)) = (rule, selection) {
            match id {
                MaDistance => {
                    f.set_ma_proximity(r.period, group.proximity);
                }
                MaSelected if !f.set_ma_selection(group) => return,
                _ => {}
            }
        }
        prefs.set_filters(f);
        if id.extended() && rule.is_some() {
            prefs.extended = true;
        }
    }
}
fn apply(prefs: &mut Preferences, daily: bool, id: Metric, old: Option<Field>, rule: Option<Rule>) {
    apply_with_proximity(prefs, daily, id, old, rule, None);
}
fn catalog_entries(search: &str, preset: Preset) -> Vec<(Metric, Option<Field>)> {
    use crate::ui::workspace::screener::query::Query;
    let query = Query::new(search);
    let mut ranked = Vec::new();
    for id in Metric::ALL.into_iter().chain(financial::all()) {
        let label = name(id);
        let score = if query.empty() {
            Some(0)
        } else {
            let alias = match id {
                Adr => tr!("Average daily range"),
                Atr => tr!("Average true range"),
                Rsi => tr!("Relative strength index"),
                MaSelected | MaDistance => tr!("Moving averages"),
                Relative => "rvol",
                RelativeAtTime => "rvol at time",
                MarketCap => "mkt cap",
                Turnover => "turnover",
                _ => "",
            };
            let title = title(id, id.suggested(preset));
            let growth = matches!(id, Growth(_)).then(|| format!("{label} growth"));
            let sma = matches!(id, MaSelected | MaDistance).then_some("sma");
            [
                label,
                alias,
                financial::alias(id),
                &title,
                growth.as_deref().unwrap_or(""),
                sma.unwrap_or(""),
            ]
            .into_iter()
            .filter_map(|s| query.score(s))
            .min()
        };
        if let Some(score) = score {
            ranked.push((score, label.to_lowercase(), id, None));
        }
    }
    if !query.empty() {
        let mut offer = |id: Metric, rule: Rule, alias: &str| {
            let label = title(id, rule);
            if let Some(score) = query
                .score(alias)
                .into_iter()
                .chain(query.score(&label))
                .min()
            {
                ranked.push((score, label.to_lowercase(), id, Some(rule.field(id))));
            }
        };
        for (i, label) in local_charts_market_core::screener::PATTERNS
            .iter()
            .enumerate()
        {
            offer(
                Candle,
                Rule {
                    period: i as u16,
                    ..Candle.suggested(preset)
                },
                label,
            );
        }
        if search.chars().any(|c| c.is_ascii_digit()) {
            for i in 0..12 {
                offer(
                    MaDistance,
                    Rule {
                        period: i as u16,
                        ..MaDistance.suggested(preset)
                    },
                    &format!("SMA {}", ma::name(i)),
                );
            }
            for (period, label) in Performance::MONTHS.into_iter().zip(Performance::LABELS) {
                let mut rule = Return.suggested(preset);
                rule.period = period.max(1);
                if period == 0 {
                    rule.interval = local_charts_market_core::screener::Interval::Week;
                }
                offer(Return, rule, label);
            }
        }
    }
    ranked.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    ranked
        .into_iter()
        .map(|(_, _, id, field)| (id, field))
        .collect()
}

impl Desk {
    pub fn cancel(&mut self) -> bool {
        if self.quick.take().is_some() || self.draft.take().is_some() {
            return true;
        }
        if self.browse {
            self.browse = false;
            return true;
        }
        false
    }
    pub fn switch(&mut self) {
        self.browse = !self.browse;
        self.focus_search = self.browse;
        self.quick = None;
        self.draft = None;
        self.search.clear();
    }
    pub fn find_filter(&mut self) {
        self.browse = false;
        self.switch();
    }
    pub fn open(&mut self, prefs: &Preferences, id: Metric) {
        self.open_rule(prefs, id, prefs.filters().rule(prefs.preset, id));
    }
    fn open_rule(&mut self, prefs: &Preferences, id: Metric, original: Option<Rule>) {
        let mut rule = original.unwrap_or_else(|| id.suggested(prefs.preset));
        if id == MarketCap && !prefs.using_list() && !self.daily {
            rule.comparison = AtLeast;
        }
        let mut selection = MaSelection::default();
        match id {
            MaSelected => {
                selection = prefs.filters().ma_selection().unwrap_or_else(|| {
                    let visible = prefs.selected_mas & ALL_MAS;
                    MaSelection {
                        mask: if visible == 0 { ALL_MAS } else { visible },
                        proximity: MaProximity {
                            unit: if prefs.ma_dollars {
                                ProximityUnit::Dollars
                            } else {
                                ProximityUnit::Percent
                            },
                            ..MaProximity::default()
                        },
                        ..MaSelection::default()
                    }
                });
            }
            MaDistance => selection.proximity = prefs.filters().ma_proximity(rule.period),
            _ => {}
        }
        let amount = amount_metric(id, selection.proximity.unit);
        self.quick = None;
        self.draft = Some(Draft {
            id,
            original: original.map(|r| r.field(id)),
            custom_horizon: id.months() && Performance::index(rule).is_none(),
            rule,
            selection,
            period: if id == MaSelected {
                match selection.requirement {
                    MaRequirement::AtLeast(n) => n.to_string(),
                    _ => selection.mask.count_ones().min(2).to_string(),
                }
            } else {
                rule.period.to_string()
            },
            value: caption(amount, rule.value),
            upper: caption(amount, rule.upper),
        });
    }
    pub fn show_editor(&mut self, ui: &mut Ui, prefs: &mut Preferences, rect: Rect) {
        if let Some(draft) = &mut self.draft
            && editor::show(ui, prefs, self.daily, rect, draft)
        {
            self.draft = None;
        }
    }
    pub fn catalog(&mut self, ui: &mut Ui, prefs: &Preferences) {
        let fg = theme::text_primary();
        let gray = theme::text_secondary();
        let search = strip(ui, 36.).shrink2(vec2(16., 0.));
        let mut field = ui.new_child(egui::UiBuilder::new().max_rect(search));
        let input = kit::search_field(
            &mut field,
            ui.scope_id().with("find-filter"),
            &mut self.search,
            tr!("Search filters"),
            search.width(),
        );
        if std::mem::take(&mut self.focus_search) {
            input.request_focus();
        }
        // Cache the localized result list, not active state or parameters.
        // Painting a quote update should not sort every available metric.
        let revision = crate::i18n::revision();
        let refresh = self.matches.as_ref().is_none_or(|last| {
            last.query != self.search || last.revision != revision || last.preset != prefs.preset
        });
        if refresh {
            let ids = catalog_entries(&self.search, prefs.preset);
            self.matches = Some(Catalog {
                query: self.search.clone(),
                revision,
                preset: prefs.preset,
                ids: ids.into(),
            });
        }
        let Some(results) = &self.matches else { return };
        let ids = std::sync::Arc::clone(&results.ids);
        let filters = prefs.filters();
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("filters-catalog")
            .auto_shrink([false, false]);
        if refresh {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show_rows(ui, 33., ids.len().max(1), |ui, visible| {
            if ids.is_empty() {
                let r = strip(ui, 42.).shrink2(vec2(18., 0.));
                ma::label(ui, r, tr!("No matches"), false, gray, 13., kit::MEDIUM);
                return;
            }
            for &(id, field) in &ids[visible] {
                let r = strip(ui, 33.).shrink2(vec2(10., 1.));
                if !ui.is_rect_visible(r) {
                    continue;
                }
                let y = r.center().y;
                let item = hit(ui, r, ("catalog", id, field), name(id));
                let selected = self
                    .draft
                    .as_ref()
                    .is_some_and(|d| d.id == id && field.is_none_or(|k| k == d.rule.field(id)));
                let active = match field {
                    Some(key) => filters.contains(prefs.preset, key),
                    None => filters.rule(prefs.preset, id).is_some(),
                };
                if selected {
                    ui.painter().rect_filled(r, 4., theme::ink(20));
                } else {
                    hover(ui, &item);
                }
                let color = if active || selected || item.hovered() {
                    fg
                } else {
                    fg.lerp_to_gamma(gray, 0.42)
                };
                if active {
                    icon(ui, r.right() - 14., y, 13., Icon::Check, fg);
                } else if item.hovered() || selected {
                    icon(ui, r.right() - 14., y, 12., Icon::ChevronRight, gray);
                }
                if item.clicked() {
                    if let Some(field) = field {
                        let existing = filters
                            .active(prefs.preset)
                            .find(|(metric, r)| r.field(*metric) == field);
                        self.open_rule(
                            prefs,
                            id,
                            Some(existing.map_or_else(|| field.rule(prefs.preset), |(_, r)| r)),
                        );
                        if existing.is_none()
                            && let Some(draft) = self.draft.as_mut()
                        {
                            draft.original = None;
                        }
                    } else {
                        self.open(prefs, id);
                    }
                }
                let label = if let Some(field) = field {
                    title(id, field.rule(prefs.preset))
                } else if matches!(id, Growth(_)) {
                    format!("{} YoY", name(id))
                } else {
                    name(id).to_owned()
                };
                let text = kit::galley(
                    ui,
                    &label,
                    12.75,
                    if selected || active {
                        kit::SEMIBOLD
                    } else {
                        kit::REGULAR
                    },
                    color,
                    r.width() - 38.,
                );
                if text.elided {
                    item.on_hover_text(&label);
                }
                ui.painter()
                    .galley(pos2(r.left() + 10., y - text.size().y / 2.), text, color);
            }
        });
    }
}
impl Quick {
    fn edit(
        &mut self,
        ui: &mut Ui,
        prefs: &mut Preferences,
        daily: bool,
        rule: Rule,
        r: Rect,
    ) -> bool {
        let id = ui.scope_id().with(("inline", self.key));
        let mut field = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(r)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        field.set_clip_rect(ui.clip_rect().intersect(r));
        field.painter().rect_filled(r, 4., theme::ink(21));
        let response = kit::plain_field(
            &mut field,
            id,
            &mut self.value,
            "",
            12.5,
            kit::MEDIUM,
            r.width(),
        );
        if self.focus {
            use egui::text::{CCursor, CCursorRange};
            response.request_focus();
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(
                CCursor::new(0),
                CCursor::new(self.value.chars().count()),
            )));
            state.store(ui.ctx(), id);
            self.focus = false;
        }
        let commit = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return true;
        }
        let next = normalized(self.id, rule, self.unit, &self.value, "");
        let remove = self.id == MarketCap && next.is_some_and(|r| r.value == 0.);
        if response.lost_focus() || commit {
            if remove {
                apply(prefs, daily, self.id, Some(self.key), None);
                return true;
            }
            if let Some(next) = next {
                apply(prefs, daily, self.id, Some(self.key), Some(next));
                return true;
            }
            if commit {
                response.request_focus();
            } else {
                return true;
            }
        }
        let text = next
            .map(|r| caption(amount_metric(self.id, self.unit), r.value))
            .unwrap_or_else(|| tr!("Invalid value").to_owned());
        let ink = if next.is_some() {
            theme::text_secondary()
        } else {
            kit::ORANGE
        };
        ui.painter()
            .hline(r.x_range(), r.bottom(), Stroke::new(1., ink));
        response.on_hover_text(text);
        false
    }
}

/// Shared by the ranking dropdown and the staged filter. They keep separate masks.
pub(super) fn average_grid(ui: &mut Ui, mask: &mut u16) {
    let fg = theme::text_primary();
    for (row, unit) in ["1D", "1W", "1M"].into_iter().enumerate() {
        let bar = strip(ui, 38.0);
        let y = bar.center().y;
        let label_width = (bar.width() * 0.17).min(44.);
        let start = bar.left() + label_width;
        let cell = (bar.width() - label_width) / 4.;
        let group = hit(
            ui,
            at(bar.left(), y, label_width - 2., 30.0),
            ("group", row),
            unit,
        );
        hover(ui, &group);
        ma::label(
            ui,
            group.rect.shrink2(vec2(5.0, 0.0)),
            unit,
            false,
            theme::text_secondary(),
            12.0,
            kit::SEMIBOLD,
        );
        if group.clicked() {
            let bits = 15 << (row * 4);
            if *mask & bits == bits {
                *mask &= !bits;
            } else {
                *mask |= bits;
            }
        }
        for col in 0..4 {
            let i = row * 4 + col;
            let bit = 1u16 << i;
            let text = ma::name(i);
            let r = at(start + col as f32 * cell, y, cell - 2., 30.0);
            let pick = hit(ui, r, ("eligible", i), &text);
            hover(ui, &pick);
            if pick.clicked() {
                *mask ^= bit;
            }
            let mark = at(r.left() + 4.0, y, 13.0, 13.0);
            let on = *mask & bit != 0;
            if on {
                ui.painter().rect_filled(mark, 3.0, ma::color(i));
                icons::paint(
                    ui.painter(),
                    mark.shrink(1.5),
                    Icon::Check,
                    theme::background(),
                );
            } else {
                ui.painter().rect_stroke(
                    mark,
                    3.0,
                    Stroke::new(1.0, theme::text_secondary()),
                    egui::StrokeKind::Inside,
                );
            }
            ma::label(
                ui,
                r.with_min_x(r.left() + 21.0),
                &text[..text.len() - 1],
                false,
                if on { fg } else { theme::text_secondary() },
                12.5,
                kit::MEDIUM,
            );
        }
    }
}
