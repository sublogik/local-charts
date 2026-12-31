//! Flat monochrome UI for Industry Benchmarks / Spot Prices & Dedicated Commodities.
//!
//! Supports 3-mode layout (`Table | Split | Graph`), 8-industry → category filtering, dedicated
//! Commodities view, per-item & per-category hide/show customization, optional local BYO API key
//! configuration, inline sparklines, multi-horizon evolution (`7D..10Y | All`), and interactive
//! historical charts with multi-series normalized `%` overlays.

mod controls;
mod graph;
mod table;

#[cfg(test)]
pub(crate) mod tests;

use crate::model::panel::benchmarks::{
    BenchmarksSnapshot, CATALOG, CommodityGroup, Horizon, Industry, OptionalProvider, SectionTab,
    SeriesRow, SortColumn, ViewMode, series_by_id,
};
use crate::ui::theme;
use eframe::egui::{self, Rect, Stroke, Ui, UiBuilder, pos2, vec2};

/// Maximum number of additional comparison overlays in Graph view (primary + 3 overlays = 4).
pub(super) const MAX_OVERLAYS: usize = 3;

/// Actions emitted from `BenchmarksView` up to `BenchmarksPanel`, `BenchmarksDock`, or Screener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BenchmarksEvent {
    HideSeries(&'static str),
    ShowSeries(&'static str),
    HideCategory(Industry, &'static str),
    ShowCategory(Industry, &'static str),
    HideIndustry(Industry),
    ShowIndustry(Industry),
    RestoreAllHidden,
    SaveOptionalKey(OptionalProvider, String),
    Refresh(Vec<&'static str>),
    OpenChart {
        symbol: &'static str,
        name: &'static str,
    },
    OpenInNewTab {
        symbol: &'static str,
        name: &'static str,
    },
    AddChart {
        symbol: &'static str,
        name: &'static str,
    },
    AddToWatchlist {
        symbol: &'static str,
        name: &'static str,
    },
}

/// Pure immediate-mode UI state for the Benchmarks & Commodities view.
pub struct BenchmarksView {
    pub section: SectionTab,
    pub mode: ViewMode,
    pub industry: Option<Industry>,
    pub category: Option<String>,
    pub commodity_group: Option<CommodityGroup>,
    pub search: String,
    pub sort_col: SortColumn,
    pub sort_asc: bool,
    pub selected_id: &'static str,
    pub graph_horizon: Horizon,
    pub overlays: Vec<&'static str>,
    pub show_hidden_drawer: bool,
    pub show_keys_drawer: bool,
    pub(super) key_drafts: [String; 4],
    pub(super) key_feedback: Option<(OptionalProvider, String, bool)>,
    pub split_ratio: f32,
}

impl Default for BenchmarksView {
    fn default() -> Self {
        Self {
            section: SectionTab::Benchmarks,
            mode: ViewMode::Split,
            industry: None,
            category: None,
            commodity_group: None,
            search: String::new(),
            sort_col: SortColumn::Name,
            sort_asc: true,
            selected_id: "comm_wti",
            graph_horizon: Horizon::Y5,
            overlays: Vec::new(),
            show_hidden_drawer: false,
            show_keys_drawer: false,
            key_drafts: Default::default(),
            key_feedback: None,
            split_ratio: 0.57,
        }
    }
}

impl BenchmarksView {
    #[cfg(test)]
    pub fn commodities_default() -> Self {
        Self {
            section: SectionTab::Commodities,
            mode: ViewMode::Split,
            selected_id: "comm_wti",
            graph_horizon: Horizon::Y5,
            ..Self::default()
        }
    }

    pub fn set_key_feedback(&mut self, provider: OptionalProvider, msg: String, is_error: bool) {
        self.key_feedback = Some((provider, msg, is_error));
    }

    pub fn toggle_overlay(&mut self, id: &'static str) {
        if id == self.selected_id {
            return;
        }
        if let Some(pos) = self.overlays.iter().position(|&x| x == id) {
            self.overlays.remove(pos);
        } else if self.overlays.len() < MAX_OVERLAYS {
            self.overlays.push(id);
        }
    }

    /// Returns filtered, visible, sorted rows for the current section, industry/group, and query.
    pub fn filtered_rows<'a>(
        &self,
        snapshot: &'a BenchmarksSnapshot,
        commodities_only: bool,
    ) -> Vec<&'a SeriesRow> {
        let effective_section = if commodities_only {
            SectionTab::Commodities
        } else {
            self.section
        };
        let query = self.search.trim().to_ascii_lowercase();
        let mut rows: Vec<&'a SeriesRow> = snapshot
            .rows
            .iter()
            .filter(|r| {
                if snapshot.prefs.is_series_hidden(r.series) {
                    return false;
                }
                match effective_section {
                    SectionTab::Benchmarks => {
                        if let Some(ind) = self.industry
                            && r.series.industry != ind
                        {
                            return false;
                        }
                        if let Some(cat) = &self.category
                            && r.series.category != cat
                        {
                            return false;
                        }
                    }
                    SectionTab::Commodities => {
                        let Some(group) = r.series.commodity_group else {
                            return false;
                        };
                        if let Some(filter) = self.commodity_group
                            && group != filter
                        {
                            return false;
                        }
                    }
                }
                if !query.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {}",
                        r.series.name,
                        r.series.short_code,
                        r.series.category,
                        r.series.source.source_name(),
                        r.series.why_watched
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(&query) {
                        return false;
                    }
                }
                true
            })
            .collect();

        // Sort rows cleanly; keep default catalog order when sorting by Name ascending & default.
        let asc = self.sort_asc;
        match self.sort_col {
            SortColumn::Name => {
                if !asc {
                    rows.sort_by(|a, b| b.series.name.cmp(a.series.name));
                }
            }
            SortColumn::Last => {
                rows.sort_by(|a, b| cmp_opt_f64(a.latest, b.latest, asc));
            }
            SortColumn::Horizon(h) => {
                rows.sort_by(|a, b| cmp_opt_f64(a.evolution.get(h), b.evolution.get(h), asc));
            }
            SortColumn::Updated => {
                rows.sort_by(|a, b| cmp_opt_i64(a.updated_day, b.updated_day, asc));
            }
        }
        rows
    }

    /// Series IDs that are currently relevant for lazy background fetching (selected + overlays +
    /// top visible filtered rows).
    pub fn active_fetch_ids(
        &self,
        snapshot: &BenchmarksSnapshot,
        commodities_only: bool,
    ) -> Vec<&'static str> {
        let mut ids = Vec::new();
        if series_by_id(self.selected_id).is_some() {
            ids.push(self.selected_id);
        }
        for &ov in &self.overlays {
            if !ids.contains(&ov) {
                ids.push(ov);
            }
        }
        for row in self.filtered_rows(snapshot, commodities_only).into_iter().take(28) {
            if !ids.contains(&row.series.id) {
                ids.push(row.series.id);
            }
        }
        ids
    }

    /// Renders the complete Benchmarks or Commodities UI over `ui.available_rect_before_wrap()`.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        snapshot: &BenchmarksSnapshot,
        commodities_only: bool,
    ) -> Vec<BenchmarksEvent> {
        if commodities_only {
            self.section = SectionTab::Commodities;
        }
        let mut events = Vec::new();
        let rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(rect, 0.0, theme::background());

        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

        // 1. Header controls + Industry/Commodity filter bar.
        controls::show_header(ui, self, snapshot, commodities_only, &mut events);

        // 2. Optional inline drawers (Manage hidden items / Optional API keys).
        if self.show_hidden_drawer {
            controls::show_hidden_drawer(ui, self, snapshot, commodities_only, &mut events);
        }
        if self.show_keys_drawer {
            controls::show_keys_drawer(ui, self, snapshot, &mut events);
        }

        let filtered = self.filtered_rows(snapshot, commodities_only);
        // Ensure `selected_id` points to a visible series when possible.
        if !filtered.is_empty() && !filtered.iter().any(|r| r.series.id == self.selected_id) {
            self.selected_id = filtered[0].series.id;
        }

        // 3. Main body according to 3-mode view (`Table | Split | Graph`).
        let body = ui.available_rect_before_wrap();
        if body.height() < 40.0 || body.width() < 80.0 {
            return events;
        }
        match self.mode {
            ViewMode::Table => {
                let mut child = ui.new_child(UiBuilder::new().max_rect(body));
                child.set_clip_rect(child.clip_rect().intersect(body));
                table::show(&mut child, self, snapshot, &filtered, false, &mut events);
            }
            ViewMode::Graph => {
                let mut child = ui.new_child(UiBuilder::new().max_rect(body));
                child.set_clip_rect(child.clip_rect().intersect(body));
                graph::show(&mut child, self, snapshot, &filtered, &mut events);
            }
            ViewMode::Split => {
                if body.width() >= 760.0 {
                    // Side-by-side Table (left) + Interactive Graph (right).
                    let split_x = (body.left() + body.width() * self.split_ratio)
                        .clamp(body.left() + 340.0, body.right() - 320.0);
                    let left_rect = Rect::from_min_max(body.min, pos2(split_x - 1.0, body.bottom()));
                    let right_rect =
                        Rect::from_min_max(pos2(split_x + 1.0, body.top()), body.max);

                    let mut left = ui.new_child(UiBuilder::new().max_rect(left_rect));
                    left.set_clip_rect(left.clip_rect().intersect(left_rect));
                    table::show(&mut left, self, snapshot, &filtered, true, &mut events);

                    // Hairline vertical separator + subtle drag resize handle.
                    let handle_rect = Rect::from_min_max(
                        pos2(split_x - 3.0, body.top()),
                        pos2(split_x + 3.0, body.bottom()),
                    );
                    let drag = ui
                        .interact(
                            handle_rect,
                            ui.scope_id().with("benchmarks-split-drag"),
                            egui::Sense::drag(),
                        )
                        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                    if drag.dragged() && body.width() > 1.0 {
                        let next = (self.split_ratio + drag.drag_delta().x / body.width())
                            .clamp(0.36, 0.72);
                        self.split_ratio = next;
                    }
                    ui.painter().vline(
                        split_x,
                        body.y_range(),
                        Stroke::new(
                            1.0,
                            if drag.hovered() || drag.dragged() {
                                theme::text_secondary()
                            } else {
                                theme::separator()
                            },
                        ),
                    );

                    let mut right = ui.new_child(UiBuilder::new().max_rect(right_rect));
                    right.set_clip_rect(right.clip_rect().intersect(right_rect));
                    graph::show(&mut right, self, snapshot, &filtered, &mut events);
                } else {
                    // Responsive vertical stack when narrow (sidebar or single grid cell).
                    let split_y = body.top() + (body.height() * 0.54).max(160.0);
                    let split_y = split_y.min(body.bottom() - 160.0).max(body.top() + 120.0);
                    let top_rect = Rect::from_min_max(body.min, pos2(body.right(), split_y - 1.0));
                    let bot_rect =
                        Rect::from_min_max(pos2(body.left(), split_y + 1.0), body.max);

                    let mut top = ui.new_child(UiBuilder::new().max_rect(top_rect));
                    top.set_clip_rect(top.clip_rect().intersect(top_rect));
                    table::show(&mut top, self, snapshot, &filtered, true, &mut events);

                    ui.painter().hline(
                        body.x_range(),
                        split_y,
                        Stroke::new(1.0, theme::separator()),
                    );

                    let mut bot = ui.new_child(UiBuilder::new().max_rect(bot_rect));
                    bot.set_clip_rect(bot.clip_rect().intersect(bot_rect));
                    graph::show(&mut bot, self, snapshot, &filtered, &mut events);
                }
            }
        }
        events
    }
}

fn cmp_opt_f64(a: Option<f64>, b: Option<f64>, asc: bool) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            if asc {
                x.total_cmp(&y)
            } else {
                y.total_cmp(&x)
            }
        }
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

fn cmp_opt_i64(a: Option<i64>, b: Option<i64>, asc: bool) -> std::cmp::Ordering {
    match (a, b) {
        (Some(x), Some(y)) => {
            if asc {
                x.cmp(&y)
            } else {
                y.cmp(&x)
            }
        }
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Ensures at least one valid series ID is picked when resetting filters.
pub(super) fn first_visible_or_default(
    snapshot: &BenchmarksSnapshot,
    commodities: bool,
) -> &'static str {
    CATALOG
        .iter()
        .find(|s| (!commodities || s.is_commodity()) && !snapshot.prefs.is_series_hidden(s))
        .map(|s| s.id)
        .unwrap_or("comm_wti")
}
