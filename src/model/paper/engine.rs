//! Paper-trading execution engine: the order/fill/position state machine over
//! `PaperTradingSnapshot`. Ported from `PaperTradingEngine.swift`. Quotes arrive
//! via `process`; the engine itself never touches the network.

use crate::i18n::tr;
use std::collections::HashSet;

use crate::clock::now_ms;
use crate::model::paper::{
    PaperAccount, PaperAccountMetrics, PaperAccountSettings, PaperClosedTrade,
    PaperCommissionConfiguration, PaperCurrency, PaperFill, PaperFillPriceSource, PaperInstrument,
    PaperJournalEntry, PaperNote, PaperOrder, PaperOrderChanges, PaperOrderEvent,
    PaperOrderEventKind, PaperOrderRequest, PaperOrderRole, PaperOrderSide, PaperOrderStatus,
    PaperOrderType, PaperPosition, PaperPositionSide, PaperQuote, PaperTimeInForce,
    PaperTradingError, PaperTradingSnapshot,
};

pub struct PaperTradingEngine {
    snapshot: PaperTradingSnapshot,
    next_id: u64,
    quote_max_age_ms: i64,
}

/// What a price does to a working order, when it does something.
struct Reaction {
    /// Its stop is reached, which activates its limit.
    triggers: bool,
    /// Where it fills, before slippage.
    fill: Option<(f64, PaperFillPriceSource)>,
}

/// How old a price may be and still fill an order.
pub const QUOTE_MAX_AGE_MS: i64 = 30_000;

impl PaperTradingEngine {
    pub fn new(snapshot: PaperTradingSnapshot) -> Self {
        let next_id = snapshot
            .accounts
            .iter()
            .map(|account| account.id)
            .chain(snapshot.orders.iter().map(|order| order.id))
            .chain(snapshot.fills.iter().map(|fill| fill.id))
            .chain(snapshot.order_events.iter().map(|event| event.id))
            .chain(snapshot.closed_trades.iter().map(|trade| trade.id))
            .chain(snapshot.journal.iter().map(|entry| entry.id))
            // Ids at or above the legacy limit belong to records that arrived from another Mac.
            .filter(|id| *id < crate::model::ids::LEGACY_LIMIT)
            .max()
            .map_or(1, |max| max + 1);
        Self {
            snapshot,
            next_id,
            quote_max_age_ms: QUOTE_MAX_AGE_MS,
        }
    }

    pub fn snapshot(&self) -> &PaperTradingSnapshot {
        &self.snapshot
    }

    #[cfg(test)]
    pub fn into_snapshot(self) -> PaperTradingSnapshot {
        self.snapshot
    }

    // MARK: Accounts

    pub fn create_account(
        &mut self,
        name: &str,
        currency: PaperCurrency,
        initial_balance: f64,
        settings: PaperAccountSettings,
    ) -> Result<u64, PaperTradingError> {
        if initial_balance <= 0.0 {
            return Err(PaperTradingError::InvalidQuantity(
                "Initial balance must be greater than zero.".to_owned(),
            ));
        }
        let id = self.mint();
        let account = PaperAccount {
            id,
            name: if name.is_empty() {
                "Paper Trading".to_owned()
            } else {
                name.to_owned()
            },
            base_currency: currency,
            initial_balance,
            cash_balance: initial_balance,
            realized_pnl: 0.0,
            settings,
            created_at: now_ms(),
        };
        self.snapshot.accounts.push(account);
        self.snapshot.selected_account_id = Some(id);
        self.journal(
            id,
            format!("PAPER account created with {initial_balance} {currency:?}"),
            PaperNote::AccountCreated {
                balance: initial_balance,
                currency,
            },
        );
        Ok(id)
    }

    pub fn select_account(&mut self, id: u64) -> Result<(), PaperTradingError> {
        if !self
            .snapshot
            .accounts
            .iter()
            .any(|account| account.id == id)
        {
            return Err(PaperTradingError::AccountNotFound);
        }
        self.snapshot.selected_account_id = Some(id);
        Ok(())
    }

    pub fn reset_account(
        &mut self,
        id: u64,
        currency: PaperCurrency,
        initial_balance: f64,
        settings: PaperAccountSettings,
    ) -> Result<(), PaperTradingError> {
        let index = self
            .account_index(id)
            .ok_or(PaperTradingError::AccountNotFound)?;
        if initial_balance <= 0.0 {
            return Err(PaperTradingError::InvalidQuantity(
                "Initial balance must be greater than zero.".to_owned(),
            ));
        }
        let name = self.snapshot.accounts[index].name.clone();
        self.snapshot.accounts[index] = PaperAccount {
            id,
            name,
            base_currency: currency,
            initial_balance,
            cash_balance: initial_balance,
            realized_pnl: 0.0,
            settings,
            created_at: now_ms(),
        };
        self.snapshot.orders.retain(|order| order.account_id != id);
        self.snapshot.fills.retain(|fill| fill.account_id != id);
        self.snapshot
            .positions
            .retain(|position| position.account_id != id);
        self.snapshot
            .order_events
            .retain(|event| event.account_id != id);
        self.snapshot
            .closed_trades
            .retain(|trade| trade.account_id != id);
        self.snapshot.journal.retain(|entry| entry.account_id != id);
        self.journal(
            id,
            format!("PAPER account reset to {initial_balance} {currency:?}"),
            PaperNote::AccountReset {
                balance: initial_balance,
                currency,
            },
        );
        Ok(())
    }

    pub fn delete_account(&mut self, id: u64) -> Result<(), PaperTradingError> {
        if !self
            .snapshot
            .accounts
            .iter()
            .any(|account| account.id == id)
        {
            return Err(PaperTradingError::AccountNotFound);
        }
        self.snapshot.accounts.retain(|account| account.id != id);
        self.snapshot.orders.retain(|order| order.account_id != id);
        self.snapshot.fills.retain(|fill| fill.account_id != id);
        self.snapshot
            .positions
            .retain(|position| position.account_id != id);
        self.snapshot
            .order_events
            .retain(|event| event.account_id != id);
        self.snapshot
            .closed_trades
            .retain(|trade| trade.account_id != id);
        self.snapshot.journal.retain(|entry| entry.account_id != id);
        if self.snapshot.selected_account_id == Some(id) {
            self.snapshot.selected_account_id =
                self.snapshot.accounts.first().map(|account| account.id);
        }
        Ok(())
    }

    // MARK: Orders

    pub fn submit(&mut self, mut request: PaperOrderRequest) -> Result<u64, PaperTradingError> {
        let account = self.account(request.account_id)?;
        self.prepare_future(&mut request)?;
        self.validate(&request, &account)?;
        let timestamp = now_ms();
        let id = self.mint();
        let mut order = PaperOrder {
            id,
            account_id: request.account_id,
            instrument: request.instrument.clone(),
            side: request.side,
            kind: request.kind,
            original_quantity: request.quantity,
            filled_quantity: 0.0,
            average_fill_price: None,
            limit_price: request.limit_price,
            stop_price: request.stop_price,
            time_in_force: request.time_in_force,
            status: PaperOrderStatus::PendingSubmission,
            role: PaperOrderRole::Entry,
            take_profit: request.take_profit,
            stop_loss: request.stop_loss,
            parent_order_id: None,
            oco_group_id: None,
            stop_triggered: false,
            reserved_margin: 0.0,
            rejection_reason: None,
            created_at: timestamp,
            updated_at: timestamp,
        };
        self.snapshot.orders.push(order.clone());
        self.event(
            order.clone(),
            PaperOrderEventKind::Placed,
            format!(
                "{} {} {} {:?} order submitted",
                side_label(request.side),
                request.quantity,
                request.instrument.written(),
                request.kind
            ),
            PaperNote::OrderSubmitted {
                side: request.side,
                quantity: request.quantity,
                symbol: request.instrument.written(),
                kind: request.kind,
            },
        );

        match self.try_accept(&mut order, &account, timestamp) {
            Ok(()) => Ok(id),
            Err(error) => {
                order.status = PaperOrderStatus::Rejected;
                order.rejection_reason = Some(error.message());
                order.updated_at = timestamp;
                self.replace(order.clone());
                self.event(
                    order,
                    PaperOrderEventKind::Rejected,
                    error.message(),
                    PaperNote::Rejected {
                        error: error.clone(),
                    },
                );
                Err(error)
            }
        }
    }

    /// Never combine old one-per-point broker positions with new contracts of
    /// a different size. An existing position can still be reduced at market
    /// on the original terms. A new resting order could outlive that position.
    fn prepare_future(&self, request: &mut PaperOrderRequest) -> Result<(), PaperTradingError> {
        let instrument = &request.instrument;
        if !instrument.is_broker_future() {
            return Ok(());
        }
        let Some(saved) = self.snapshot.legacy_future(request.account_id, instrument) else {
            return if instrument.point_value_is_current() && !instrument.is_legacy_future() {
                Ok(())
            } else {
                Err(PaperTradingError::UnsupportedSymbol)
            };
        };
        let closes = self.snapshot.positions.iter().any(|p| {
            p.account_id == request.account_id
                && p.instrument.key == saved.key
                && p.instrument.is_legacy_future()
                && request.side.is_buy() == (p.signed_quantity < 0.0)
                && request.quantity <= p.quantity()
        });
        if !closes
            || request.kind != PaperOrderType::Market
            || request.take_profit.is_some()
            || request.stop_loss.is_some()
        {
            return Err(PaperTradingError::InvalidQuantity(
                PaperInstrument::legacy_future_notice().to_owned(),
            ));
        }
        let quote = self
            .snapshot
            .quotes
            .get(&saved.key)
            .ok_or(PaperTradingError::NoMarketData)?;
        if !quote.is_market_open || now_ms().saturating_sub(quote.timestamp) > self.quote_max_age_ms
        {
            return Err(PaperTradingError::StaleMarketData);
        }
        request.instrument = saved.clone();
        Ok(())
    }

    fn try_accept(
        &mut self,
        order: &mut PaperOrder,
        account: &PaperAccount,
        timestamp: i64,
    ) -> Result<(), PaperTradingError> {
        let (margin, needed) = self.funds_needed(order, account)?;
        let available = self.available_excluding(account.id, order.id);
        if needed > available {
            return Err(PaperTradingError::InsufficientFunds {
                required: needed,
                available,
            });
        }
        order.reserved_margin = margin;
        order.status = PaperOrderStatus::Working;
        order.updated_at = timestamp;
        self.replace(order.clone());
        self.event(
            order.clone(),
            PaperOrderEventKind::Accepted,
            "PAPER order accepted".to_owned(),
            PaperNote::OrderAccepted,
        );
        self.evaluate(order.id)
    }

    pub fn cancel(&mut self, order_id: u64) -> Result<(), PaperTradingError> {
        let Some(mut order) = self
            .snapshot
            .orders
            .iter()
            .find(|order| order.id == order_id)
            .cloned()
        else {
            return Err(PaperTradingError::OrderNotFound);
        };
        if !order.status.is_working() {
            return Err(PaperTradingError::InvalidTransition);
        }
        order.status = PaperOrderStatus::PendingCancel;
        order.updated_at = now_ms();
        self.replace(order.clone());
        order.status = PaperOrderStatus::Canceled;
        order.reserved_margin = 0.0;
        self.replace(order.clone());
        self.event(
            order,
            PaperOrderEventKind::Canceled,
            "PAPER order canceled".to_owned(),
            PaperNote::OrderCanceled,
        );
        Ok(())
    }

    pub fn modify(
        &mut self,
        order_id: u64,
        changes: PaperOrderChanges,
    ) -> Result<(), PaperTradingError> {
        let moved = changes.limit_price.or(changes.stop_price).is_some();
        let order = self.prepare_change(order_id, changes)?;
        if moved {
            self.check_order_protection(&order)?;
        }
        self.commit_changes([order])
    }

    /// Validate the full set first. A price out of bounds must leave every leg untouched.
    pub fn move_order(
        &mut self,
        order_id: u64,
        price: f64,
        together: bool,
    ) -> Result<(), PaperTradingError> {
        let anchor = self
            .snapshot
            .orders
            .iter()
            .find(|order| order.id == order_id)
            .ok_or(PaperTradingError::OrderNotFound)?;
        let from = anchor
            .marker_price()
            .ok_or(PaperTradingError::InvalidTransition)?;
        let delta = price - from;
        let mut staged = vec![self.moved_order(anchor, price, together)?];
        if together {
            for linked in self
                .snapshot
                .orders
                .iter()
                .filter(|order| anchor.linked_exit(order))
            {
                staged.push(self.shifted_order(linked, delta)?);
            }
        }
        self.commit_changes(staged)
    }

    /// A filled position has a fixed cost basis. Only its working exit orders can move.
    pub fn shift_exits(
        &mut self,
        account_id: u64,
        key: &str,
        delta: f64,
    ) -> Result<(), PaperTradingError> {
        let staged = self
            .snapshot
            .orders
            .iter()
            .filter(|order| order.protects(account_id, key))
            .map(|order| self.shifted_order(order, delta))
            .collect::<Result<Vec<_>, _>>()?;
        if staged.is_empty() {
            return Err(PaperTradingError::InvalidTransition);
        }
        self.commit_changes(staged)
    }

    fn shifted_order(
        &self,
        order: &PaperOrder,
        delta: f64,
    ) -> Result<PaperOrder, PaperTradingError> {
        let base = order
            .marker_price()
            .ok_or(PaperTradingError::InvalidTransition)?;
        let price = super::ticket::rounded_to_tick(base + delta, &order.instrument);
        self.moved_order(order, price, true)
    }

    fn moved_order(
        &self,
        order: &PaperOrder,
        price: f64,
        together: bool,
    ) -> Result<PaperOrder, PaperTradingError> {
        let stop = order.kind == PaperOrderType::Stop
            || (order.kind == PaperOrderType::StopLimit && !order.stop_triggered);
        let mut changes = PaperOrderChanges::default();
        let from = order
            .marker_price()
            .ok_or(PaperTradingError::InvalidTransition)?;
        let translate = |base: f64| {
            let shifted = super::ticket::rounded_to_tick(base + (price - from), &order.instrument);
            validate_price(shifted, &order.instrument)?;
            Ok::<_, PaperTradingError>(shifted)
        };
        if stop {
            changes.stop_price = Some(price);
            if together && order.kind == PaperOrderType::StopLimit {
                changes.limit_price = order.limit_price.map(translate).transpose()?;
            }
        } else {
            changes.limit_price = Some(price);
        }
        let mut staged = self.prepare_change(order.id, changes)?;
        if together {
            staged.take_profit = order.take_profit.map(translate).transpose()?;
            staged.stop_loss = order.stop_loss.map(translate).transpose()?;
        }
        self.check_order_protection(&staged)?;
        Ok(staged)
    }

    /// Whether a moved entry still has its take profit and stop loss on their own sides.
    fn check_order_protection(&self, order: &PaperOrder) -> Result<(), PaperTradingError> {
        check_protection(
            order.side,
            self.reference_price(order).ok(),
            (order.take_profit, order.stop_loss),
            &order.instrument,
        )
    }

    fn prepare_change(
        &self,
        order_id: u64,
        changes: PaperOrderChanges,
    ) -> Result<PaperOrder, PaperTradingError> {
        let Some(mut order) = self
            .snapshot
            .orders
            .iter()
            .find(|order| order.id == order_id)
            .cloned()
        else {
            return Err(PaperTradingError::OrderNotFound);
        };
        if !order.status.is_working() {
            return Err(PaperTradingError::InvalidTransition);
        }
        if let Some(quantity) = changes.quantity {
            if order.instrument.is_legacy_future() && quantity > order.original_quantity {
                return Err(PaperTradingError::InvalidQuantity(
                    PaperInstrument::legacy_future_notice().to_owned(),
                ));
            }
            if quantity < order.filled_quantity || quantity <= 0.0 {
                return Err(PaperTradingError::InvalidQuantity(
                    "Quantity cannot be below the already-filled quantity.".to_owned(),
                ));
            }
            validate_step(quantity, order.instrument.quantity_increment, false)?;
            order.original_quantity = quantity;
        }
        if let Some(price) = changes.limit_price {
            validate_price(price, &order.instrument)?;
            order.limit_price = Some(price);
        }
        if let Some(price) = changes.stop_price {
            validate_price(price, &order.instrument)?;
            order.stop_price = Some(price);
        }
        order.updated_at = now_ms();
        let account = self.account(order.account_id)?;
        // The same check as at submission, so a modification cannot grow an order past what the
        // account could have placed. The order's own current reservation is not held against it.
        let (margin, needed) = self.funds_needed(&order, &account)?;
        let available = self.available_excluding(account.id, order.id);
        if needed > available {
            return Err(PaperTradingError::InsufficientFunds {
                required: needed,
                available,
            });
        }
        order.reserved_margin = margin;
        Ok(order)
    }

    fn commit_changes(
        &mut self,
        orders: impl IntoIterator<Item = PaperOrder>,
    ) -> Result<(), PaperTradingError> {
        // Install every change before checking fills. A fill can cancel its OCO sibling.
        let mut ids = Vec::new();
        for order in orders {
            ids.push(order.id);
            self.replace(order.clone());
            self.event(
                order,
                PaperOrderEventKind::Modified,
                "PAPER order modified".to_owned(),
                PaperNote::OrderModified,
            );
        }
        for id in ids {
            if let Err(error) = self.evaluate(id) {
                if matches!(error, PaperTradingError::InsufficientFunds { .. }) {
                    self.reject_working(id, &error);
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// `process_except` with no account skipped.
    #[cfg(test)]
    pub fn process(&mut self, quote: PaperQuote) -> Result<(), PaperTradingError> {
        self.process_except(quote, &HashSet::new())
    }

    /// [`Self::process_except`] for a quote that triggers, fills and refuses nothing: records the
    /// price and answers the same. `None`, with nothing recorded, when a working order reacts to
    /// it. Most quotes only move the mark, and this never touches the ledger, so its caller needs
    /// no copy of the history to fall back on.
    pub fn mark_except(
        &mut self,
        quote: &PaperQuote,
        skip: &HashSet<u64>,
    ) -> Option<Result<(), PaperTradingError>> {
        if self.is_outdated(quote) {
            return Some(Ok(()));
        }
        let mut first_error = None;
        for order in self.waiting_on(&quote.instrument_key, skip) {
            match self.reaction(order, Some(quote)) {
                Ok(None) => {}
                Ok(Some(_)) => return None,
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        self.snapshot
            .quotes
            .insert(quote.instrument_key.clone(), quote.clone());
        Some(first_error.map_or(Ok(()), Err))
    }

    /// Whether a newer price of the same market came before this one.
    fn is_outdated(&self, quote: &PaperQuote) -> bool {
        self.snapshot
            .quotes
            .get(&quote.instrument_key)
            .is_some_and(|previous| quote.timestamp < previous.timestamp)
    }

    /// The working orders on a market, oldest first, but for the accounts in `skip`.
    fn waiting_on(&self, key: &str, skip: &HashSet<u64>) -> Vec<&PaperOrder> {
        let mut waiting: Vec<&PaperOrder> = self
            .snapshot
            .orders
            .iter()
            .filter(|order| {
                order.status.is_working()
                    && order.instrument.key == key
                    && !skip.contains(&order.account_id)
            })
            .collect();
        waiting.sort_by_key(|order| order.created_at);
        waiting
    }

    /// Feed a live quote. Only quotes that could have moved an order are persisted. The orders of
    /// the accounts in `skip` are never filled: an account that another Mac runs is only shown
    /// here, so a working order is not filled twice.
    pub fn process_except(
        &mut self,
        quote: PaperQuote,
        skip: &HashSet<u64>,
    ) -> Result<(), PaperTradingError> {
        if self.is_outdated(&quote) {
            return Ok(());
        }
        let key = quote.instrument_key.clone();
        self.snapshot.quotes.insert(key.clone(), quote);
        let ids: Vec<u64> = self
            .waiting_on(&key, skip)
            .iter()
            .map(|order| order.id)
            .collect();
        // One order's failure must not leave the rest of the quote's orders unevaluated.
        let mut first_error = None;
        for id in ids {
            match self.evaluate(id) {
                Ok(()) => {}
                Err(error @ PaperTradingError::InsufficientFunds { .. }) => {
                    // Reserved at a better price than it filled at (a gap through a stop, slippage,
                    // a commission): the order is refused, not filled into a deficit.
                    self.reject_working(id, &error);
                }
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    /// Ends a working order that can no longer be afforded, with an audit row.
    fn reject_working(&mut self, order_id: u64, error: &PaperTradingError) {
        let Some(mut order) = self
            .snapshot
            .orders
            .iter()
            .find(|order| order.id == order_id && order.status.is_working())
            .cloned()
        else {
            return;
        };
        order.status = PaperOrderStatus::Rejected;
        order.rejection_reason = Some(error.message());
        order.reserved_margin = 0.0;
        order.updated_at = now_ms();
        self.replace(order.clone());
        self.event(
            order,
            PaperOrderEventKind::Rejected,
            error.message(),
            PaperNote::Rejected {
                error: error.clone(),
            },
        );
    }

    // MARK: Retired terms

    /// Whether the account holds a working order or a position booked on terms that do not hold:
    /// a market its currency cannot book, or a point of its price valued as it is not. Only
    /// earlier builds, which priced every market in dollars and every future at one a point,
    /// left such rows. They also left positions of nothing but float noise.
    pub fn has_unbookable(&self, account_id: u64) -> bool {
        let Ok(account) = self.account(account_id) else {
            return false;
        };
        self.snapshot.orders.iter().any(|order| {
            order.account_id == account_id
                && order.status.is_working()
                && !bookable(&account, &order.instrument)
        }) || self.snapshot.positions.iter().any(|position| {
            position.account_id == account_id
                && (!bookable(&account, &position.instrument)
                    || is_dust(position.signed_quantity, &position.instrument))
        })
    }

    /// Removes positions of nothing but float noise ([`is_dust`]), with the exits that guard them.
    /// Nothing is said: the position was closed when its last fill was booked.
    fn drop_dust(&mut self, account_id: u64) {
        let (dust, kept): (Vec<PaperPosition>, Vec<PaperPosition>) =
            std::mem::take(&mut self.snapshot.positions)
                .into_iter()
                .partition(|position| {
                    position.account_id == account_id
                        && is_dust(position.signed_quantity, &position.instrument)
                });
        self.snapshot.positions = kept;
        for position in dust {
            self.rebalance_protection(account_id, &position.instrument.key);
        }
    }

    /// Cancels those orders and removes those positions at their entry price, so neither profit
    /// nor loss is booked from numbers that do not hold. Both are written to the journal. Fills,
    /// closed trades and cash booked before stay as they were.
    pub fn retire_unbookable(&mut self, account_id: u64) {
        let Ok(account) = self.account(account_id) else {
            return;
        };
        self.drop_dust(account_id);
        let currency = account.base_currency;
        let orders: Vec<PaperOrder> = self
            .snapshot
            .orders
            .iter()
            .filter(|order| {
                order.account_id == account_id
                    && order.status.is_working()
                    && !bookable(&account, &order.instrument)
            })
            .cloned()
            .collect();
        for mut order in orders {
            order.status = PaperOrderStatus::Canceled;
            order.reserved_margin = 0.0;
            order.updated_at = now_ms();
            self.replace(order.clone());
            let symbol = order.instrument.written();
            let quote = order.instrument.money_currency();
            let (message, note) = if account.check_currency(&order.instrument).is_err() {
                (
                    format!(
                        "PAPER order for {symbol} canceled: it is priced in {quote}, which a {} account cannot book",
                        currency.code()
                    ),
                    PaperNote::OrderRetired {
                        symbol,
                        quote,
                        currency,
                    },
                )
            } else {
                (
                    format!(
                        "PAPER order for {symbol} canceled: it was not placed at the contract's size"
                    ),
                    PaperNote::OrderResized { symbol },
                )
            };
            self.event(order, PaperOrderEventKind::Canceled, message, note);
        }
        let (retired, kept): (Vec<PaperPosition>, Vec<PaperPosition>) =
            std::mem::take(&mut self.snapshot.positions)
                .into_iter()
                .partition(|position| {
                    position.account_id == account_id && !bookable(&account, &position.instrument)
                });
        self.snapshot.positions = kept;
        for position in retired {
            let quantity = position.quantity();
            let symbol = position.instrument.written();
            let quote = position.instrument.money_currency();
            let (message, note) = if account.check_currency(&position.instrument).is_err() {
                (
                    format!(
                        "PAPER position of {quantity} {symbol} removed with no profit or loss: it is priced in {quote}, which a {} account cannot book",
                        currency.code()
                    ),
                    PaperNote::PositionRetired {
                        quantity,
                        symbol,
                        quote,
                        currency,
                    },
                )
            } else {
                (
                    format!(
                        "PAPER position of {quantity} {symbol} removed with no profit or loss: it was not opened at the contract's size"
                    ),
                    PaperNote::PositionResized { quantity, symbol },
                )
            };
            self.journal(account_id, message, note);
        }
    }

    // MARK: Metrics

    pub fn metrics(&self, account_id: u64) -> PaperAccountMetrics {
        let Some(account) = self
            .snapshot
            .accounts
            .iter()
            .find(|account| account.id == account_id)
        else {
            return PaperAccountMetrics::default();
        };
        let positions: Vec<&PaperPosition> = self
            .snapshot
            .positions
            .iter()
            .filter(|position| position.account_id == account_id)
            .collect();
        let unrealized: f64 = positions
            .iter()
            .map(|position| self.unrealized_pnl(position))
            .sum();
        let position_margin: f64 = positions
            .iter()
            .map(|position| {
                let mark = self
                    .liquidation_price(position)
                    .unwrap_or(position.average_entry_price);
                let leverage = account
                    .settings
                    .leverage
                    .leverage(position.instrument.asset_class)
                    .max(1.0);
                position.quantity() * mark * position.instrument.contract_multiplier / leverage
            })
            .sum();
        let orders_margin: f64 = self
            .snapshot
            .orders
            .iter()
            .filter(|order| order.account_id == account_id && order.status.is_working())
            .map(|order| order.reserved_margin)
            .sum();
        let equity = account.cash_balance + unrealized;
        let available = (equity - position_margin - orders_margin).max(0.0);
        PaperAccountMetrics {
            balance: account.cash_balance,
            equity,
            realized_pnl: account.realized_pnl,
            unrealized_pnl: unrealized,
            position_margin,
            orders_margin,
            available_funds: available,
            margin_buffer: if equity == 0.0 {
                0.0
            } else {
                available / equity.abs()
            },
        }
    }

    pub fn unrealized_pnl(&self, position: &PaperPosition) -> f64 {
        let Some(liquidation) = self.liquidation_price(position) else {
            return 0.0;
        };
        let difference = if position.signed_quantity >= 0.0 {
            liquidation - position.average_entry_price
        } else {
            position.average_entry_price - liquidation
        };
        difference * position.quantity() * position.instrument.point_value
    }

    // MARK: Execution

    /// What `quote`, the latest of its market, does to `order`; `None` for nothing. The one place
    /// that decides it, so a quote found to do nothing does nothing when it is processed.
    fn reaction(
        &self,
        order: &PaperOrder,
        quote: Option<&PaperQuote>,
    ) -> Result<Option<Reaction>, PaperTradingError> {
        if !order.status.is_working() {
            return Ok(None);
        }
        // An order stored on terms that no longer hold never fills, retired or not.
        if !bookable(&self.account(order.account_id)?, &order.instrument) {
            return Ok(None);
        }
        let Some(quote) = quote else {
            if order.kind == PaperOrderType::Market {
                return Err(PaperTradingError::NoMarketData);
            }
            return Ok(None);
        };
        if !quote.is_market_open {
            return Ok(None);
        }
        if now_ms() - quote.timestamp > self.quote_max_age_ms {
            if order.kind == PaperOrderType::Market {
                return Err(PaperTradingError::StaleMarketData);
            }
            return Ok(None);
        }
        let Some((executable, source)) = quote.executable_price(order.side) else {
            return Ok(None);
        };

        let mut triggers = false;
        let price = match order.kind {
            PaperOrderType::Market => Some(executable),
            PaperOrderType::Limit => {
                limit_eligible(order, executable).then(|| better_price(order, executable))
            }
            PaperOrderType::Stop => stop_eligible(order, executable).then_some(executable),
            PaperOrderType::StopLimit => {
                triggers = !order.stop_triggered && stop_eligible(order, executable);
                ((order.stop_triggered || triggers) && limit_eligible(order, executable))
                    .then(|| better_price(order, executable))
            }
        };
        Ok((triggers || price.is_some()).then_some(Reaction {
            triggers,
            fill: price.map(|price| (price, source)),
        }))
    }

    fn evaluate(&mut self, order_id: u64) -> Result<(), PaperTradingError> {
        let Some(mut order) = self
            .snapshot
            .orders
            .iter()
            .find(|order| order.id == order_id)
            .cloned()
        else {
            return Ok(());
        };
        let quote = self.snapshot.quotes.get(&order.instrument.key);
        let Some(reaction) = self.reaction(&order, quote)? else {
            return Ok(());
        };
        if reaction.triggers {
            order.stop_triggered = true;
            order.updated_at = now_ms();
            self.replace(order.clone());
            self.event(
                order.clone(),
                PaperOrderEventKind::Modified,
                "Stop triggered; PAPER stop-limit activated".to_owned(),
                PaperNote::StopTriggered,
            );
        }
        let Some((mut price, source)) = reaction.fill else {
            return Ok(());
        };
        let ticks = self
            .account(order.account_id)
            .map(|account| account.settings.slippage_ticks)
            .unwrap_or(0.0);
        if ticks != 0.0 && matches!(order.kind, PaperOrderType::Market | PaperOrderType::Stop) {
            let original = price;
            let direction = if order.side == PaperOrderSide::Buy {
                1.0
            } else {
                -1.0
            };
            price += direction * ticks * order.instrument.tick_size;
            if price <= 0.0 {
                let tick = order.instrument.tick_size;
                price = if tick > 0.0 && original > 0.0 {
                    tick.min(original)
                } else {
                    original.max(f64::MIN_POSITIVE)
                };
            }
        }
        let quantity = order.remaining_quantity();
        self.fill(&mut order, quantity, price, source)
    }

    fn fill(
        &mut self,
        order: &mut PaperOrder,
        quantity: f64,
        price: f64,
        source: PaperFillPriceSource,
    ) -> Result<(), PaperTradingError> {
        if quantity <= 0.0 || !order.status.is_working() {
            return Ok(());
        }
        let account = self.account(order.account_id)?;
        self.check_fill_funds(order, &account, quantity, price)?;
        let commission = commission(
            &account.settings.commission,
            quantity,
            price,
            &order.instrument,
        );
        let fill = PaperFill {
            id: self.mint(),
            order_id: order.id,
            account_id: order.account_id,
            instrument: order.instrument.clone(),
            side: order.side,
            quantity,
            price,
            commission,
            price_source: source,
            timestamp: now_ms(),
        };
        let prior_filled = order.filled_quantity;
        order.filled_quantity += quantity;
        order.average_fill_price = Some(
            (order.average_fill_price.unwrap_or(0.0) * prior_filled + price * quantity)
                / order.filled_quantity,
        );
        order.status = if order.remaining_quantity() == 0.0 {
            PaperOrderStatus::Filled
        } else {
            PaperOrderStatus::PartiallyFilled
        };
        order.reserved_margin = 0.0;
        order.updated_at = now_ms();
        self.replace(order.clone());
        self.snapshot.fills.push(fill.clone());

        let realized = self.apply_position(fill.clone());
        let account_index = self
            .account_index(order.account_id)
            .ok_or(PaperTradingError::AccountNotFound)?;
        self.snapshot.accounts[account_index].cash_balance += realized - commission;
        self.snapshot.accounts[account_index].realized_pnl += realized - commission;

        let kind = if order.status == PaperOrderStatus::Filled {
            PaperOrderEventKind::Filled
        } else {
            PaperOrderEventKind::PartiallyFilled
        };
        self.event(
            order.clone(),
            kind,
            format!(
                "Filled {} {} @ {} [{:?}]; commission {}",
                quantity,
                order.instrument.written(),
                price,
                source,
                commission
            ),
            PaperNote::Filled {
                quantity,
                symbol: order.instrument.written(),
                price,
                source,
                commission,
            },
        );
        if realized != 0.0 {
            self.journal(
                order.account_id,
                format!("Realized gross P&L {} before commission", realized),
                PaperNote::RealizedPnl { amount: realized },
            );
        }
        if order.status == PaperOrderStatus::Filled {
            let group = order.oco_group_id;
            self.cancel_oco_counterpart(order.id, group);
            if order.role == PaperOrderRole::Entry {
                self.create_bracket_children(order);
            }
        }
        Ok(())
    }

    /// Apply a fill to the position it touches, returning the realized gross P&L.
    fn apply_position(&mut self, fill: PaperFill) -> f64 {
        let delta = if fill.side == PaperOrderSide::Buy {
            fill.quantity
        } else {
            -fill.quantity
        };
        let Some(index) = self.snapshot.positions.iter().position(|position| {
            position.account_id == fill.account_id && position.instrument.key == fill.instrument.key
        }) else {
            self.snapshot.positions.push(PaperPosition {
                account_id: fill.account_id,
                instrument: fill.instrument.clone(),
                signed_quantity: delta,
                average_entry_price: fill.price,
                realized_gross_pnl: 0.0,
                commissions: fill.commission,
                opened_at: fill.timestamp,
                updated_at: fill.timestamp,
            });
            return 0.0;
        };

        let mut position = self.snapshot.positions[index].clone();
        let old_signed = position.signed_quantity;
        let same_direction =
            (old_signed >= 0.0 && delta > 0.0) || (old_signed <= 0.0 && delta < 0.0);
        if same_direction {
            let total = old_signed.abs() + delta.abs();
            position.average_entry_price = (position.average_entry_price * old_signed.abs()
                + fill.price * delta.abs())
                / total;
            position.signed_quantity = summed(position.signed_quantity, delta, &fill.instrument);
            position.commissions += fill.commission;
            position.updated_at = fill.timestamp;
            self.snapshot.positions[index] = position;
            return 0.0;
        }

        let closed_quantity = old_signed.abs().min(delta.abs());
        let gross = (if old_signed > 0.0 {
            fill.price - position.average_entry_price
        } else {
            position.average_entry_price - fill.price
        }) * closed_quantity
            * position.instrument.point_value;
        let allocated_entry_commission = if position.quantity() == 0.0 {
            0.0
        } else {
            position.commissions * closed_quantity / position.quantity()
        };
        let closing_commission = if fill.quantity == 0.0 {
            0.0
        } else {
            fill.commission * closed_quantity / fill.quantity
        };
        let opening_commission = fill.commission - closing_commission;
        let trade_commission = allocated_entry_commission + closing_commission;

        let trade_id = self.mint();
        self.snapshot.closed_trades.push(PaperClosedTrade {
            id: trade_id,
            account_id: fill.account_id,
            instrument: fill.instrument.clone(),
            side: if old_signed > 0.0 {
                PaperPositionSide::Long
            } else {
                PaperPositionSide::Short
            },
            entry_timestamp: position.opened_at,
            exit_timestamp: fill.timestamp,
            entry_price: position.average_entry_price,
            exit_price: fill.price,
            quantity: closed_quantity,
            gross_pnl: gross,
            commission: trade_commission,
        });

        position.realized_gross_pnl += gross;
        position.commissions -= allocated_entry_commission;
        position.signed_quantity = summed(position.signed_quantity, delta, &fill.instrument);
        position.updated_at = fill.timestamp;
        if position.signed_quantity == 0.0 {
            self.snapshot.positions.remove(index);
        } else if (old_signed > 0.0) != (position.signed_quantity > 0.0) {
            // A new position on the other side: what the old one made is its closed trade's.
            position.average_entry_price = fill.price;
            position.opened_at = fill.timestamp;
            position.commissions = opening_commission;
            position.realized_gross_pnl = 0.0;
            self.snapshot.positions[index] = position;
        } else {
            self.snapshot.positions[index] = position;
        }
        self.rebalance_protection(fill.account_id, &fill.instrument.key);
        gross
    }

    fn create_bracket_children(&mut self, parent: &PaperOrder) {
        let (take_profit, stop_loss) = (parent.take_profit, parent.stop_loss);
        if take_profit.is_none() && stop_loss.is_none() {
            return;
        }
        // Protection is sized to the position the entry left, on the entry's side: an entry that
        // only reduced or reversed an existing position must not arm an exit larger than it.
        let protected = self
            .snapshot
            .positions
            .iter()
            .find(|position| {
                position.account_id == parent.account_id
                    && position.instrument.key == parent.instrument.key
            })
            .filter(|position| {
                (position.signed_quantity > 0.0) == (parent.side == PaperOrderSide::Buy)
            })
            .map_or(0.0, |position| {
                position.quantity().min(parent.filled_quantity)
            });
        if protected <= 0.0 {
            return;
        }
        let group = self.mint();
        if let Some(price) = take_profit {
            self.append_bracket_child(
                parent,
                group,
                PaperOrderType::Limit,
                price,
                PaperOrderRole::TakeProfit,
                protected,
            );
        }
        if let Some(price) = stop_loss {
            self.append_bracket_child(
                parent,
                group,
                PaperOrderType::Stop,
                price,
                PaperOrderRole::StopLoss,
                protected,
            );
        }
    }

    fn append_bracket_child(
        &mut self,
        parent: &PaperOrder,
        group: u64,
        kind: PaperOrderType,
        price: f64,
        role: PaperOrderRole,
        quantity: f64,
    ) {
        let side = if parent.side == PaperOrderSide::Buy {
            PaperOrderSide::Sell
        } else {
            PaperOrderSide::Buy
        };
        let child = PaperOrder {
            id: self.mint(),
            account_id: parent.account_id,
            instrument: parent.instrument.clone(),
            side,
            kind,
            original_quantity: quantity,
            filled_quantity: 0.0,
            average_fill_price: None,
            limit_price: (kind == PaperOrderType::Limit).then_some(price),
            stop_price: (kind == PaperOrderType::Stop).then_some(price),
            time_in_force: PaperTimeInForce::GoodTilCanceled,
            status: PaperOrderStatus::Working,
            role,
            take_profit: None,
            stop_loss: None,
            parent_order_id: Some(parent.id),
            oco_group_id: Some(group),
            stop_triggered: false,
            reserved_margin: 0.0,
            rejection_reason: None,
            created_at: now_ms(),
            updated_at: now_ms(),
        };
        self.snapshot.orders.push(child.clone());
        self.event(
            child,
            PaperOrderEventKind::Accepted,
            format!("PAPER {role:?} protection activated"),
            PaperNote::ProtectionActivated { role },
        );
    }

    fn cancel_oco_counterpart(&mut self, order_id: u64, group: Option<u64>) {
        let Some(group) = group else {
            return;
        };
        let indices: Vec<usize> = self
            .snapshot
            .orders
            .iter()
            .enumerate()
            .filter(|(_, order)| {
                order.oco_group_id == Some(group)
                    && order.id != order_id
                    && order.status.is_working()
            })
            .map(|(index, _)| index)
            .collect();
        for index in indices {
            self.snapshot.orders[index].status = PaperOrderStatus::Canceled;
            self.snapshot.orders[index].reserved_margin = 0.0;
            self.snapshot.orders[index].updated_at = now_ms();
            let order = self.snapshot.orders[index].clone();
            self.event(
                order,
                PaperOrderEventKind::Canceled,
                "PAPER OCO counterpart canceled".to_owned(),
                PaperNote::OcoCounterpartCanceled,
            );
        }
    }

    /// Keeps stops and take-profits honest after the position changed. Protection that no longer
    /// reduces the position (it was closed, or reversed so the old exit now adds to the new side)
    /// is canceled; protection larger than what is left is shrunk to it, never grown. Every
    /// change is audited. A protective order can therefore at worst close the position.
    fn rebalance_protection(&mut self, account_id: u64, instrument_key: &str) {
        let signed = self
            .snapshot
            .positions
            .iter()
            .find(|position| {
                position.account_id == account_id && position.instrument.key == instrument_key
            })
            .map_or(0.0, |position| position.signed_quantity);
        let size = signed.abs();
        let indices: Vec<usize> = self
            .snapshot
            .orders
            .iter()
            .enumerate()
            .filter(|(_, order)| {
                order.account_id == account_id
                    && order.instrument.key == instrument_key
                    && order.role != PaperOrderRole::Entry
                    && order.status.is_working()
            })
            .map(|(index, _)| index)
            .collect();
        for index in indices {
            let order = &self.snapshot.orders[index];
            let reduces = (signed > 0.0 && order.side == PaperOrderSide::Sell)
                || (signed < 0.0 && order.side == PaperOrderSide::Buy);
            if !reduces {
                let (message, note) = if size == 0.0 {
                    (
                        "PAPER protection canceled; the position is closed",
                        PaperNote::ProtectionClosed,
                    )
                } else {
                    (
                        "PAPER protection canceled; the position reversed",
                        PaperNote::ProtectionReversed,
                    )
                };
                self.snapshot.orders[index].status = PaperOrderStatus::Canceled;
                self.snapshot.orders[index].reserved_margin = 0.0;
                self.snapshot.orders[index].updated_at = now_ms();
                let order = self.snapshot.orders[index].clone();
                self.event(
                    order,
                    PaperOrderEventKind::Canceled,
                    message.to_owned(),
                    note,
                );
            } else if order.original_quantity > order.filled_quantity + size {
                self.snapshot.orders[index].original_quantity =
                    self.snapshot.orders[index].filled_quantity + size;
                self.snapshot.orders[index].updated_at = now_ms();
                let order = self.snapshot.orders[index].clone();
                self.event(
                    order,
                    PaperOrderEventKind::Modified,
                    format!("PAPER protection resized to the remaining {size}"),
                    PaperNote::ProtectionResized { size },
                );
            }
        }
    }

    // MARK: Validation / calculations

    fn validate(
        &self,
        request: &PaperOrderRequest,
        account: &PaperAccount,
    ) -> Result<(), PaperTradingError> {
        let instrument = &request.instrument;
        if !instrument.source.has_tradable_price_of(&instrument.symbol) {
            return Err(PaperTradingError::UnsupportedSymbol);
        }
        account.check_currency(&request.instrument)?;
        if request.quantity < request.instrument.minimum_quantity {
            return Err(PaperTradingError::InvalidQuantity(format!(
                "Quantity must be at least {}.",
                request.instrument.minimum_quantity
            )));
        }
        validate_step(
            request.quantity,
            request.instrument.quantity_increment,
            false,
        )?;
        match request.kind {
            PaperOrderType::Market => {}
            PaperOrderType::Limit => {
                let Some(price) = request.limit_price else {
                    return Err(PaperTradingError::InvalidPrice(
                        "A limit price is required.".to_owned(),
                    ));
                };
                validate_price(price, &request.instrument)?;
            }
            PaperOrderType::Stop => {
                let Some(price) = request.stop_price else {
                    return Err(PaperTradingError::InvalidPrice(
                        "A stop price is required.".to_owned(),
                    ));
                };
                validate_price(price, &request.instrument)?;
            }
            PaperOrderType::StopLimit => {
                let (Some(limit), Some(stop)) = (request.limit_price, request.stop_price) else {
                    return Err(PaperTradingError::InvalidPrice(
                        "Stop and limit prices are required.".to_owned(),
                    ));
                };
                validate_price(limit, &request.instrument)?;
                validate_price(stop, &request.instrument)?;
            }
        }
        if let Some(price) = request.take_profit {
            validate_price(price, &request.instrument)?;
        }
        if let Some(price) = request.stop_loss {
            validate_price(price, &request.instrument)?;
        }
        let entry = match request.kind {
            PaperOrderType::Market => self
                .snapshot
                .quotes
                .get(&request.instrument.key)
                .and_then(|quote| quote.executable_price(request.side))
                .map(|(price, _)| price),
            PaperOrderType::Limit | PaperOrderType::StopLimit => request.limit_price,
            PaperOrderType::Stop => request.stop_price,
        };
        check_protection(
            request.side,
            entry,
            (request.take_profit, request.stop_loss),
            &request.instrument,
        )
    }

    /// The price an entry order is sized at: its limit or stop, else what the quote offers.
    fn reference_price(&self, order: &PaperOrder) -> Result<f64, PaperTradingError> {
        if matches!(
            order.kind,
            PaperOrderType::Limit | PaperOrderType::StopLimit
        ) && let Some(limit) = order.limit_price
        {
            return Ok(limit);
        }
        if order.kind == PaperOrderType::Stop
            && let Some(stop) = order.stop_price
        {
            return Ok(stop);
        }
        self.snapshot
            .quotes
            .get(&order.instrument.key)
            .and_then(|quote| quote.executable_price(order.side))
            .map(|(price, _)| price)
            .ok_or(PaperTradingError::NoMarketData)
    }

    /// How much of the open position this order may count as reducing: the position, less what
    /// older working entry orders on the same side already counted. Without that, any number of
    /// one-unit exits against a one-unit position would each reserve nothing, and the second to
    /// fill would open an unfunded short.
    fn reducible_quantity(&self, order: &PaperOrder) -> f64 {
        let signed = self
            .snapshot
            .positions
            .iter()
            .find(|position| {
                position.account_id == order.account_id
                    && position.instrument.key == order.instrument.key
            })
            .map_or(0.0, |position| position.signed_quantity);
        let reduces = (signed > 0.0 && order.side == PaperOrderSide::Sell)
            || (signed < 0.0 && order.side == PaperOrderSide::Buy);
        if !reduces {
            return 0.0;
        }
        let claimed: f64 = self
            .snapshot
            .orders
            .iter()
            .filter(|other| {
                other.id != order.id
                    && other.account_id == order.account_id
                    && other.instrument.key == order.instrument.key
                    && other.side == order.side
                    && other.role == PaperOrderRole::Entry
                    && other.status.is_working()
                    && (other.created_at, other.id) < (order.created_at, order.id)
            })
            .map(PaperOrder::remaining_quantity)
            .sum();
        summed(signed.abs(), -claimed, &order.instrument).max(0.0)
    }

    fn leverage(account: &PaperAccount, instrument: &PaperInstrument) -> f64 {
        account
            .settings
            .leverage
            .leverage(instrument.asset_class)
            .max(1.0)
    }

    /// The margin an entry order reserves, and the funds it needs in all: the margin plus its
    /// commission, when it adds exposure. An order that only closes needs neither, so a fully
    /// invested account can always get out.
    fn funds_needed(
        &self,
        order: &PaperOrder,
        account: &PaperAccount,
    ) -> Result<(f64, f64), PaperTradingError> {
        if order.role != PaperOrderRole::Entry {
            return Ok((0.0, 0.0));
        }
        let price = self.reference_price(order)?;
        let increase = (order.remaining_quantity() - self.reducible_quantity(order)).max(0.0);
        let margin = increase * price * order.instrument.contract_multiplier
            / Self::leverage(account, &order.instrument);
        if increase == 0.0 {
            return Ok((margin, margin));
        }
        let fee = commission(
            &account.settings.commission,
            order.remaining_quantity(),
            price,
            &order.instrument,
        );
        Ok((margin, margin + fee))
    }

    /// Funds free for one order: equity less position margin and every other order's reservation.
    fn available_excluding(&self, account_id: u64, order_id: u64) -> f64 {
        let metrics = self.metrics(account_id);
        let own = self
            .snapshot
            .orders
            .iter()
            .find(|order| order.id == order_id && order.status.is_working())
            .map_or(0.0, |order| order.reserved_margin);
        (metrics.equity - metrics.position_margin - (metrics.orders_margin - own)).max(0.0)
    }

    /// The last check before a fill: the order was reserved at its limit or stop, but fills at the
    /// executable price, plus slippage and commission. A fill that adds exposure the account
    /// cannot carry is refused rather than booked into a deficit.
    fn check_fill_funds(
        &self,
        order: &PaperOrder,
        account: &PaperAccount,
        quantity: f64,
        price: f64,
    ) -> Result<(), PaperTradingError> {
        if order.role != PaperOrderRole::Entry {
            return Ok(());
        }
        let signed = self
            .snapshot
            .positions
            .iter()
            .find(|position| {
                position.account_id == order.account_id
                    && position.instrument.key == order.instrument.key
            })
            .map_or(0.0, |position| position.signed_quantity);
        let reduces = (signed > 0.0 && order.side == PaperOrderSide::Sell)
            || (signed < 0.0 && order.side == PaperOrderSide::Buy);
        let increase = (quantity - if reduces { signed.abs() } else { 0.0 }).max(0.0);
        if increase == 0.0 {
            return Ok(());
        }
        let margin = increase * price * order.instrument.contract_multiplier
            / Self::leverage(account, &order.instrument);
        let needed = margin
            + commission(
                &account.settings.commission,
                quantity,
                price,
                &order.instrument,
            );
        let available = self.available_excluding(account.id, order.id);
        // A fill within a cent of the funds is not a deficit worth refusing over.
        if needed > available + 0.005 {
            return Err(PaperTradingError::InsufficientFunds {
                required: needed,
                available,
            });
        }
        Ok(())
    }

    fn liquidation_price(&self, position: &PaperPosition) -> Option<f64> {
        let quote = self.snapshot.quotes.get(&position.instrument.key)?;
        if position.signed_quantity >= 0.0 {
            quote.bid.or(quote.last)
        } else {
            quote.ask.or(quote.last)
        }
    }

    fn account(&self, id: u64) -> Result<PaperAccount, PaperTradingError> {
        self.snapshot
            .accounts
            .iter()
            .find(|account| account.id == id)
            .cloned()
            .ok_or(PaperTradingError::AccountNotFound)
    }

    fn account_index(&self, id: u64) -> Option<usize> {
        self.snapshot
            .accounts
            .iter()
            .position(|account| account.id == id)
    }

    fn replace(&mut self, order: PaperOrder) {
        if let Some(index) = self
            .snapshot
            .orders
            .iter()
            .position(|candidate| candidate.id == order.id)
        {
            self.snapshot.orders[index] = order;
        }
    }

    fn event(
        &mut self,
        order: PaperOrder,
        kind: PaperOrderEventKind,
        message: String,
        note: PaperNote,
    ) {
        let account_id = order.account_id;
        let event_id = self.mint();
        self.snapshot.order_events.push(PaperOrderEvent {
            id: event_id,
            order_id: order.id,
            account_id,
            kind,
            timestamp: now_ms(),
            message: message.clone(),
            note: Some(note.clone()),
            order,
        });
        self.journal(account_id, message, note);
    }

    fn journal(&mut self, account_id: u64, message: String, note: PaperNote) {
        let entry_id = self.mint();
        self.snapshot.journal.push(PaperJournalEntry {
            id: entry_id,
            account_id,
            timestamp: now_ms(),
            message,
            note: Some(note),
        });
    }

    fn mint(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

// MARK: Pure helpers

/// Below this a quantity is float noise: a thousandth of the finest amount an order of this market,
/// or of any market, could ever hold. The market's own step is not enough to tell: a position may
/// have been opened on a finer one, by an earlier build or another device.
fn noise_floor(instrument: &PaperInstrument) -> f64 {
    const FINEST_STEP: f64 = 0.000_000_01;
    let step = instrument.quantity_increment;
    let finest = if step > 0.0 {
        step.min(FINEST_STEP)
    } else {
        FINEST_STEP
    };
    finest * 1e-3
}

/// Whether a held quantity is nothing but float noise, as earlier builds left it: 5.55e-17.
fn is_dust(quantity: f64, instrument: &PaperInstrument) -> bool {
    quantity.abs() <= noise_floor(instrument)
}

/// Two quantities added without the float noise of adding them: 0.1 + 0.2 - 0.3 is nothing held,
/// not 5.55e-17. The sum is put on the market's step only from within what floats of that size
/// cannot tell apart; a real fraction of a step is kept as it is.
pub(super) fn summed(held: f64, change: f64, instrument: &PaperInstrument) -> f64 {
    let sum = held + change;
    let noise = noise_floor(instrument).max((held.abs() + change.abs()) * 8.0 * f64::EPSILON);
    let step = instrument.quantity_increment;
    let snapped = crate::model::paper::ticket::rounded_to_increment(sum, step);
    if sum.abs() <= noise {
        0.0
    } else if (sum - snapped).abs() <= noise {
        snapped
    } else {
        sum
    }
}

/// A take profit sits beyond the entry in the trade's favour and a stop loss behind it. The other
/// way round, either would close the position at once, at a loss.
fn check_protection(
    side: PaperOrderSide,
    entry: Option<f64>,
    (take_profit, stop_loss): (Option<f64>, Option<f64>),
    instrument: &PaperInstrument,
) -> Result<(), PaperTradingError> {
    let Some(entry) = entry else {
        return Ok(());
    };
    let (above, below) = if side.is_buy() {
        (take_profit, stop_loss)
    } else {
        (stop_loss, take_profit)
    };
    if above.is_none_or(|price| price > entry) && below.is_none_or(|price| price < entry) {
        return Ok(());
    }
    let price = super::format::price(entry, instrument);
    Err(PaperTradingError::InvalidPrice(if side.is_buy() {
        tr!(
            "The take profit must be above {price} and the stop loss below it.",
            price = price
        )
    } else {
        tr!(
            "The take profit must be below {price} and the stop loss above it.",
            price = price
        )
    }))
}

fn side_label(side: PaperOrderSide) -> &'static str {
    match side {
        PaperOrderSide::Buy => "BUY",
        PaperOrderSide::Sell => "SELL",
    }
}

fn validate_price(value: f64, instrument: &PaperInstrument) -> Result<(), PaperTradingError> {
    if !value.is_finite() || value <= 0.0 {
        return Err(PaperTradingError::InvalidPrice(
            "Price must be greater than zero.".to_owned(),
        ));
    }
    validate_step(value, instrument.tick_size, true)
}

fn validate_step(value: f64, increment: f64, is_price: bool) -> Result<(), PaperTradingError> {
    if increment <= 0.0 {
        return Ok(());
    }
    if !crate::model::paper::ticket::is_aligned(value, increment) {
        return if is_price {
            Err(PaperTradingError::InvalidPrice(format!(
                "Price must align to tick size {increment}."
            )))
        } else {
            Err(PaperTradingError::InvalidQuantity(format!(
                "Quantity must align to increment {increment}."
            )))
        };
    }
    Ok(())
}

/// Whether an account can carry `instrument` as it is stored: in its own money, at the market's
/// point value.
fn bookable(account: &PaperAccount, instrument: &PaperInstrument) -> bool {
    account.check_currency(instrument).is_ok()
        && (instrument.point_value_is_current() || instrument.is_legacy_future())
}

fn commission(
    config: &PaperCommissionConfiguration,
    quantity: f64,
    price: f64,
    instrument: &PaperInstrument,
) -> f64 {
    match config {
        PaperCommissionConfiguration::None => 0.0,
        PaperCommissionConfiguration::FixedPerOrder { value } => *value,
        PaperCommissionConfiguration::Percentage { value } => {
            quantity * price * instrument.contract_multiplier * value / 100.0
        }
        PaperCommissionConfiguration::PerContract { value } => quantity * value,
    }
}

fn stop_eligible(order: &PaperOrder, executable: f64) -> bool {
    order.stop_price.is_some_and(|stop| {
        if order.side == PaperOrderSide::Buy {
            executable >= stop
        } else {
            executable <= stop
        }
    })
}

fn limit_eligible(order: &PaperOrder, executable: f64) -> bool {
    order.limit_price.is_some_and(|limit| {
        if order.side == PaperOrderSide::Buy {
            executable <= limit
        } else {
            executable >= limit
        }
    })
}

fn better_price(order: &PaperOrder, executable: f64) -> f64 {
    match order.limit_price {
        Some(limit) if order.side == PaperOrderSide::Buy => executable.min(limit),
        Some(limit) => executable.max(limit),
        None => executable,
    }
}

#[cfg(test)]
mod step_tests {
    use super::*;

    #[test]
    fn a_large_price_on_a_tiny_tick_is_on_the_tick() {
        // The default crypto tick: 83,105.43 is 8.3 trillion steps, and its float noise is not a
        // fraction of a step.
        for price in [83_105.43, 118_150.99, 67_432.19] {
            assert!(validate_step(price, 0.000_000_01, true).is_ok(), "{price}");
        }
        assert!(matches!(
            validate_step(83_105.000_000_001, 0.000_000_01, true),
            Err(PaperTradingError::InvalidPrice(_))
        ));
        assert!(matches!(
            validate_step(0.0015, 0.001, false),
            Err(PaperTradingError::InvalidQuantity(_))
        ));
        assert!(validate_step(0.5, 0.000_000_01, false).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instrument(symbol: &str) -> PaperInstrument {
        PaperInstrument::chart(
            symbol,
            symbol,
            local_charts_market_core::DataSource::Binance,
        )
    }

    fn quote(key: &str, last: f64) -> PaperQuote {
        PaperQuote {
            instrument_key: key.to_owned(),
            bid: Some(last - 0.5),
            ask: Some(last + 0.5),
            last: Some(last),
            timestamp: now_ms(),
            is_market_open: true,
        }
    }

    fn request(account_id: u64, kind: PaperOrderType, quantity: f64) -> PaperOrderRequest {
        PaperOrderRequest {
            account_id,
            instrument: instrument("BTCUSDT"),
            side: PaperOrderSide::Buy,
            kind,
            quantity,
            limit_price: (kind == PaperOrderType::Limit).then_some(100.0),
            stop_price: None,
            time_in_force: PaperTimeInForce::GoodTilCanceled,
            take_profit: None,
            stop_loss: None,
        }
    }

    fn engine_with_account() -> (PaperTradingEngine, u64) {
        let mut engine = PaperTradingEngine::new(PaperTradingSnapshot::default());
        let id = engine
            .create_account(
                "Test",
                PaperCurrency::Usd,
                100_000.0,
                PaperAccountSettings::default(),
            )
            .unwrap();
        (engine, id)
    }

    /// Its limit was allowed before futures had the exchange's tick, and it says which step it was
    /// placed on.
    #[test]
    fn a_future_is_priced_in_the_exchanges_tick_and_an_order_kept_from_before_in_its_own() {
        let (mut engine, account) = engine_with_account();
        let mut order = request(account, PaperOrderType::Limit, 1.0);
        order.instrument =
            PaperInstrument::chart("ES=F", "ES", local_charts_market_core::DataSource::Yahoo);
        order.limit_price = Some(50.01);
        assert!(matches!(
            engine.submit(order.clone()),
            Err(PaperTradingError::InvalidPrice(_))
        ));
        order.limit_price = Some(50.25);
        assert!(engine.submit(order.clone()).is_ok());

        order.instrument.tick_size = 0.01;
        order.limit_price = Some(50.01);
        let kept = engine.submit(order).expect("the old step");
        let mut engine = PaperTradingEngine::new(engine.snapshot().clone());
        let change = |price| PaperOrderChanges {
            limit_price: Some(price),
            ..PaperOrderChanges::default()
        };
        assert!(engine.modify(kept, change(50.02)).is_ok());
        assert!(engine.modify(kept, change(50.25)).is_ok());
    }

    #[test]
    fn what_the_account_says_of_a_market_writes_its_name_not_its_id() {
        let (mut engine, account) = engine_with_account();
        let mut order = request(account, PaperOrderType::Limit, 1.0);
        order.instrument = PaperInstrument::chart(
            "eurusd",
            "EURUSD",
            local_charts_market_core::DataSource::Tiingo,
        );
        engine.submit(order).unwrap();
        let said =
            engine
                .snapshot()
                .order_events
                .iter()
                .find_map(|event| match event.note.as_ref()? {
                    PaperNote::OrderSubmitted { symbol, .. } => Some(symbol.clone()),
                    _ => None,
                });
        assert_eq!(said.as_deref(), Some("EURUSD"));
    }

    #[test]
    fn a_currency_pair_is_counted_in_the_places_it_is_quoted_in() {
        let tick = |symbol, source| PaperInstrument::chart(symbol, symbol, source).tick_size;
        use local_charts_market_core::DataSource::{Binance, Tiingo};
        assert_eq!(tick("eurusd", Tiingo), 0.000_01);
        assert_eq!(tick("usdjpy", Tiingo), 0.001);
        assert_eq!(tick("BTCUSDT", Binance), 0.000_000_01);
    }

    #[test]
    fn counter_ignores_ids_that_arrived_from_another_mac() {
        let (engine, _) = engine_with_account();
        let mut snapshot = engine.snapshot().clone();
        snapshot.accounts[0].id = crate::model::ids::GLOBAL_BASE | (7 << 24) | 3;
        let mut engine = PaperTradingEngine::new(snapshot);
        let local = engine
            .create_account(
                "Local",
                PaperCurrency::Usd,
                1_000.0,
                PaperAccountSettings::default(),
            )
            .unwrap();
        assert!(local < crate::model::ids::LEGACY_LIMIT, "minted {local}");
    }

    #[test]
    fn market_order_fills_at_quote_price() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        let order_id = engine
            .submit(request(account, PaperOrderType::Market, 1.0))
            .unwrap();

        let order = engine
            .snapshot()
            .orders
            .iter()
            .find(|o| o.id == order_id)
            .unwrap();
        assert_eq!(order.status, PaperOrderStatus::Filled);
        assert_eq!(order.filled_quantity, 1.0);
        assert_eq!(order.average_fill_price, Some(100.5)); // ask, not last
        let position = engine
            .snapshot()
            .positions
            .iter()
            .find(|p| p.instrument.key == "Binance:BTCUSDT")
            .unwrap();
        assert_eq!(position.signed_quantity, 1.0);
    }

    #[test]
    fn limit_order_waits_for_a_crossing_price() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 110.0)).unwrap();
        // Buy limit at 100; executable 110.5 is above the limit → no fill.
        let order_id = engine
            .submit(request(account, PaperOrderType::Limit, 1.0))
            .unwrap();
        assert_eq!(
            engine
                .snapshot()
                .orders
                .iter()
                .find(|o| o.id == order_id)
                .unwrap()
                .status,
            PaperOrderStatus::Working
        );

        // Price drops to 99 → executable 99.5 crosses the buy limit → fills at 99.5.
        engine.process(quote("Binance:BTCUSDT", 99.0)).unwrap();
        let order = engine
            .snapshot()
            .orders
            .iter()
            .find(|o| o.id == order_id)
            .unwrap();
        assert_eq!(order.status, PaperOrderStatus::Filled);
        assert_eq!(order.average_fill_price, Some(99.5));
    }

    #[test]
    fn buy_then_sell_realizes_pnl() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine
            .submit(request(account, PaperOrderType::Market, 2.0))
            .unwrap();
        engine.process(quote("Binance:BTCUSDT", 150.0)).unwrap();
        engine
            .submit(PaperOrderRequest {
                side: PaperOrderSide::Sell,
                ..request(account, PaperOrderType::Market, 1.0)
            })
            .unwrap();

        let account = engine
            .snapshot()
            .accounts
            .iter()
            .find(|a| a.id == account)
            .unwrap();
        // Sold 1 at bid 149.5 (entry avg 100.5) → gross 49.0, no commission.
        assert!((account.realized_pnl - 49.0).abs() < 1e-9);
        let position = engine
            .snapshot()
            .positions
            .iter()
            .find(|p| p.instrument.key == "Binance:BTCUSDT")
            .unwrap();
        assert_eq!(position.signed_quantity, 1.0);
    }

    #[test]
    fn insufficient_funds_rejects_the_order() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        let result = engine.submit(request(account, PaperOrderType::Market, 10_000.0));
        assert!(matches!(
            result,
            Err(PaperTradingError::InsufficientFunds { .. })
        ));
        assert!(
            engine.snapshot().orders.is_empty()
                || engine.snapshot().orders[0].status == PaperOrderStatus::Rejected
        );
    }

    #[test]
    fn cancel_only_works_on_a_live_order() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 110.0)).unwrap();
        let order_id = engine
            .submit(request(account, PaperOrderType::Limit, 1.0))
            .unwrap();
        engine.cancel(order_id).unwrap();
        assert_eq!(
            engine
                .snapshot()
                .orders
                .iter()
                .find(|o| o.id == order_id)
                .unwrap()
                .status,
            PaperOrderStatus::Canceled
        );
        assert!(matches!(
            engine.cancel(order_id),
            Err(PaperTradingError::InvalidTransition)
        ));
    }

    #[test]
    fn market_order_without_a_quote_is_rejected() {
        let (mut engine, account) = engine_with_account();
        assert!(matches!(
            engine.submit(request(account, PaperOrderType::Market, 1.0)),
            Err(PaperTradingError::NoMarketData)
        ));
    }

    // MARK: Funds and protection

    fn find(engine: &PaperTradingEngine, id: u64) -> &PaperOrder {
        engine
            .snapshot()
            .orders
            .iter()
            .find(|order| order.id == id)
            .unwrap()
    }

    fn sell_limit(account_id: u64, quantity: f64) -> PaperOrderRequest {
        PaperOrderRequest {
            side: PaperOrderSide::Sell,
            limit_price: Some(200.0),
            ..request(account_id, PaperOrderType::Limit, quantity)
        }
    }

    fn bracketed_buy(account_id: u64, quantity: f64) -> PaperOrderRequest {
        PaperOrderRequest {
            take_profit: Some(120.0),
            stop_loss: Some(50.0),
            ..request(account_id, PaperOrderType::Market, quantity)
        }
    }

    fn market(engine: &mut PaperTradingEngine, account: u64, side: PaperOrderSide, quantity: f64) {
        engine
            .submit(PaperOrderRequest {
                side,
                ..request(account, PaperOrderType::Market, quantity)
            })
            .unwrap();
    }

    /// 0.1 + 0.2 - 0.3 is 5.55e-17 in floats, and the other way round less than nothing.
    #[test]
    fn closing_what_several_fills_opened_leaves_no_position() {
        use PaperOrderSide::{Buy, Sell};
        for fills in [
            [(Buy, 0.1), (Buy, 0.2), (Sell, 0.3)],
            [(Buy, 0.3), (Sell, 0.1), (Sell, 0.2)],
        ] {
            let (mut engine, account) = engine_with_account();
            engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
            for (side, quantity) in fills {
                market(&mut engine, account, side, quantity);
            }
            assert_eq!(engine.snapshot().positions, [], "{fills:?}");
        }
    }

    #[test]
    fn a_position_of_float_noise_an_earlier_build_saved_is_dropped_with_its_exits() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine.submit(bracketed_buy(account, 0.3)).unwrap();
        assert!(!engine.has_unbookable(account));
        let mut snapshot = engine.into_snapshot();
        snapshot.positions[0].signed_quantity = 5.55e-17;
        let mut engine = PaperTradingEngine::new(snapshot);
        assert!(engine.has_unbookable(account));
        engine.retire_unbookable(account);
        assert_eq!(engine.snapshot().positions, []);
        assert!(working_protection(&engine).is_empty());
    }

    /// A stock is ordered in whole shares, but may be held in a fraction opened on a finer step.
    #[test]
    fn a_small_real_position_and_its_exits_are_kept_and_counted_in_full() {
        use PaperOrderSide::{Buy, Sell};
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine.submit(bracketed_buy(account, 1.0)).unwrap();
        let mut saved = engine.into_snapshot();
        let whole = |instrument: &mut PaperInstrument| {
            instrument.minimum_quantity = 1.0;
            instrument.quantity_increment = 1.0;
        };
        whole(&mut saved.positions[0].instrument);
        for held in [0.001, 0.0005, 0.000_000_01] {
            let mut saved = saved.clone();
            saved.positions[0].signed_quantity = held;
            let mut engine = PaperTradingEngine::new(saved);
            assert!(!engine.has_unbookable(account), "{held}");
            engine.retire_unbookable(account);
            assert_eq!(engine.snapshot().positions[0].signed_quantity, held);
            assert_eq!(working_protection(&engine).len(), 2, "{held}");
        }
        for (side, left) in [(Buy, 2.0005), (Sell, 0.0005)] {
            let mut saved = saved.clone();
            saved.positions[0].signed_quantity = 1.0005;
            let mut engine = PaperTradingEngine::new(saved);
            let mut order = PaperOrderRequest {
                side,
                ..request(account, PaperOrderType::Market, 1.0)
            };
            whole(&mut order.instrument);
            engine.submit(order).unwrap();
            let held = engine.snapshot().positions[0].signed_quantity;
            assert!((held - left).abs() < 1e-12, "{side:?}: {held}");
        }
    }

    #[test]
    fn a_reversed_position_starts_with_nothing_realized() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        market(&mut engine, account, PaperOrderSide::Buy, 1.0);
        engine.process(quote("Binance:BTCUSDT", 120.0)).unwrap();
        market(&mut engine, account, PaperOrderSide::Sell, 2.0);
        let position = &engine.snapshot().positions[0];
        assert_eq!(position.signed_quantity, -1.0);
        assert_eq!(position.realized_gross_pnl, 0.0);
        assert!(engine.snapshot().closed_trades[0].gross_pnl > 0.0);
    }

    #[test]
    fn an_entry_keeps_its_take_profit_and_stop_loss_on_their_own_sides() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 105.0)).unwrap();
        let limit = |take_profit, stop_loss| PaperOrderRequest {
            take_profit: Some(take_profit),
            stop_loss: Some(stop_loss),
            ..request(account, PaperOrderType::Limit, 1.0)
        };
        for inverted in [
            limit(99.0, 95.0),
            limit(110.0, 101.0),
            PaperOrderRequest {
                kind: PaperOrderType::Market,
                limit_price: None,
                ..limit(104.0, 95.0)
            },
        ] {
            assert!(matches!(
                engine.submit(inverted),
                Err(PaperTradingError::InvalidPrice(_))
            ));
        }
        assert!(engine.snapshot().orders.is_empty());
        let id = engine.submit(limit(103.0, 95.0)).unwrap();
        // Dragged alone past either exit it is refused; with them it moves.
        assert!(engine.move_order(id, 104.0, false).is_err());
        assert!(engine.move_order(id, 94.0, false).is_err());
        assert_eq!(find(&engine, id).limit_price, Some(100.0));
        let change = PaperOrderChanges {
            limit_price: Some(94.0),
            ..PaperOrderChanges::default()
        };
        assert!(engine.modify(id, change).is_err());
        engine.move_order(id, 94.0, true).unwrap();
        assert_eq!(find(&engine, id).stop_loss, Some(89.0));
        assert!(engine.move_order(id, 96.0, false).is_ok());
    }

    fn working_protection(engine: &PaperTradingEngine) -> Vec<&PaperOrder> {
        engine
            .snapshot()
            .orders
            .iter()
            .filter(|order| order.role != PaperOrderRole::Entry && order.status.is_working())
            .collect()
    }

    #[test]
    fn resting_brackets_survive_a_save_move_and_later_fill() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 110.0)).unwrap();
        let entry = engine
            .submit(PaperOrderRequest {
                kind: PaperOrderType::Limit,
                limit_price: Some(100.0),
                ..bracketed_buy(account, 1.0)
            })
            .unwrap();
        assert!(working_protection(&engine).is_empty());
        let saved = serde_json::to_string(engine.snapshot()).unwrap();
        let mut engine = PaperTradingEngine::new(serde_json::from_str(&saved).unwrap());
        engine.move_order(entry, 98.0, true).unwrap();
        engine.move_order(entry, 99.0, false).unwrap();
        assert_eq!(find(&engine, entry).take_profit, Some(118.0));
        assert_eq!(find(&engine, entry).stop_loss, Some(48.0));
        engine.process(quote("Binance:BTCUSDT", 97.0)).unwrap();
        let exits = working_protection(&engine);
        assert_eq!(exits.len(), 2);
        assert!(exits.iter().all(|leg| leg.parent_order_id == Some(entry)));
        assert!(exits.iter().any(|leg| leg.limit_price == Some(118.0)));
        assert!(exits.iter().any(|leg| leg.stop_price == Some(48.0)));
        engine.process(quote("Binance:BTCUSDT", 47.0)).unwrap();
        assert!(working_protection(&engine).is_empty());
        assert!(engine.snapshot().positions.is_empty());
    }

    #[test]
    fn shift_drag_checks_the_whole_pair_before_moving_or_evaluating_either_leg() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        let entry = engine.submit(bracketed_buy(account, 1.0)).unwrap();
        let other = engine.submit(bracketed_buy(account, 1.0)).unwrap();
        let legs = working_protection(&engine);
        let child = |limit: bool| {
            legs.iter()
                .find(|leg| {
                    leg.parent_order_id == Some(entry) && leg.limit_price.is_some() == limit
                })
                .unwrap()
                .id
        };
        let (take, stop) = (child(true), child(false));
        let before = engine.snapshot().clone();
        assert!(engine.move_order(take, 70.0, true).is_err());
        assert_eq!(engine.snapshot(), &before);
        engine.move_order(stop, 54.0, true).unwrap();
        assert_eq!(find(&engine, take).limit_price, Some(124.0));
        assert_eq!(find(&engine, stop).stop_price, Some(54.0));
        assert_eq!(
            working_protection(&engine)
                .iter()
                .find(|leg| leg.parent_order_id == Some(other) && leg.limit_price.is_some())
                .unwrap()
                .limit_price,
            Some(120.0)
        );
        engine.shift_exits(account, "Binance:BTCUSDT", 2.0).unwrap();
        assert_eq!(find(&engine, stop).stop_price, Some(56.0));
        assert_eq!(find(&engine, take).limit_price, Some(126.0));
        assert_eq!(engine.snapshot().positions, before.positions);
        engine.move_order(take, 98.0, true).unwrap();
        assert_eq!(find(&engine, take).status, PaperOrderStatus::Filled);
        assert!(!find(&engine, stop).status.is_working());
        assert_eq!(working_protection(&engine).len(), 2);
    }

    #[test]
    fn moving_a_pending_stop_limit_with_shift_translates_each_level() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 90.0)).unwrap();
        let entry = engine
            .submit(PaperOrderRequest {
                kind: PaperOrderType::StopLimit,
                stop_price: Some(100.0),
                limit_price: Some(102.0),
                ..bracketed_buy(account, 1.0)
            })
            .unwrap();
        engine.move_order(entry, 104.0, true).unwrap();
        let moved = find(&engine, entry);
        assert_eq!(moved.stop_price, Some(104.0));
        assert_eq!(moved.limit_price, Some(106.0));
        assert_eq!(moved.take_profit, Some(124.0));
        assert_eq!(moved.stop_loss, Some(54.0));
    }

    fn small_engine(balance: f64, settings: PaperAccountSettings) -> (PaperTradingEngine, u64) {
        let mut engine = PaperTradingEngine::new(PaperTradingSnapshot::default());
        let id = engine
            .create_account("Small", PaperCurrency::Usd, balance, settings)
            .unwrap();
        (engine, id)
    }

    #[test]
    fn a_modification_cannot_grow_an_order_past_the_funds() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 110.0)).unwrap();
        let id = engine
            .submit(request(account, PaperOrderType::Limit, 1.0))
            .unwrap();
        let result = engine.modify(
            id,
            PaperOrderChanges {
                quantity: Some(2_000.0),
                ..PaperOrderChanges::default()
            },
        );
        assert!(matches!(
            result,
            Err(PaperTradingError::InsufficientFunds { .. })
        ));
        assert_eq!(find(&engine, id).original_quantity, 1.0);
        assert_eq!(find(&engine, id).reserved_margin, 100.0);
        // A modification that still fits goes through, and is not charged against itself.
        engine
            .modify(
                id,
                PaperOrderChanges {
                    quantity: Some(1_000.0),
                    ..PaperOrderChanges::default()
                },
            )
            .unwrap();
        assert_eq!(find(&engine, id).reserved_margin, 100_000.0);
    }

    #[test]
    fn exits_beyond_the_position_reserve_margin_for_the_short_they_could_open() {
        let (mut engine, account) = small_engine(1_000.0, PaperAccountSettings::default());
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine
            .submit(request(account, PaperOrderType::Market, 5.0))
            .unwrap();
        let first = engine.submit(sell_limit(account, 5.0)).unwrap();
        assert_eq!(find(&engine, first).reserved_margin, 0.0);
        // The position is already spoken for by the first exit, so a second one opens a short.
        let second = engine.submit(sell_limit(account, 5.0));
        assert!(matches!(
            second,
            Err(PaperTradingError::InsufficientFunds { .. })
        ));
    }

    #[test]
    fn overlapping_exits_on_a_funded_account_each_reserve_what_they_could_open() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine
            .submit(request(account, PaperOrderType::Market, 1.0))
            .unwrap();
        let first = engine.submit(sell_limit(account, 1.0)).unwrap();
        let second = engine.submit(sell_limit(account, 1.0)).unwrap();
        let third = engine.submit(sell_limit(account, 1.0)).unwrap();
        assert_eq!(find(&engine, first).reserved_margin, 0.0);
        assert_eq!(find(&engine, second).reserved_margin, 200.0);
        assert_eq!(find(&engine, third).reserved_margin, 200.0);
    }

    #[test]
    fn a_fill_that_gaps_past_the_reserved_price_is_refused() {
        let (mut engine, account) = small_engine(1_000.0, PaperAccountSettings::default());
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        let id = engine
            .submit(PaperOrderRequest {
                stop_price: Some(101.0),
                ..request(account, PaperOrderType::Stop, 9.0)
            })
            .unwrap();
        assert_eq!(find(&engine, id).status, PaperOrderStatus::Working);

        // The stop reserved 9 x 101; the market gaps to 200.5 and the fill would cost twice that.
        engine.process(quote("Binance:BTCUSDT", 200.0)).unwrap();
        let order = find(&engine, id);
        assert_eq!(order.status, PaperOrderStatus::Rejected);
        assert!(order.rejection_reason.is_some());
        assert!(engine.snapshot().positions.is_empty());
        assert!(
            engine
                .snapshot()
                .order_events
                .iter()
                .any(|event| event.order_id == id && event.kind == PaperOrderEventKind::Rejected)
        );
    }

    #[test]
    fn commission_counts_toward_the_funds_an_opening_order_needs() {
        let settings = PaperAccountSettings {
            commission: PaperCommissionConfiguration::FixedPerOrder { value: 50.0 },
            ..PaperAccountSettings::default()
        };
        let (mut engine, account) = small_engine(1_000.0, settings);
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        // 9.9 x 100.5 = 994.95 fits 1,000 alone; with the 50 fee it does not.
        let result = engine.submit(request(account, PaperOrderType::Market, 9.9));
        assert!(matches!(
            result,
            Err(PaperTradingError::InsufficientFunds { .. })
        ));
    }

    #[test]
    fn closing_is_never_refused_for_its_commission() {
        let settings = PaperAccountSettings {
            commission: PaperCommissionConfiguration::FixedPerOrder { value: 50.0 },
            ..PaperAccountSettings::default()
        };
        let (mut engine, account) = small_engine(1_000.0, settings);
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine
            .submit(request(account, PaperOrderType::Market, 9.0))
            .unwrap();
        engine
            .submit(PaperOrderRequest {
                side: PaperOrderSide::Sell,
                ..request(account, PaperOrderType::Market, 9.0)
            })
            .unwrap();
        assert!(engine.snapshot().positions.is_empty());
    }

    #[test]
    fn reversing_a_position_cancels_the_protection_that_would_now_add_to_it() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine.submit(bracketed_buy(account, 1.0)).unwrap();
        assert_eq!(working_protection(&engine).len(), 2);

        engine
            .submit(PaperOrderRequest {
                side: PaperOrderSide::Sell,
                ..request(account, PaperOrderType::Market, 2.0)
            })
            .unwrap();
        assert_eq!(engine.snapshot().positions[0].signed_quantity, -1.0);
        assert!(working_protection(&engine).is_empty());
        let canceled = engine
            .snapshot()
            .order_events
            .iter()
            .filter(|event| {
                event.kind == PaperOrderEventKind::Canceled && event.message.contains("reversed")
            })
            .count();
        assert_eq!(canceled, 2, "both exits are audited");
    }

    #[test]
    fn a_take_profit_fill_audits_the_cancel_of_its_stop() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine.submit(bracketed_buy(account, 1.0)).unwrap();
        let stop = engine
            .snapshot()
            .orders
            .iter()
            .find(|order| order.role == PaperOrderRole::StopLoss)
            .unwrap()
            .id;

        engine.process(quote("Binance:BTCUSDT", 125.0)).unwrap();
        assert!(engine.snapshot().positions.is_empty());
        assert_eq!(find(&engine, stop).status, PaperOrderStatus::Canceled);
        assert!(
            engine
                .snapshot()
                .order_events
                .iter()
                .any(|event| event.order_id == stop && event.kind == PaperOrderEventKind::Canceled)
        );
    }

    #[test]
    fn a_partial_close_shrinks_protection_to_what_is_left() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine.submit(bracketed_buy(account, 2.0)).unwrap();
        engine
            .submit(PaperOrderRequest {
                side: PaperOrderSide::Sell,
                ..request(account, PaperOrderType::Market, 1.0)
            })
            .unwrap();
        let protection = working_protection(&engine);
        assert_eq!(protection.len(), 2);
        assert!(
            protection
                .iter()
                .all(|order| order.original_quantity == 1.0)
        );
    }

    #[test]
    fn an_entry_that_only_reduces_arms_no_protection() {
        let (mut engine, account) = engine_with_account();
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine
            .submit(request(account, PaperOrderType::Market, 1.0))
            .unwrap();
        engine
            .submit(PaperOrderRequest {
                side: PaperOrderSide::Sell,
                take_profit: Some(90.0),
                stop_loss: Some(150.0),
                ..request(account, PaperOrderType::Market, 1.0)
            })
            .unwrap();
        assert!(engine.snapshot().positions.is_empty());
        assert!(working_protection(&engine).is_empty());
    }
    /// The table writes each line from its note, so the note must say what the stored English
    /// sentence says: a sentence and its note that drift apart would show two different stories.
    #[test]
    fn every_line_of_the_history_has_a_note_that_says_what_the_sentence_says() {
        let (mut engine, account) = small_engine(1_000.0, PaperAccountSettings::default());
        engine.process(quote("Binance:BTCUSDT", 100.0)).unwrap();
        engine
            .submit(PaperOrderRequest {
                take_profit: Some(120.0),
                stop_loss: Some(90.0),
                ..request(account, PaperOrderType::Market, 1.0)
            })
            .unwrap();
        let resting = engine.submit(sell_limit(account, 1.0)).unwrap();
        engine.cancel(resting).unwrap();
        // Too big for the account: refused, and the refusal is a line too.
        assert!(
            engine
                .submit(request(account, PaperOrderType::Market, 500.0))
                .is_err()
        );
        // The market takes the position out through its take-profit.
        engine.process(quote("Binance:BTCUSDT", 130.0)).unwrap();

        let snapshot = engine.snapshot();
        assert!(
            snapshot.order_events.len() >= 6,
            "the scenario writes lines"
        );
        for event in &snapshot.order_events {
            let note = event.note.as_ref().expect("every event has a note");
            assert_eq!(note.text(), event.message, "{:?}", event.kind);
        }
        for entry in &snapshot.journal {
            let note = entry.note.as_ref().expect("every journal line has a note");
            assert_eq!(note.text(), entry.message);
        }
    }

    #[test]
    fn a_line_written_before_notes_existed_shows_its_sentence() {
        let old = r#"{"id":1,"account_id":1,"timestamp":5,"message":"PAPER account created with 1000 Usd"}"#;
        let entry: PaperJournalEntry = serde_json::from_str(old).expect("old rows still read");
        assert_eq!(entry.note, None);
        assert_eq!(entry.text(), "PAPER account created with 1000 Usd");
        // A new line stores its note, and an old build skips what it does not know.
        let written = serde_json::to_value(PaperJournalEntry {
            note: Some(PaperNote::OrderAccepted),
            ..entry
        })
        .unwrap();
        assert_eq!(written["note"]["note"], "order_accepted");
    }

    #[test]
    fn slippage_never_fills_a_limit_worse_than_its_limit_or_a_sell_at_zero() {
        let mut engine = PaperTradingEngine::new(PaperTradingSnapshot::default());
        let account = engine
            .create_account(
                "Slippage",
                PaperCurrency::Usd,
                100_000.0,
                PaperAccountSettings {
                    slippage_ticks: 5.0,
                    ..PaperAccountSettings::default()
                },
            )
            .unwrap();
        let mut buy_limit = request(account, PaperOrderType::Limit, 1.0);
        buy_limit.instrument.tick_size = 1.0;
        buy_limit.limit_price = Some(100.0);
        let buy_key = buy_limit.instrument.key.clone();
        let id = engine.submit(buy_limit).unwrap();
        engine.process(quote(&buy_key, 99.0)).unwrap();
        let fill = engine
            .snapshot()
            .fills
            .iter()
            .find(|f| f.order_id == id)
            .unwrap()
            .clone();
        assert!(
            fill.price <= 100.0,
            "buy limit slipped above limit: {}",
            fill.price
        );

        // Polymarket-style tiny price: 0.002 - 5 * 0.001 would go negative without a positive floor.
        let mut sell = request(account, PaperOrderType::Market, 1.0);
        sell.instrument = PaperInstrument {
            tick_size: 0.001,
            quantity_increment: 1.0,
            minimum_quantity: 1.0,
            ..instrument("TINY")
        };
        sell.side = PaperOrderSide::Sell;
        engine
            .process(PaperQuote {
                instrument_key: sell.instrument.key.clone(),
                bid: Some(0.002),
                ask: Some(0.003),
                last: Some(0.002),
                timestamp: now_ms(),
                is_market_open: true,
            })
            .unwrap();
        let sell_id = engine.submit(sell).unwrap();
        let sell_fill = engine
            .snapshot()
            .fills
            .iter()
            .find(|f| f.order_id == sell_id)
            .unwrap()
            .clone();
        assert!(
            sell_fill.price > 0.0,
            "sell fill must stay positive: {}",
            sell_fill.price
        );
        assert!(engine.snapshot().integrity_issues().is_empty());
    }
}
