//! Tastytrade-style Order Chains as a first-class grid panel (`PanelKind::OrderChains`).
//!
//! Shares [`OrderChainsFeed`] and [`OrderChainsView`] with the right-rail sidebar and detached
//! `TabWindow`, persists filter/timeframe choices via `PanelAction::Keep`, and censors any kept
//! P&L figures under privacy mode while sleeping.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::i18n::tr;
use crate::model::panel::Panel;
use crate::model::panel::order_chains::{
    ChainFilter, PRIVACY_MASK, format_signed_money,
};
use crate::model::panel::sleep::Kept;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::panel::order_chains::{OrderChainsContext, OrderChainsEvent, OrderChainsView};
use crate::workspace::order_chains::{OrderChainsFeed, underlying_instrument};
use eframe::egui;

const FILTER_KEY: &str = "filter";

pub(super) struct OrderChainsPanel {
    feed: OrderChainsFeed,
    view: OrderChainsView,
    last_rows: Vec<Vec<String>>,
}

impl OrderChainsPanel {
    pub(super) fn new(panel: &Panel) -> Self {
        let filter: ChainFilter = panel.setting(FILTER_KEY).unwrap_or_default();
        Self {
            feed: OrderChainsFeed::default(),
            view: OrderChainsView::with_filter(filter),
            last_rows: Vec::new(),
        }
    }
}

impl PanelView for OrderChainsPanel {
    fn wants(&self) -> Wants {
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let now = now_ms();
        let snap = self.feed.build(
            ui.ctx(),
            shots.store,
            shots.paper,
            shots.account,
            shots.quotes,
            now,
        );
        let privacy = self.feed.privacy_mode(shots.store, shots.account)
            || shots
                .cards
                .is_some_and(crate::host::portfolio::card::PortfolioCardEnv::hides_amounts);
        let linked_symbol = shots.market.map(|m| m.source.display_symbol(&m.symbol));
        let octx = OrderChainsContext {
            linked_symbol: linked_symbol.as_deref(),
            linked: shots.linked,
            privacy_mode: privacy,
            now_ms: now,
        };
        let events = self.view.show(ui, &snap, &octx);

        self.last_rows = snap
            .chains
            .iter()
            .take(8)
            .map(|c| {
                vec![
                    c.underlying.clone(),
                    c.strategy.label().to_owned(),
                    c.status.label().to_owned(),
                    format_signed_money(c.total_pnl, privacy),
                ]
            })
            .collect();

        let mut actions = Vec::new();
        for event in events {
            match event {
                OrderChainsEvent::OpenUnderlying(sym) => {
                    actions.push(PanelAction::Open(underlying_instrument(&sym)));
                }
                OrderChainsEvent::FilterChanged(filter) => {
                    if let Ok(value) = serde_json::to_value(filter) {
                        actions.push(PanelAction::Keep {
                            key: FILTER_KEY,
                            value,
                        });
                    }
                }
            }
        }
        actions
    }

    fn release(&mut self, _quotes: &WatchlistQuoteCoordinator) {}

    fn sleep(&mut self, _shots: &Snapshots<'_>) -> Kept {
        self.feed.sleep();
        Kept {
            at_ms: now_ms(),
            columns: vec![
                tr!("Underlying").to_owned(),
                tr!("Strategy").to_owned(),
                tr!("Status").to_owned(),
                tr!("Total P&L").to_owned(),
            ],
            rows: std::mem::take(&mut self.last_rows),
            ..Kept::default()
        }
    }

    fn wake(&mut self, _kept: Option<&Kept>) {}

    fn censor(&self, kept: &mut Kept, shots: &Snapshots<'_>) {
        let hidden = shots
            .store
            .try_lock()
            .map_or(true, |db| db.privacy_mode())
            || shots
                .account
                .is_some_and(|host| host.view().choices.hides_amounts)
            || shots
                .cards
                .is_some_and(crate::host::portfolio::card::PortfolioCardEnv::hides_amounts);
        if hidden {
            for row in &mut kept.rows {
                if row.len() >= 4 {
                    row[3] = PRIVACY_MASK.to_owned();
                }
            }
        }
    }

    fn is_ready(&mut self, _shots: &Snapshots<'_>, _ctx: &egui::Context) -> bool {
        true
    }
}
