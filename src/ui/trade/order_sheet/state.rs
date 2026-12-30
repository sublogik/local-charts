//! What the sheet holds between frames: the typed order, the stage it is in, the message under the
//! button, and how a send, a review or a cancel moves it on.

use std::time::{Duration, Instant};

use degenview_brokers::{Decimal, MarketRef, Side};
use eframe::egui;

use crate::i18n::tr;
use crate::model::broker::venue::TradingVenue;
use crate::trading::backend::TradingBackend;
use crate::trading::draft::{CancelResult, SubmitResult, TradeDraft};
use crate::trading::model::{Binding, OrderClass};
use crate::trading::preview::PreviewSlot;
use crate::trading::task::Task;
use degenview_brokers::model::preview::PreviewGate;

pub(super) enum Stage {
    Editing,
    /// The review dialog is open, for the account and connection the figures in it were worked
    /// out against. The order goes only there.
    Confirming(Binding),
    Sending(Sent),
}

/// An order on its way: the venue's answer to come, and what it was sent for.
pub(super) struct Sent {
    pub(super) task: Task<SubmitResult>,
    pub(super) market: MarketRef,
    pub(super) venue: TradingVenue,
    pub(super) venue_name: String,
}

pub struct SheetState {
    pub draft: TradeDraft,
    /// The market the typed prices were for; a different chart starts the prices over.
    pub(super) market: Option<MarketRef>,
    pub(super) venue: Option<TradingVenue>,
    pub(super) prefilled: bool,
    /// The prices in the draft came from a click and have not been put on the tick yet.
    pub(super) snap_prices: bool,
    pub(super) preview: PreviewSlot,
    pub(super) stage: Stage,
    pub(super) notice: Option<(String, bool, Instant)>,
    pub(super) cancels: Vec<Task<CancelResult>>,
    /// Whether the open-orders list is unfolded; none until the user folds it either way.
    pub(super) orders_open: Option<bool>,
    /// Where the Buy/Sell button was drawn last frame, for the tests that press it.
    #[cfg(test)]
    pub(crate) button: Option<egui::Rect>,
    #[cfg(test)]
    pub(super) button_enabled: bool,
}

impl Default for SheetState {
    fn default() -> Self {
        Self {
            draft: TradeDraft::new(Side::Buy),
            market: None,
            venue: None,
            prefilled: false,
            snap_prices: false,
            preview: PreviewSlot::default(),
            stage: Stage::Editing,
            notice: None,
            cancels: Vec::new(),
            orders_open: None,
            #[cfg(test)]
            button: None,
            #[cfg(test)]
            button_enabled: false,
        }
    }
}

impl SheetState {
    /// Starts an order from somewhere else (a header pill, a click on the chart): the side, and a
    /// price where there is one. What was typed for another order is replaced.
    /// While an order is on its way the sheet stays that order's.
    pub fn start(&mut self, side: Side, class: Option<OrderClass>, price: Option<Decimal>) {
        if self.is_sending() {
            return;
        }
        let class = class.unwrap_or(self.draft.class);
        self.draft = match price {
            Some(price) => TradeDraft::at_price(side, class, price),
            None => {
                let mut draft = TradeDraft::new(side);
                draft.class = class;
                draft
            }
        };
        self.prefilled = price.is_some();
        // A clicked price is a raw float: it goes onto the market's tick once the market is known.
        self.snap_prices = price.is_some();
        self.drop_review();
    }

    /// Whether the button was pressable when it was last drawn.
    #[cfg(test)]
    pub(crate) fn button_enabled_for_test(&self) -> bool {
        self.button_enabled
    }

    /// The prices are typed, so the sheet need not fill one in from the market.
    #[cfg(test)]
    pub(crate) fn mark_prefilled_for_test(&mut self) {
        self.prefilled = true;
    }

    /// Whether the venue's preview failed (it could not be asked, or it errored).
    #[cfg(test)]
    pub(crate) fn preview_failed(&self) -> bool {
        matches!(self.preview.gate(Instant::now()), PreviewGate::Failed(_))
    }

    /// Asks the venue again (the "Try again" button).
    #[cfg(test)]
    pub(crate) fn retry_preview(&mut self) {
        self.preview.retry(Instant::now());
    }

    /// Whether the review dialog is open.
    #[cfg(test)]
    pub(crate) fn is_reviewing(&self) -> bool {
        matches!(self.stage, Stage::Confirming(_))
    }

    /// Whether an order is on its way to the venue.
    pub(crate) fn is_sending(&self) -> bool {
        matches!(self.stage, Stage::Sending(_))
    }

    /// The market of the order on its way.
    pub(super) fn sent_market(&self) -> Option<&MarketRef> {
        match &self.stage {
            Stage::Sending(sent) => Some(&sent.market),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn notice_text(&self) -> Option<&str> {
        self.notice.as_ref().map(|(text, _, _)| text.as_str())
    }

    /// Closes the review dialog without sending (a replay began). True when one was open.
    pub fn close_review(&mut self) -> bool {
        let open = matches!(self.stage, Stage::Confirming(_));
        if open {
            self.stage = Stage::Editing;
        }
        open
    }

    /// Closes the review dialog because what it describes is no longer there (not connected, another
    /// side or market). An order already on its way stays: until the venue has answered, a second
    /// one must not be sent.
    pub(super) fn drop_review(&mut self) {
        if matches!(self.stage, Stage::Confirming(_)) {
            self.stage = Stage::Editing;
        }
    }

    /// Points the sheet at `market` on `venue`. Prices typed for another market or venue mean
    /// nothing here, so they are dropped; the same market and venue leave it as it is. An order on
    /// its way keeps the sheet until the venue has answered.
    pub(crate) fn follow(&mut self, market: &MarketRef, venue: TradingVenue) {
        if self.is_sending() || (self.market.as_ref() == Some(market) && self.venue == Some(venue))
        {
            return;
        }
        if self.market.is_some() {
            self.draft.price_text.clear();
            self.draft.stop_text.clear();
            self.draft.size_text.clear();
            self.draft.take_profit_text.clear();
            self.draft.stop_loss_text.clear();
        }
        self.market = Some(market.clone());
        self.venue = Some(venue);
        self.prefilled = false;
        self.drop_review();
    }

    pub(super) fn say(&mut self, text: impl Into<String>, error: bool) {
        self.notice = Some((text.into(), error, Instant::now()));
    }

    /// Ends a review that no longer describes the order. It stands only while the order would still
    /// go where it was reviewed (if the account or the connection changed, the figures are for
    /// somewhere else), and on an answer that is still good (one that went stale while the dialog
    /// was open is not).
    pub(super) fn expire_review(&mut self, backend: &dyn TradingBackend, gate: &PreviewGate) {
        let Stage::Confirming(reviewed) = &self.stage else {
            return;
        };
        let text = if backend.binding() != *reviewed {
            tr!(
                "The account changed since you set this order up. Nothing was sent. Check the order again."
            )
        } else if !gate.allows_review() {
            tr!("The check of this order is out of date. Nothing was sent. Check the order again.")
        } else {
            return;
        };
        self.stage = Stage::Editing;
        self.say(text, true);
    }

    /// Takes the answers that have come, to a send and to cancels, and says them. Of several at
    /// once every error is said, before any success.
    pub(super) fn settle(&mut self, shown: Option<(&MarketRef, TradingVenue)>) {
        let sent = self.take_send_result(shown);
        let mut errors = self.poll_cancels();
        match sent {
            Some((text, true)) => errors.insert(0, text),
            Some((text, false)) if errors.is_empty() => self.say(text, false),
            _ => {}
        }
        if !errors.is_empty() {
            self.say(crate::i18n::join_sentences(&errors), true);
        }
    }

    /// Takes the venue's answer to a send, when it has one. `shown` is the market and venue the
    /// user has in front of them: an answer for another one names what it is about.
    fn take_send_result(
        &mut self,
        shown: Option<(&MarketRef, TradingVenue)>,
    ) -> Option<(String, bool)> {
        let Stage::Sending(sent) = &mut self.stage else {
            return None;
        };
        let result = sent.task.poll().cloned()?;
        let elsewhere = (shown != Some((&sent.market, sent.venue)))
            .then(|| (sent.market.symbol.clone(), sent.venue_name.clone()));
        self.stage = Stage::Editing;
        Some(match result {
            Ok(_) => {
                // What was typed for the order is done with, the side and prices stay. Nothing else
                // can have been typed: the form was that order's until now.
                self.draft.size_text.clear();
                self.draft.take_profit_text.clear();
                self.draft.stop_loss_text.clear();
                let text = match elsewhere {
                    None => tr!("Order placed.").to_owned(),
                    Some((market, venue)) => tr!(
                        "Order placed: {market} on {venue}.",
                        market = market,
                        venue = venue
                    ),
                };
                (text, false)
            }
            Err(text) => {
                let text = match elsewhere {
                    None => text,
                    Some((market, venue)) => tr!(
                        "Order for {market} on {venue}: {error}",
                        market = market,
                        venue = venue,
                        error = text
                    ),
                };
                (text, true)
            }
        })
    }

    /// Takes the answers that come while the sheet is closed, and hands back what there is to say.
    pub(crate) fn poll_closed(&mut self, ctx: &egui::Context) -> Option<(String, bool)> {
        if !self.is_sending() && self.cancels.is_empty() {
            return None;
        }
        self.settle(None);
        if self.is_sending() || !self.cancels.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        self.notice.take().map(|(text, error, _)| (text, error))
    }

    /// Takes the answers to cancels that have one; hands back why the ones that failed did.
    fn poll_cancels(&mut self) -> Vec<String> {
        let mut said = Vec::new();
        self.cancels.retain_mut(|task| match task.poll() {
            Some(Err(text)) => {
                said.push(text.clone());
                false
            }
            Some(Ok(())) => false,
            None => true,
        });
        said
    }
}

#[cfg(test)]
impl SheetState {
    /// An order on its way that its venue refuses at the next look.
    pub fn send_refused_for_test(&mut self, why: &'static str) {
        self.stage = Stage::Sending(Sent {
            task: Task::new(move || Some(Err(why.to_owned()))),
            market: MarketRef {
                source: "coinbase".to_owned(),
                symbol: "BTC-USD".to_owned(),
            },
            venue: TradingVenue::Paper,
            venue_name: "Paper".to_owned(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A sheet whose order is on its way, and the switch that lets the venue refuse it.
    fn sending() -> (SheetState, Arc<AtomicBool>) {
        let answered = Arc::new(AtomicBool::new(false));
        let mut state = SheetState::default();
        state.follow(&market("BTCUSDT"), TradingVenue::Paper);
        state.draft.size_text = "0.5".to_owned();
        let venue = Arc::clone(&answered);
        state.stage = Stage::Sending(Sent {
            task: Task::new(move || {
                venue
                    .load(Ordering::Relaxed)
                    .then(|| Err("Refused.".to_owned()))
            }),
            market: market("BTCUSDT"),
            venue: TradingVenue::Paper,
            venue_name: "Paper".to_owned(),
        });
        (state, answered)
    }

    fn market(symbol: &str) -> MarketRef {
        MarketRef {
            source: "binance".to_owned(),
            symbol: symbol.to_owned(),
        }
    }

    /// Dropping the order in flight would hide its answer and let the same order go out twice.
    #[test]
    fn an_order_on_its_way_stays_until_the_venue_answers() {
        let (mut state, answered) = sending();
        state.follow(&market("ETHUSDT"), TradingVenue::Paper);
        assert!(state.is_sending(), "another chart");
        state.follow(
            &market("ETHUSDT"),
            TradingVenue::Broker(degenview_brokers::BrokerId::new("coinbase")),
        );
        assert!(state.is_sending(), "another venue");
        state.start(Side::Sell, None, None);
        assert!(state.is_sending(), "another order");
        assert_eq!(state.market, Some(market("BTCUSDT")), "the form stays put");
        assert_eq!(state.venue, Some(TradingVenue::Paper));
        assert_eq!(state.draft.side, Side::Buy);
        assert_eq!(state.draft.size_text, "0.5");
        let ctx = egui::Context::default();
        assert_eq!(state.poll_closed(&ctx), None, "closed, no answer yet");
        assert!(state.is_sending());
        answered.store(true, Ordering::Relaxed);
        assert_eq!(
            state.poll_closed(&ctx),
            Some(("Order for BTCUSDT on Paper: Refused.".to_owned(), true)),
            "the answer is said with the sheet closed"
        );
        assert!(!state.is_sending());
    }

    #[test]
    fn every_failure_is_said_with_the_sheet_closed_whatever_settles_after_it() {
        let (mut state, answered) = sending();
        let ctx = egui::Context::default();
        let failed = || Task::ready(Err("Not found.".to_owned()));
        state.cancels.push(failed());
        let said = Some(("Not found.".to_owned(), true));
        assert_eq!(
            state.poll_closed(&ctx),
            said,
            "the order is still on its way"
        );
        answered.store(true, Ordering::Relaxed);
        state.cancels.push(failed());
        let (text, error) = state.poll_closed(&ctx).expect("both");
        assert!(
            text.contains("Refused.") && text.contains("Not found."),
            "{text}"
        );
        assert!(error);
    }

    #[test]
    fn an_answer_names_its_market_only_when_another_is_in_front() {
        for (shown, said) in [
            ("BTCUSDT", "Refused."),
            ("ETHUSDT", "Order for BTCUSDT on Paper: Refused."),
        ] {
            let (mut state, answered) = sending();
            answered.store(true, Ordering::Relaxed);
            state.settle(Some((&market(shown), TradingVenue::Paper)));
            assert_eq!(state.notice_text(), Some(said));
        }
    }
}
