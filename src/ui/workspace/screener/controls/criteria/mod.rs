//! Staged edits and inline changes share one amount parser and validation path.
use super::*;
use crate::model::screener::amount::{self, caption};
use crate::model::screener::financial;
use crate::ui::fundamentals::labels;
use Comparison::*;
use Metric::*;
use degenview_market_core::screener::{Comparison, Metric, Rule};
pub(super) mod editor;

#[derive(Default)]
pub(in crate::ui::workspace::screener) struct Desk {
    pub presets_hidden: bool,
    pub collapsed: bool,
    pub browse: bool,
    pub search: String,
    pub draft: Option<Draft>,
    quick: Option<Quick>,
}
pub(in crate::ui::workspace::screener) struct Draft {
    id: Metric,
    rule: Rule,
    period: String,
    value: String,
    upper: String,
}
struct Quick {
    id: Metric,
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
        let pattern = degenview_market_core::screener::PATTERNS
            .get(usize::from(r.period))
            .copied()
            .unwrap_or(name);
        format!("{pattern} {}", r.interval.suffix())
    } else if id.days() {
        format!("{} {}{}", name, r.period, r.interval.suffix())
    } else if id.intervals() {
        format!("{name} {}", r.interval.suffix())
    } else if id.months() {
        format!("{} {}M", name, r.period)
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
fn limits(id: Metric, r: Rule) -> String {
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
fn normalized(id: Metric, mut r: Rule, v: &str, upper: &str) -> Option<Rule> {
    r.value = amount::parse(id, v)?;
    if r.comparison == Between {
        r.upper = amount::parse(id, upper)?;
    }
    id.valid(r).then_some(r)
}
fn apply(prefs: &mut Preferences, id: Metric, rule: Option<Rule>) {
    let p = prefs.preset;
    let mut f = prefs.filters();
    if let Some(r) = rule
        && id == MarketCap
        && !prefs.using_list()
        && (r.value == 0. || r.comparison != AtLeast)
    {
        return;
    }
    if f.set(p, id, rule) {
        prefs.set_filters(f);
        if id.extended() && rule.is_some() {
            prefs.extended = true;
        }
    }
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
        self.quick = None;
        self.draft = None;
        self.search.clear();
    }
    pub fn open(&mut self, prefs: &Preferences, id: Metric) {
        let mut rule = prefs
            .filters()
            .rule(prefs.preset, id)
            .unwrap_or_else(|| id.suggested(prefs.preset));
        if id == MarketCap && !prefs.using_list() {
            rule.comparison = AtLeast;
        }
        self.quick = None;
        self.draft = Some(Draft {
            id,
            rule,
            period: rule.period.to_string(),
            value: caption(id, rule.value),
            upper: caption(id, rule.upper),
        });
    }
    pub fn show_editor(&mut self, ui: &mut Ui, prefs: &mut Preferences, rect: Rect) {
        if let Some(draft) = &mut self.draft
            && editor::show(ui, prefs, rect, draft)
        {
            self.draft = None;
        }
    }
    pub fn list(&mut self, ui: &mut Ui, prefs: &mut Preferences, compact: bool) {
        let f = prefs.filters();
        let p = prefs.preset;
        let head = strip(ui, 43.0).shrink2(vec2(12.0, 0.0));
        let y = head.center().y;
        let fg = theme::text_primary();
        let gray = theme::text_secondary();
        let reset = tr!("Reset");
        let w = (size(ui, reset, 12., kit::MEDIUM) + 14.).min(70.);
        let restore = hit(ui, at(head.right() - w, y, w, 27.), "restore", reset);
        hover(ui, &restore);
        ma::label(
            ui,
            restore.rect.shrink2(vec2(7., 0.)),
            reset,
            true,
            if restore.hovered() || f != p.defaults() {
                fg
            } else {
                gray
            },
            12.,
            kit::MEDIUM,
        );
        if restore.clicked() {
            prefs.set_filters(p.defaults());
            self.draft = None;
            self.quick = None;
        }
        let add = hit(
            ui,
            at(restore.rect.left() - 32., y, 28., 27.),
            "new-filter",
            tr!("Add filter"),
        )
        .on_hover_text(tr!("Add filter"));
        hover(ui, &add);
        icon(ui, add.rect.center().x, y, 15., Icon::Plus, fg);
        if add.clicked() {
            self.switch();
            self.collapsed = false;
        }
        let fold = hit(
            ui,
            head.with_max_x(add.rect.left() - 2.).shrink2(vec2(0., 7.)),
            "thresholds",
            tr!("Filters"),
        );
        hover(ui, &fold);
        icon(
            ui,
            head.left() + 13.,
            y,
            13.,
            if self.collapsed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            gray,
        );
        ma::label(
            ui,
            fold.rect.with_min_x(head.left() + 26.),
            tr!("Filters"),
            false,
            fg,
            13.,
            kit::SEMIBOLD,
        );
        if fold.clicked() {
            self.collapsed = !self.collapsed;
            self.quick = None;
        }
        if self.collapsed {
            return;
        }
        let mut rows = f.active(p).collect::<Vec<_>>();
        rows.sort_by_cached_key(|(id, _)| name(*id).to_lowercase());
        for (id, r) in rows {
            let row = strip(ui, if compact { 30. } else { 34. }).shrink2(vec2(12., 1.));
            let y = row.center().y;
            let label = title(id, r);
            let value = limits(id, r);
            let width = (size(ui, &value, 12.5, kit::MEDIUM) + 14.).clamp(61., row.width() * 0.52);
            let edit = at(row.right() - width, y, width, 26.);
            let left = row.with_max_x(edit.left() - 1.);
            let item = hit(ui, left, ("threshold", id), name(id)).on_hover_text(name(id));
            hover(ui, &item);
            if item.clicked() {
                self.open(prefs, id);
            }
            let color = if item.hovered() || self.draft.as_ref().is_some_and(|d| d.id == id) {
                fg
            } else {
                gray
            };
            let text = kit::galley(
                ui,
                &label,
                12.5,
                kit::REGULAR,
                color,
                (left.width() - 26.).max(4.),
            );
            ui.painter()
                .galley(pos2(left.left() + 7., y - text.size().y / 2.), text, color);
            ma::label(
                ui,
                left.with_max_x(left.right() - 3.),
                operator(r.comparison),
                true,
                gray,
                12.5,
                kit::MEDIUM,
            );
            if self.quick.as_ref().is_some_and(|q| q.id == id) {
                if let Some(q) = &mut self.quick
                    && q.edit(ui, prefs, r, edit)
                {
                    self.quick = None;
                }
            } else {
                let response = hit(ui, edit, ("value", id), &value).on_hover_text(format!(
                    "{}  {}  {value}",
                    name(id),
                    operator(r.comparison)
                ));
                hover(ui, &response);
                if response.clicked() {
                    if r.comparison == Between || id == Candle || matches!(id, CrossSma | CrossEma)
                    {
                        self.open(prefs, id);
                    } else {
                        self.draft = None;
                        self.quick = Some(Quick {
                            id,
                            value: value.clone(),
                            focus: true,
                        });
                        ui.ctx().request_repaint();
                    }
                }
                let field = edit.shrink2(vec2(6., 0.));
                let text = kit::galley_fitted(ui, &value, 12.5, kit::MEDIUM, fg, field.width());
                ui.painter().with_clip_rect(field).galley(
                    pos2(field.right() - text.size().x, y - text.size().y / 2.),
                    text,
                    fg,
                );
            }
        }
        ui.add_space(5.);
        let r = strip(ui, 28.).shrink2(vec2(12., 0.));
        let add = hit(ui, r, "add-filter", tr!("Add filter"));
        hover(ui, &add);
        icon(ui, r.left() + 13., r.center().y, 13., Icon::Plus, gray);
        ma::label(
            ui,
            r.with_min_x(r.left() + 26.),
            tr!("Add filter"),
            false,
            if add.hovered() { fg } else { gray },
            12.5,
            kit::MEDIUM,
        );
        if add.clicked() {
            self.switch();
        }
    }

    pub fn catalog(&mut self, ui: &mut Ui, prefs: &Preferences) {
        let fg = theme::text_primary();
        let gray = theme::text_secondary();
        let search = strip(ui, 36.).shrink2(vec2(16., 0.));
        let mut field = ui.new_child(egui::UiBuilder::new().max_rect(search));
        kit::search_field(
            &mut field,
            ui.scope_id().with("find-filter"),
            &mut self.search,
            tr!("Search filters"),
            search.width(),
        );
        let q = self.search.trim().to_lowercase();
        let mut ids = Metric::ALL
            .into_iter()
            .chain(financial::all())
            .filter(|id| {
                name(*id).to_lowercase().contains(&q)
                    || (match id {
                        Adr => tr!("Average daily range"),
                        Atr => tr!("Average true range"),
                        Rsi => tr!("Relative strength index"),
                        _ => "",
                    })
                    .to_lowercase()
                    .contains(&q)
                    || financial::alias(*id).contains(&q)
                    || (matches!(id, Growth(_))
                        && format!("{} growth", name(*id).to_lowercase()).contains(&q))
                    || title(*id, id.suggested(prefs.preset))
                        .to_lowercase()
                        .contains(&q)
            })
            .collect::<Vec<_>>();
        ids.sort_by_cached_key(|id| name(*id).to_lowercase());
        let filters = prefs.filters();
        egui::ScrollArea::vertical()
            .id_salt("filters-catalog")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if ids.is_empty() {
                    let r = strip(ui, 42.).shrink2(vec2(18., 0.));
                    ma::label(ui, r, tr!("No matches"), false, gray, 13., kit::MEDIUM);
                }
                for id in ids {
                    let r = strip(ui, 33.).shrink2(vec2(10., 1.));
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let y = r.center().y;
                    let item = hit(ui, r, ("catalog", id), name(id));
                    let selected = self.draft.as_ref().is_some_and(|d| d.id == id);
                    let active = filters.rule(prefs.preset, id).is_some();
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
                        self.open(prefs, id);
                    }
                    let label = if matches!(id, Growth(_)) {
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

    pub fn ribbon(&mut self, ui: &mut Ui, prefs: &mut Preferences, hidden: &mut bool) {
        if !(*hidden || self.collapsed || self.browse || self.draft.is_some()) {
            return;
        }
        let f = prefs.filters();
        let mut active = f.active(prefs.preset).collect::<Vec<_>>();
        active.sort_by_cached_key(|(id, _)| name(*id).to_lowercase());
        let row = strip(ui, 37.);
        let y = row.center().y - 3.;
        let lead = hit(
            ui,
            at(row.left() + 12., y, 28., 28.),
            "add-top",
            tr!("Add filter"),
        )
        .on_hover_text(tr!("Add filter"));
        hover(ui, &lead);
        icon(
            ui,
            lead.rect.center().x,
            y,
            15.,
            Icon::Plus,
            theme::text_primary(),
        );
        if lead.clicked() {
            *hidden = false;
            self.browse = true;
            self.search.clear();
        }
        let clip = row
            .with_min_x(row.left() + 46.)
            .with_max_x(row.right() - 12.);
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(clip));
        child.set_clip_rect(child.clip_rect().intersect(clip));
        egui::ScrollArea::horizontal()
            .id_salt("active-filters")
            .auto_shrink([false, false])
            .show(&mut child, |ui| {
                if active.is_empty() {
                    ma::label(
                        ui,
                        clip,
                        tr!("Add filter"),
                        false,
                        theme::text_secondary(),
                        12.,
                        kit::MEDIUM,
                    );
                }
                ui.horizontal(|ui| {
                    for (id, r) in active {
                        let label = title(id, r);
                        let value = format!("{} {}", operator(r.comparison), limits(id, r));
                        let first = size(ui, &label, 12., kit::REGULAR);
                        let second = size(ui, &value, 12., kit::MEDIUM);
                        let rect = ui
                            .allocate_exact_size(vec2(first + second + 48., 29.), Sense::hover())
                            .0;
                        let area = rect.with_max_x(rect.right() - 24.);
                        let item = hit(ui, area, ("active", id), name(id));
                        hover(ui, &item);
                        if item.clicked() {
                            *hidden = false;
                            self.open(prefs, id);
                        }
                        let x = rect.left() + 6.;
                        ma::label(
                            ui,
                            at(x, y, first + 2., 22.),
                            &label,
                            false,
                            theme::text_secondary(),
                            12.,
                            kit::REGULAR,
                        );
                        ma::label(
                            ui,
                            at(x + first + 7., y, second + 2., 22.),
                            &value,
                            false,
                            theme::text_primary(),
                            12.,
                            kit::MEDIUM,
                        );
                        let remove = hit(
                            ui,
                            at(rect.right() - 26., y, 20., 22.),
                            ("remove", id),
                            tr!("Remove"),
                        )
                        .on_hover_text(tr!("Remove"));
                        hover(ui, &remove);
                        icon(
                            ui,
                            remove.rect.center().x,
                            y,
                            10.,
                            Icon::Xmark,
                            theme::text_secondary(),
                        );
                        if remove.clicked() {
                            apply(prefs, id, None);
                            self.draft = None;
                            self.quick = None;
                        }
                        divider(ui, rect.right() - 2., y);
                    }
                });
            });
        rule(ui, row);
    }
}
impl Quick {
    fn edit(&mut self, ui: &mut Ui, prefs: &mut Preferences, rule: Rule, r: Rect) -> bool {
        let id = ui.scope_id().with(("inline", self.id));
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
        let next = normalized(self.id, rule, &self.value, "");
        let remove = self.id == MarketCap && next.is_some_and(|r| r.value == 0.);
        if response.lost_focus() || commit {
            if remove {
                apply(prefs, self.id, None);
                return true;
            }
            if let Some(next) = next {
                apply(prefs, self.id, Some(next));
                return true;
            }
            if commit {
                response.request_focus();
            } else {
                return true;
            }
        }
        let text = next
            .map(|r| caption(self.id, r.value))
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
