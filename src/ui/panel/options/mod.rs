//! The same view goes inside a slot, a tab or a detached window. The host
//! supplies a unique egui scope per panel. No receiver, timer or socket lives here.

mod builder;
mod controls;
mod table;
#[cfg(test)]
mod tests;
mod words;

use crate::i18n::{tr, tr_c};
use crate::model::panel::options::{math::Strategy, *};
use crate::ui::{
    icons::Icon,
    kit::{self, size, time_text::clock_time_seconds as clock},
    theme,
};
use eframe::egui::{self, Align, Color32, Key, Rect, Response, Sense, Ui, pos2, vec2};
use local_charts_market_core::DataSource;
use std::ops::Range;
use std::sync::Arc;
use words::{number, price};

/// Drag-and-drop payload emitted when a user drags a Call or Put row onto a chart cell in the grid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraggedOptionContract {
    pub source: DataSource,
    pub symbol: String,
    pub label: String,
}

/// One open chart cell in the current workspace, offered in the row context menu's `Open in chart`
/// submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChartTarget {
    pub chart_id: u64,
    pub label: String,
}

/// Workspace context passed to [`OptionChain::show_workspace`] so the chain can offer underlying
/// switching, source switching, Link Group re-sync, and exact-chart routing without coupling the
/// view to workspace state.
#[derive(Default)]
pub struct WorkspaceContext<'a> {
    pub charts: &'a [ChartTarget],
    pub linked: bool,
    pub linked_symbol: Option<&'a str>,
    pub manual_override: bool,
}

/// Events emitted by [`OptionChain::show_workspace`] to its panel/sidebar/window host.
#[derive(Clone, Debug, PartialEq)]
pub enum ChainEvent {
    Open(Arc<Contract>),
    OpenInChart {
        chart_id: u64,
        contract: Arc<Contract>,
    },
    OpenInNewTab(Arc<Contract>),
    AddToWatchlist(Arc<Contract>),
    SetUnderlying(String),
    FollowLinked,
    SetSource(DataSource),
    SelectExpiry(i64),
    SetPaused(bool),
    Reconnect,
    ColumnsChanged(Vec<Column>),
}

#[derive(Default)]
struct CachedAnalytics {
    entries: std::collections::HashMap<(u64, u64, i64, Option<u64>, i64, usize), ChainAnalytics>,
}

impl CachedAnalytics {
    fn get_or_compute(&mut self, display: &Snapshot, exp: &Expiry) -> ChainAnalytics {
        let spot_bits = display.spot_price().map(|f| f.value.to_bits());
        let (chain_at_ms, chain_len) = display
            .chain(exp)
            .map_or((0, 0), |c| (c.at_ms, c.rows.len()));
        let key = (
            display.generation,
            display.revision,
            exp.day,
            spot_bits,
            chain_at_ms,
            chain_len,
        );
        if let Some(&cached) = self.entries.get(&key) {
            return cached;
        }
        if self.entries.len() >= 16 {
            self.entries.clear();
        }
        let data = display.analytics(exp);
        self.entries.insert(key, data);
        data
    }
}

#[derive(Default)]
pub struct OptionChain {
    pub(crate) selection: Selection,
    filters: controls::Filter,
    controls_cache: controls::ControlsCache,
    analytics_cache: CachedAnalytics,
    demand: Demand,
    range: Range<usize>,
    sides: Sides,
    kept: Option<Snapshot>,
    table: table::Table,
    builder: builder::Builder,
    generation: Option<u64>,
    ticker_draft: String,
    synced_ticker: String,
    last_columns: Vec<Column>,
}

impl OptionChain {
    #[cfg(test)]
    pub fn title() -> &'static str {
        tr!("Option chain")
    }

    #[cfg(test)]
    pub fn wants(&self) -> &Demand {
        &self.demand
    }

    pub fn is_paused(&self) -> bool {
        self.selection.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.selection.paused = paused;
    }

    pub fn set_columns(&mut self, columns: Vec<Column>) {
        self.last_columns = columns.clone();
        self.selection.columns = columns;
    }

    pub fn columns(&self) -> &[Column] {
        &self.selection.columns
    }

    pub fn set_sides(&mut self, sides: Sides) {
        self.selection.sides = sides;
    }

    pub fn set_strikes(&mut self, strikes: Option<usize>) {
        self.selection.strikes = strikes;
        self.selection.first = None;
    }

    pub fn set_builder(&mut self, open: bool) {
        self.selection.builder = open;
    }

    pub fn set_filter(&mut self, filter: String) {
        self.selection.filter = filter;
        self.selection.first = None;
    }

    pub fn selected_expiry_day(&self) -> Option<i64> {
        self.selection.expiry.as_ref().map(|e| e.day)
    }

    pub fn calendar_expiry_day(&self) -> Option<i64> {
        self.selection.calendar.as_ref().map(|e| e.day)
    }

    /// The host hands back the snapshot used for the last paint and immediately
    /// releases this view's demand. No live cache or egui state survives.
    #[cfg(test)]
    pub fn sleep(self, s: &Snapshot) -> Kept {
        Kept::capture(
            &self.selection,
            self.kept.as_ref().unwrap_or(s),
            self.range,
            self.sides,
        )
    }

    #[cfg(test)]
    pub fn wake(kept: Kept) -> Self {
        Self {
            selection: kept.selection,
            generation: Some(kept.frame.generation),
            kept: Some(kept.frame),
            ..Self::default()
        }
    }

    /// Broker-mode entry point (preserves all existing broker/IBKR invariants and tests).
    #[cfg(test)]
    pub fn show(&mut self, ui: &mut Ui, s: &Snapshot) -> Vec<Action> {
        let mut actions = Vec::new();
        let mut events = Vec::new();
        let ctx = WorkspaceContext::default();
        self.show_inner(ui, s, &ctx, &mut actions, &mut events);
        actions
    }

    /// Workspace-mode entry point for grid panels, right-rail sidebar, and detached windows.
    /// Strictly read-only analysis — never emits broker order submission actions.
    pub fn show_workspace(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        ctx: &WorkspaceContext<'_>,
    ) -> Vec<ChainEvent> {
        let mut actions = Vec::new();
        let mut events = Vec::new();
        self.show_inner(ui, s, ctx, &mut actions, &mut events);
        for action in actions {
            match action {
                Action::Open(contract) => events.push(ChainEvent::Open(contract)),
                Action::Reconnect => events.push(ChainEvent::Reconnect),
                Action::Prefill(_) | Action::ReviewCombo { .. } => {}
            }
        }
        events
    }

    fn show_inner(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        ctx: &WorkspaceContext<'_>,
        actions: &mut Vec<Action>,
        events: &mut Vec<ChainEvent>,
    ) {
        let (area, _) = ui.allocate_exact_size(ui.available_size_before_wrap(), Sense::hover());
        // A host can expose just one corner of a larger slot. Measure the
        // table and ask for lines only inside the space we can actually use.
        let area = area.intersect(ui.clip_rect());
        if area.width() < 1. || area.height() < 1. || !ui.is_rect_visible(area) {
            self.demand = Demand::default();
            self.table = table::Table::default();
            self.builder = builder::Builder::default();
            return;
        }
        let area =
            Rect::from_center_size(area.center(), vec2(area.width().min(1480.), area.height()));
        let mut ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("option-chain", s.underlying.id, s.generation))
                .max_rect(area),
        );
        ui.set_clip_rect(ui.clip_rect().intersect(area));
        let changed = self.generation.is_some_and(|g| g != s.generation)
            || self
                .selection
                .expiry
                .as_ref()
                .is_some_and(|e| e.series.underlying != s.underlying);
        if changed {
            if s.mode == PanelMode::Analysis {
                self.selection.select(None);
            }
            self.selection.basket = Basket::default();
            self.selection.basket_undo.clear();
            self.selection.basket_redo.clear();
            self.selection.edited_legs();
            self.selection.paused = false;
            self.selection.filter.clear();
            self.table = table::Table::default();
            self.builder = builder::Builder::default();
            self.kept = None;
        }
        self.generation = Some(s.generation);
        if self.synced_ticker != s.underlying.symbol.as_ref() {
            self.synced_ticker = s.underlying.symbol.to_string();
            self.ticker_draft = self.synced_ticker.clone();
        }
        let mut saved = self.kept.take().filter(|f| f.underlying == s.underlying);
        let was_paused = self.selection.paused;
        let prev_expiry = self.selection.expiry.as_ref().map(|e| e.day);
        // If the gateway is still loading, retain the time on the old picture.
        // An account or listing change must never inherit this picture.
        let waiting = matches!(s.state, State::Loading)
            && self.selection.expiry.as_ref().is_some_and(|e| {
                e.day >= s.today
                    && s.chain(e).is_none()
                    && (s.catalog_ms.is_none() || s.has_expiry(e))
            });
        let keep = was_paused || waiting || matches!(s.state, State::Lost(_) | State::Asleep);
        if !keep {
            saved = None;
        }
        if let Some(f) = &mut saved {
            f.masked = s.masked;
            f.state = if matches!(s.state, State::Lost(_)) {
                s.state.clone()
            } else {
                State::Asleep
            };
        }
        let display = saved.as_ref().unwrap_or(s);
        self.selection.sync(display);
        self.sides = effective_sides(self.selection.sides, area.width());

        let analytics = if display.mode == PanelMode::Analysis
            && let Some(exp) = &self.selection.expiry
        {
            self.analytics_cache.get_or_compute(display, exp)
        } else {
            ChainAnalytics::default()
        };

        let mut body = area;
        let lines = self.controls(&mut ui, display, analytics, ctx, &mut body, actions, events);
        self.sides = effective_sides(self.selection.sides, area.width());

        // Non-optionable markets (crypto, forex, futures, prediction markets): honest empty state
        // with quick-switch buttons to liquid US optionable tickers.
        if let Some(reason) = &display.unsupported_reason {
            self.paint_unsupported(&mut ui, body, display, reason, events);
            self.demand = Demand::default();
            self.kept = saved;
            return;
        }

        let drawer_visible = self.selection.builder && body.height() > 90.;
        if drawer_visible {
            let h = if display.mode == PanelMode::Analysis {
                if body.height() >= 280. {
                    162.
                } else {
                    (body.height() - 56.).min(130.)
                }
            } else if body.height() >= 235. {
                130.
            } else {
                (body.height() - 50.).min(110.)
            };
            let drawer = body.split_top_bottom_at_y(body.bottom() - h);
            body = drawer.0;
            self.builder.draw(
                &mut ui,
                drawer.1,
                &mut self.selection,
                display,
                analytics,
                actions,
            );
        } else {
            self.builder = builder::Builder::default();
            if !self.selection.builder {
                self.selection.calendar = None;
            } else {
                // A host can shrink below one slot during a drag. Keep the
                // chain visible without accepting edits to an invisible drawer.
                ui.disable();
            }
        }
        // The retained slice starts at zero. Keep the absolute scroll position
        // for the live chain and never use a slice offset on the full table.
        let first = self.selection.first;
        if saved.is_some() && first.is_some() {
            self.selection.first = Some(0);
        }
        self.range = self.table.draw(
            &mut ui,
            body,
            &mut self.selection,
            self.sides,
            display,
            analytics,
            ctx,
            actions,
            events,
        );
        if saved.is_some() {
            self.selection.first = first;
        }
        if self.selection.paused && !was_paused && saved.is_none() {
            saved =
                Some(Kept::capture(&self.selection, display, self.range.clone(), self.sides).frame);
            self.range = 0..self.range.len();
        }
        // A resume click can occur on a sleeping frame after the current
        // listing is already available. Restore the absolute row offset.
        if saved.is_some()
            && !self.selection.paused
            && !waiting
            && !matches!(s.state, State::Lost(_) | State::Asleep)
        {
            saved = None;
            self.selection.sync(s);
            self.range = self.selection.visible(s, self.range.len());
        }
        if self.selection.paused != was_paused {
            events.push(ChainEvent::SetPaused(self.selection.paused));
        }
        if let Some(day) = self.selection.expiry.as_ref().map(|e| e.day)
            && prev_expiry != Some(day)
        {
            events.push(ChainEvent::SelectExpiry(day));
        }
        if self.selection.columns != self.last_columns {
            self.last_columns = self.selection.columns.clone();
            events.push(ChainEvent::ColumnsChanged(self.last_columns.clone()));
        }
        if s.mode == PanelMode::Broker {
            self.selection.demand(
                s,
                saved.as_ref().unwrap_or(s),
                self.range.clone(),
                self.sides,
                drawer_visible,
                &mut self.demand,
            );
        } else if !self.demand.quotes.is_empty() || self.demand.underlying.is_some() {
            self.demand = Demand::default();
        }
        self.line_status(&mut ui, lines, saved.as_ref().unwrap_or(s), analytics);
        self.kept = saved;
    }

    fn paint_unsupported(
        &self,
        ui: &mut Ui,
        area: Rect,
        s: &Snapshot,
        reason: &str,
        events: &mut Vec<ChainEvent>,
    ) {
        let title = tr!(
            "No option chain for {symbol}",
            symbol = s.underlying.symbol.as_ref()
        );
        let upper = Rect::from_min_max(area.min, pos2(area.right(), (area.bottom() - 44.).max(area.top())));
        kit::empty_state(ui, upper, Icon::ChainLinked, &title, reason);
        if area.height() >= 110. {
            let strip_rect = Rect::from_center_size(
                pos2(area.center().x, (area.center().y + 68.).min(area.bottom() - 22.)),
                vec2(area.width().min(280.), 28.),
            );
            let mut row = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("unsupported-quick-tickers")
                    .max_rect(strip_rect)
                    .layout(egui::Layout::left_to_right(Align::Center)),
            );
            row.spacing_mut().item_spacing.x = 6.;
            for ticker in ["AAPL", "NVDA", "SPY", "QQQ"] {
                if kit::push_button(&mut row, None, ticker, true).clicked() {
                    events.push(ChainEvent::SetUnderlying(ticker.to_owned()));
                }
            }
        }
    }
}

fn effective_sides(sides: Sides, width: f32) -> Sides {
    if sides == Sides::Both && width < 420. {
        Sides::Calls
    } else {
        sides
    }
}

fn strip(ui: &mut Ui, rect: Rect, salt: &str) -> Ui {
    let mut bar = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    bar.set_clip_rect(ui.clip_rect().intersect(rect));
    bar.spacing_mut().item_spacing.x = 5.;
    bar
}

fn take(area: &mut Rect, height: f32) -> Rect {
    let rect = Rect::from_min_size(
        area.min,
        vec2(area.width(), area.height().min(height).max(0.)),
    );
    area.min.y = rect.bottom();
    rect
}

fn label(ui: &Ui, rect: Rect, value: &str, align: Align, size: f32, color: Color32) {
    if rect.width() <= 0. {
        return;
    }
    let mut text = kit::galley(ui, value, size, kit::REGULAR, color, rect.width());
    if text.elided {
        // Give short translated captions some room before abbreviating them.
        let natural = kit::galley(ui, value, size, kit::REGULAR, color, f32::INFINITY);
        if natural.size().x < rect.width() * 1.25 {
            text = kit::galley_fitted(ui, value, size, kit::REGULAR, color, rect.width());
        }
    }
    let x = rect.left() + (rect.width() - text.size().x) * align.to_factor();
    ui.painter()
        .galley(pos2(x, rect.center().y - text.size().y * 0.5), text, color);
}

fn icon(ui: &mut Ui, icon: Icon, hint: &str, enabled: bool) -> Response {
    let (id, rect) = ui.allocate_space(vec2(22., 24.));
    kit::hover_button(
        ui,
        rect,
        kit::child_button_id(id, "option-control"),
        icon,
        hint,
        true,
        enabled,
    )
}
