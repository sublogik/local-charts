//! Read the same IBKR account group as the Positions page. A venue without
//! daily results can supply only its own working orders.
use super::ChartWorkspace;
use crate::{
    host::account::AccountHost,
    i18n::tr,
    model::{broker::venue::TradingVenue, portfolio::format::MASK},
    trading::{
        ibkr::{
            balances::Money,
            port::Interest,
            snapshot::{DOUBT_AFTER_MS, Snapshot},
            standing::{AccountId, Standing},
        },
        model::{Binding, VenueKind},
    },
    ui::{account, workspace::bottom_bar::Account},
};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Cache {
    totals: Option<Totals>,
    renewed: Option<Instant>,
    working: Option<(TradingVenue, u64, usize)>,
}

/// Avoid scanning completed orders and decoding every account balance on each frame.
struct Totals {
    revision: u64,
    accounts: Vec<AccountId>,
    daily: Option<(Money, i64)>,
    positions: usize,
    orders: Option<usize>,
}

impl Totals {
    fn read(book: &Snapshot, accounts: Vec<AccountId>) -> Self {
        let daily = account::summary::daily_result(book, &accounts);
        let positions = book
            .positions
            .iter()
            .filter(|p| accounts.contains(&p.news.account) && p.news.quantity != 0.)
            .count();
        // An order that disappeared without an explanation makes the count uncertain.
        let orders = if book.orders_refused {
            None
        } else {
            book.orders
                .iter()
                .filter(|o| accounts.contains(&o.news.account))
                .try_fold(0, |n, o| {
                    (!o.in_doubt).then(|| n + usize::from(o.is_open()))
                })
        };
        Self {
            revision: book.revision,
            accounts,
            daily,
            positions,
            orders,
        }
    }

    fn display(&self, now: i64, standing: Standing, private: bool, counts: bool) -> Account {
        let mut result = Account {
            ibkr: true,
            paper: standing == Standing::Paper,
            positions: (counts && !private).then_some(self.positions),
            orders: (counts && !private).then_some(self.orders).flatten(),
            masked_orders: counts && private,
            ..Default::default()
        };
        // A dormant stream retains its last result. Wait for a current one on waking.
        if let Some((daily, at)) = &self.daily
            && (0..=DOUBT_AFTER_MS).contains(&now.saturating_sub(*at))
        {
            if private {
                result.profit = Some(MASK.to_owned());
            } else {
                result.profit =
                    Some(account::text::Mask(false).gain(Some(daily.amount), &daily.currency));
                result.direction = daily
                    .amount
                    .partial_cmp(&0.)
                    .unwrap_or(std::cmp::Ordering::Equal) as i8;
                result.details.push((tr!("Time"), account::clock(*at)));
            }
        }
        result
    }
}

fn signed_in(
    kind: VenueKind,
    before: &Binding,
    after: &Binding,
    ready: bool,
    orders: Option<usize>,
) -> Option<Account> {
    if kind == VenueKind::Simulated || !ready || before.account.is_empty() || before != after {
        return None;
    }
    Some(Account {
        paper: kind == VenueKind::Test,
        masked_orders: orders.is_none(),
        orders,
        ..Default::default()
    })
}

impl ChartWorkspace {
    pub(crate) fn set_account_host(&mut self, host: &AccountHost) {
        self.ibkr.get_or_insert_with(|| host.clone());
    }

    pub(in crate::workspace) fn release_bar_profit(&mut self) {
        if self.bottom.account.renewed.take().is_some()
            && let Some(host) = &self.ibkr
        {
            host.show(super::owner(self.id), Interest::default());
        }
    }

    pub(super) fn follow_bar_profit(&mut self, ctx: &egui::Context, visible: bool) {
        if !visible {
            self.release_bar_profit();
            return;
        }
        // Only renew the account total. The position table reads existing
        // results and never requests per-position streams or faster polling.
        if let Some(host) = &self.ibkr {
            const RENEW: Duration = Duration::from_secs(1);
            let cache = &mut self.bottom.account;
            if cache.renewed.is_none_or(|at| at.elapsed() >= RENEW) {
                host.show(
                    super::owner(self.id),
                    Interest {
                        showing: true,
                        ..Default::default()
                    },
                );
                cache.renewed = Some(Instant::now());
            }
            ctx.request_repaint_after(RENEW);
        }
    }

    pub(super) fn status_account(
        &mut self,
        now: i64,
        private: bool,
        orders: bool,
        table: bool,
    ) -> Option<Account> {
        if let Some(host) = &self.ibkr {
            let view = host.view();
            if let Some((accounts, standing)) = account::confirmed_accounts(&view, now) {
                let cache = &mut self.bottom.account;
                let snapshot = &view.snapshot;
                let private = private || view.choices.hides_amounts;
                if cache.totals.as_ref().is_none_or(|totals| {
                    totals.revision != snapshot.revision || totals.accounts != accounts
                }) {
                    cache.totals = Some(Totals::read(snapshot, accounts));
                }
                let totals = cache.totals.as_ref()?;
                let mut shown = totals.display(now, standing, private, orders);
                if table && orders && !private {
                    shown.rows =
                        super::tray::positions(&view, &totals.accounts, &self.quote_book, now);
                }
                return Some(shown);
            }
            self.bottom.account.totals = None;
        }
        if !orders {
            return None;
        }
        let (backend, _) = self.active_broker()?;
        let revision = self.status_broker_revision()?;
        let info = backend.info();
        let binding = backend.binding();
        if !backend.state().is_ready() {
            return None;
        }
        backend.account()?;
        // Building the panel's rows also formats every completed order.
        // Only pay for that work after a new snapshot has been published.
        let working = (!private).then(|| {
            if let Some((venue, stamp, n)) = self.bottom.account.working
                && venue == info.venue
                && stamp == revision
            {
                return n;
            }
            backend.orders().iter().filter(|o| o.working).count()
        });
        let result = signed_in(
            info.kind,
            &binding,
            &backend.binding(),
            backend.state().is_ready(),
            working,
        )?;
        if self.status_broker_revision()? != revision {
            return None;
        }
        self.bottom.account.working = working.map(|n| (info.venue, revision, n));
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_daily_total_needs_current_results_in_one_currency_for_every_account() {
        use crate::trading::ibkr::{event::Results, snapshot::Figures};
        use std::sync::Arc;
        let a = AccountId::new("first");
        let b = AccountId::new("second");
        let mut book = Snapshot {
            accounts: vec![a.clone(), b.clone()],
            orders_refused: true,
            ..Default::default()
        };
        let figures = |currency: &str, daily, at| Figures {
            account: [(("NetLiquidation".into(), currency.into()), "2000".into())].into(),
            results: Some(Results {
                daily: Some(daily),
                ..Default::default()
            }),
            results_ms: Some(at),
            ..Default::default()
        };
        let read = |book: &Snapshot, now| {
            Totals::read(book, book.accounts.clone()).display(now, Standing::Live, false, true)
        };
        Arc::make_mut(&mut book.figures).insert(a, figures("CAD", 2., 60));
        assert!(read(&book, 60).profit.is_none());
        Arc::make_mut(&mut book.figures).insert(b.clone(), figures("USD", -4., 65));
        assert!(read(&book, 65).profit.is_none());
        Arc::make_mut(&mut book.figures).insert(b, figures("CAD", -4., 65));
        let all = read(&book, 65);
        assert_eq!(all.profit.as_deref(), Some("-2.00 CAD"));
        assert_eq!(all.direction, -1);
        assert!(all.orders.is_none());
        assert!(read(&book, 61 + DOUBT_AFTER_MS).profit.is_none());
    }

    #[test]
    fn only_a_stable_signed_in_account_discloses_working_orders() {
        let first = Binding {
            account: "demo".into(),
            generation: 1,
        };
        let next = Binding {
            generation: 2,
            ..first.clone()
        };
        let blank = Binding::default();
        let live = VenueKind::Live;
        assert!(signed_in(live, &blank, &blank, true, Some(1)).is_none());
        assert!(signed_in(live, &first, &next, true, Some(1)).is_none());
        assert!(signed_in(live, &first, &first, false, Some(1)).is_none());
        assert!(signed_in(VenueKind::Simulated, &first, &first, true, Some(1)).is_none());
        let masked = signed_in(VenueKind::Test, &first, &first, true, None).unwrap();
        assert!(masked.paper && masked.masked_orders && masked.orders.is_none());
        let shown = signed_in(live, &first, &first, true, Some(8)).unwrap();
        assert!(!shown.paper && !shown.masked_orders);
        assert_eq!(shown.orders, Some(8));
        assert!(shown.positions.is_none() && shown.profit.is_none());
    }
}
