//! Fixed columns and a bounded cache of visible labels. Formatting and glyph layout run
//! only on changes. A sleeping panel retains the cell values, never the galleys.
use super::input::Role;
use crate::model::book::{Market, Price};
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Align2, Color32, Galley, Rect, Response, Sense, Ui, pos2, vec2};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) const SMALL: f32 = kit::size::SUBHEADLINE;
pub(super) const BODY: f32 = kit::size::CALLOUT;

pub(super) fn price(p: Price, min: u8) -> String {
    let places = p.decimals().max(min.min(12));
    let n = p.units().unsigned_abs();
    let scale = 10_u128.pow(Price::UNIT_SCALE);
    let sign = if p.units() < 0 { "−" } else { "" };
    let whole = n / scale;
    if places == 0 {
        return format!("{sign}{whole}");
    }
    let frac = n % scale / 10_u128.pow(12 - u32::from(places));
    format!("{sign}{whole}.{frac:0width$}", width = usize::from(places))
}

pub(super) fn amount(n: f64) -> String {
    if n.abs() >= 1e9 {
        format!("{:.2}B", n / 1e9)
    } else if n.abs() >= 1e6 {
        format!("{:.2}M", n / 1e6)
    } else {
        n.to_string()
    }
}

pub(super) fn clock(at: i64) -> String {
    kit::time_text::clock_time_seconds((at > 0).then_some(at))
}

/// Keep the exact bits in a label key. A non-finite input must not break
/// reflexive equality in the cache.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) struct Number(u64);

impl From<f64> for Number {
    fn from(n: f64) -> Self {
        Self(n.to_bits())
    }
}

impl Number {
    fn text(self) -> String {
        amount(f64::from_bits(self.0))
    }
}

#[derive(Clone, Eq, Hash, PartialEq)]
pub(super) enum Value {
    Price(Price, u8),
    Spread(Price, u8),
    Size(Number),
    Day(Number, bool),
    Time(i64),
    Code(Arc<str>),
    Mark(&'static str),
    Order(Role, Number, usize),
}

impl Value {
    pub fn text(&self) -> String {
        match self {
            Self::Price(p, d) => price(*p, *d),
            Self::Spread(p, d) => format!("{} {}", crate::i18n::tr!("Spread"), price(*p, *d)),
            Self::Size(v) => v.text(),
            Self::Day(v, true) => format!("≈{}", v.text()),
            Self::Day(v, false) => v.text(),
            Self::Time(t) => clock(*t),
            Self::Code(c) => c.to_string(),
            Self::Mark(c) => c.to_string(),
            Self::Order(role, qty, count) => {
                let role = match role {
                    Role::Limit => "L".to_owned(),
                    Role::Stop => "STP".to_owned(),
                    Role::Target(n) => format!("TP{n}"),
                    Role::Protection(n) => format!("SL{n}"),
                };
                if *count > 1 {
                    format!("{role} +{}", count - 1)
                } else {
                    format!("{role} {}", qty.text())
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Ink {
    Normal,
    Soft,
    Buy,
    Sell,
    Alert,
    Warning,
}

impl Ink {
    pub fn color(self) -> Color32 {
        // Chart data colours are bright enough for bars but lose contrast on
        // light paper. Keep the same hue and darken just the text.
        let color = self.tint();
        if theme::is_light() && !matches!(self, Self::Normal | Self::Soft) {
            color.lerp_to_gamma(theme::text_primary(), 0.40)
        } else {
            color
        }
    }

    pub fn tint(self) -> Color32 {
        match self {
            Self::Normal => theme::text_primary(),
            Self::Soft => theme::text_secondary(),
            Self::Buy => theme::up(),
            Self::Sell => theme::down(),
            Self::Alert => kit::RED,
            Self::Warning => kit::ORANGE,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Emphasis {
    strong: bool,
    quiet: bool,
}

#[derive(Clone)]
pub(super) struct Cell {
    emphasis: Emphasis,
    value: Value,
    ink: Ink,
    align: Align2,
    rect: Rect,
    font: f32,
}

struct Label {
    visible: bool,
    galley: Arc<Galley>,
}

/// Key by content, not screen position. A tape advances a row at a time.
/// Only the new row should pay for new text, even on a scroll or market tick.
pub(super) struct Cells {
    rows: Vec<Cell>,
    labels: HashMap<(Value, u32, u32, bool), Label>,
    emphasis: Emphasis,
    base: Rect,
    scale: f32,
    locale: u64,
    pub misses: usize,
}

impl Default for Cells {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            labels: HashMap::new(),
            emphasis: Emphasis::default(),
            base: Rect::ZERO,
            scale: 0.,
            locale: 0,
            misses: 0,
        }
    }
}

impl Cells {
    pub fn start(&mut self, ui: &Ui, base: Rect) {
        self.base = base;
        self.rows.clear();
        self.misses = 0;
        let scale = ui.ctx().pixels_per_point();
        let locale = crate::i18n::revision();
        if self.scale != scale || self.locale != locale {
            self.labels.clear();
            self.scale = scale;
            self.locale = locale;
        }
    }

    pub fn end(&mut self) {
        self.labels.retain(|_, l| std::mem::take(&mut l.visible));
    }

    /// Group emphasis with each row, including a sleeping row. A tint
    /// changes just the paint. Only a change of font weight needs layout.
    pub fn emphasis(&mut self, strong: bool, quiet: bool) {
        self.emphasis = Emphasis { strong, quiet };
    }

    pub fn put(&mut self, ui: &Ui, rect: Rect, value: Value, ink: Ink, align: Align2, font: f32) {
        if !rect.is_positive() || !ui.is_rect_visible(rect) {
            return;
        }
        let width = (rect.width() - 6.).max(1.);
        let weight = if self.emphasis.strong {
            kit::SEMIBOLD
        } else {
            kit::REGULAR
        };
        let key = (
            value.clone(),
            font.to_bits(),
            width.to_bits(),
            self.emphasis.strong,
        );
        let l = self.labels.entry(key).or_insert_with(|| {
            let text = value.text();
            let mut galley =
                kit::digits(ui, &text, font, weight, Color32::PLACEHOLDER, f32::INFINITY);
            if galley.size().x > width {
                galley = kit::galley_fitted(ui, &text, font, weight, Color32::PLACEHOLDER, width);
            }
            self.misses += 1;
            Label {
                visible: true,
                galley,
            }
        });
        l.visible = true;
        let pos = align
            .align_size_within_rect(l.galley.size(), rect.shrink2(vec2(3., 0.)))
            .min;
        let color = if self.emphasis.quiet {
            ink.color().gamma_multiply(0.72)
        } else {
            ink.color()
        };
        ui.painter()
            .galley_with_override_text_color(pos, l.galley.clone(), color);
        self.rows.push(Cell {
            emphasis: self.emphasis,
            value,
            ink,
            align,
            font,
            rect: rect.translate(-self.base.min.to_vec2()),
        });
    }

    pub fn heading(&mut self, ui: &Ui, r: Rect, text: &'static str, ink: Ink) {
        self.put(ui, r, Value::Mark(text), ink, Align2::CENTER_CENTER, SMALL);
    }

    pub fn size(&mut self, ui: &Ui, r: Rect, n: f64, ink: Ink) {
        self.put(
            ui,
            r,
            Value::Size(n.into()),
            ink,
            Align2::RIGHT_CENTER,
            BODY,
        );
    }

    pub fn has_rows(&self) -> bool {
        self.rows
            .iter()
            .any(|c| matches!(c.value, Value::Price(..)))
    }

    pub fn first_print_time(&self) -> Option<i64> {
        self.rows.iter().find_map(|c| match c.value {
            Value::Time(at) => Some(at),
            _ => None,
        })
    }

    pub fn freeze(self) -> Frozen {
        let mut bytes = 0;
        let cells = self
            .rows
            .into_iter()
            .take_while(|cell| {
                bytes += std::mem::size_of::<Cell>()
                    + match &cell.value {
                        Value::Code(s) => s.len() + 32,
                        _ => 0,
                    };
                bytes <= 220 * 1024
            })
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Frozen {
            width: self.base.width(),
            top: cells
                .iter()
                .map(|c| c.rect.top())
                .fold(self.base.height(), f32::min),
            cells,
        }
    }
}

pub(super) struct Frozen {
    width: f32,
    top: f32,
    cells: Box<[Cell]>,
}

impl Frozen {
    pub fn is_empty(&self) -> bool {
        !self
            .cells
            .iter()
            .any(|c| matches!(c.value, Value::Price(..)))
    }

    pub fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.cells)
            + self
                .cells
                .iter()
                .map(|c| match &c.value {
                    Value::Code(s) => s.len() + 32,
                    _ => 0,
                })
                .sum::<usize>()
    }

    pub fn show(&self, ui: &Ui, area: Rect, cache: &mut Cells) {
        let width = area.width() / self.width.max(1.);

        for c in &self.cells {
            let map = |p: egui::Pos2| area.min + vec2(p.x * width, p.y - self.top);
            let r = Rect::from_min_max(map(c.rect.min), map(c.rect.max));
            cache.emphasis = c.emphasis;
            cache.put(
                ui,
                r,
                c.value.clone(),
                c.ink,
                c.align,
                c.font.min(r.height()),
            );
        }
        cache.emphasis = Emphasis::default();
    }
}

pub(super) fn band(area: &mut Rect, height: f32) -> Rect {
    let rect = area.with_max_y((area.top() + height).min(area.bottom()));
    area.set_top(rect.bottom());
    rect
}

pub(super) fn take(area: &mut Rect, width: f32) -> Rect {
    let rect = area.with_max_x((area.left() + width).min(area.right()));
    area.set_left(rect.right());
    rect
}

pub(super) fn right(area: &mut Rect, width: f32) -> Rect {
    let rect = area.with_min_x((area.right() - width).max(area.left()));
    area.set_right(rect.left());
    rect
}

pub(super) fn label(ui: &Ui, r: Rect, text: &str, ink: Ink, align: Align2, font: f32) {
    if r.width() < 3. || r.height() < 3. {
        return;
    }
    let galley = kit::galley_fitted(
        ui,
        text,
        font,
        kit::REGULAR,
        ink.color(),
        (r.width() - 6.).max(1.),
    );
    let pos = align
        .align_size_within_rect(galley.size(), r.shrink2(vec2(3., 0.)))
        .min;
    ui.painter().galley(pos, galley, ink.color());
}

pub(super) fn symbol_label(ui: &Ui, r: Rect, m: &Market, size: f32) {
    let symbol = format!("{} · {}", m.contract.symbol, m.contract.currency);
    label(ui, r, &symbol, Ink::Normal, Align2::LEFT_CENTER, size);
    ui.interact(r, ui.scope_id().with("symbol"), Sense::hover())
        .on_hover_text(symbol);
}

pub(super) fn invalid_number(ui: &mut Ui, message: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.), Sense::hover());
    label(ui, r, message, Ink::Alert, Align2::LEFT_CENTER, SMALL);
}

pub(super) fn center(ui: &Ui, r: Rect, text: &str, ink: Ink) {
    label(ui, r, text, ink, Align2::CENTER_CENTER, SMALL);
}

pub(super) fn rule(ui: &Ui, r: Rect) {
    ui.painter()
        .hline(r.x_range(), r.bottom() - 0.5, (1., theme::border()));
}

pub(super) fn icon(ui: &Ui, r: Rect, key: &str, i: Icon, tip: &str, ink: Ink) -> Response {
    let resp = ui.interact(r, ui.scope_id().with(key), Sense::click());
    icons::paint(
        ui.painter(),
        Rect::from_center_size(r.center(), vec2(15., 15.)),
        i,
        if resp.hovered() && ink == Ink::Soft {
            theme::text_primary()
        } else {
            ink.color()
        },
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tip));
    resp.on_hover_text(tip)
}

pub(super) fn button(ui: &Ui, r: Rect, key: &str, text: &str, ink: Ink, enabled: bool) -> Response {
    let resp = ui.interact(
        r,
        ui.scope_id().with(key),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let plate = r.shrink2(vec2(2., 3.));
    let hovered = resp.hovered() && enabled;
    if matches!(ink, Ink::Buy | Ink::Sell) && enabled {
        ui.painter().rect_filled(
            plate,
            5.,
            theme::with_alpha(ink.tint(), if hovered { 0.26 } else { 0.14 }),
        );
    } else {
        use kit::outline::{self, Wash};
        outline::paint_track(
            ui.painter(),
            plate,
            5.,
            if !enabled {
                Wash::Disabled
            } else if hovered {
                Wash::Hover
            } else {
                Wash::Rest
            },
        );
    }
    center(ui, plate, text, if enabled { ink } else { Ink::Soft });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, text));
    resp
}

pub(super) fn check(ui: &mut Ui, text: &str, value: bool) -> bool {
    kit::menu_row(
        ui,
        kit::MenuRow {
            checked: value,
            ..kit::MenuRow::new(text)
        },
    )
    .clicked()
}

pub(super) fn bar(ui: &Ui, r: Rect, fraction: f64, right: bool, ink: Ink) {
    let w = r.width() * fraction.clamp(0., 1.) as f32;
    let x = if right { r.right() - w } else { r.left() };
    ui.painter().rect_filled(
        Rect::from_min_size(pos2(x, r.top() + 1.), vec2(w, (r.height() - 2.).max(0.))),
        0.,
        theme::with_alpha(ink.tint(), 0.18),
    );
}

pub(super) fn wheel(ui: &Ui, r: Rect) -> f32 {
    if ui.rect_contains_pointer(r) && !kit::focus::any_menu_open(ui.ctx()) {
        ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta.y))
    } else {
        0.
    }
}
