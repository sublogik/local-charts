//! Additional demand from columns and the company card. Reuse the host and
//! glance workers. Loading a column must never buy another quote line.
use super::history::Daily;
use crate::host::fundamentals::FundamentalsHost;
use crate::service::{self, discovery::trend::TrendLoader, notify::Notify};
use crate::ui::watchlist::{sidebar::WatchlistSidebarState, values::Needs};
use degenview_fundamentals::{Part, Priority};
use eframe::egui;
use local_charts_market_core::InstrumentId;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) struct Sources {
    pub daily: Daily,
    pub day: TrendLoader,
    gateway: Option<u64>,
    cursor: usize,
    next: Option<Instant>,
    swept: i64,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            daily: Daily::default(),
            day: TrendLoader::last_day(service::glance_klines),
            gateway: None,
            cursor: 0,
            next: None,
            swept: 0,
        }
    }
}

fn company(
    host: Option<&FundamentalsHost>,
    ctx: &egui::Context,
    needs: Needs,
    id: &InstrumentId,
    priority: Priority,
) {
    let Some(host) = host else { return };
    let parts: &[_] = match (needs.facts, needs.filings, needs.actions) {
        (true, _, true) => &[Part::Filings, Part::Facts, Part::Actions],
        (true, _, false) => &[Part::Filings, Part::Facts],
        (false, true, true) => &[Part::Filings, Part::Actions],
        (false, true, false) => &[Part::Filings],
        (false, false, true) => &[Part::Actions],
        (false, false, false) => return,
    };
    host.view(ctx, id, parts, priority);
}

impl Sources {
    pub fn poll(&mut self, now: i64) {
        // A local marker. This never probes a port or tries to connect.
        let generation = service::ibkr::search_state().0;
        if self.gateway != Some(generation) {
            if self.gateway.is_some() {
                self.day = TrendLoader::last_day(service::glance_klines);
            }
            self.gateway = Some(generation);
        }
        self.daily.poll(generation, now);
        if self.swept != now / 1000 {
            self.daily.expire(now);
            self.swept = now / 1000;
        }
    }

    pub fn request(
        &mut self,
        ctx: &egui::Context,
        sidebar: &WatchlistSidebarState,
        host: Option<&FundamentalsHost>,
        now: i64,
        notify: Notify,
    ) {
        self.daily.request(ctx, sidebar, now, &notify);
        let arrived: Arc<dyn Fn() + Send + Sync> = Arc::new(move || notify.notify());
        let month = service::month_trends();
        month.request(sidebar.trend_demand(), Arc::clone(&arrived));
        if sidebar.columns.day {
            self.day
                .request(sidebar.drawn_markets(), Arc::clone(&arrived));
        }
        if let Some(id) = sidebar.detail_demand() {
            if sidebar.detail_day {
                self.day
                    .request(std::slice::from_ref(id), Arc::clone(&arrived));
            }
            if sidebar.detail_month {
                month.request(std::slice::from_ref(id), Arc::clone(&arrived));
            }
        }
        let visible = sidebar.columns;
        if visible.actions || visible.filings || visible.facts {
            for id in sidebar.drawn_markets() {
                company(host, ctx, visible, id, Priority::Visible);
            }
        }
        let sort = sidebar.sorting;
        if !(sort.actions || sort.facts || sort.month || sort.day) {
            return;
        }
        // Only a sort justifies going beyond the visible page. Feed one more
        // market at a time. Never flood EDGAR when a large list changes order.
        let tick = Instant::now();
        if self.next.is_none_or(|at| tick >= at) {
            self.next = Some(tick + Duration::from_millis(500));
            if let Some((i, id)) = sidebar.candidates(self.cursor).next() {
                self.cursor = i + 1;
                company(host, ctx, sort, id, Priority::Background);
                if sort.month {
                    month.request(std::slice::from_ref(id), Arc::clone(&arrived));
                }
                if sort.day {
                    self.day.request(std::slice::from_ref(id), arrived);
                }
            }
        }
    }
}
