//! The real program behind `door`. This is the only file of the account reader that holds an
//! `ibapi` client, and it calls nothing on it but questions: the test over the source lists the
//! functions it may call.

use super::door::{ApiSettings, Door, Failure, Feed, Heard, Link, Program, Stream};
use crate::service::wiring::message_rate;
use crate::trading::ibkr::event::READER_CLIENT;
use ibapi::accounts::{
    AccountSummaryResult, AccountSummaryTags, AccountUpdateMulti, LedgerOnly, PnL, PnLSingle,
    PositionUpdate,
};
use ibapi::client::blocking::{Client, Subscription};
use ibapi::notices::{NoticeEvent, NoticeStream, TwsLink};
use ibapi::orders::{ApiOnly, CompletedOrder, ExecutionFilter, Executions, OrderUpdate, Orders};
use ibapi::subscriptions::SubscriptionItem;
use std::time::Duration;

/// How long one question may go unanswered before the connection counts as silent.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);

/// The program where the app's market data found it.
pub(super) struct GatewayDoor;

impl Door for GatewayDoor {
    fn find(&self) -> Option<String> {
        let market_data = crate::service::wiring::tws_gateway();
        market_data.found_at().or_else(|| {
            market_data.probe_link();
            market_data.found_at()
        })
    }

    fn known(&self) -> Option<String> {
        crate::service::wiring::tws_gateway().found_at()
    }

    fn open(&self, endpoint: &str) -> Result<Box<dyn Program>, Failure> {
        let target = endpoint.to_owned();
        // No reconnecting by itself: ibapi's own keeps the first list of accounts, so a program
        // restarted under another login would be taken for the old one.
        let (client, notices) = Client::builder()
            .client_id(READER_CLIENT)
            .one_shot_timeout(ANSWER_WITHIN)
            .max_reconnect_attempts(0)
            .rate_limiter(message_rate::trading())
            .connector(move || crate::service::net::gateway::open(&target))
            .connect_with_notice_stream()
            .map_err(failure)?;
        Ok(Box::new(Connected { client, notices }))
    }
}

macro_rules! listen {
    ($asked:expr $(,)?) => {{
        let subscription: Subscription<_> = $asked.map_err(failure)?;
        let mut failed = None;
        Ok(Box::new(Listening(move || {
            heard(
                || subscription.try_next(),
                || subscription.is_terminated(),
                &mut failed,
            )
        })))
    }};
}

struct Connected {
    client: Client,
    notices: NoticeStream,
}

impl Program for Connected {
    fn accounts(&self) -> Vec<String> {
        self.client.handshake_managed_accounts().to_vec()
    }

    fn is_connected(&self) -> bool {
        self.client.is_connected()
    }

    fn link(&self) -> Link {
        let state = self.client.link_state();
        Link {
            down: matches!(state.tws, TwsLink::Lost { .. }),
            epoch: state.epoch,
        }
    }

    fn notice(&mut self) -> Option<NoticeEvent> {
        self.notices.try_next()
    }

    fn settings(&self) -> Result<ApiSettings, Failure> {
        let config = self.client.config().map_err(failure)?;
        let api = config.api.and_then(|api| api.settings);
        Ok(ApiSettings {
            read_only: api.as_ref().and_then(|api| api.read_only_api),
            resends_orders: api.and_then(|api| api.maintain_and_resubmit_orders_on_reconnect),
        })
    }

    fn is_answering(&self) -> Result<(), Failure> {
        self.client.server_time().map(|_| ()).map_err(failure)
    }

    fn order_events(&self) -> Stream<OrderUpdate> {
        listen!(self.client.order_update_stream())
    }

    fn open_orders(&self) -> Stream<Orders> {
        listen!(self.client.all_open_orders())
    }

    fn completed_orders(&self) -> Stream<CompletedOrder> {
        listen!(self.client.completed_orders(ApiOnly::No))
    }

    fn positions(&self) -> Stream<PositionUpdate> {
        listen!(self.client.positions())
    }

    fn executions(&self, days: Option<i32>) -> Stream<Executions> {
        listen!(self.client.executions(ExecutionFilter {
            last_n_days: days.unwrap_or(0),
            ..ExecutionFilter::default()
        }))
    }

    fn values(&self, account: &str, ledger: bool) -> Stream<AccountUpdateMulti> {
        let only = if ledger {
            LedgerOnly::Yes
        } else {
            LedgerOnly::No
        };
        listen!(
            self.client
                .account_updates_multi(only)
                .account(account)
                .subscribe(),
        )
    }

    fn summary(&self) -> Stream<AccountSummaryResult> {
        listen!(self.client.account_summary(
            "All",
            // Settled cash comes no other way.
            &[AccountSummaryTags::SETTLED_CASH],
        ))
    }

    fn account_results(&self, account: &str) -> Stream<PnL> {
        listen!(self.client.pnl(account).subscribe())
    }

    fn position_results(&self, account: &str, conid: i32) -> Stream<PnLSingle> {
        listen!(self.client.pnl_single(account, conid).subscribe())
    }
}

/// A subscription as the session reads it. `ibapi` names the trait its subscriptions share only to
/// itself, so each is wrapped where it is made (`listen!`) instead of in one generic function.
struct Listening<F>(F);

impl<T, F: FnMut() -> Heard<T>> Feed<T> for Listening<F> {
    fn hear(&mut self) -> Heard<T> {
        (self.0)()
    }
}

/// The next row of `next`, past the words about it, which the notice stream has as well.
fn heard<T>(
    mut next: impl FnMut() -> Option<Result<SubscriptionItem<T>, ibapi::Error>>,
    ended: impl Fn() -> bool,
    failed: &mut Option<Failure>,
) -> Heard<T> {
    if let Some(failure) = failed {
        return Heard::Failed(failure.clone());
    }
    loop {
        match next() {
            Some(Ok(SubscriptionItem::Data(row))) => return Heard::Row(row),
            Some(Ok(SubscriptionItem::Notice(_))) => {}
            Some(Ok(_)) => return Heard::Failed(failed.insert(Failure::Broken).clone()),
            Some(Err(error)) => return Heard::Failed(failed.insert(failure(error)).clone()),
            None if ended() => return Heard::End,
            None => return Heard::Quiet,
        }
    }
}

fn failure(error: ibapi::Error) -> Failure {
    use ibapi::Error as E;
    match error {
        E::Notice(notice) => Failure::Refused(notice.code),
        E::Timeout => Failure::Silent,
        E::TwsLinkLost => Failure::LinkDown,
        E::ClientIdInUse { .. } => Failure::IdTaken,
        E::ConnectionRejected(_) | E::PaperDisclaimerNotAccepted => Failure::NotAllowed,
        E::Io(_) | E::ConnectionFailed => Failure::NotRunning,
        E::ServerVersion { .. } => Failure::Unsupported,
        _ => Failure::Broken,
    }
}
