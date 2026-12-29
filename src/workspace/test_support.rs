//! Fixtures the workspace modules' tests share.

use super::ChartWorkspace;
use crate::model::{Drawing, Tool};
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::store::SharedStore;
use crate::store::watchlist::WatchlistStore;
use eframe::egui;
use local_charts_market_core::{DataSource, InstrumentId, Kline, Timeframe};
use std::sync::{Arc, Mutex};

pub(super) fn candle(open_time: i64, close: f64) -> Kline {
    Kline {
        open_time,
        close_time: open_time + 59_999,
        open: close,
        high: close,
        low: close,
        close,
        volume: 1.0,
    }
}

pub(super) fn empty_workspace(id: u64) -> ChartWorkspace {
    let store: SharedStore = Arc::new(Mutex::new(
        crate::store::Store::open_in_memory().expect("in-memory store"),
    ));
    let book = WatchlistQuoteBook::default();
    ChartWorkspace::empty(
        id,
        Timeframe::DAY_1,
        Arc::new(Mutex::new(WatchlistStore::new(store.clone()))),
        book.clone(),
        WatchlistQuoteCoordinator::new(book, Arc::new(|| {})),
        store,
    )
}

pub(super) fn rectangle(id: u64, left: i64) -> Drawing {
    Drawing::build(
        Tool::Rectangle,
        id,
        &[
            crate::model::Anchor {
                time_ms: left,
                price: 1.0,
            },
            crate::model::Anchor {
                time_ms: left + 10,
                price: 2.0,
            },
        ],
        Tool::Rectangle.default_style(),
    )
    .expect("rectangle")
}

pub(super) fn chart_with_drawings(
    workspace: &mut ChartWorkspace,
    symbol: &str,
    ids: &[u64],
) -> u64 {
    chart_with_drawings_on(
        workspace,
        &InstrumentId::new(DataSource::Binance, symbol),
        ids,
    )
}

pub(super) fn chart_with_drawings_on(
    workspace: &mut ChartWorkspace,
    instrument: &InstrumentId,
    ids: &[u64],
) -> u64 {
    let ctx = egui::Context::default();
    let chart_id = workspace.add_chart_for(instrument, &ctx).chart_id;
    let chart = workspace
        .charts
        .iter_mut()
        .find(|chart| chart.id == chart_id)
        .expect("chart");
    *chart.drawings.shown_mut() = ids
        .iter()
        .map(|id| rectangle(*id, *id as i64 * 100))
        .collect();
    chart_id
}

pub(super) fn drawing_ids(workspace: &ChartWorkspace, chart_id: u64) -> Vec<u64> {
    workspace
        .charts
        .iter()
        .find(|chart| chart.id == chart_id)
        .expect("chart")
        .drawings
        .iter()
        .map(Drawing::id)
        .collect()
}

/// A drawing this version cannot read, as an older build holds a newer build's tool.
pub(super) fn unreadable(id: u64) -> Drawing {
    Drawing::Unreadable(serde_json::json!({
        "Shape": {"id": id, "geometry": {"hologram": {"at": id}}}
    }))
}

/// What the save benchmark (`app/save_benchmark.rs`) does to a tab.
impl ChartWorkspace {
    /// Gives every chart `per_chart` rectangles.
    pub(crate) fn draw_rectangles(&mut self, per_chart: u64) {
        for chart in &mut self.charts {
            *chart.drawings.shown_mut() = (1..=per_chart)
                .map(|id| rectangle(id, id as i64 * 100))
                .collect();
        }
    }

    /// Moves the first chart's first rectangle to `left`.
    pub(crate) fn move_first_rectangle(&mut self, left: i64) {
        self.charts[0].drawings.shown_mut()[0] = rectangle(1, left);
    }

    /// The tab as the saved layout `id`.
    pub(crate) fn as_layout(&self, id: u64) -> crate::model::SavedView {
        self.build_view(id, format!("Layout {id}"), 1_000, None, None)
    }

    /// Has the saved layout `id` open, with nothing to save.
    pub(crate) fn adopt_layout(&mut self, id: u64) {
        self.layout.set_active_view(id, format!("Layout {id}"));
        self.set_baseline();
    }

    pub(crate) fn remove_layout(&mut self, id: u64) {
        self.delete_saved_view(id);
    }

    pub(crate) fn switch_autosave(&mut self, on: bool) {
        self.set_autosave(on);
    }
}
