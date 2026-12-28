//! One time-zone picker for the chart clock and Settings ▸ Appearance.

use crate::i18n::tr;
use crate::model::chart::moment_format;
use crate::model::timezone::{self, ChartTimezone};
use crate::store::SharedStore;
use crate::ui::{kit, theme};
use eframe::egui::{self, Key, Modifiers, Response, Ui};
use local_charts_market_core::lock::lock;
use local_charts_market_core::market::bucket::Grid;
use std::time::Duration;

#[cfg(test)]
mod tests;

/// The clock follows the focused chart in exchange mode. The other charts each keep
/// their own exchange. No settings reads, zone lists or provider requests on a tick.
pub(crate) fn chart_clock(ui: &mut Ui, store: &SharedStore, grid: Grid) -> Response {
    let now = crate::clock::now_ms();
    let current = timezone::active_timezone();
    let response = trigger(ui, current, grid, now);
    if let Some(zone) = popup(ui, &response, current, Some(grid), now) {
        crate::host::settings::apply_chart_timezone(&lock(store), zone);
        ui.ctx().request_repaint();
    }
    if ui.is_rect_visible(response.rect) {
        ui.ctx()
            .request_repaint_after(Duration::from_millis(1000 - now.rem_euclid(1000) as u64));
    }
    response
}

fn trigger(ui: &mut Ui, current: ChartTimezone, grid: Grid, now: i64) -> Response {
    let offset = current.chart_offset_secs(grid, now);
    let seconds = (now.div_euclid(1_000) + offset).rem_euclid(86_400) as u32;
    let clock =
        moment_format::active().time_text(seconds / 3600, seconds / 60 % 60, Some(seconds % 60));
    let text = format!("{clock}  {}", offset_text(offset));
    let galley = kit::digits(
        ui,
        &text,
        kit::size::BODY,
        kit::REGULAR,
        theme::text_primary(),
        f32::INFINITY,
    );
    let size = galley.size() + egui::vec2(12., 4.);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let response = crate::ui::accessibility::label(response, tr!("Chart time zone"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
    if open || response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, 4., theme::selected_tint(true));
    }
    ui.painter().galley(
        rect.center() - galley.size() * 0.5,
        galley,
        theme::text_primary(),
    );
    if open {
        response
    } else {
        response.on_hover_text(label(current))
    }
}

fn offset_text(seconds: i64) -> String {
    if seconds == 0 {
        return "UTC".to_owned();
    }
    let sign = if seconds < 0 { "−" } else { "+" };
    let minutes = seconds.unsigned_abs() / 60;
    format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Keep the original localized cities, including the familiar Frankfurt and Mumbai
/// aliases. The rest are geographic names straight from the bundled IANA data.
pub(crate) fn label(zone: ChartTimezone) -> String {
    use ChartTimezone::*;
    match zone {
        System => tr!("Local"),
        Exchange => tr!("Exchange"),
        Utc => "UTC",
        LosAngeles => tr!("Los Angeles"),
        Chicago => tr!("Chicago"),
        NewYork => tr!("New York"),
        SaoPaulo => tr!("São Paulo"),
        London => tr!("London"),
        Frankfurt => tr!("Frankfurt"),
        Athens => tr!("Athens"),
        Moscow => tr!("Moscow"),
        Dubai => tr!("Dubai"),
        Mumbai => tr!("Mumbai"),
        Bangkok => tr!("Bangkok"),
        Singapore => tr!("Singapore"),
        Tokyo => tr!("Tokyo"),
        Sydney => tr!("Sydney"),
        City(_) => {
            let name = zone.iana_name().unwrap_or_default();
            return name
                .split_once('/')
                .map_or(name, |(_, city)| city)
                .replace('_', " ")
                .replace('/', " / ");
        }
    }
    .to_owned()
}

fn normalize(query: &str) -> String {
    query
        .trim()
        .to_lowercase()
        .replace(['/', '_'], " ")
        .replace('−', "-")
}

#[derive(Clone)]
struct Choice {
    zone: ChartTimezone,
    label: String,
    offset: Option<String>,
    search: String,
}

impl Choice {
    fn new(zone: ChartTimezone, offset: Option<i64>) -> Self {
        let label = label(zone);
        let offset = offset.map(offset_text);
        let id = zone.iana_name().unwrap_or_default();
        let search = normalize(&format!(
            "{label} {id} {}",
            offset.as_deref().unwrap_or_default()
        ));
        Self {
            zone,
            label,
            offset,
            search,
        }
    }

    fn matches(&self, query: &str) -> bool {
        query
            .split_whitespace()
            .all(|token| self.search.contains(token))
    }

    fn row(&self, ui: &mut Ui, current: ChartTimezone, focused: bool) -> bool {
        let row = kit::menu_row(
            ui,
            kit::MenuRow {
                checked: self.zone == current,
                focused,
                shortcut: self.offset.as_deref(),
                ..kit::MenuRow::new(&self.label)
            },
        );
        let clicked = row.clicked();
        if let Some(name) = self.zone.iana_name() {
            row.on_hover_text(name);
        }
        clicked
    }
}

/// Utilities stay at the top. Each city's sort key and visible offset are calculated
/// at the same instant so a DST change also updates its position in the list.
fn choices(grid: Option<Grid>, now: i64) -> Vec<Choice> {
    use ChartTimezone::*;
    let mut rows = vec![
        Choice::new(System, Some(timezone::system_offset_secs(now))),
        Choice::new(
            Exchange,
            grid.map(|grid| Exchange.chart_offset_secs(grid, now)),
        ),
        Choice::new(Utc, None),
    ];
    let mut cities: Vec<_> = ChartTimezone::cities()
        .filter_map(|zone| {
            let seconds = zone.offset_at(now)?;
            Some((seconds, Choice::new(zone, Some(seconds))))
        })
        .collect();
    cities.sort_unstable_by(|(a, left), (b, right)| {
        a.cmp(b).then_with(|| left.label.cmp(&right.label))
    });
    rows.extend(cities.into_iter().map(|(_, choice)| choice));
    rows
}

#[derive(Clone, Default)]
struct Picker {
    rows: Vec<Choice>,
    minute: i64,
    grid: Option<Grid>,
    width: f32,
    search: String,
    highlight: Option<usize>,
    scroll: f32,
}

pub(super) fn popup(
    ui: &Ui,
    trigger: &Response,
    current: ChartTimezone,
    grid: Option<Grid>,
    now: i64,
) -> Option<ChartTimezone> {
    zone_menu(ui, trigger, current, grid, now, false)
}

/// Alert delivery uses a fixed time zone. The app's display preference and
/// exchange shortcuts would otherwise silently change delivery hours.
pub(crate) fn fixed_zone(ui: &mut Ui, current: ChartTimezone) -> Option<ChartTimezone> {
    let label = label(current);
    let trigger = kit::picker_trigger(
        ui,
        ui.available_width(),
        kit::outline::HEIGHT,
        Some(&label),
        "",
        true,
    );
    zone_menu(ui, &trigger, current, None, crate::clock::now_ms(), true)
}

fn zone_menu(
    ui: &Ui,
    trigger: &Response,
    current: ChartTimezone,
    grid: Option<Grid>,
    now: i64,
    fixed: bool,
) -> Option<ChartTimezone> {
    let id = egui::Popup::default_response_id(trigger);
    let state_id = id.with("chart-zone");
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    if open && kit::focus::take_escape(ui.ctx()) {
        egui::Popup::close_id(ui.ctx(), id);
        ui.data_mut(|data| data.remove::<Picker>(state_id));
        return None;
    }
    if !open {
        ui.data_mut(|data| data.remove::<Picker>(state_id));
        if !trigger.clicked() {
            return None;
        }
    }
    let mut state = ui
        .data_mut(|data| data.remove_temp::<Picker>(state_id))
        .unwrap_or_default();
    let opening = state.rows.is_empty();
    if opening || state.minute != now.div_euclid(60_000) || state.grid != grid {
        state.minute = now.div_euclid(60_000);
        state.grid = grid;
        state.rows = choices(grid, now);
        if fixed {
            state.rows.retain(|r| r.zone.iana_name().is_some());
        }
        let labels: Vec<_> = state
            .rows
            .iter()
            .map(|row| (row.label.as_str(), row.offset.as_deref()))
            .collect();
        let mut scroll = egui::style::ScrollStyle::solid();
        scroll.bar_outer_margin = 6.;
        state.width = (kit::menu_width_for_rows(ui, &labels, 0.0) + scroll.allocated_width())
            .min(ui.ctx().content_rect().width());
        state.highlight = None;
    }
    let alignment = if grid.is_some() {
        egui::RectAlign::TOP_END
    } else {
        egui::RectAlign::BOTTOM_END
    };
    let menu = kit::menu_popup(trigger)
        .align(alignment)
        .gap(4.)
        .width(state.width);
    let selected = kit::show_popup(trigger, menu, |ui| {
        kit::menu_scope(ui, 0.);
        ui.set_width(state.width - kit::MENU_FRAME_MARGIN);
        let picked = state.show(ui, current, opening);
        if picked.is_some() {
            ui.close();
        }
        picked
    })
    .and_then(|shown| shown.inner);
    if egui::Popup::is_id_open(ui.ctx(), id) {
        ui.data_mut(|data| data.insert_temp(state_id, state));
    }
    selected.filter(|zone| *zone != current)
}

impl Picker {
    fn show(
        &mut self,
        ui: &mut Ui,
        current: ChartTimezone,
        opening: bool,
    ) -> Option<ChartTimezone> {
        let (up, down, enter) = ui.input_mut(|input| {
            (
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        let old = self.search.clone();
        let field = kit::search_field(
            ui,
            ui.scope_id().with("zone-search"),
            &mut self.search,
            tr!("Search time zones"),
            ui.available_width(),
        );
        if opening {
            field.request_focus();
        }
        ui.add_space(5.);
        let query = normalize(&self.search);
        let matches: Vec<_> = self.rows.iter().filter(|row| row.matches(&query)).collect();
        if matches.is_empty() {
            self.highlight = None;
            kit::menu_row(
                ui,
                kit::MenuRow {
                    enabled: false,
                    reserve_icon: false,
                    ..kit::MenuRow::new(tr!("No matches"))
                },
            );
            return None;
        }
        let selected = matches
            .iter()
            .position(|row| row.zone == current)
            .unwrap_or(0);
        let edited = self.search != old;
        if edited {
            self.highlight = (!query.is_empty()).then_some(0);
        }
        let index = self.highlight.unwrap_or(selected).min(matches.len() - 1);
        if up || down {
            self.highlight = Some(if up {
                (index + matches.len() - 1) % matches.len()
            } else {
                (index + 1) % matches.len()
            });
        }
        if enter && !opening {
            return Some(matches[self.highlight.unwrap_or(index)].zone);
        }
        // Keep the three modes reachable when the selected city is halfway down the list.
        let pinned = if query.is_empty() { 3 } else { 0 };
        for (index, choice) in matches.iter().take(pinned).enumerate() {
            if choice.row(ui, current, self.highlight == Some(index)) {
                return Some(choice.zone);
            }
        }
        if pinned > 0 {
            kit::menu_separator(ui);
        }
        let height = (ui.ctx().content_rect().height() - 110.)
            .clamp(kit::MENU_ROW_HEIGHT * 5., kit::MENU_MAX_HEIGHT)
            - if pinned > 0 {
                kit::MENU_ROW_HEIGHT * pinned as f32 + 9.
            } else {
                0.
            };
        kit::scroll::keep_bars_visible(ui);
        let mut scroll = egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .min_scrolled_height(0.)
            .max_height(height);
        if opening || edited || up || down {
            let y = self.highlight.unwrap_or(selected).saturating_sub(pinned) as f32
                * kit::MENU_ROW_HEIGHT;
            let offset = if opening || edited {
                (y - height * 0.5).max(0.)
            } else {
                self.scroll
                    .clamp((y + kit::MENU_ROW_HEIGHT - height).max(0.), y)
            };
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let mut picked = None;
        let list = scroll.show_rows(
            ui,
            kit::MENU_ROW_HEIGHT,
            matches.len() - pinned,
            |ui, range| {
                for index in range {
                    let index = pinned + index;
                    let choice = matches[index];
                    if choice.row(ui, current, self.highlight == Some(index)) {
                        picked = Some(choice.zone);
                    }
                }
            },
        );
        self.scroll = list.state.clamped_offset().y;
        let beyond =
            kit::scroll::Beyond::of(self.scroll, list.content_size.y, list.inner_rect.height());
        kit::scroll::fade_edges(ui.painter(), list.inner_rect, kit::menu_fill(), beyond);
        picked
    }
}
