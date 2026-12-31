//! Workspace grid panel adapter for `PanelKind::Futures` (Futures Term Structure & Contract Curve).
//!
//! Reuses the app's existing `WatchlistQuoteCoordinator` & `WatchlistQuoteBook` for live/delayed
//! continuous + dated futures quotes, syncs with Link Group futures symbols, routes contract clicks
//! to charts or new tabs, and releases all quote demand immediately on hide/sleep/drop.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::i18n::tr;
use crate::model::panel::Panel;
use crate::model::panel::futures::{
    ContractQuoteInput, DEFAULT_TENOR_COUNT, FUTURES_SETTINGS_KEY, FuturesCurveSnapshot,
    FuturesRootSpec, FuturesSettings, format_signed_spread, generate_expiries,
    resolve_root_from_symbol, root_by_code, utc_date_from_ms,
};
use crate::model::panel::sleep::Kept;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::panel::futures::{FuturesEvent, FuturesView};
use eframe::egui;
use local_charts_market_core::market::futures::CloseBasis;
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::HashMap;

pub(super) struct FuturesPanel {
    owner: u64,
    view: FuturesView,
    last_linked_symbol: Option<String>,
    demanded: Vec<InstrumentId>,
    cache_key: Option<(&'static str, CloseBasis, u64, i64)>,
    cached: Option<FuturesCurveSnapshot>,
    last_kept: Kept,
}

impl FuturesPanel {
    pub(super) fn new(panel: &Panel) -> Self {
        let mut settings: FuturesSettings = panel.setting(FUTURES_SETTINGS_KEY).unwrap_or_default();
        if root_by_code(&settings.root).is_none() {
            settings.root = "ES".to_owned();
        }
        Self {
            owner: super::quote_owner(),
            view: FuturesView::with_settings(settings),
            last_linked_symbol: None,
            demanded: Vec::new(),
            cache_key: None,
            cached: None,
            last_kept: Kept::default(),
        }
    }

    fn active_spec(&self) -> &'static FuturesRootSpec {
        root_by_code(&self.view.settings.root)
            .or_else(|| root_by_code("ES"))
            .expect("ES root in catalog")
    }

    fn build_demand(spec: &'static FuturesRootSpec, now: i64) -> Vec<InstrumentId> {
        let today = utc_date_from_ms(now);
        let expiries = generate_expiries(spec, today, DEFAULT_TENOR_COUNT);
        let mut list = Vec::with_capacity(expiries.len() + 1);
        list.push(InstrumentId::new(DataSource::Yahoo, spec.yahoo_continuous));
        for item in expiries {
            list.push(InstrumentId::new(DataSource::Yahoo, item.yahoo_symbol));
        }
        list
    }

    fn collect_quotes(
        spec: &'static FuturesRootSpec,
        shots: &Snapshots<'_>,
        now: i64,
    ) -> HashMap<String, ContractQuoteInput> {
        let today = utc_date_from_ms(now);
        let expiries = generate_expiries(spec, today, DEFAULT_TENOR_COUNT);
        let mut map = HashMap::with_capacity(expiries.len() + 1);

        let mut insert_from_book = |symbol: &str| {
            let id = InstrumentId::new(DataSource::Yahoo, symbol);
            if let Some(q) = shots.quotes.get(&id) {
                map.insert(
                    symbol.to_owned(),
                    ContractQuoteInput {
                        price: q.last.filter(|p| p.is_finite()),
                        change_pct: q.change_percent.filter(|c| c.is_finite()),
                        volume: q.volume.filter(|v| v.is_finite()),
                        basis: q
                            .previous_close_only
                            .then_some(CloseBasis::Settlement),
                    },
                );
            }
        };

        insert_from_book(spec.yahoo_continuous);
        for item in &expiries {
            insert_from_book(&item.yahoo_symbol);
        }

        // Fallback to any open chart already displaying this root if the quote book has no price yet.
        if !map.contains_key(spec.yahoo_continuous)
            && let Some(chart) = shots
                .charts
                .iter()
                .find(|c| resolve_root_from_symbol(&c.symbol).is_some_and(|r| r.root == spec.root))
            && let Some(last_bar) = chart.candles.last()
            && last_bar.close.is_finite()
        {
            let prev = chart
                .candles
                .iter()
                .rev()
                .nth(1)
                .map(|b| b.close)
                .filter(|p| p.is_finite() && *p > 0.0);
            let change_pct = prev.map(|p| (last_bar.close - p) / p * 100.0);
            map.insert(
                spec.yahoo_continuous.to_owned(),
                ContractQuoteInput {
                    price: Some(last_bar.close),
                    change_pct,
                    volume: last_bar.volume.is_finite().then_some(last_bar.volume),
                    basis: None,
                },
            );
        }

        map
    }

    fn capture_kept(&mut self) {
        let Some(snap) = &self.cached else {
            self.last_kept = Kept::default();
            return;
        };
        self.last_kept = Kept {
            at_ms: now_ms(),
            columns: vec![
                tr!("Contract").to_owned(),
                tr!("Last").to_owned(),
                tr!("vs M1").to_owned(),
            ],
            rows: snap
                .contracts
                .iter()
                .take(6)
                .map(|c| {
                    vec![
                        c.local_symbol.clone(),
                        c.last_price
                            .map(|p| snap.spec.format_price(p))
                            .unwrap_or_else(|| "—".to_owned()),
                        c.spread_vs_front
                            .map(|s| format_signed_spread(s, snap.spec.decimals))
                            .unwrap_or_else(|| "—".to_owned()),
                    ]
                })
                .collect(),
            ..Kept::default()
        };
    }
}

fn futures_instrument(symbol: &str, name: &str) -> WatchlistInstrument {
    let mut item = WatchlistInstrument::from_market(DataSource::Yahoo, symbol, symbol);
    if !name.is_empty() {
        item.label = name.to_owned();
    }
    item
}

impl PanelView for FuturesPanel {
    fn wants(&self) -> Wants {
        Wants {
            quotes: self.demanded.clone(),
            focus: self.demanded.first().cloned(),
        }
    }

    fn quote_owner(&self) -> Option<u64> {
        Some(self.owner)
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let mut actions = Vec::new();
        let now = now_ms();

        // Follow Link Group symbol when it changes to a known futures root.
        let linked_sym = shots.market.map(|m| m.symbol.clone());
        if linked_sym != self.last_linked_symbol {
            self.last_linked_symbol = linked_sym.clone();
            if let Some(sym) = linked_sym.as_deref()
                && let Some(resolved) = resolve_root_from_symbol(sym)
                && self.view.settings.root != resolved.root
            {
                self.view.settings.root = resolved.root.to_owned();
                self.cache_key = None;
                if let Ok(value) = serde_json::to_value(&self.view.settings) {
                    actions.push(PanelAction::Keep {
                        key: FUTURES_SETTINGS_KEY,
                        value,
                    });
                }
            }
        }

        let spec = self.active_spec();
        let demand = Self::build_demand(spec, now);
        if self.demanded != demand {
            self.demanded = demand.clone();
        }
        shots
            .coordinator
            .set_sidebar_demand(self.owner, self.demanded.clone(), true);
        shots
            .coordinator
            .set_sidebar_focus(self.owner, self.demanded.first().cloned());

        let day_bucket = now / 86_400_000;
        let key = (
            spec.root,
            self.view.settings.price_basis,
            shots.quotes.revision(),
            day_bucket,
        );
        if self.cache_key != Some(key) || self.cached.is_none() {
            let quotes = Self::collect_quotes(spec, shots, now);
            self.cached = Some(FuturesCurveSnapshot::build(
                spec,
                now,
                &quotes,
                self.view.settings.price_basis,
            ));
            self.cache_key = Some(key);
        }

        let chart_targets: Vec<(u64, String)> = shots
            .charts
            .iter()
            .filter(|c| c.is_market())
            .enumerate()
            .map(|(i, c)| {
                let tf = c.timeframe_in(shots.shared_timeframe).label();
                (c.id, format!("{} · {} ({tf})", i + 1, c.display_title()))
            })
            .collect();

        let snap = self.cached.as_ref().expect("futures snapshot built");
        let events = self.view.show(ui, snap, &chart_targets);

        for ev in events {
            match ev {
                FuturesEvent::SelectRoot(_) => {
                    self.cache_key = None;
                }
                FuturesEvent::SettingsChanged => {
                    self.cache_key = None;
                    if let Ok(value) = serde_json::to_value(&self.view.settings) {
                        actions.push(PanelAction::Keep {
                            key: FUTURES_SETTINGS_KEY,
                            value,
                        });
                    }
                }
                FuturesEvent::OpenContract { symbol, name } => {
                    let item = futures_instrument(&symbol, &name);
                    if shots.linked {
                        actions.push(PanelAction::Open(item));
                    } else {
                        actions.push(PanelAction::OpenInNewTab(item));
                    }
                }
                FuturesEvent::OpenContractInChart {
                    chart_id,
                    symbol,
                    name,
                } => {
                    actions.push(PanelAction::OpenInChart {
                        chart_id,
                        item: futures_instrument(&symbol, &name),
                    });
                }
                FuturesEvent::OpenContractInNewTab { symbol, name } => {
                    actions.push(PanelAction::OpenInNewTab(futures_instrument(
                        &symbol, &name,
                    )));
                }
                FuturesEvent::OpenContinuous { symbol, name } => {
                    let item = futures_instrument(&symbol, &name);
                    if shots.linked {
                        actions.push(PanelAction::Open(item));
                    } else {
                        actions.push(PanelAction::OpenInNewTab(item));
                    }
                }
                FuturesEvent::AddToWatchlist { symbol, name } => {
                    actions.push(PanelAction::AddToWatchlist(futures_instrument(
                        &symbol, &name,
                    )));
                }
            }
        }

        actions
    }

    fn release(&mut self, quotes: &WatchlistQuoteCoordinator) {
        quotes.release(self.owner);
    }

    fn sleep(&mut self, shots: &Snapshots<'_>) -> Kept {
        shots.coordinator.release(self.owner);
        self.capture_kept();
        self.cached = None;
        self.cache_key = None;
        std::mem::take(&mut self.last_kept)
    }

    fn wake(&mut self, _kept: Option<&Kept>) {}

    fn is_ready(&mut self, _shots: &Snapshots<'_>, _ctx: &egui::Context) -> bool {
        true
    }
}
