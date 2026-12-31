//! A chart tab borrows the alerts already monitored by the app. There is no
//! second evaluator, quote demand, history request or timer for the panel.
use super::{ChartWorkspace, WorkspaceAction};
use crate::clock::now_ms;
use crate::host::{alert::AlertHost, pine::subscription::PineSubscriptionHost};
use crate::i18n::tr;
use crate::model::alert::{PriceAlert, watch::Measure};
use crate::ui::{
    alert::{
        dock::{self, Action, List, Quote},
        script_list::ScriptAlertRow,
    },
    watchlist::frame,
};
use eframe::egui;
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Dock {
    sources: Option<Sources>,
    panel: Option<dock::State>,
}

struct Sources {
    prices: Arc<Mutex<AlertHost>>,
    scripts: Arc<Mutex<PineSubscriptionHost>>,
}

/// Published for the next frame only. The same app can have several visible
/// chart tabs, but hidden tabs should not keep a copy of a large list.
type Published = egui::cache::FramePublisher<usize, Snapshot>;

#[derive(Clone)]
struct Snapshot {
    stamp: crate::store::frame_cache::ChangeStamp,
    running: bool,
    list: Arc<List>,
}

impl Dock {
    pub(super) fn is_open(&self) -> bool {
        self.panel.is_some()
    }

    pub(super) fn toggle(&mut self) -> bool {
        if self.panel.take().is_none() {
            self.panel = Some(dock::State::default());
            true
        } else {
            false
        }
    }
}

impl Sources {
    /// Price rules change by identity. Health and script status can change
    /// independently. Never wait for a busy host or present stale coverage.
    fn read(
        &self,
        ctx: &egui::Context,
        store: &crate::store::SharedStore,
        now: i64,
    ) -> Result<Option<Arc<List>>, String> {
        read_list(ctx, &self.prices, &self.scripts, store, now)
    }
}

fn read_list(
    ctx: &egui::Context,
    prices: &Arc<Mutex<AlertHost>>,
    scripts: &Arc<Mutex<PineSubscriptionHost>>,
    store: &crate::store::SharedStore,
    now: i64,
) -> Result<Option<Arc<List>>, String> {
    let key = Arc::as_ptr(prices) as usize;
    // Script edits and the device's watch switch can change without
    // replacing the price rules. Check the same stamp as the store's
    // frame caches, even within a single refresh of the coverage clock.
    let stamp = {
        let Ok(db) = store.try_lock() else {
            return Ok(None);
        };
        db.change_stamp()
    };
    let cached = ctx.memory_mut(|m| m.caches.cache::<Published>().get(&key).cloned());
    let Ok(host) = prices.try_lock() else {
        return Ok(None);
    };
    if let Some(error) = host.load_error() {
        return Err(error.to_owned());
    }
    let price_rules = host.chart_rules();
    let running = host.health().running(now);
    let list = if let Some(snapshot) = cached.filter(|s| {
        Some(s.stamp) == stamp && s.running == running && s.list.current(&price_rules, now)
    }) {
        drop(host);
        snapshot.list
    } else {
        let health = host.health().clone();
        drop(host);
        let Ok(db) = store.try_lock() else {
            return Ok(None);
        };
        let muted = db.muted_alerts_cached();
        let subscriptions = db.pine_subscriptions_cached();
        drop(db);
        let Ok(pine) = scripts.try_lock() else {
            return Ok(None);
        };
        let script_rows = subscriptions
            .iter()
            .map(|rule| {
                ScriptAlertRow::from_subscription(
                    rule,
                    pine.data_status(rule.id).as_ref(),
                    pine.failure(rule.id).as_ref(),
                )
            })
            .collect();
        drop(pine);
        Arc::new(List::new(price_rules, &health, &muted, script_rows, now))
    };
    if let Some(stamp) = stamp {
        let snapshot = Snapshot {
            stamp,
            running,
            list: list.clone(),
        };
        ctx.memory_mut(|m| m.caches.cache::<Published>().set(key, snapshot));
    }
    Ok(Some(list))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show_detached_alert_dock(
    ui: &mut egui::Ui,
    state: &mut dock::State,
    prices: &Arc<Mutex<AlertHost>>,
    scripts: &Arc<Mutex<PineSubscriptionHost>>,
    store: &crate::store::SharedStore,
    quote_book: &crate::service::watchlist_quotes::WatchlistQuoteBook,
    fx_rates: &std::collections::HashMap<crate::model::alert::AlertCurrency, f64>,
    workspace: Option<&ChartWorkspace>,
) -> Option<Action> {
    if !ui.is_visible() || ui.input(|i| i.viewport().minimized == Some(true)) {
        return None;
    }
    let chart = workspace.and_then(|ws| {
        ws.resolved_focused_id()
            .and_then(|id| ws.charts.iter().find(|c| c.id == id && c.is_market()))
    });
    let unavailable = if workspace.is_some_and(|ws| ws.replay.is_active()) {
        Some(tr!("Alerts are not available during replay."))
    } else if !chart.is_some_and(|c| crate::ui::supports_alerts(c.source)) {
        Some(tr!("Alerts are not available for this chart."))
    } else {
        None
    };
    let now = now_ms();
    let list = read_list(ui.ctx(), prices, scripts, store, now);
    let input = dock::Input {
        list: list
            .as_ref()
            .map(|list| list.as_deref())
            .map_err(String::as_str),
        unavailable,
        candles: chart
            .filter(|_| unavailable.is_none())
            .map_or(&[][..], |c| &c.candles[..]),
        now,
    };
    let charts = workspace.map_or(&[][..], |ws| &ws.charts[..]);
    let shared_timeframe = workspace.map_or(local_charts_market_core::Timeframe::MINUTE_1, |ws| {
        ws.shared_timeframe
    });
    dock::show(ui, state, input, |rule, show_today| {
        quote(
            quote_book,
            fx_rates,
            rule,
            now,
            if show_today { charts } else { &[] },
            shared_timeframe,
        )
    })
}

impl ChartWorkspace {
    pub(crate) fn dock_alerts(&mut self, state: dock::State) {
        self.alert_dock.panel = Some(state);
    }

    pub(crate) fn has_alert_draft(&self) -> bool {
        self.alerts.has_draft()
    }

    pub(crate) fn open_alert_creator(&mut self) {
        self.create_alert_for_focused_chart();
    }

    pub(crate) fn edit_price_alert(&mut self, alert: &PriceAlert) {
        self.alerts.edit(alert);
    }

    pub(crate) fn set_alert_dock_sources(
        &mut self,
        prices: &Arc<Mutex<AlertHost>>,
        scripts: &Arc<Mutex<PineSubscriptionHost>>,
    ) {
        let sources = &mut self.alert_dock.sources;
        if sources
            .as_ref()
            .is_none_or(|s| !Arc::ptr_eq(prices, &s.prices) || !Arc::ptr_eq(scripts, &s.scripts))
        {
            *sources = Some(Sources {
                prices: prices.clone(),
                scripts: scripts.clone(),
            });
        }
    }

    pub(super) fn show_alert_dock(
        &mut self,
        ui: &mut egui::Ui,
        actions: &mut Vec<WorkspaceAction>,
    ) {
        if !self.alert_dock.is_open() {
            return;
        }
        let focused = self.resolved_focused_id();
        let chart = focused.and_then(|id| self.charts.iter().find(|c| c.id == id && c.is_market()));
        let unavailable = if self.replay.is_active() {
            Some(tr!("Alerts are not available during replay."))
        } else if !chart.is_some_and(|c| crate::ui::supports_alerts(c.source)) {
            Some(tr!("Alerts are not available for this chart."))
        } else {
            None
        };
        let Some(panel) = &mut self.alert_dock.panel else {
            return;
        };
        let width = (ui.available_width() - 220.).clamp(280., 640.);
        let outcome = frame::panel(
            ui,
            egui::Id::unique(("alerts", self.id)),
            [420_f32.min(width), 280., width],
            |ui| {
                if !ui.is_visible() || ui.input(|i| i.viewport().minimized == Some(true)) {
                    return None;
                }
                let now = now_ms();
                let list = self
                    .alert_dock
                    .sources
                    .as_ref()
                    .map_or(Ok(None), |s| s.read(ui.ctx(), &self.store, now));
                let input = dock::Input {
                    list: list
                        .as_ref()
                        .map(|list| list.as_deref())
                        .map_err(String::as_str),
                    unavailable,
                    candles: chart
                        .filter(|_| unavailable.is_none())
                        .map_or(&[][..], |c| &c.candles[..]),
                    now,
                };
                dock::show(ui, panel, input, |rule, show_today| {
                    quote(
                        &self.quote_book,
                        self.alerts.fx_rates(),
                        rule,
                        now,
                        if show_today { &self.charts } else { &[] },
                        self.shared_timeframe,
                    )
                })
            },
        );
        let (action, detach) = match outcome {
            frame::Outcome::Shown(action) => (action, false),
            frame::Outcome::Detach(action) => (action, true),
            frame::Outcome::Closed => (Some(Action::Close), false),
        };
        match action {
            Some(Action::Close) => {
                self.alert_dock.panel = None;
                return;
            }
            Some(Action::Edit(_) | Action::Create) if self.alerts.has_draft() => {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
            }
            Some(Action::Create) => self.create_alert_for_focused_chart(),
            Some(Action::Edit(id)) => {
                if let Some(alert) = self.context.alerts.iter().find(|a| a.id == id) {
                    self.alerts.edit(alert);
                }
            }
            Some(Action::Open(target)) => actions.push(WorkspaceAction::ShowAlertCenter(target)),
            None => {}
        }
        if detach && let Some(state) = self.alert_dock.panel.take() {
            self.detached_panels
                .push(super::DetachedPanel::Alerts(Box::new(state)));
            ui.ctx().request_repaint();
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }
}

fn quote(
    book: &crate::service::watchlist_quotes::WatchlistQuoteBook,
    rates: &std::collections::HashMap<crate::model::alert::AlertCurrency, f64>,
    alert: &PriceAlert,
    now: i64,
    charts: &[super::Chart],
    shared: local_charts_market_core::Timeframe,
) -> Option<Quote> {
    if alert.watch.list.is_some() || alert.watch.measure == Measure::Volume {
        return None;
    }
    let instrument = &alert.asset.instrument;
    let q = book.get(instrument)?;
    if !q.verified_live(instrument.source, now)
        || q.waiting_for_line
        || alert.asset.data_delay().is_some()
    {
        return None;
    }
    let rate = alert.unit.rate(&alert.asset, rates)?;
    let last = q.last? * rate;
    if !last.is_finite() {
        return None;
    }
    let at = q.timestamp_ms?;
    // Sample only today's already-held intraday candles, through this quote.
    // An older market's data, or a chart in another session, cannot stand in.
    let mut trail = Vec::new();
    if alert.unit == crate::model::alert::PriceUnit::Quote
        && let Some(chart) = charts.iter().find(|c| {
            c.is_market()
                && c.source == instrument.source
                && c.symbol == instrument.symbol
                && c.timeframe_in(shared).is_intraday()
                && alert.watch.session.unwrap_or_default() == c.shown_session
        })
    {
        let grid = chart.grid();
        let day = grid.trading_day(at);
        let end = chart.candles.partition_point(|c| c.close_time < at);
        let start = chart.candles[..end].partition_point(|c| grid.trading_day(c.open_time) < day);
        let bars = &chart.candles[start..end];
        let count = bars.len().min(48);
        for i in 0..count {
            let price = bars[i * (bars.len() - 1) / (count - 1).max(1)].close;
            if price.is_finite() {
                trail.push(price);
            }
        }
        trail.push(last);
    }
    Some(Quote { last, trail })
}

#[cfg(test)]
mod tests;
