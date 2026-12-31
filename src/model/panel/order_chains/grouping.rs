//! Pure chronological order-chain lineage grouping, roll detection, and strategy classification.

use super::{
    AssetType, ChainAction, ChainOrderEvent, ChainOrigin, ChainSnapshot, ChainStatus,
    ChainTransaction, DAY_MS, OpenLeg, OrderChain, RawExecution, RawPosition, StrategyKind,
    TradeSide,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Executions on the same `(origin, account, underlying)` within 2 seconds are grouped as legs
/// of one multi-leg order or roll event when they do not carry an explicit shared order id.
const COMBO_WINDOW_MS: i64 = 2_000;
const EPS: f64 = 1e-6;

/// Tracks open inventory for one contract inside an active chain.
#[derive(Clone, Debug)]
struct LegLot {
    instrument_key: String,
    display_symbol: String,
    asset: AssetType,
    multiplier: f64,
    signed_quantity: f64,
    avg_entry_price: f64,
    mark_override: Option<f64>,
    unrealized_override: Option<f64>,
}

impl LegLot {
    fn is_flat(&self) -> bool {
        self.signed_quantity.abs() < EPS
    }

    fn apply(&mut self, side: TradeSide, qty: f64, price: f64) -> ChainAction {
        let prev = self.signed_quantity;
        let delta = match side {
            TradeSide::Buy => qty,
            TradeSide::Sell => -qty,
        };
        let action = match side {
            TradeSide::Buy => {
                if prev < -EPS {
                    ChainAction::Btc
                } else {
                    ChainAction::Bto
                }
            }
            TradeSide::Sell => {
                if prev > EPS {
                    ChainAction::Stc
                } else {
                    ChainAction::Sto
                }
            }
        };
        let next = prev + delta;
        if prev.abs() < EPS {
            self.avg_entry_price = price;
        } else if prev.signum() == delta.signum() {
            // Adding to existing position: weighted average entry price.
            let prev_abs = prev.abs();
            let next_abs = next.abs();
            if next_abs > EPS {
                self.avg_entry_price = (self.avg_entry_price * prev_abs + price * qty) / next_abs;
            }
        } else if next.abs() < EPS {
            self.avg_entry_price = 0.0;
        } else if next.signum() != prev.signum() {
            // Flipped side: remaining portion opened at this fill's price.
            self.avg_entry_price = price;
        }
        // Else partial close: avg_entry_price stays unchanged.
        self.signed_quantity = if next.abs() < EPS { 0.0 } else { next };
        action
    }
}

struct ActiveChain {
    origin: ChainOrigin,
    account: String,
    underlying: String,
    seq: usize,
    opened_at_ms: i64,
    last_activity_ms: i64,
    net_cash_flow: f64,
    total_commissions: f64,
    gross_opening_notional: f64,
    opening_unit_qty: f64,
    primary_multiplier: f64,
    roll_count: usize,
    lots: BTreeMap<String, LegLot>,
    /// Snapshot of initial opening legs (used for strategy classification once a chain closes).
    initial_legs: Vec<(AssetType, f64)>,
    events: Vec<ChainOrderEvent>,
}

impl ActiveChain {
    fn new(
        origin: ChainOrigin,
        account: String,
        underlying: String,
        seq: usize,
        opened_at_ms: i64,
    ) -> Self {
        Self {
            origin,
            account,
            underlying,
            seq,
            opened_at_ms,
            last_activity_ms: opened_at_ms,
            net_cash_flow: 0.0,
            total_commissions: 0.0,
            gross_opening_notional: 0.0,
            opening_unit_qty: 0.0,
            primary_multiplier: 1.0,
            roll_count: 0,
            lots: BTreeMap::new(),
            initial_legs: Vec::new(),
            events: Vec::new(),
        }
    }

    fn apply_event(&mut self, batch: &[&RawExecution]) {
        let mut legs = Vec::with_capacity(batch.len());
        let mut event_cash = 0.0;
        let mut event_comm = 0.0;
        let mut event_ts = self.last_activity_ms;
        let mut has_option_open = false;
        let mut has_option_close = false;
        let mut event_min_qty: Option<f64> = None;
        let mut event_mult = self.primary_multiplier;

        for exec in batch {
            event_ts = event_ts.max(exec.timestamp_ms);
            let mult = if exec.multiplier > 0.0 {
                exec.multiplier
            } else {
                1.0
            };
            let lot = self
                .lots
                .entry(exec.instrument_key.clone())
                .or_insert_with(|| LegLot {
                    instrument_key: exec.instrument_key.clone(),
                    display_symbol: exec.display_symbol.clone(),
                    asset: exec.asset,
                    multiplier: mult,
                    signed_quantity: 0.0,
                    avg_entry_price: 0.0,
                    mark_override: None,
                    unrealized_override: None,
                });
            let action = lot.apply(exec.side, exec.quantity, exec.price);
            if exec.asset.is_option() {
                if action.is_opening() {
                    has_option_open = true;
                }
                if action.is_closing() {
                    has_option_close = true;
                }
                event_mult = mult;
            } else if self.primary_multiplier <= 1.0 {
                event_mult = mult;
            }

            let signed_cash = match exec.side {
                TradeSide::Sell => exec.quantity * exec.price * mult,
                TradeSide::Buy => -(exec.quantity * exec.price * mult),
            } - exec.commission;
            event_cash += signed_cash;
            event_comm += exec.commission;
            self.net_cash_flow += signed_cash;
            self.total_commissions += exec.commission;

            if action.is_opening() {
                self.gross_opening_notional += exec.quantity * exec.price * mult;
            }
            if exec.quantity > EPS {
                event_min_qty = Some(match event_min_qty {
                    Some(prev) => prev.min(exec.quantity),
                    None => exec.quantity,
                });
            }

            let dte_at_trade = dte_from_asset(exec.asset, exec.timestamp_ms);
            legs.push(ChainTransaction {
                id: exec.id.clone(),
                instrument_key: exec.instrument_key.clone(),
                display_symbol: exec.display_symbol.clone(),
                asset: exec.asset,
                action,
                quantity: exec.quantity,
                price: exec.price,
                multiplier: mult,
                commission: exec.commission,
                net_cash_flow: signed_cash,
                timestamp_ms: exec.timestamp_ms,
                dte_at_trade,
            });
        }

        // Remove flat lots after processing all simultaneous legs of the event.
        self.lots.retain(|_, lot| !lot.is_flat());
        self.last_activity_ms = event_ts;

        if self.events.is_empty() {
            self.primary_multiplier = event_mult;
            self.opening_unit_qty = event_min_qty.unwrap_or(1.0).max(EPS);
            self.initial_legs = self
                .lots
                .values()
                .map(|lot| (lot.asset, lot.signed_quantity))
                .collect();
        } else if event_mult > self.primary_multiplier {
            self.primary_multiplier = event_mult;
        }

        let is_roll = has_option_open && has_option_close;
        if is_roll {
            self.roll_count += 1;
        }

        let denom = event_min_qty.unwrap_or(1.0).max(EPS) * event_mult.max(EPS);
        let net_price = event_cash / denom;
        self.events.push(ChainOrderEvent {
            timestamp_ms: event_ts,
            is_roll,
            net_cash_flow: event_cash,
            net_price,
            total_commissions: event_comm,
            legs,
        });
    }

    fn is_flat(&self) -> bool {
        self.lots.is_empty()
    }

    fn attach_position(&mut self, pos: &RawPosition) {
        if !pos.signed_quantity.is_finite()
            || pos.signed_quantity.abs() < EPS
            || !pos.avg_price.is_finite()
            || pos.avg_price < 0.0
            || !pos.multiplier.is_finite()
            || pos.multiplier <= 0.0
        {
            return;
        }
        let mult = pos.multiplier;
        let clean_mark = pos.mark_price.filter(|p| p.is_finite() && *p >= 0.0);
        let clean_unrl = pos.unrealized_pnl.filter(|u| u.is_finite());
        if let Some(lot) = self.lots.get_mut(&pos.instrument_key) {
            lot.mark_override = clean_mark;
            lot.unrealized_override = clean_unrl;
            // Reconcile if broker position quantity drifted from partial history.
            if (lot.signed_quantity - pos.signed_quantity).abs() > EPS {
                let missing_qty = pos.signed_quantity - lot.signed_quantity;
                self.net_cash_flow -= missing_qty * pos.avg_price * mult;
                lot.signed_quantity = pos.signed_quantity;
                lot.avg_entry_price = pos.avg_price;
            }
        } else {
            // Position opened prior to recorded execution history: seed cash flow from avg_price
            // so `net_cash_flow + open_market_value == unrealized_pnl` holds exactly.
            self.net_cash_flow -= pos.signed_quantity * pos.avg_price * mult;
            self.gross_opening_notional += pos.signed_quantity.abs() * pos.avg_price * mult;
            if self.opening_unit_qty <= EPS {
                self.opening_unit_qty = pos.signed_quantity.abs().max(EPS);
                self.primary_multiplier = mult;
            }
            if pos.opened_at_ms > 0 && pos.opened_at_ms < self.opened_at_ms {
                self.opened_at_ms = pos.opened_at_ms;
            }
            self.lots.insert(
                pos.instrument_key.clone(),
                LegLot {
                    instrument_key: pos.instrument_key.clone(),
                    display_symbol: pos.display_symbol.clone(),
                    asset: pos.asset,
                    multiplier: mult,
                    signed_quantity: pos.signed_quantity,
                    avg_entry_price: pos.avg_price,
                    mark_override: clean_mark,
                    unrealized_override: clean_unrl,
                },
            );
            if self.initial_legs.is_empty() {
                self.initial_legs = self
                    .lots
                    .values()
                    .map(|lot| (lot.asset, lot.signed_quantity))
                    .collect();
            }
        }
    }

    fn finalize(self, marks: &HashMap<String, f64>, now_ms: i64, closed: bool) -> OrderChain {
        let mut open_legs = Vec::with_capacity(self.lots.len());
        let mut open_market_value = 0.0;
        let mut open_cost_basis_signed = 0.0;
        let mut unrealized_pnl = 0.0;

        for lot in self.lots.values() {
            let live_mark = lot
                .mark_override
                .or_else(|| marks.get(&lot.instrument_key).copied())
                .filter(|p| p.is_finite() && *p >= 0.0);
            let (mark_price, mark_live) = match live_mark {
                Some(p) => (p, true),
                None => (lot.avg_entry_price, false),
            };
            let mval = lot.signed_quantity * mark_price * lot.multiplier;
            let basis = lot.signed_quantity * lot.avg_entry_price * lot.multiplier;
            let leg_unrl = lot
                .unrealized_override
                .filter(|u| u.is_finite())
                .unwrap_or_else(|| (mark_price - lot.avg_entry_price) * lot.signed_quantity * lot.multiplier);

            open_market_value += mval;
            open_cost_basis_signed += basis;
            unrealized_pnl += leg_unrl;

            open_legs.push(OpenLeg {
                instrument_key: lot.instrument_key.clone(),
                display_symbol: lot.display_symbol.clone(),
                asset: lot.asset,
                multiplier: lot.multiplier,
                signed_quantity: lot.signed_quantity,
                avg_entry_price: lot.avg_entry_price,
                mark_price,
                mark_live,
                market_value: mval,
                unrealized_pnl: leg_unrl,
                dte: dte_from_asset(lot.asset, now_ms),
            });
        }

        // Exact accounting identity:
        // realized_pnl = net_cash_flow + open_cost_basis_signed
        // total_pnl    = realized_pnl + unrealized_pnl
        // (equals net_cash_flow + open_market_value when marks match unrealized_pnl)
        let realized_pnl = if closed {
            self.net_cash_flow
        } else {
            self.net_cash_flow + open_cost_basis_signed
        };
        let total_pnl = if closed {
            realized_pnl
        } else {
            realized_pnl + unrealized_pnl
        };

        let unit_denom =
            self.opening_unit_qty.max(EPS) * self.primary_multiplier.max(EPS);
        let avg_trade_price = self.net_cash_flow / unit_denom;
        let mark_price = if closed || open_legs.is_empty() {
            None
        } else {
            Some(open_market_value / unit_denom)
        };

        let cost_basis = if closed {
            self.gross_opening_notional.abs()
        } else {
            // Adjusted basis: net capital deployed including rolled credits/debits.
            (-self.net_cash_flow).abs().max(open_cost_basis_signed.abs())
        };

        let strategy_legs: Vec<(AssetType, f64)> = if !open_legs.is_empty() {
            open_legs
                .iter()
                .map(|l| (l.asset, l.signed_quantity))
                .collect()
        } else {
            self.initial_legs
        };
        let strategy = classify_strategy(&strategy_legs);

        let id = format!(
            "{:?}:{}:{}:{}",
            self.origin, self.account, self.underlying, self.seq
        );
        OrderChain {
            id,
            origin: self.origin,
            account: self.account,
            underlying: self.underlying,
            strategy,
            status: if closed || open_legs.is_empty() {
                ChainStatus::Closed
            } else {
                ChainStatus::Open
            },
            opened_at_ms: self.opened_at_ms,
            last_activity_ms: self.last_activity_ms,
            closed_at_ms: closed.then_some(self.last_activity_ms),
            total_pnl,
            realized_pnl,
            unrealized_pnl: if closed { 0.0 } else { unrealized_pnl },
            avg_trade_price,
            mark_price,
            cost_basis,
            total_commissions: self.total_commissions,
            roll_count: self.roll_count,
            open_legs,
            events: self.events,
        }
    }
}

/// Groups raw executions and open positions from Paper Trading and/or read-only IBKR into logical
/// [`OrderChain`]s, sorted with open chains first and newest activity at the top.
pub fn build_snapshot(
    executions: &[RawExecution],
    positions: &[RawPosition],
    marks: &HashMap<String, f64>,
    now_ms: i64,
    has_paper_source: bool,
    has_ibkr_source: bool,
) -> ChainSnapshot {
    // Partition by (origin, account, underlying).
    type GroupKey = (ChainOrigin, String, String);
    let mut exec_groups: BTreeMap<GroupKey, Vec<&RawExecution>> = BTreeMap::new();
    for exec in executions {
        if !exec.quantity.is_finite()
            || exec.quantity <= EPS
            || !exec.price.is_finite()
            || exec.price < 0.0
            || !exec.commission.is_finite()
            || !exec.multiplier.is_finite()
            || exec.multiplier <= 0.0
        {
            continue;
        }
        exec_groups
            .entry((exec.origin, exec.account.clone(), exec.underlying.clone()))
            .or_default()
            .push(exec);
    }

    let mut pos_groups: BTreeMap<GroupKey, Vec<&RawPosition>> = BTreeMap::new();
    for pos in positions {
        if !pos.signed_quantity.is_finite()
            || pos.signed_quantity.abs() < EPS
            || !pos.avg_price.is_finite()
            || pos.avg_price < 0.0
            || !pos.multiplier.is_finite()
            || pos.multiplier <= 0.0
        {
            continue;
        }
        pos_groups
            .entry((pos.origin, pos.account.clone(), pos.underlying.clone()))
            .or_default()
            .push(pos);
    }

    let all_keys: BTreeSet<GroupKey> = exec_groups
        .keys()
        .chain(pos_groups.keys())
        .cloned()
        .collect();

    let mut chains = Vec::new();

    for key in all_keys {
        let (origin, account, underlying) = key.clone();
        let mut group_execs = exec_groups.remove(&key).unwrap_or_default();
        group_execs.sort_by(|a, b| {
            a.timestamp_ms
                .cmp(&b.timestamp_ms)
                .then_with(|| a.id.cmp(&b.id))
        });

        // Batch simultaneous / same-order executions into logical order/roll events.
        let batches = batch_order_events(&group_execs);
        let mut seq = 0usize;
        let mut active: Option<ActiveChain> = None;

        for batch in batches {
            let ts = batch[0].timestamp_ms;
            let chain = active.get_or_insert_with(|| {
                seq += 1;
                ActiveChain::new(origin, account.clone(), underlying.clone(), seq, ts)
            });
            chain.apply_event(&batch);
            if chain.is_flat() {
                let done = active.take().unwrap();
                chains.push(done.finalize(marks, now_ms, true));
            }
        }

        // Attach any live open positions to the currently active chain (or start one if the
        // position predates our stored execution history).
        if let Some(group_positions) = pos_groups.remove(&key) {
            let opened = group_positions
                .iter()
                .map(|p| p.opened_at_ms)
                .filter(|&t| t > 0)
                .min()
                .unwrap_or(now_ms);
            let chain = active.get_or_insert_with(|| {
                seq += 1;
                ActiveChain::new(origin, account.clone(), underlying.clone(), seq, opened)
            });
            for pos in group_positions {
                chain.attach_position(pos);
            }
        }

        if let Some(open) = active {
            let is_closed = open.is_flat();
            chains.push(open.finalize(marks, now_ms, is_closed));
        }
    }

    // Open chains first, then newest activity first, deterministic tie-breaker by id.
    chains.sort_by(|a, b| {
        b.is_open()
            .cmp(&a.is_open())
            .then_with(|| b.last_activity_ms.cmp(&a.last_activity_ms))
            .then_with(|| a.id.cmp(&b.id))
    });

    ChainSnapshot {
        chains,
        has_paper_source,
        has_ibkr_source,
        generated_at_ms: now_ms,
    }
}

fn batch_order_events<'a>(execs: &[&'a RawExecution]) -> Vec<Vec<&'a RawExecution>> {
    let mut batches: Vec<Vec<&'a RawExecution>> = Vec::new();
    for &exec in execs {
        let same_batch = batches.last().is_some_and(|last| {
            let anchor = last[0];
            let key_match = anchor
                .order_group_key
                .as_deref()
                .zip(exec.order_group_key.as_deref())
                .is_some_and(|(a, b)| !a.is_empty() && a == b);
            let time_match = (exec.timestamp_ms - anchor.timestamp_ms).abs() <= COMBO_WINDOW_MS;
            key_match || time_match
        });
        if same_batch {
            batches.last_mut().unwrap().push(exec);
        } else {
            batches.push(vec![exec]);
        }
    }
    batches
}

fn dte_from_asset(asset: AssetType, ref_ms: i64) -> Option<i64> {
    let AssetType::Option {
        expiry_day: Some(exp_day),
        ..
    } = asset
    else {
        return None;
    };
    let today = ref_ms.div_euclid(DAY_MS);
    Some((exp_day - today).max(0))
}

/// Classifies a set of `(AssetType, signed_quantity)` legs into a recognizable strategy label.
pub fn classify_strategy(legs: &[(AssetType, f64)]) -> StrategyKind {
    let mut options = Vec::new();
    let mut stock_qty = 0.0;
    let mut future_qty = 0.0;
    let mut other_qty = 0.0;

    for &(asset, qty) in legs {
        if qty.abs() < EPS {
            continue;
        }
        match asset {
            AssetType::Option {
                expiry_day,
                strike,
                is_call,
            } => options.push((expiry_day, strike, is_call, qty)),
            AssetType::Stock => stock_qty += qty,
            AssetType::Future => future_qty += qty,
            AssetType::Crypto | AssetType::Forex | AssetType::Other => other_qty += qty,
        }
    }

    // Equity + Options combinations.
    if stock_qty.abs() > EPS && !options.is_empty() {
        let has_call = options.iter().any(|o| o.2);
        let has_put = options.iter().any(|o| !o.2);
        return match (has_call, has_put) {
            (true, true) => StrategyKind::Collar,
            (true, false) => StrategyKind::StockAndCalls,
            (false, true) => StrategyKind::StockAndPuts,
            (false, false) => StrategyKind::Custom,
        };
    }

    // Pure non-option positions.
    if options.is_empty() {
        if stock_qty > EPS {
            return StrategyKind::LongStock;
        }
        if stock_qty < -EPS {
            return StrategyKind::ShortStock;
        }
        if future_qty > EPS {
            return StrategyKind::LongFuture;
        }
        if future_qty < -EPS {
            return StrategyKind::ShortFuture;
        }
        if other_qty > EPS {
            return StrategyKind::Long;
        }
        if other_qty < -EPS {
            return StrategyKind::Short;
        }
        return StrategyKind::Custom;
    }

    // Pure option structures.
    match options.len() {
        1 => {
            let (_, _, is_call, qty) = options[0];
            match (is_call, qty > 0.0) {
                (true, true) => StrategyKind::LongCall,
                (true, false) => StrategyKind::ShortCall,
                (false, true) => StrategyKind::LongPut,
                (false, false) => StrategyKind::ShortPut,
            }
        }
        2 => {
            let (e0, s0, c0, q0) = options[0];
            let (e1, s1, c1, q1) = options[1];
            let same_expiry = e0 == e1;
            let same_strike = (s0 - s1).abs() < 1e-4;
            let same_right = c0 == c1;
            let same_dir = q0.signum() == q1.signum();

            if same_right && !same_dir {
                if same_expiry && !same_strike {
                    StrategyKind::Vertical
                } else if !same_expiry && same_strike {
                    StrategyKind::Calendar
                } else if !same_expiry && !same_strike {
                    StrategyKind::Diagonal
                } else {
                    StrategyKind::Custom
                }
            } else if !same_right && same_dir && same_expiry {
                if same_strike {
                    StrategyKind::Straddle
                } else {
                    StrategyKind::Strangle
                }
            } else {
                StrategyKind::Custom
            }
        }
        3 => {
            let same_right = options.iter().all(|o| o.2 == options[0].2);
            let same_expiry = options.iter().all(|o| o.0 == options[0].0);
            if same_right && same_expiry {
                StrategyKind::Butterfly
            } else {
                StrategyKind::Custom
            }
        }
        4 => {
            let calls: Vec<_> = options.iter().filter(|o| o.2).collect();
            let puts: Vec<_> = options.iter().filter(|o| !o.2).collect();
            let same_expiry = options.iter().all(|o| o.0 == options[0].0);
            if calls.len() == 2 && puts.len() == 2 && same_expiry {
                let short_call = calls.iter().find(|o| o.3 < 0.0);
                let short_put = puts.iter().find(|o| o.3 < 0.0);
                if let (Some(sc), Some(sp)) = (short_call, short_put)
                    && (sc.1 - sp.1).abs() < 1e-4
                {
                    return StrategyKind::IronButterfly;
                }
                return StrategyKind::IronCondor;
            }
            StrategyKind::Custom
        }
        _ => StrategyKind::Custom,
    }
}
