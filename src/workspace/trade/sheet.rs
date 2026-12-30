//! The order sheet beside the chart: which venue this tab trades on, what the sheet is given, and
//! what its actions do. The sheet itself is `ui::trade::order_sheet`; it knows no venue.

use degenview_brokers::{Decimal, MarketRef, Side};
use eframe::egui;

use crate::host::trading::TradingHub;
use crate::i18n::tr;
use crate::model::broker::venue::TradingVenue;
use crate::trading::model::{OrderClass, VenueInfo};
use crate::ui::broker::chart_trading::BrokerOverlayAction;
use crate::ui::trade::order_sheet::{self, MarketFace, SheetAction, SheetInput};
use crate::ui::trade::panel_header::{PanelEvent, VenueBar};
use crate::ui::trade::venue_pill::PillAction;
use crate::workspace::{ChartWorkspace, WorkspaceAction};

impl ChartWorkspace {
    /// The venue this tab trades on: the one it chose while that is still enabled, else the one
    /// used last, else none (the sheet then offers the list to choose from).
    fn resolved_venue(&mut self, hub: &TradingHub) -> Option<TradingVenue> {
        let venue = if self.trade.sheet.is_sending() || hub.is_enabled(self.trade.venue) {
            Some(self.trade.venue)
        } else {
            hub.default_venue()
        };
        if let Some(venue) = venue {
            self.trade.trade_on(venue);
        }
        venue
    }

    /// Opens the sheet (and the orders under it) with an order started: its side, its type and a
    /// price where something was clicked.
    pub(in crate::workspace) fn start_order(
        &mut self,
        side: Side,
        class: Option<OrderClass>,
        price: Option<Decimal>,
    ) {
        if self.trade.sheet.is_sending() {
            return;
        }
        self.trade.open_panel();
        // Bind before seeding a clicked price. Drawing the sheet on a new market
        // normally clears its old values, including a price just clicked in the book.
        if let Some(market) = self.focused_market_chart().and_then(Self::broker_market) {
            self.trade.sheet.follow(&market, self.trade.venue);
        }
        self.trade.sheet.start(side, class, price);
    }

    /// Chart shortcuts and depth cells only seed the existing ticket. No submit,
    /// no credentials, and no fallback to a different order type or venue.
    pub(in crate::workspace) fn review_order(
        &mut self,
        chart_id: u64,
        side: Side,
        class: OrderClass,
        price: Option<Decimal>,
    ) {
        if self.trade.sheet.is_sending() {
            return;
        }
        let Some(index) = self.chart_index(chart_id) else {
            return;
        };
        let chart = &self.charts[index];
        if self.replay_blocks_trading() {
            self.say(tr!("Orders are unavailable during replay."), true);
            return;
        }
        if !chart.is_market() || !chart.source.has_tradable_price_of(&chart.symbol) {
            self.say(tr!("Trading is unavailable for this chart."), true);
            return;
        }
        if class != OrderClass::Market && price.is_none_or(|p| p <= Decimal::ZERO) {
            self.say(tr!("There is no price at that point."), true);
            return;
        }
        if self.trade.venue.is_live() {
            let Some((backend, _)) = self.active_broker() else {
                self.say(tr!("Choose a broker in the trading panel first."), true);
                return;
            };
            let Some(market) = Self::broker_market(chart) else {
                return;
            };
            if let Some(reason) = backend.chart_unavailable(Some(&market), false) {
                self.say(reason.text(), true);
                return;
            }
            if let crate::trading::model::MarketAccess::Ready(rules) = backend.market(&market)
                && rules.caps.allows(class)
            {
                if class == OrderClass::Market {
                    self.open_live_ticket(
                        index,
                        crate::model::chart::context::LiveOrderRequest {
                            side,
                            kind: degenview_brokers::model::ticket::TicketKind::Market,
                            price: None,
                        },
                    );
                    return;
                }
            } else {
                self.say(tr!("This order type is unavailable for this market."), true);
                return;
            }
        }
        self.focus_chart(chart_id);
        self.start_order(side, Some(class), price);
    }

    pub(in crate::workspace) fn show_trade_sheet(
        &mut self,
        ui: &mut egui::Ui,
    ) -> Vec<WorkspaceAction> {
        let mut actions = Vec::new();
        let Some(hub) = self.trade.hub.clone() else {
            return actions;
        };
        let all: Vec<VenueInfo> = hub.infos();
        let enabled: Vec<VenueInfo> = all
            .iter()
            .filter(|info| hub.is_enabled(info.venue))
            .cloned()
            .collect();
        let venue = self.resolved_venue(&hub);
        let backend = venue.and_then(|venue| hub.backend(venue));
        let current = venue
            .and_then(|venue| all.iter().find(|info| info.venue == venue))
            .zip(backend.as_deref());
        let chart = self.focused_market_chart();
        let market = chart.map(|chart| MarketRef {
            source: chart.source.watchlist_slug().to_lowercase(),
            symbol: chart.symbol.clone(),
        });
        let face = chart.map(|chart| MarketFace {
            source: chart.source,
            last: chart.market_close(),
            change: chart.chart.visible_move(&chart.candles),
        });
        let confirm_resting = venue
            .and_then(|venue| hub.prefs(venue))
            .is_some_and(|prefs| prefs.confirm_resting_orders);
        let input = SheetInput {
            enabled: &enabled,
            all: &all,
            current,
            market,
            face,
            confirm_resting,
            replay: self.replay_blocks_trading(),
        };
        for action in order_sheet::show(ui, &mut self.trade.sheet, &input) {
            self.apply_sheet_action(&hub, &all, action, &mut actions);
        }
        actions
    }

    /// What the sheet's and the panel's venue controls ask for.
    pub(super) fn apply_sheet_action(
        &mut self,
        hub: &std::sync::Arc<TradingHub>,
        all: &[VenueInfo],
        action: SheetAction,
        actions: &mut Vec<WorkspaceAction>,
    ) {
        match action {
            SheetAction::PickVenue(venue) => {
                if self.trade.trade_on(venue) {
                    hub.set_last_used(venue);
                } else {
                    self.say(
                        tr!("An order is on its way. Change where you trade once it is answered."),
                        true,
                    );
                }
            }
            SheetAction::AddBroker | SheetAction::OpenSettings => {
                actions.push(WorkspaceAction::OpenBrokerSettings);
            }
            SheetAction::Connect(venue) => {
                let needs_no_key = all
                    .iter()
                    .find(|info| info.venue == venue)
                    .is_some_and(|info| info.needs_no_credentials);
                if needs_no_key {
                    hub.enable(venue);
                    self.trade.trade_on(venue);
                    hub.set_last_used(venue);
                } else {
                    actions.push(WorkspaceAction::OpenBrokerSettings);
                }
            }
            SheetAction::CancelOrder(order) => {
                self.apply_broker_overlay_actions(vec![BrokerOverlayAction::Cancel(order)]);
            }
            SheetAction::Close => self.trade.sheet_visible = false,
        }
    }

    /// What the trading panel needs to know about its venue: the venue it trades on and the
    /// pieces the shared header draws. When nothing is enabled the list to choose from is drawn
    /// instead and there is nothing else to show: `None`.
    pub(in crate::workspace) fn panel_venue(
        &mut self,
        ui: &mut egui::Ui,
        actions: &mut Vec<WorkspaceAction>,
    ) -> Option<(TradingVenue, VenueBar)> {
        let Some(hub) = self.trade.hub.clone() else {
            return Some((
                TradingVenue::Paper,
                VenueBar {
                    info: crate::trading::model::VenueInfo {
                        venue: TradingVenue::Paper,
                        name: "Paper".to_owned(),
                        kind: crate::trading::model::VenueKind::Simulated,
                        summary: String::new(),
                        needs_no_credentials: true,
                    },
                    state: crate::trading::model::BackendState::Ready,
                    enabled: Vec::new(),
                },
            ));
        };
        let all: Vec<VenueInfo> = hub.infos();
        let enabled: Vec<VenueInfo> = all
            .iter()
            .filter(|info| hub.is_enabled(info.venue))
            .cloned()
            .collect();
        let venue = self.resolved_venue(&hub);
        let Some(venue) = venue else {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let width = ui.available_width();
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(24, 0))
                        .show(ui, |ui| {
                            ui.set_width(width - 48.0);
                            if let Some(venue) = crate::ui::trade::connect_list::show(ui, &all) {
                                self.apply_sheet_action(
                                    &hub,
                                    &all,
                                    SheetAction::Connect(venue),
                                    actions,
                                );
                            }
                        });
                });
            return None;
        };
        let info = all.iter().find(|info| info.venue == venue)?.clone();
        let state = hub.backend(venue)?.state();
        Some((
            venue,
            VenueBar {
                info,
                state,
                enabled,
            },
        ))
    }

    /// Applies what the panel's header asked for, whichever venue drew it.
    pub(in crate::workspace) fn apply_panel_event(
        &mut self,
        event: PanelEvent,
        actions: &mut Vec<WorkspaceAction>,
    ) {
        match event {
            PanelEvent::Close => self.trade.panel_visible = false,
            PanelEvent::NewOrder => self.start_order(degenview_brokers::Side::Buy, None, None),
            PanelEvent::OpenSettings => actions.push(WorkspaceAction::OpenBrokerSettings),
            PanelEvent::Venue(action) => {
                let Some(hub) = self.trade.hub.clone() else {
                    return;
                };
                let all = hub.infos();
                match action {
                    PillAction::Pick(venue) => {
                        self.apply_sheet_action(&hub, &all, SheetAction::PickVenue(venue), actions);
                    }
                    PillAction::AddBroker => {
                        self.apply_sheet_action(&hub, &all, SheetAction::AddBroker, actions);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use degenview_brokers::{Env, MemorySecretStore};
    use eframe::egui;

    use crate::host::broker::{BrokerHost, store_journal, test_support};
    use crate::host::paper::PaperHost;
    use crate::host::trading::TradingHub;
    use crate::model::broker::venue::TradingVenue;
    use crate::store::{SharedStore, Store};
    use crate::workspace::test_support::empty_workspace;

    /// The app used to hold the paper host's lock for the whole frame, and the paper venue reads
    /// the same host through the trading hub: opening the trading panel locked a mutex its own
    /// thread already held, and the window froze. The frame must run to the end with the sheet and
    /// the orders panel open on paper.
    #[test]
    fn opening_the_trading_panel_on_paper_does_not_wait_on_a_lock_the_frame_holds() {
        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let brokers = BrokerHost::new(
            Arc::new(MemorySecretStore::new()),
            Arc::new(store_journal(store.clone())),
            Some(store.clone()),
            Env::default(),
            test_support::runtime,
        );
        let paper = Arc::new(Mutex::new(PaperHost::load(store.clone())));
        let hub = TradingHub::new(brokers, paper.clone(), Some(store.clone()));
        paper
            .lock()
            .unwrap()
            .ensure_default_account()
            .expect("default account");
        hub.enable(TradingVenue::Paper);

        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let mut workspace = empty_workspace(1);
            workspace.set_trading_hub(&hub);
            workspace.trade.venue = TradingVenue::Paper;
            workspace.trade.sheet_visible = true;
            workspace.trade.panel_visible = true;
            let ctx = egui::Context::default();
            for _ in 0..3 {
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    workspace.ui(ui, &paper);
                });
                output.textures_delta.clear();
            }
            let _ = done.send(());
        });
        finished
            .recv_timeout(Duration::from_secs(20))
            .expect("the frame never finished: the trading panel waits on a lock the frame holds");
    }
}
