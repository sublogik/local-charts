//! The performance of the portfolios as a panel: the value chart of the portfolio cards.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::host::portfolio::card::{CardRuntime, PortfolioCardEnv};
use crate::model::panel::Panel;
use crate::model::panel::sleep::Kept;
use crate::model::portfolio::card::{CardData, CardKind, PortfolioCard};
use crate::model::portfolio::format::MASK;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::portfolio::cards;
use eframe::egui;
use std::time::{Duration, Instant};

/// Which portfolio, and over which time.
pub(in crate::workspace) const CARD: &str = "card";

/// How long the prices may take before the card is drawn without them.
const PATIENCE: Duration = Duration::from_secs(1);

pub(super) struct PerformancePanel {
    id: u64,
    card: PortfolioCard,
    /// Its demand and feeds. None before the first frame and while it sleeps.
    runtime: Option<CardRuntime>,
    /// What it last said, for its sleep.
    said: Option<(String, String)>,
    woke: Option<Instant>,
}

impl PerformancePanel {
    pub(super) fn new(panel: &Panel) -> Self {
        Self {
            id: panel.id,
            card: panel
                .setting(CARD)
                .unwrap_or_else(|| PortfolioCard::new(CardKind::ValueChart, None)),
            runtime: None,
            said: None,
            woke: None,
        }
    }

    fn data(&mut self, shots: &Snapshots<'_>, ctx: &egui::Context) -> Option<CardData> {
        let env = shots.cards?;
        let runtime = self.runtime.get_or_insert_with(|| env.runtime());
        Some(env.view(runtime, &self.card, ctx))
    }
}

impl PanelView for PerformancePanel {
    fn wants(&self) -> Wants {
        // Its prices are asked for by the portfolio's own feed.
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let ctx = ui.ctx().clone();
        let data = self.data(shots, &ctx);
        let before = self.card;
        cards::body(ui, &mut self.card, data.as_ref(), self.id);
        if let Some(data) = data.filter(|data| !data.loading && data.error.is_none()) {
            self.said = Some((data.scope_name, data.formatter.money(data.total_value)));
        }
        if self.card == before {
            return Vec::new();
        }
        vec![PanelAction::Keep {
            key: CARD,
            value: serde_json::json!(self.card),
        }]
    }

    fn release(&mut self, _quotes: &WatchlistQuoteCoordinator) {
        if let Some(runtime) = &self.runtime {
            runtime.release();
        }
    }

    fn sleep(&mut self, _shots: &Snapshots<'_>) -> Kept {
        self.runtime = None;
        Kept {
            at_ms: now_ms(),
            rows: self
                .said
                .take()
                .map(|(scope, value)| vec![scope, value])
                .into_iter()
                .collect(),
            ..Kept::default()
        }
    }

    fn wake(&mut self, _kept: Option<&Kept>) {
        self.woke = Some(Instant::now());
    }

    fn censor(&self, kept: &mut Kept, shots: &Snapshots<'_>) {
        // The switch may have been turned on while it slept.
        if shots.cards.is_none_or(PortfolioCardEnv::hides_amounts) {
            for row in &mut kept.rows {
                row.truncate(1);
                row.push(MASK.to_owned());
            }
        }
    }

    fn is_ready(&mut self, shots: &Snapshots<'_>, ctx: &egui::Context) -> bool {
        // Asking is what has the values made.
        let settled = self.data(shots, ctx).is_none_or(|data| !data.loading);
        settled || self.woke.is_none_or(|at| at.elapsed() >= PATIENCE)
    }
}
