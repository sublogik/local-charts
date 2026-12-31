//! Workspace grid panel adapter for `PanelKind::TimeAndSales` (Live Tape / Taker Flow).
//!
//! Reuses the shared `DepthHost::watch_tape` stream (zero duplicate sockets when Depth is also
//! visible) and releases live demand immediately when paused, hidden, or asleep.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::host::depth::DepthTapeSnapshot;
use crate::i18n::tr;
use crate::model::panel::Panel;
use crate::model::panel::depth::DepthFeedTarget;
use crate::model::panel::sleep::Kept;
use crate::model::panel::tape::{TAPE_SETTINGS_KEY, TapeSettings, summarize_tape};
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::kit::time_text::clock_time_seconds;
use crate::ui::panel::depth::{format_price, size_text};
use crate::ui::panel::tape::{TapeEvent, TapeView};
use eframe::egui;
use local_charts_market_core::depth::DepthMarket;
use std::sync::Arc;

pub(super) struct TimeAndSalesPanel {
    view: TapeView,
    last_market: Option<DepthMarket>,
    last_snapshot: Option<Arc<DepthTapeSnapshot>>,
    last_kept: Kept,
}

impl TimeAndSalesPanel {
    pub(super) fn new(panel: &Panel) -> Self {
        let settings: TapeSettings = panel.setting(TAPE_SETTINGS_KEY).unwrap_or_default();
        Self {
            view: TapeView::with_settings(settings),
            last_market: None,
            last_snapshot: None,
            last_kept: Kept::default(),
        }
    }

    fn capture_kept(&mut self) {
        let Some(snap) = self.last_snapshot.as_deref() else {
            self.last_kept = Kept::default();
            return;
        };
        let decimals = snap.tick.decimals();
        let (rows, _) = summarize_tape(&snap.tape.trades, self.view.settings.min_notional);
        self.last_kept = Kept {
            at_ms: now_ms(),
            columns: vec![
                tr!("Time").to_owned(),
                tr!("Price").to_owned(),
                tr!("Size").to_owned(),
            ],
            rows: rows
                .iter()
                .take(8)
                .map(|r| {
                    vec![
                        clock_time_seconds(Some(r.time_ms)),
                        format_price(r.price, decimals),
                        size_text(r.size),
                    ]
                })
                .collect(),
            ..Kept::default()
        };
    }
}

impl PanelView for TimeAndSalesPanel {
    fn wants(&self) -> Wants {
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let target = DepthFeedTarget::resolve(shots.market);
        let mut actions = Vec::new();

        match &target {
            DepthFeedTarget::Supported(market) => {
                if self.last_market.as_ref() != Some(market) {
                    self.last_market = Some(market.clone());
                    self.last_snapshot = None;
                }
                if !self.view.settings.paused
                    && let Some(host) = shots.depth
                {
                    let snap = host.watch_tape(ui.ctx(), market);
                    self.last_snapshot = Some(snap);
                }
            }
            DepthFeedTarget::Unsupported { .. } | DepthFeedTarget::NoMarket => {
                self.last_market = None;
                self.last_snapshot = None;
            }
        }

        if let Some(TapeEvent::SettingsChanged) =
            self.view.show(ui, &target, self.last_snapshot.as_deref())
            && let Ok(value) = serde_json::to_value(&self.view.settings)
        {
            actions.push(PanelAction::Keep {
                key: TAPE_SETTINGS_KEY,
                value,
            });
        }

        actions
    }

    fn release(&mut self, _quotes: &WatchlistQuoteCoordinator) {}

    fn sleep(&mut self, _shots: &Snapshots<'_>) -> Kept {
        self.capture_kept();
        self.last_snapshot = None;
        std::mem::take(&mut self.last_kept)
    }

    fn wake(&mut self, _kept: Option<&Kept>) {}

    fn is_ready(&mut self, _shots: &Snapshots<'_>, _ctx: &egui::Context) -> bool {
        true
    }
}
