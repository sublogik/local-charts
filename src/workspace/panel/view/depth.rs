//! Workspace grid panel adapter for `PanelKind::Depth` (Order Book / Level 2 DOM).
//!
//! Shares the app's single `DepthHost` socket per market (zero duplicate sockets across tabs or
//! sidebars) and releases all stream demand immediately when paused, hidden, or asleep.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::i18n::tr;
use crate::model::panel::Panel;
use crate::model::panel::depth::{
    DEPTH_SETTINGS_KEY, DepthFeedTarget, DepthSettings, analyze_ladder,
};
use crate::model::panel::sleep::Kept;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::panel::depth::{DepthEvent, DepthView, format_price, size_text};
use eframe::egui;
use local_charts_market_core::depth::{DepthMarket, DepthSnapshot};
use std::sync::Arc;

pub(super) struct DepthPanel {
    view: DepthView,
    last_market: Option<DepthMarket>,
    last_snapshot: Option<Arc<DepthSnapshot>>,
    last_kept: Kept,
}

impl DepthPanel {
    pub(super) fn new(panel: &Panel) -> Self {
        let settings: DepthSettings = panel.setting(DEPTH_SETTINGS_KEY).unwrap_or_default();
        Self {
            view: DepthView::with_settings(settings),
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
        let decimals = snap.ladder.group.decimals().max(snap.tick.decimals());
        let breakdown = analyze_ladder(&snap.ladder);
        let mut rows = Vec::new();
        for pt in breakdown.asks.iter().take(4).rev() {
            rows.push(vec![
                format_price(pt.price, decimals),
                size_text(pt.size),
                size_text(pt.cumulative),
            ]);
        }
        for pt in breakdown.bids.iter().take(4) {
            rows.push(vec![
                format_price(pt.price, decimals),
                size_text(pt.size),
                size_text(pt.cumulative),
            ]);
        }
        self.last_kept = Kept {
            at_ms: now_ms(),
            columns: vec![
                tr!("Price").to_owned(),
                tr!("Size").to_owned(),
                tr!("Cum").to_owned(),
            ],
            rows,
            ..Kept::default()
        };
    }
}

impl PanelView for DepthPanel {
    fn wants(&self) -> Wants {
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let target = DepthFeedTarget::resolve(shots.market);
        let mut actions = Vec::new();

        match &target {
            DepthFeedTarget::Supported(market) => {
                if self.view.follow(Some(market)) {
                    self.last_snapshot = None;
                    if let Ok(value) = serde_json::to_value(&self.view.settings) {
                        actions.push(PanelAction::Keep {
                            key: DEPTH_SETTINGS_KEY,
                            value,
                        });
                    }
                }
                if self.last_market.as_ref() != Some(market) {
                    self.last_market = Some(market.clone());
                    self.last_snapshot = None;
                }
                // Only renew the shared DepthHost lease while NOT paused!
                if !self.view.settings.paused
                    && let Some(host) = shots.depth
                {
                    let snap = host.watch(ui.ctx(), market, self.view.request_view());
                    self.last_snapshot = Some(snap);
                }
            }
            DepthFeedTarget::Unsupported { .. } | DepthFeedTarget::NoMarket => {
                self.last_market = None;
                self.last_snapshot = None;
                self.view.follow(None);
            }
        }

        if let Some(DepthEvent::SettingsChanged) =
            self.view.show(ui, &target, self.last_snapshot.as_deref())
            && let Ok(value) = serde_json::to_value(&self.view.settings)
        {
            actions.push(PanelAction::Keep {
                key: DEPTH_SETTINGS_KEY,
                value,
            });
        }

        actions
    }

    fn release(&mut self, _quotes: &WatchlistQuoteCoordinator) {
        // Stopping `watch()` lets the shared `DepthHost` lease lapse cleanly without disturbing
        // other visible panels watching the same market.
    }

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
