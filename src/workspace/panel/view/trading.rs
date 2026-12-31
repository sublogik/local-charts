//! Workspace grid panel adapters for the 4 strictly read-only Trading Desk panels:
//! `PanelKind::Positions`, `PanelKind::Orders`, `PanelKind::Trades`, and `PanelKind::Balances`.
//!
//! Architecture:
//! - Revision-keyed [`TradingDeskFeed`] caches the immutable [`TradingSnapshot`] across frames
//!   and only rebuilds when Paper revision, IBKR revision, stored trades revision, or quotes
//!   revision changes (zero per-frame full rebuilds!).
//! - Strictly read-only: reads Paper Trading snapshots and read-only `AccountHost` views/stored
//!   trades without ever invoking any order submission, cancellation, or account mutation.
//! - 100% Privacy Mode Fail-Closed Gate: masks ALL money figures, P&L, cash/margin balances,
//!   currency totals, and account numbers to `••••`, failing CLOSED (`true`) on `try_lock`
//!   contention!

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::host::account::AccountHost;
use crate::i18n::tr;
use crate::model::panel::sleep::Kept;
use crate::model::panel::trading::balances::{
    AccountBalances, BalanceMoney, CurrencyBalanceRow, MarginOutlook, compute_cushion_pct,
    normalize_cushion_pct,
};
use crate::model::panel::trading::orders::{
    OrderRoleKind, OrderRow, OrderSide, OrderStatusKind,
};
use crate::model::panel::trading::paper::{MarketQuoteMarks, project_paper};
use crate::model::panel::trading::positions::{PositionAssetKind, PositionRow};
use crate::model::panel::trading::protection::{ProtectionOrderInput, evaluate_protection};
use crate::model::panel::trading::trades::{TradeActionKind, TradeRow};
use crate::model::panel::trading::{
    AccountOption, DAY_MS, PRIVACY_MASK, TradingOrigin, TradingSnapshot, TradingStatus, finite,
    format_money_ccy, format_signed_money_ccy, normalize_underlying,
};
use crate::model::panel::{Panel, PanelKind};
use crate::model::paper::PaperTradingSnapshot;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::service::work_queue::{self, Pending};
use crate::store::SharedStore;
use crate::store::frame_cache::ChangeCached;
use crate::store::trade::{Period, TradeQuery};
use crate::trading::ibkr::balances::{
    Balances as IbkrBalances, Entry as IbkrEntry, Outlook as IbkrOutlook, Rates as IbkrRates,
};
use crate::trading::ibkr::contract::{AssetKind as IbkrAssetKind, Contract as IbkrContract};
use crate::trading::ibkr::event::Occasion as IbkrOccasion;
use crate::trading::ibkr::port::Interest;
use crate::trading::ibkr::snapshot::{
    LostReason, Order as IbkrOrder, Position as IbkrPosition, ReadOnlyReason, ResultsIn,
    State as IbkrState, Status as IbkrOrderStatus,
};
use crate::trading::ibkr::standing::Standing;
use crate::trading::ibkr::trade::{Origin as IbkrOrigin, Side as IbkrSide, Trade as IbkrTrade};
use crate::ui::panel::trading::balances::{BALANCES_FILTER_KEY, BalancesView};
use crate::ui::panel::trading::orders::{ORDERS_FILTER_KEY, OrdersView};
use crate::ui::panel::trading::positions::{POSITIONS_FILTER_KEY, PositionsView};
use crate::ui::panel::trading::trades::{TRADES_FILTER_KEY, TradesView};
use crate::ui::panel::trading::{TradingPanelContext, TradingPanelEvent};
use crate::workspace::order_chains::underlying_instrument;
use eframe::egui;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Which of the 4 read-only trading views this grid panel draws.
enum TradingViewKind {
    Positions(PositionsView),
    Orders(OrdersView),
    Trades(TradesView),
    Balances(BalancesView),
}

/// Shared revision-keyed feed assembling [`TradingSnapshot`] from Paper Trading + read-only IBKR.
#[derive(Default)]
pub(crate) struct TradingDeskFeed {
    stored_ibkr_trades: Vec<IbkrTrade>,
    loaded_trades_rev: Option<u64>,
    loading_trades: Option<(u64, Pending<Vec<IbkrTrade>>)>,
    privacy: ChangeCached<bool>,
    cache_key: Option<(Option<u64>, Option<(u64, u64)>, Option<u64>, u64)>,
    cached: Arc<TradingSnapshot>,
}

impl TradingDeskFeed {
    /// Fail-closed privacy mode check: returns `true` when `store.try_lock()` is contended,
    /// when `db.privacy_mode()` is ON, when IBKR `hides_amounts` is ON, or when Portfolio cards
    /// hide amounts.
    pub(crate) fn privacy_mode(
        &mut self,
        store: &SharedStore,
        account: Option<&AccountHost>,
        cards: Option<&crate::host::portfolio::card::PortfolioCardEnv>,
    ) -> bool {
        let store_hidden = store.try_lock().map_or(true, |db| {
            *self.privacy.get(db.change_stamp(), || db.privacy_mode())
        });
        let account_hidden = account.is_some_and(|host| host.view().choices.hides_amounts);
        let cards_hidden =
            cards.is_some_and(crate::host::portfolio::card::PortfolioCardEnv::hides_amounts);
        store_hidden || account_hidden || cards_hidden
    }

    /// Returns a cached immutable [`TradingSnapshot`], rebuilding ONLY when any underlying
    /// revision changes.
    pub(crate) fn build(
        &mut self,
        ctx: &egui::Context,
        store: &SharedStore,
        paper: Option<(&PaperTradingSnapshot, u64)>,
        account: Option<&AccountHost>,
        quotes: &WatchlistQuoteBook,
        now_ms: i64,
        load_trade_history: bool,
    ) -> Arc<TradingSnapshot> {
        if let Some((rev, pending)) = &mut self.loading_trades
            && let Some(trades) = pending.poll_or(Vec::new)
        {
            self.stored_ibkr_trades = trades;
            self.loaded_trades_rev = Some(*rev);
            self.loading_trades = None;
            self.cache_key = None;
        }

        let ibkr_rev = account.map(AccountHost::revision);
        if load_trade_history
            && let (Some(_), Some((_, trades_rev))) = (account, ibkr_rev)
            && self.loaded_trades_rev != Some(trades_rev)
            && self.loading_trades.is_none()
        {
            let store_arc = Arc::clone(store);
            let notify = Some(ctx.into());
            let job = work_queue::ACCOUNTS
                .start(notify, move || load_stored_ibkr_trades(&store_arc));
            self.loading_trades = Some((trades_rev, job));
        }

        let key = (
            paper.map(|(_, rev)| rev),
            ibkr_rev,
            self.loaded_trades_rev,
            quotes.revision(),
        );
        if self.cache_key == Some(key) {
            return Arc::clone(&self.cached);
        }

        let snap = Arc::new(assemble_snapshot(
            paper.map(|(s, _)| s),
            account,
            &self.stored_ibkr_trades,
            quotes,
            now_ms,
        ));
        self.cache_key = Some(key);
        self.cached = Arc::clone(&snap);
        snap
    }

    pub(crate) fn sleep(&mut self) {
        self.stored_ibkr_trades.clear();
        self.loaded_trades_rev = None;
        self.loading_trades = None;
        self.cache_key = None;
        self.cached = Arc::default();
    }
}

/// Unified `PanelView` backing `Positions`, `Orders`, `Trades`, and `Balances`.
pub(super) struct TradingGridPanel {
    panel_id: u64,
    view: TradingViewKind,
    feed: TradingDeskFeed,
    last_kept: Kept,
}

impl TradingGridPanel {
    pub(super) fn new(panel: &Panel) -> Option<Self> {
        let view = match panel.kind {
            PanelKind::Positions => TradingViewKind::Positions(PositionsView::with_filter(
                panel.setting(POSITIONS_FILTER_KEY).unwrap_or_default(),
            )),
            PanelKind::Orders => TradingViewKind::Orders(OrdersView::with_filter(
                panel.setting(ORDERS_FILTER_KEY).unwrap_or_default(),
            )),
            PanelKind::Trades => TradingViewKind::Trades(TradesView::with_filter(
                panel.setting(TRADES_FILTER_KEY).unwrap_or_default(),
            )),
            PanelKind::Balances => TradingViewKind::Balances(BalancesView::with_filter(
                panel.setting(BALANCES_FILTER_KEY).unwrap_or_default(),
            )),
            _ => return None,
        };
        Some(Self {
            panel_id: panel.id,
            view,
            feed: TradingDeskFeed::default(),
            last_kept: Kept::default(),
        })
    }

    fn ibkr_interest(&self, snap: &TradingSnapshot) -> Interest {
        match &self.view {
            TradingViewKind::Positions(_) => Interest {
                showing: true,
                orders: true,
                positions: Some(Vec::new()),
            },
            TradingViewKind::Orders(_) => Interest {
                showing: true,
                orders: true,
                positions: None,
            },
            TradingViewKind::Trades(_) | TradingViewKind::Balances(_) => {
                let _ = snap;
                Interest {
                    showing: true,
                    orders: false,
                    positions: None,
                }
            }
        }
    }

    fn capture_kept(&mut self, snap: &TradingSnapshot, privacy: bool, now: i64) {
        self.last_kept = match &self.view {
            TradingViewKind::Positions(_) => Kept {
                at_ms: now,
                columns: vec![
                    tr!("Symbol").to_owned(),
                    tr!("Unrealized").to_owned(),
                    tr!("Stop").to_owned(),
                ],
                rows: snap
                    .positions
                    .iter()
                    .take(8)
                    .map(|p| {
                        vec![
                            p.symbol.clone(),
                            format_signed_money_ccy(p.unrealized_pnl, &p.currency, privacy),
                            if privacy {
                                PRIVACY_MASK.to_owned()
                            } else {
                                p.protection.ratio_text()
                            },
                        ]
                    })
                    .collect(),
                ..Kept::default()
            },
            TradingViewKind::Orders(_) => Kept {
                at_ms: now,
                columns: vec![
                    tr!("Order").to_owned(),
                    tr!("Fill/Qty").to_owned(),
                    tr!("Status").to_owned(),
                ],
                rows: snap
                    .orders
                    .iter()
                    .take(8)
                    .map(|o| {
                        vec![
                            o.symbol.clone(),
                            o.filled_of_total_text(privacy),
                            o.status.label().to_owned(),
                        ]
                    })
                    .collect(),
                ..Kept::default()
            },
            TradingViewKind::Trades(_) => Kept {
                at_ms: now,
                columns: vec![
                    tr!("Symbol").to_owned(),
                    tr!("Action").to_owned(),
                    tr!("Realized").to_owned(),
                ],
                rows: snap
                    .trades
                    .iter()
                    .take(8)
                    .map(|t| {
                        vec![
                            t.symbol.clone(),
                            t.action.label().to_owned(),
                            format_signed_money_ccy(t.realized_pnl, &t.currency, privacy),
                        ]
                    })
                    .collect(),
                ..Kept::default()
            },
            TradingViewKind::Balances(_) => Kept {
                at_ms: now,
                columns: vec![tr!("Account").to_owned(), tr!("Net liquidation").to_owned()],
                rows: snap
                    .balances
                    .iter()
                    .take(4)
                    .map(|b| {
                        vec![
                            crate::model::panel::trading::mask_account(
                                &b.account_label,
                                b.origin,
                                privacy,
                            ),
                            b.net_liquidation.as_ref().map_or_else(
                                || {
                                    if privacy {
                                        PRIVACY_MASK.to_owned()
                                    } else {
                                        crate::model::panel::trading::MISSING.to_owned()
                                    }
                                },
                                |m| format_money_ccy(Some(m.amount), &m.currency, privacy),
                            ),
                        ]
                    })
                    .collect(),
                ..Kept::default()
            },
        };
    }
}

impl PanelView for TradingGridPanel {
    fn wants(&self) -> Wants {
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let now = now_ms();
        let load_history = matches!(self.view, TradingViewKind::Trades(_));
        let snap = self.feed.build(
            ui.ctx(),
            shots.store,
            shots.paper,
            shots.account,
            shots.quotes,
            now,
            load_history,
        );

        // Inform the read-only IBKR AccountHost that this grid panel is visible so its streams stay
        // current. Never sends or modifies any order.
        if let Some(account) = shots.account {
            account.show(self.panel_id ^ 0x5452_4447, self.ibkr_interest(&snap));
        }

        let privacy = self.feed.privacy_mode(shots.store, shots.account, shots.cards);
        let linked_symbol = shots.market.map(|m| m.source.display_symbol(&m.symbol));
        let tctx = TradingPanelContext {
            linked_symbol: linked_symbol.as_deref(),
            linked: shots.linked,
            privacy_mode: privacy,
            now_ms: now,
        };

        let events = match &mut self.view {
            TradingViewKind::Positions(v) => v.show(ui, &snap, &tctx),
            TradingViewKind::Orders(v) => v.show(ui, &snap, &tctx),
            TradingViewKind::Trades(v) => v.show(ui, &snap, &tctx),
            TradingViewKind::Balances(v) => v.show(ui, &snap, &tctx),
        };

        self.capture_kept(&snap, privacy, now);

        events
            .into_iter()
            .map(|ev| match ev {
                TradingPanelEvent::OpenSymbol(sym) => {
                    PanelAction::Open(underlying_instrument(&sym))
                }
                TradingPanelEvent::KeepSetting { key, value } => PanelAction::Keep { key, value },
            })
            .collect()
    }

    fn release(&mut self, _quotes: &WatchlistQuoteCoordinator) {}

    fn sleep(&mut self, _shots: &Snapshots<'_>) -> Kept {
        self.feed.sleep();
        std::mem::take(&mut self.last_kept)
    }

    fn wake(&mut self, _kept: Option<&Kept>) {}

    fn censor(&self, kept: &mut Kept, shots: &Snapshots<'_>) {
        // Fail closed on store lock contention: if privacy cannot be confirmed OFF, mask every
        // non-symbol numeric/account column in the sleeping snapshot.
        let hidden = shots.store.try_lock().map_or(true, |db| db.privacy_mode())
            || shots
                .account
                .is_some_and(|host| host.view().choices.hides_amounts)
            || shots
                .cards
                .is_some_and(crate::host::portfolio::card::PortfolioCardEnv::hides_amounts);
        if hidden {
            for row in &mut kept.rows {
                match self.view {
                    TradingViewKind::Balances(_) => {
                        for cell in row.iter_mut() {
                            *cell = PRIVACY_MASK.to_owned();
                        }
                    }
                    TradingViewKind::Positions(_) => {
                        if let Some(cell) = row.get_mut(1) {
                            *cell = PRIVACY_MASK.to_owned();
                        }
                        if let Some(cell) = row.get_mut(2) {
                            *cell = PRIVACY_MASK.to_owned();
                        }
                    }
                    TradingViewKind::Orders(_) => {
                        if let Some(cell) = row.get_mut(1) {
                            *cell = PRIVACY_MASK.to_owned();
                        }
                    }
                    TradingViewKind::Trades(_) => {
                        if let Some(cell) = row.get_mut(2) {
                            *cell = PRIVACY_MASK.to_owned();
                        }
                    }
                }
            }
        }
    }

    fn is_ready(&mut self, _shots: &Snapshots<'_>, _ctx: &egui::Context) -> bool {
        true
    }
}

/// Assembles a unified read-only [`TradingSnapshot`] from Paper Trading + IBKR `AccountHost`.
fn assemble_snapshot(
    paper: Option<&PaperTradingSnapshot>,
    account: Option<&AccountHost>,
    stored_ibkr_trades: &[IbkrTrade],
    quotes: &WatchlistQuoteBook,
    now_ms: i64,
) -> TradingSnapshot {
    let mut snap = TradingSnapshot {
        generated_at_ms: now_ms,
        ..TradingSnapshot::default()
    };

    // 1. Collect market marks for Paper instruments from WatchlistQuoteBook.
    if let Some(paper_snap) = paper
        && !paper_snap.accounts.is_empty()
    {
        snap.has_paper = true;
        let mut marks: MarketQuoteMarks = HashMap::new();
        for pos in &paper_snap.positions {
            let is_option = pos.instrument.source.option(&pos.instrument.symbol).is_some()
                || local_charts_market_core::market::option::parse(&pos.instrument.symbol).is_some();
            // Check exact `(source, symbol)` first so non-hardcoded venues (Coinbase, Bybit,
            // Kraken, Polygon, etc.) and option contracts resolve cleanly.
            let exact = lookup_exact_quote(quotes, pos.instrument.source, &pos.instrument.symbol);
            let sym = pos.instrument.written();
            let resolved = exact.or_else(|| (!is_option).then(|| lookup_quote(quotes, &sym)).flatten());
            if let Some((last, chg)) = resolved {
                marks.insert(pos.instrument.key.clone(), (last, chg));
                // Never write an option contract's mark under its underlying ticker.
                if !is_option {
                    marks.insert(normalize_underlying(&sym), (last, chg));
                }
            }
        }
        let proj = project_paper(paper_snap, &marks, now_ms);
        snap.accounts.extend(proj.accounts);
        snap.positions.extend(proj.positions);
        snap.orders.extend(proj.orders);
        snap.trades.extend(proj.trades);
        snap.balances.extend(proj.balances);
    }

    // 2. Merge read-only IBKR snapshot if connected or has stored data.
    if let Some(host) = account {
        let view = host.view();
        let ibkr = &view.snapshot;
        let has_any = !ibkr.accounts.is_empty()
            || !ibkr.positions.is_empty()
            || !ibkr.orders.is_empty()
            || !ibkr.fills.is_empty()
            || !stored_ibkr_trades.is_empty();

        if has_any {
            snap.has_ibkr = true;
            snap.ibkr_read_only = true;
            snap.ibkr_confirmed_ms = ibkr.confirmed_ms;
            snap.status = map_ibkr_status(view.state);

            // Accounts & Balances
            let mut rates_by_acct: HashMap<String, IbkrRates> = HashMap::new();
            for acct_id in &ibkr.accounts {
                let id_str = ibkr_account_id(acct_id.number());
                let is_live = view.standings.of(acct_id) == Some(Standing::Live);
                let figures = ibkr.figures.get(acct_id);
                let rates = figures.map(IbkrRates::of).unwrap_or_default();
                let base_ccy = rates.base.clone().unwrap_or_else(|| "USD".to_owned());
                rates_by_acct.insert(id_str.clone(), rates);

                snap.accounts.push(AccountOption {
                    id: id_str.clone(),
                    label: acct_id.number().to_owned(),
                    origin: TradingOrigin::Ibkr,
                    is_live,
                    base_currency: base_ccy.clone(),
                });

                if let Some(figs) = figures {
                    let ibkr_bal = IbkrBalances::of(figs);
                    snap.balances.push(project_ibkr_balances(
                        &id_str,
                        acct_id.number(),
                        is_live,
                        &ibkr_bal,
                        figs.heard_ms,
                        figs.results_ms,
                    ));
                }
            }

            // Orders + Protection Keeper inputs (resolve parent_id by perm_id OR order_id!)
            let order_index = IbkrOrderIdIndex::build(ibkr.orders.iter());
            let mut protection_inputs = Vec::new();
            for order in ibkr.orders.iter() {
                let row = project_ibkr_order(order, &order_index);
                if row.status.is_working() {
                    let kind_up = order.news.kind.to_ascii_uppercase();
                    let is_stop = matches!(
                        kind_up.as_str(),
                        "STP" | "STP LMT" | "STP-LMT" | "TRAIL" | "TRAIL LIMIT" | "TRAIL-LMT"
                    );
                    protection_inputs.push(ProtectionOrderInput {
                        origin: TradingOrigin::Ibkr,
                        account_id: row.account_id.clone(),
                        instrument_key: row.instrument_key.clone(),
                        side: row.side,
                        remaining_qty: row.remaining_qty(),
                        is_protective_stop: is_stop,
                        is_closing_exit: true,
                        outside_rth: order.news.outside_hours,
                        pending_cancel: order.news.status == IbkrOrderStatus::Cancelling,
                        oca_group: row.oca_group.clone(),
                    });
                }
                snap.orders.push(row);
            }

            // Positions with Protection Keeper
            for pos in ibkr.positions.iter() {
                if !pos.news.quantity.is_finite() || pos.news.quantity.abs() <= 1e-6 {
                    continue;
                }
                let acct_id = ibkr_account_id(pos.news.account.number());
                let rates = rates_by_acct.get(&acct_id);
                snap.positions
                    .push(project_ibkr_position(pos, rates, quotes, &protection_inputs));
            }

            // Trades (deduplicate live fills against persisted historical IBKR trades)
            let mut seen_bases: HashSet<(String, String)> = HashSet::new();
            for trade in stored_ibkr_trades {
                if trade.is_summary() {
                    continue;
                }
                seen_bases.insert((trade.account.number().to_owned(), trade.base.clone()));
                snap.trades.push(project_ibkr_trade(trade));
            }
            for fill in ibkr.fills.iter() {
                let standing = view
                    .standings
                    .of(&fill.news.account)
                    .unwrap_or(Standing::Paper);
                let trade = IbkrTrade::of(fill, standing);
                if trade.is_summary() {
                    continue;
                }
                if seen_bases.insert((trade.account.number().to_owned(), trade.base.clone())) {
                    snap.trades.push(project_ibkr_trade(&trade));
                }
            }
        }
    }

    snap
}

fn ibkr_account_id(number: &str) -> String {
    format!("ibkr:{number}")
}

fn ibkr_contract_key(contract: &IbkrContract) -> String {
    if contract.id.conid != 0 {
        format!("ibkr:conid:{}", contract.id.conid)
    } else if !contract.local_symbol.is_empty() {
        format!("ibkr:{}", contract.local_symbol.trim())
    } else {
        format!("ibkr:{}", contract.name())
    }
}

fn ibkr_underlying(contract: &IbkrContract) -> String {
    if !contract.symbol.is_empty() {
        contract.symbol.to_ascii_uppercase()
    } else {
        normalize_underlying(&contract.name())
    }
}

fn ibkr_asset_kind(kind: IbkrAssetKind) -> PositionAssetKind {
    match kind {
        IbkrAssetKind::Stock | IbkrAssetKind::Fund => PositionAssetKind::Stock,
        IbkrAssetKind::Option | IbkrAssetKind::FutureOption => PositionAssetKind::Option,
        IbkrAssetKind::Future => PositionAssetKind::Future,
        IbkrAssetKind::Crypto => PositionAssetKind::Crypto,
        IbkrAssetKind::Forex => PositionAssetKind::Forex,
        _ => PositionAssetKind::Other,
    }
}

pub(crate) fn project_ibkr_position(
    pos: &IbkrPosition,
    rates: Option<&IbkrRates>,
    quotes: &WatchlistQuoteBook,
    protection_inputs: &[ProtectionOrderInput],
) -> PositionRow {
    let contract = &pos.news.contract;
    let account_id = ibkr_account_id(pos.news.account.number());
    let key = ibkr_contract_key(contract);
    let underlying = ibkr_underlying(contract);
    let asset_kind = ibkr_asset_kind(contract.kind);
    let currency = if contract.id.currency.is_empty() {
        "USD".to_owned()
    } else {
        contract.id.currency.clone()
    };
    let base_currency = rates
        .and_then(|r| r.base.clone())
        .unwrap_or_else(|| currency.clone());
    let fx_rate = rates.and_then(|r| r.rate(&currency));
    let results = pos.results_now();

    // Respect `Position::results_in()` so IBKR figures already reported in Base currency are
    // normalized back to native (avoiding mislabeling CAD as USD or double-converting in Base
    // mode), and ambiguous currency results remain `None`.
    let results_to_native = match pos.results_in(Some(base_currency.as_str()), fx_rate) {
        Some(ResultsIn::Own) => Some(1.0),
        Some(ResultsIn::Base) => fx_rate.filter(|&r| r.is_finite() && r > 0.0).map(|r| 1.0 / r),
        None => None,
    };
    let norm = |opt: Option<f64>| {
        let factor = results_to_native?;
        finite(opt? * factor)
    };

    let (quote_last, quote_chg) = if !asset_kind.is_option() {
        lookup_quote(quotes, &underlying).unwrap_or((None, None))
    } else {
        (None, None)
    };
    let valued_price = norm(pos.price());
    let last_price = quote_last.or(valued_price);
    let exchange = if !contract.listing_exchange.is_empty() {
        contract.listing_exchange.clone()
    } else {
        contract.id.exchange.clone()
    };
    let is_canadian = matches!(
        exchange.to_ascii_uppercase().as_str(),
        "TSX" | "TSE" | "VENTURE" | "PURE" | "CSE" | "OMEGA"
    ) || currency.eq_ignore_ascii_case("CAD");

    let protection = evaluate_protection(
        TradingOrigin::Ibkr,
        &account_id,
        &key,
        pos.news.quantity,
        protection_inputs,
    );

    PositionRow {
        id: format!("ibkr-pos-{account_id}-{key}"),
        origin: TradingOrigin::Ibkr,
        account_id,
        account_label: pos.news.account.number().to_owned(),
        underlying,
        instrument_key: key,
        symbol: contract.name(),
        display_name: contract.name(),
        exchange,
        asset_kind,
        currency,
        base_currency,
        fx_rate_to_base: fx_rate,
        signed_qty: pos.news.quantity,
        multiplier: contract.multiplier(),
        avg_price: pos.average_price(),
        last_price,
        change_pct: quote_chg,
        daily_pnl: norm(results.and_then(|r| r.daily)),
        unrealized_pnl: norm(results.and_then(|r| r.unrealized)),
        unrealized_pct: pos.unrealized_percent().and_then(finite),
        // Never fake $0 when IBKR sends unset Realized P&L!
        realized_pnl: norm(results.and_then(|r| r.realized)),
        market_value: norm(results.and_then(|r| r.value)),
        cost_basis: finite(pos.cost_basis()),
        is_delayed: false,
        is_canadian,
        protection,
    }
}

/// Maps both IBKR `perm_id` and `(account, client_id, order_id)` to projected [`OrderRow::id`] so
/// bracket children linked by `parent_id` (an `order_id`) or `parent_perm_id` both attach cleanly
/// to their parent order.
#[derive(Default)]
pub(crate) struct IbkrOrderIdIndex {
    by_perm: HashMap<i64, String>,
    by_client_order: HashMap<(String, i32, i32), String>,
    by_acct_order: HashMap<(String, i32), String>,
}

impl IbkrOrderIdIndex {
    pub(crate) fn build<'a>(orders: impl IntoIterator<Item = &'a IbkrOrder>) -> Self {
        let mut idx = Self::default();
        for order in orders {
            let n = &order.news;
            let row_id = ibkr_order_row_id(n.perm_id, n.client_id, n.order_id);
            if n.perm_id != 0 {
                idx.by_perm.insert(n.perm_id, row_id.clone());
            }
            if n.order_id != 0 {
                let acct = n.account.number().to_owned();
                idx.by_client_order
                    .insert((acct.clone(), n.client_id, n.order_id), row_id.clone());
                idx.by_acct_order.insert((acct, n.order_id), row_id);
            }
        }
        idx
    }

    fn resolve_parent(&self, account: &str, client_id: i32, parent: i64) -> Option<String> {
        if parent == 0 {
            return None;
        }
        if let Some(id) = self.by_perm.get(&parent) {
            return Some(id.clone());
        }
        if let Ok(order_id) = i32::try_from(parent) {
            if let Some(id) = self
                .by_client_order
                .get(&(account.to_owned(), client_id, order_id))
            {
                return Some(id.clone());
            }
            if let Some(id) = self.by_acct_order.get(&(account.to_owned(), order_id)) {
                return Some(id.clone());
            }
        }
        Some(format!("ibkr-perm-{parent}"))
    }
}

fn ibkr_order_row_id(perm_id: i64, client_id: i32, order_id: i32) -> String {
    if perm_id != 0 {
        format!("ibkr-perm-{perm_id}")
    } else {
        format!("ibkr-ord-{client_id}-{order_id}")
    }
}

pub(crate) fn project_ibkr_order(order: &IbkrOrder, index: &IbkrOrderIdIndex) -> OrderRow {
    let n = &order.news;
    let account_id = ibkr_account_id(n.account.number());
    let key = ibkr_contract_key(&n.contract);
    let side = match n.side.unwrap_or(IbkrSide::Buy) {
        IbkrSide::Buy => OrderSide::Buy,
        IbkrSide::Sell => OrderSide::Sell,
    };
    let is_external_ro = order.origin != IbkrOrigin::LocalCharts;
    let status = match n.status {
        IbkrOrderStatus::Working | IbkrOrderStatus::Held | IbkrOrderStatus::Sending => {
            if order.filled > 1e-9 && order.filled + 1e-9 < n.quantity {
                OrderStatusKind::PartlyFilled
            } else if is_external_ro {
                OrderStatusKind::ExternalRo
            } else {
                OrderStatusKind::Working
            }
        }
        IbkrOrderStatus::Cancelling => OrderStatusKind::PendingCancel,
        IbkrOrderStatus::Cancelled => OrderStatusKind::Cancelled,
        IbkrOrderStatus::Filled => OrderStatusKind::Filled,
        IbkrOrderStatus::Inactive => {
            if n.reason.is_empty() {
                OrderStatusKind::Inactive
            } else {
                OrderStatusKind::Rejected
            }
        }
        IbkrOrderStatus::Unknown => OrderStatusKind::ExternalRo,
    };

    let kind_up = n.kind.to_ascii_uppercase();
    let (role, role_badge) = if n.parent != 0 {
        if matches!(
            kind_up.as_str(),
            "STP" | "STP LMT" | "STP-LMT" | "TRAIL" | "TRAIL LIMIT"
        ) {
            (OrderRoleKind::StopLoss, "SL".to_owned())
        } else {
            (OrderRoleKind::TakeProfit, "TP".to_owned())
        }
    } else if !n.oca_group.is_empty() {
        if matches!(kind_up.as_str(), "STP" | "STP LMT" | "STP-LMT") {
            (OrderRoleKind::StopLoss, "SL".to_owned())
        } else {
            (OrderRoleKind::TakeProfit, "TP".to_owned())
        }
    } else {
        (OrderRoleKind::Standalone, String::new())
    };

    let source_tag = match order.origin {
        IbkrOrigin::Ibkr => Some("IBKR".to_owned()),
        IbkrOrigin::Program(id) => Some(format!("API #{id}")),
        IbkrOrigin::Unknown => Some("IBKR RO".to_owned()),
        IbkrOrigin::LocalCharts => None,
    };

    let id = ibkr_order_row_id(n.perm_id, n.client_id, n.order_id);
    let parent_id = index.resolve_parent(n.account.number(), n.client_id, n.parent);
    let oca_group = (!n.oca_group.trim().is_empty()).then(|| n.oca_group.clone());

    OrderRow {
        id,
        origin: TradingOrigin::Ibkr,
        account_id,
        account_label: n.account.number().to_owned(),
        underlying: ibkr_underlying(&n.contract),
        instrument_key: key,
        symbol: n.contract.name(),
        display_name: n.contract.name(),
        side,
        role,
        role_badge,
        order_type: if n.kind.is_empty() { "LMT".to_owned() } else { n.kind.clone() },
        filled_qty: order.filled,
        total_qty: n.quantity,
        limit_price: n.limit.and_then(finite),
        stop_price: n.stop.and_then(finite),
        avg_fill_price: n.average_fill.and_then(finite),
        tif: n.tif.clone(),
        outside_rth: n.outside_hours,
        status,
        is_external_ro,
        source_tag,
        timestamp_ms: n.completed_ms.unwrap_or(order.heard_ms),
        parent_id,
        oca_group,
        currency: n.contract.id.currency.clone(),
        reason: (!n.reason.is_empty()).then(|| n.reason.clone()),
    }
}

fn project_ibkr_trade(trade: &IbkrTrade) -> TradeRow {
    let action = match trade.occasion {
        IbkrOccasion::Expired => TradeActionKind::Expired,
        IbkrOccasion::Assigned => TradeActionKind::Assigned,
        IbkrOccasion::Exercised => TradeActionKind::Exercised,
        IbkrOccasion::DividendReinvested => TradeActionKind::DividendReinvested,
        IbkrOccasion::Trade => match trade.side {
            IbkrSide::Buy => TradeActionKind::Bought,
            IbkrSide::Sell => TradeActionKind::Sold,
        },
    };
    TradeRow {
        id: format!("ibkr-{}-{}", trade.account.number(), trade.base),
        origin: TradingOrigin::Ibkr,
        account_id: ibkr_account_id(trade.account.number()),
        account_label: trade.account.number().to_owned(),
        underlying: ibkr_underlying(&trade.contract),
        instrument_key: ibkr_contract_key(&trade.contract),
        symbol: trade.contract.name(),
        display_name: trade.contract.name(),
        action,
        qty: trade.quantity,
        price: trade.price,
        currency: if trade.contract.id.currency.is_empty() {
            "USD".to_owned()
        } else {
            trade.contract.id.currency.clone()
        },
        exchange: trade.venue.clone(),
        order_type: trade.order_kind.clone(),
        sec_type: trade.contract.kind.code().to_owned(),
        commission: trade.commission.and_then(finite).map(|c| -c),
        // Preserve None for unset/opening realized P&L — never fake $0!
        realized_pnl: trade.realized.and_then(finite),
        timestamp_ms: trade.time_ms,
        day_key: trade.time_ms.div_euclid(DAY_MS),
        combo_group: (trade.perm_id != 0).then(|| format!("perm-{}", trade.perm_id)),
        is_combo_summary: trade.is_summary(),
    }
}

fn project_ibkr_balances(
    account_id: &str,
    account_label: &str,
    is_live: bool,
    bal: &IbkrBalances,
    updated_ms: Option<i64>,
    pnl_updated_ms: Option<i64>,
) -> AccountBalances {
    let conv = |m: Option<&crate::trading::ibkr::balances::Money>| {
        m.and_then(|x| BalanceMoney::new(x.amount, &x.currency))
    };
    let outlook = |o: &IbkrOutlook| MarginOutlook {
        current: conv(o.now.as_ref()),
        look_ahead: conv(o.look_ahead.as_ref()),
        no_discounts: conv(o.full.as_ref()),
        post_expiry: conv(o.after_expiry.as_ref()),
    };

    let net_liq = conv(bal.entry(IbkrEntry::NetLiquidation));
    let excess = outlook(&bal.excess_liquidity);
    let cushion_pct = normalize_cushion_pct(bal.cushion).or_else(|| {
        compute_cushion_pct(
            excess.current.as_ref().map(|m| m.amount),
            net_liq.as_ref().map(|m| m.amount),
        )
    });

    AccountBalances {
        account_id: account_id.to_owned(),
        account_label: account_label.to_owned(),
        origin: TradingOrigin::Ibkr,
        is_live,
        base_currency: bal
            .base_currency
            .clone()
            .unwrap_or_else(|| "USD".to_owned()),
        updated_ms,
        pnl_updated_ms,
        resetting: bal.resetting,
        net_liquidation: net_liq,
        net_liq_uncertainty: conv(bal.entry(IbkrEntry::NetLiquidationUncertainty)),
        equity_with_loan: conv(bal.entry(IbkrEntry::EquityWithLoan)),
        gross_position_value: conv(bal.entry(IbkrEntry::GrossPositionValue)),
        total_cash: conv(bal.entry(IbkrEntry::TotalCash)),
        settled_cash: conv(bal.entry(IbkrEntry::SettledCash)),
        unsettled_cash: conv(bal.entry(IbkrEntry::UnsettledCash)),
        month_interest: conv(bal.entry(IbkrEntry::MonthInterest)),
        accrued_dividends: conv(bal.entry(IbkrEntry::AccruedDividends)),
        pending_card_charges: conv(bal.entry(IbkrEntry::PendingCardCharges)),
        initial_margin: outlook(&bal.initial_margin),
        maintenance_margin: outlook(&bal.maintenance_margin),
        look_ahead_next_change_ms: bal.next_change_ms,
        available_funds: outlook(&bal.available_funds),
        excess_liquidity: excess,
        buying_power: conv(bal.buying_power.as_ref()),
        margin_cushion_pct: cushion_pct,
        currencies: bal
            .currencies
            .iter()
            .map(|c| CurrencyBalanceRow {
                currency: c.currency.clone(),
                total_cash: c.total_cash.and_then(finite),
                settled_cash: None,
                fx_cash: c.fx_cash.and_then(finite),
                interest: c.interest.and_then(finite),
                stock: c.stock.and_then(finite),
                options: c.options.and_then(finite),
                futures: c.futures.and_then(finite),
                future_options: c.future_options.and_then(finite),
                net_liquidation: c.net_liquidation.and_then(finite),
                unrealized_pnl: c.unrealized.and_then(finite),
                realized_pnl: c.realized.and_then(finite),
                fx_rate: c.exchange_rate.and_then(finite),
            })
            .collect(),
    }
}

fn map_ibkr_status(state: IbkrState) -> TradingStatus {
    match state {
        IbkrState::Off | IbkrState::Ready => TradingStatus::Ready,
        IbkrState::Connecting | IbkrState::Confirming => TradingStatus::Loading,
        IbkrState::ReadOnly(reason) => TradingStatus::ReadOnly(
            match reason {
                ReadOnlyReason::ReadOnlyApi => {
                    tr!("Read-only API is enabled in TWS / IB Gateway.")
                }
                ReadOnlyReason::ResendsOrders => {
                    tr!("Read-only: Gateway auto-resubmit is enabled.")
                }
                ReadOnlyReason::SettingsUnknown => {
                    tr!("Read-only: Gateway settings unconfirmed.")
                }
                ReadOnlyReason::OrdersRefused => {
                    tr!("Read-only: Gateway did not share open orders.")
                }
                ReadOnlyReason::UnconfirmedAccount => {
                    tr!("Read-only: confirm whether IBKR account is live or paper in Settings.")
                }
                ReadOnlyReason::Gap => {
                    tr!("Read-only: account changed while disconnected.")
                }
            }
            .to_owned(),
        ),
        IbkrState::Lost(reason) => TradingStatus::Lost(
            match reason {
                LostReason::NotRunning => tr!("IBKR connection lost — Gateway / TWS is not running."),
                LostReason::NotAllowed => tr!("IBKR connection refused by Gateway / TWS."),
                LostReason::LinkDown => tr!("IBKR Gateway lost its connection to Interactive Brokers."),
                LostReason::IdTaken => tr!("IBKR client ID is already in use by another instance."),
                LostReason::Broken => tr!("IBKR stream interrupted — showing last confirmed snapshot."),
                LostReason::Silent => tr!("IBKR Gateway stopped responding."),
                LostReason::Moved => tr!("IBKR Gateway moved to another port."),
                LostReason::NoAccounts => tr!("IBKR Gateway reported no accounts."),
            }
            .to_owned(),
        ),
    }
}

fn lookup_exact_quote(
    quotes: &WatchlistQuoteBook,
    source: DataSource,
    symbol: &str,
) -> Option<(Option<f64>, Option<f64>)> {
    let q = quotes.get(&InstrumentId::new(source, symbol))?;
    let last = q.last.filter(|p| p.is_finite() && *p > 0.0)?;
    Some((Some(last), q.change_percent.and_then(finite)))
}

fn lookup_quote(quotes: &WatchlistQuoteBook, symbol: &str) -> Option<(Option<f64>, Option<f64>)> {
    for source in [
        DataSource::Ibkr,
        DataSource::Yahoo,
        DataSource::Alpaca,
        DataSource::Binance,
    ] {
        if let Some(found) = lookup_exact_quote(quotes, source, symbol) {
            return Some(found);
        }
    }
    None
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
        let Ok(index) = db.trade_index(&query, |ms| ms.div_euclid(DAY_MS)) else {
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
