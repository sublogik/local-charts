//! Read the snapshot the alert owner has published. A second store read
//! could lag the bell or replace a transient read failure with a false zero.
use super::ChartWorkspace;
use crate::{
    host::alert::AlertHost,
    model::alert::{AlertState, notification::price_alert_title},
    store::SharedStore,
    ui::workspace::bottom_bar::Alerts,
};
use std::sync::{Arc, Mutex};

#[derive(Default)]
pub(super) struct Cache {
    source: Option<Arc<Mutex<AlertHost>>>,
    latest: Option<(u64, i64, crate::i18n::Locale, Arc<Alerts>)>,
}

impl ChartWorkspace {
    pub(crate) fn set_status_alerts(&mut self, shared: &Arc<Mutex<AlertHost>>) {
        let cache = &mut self.bottom.alerts;
        if cache
            .source
            .as_ref()
            .is_none_or(|host| !Arc::ptr_eq(host, shared))
        {
            cache.source = Some(shared.clone());
            cache.latest = None;
        }
    }
}

impl Cache {
    pub(super) fn read(&mut self) -> Option<Arc<Alerts>> {
        let host = self.source.as_ref()?.try_lock().ok()?;
        if host.load_error().is_some() {
            return None;
        }
        let snapshot = host.snapshot();
        let unseen = host.unseen().count();
        let current = crate::i18n::current();
        let seen = host.unseen().last_seen_ms();
        if let Some((rev, read_at, locale, alerts)) = &self.latest
            && *rev == snapshot.revision
            && *read_at == seen
            && *locale == current
            && unseen == alerts.unseen
        {
            return Some(alerts.clone());
        }
        let mut alerts = Alerts {
            unseen,
            ..Default::default()
        };
        for a in &snapshot.alerts {
            let label = || match a.condition.target() {
                Some(target) => format!("{} · {}", a.asset.symbol, a.format_price(target)),
                None => a.asset.symbol.clone(),
            };
            match a.state {
                AlertState::Active => alerts.active.push(label()),
                AlertState::Paused => alerts.paused.push(label()),
                _ => (),
            }
        }
        alerts.fired = snapshot
            .history
            .iter()
            .map(|e| (price_alert_title(e), e.timestamp_ms))
            .collect();
        alerts.fired.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
        let alerts = Arc::new(alerts);
        self.latest = Some((snapshot.revision, seen, current, alerts.clone()));
        Some(alerts)
    }

    pub(super) fn mark_read(&self, store: &SharedStore) -> bool {
        let Some((revision, seen, _, shown)) = &self.latest else {
            return false;
        };
        let Some(mut host) = self.source.as_ref().and_then(|h| h.lock().ok()) else {
            return false;
        };
        let Ok(db) = store.lock() else {
            return false;
        };
        // If an event arrived after the click, let the person see it first.
        host.snapshot().revision == *revision
            && host.unseen().last_seen_ms() == *seen
            && host.unseen().count() == shown.unseen
            && host.mark_alerts_read(&db, crate::clock::now_ms()).is_ok()
    }
}
