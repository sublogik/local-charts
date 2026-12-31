//! Right-rail sidebar, detached-window, and shared data builder for Order Chains
//! (`PanelKind::OrderChains`).
//!
//! Strictly read-only: reads Paper Trading snapshots and read-only IBKR fills/positions/stored
//! executions without ever submitting or mutating broker orders.

use super::{ChartWorkspace, WorkspaceAction};
use crate::clock::now_ms;
use crate::host::account::AccountHost;
use crate::host::paper::PaperHost;
use crate::i18n::tr;
use crate::model::panel::order_chains::{
    AssetType, ChainOrigin, ChainSnapshot, RawExecution, RawPosition, TradeSide, build_snapshot,
    normalize_underlying, paper as paper_extract,
};
use crate::model::panel::{PanelKind, RightSlotSpan};
use crate::model::paper::PaperTradingSnapshot;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::service::work_queue::{self, Pending};
use crate::store::SharedStore;
use crate::store::frame_cache::ChangeCached;
use crate::store::trade::{Period, TradeQuery};
use crate::trading::ibkr::contract::{AssetKind, Contract};
use crate::trading::ibkr::snapshot::Position as IbkrPosition;
use crate::trading::ibkr::standing::Standing;
use crate::trading::ibkr::trade::{Side as IbkrSide, Trade as IbkrTrade};
use crate::ui::icons::{self, Icon};
use crate::ui::kit;
use crate::ui::panel::order_chains::{OrderChainsContext, OrderChainsEvent, OrderChainsView};
use crate::ui::theme;
use crate::ui::watchlist::frame;
use eframe::egui;
use local_charts_market_core::calendar::days_from_civil;
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Effects returned by a detached Order Chains window back to `app::side_panel`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OrderChainsEffect {
    Close,
    OpenUnderlying(WatchlistInstrument),
}

/// Shared read-only data assembler used by the sidebar dock, detached window, and grid panel.
/// Caches the built [`ChainSnapshot`] across frames and only rebuilds when Paper/IBKR/quote
/// revisions advance, loading persisted IBKR executions asynchronously on `work_queue::ACCOUNTS`.
#[derive(Default)]
pub(crate) struct OrderChainsFeed {
    stored_ibkr: Vec<IbkrTrade>,
    loaded_rev: Option<u64>,
    loading: Option<(u64, Pending<Vec<IbkrTrade>>)>,
    privacy: ChangeCached<bool>,
    cache_key: Option<(Option<u64>, Option<(u64, u64)>, Option<u64>, u64)>,
    cached: Arc<ChainSnapshot>,
}

impl OrderChainsFeed {
    pub(crate) fn privacy_mode(
        &mut self,
        store: &SharedStore,
        account: Option<&AccountHost>,
    ) -> bool {
        // Fail closed when the store mutex is contended so P&L and account numbers never flash.
        let store_hidden = store.try_lock().map_or(true, |db| {
            *self.privacy.get(db.change_stamp(), || db.privacy_mode())
        });
        let account_hidden = account.is_some_and(|host| host.view().choices.hides_amounts);
        store_hidden || account_hidden
    }

    pub(crate) fn build(
        &mut self,
        ctx: &egui::Context,
        store: &SharedStore,
        paper: Option<(&PaperTradingSnapshot, u64)>,
        account: Option<&AccountHost>,
        quotes: &WatchlistQuoteBook,
        now_ms: i64,
    ) -> Arc<ChainSnapshot> {
        // Poll or kick off background load of persisted read-only IBKR executions.
        if let Some((rev, pending)) = &mut self.loading
            && let Some(trades) = pending.poll_or(Vec::new)
        {
            self.stored_ibkr = trades;
            self.loaded_rev = Some(*rev);
            self.loading = None;
            self.cache_key = None;
        }

        let ibkr_rev = account.map(AccountHost::revision);
        if let (Some(host), Some((_, trades_rev))) = (account, ibkr_rev)
            && self.loaded_rev != Some(trades_rev)
            && self.loading.is_none()
        {
            let store_arc = Arc::clone(store);
            let notify = Some(ctx.into());
            let job = work_queue::ACCOUNTS.start(notify, move || {
                load_stored_ibkr_trades(&store_arc)
            });
            self.loading = Some((trades_rev, job));
            let _ = host;
        }

        let key = (
            paper.map(|(_, rev)| rev),
            ibkr_rev,
            self.loaded_rev,
            quotes.revision(),
        );
        if self.cache_key == Some(key) {
            return Arc::clone(&self.cached);
        }

        let mut executions = Vec::new();
        let mut positions = Vec::new();
        let mut marks = HashMap::new();
        let mut has_paper = false;
        let mut has_ibkr = false;

        if let Some((paper_snap, _)) = paper {
            has_paper = !paper_snap.accounts.is_empty();
            let (pe, pp, pm) = paper_extract::extract_paper_inputs(paper_snap);
            executions.extend(pe);
            positions.extend(pp);
            marks.extend(pm);
        }

        if let Some(host) = account {
            let view = host.view();
            has_ibkr = !view.snapshot.accounts.is_empty() || !self.stored_ibkr.is_empty();

            // Deduplicate today's live fills against persisted historical IBKR trades by
            // `(account, base)`.
            let mut seen_bases: HashSet<(String, String)> = HashSet::new();
            for trade in &self.stored_ibkr {
                if trade.is_summary() {
                    continue;
                }
                seen_bases.insert((trade.account.number().to_owned(), trade.base.clone()));
                executions.push(ibkr_trade_to_raw(trade));
            }
            for fill in view.snapshot.fills.iter() {
                let standing = view
                    .standings
                    .of(&fill.news.account)
                    .unwrap_or(Standing::Paper);
                let trade = IbkrTrade::of(fill, standing);
                if trade.is_summary() {
                    continue;
                }
                let key = (trade.account.number().to_owned(), trade.base.clone());
                if seen_bases.insert(key) {
                    executions.push(ibkr_trade_to_raw(&trade));
                }
            }
            for pos in view.snapshot.positions.iter() {
                if pos.news.quantity.is_finite() && pos.news.quantity.abs() > 1e-6 {
                    let raw = ibkr_position_to_raw(pos, now_ms);
                    if let Some(m) = raw.mark_price {
                        marks.entry(raw.instrument_key.clone()).or_insert(m);
                    }
                    positions.push(raw);
                }
            }
        }

        // Supplement missing marks ONLY for non-option positions; never price an option contract
        // at its underlying stock's quote.
        for pos in &positions {
            if !pos.asset.is_option()
                && !marks.contains_key(&pos.instrument_key)
                && let Some(price) = lookup_quote_mark(quotes, &pos.underlying)
            {
                marks.insert(pos.instrument_key.clone(), price);
            }
        }

        let snap = Arc::new(build_snapshot(
            &executions,
            &positions,
            &marks,
            now_ms,
            has_paper,
            has_ibkr,
        ));
        self.cache_key = Some(key);
        self.cached = Arc::clone(&snap);
        snap
    }

    /// Returns the last built snapshot without rebuilding (used on transient mutex contention so
    /// a detached window never flickers to empty for one frame).
    pub(crate) fn last_snapshot(&self) -> Arc<ChainSnapshot> {
        Arc::clone(&self.cached)
    }

    pub(crate) fn sleep(&mut self) {
        self.stored_ibkr.clear();
        self.loaded_rev = None;
        self.loading = None;
        self.cache_key = None;
        self.cached = Arc::default();
    }
}

fn load_stored_ibkr_trades(store: &SharedStore) -> Vec<IbkrTrade> {
    let Ok(db) = store.lock() else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for standing in [Standing::Live, Standing::Paper] {
        let query = TradeQuery {
            standing: Some(standing),
            accounts: Vec::new(),
            period: Period {
                from_ms: 0,
                to_ms: i64::MAX,
            },
            search: String::new(),
            kinds: Vec::new(),
            events: false,
            summed: false,
            sort: None,
        };
        let Ok(index) = db.trade_index(&query, |ms| ms.div_euclid(86_400_000)) else {
            continue;
        };
        let mut ids = Vec::new();
        for day in &index.days {
            for line in &day.lines {
                match line {
                    crate::store::trade::TradeLine::One(id) => ids.push(*id),
                    crate::store::trade::TradeLine::Combo { legs, .. } => {
                        ids.extend_from_slice(legs);
                    }
                    crate::store::trade::TradeLine::Sum(group) => ids.extend_from_slice(group),
                }
            }
        }
        if ids.is_empty() {
            continue;
        }
        if let Ok(map) = db.trades_by_id(&ids) {
            all.extend(map.into_values());
        }
    }
    all
}

fn ibkr_contract_key(contract: &Contract) -> String {
    if contract.id.conid != 0 {
        format!("ibkr:conid:{}", contract.id.conid)
    } else if !contract.local_symbol.is_empty() {
        format!("ibkr:{}", contract.local_symbol.trim())
    } else {
        format!("ibkr:{}", contract.name())
    }
}

fn ibkr_asset_type(contract: &Contract) -> AssetType {
    match contract.kind {
        AssetKind::Option | AssetKind::FutureOption => AssetType::Option {
            expiry_day: parse_ibkr_expiry_day(&contract.id.expiry),
            strike: contract.strike,
            is_call: matches!(contract.right, Some('C' | 'c')),
        },
        AssetKind::Stock | AssetKind::Fund => AssetType::Stock,
        AssetKind::Future => AssetType::Future,
        AssetKind::Crypto => AssetType::Crypto,
        AssetKind::Forex => AssetType::Forex,
        _ => AssetType::Other,
    }
}

fn parse_ibkr_expiry_day(raw: &str) -> Option<i64> {
    if raw.len() != 8 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let y: i64 = raw[0..4].parse().ok()?;
    let m: i64 = raw[4..6].parse().ok()?;
    let d: i64 = raw[6..8].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

fn ibkr_trade_to_raw(trade: &IbkrTrade) -> RawExecution {
    let underlying = if !trade.contract.symbol.is_empty() {
        trade.contract.symbol.to_ascii_uppercase()
    } else {
        normalize_underlying(&trade.contract.name())
    };
    RawExecution {
        id: format!("ibkr-{}-{}", trade.account.number(), trade.base),
        origin: ChainOrigin::Ibkr,
        account: trade.account.number().to_owned(),
        underlying,
        instrument_key: ibkr_contract_key(&trade.contract),
        display_symbol: trade.contract.name(),
        asset: ibkr_asset_type(&trade.contract),
        multiplier: trade.contract.multiplier(),
        side: match trade.side {
            IbkrSide::Buy => TradeSide::Buy,
            IbkrSide::Sell => TradeSide::Sell,
        },
        quantity: trade.quantity,
        price: trade.price,
        commission: trade.commission.unwrap_or(0.0),
        realized_pnl: trade.realized,
        timestamp_ms: trade.time_ms,
        order_group_key: (trade.perm_id != 0).then(|| format!("ibkr-perm-{}", trade.perm_id)),
    }
}

fn ibkr_position_to_raw(pos: &IbkrPosition, now_ms: i64) -> RawPosition {
    let contract = &pos.news.contract;
    let underlying = if !contract.symbol.is_empty() {
        contract.symbol.to_ascii_uppercase()
    } else {
        normalize_underlying(&contract.name())
    };
    RawPosition {
        origin: ChainOrigin::Ibkr,
        account: pos.news.account.number().to_owned(),
        underlying,
        instrument_key: ibkr_contract_key(contract),
        display_symbol: contract.name(),
        asset: ibkr_asset_type(contract),
        multiplier: contract.multiplier(),
        signed_quantity: pos.news.quantity,
        avg_price: pos.average_price(),
        mark_price: pos.price(),
        unrealized_pnl: pos.results_now().and_then(|r| r.unrealized),
        opened_at_ms: now_ms,
    }
}

fn lookup_quote_mark(quotes: &WatchlistQuoteBook, symbol: &str) -> Option<f64> {
    for source in [
        DataSource::Ibkr,
        DataSource::Yahoo,
        DataSource::Alpaca,
        DataSource::Binance,
    ] {
        if let Some(q) = quotes.get(&InstrumentId::new(source, symbol))
            && let Some(last) = q.last
            && last.is_finite()
            && last > 0.0
        {
            return Some(last);
        }
    }
    None
}

/// Resolves an underlying symbol string into a chartable [`WatchlistInstrument`].
pub(crate) fn underlying_instrument(symbol: &str) -> WatchlistInstrument {
    let sym = symbol.trim().to_ascii_uppercase();
    let source = if sym.ends_with("USDT") || sym.ends_with("USDC") {
        DataSource::Binance
    } else {
        DataSource::Yahoo
    };
    WatchlistInstrument::from_market(source, &sym, &sym)
}

/// Live Order Chains sidebar / detached-window state.
#[derive(Default)]
pub(crate) struct OrderChainsDock {
    feed: OrderChainsFeed,
    view: OrderChainsView,
}

impl OrderChainsDock {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn sleep(&mut self) {
        self.feed.sleep();
    }
}

/// Draws a detached Order Chains panel inside its own `TabWindow`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_detached_order_chains_panel(
    ui: &mut egui::Ui,
    dock: &mut OrderChainsDock,
    store: &SharedStore,
    paper: &Arc<Mutex<PaperHost>>,
    account: Option<&AccountHost>,
    quotes: &WatchlistQuoteBook,
    focused_market: Option<&InstrumentId>,
) -> Vec<OrderChainsEffect> {
    let mut effects = Vec::new();
    ui.spacing_mut().item_spacing.y = 0.0;
    let close = frame::head(
        ui,
        Icon::Repeat,
        tr!("Order chains"),
        tr!("Close"),
        "",
        0.0,
        |_| {},
    );
    if close {
        effects.push(OrderChainsEffect::Close);
        return effects;
    }
    kit::panel_divider(ui);

    // Clone the lightweight snapshot outside drawing so no PaperHost mutex is held while painting.
    // On transient `try_lock` contention, keep showing the cached snapshot so the view never
    // flickers empty for a frame.
    let now = now_ms();
    let snap = match paper.try_lock() {
        Ok(host) => {
            let rev = host.revision();
            let paper_snap = host.snapshot().clone();
            drop(host);
            dock.feed
                .build(ui.ctx(), store, Some((&paper_snap, rev)), account, quotes, now)
        }
        Err(_) => dock.feed.last_snapshot(),
    };
    let privacy = dock.feed.privacy_mode(store, account);
    let linked_symbol = focused_market.map(|m| m.source.display_symbol(&m.symbol));
    let octx = OrderChainsContext {
        linked_symbol: linked_symbol.as_deref(),
        linked: focused_market.is_some(),
        privacy_mode: privacy,
        now_ms: now,
    };
    for event in dock.view.show(ui, &snap, &octx) {
        match event {
            OrderChainsEvent::OpenUnderlying(sym) => {
                effects.push(OrderChainsEffect::OpenUnderlying(underlying_instrument(&sym)));
            }
            OrderChainsEvent::FilterChanged(_) => {}
        }
    }
    effects
}

use std::sync::Mutex;

impl ChartWorkspace {
    pub(crate) fn dock_order_chains(&mut self, dock: OrderChainsDock) {
        self.order_chains_panel = Some(dock);
    }

    pub(super) fn toggle_order_chains(&mut self) {
        if let Some(mut existing) = self.order_chains_panel.take() {
            existing.sleep();
        } else {
            self.order_chains_panel = Some(OrderChainsDock::new());
            self.reclaim_panels.push(super::ReclaimPanel::OrderChains);
        }
    }

    pub(super) fn show_order_chains_panel(
        &mut self,
        ui: &mut egui::Ui,
        paper: &Arc<Mutex<PaperHost>>,
        _actions: &mut Vec<WorkspaceAction>,
    ) {
        if self.order_chains_panel.is_none() {
            return;
        }
        let focused = self.focused_instrument();
        let grid_menu = self.right_slot_menu().map(|active| {
            active.and_then(|(kind, span)| (kind == PanelKind::OrderChains).then_some(span))
        });

        let (paper_snap, paper_rev) = {
            let guard = lock(paper);
            (guard.snapshot().clone(), guard.revision())
        };

        let mut dock = self.order_chains_panel.take().unwrap();
        let quotes = &self.quote_book;
        let store = &self.store;
        let account = self.ibkr.as_ref();
        let mut grid_pick: Option<Option<RightSlotSpan>> = None;

        let outcome = frame::panel(
            ui,
            egui::Id::unique(("order_chains_sidebar", self.id)),
            [420., 310., 960.],
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let close = frame::head(
                    ui,
                    Icon::Repeat,
                    tr!("Order chains"),
                    tr!("Close"),
                    "",
                    25.0,
                    |ui| {
                        if let Some(active) = grid_menu {
                            let trigger = icons::button(
                                ui,
                                Icon::ChartGrid,
                                25.0,
                                if active.is_some() {
                                    theme::text_primary()
                                } else {
                                    theme::text_secondary()
                                },
                                tr!("Open Order chains in grid"),
                            );
                            let top = tr!("Top-right slot");
                            let both = tr!("Both right-hand slots");
                            let restore = tr!("Restore original charts");
                            let labels: &[&str] = if active.is_some() {
                                &[top, both, restore]
                            } else {
                                &[top, both]
                            };
                            if let Some(picked) = kit::fitted_menu(
                                ui,
                                &trigger,
                                egui::RectAlign::BOTTOM_END,
                                labels,
                                |ui| {
                                    let mut pick = None;
                                    if kit::menu_row(
                                        ui,
                                        kit::MenuRow {
                                            icon: Some(Icon::Repeat),
                                            checked: active == Some(RightSlotSpan::TopRight),
                                            ..kit::MenuRow::new(top)
                                        },
                                    )
                                    .clicked()
                                    {
                                        pick = Some(Some(RightSlotSpan::TopRight));
                                        ui.close();
                                    }
                                    if kit::menu_row(
                                        ui,
                                        kit::MenuRow {
                                            icon: Some(Icon::Repeat),
                                            checked: active == Some(RightSlotSpan::BothRight),
                                            ..kit::MenuRow::new(both)
                                        },
                                    )
                                    .clicked()
                                    {
                                        pick = Some(Some(RightSlotSpan::BothRight));
                                        ui.close();
                                    }
                                    if active.is_some() {
                                        kit::menu_separator(ui);
                                        if kit::menu_item(ui, Icon::ResetView, restore, true, false)
                                        {
                                            pick = Some(None);
                                            ui.close();
                                        }
                                    }
                                    pick
                                },
                            )
                            .flatten()
                            {
                                grid_pick = Some(picked);
                            }
                        }
                    },
                );
                if close {
                    return vec![OrderChainsEffect::Close];
                }
                kit::panel_divider(ui);

                let now = now_ms();
                let snap = dock.feed.build(
                    ui.ctx(),
                    store,
                    Some((&paper_snap, paper_rev)),
                    account,
                    quotes,
                    now,
                );
                let privacy = dock.feed.privacy_mode(store, account);
                let linked_symbol = focused
                    .as_ref()
                    .map(|m| m.source.display_symbol(&m.symbol));
                let octx = OrderChainsContext {
                    linked_symbol: linked_symbol.as_deref(),
                    linked: focused.is_some(),
                    privacy_mode: privacy,
                    now_ms: now,
                };
                let mut effects = Vec::new();
                for event in dock.view.show(ui, &snap, &octx) {
                    match event {
                        OrderChainsEvent::OpenUnderlying(sym) => {
                            effects.push(OrderChainsEffect::OpenUnderlying(underlying_instrument(
                                &sym,
                            )));
                        }
                        OrderChainsEvent::FilterChanged(_) => {}
                    }
                }
                effects
            },
        );

        let ctx = ui.ctx().clone();
        let (effects, detach) = match outcome {
            frame::Outcome::Shown(effects) => (effects, false),
            frame::Outcome::Detach(effects) => (effects, true),
            frame::Outcome::Closed => (vec![OrderChainsEffect::Close], false),
        };

        let mut closed = false;
        for effect in effects {
            match effect {
                OrderChainsEffect::Close => closed = true,
                OrderChainsEffect::OpenUnderlying(item) => {
                    self.open_watchlist_instrument(&item, &ctx);
                }
            }
        }

        if let Some(target) = grid_pick {
            dock.sleep();
            self.set_right_slot(
                target.map(|span| (PanelKind::OrderChains, span)),
                None,
                &ctx,
            );
            ctx.request_repaint();
            return;
        }

        if closed {
            dock.sleep();
            return;
        }

        if detach {
            self.detached_panels
                .push(super::DetachedPanel::OrderChains(Box::new(dock)));
            ctx.request_repaint();
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        } else {
            self.order_chains_panel = Some(dock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::paper::{PaperAccount, PaperInstrument, PaperPosition};
    use crate::model::watchlist::quote::WatchlistQuote;
    use crate::store::Store;

    #[test]
    fn option_position_without_option_mark_never_falls_back_to_underlying_stock_quote() {
        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let quotes = WatchlistQuoteBook::default();
        quotes.apply(HashMap::from([(
            InstrumentId::new(DataSource::Yahoo, "AAPL").key(),
            WatchlistQuote {
                last: Some(225.0),
                ..Default::default()
            },
        )]));
        let mut paper = PaperTradingSnapshot::default();
        paper
            .accounts
            .push(PaperAccount::new(1, "Paper Main", 1_760_000_000_000));
        let put = PaperInstrument::chart("AAPL260619P00200000", "AAPL 200P", DataSource::Ibkr);
        paper.positions.push(PaperPosition {
            account_id: 1,
            instrument: put,
            signed_quantity: -1.0,
            average_entry_price: 3.50,
            realized_gross_pnl: 0.0,
            commissions: 0.0,
            opened_at: 1_760_000_000_000,
            updated_at: 1_760_000_000_000,
        });

        let ctx = egui::Context::default();
        let mut feed = OrderChainsFeed::default();
        let snap = feed.build(
            &ctx,
            &store,
            Some((&paper, 1)),
            None,
            &quotes,
            1_760_100_000_000,
        );
        assert_eq!(snap.chains.len(), 1);
        let leg = &snap.chains[0].open_legs[0];
        assert!(
            !leg.mark_live,
            "missing option mark must not use underlying stock price"
        );
        assert!(
            (leg.mark_price - 3.50).abs() < 1e-6,
            "option mark must fall back to avg entry (3.50), not AAPL stock price (225.0): got {}",
            leg.mark_price
        );
        assert!((snap.chains[0].total_pnl).abs() < 1e-6);
    }

    #[test]
    fn privacy_mode_fails_closed_when_store_mutex_is_contended() {
        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let mut feed = OrderChainsFeed::default();
        assert!(!feed.privacy_mode(&store, None));
        let _held = store.lock().unwrap();
        assert!(
            feed.privacy_mode(&store, None),
            "contended store lock must fail closed to privacy_mode = true"
        );
    }
}
