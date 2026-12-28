//! App-local alerts run once while the app is open, including when no chart tab is visible.
//! Unlike price alerts, MA rules do not create broker demand. Calendar reminders reuse the
//! calendar panel's all-impact week and only ask for it when opted in.

use super::{LocalChartsApp, SharedAlertBanner};
use crate::clock::now_ms;
use crate::i18n::tr;
use crate::model::alert::notification::{
    NotificationContent, banners_enabled, notifications_enabled,
};
use crate::model::timezone::effective_offset_secs;
use crate::service::ma_alerts::{self, MaAlertRule};
use crate::service::screener::levels;
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::service::work_queue::{self, PendingMap};
use crate::store::Store;
use crate::store::frame_cache::ChangeCached;
use crate::ui::calendar::panel::{REMINDERS_KEY, Reminders, time_of};
use crate::ui::workspace::screener::ma;
use eframe::egui;
use local_charts_calendar::{EconomicEvent, Importance, week};
use local_charts_market_core::InstrumentId;
use local_charts_market_core::lock::lock;
use local_charts_market_core::screener::MovingAverages;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

struct Preferences {
    rules: Vec<MaAlertRule>,
    reminders: Reminders,
    filters: Arc<week::Filters>,
}

impl Preferences {
    fn read(store: &Store) -> Self {
        Self {
            rules: store.setting(ma_alerts::SETTING_KEY).unwrap_or_default(),
            reminders: store.setting(REMINDERS_KEY).unwrap_or_default(),
            filters: store.calendar_filters(),
        }
    }
}

#[derive(Default)]
pub(super) struct LocalAlerts {
    last_check: Option<i64>,
    preferences: ChangeCached<Preferences>,
    evaluator: ma_alerts::Evaluator,
    levels: CachedLevels,
    reminded: BTreeSet<(i64, String)>,
    banners: VecDeque<(i64, NotificationContent)>,
}

impl LocalChartsApp {
    pub(super) fn tick_local_alerts(&mut self, ctx: &egui::Context) {
        let now = now_ms();
        let local = &mut self.alerts.local;
        if local
            .last_check
            .is_some_and(|last| (0..1_000).contains(&now.saturating_sub(last)))
        {
            return;
        }
        local.last_check = Some(now);
        let settings = lock(&self.alerts.host).settings().clone();
        let banners = banners_enabled(&settings);
        let native = notifications_enabled(&settings) && self.notifier.available();
        if !banners {
            local.banners.clear();
        }
        if !banners && !native {
            local.evaluator = Default::default();
            return;
        }
        let preferences = {
            let store = lock(&self.store);
            local
                .preferences
                .get(store.change_stamp(), || Preferences::read(&store))
        };
        let mut notices = local.collect(now, &preferences, &self.quote_book, |monday| {
            self.calendar.reminder_week(ctx, monday)
        });
        if banners {
            local.publish_banners(now, &notices, &self.alerts.banner);
        }
        if native && !notices.is_empty() {
            let notifier = Arc::clone(&self.notifier);
            // One worker per batch, including when many levels are crossed in one move.
            work_queue::submit(move || {
                for notice in &mut notices {
                    notice.sound = settings.sound_enabled;
                    let _ = notifier.deliver(notice);
                }
            });
        }
    }
}

impl LocalAlerts {
    fn publish_banners(
        &mut self,
        now: i64,
        notices: &[NotificationContent],
        banner: &SharedAlertBanner,
    ) {
        // Five six-second banners fit in the 30-second delivery window. Drop
        // expired messages after a sleep. Native notifications are independent.
        self.banners
            .retain(|(when, _)| (0..30_000).contains(&now.saturating_sub(*when)));
        self.banners
            .extend(notices.iter().take(5).map(|n| (now, n.clone())));
        if banner.is_empty()
            && let Some((_, notice)) = self.banners.pop_front()
        {
            banner.show_script(now as u64, &notice.title, &notice.body, now);
        }
    }

    fn collect(
        &mut self,
        now: i64,
        prefs: &Preferences,
        quotes: &WatchlistQuoteBook,
        week_for: impl FnOnce(i64) -> Option<Arc<Vec<EconomicEvent>>>,
    ) -> Vec<NotificationContent> {
        self.reminded.retain(|(at, _)| *at > now);
        let mut notices = Vec::new();
        if prefs.reminders.enabled {
            let monday = week::monday_of(week::local_day(now, effective_offset_secs));
            if let Some(events) = week_for(monday) {
                self.due_reminders(&events, prefs, now, &mut notices);
            }
        }
        self.levels.poll(now);
        let fired = self.evaluator.evaluate(
            &prefs.rules,
            now,
            |id| quotes.get(id),
            |id| self.levels.get(id, now),
        );
        for hit in fired {
            let name = ma::name(usize::from(hit.ma_index));
            let title = if hit.crossed {
                tr!(
                    "{symbol} crossed the {ma} SMA",
                    symbol = hit.symbol,
                    ma = name
                )
            } else {
                tr!("{symbol} near the {ma} SMA", symbol = hit.symbol, ma = name)
            };
            notices.push(NotificationContent {
                identifier: format!("ma-alert:{}:{now}", hit.rule_id),
                title,
                body: format!(
                    "${} · SMA ${} · {}%",
                    ma::money(hit.price),
                    ma::money(hit.ma_level),
                    ma::signed(hit.distance_pct)
                ),
                sound: false,
                user_info: Vec::new(),
            });
        }
        notices
    }

    fn due_reminders(
        &mut self,
        events: &[EconomicEvent],
        prefs: &Preferences,
        now: i64,
        notices: &mut Vec<NotificationContent>,
    ) {
        let lead = prefs.reminders.lead_minutes.clamp(1, 120) * 60_000;
        let mut groups = BTreeMap::new();
        for event in events {
            if !event.exact_time
                || event.actual.is_some()
                || !(1..=lead).contains(&event.at_ms.saturating_sub(now))
                || (prefs.reminders.high_only && event.importance != Importance::High)
                || !prefs.filters.shows(event)
            {
                continue;
            }
            let key = (event.at_ms, event.country.clone());
            if self.reminded.contains(&key) {
                continue;
            }
            let group = groups.entry(key).or_insert_with(|| (event, Vec::new()));
            if !group.1.contains(&event.name.as_str()) {
                group.1.push(event.name.as_str());
            }
        }
        for ((at, country), (event, names)) in groups {
            notices.push(NotificationContent {
                identifier: format!("calendar-reminder:{country}:{at}"),
                title: format!(
                    "{} · {} · {}",
                    tr!("Economic calendar"),
                    country.to_ascii_uppercase(),
                    time_of(event)
                ),
                body: names.join(" · "),
                sound: false,
                user_info: Vec::new(),
            });
            self.reminded.insert((at, country));
        }
    }
}

/// Cold disk lookups must not block a frame, even when several rules share a ticker.
/// Negative lookups back off. A newer in-memory scan is visible immediately.
struct CachedLevels {
    pending: PendingMap<InstrumentId, Option<levels::Snapshot>>,
    disk: HashMap<InstrumentId, (i64, Option<MovingAverages>)>,
}

impl Default for CachedLevels {
    fn default() -> Self {
        Self {
            pending: PendingMap::new(4),
            disk: HashMap::new(),
        }
    }
}

impl CachedLevels {
    fn poll(&mut self, now: i64) {
        self.disk
            .retain(|_, (seen, _)| (0..60_000).contains(&now.saturating_sub(*seen)));
        for (id, result) in self.pending.take_ended() {
            self.disk
                .insert(id, (now, result.flatten().map(|s| s.levels)));
        }
    }

    fn get(&mut self, id: &InstrumentId, now: i64) -> Option<MovingAverages> {
        if let Some(snapshot) = levels::in_memory(id.source, &id.symbol) {
            self.disk.remove(id);
            return Some(snapshot.levels);
        }
        if let Some((seen, levels)) = self.disk.get_mut(id) {
            if levels.is_some() {
                *seen = now;
            }
            return *levels;
        }
        self.pending.start_with(id, || {
            let key = id.clone();
            work_queue::start(None, move || levels::cached(key.source, &key.symbol))
        });
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::watchlist::quote::{Freshness, WatchlistQuote};
    use local_charts_calendar::{Sector, Unit};
    use local_charts_market_core::DataSource;
    use local_charts_market_core::calendar::days_from_civil;
    use local_charts_market_core::market::session;

    fn event(name: &str, at_ms: i64, importance: Importance) -> EconomicEvent {
        EconomicEvent {
            name: name.to_owned(),
            country: "us".to_owned(),
            at_ms,
            importance,
            sector: Some(Sector::Prices),
            actual: None,
            forecast: None,
            prior: None,
            unit: Unit {
                percent: true,
                scale: None,
            },
            digits: 1,
            exact_time: true,
        }
    }

    #[test]
    fn reminders_follow_the_current_week_once_per_release_with_the_panel_closed() {
        let now = 1_800_000_000_000;
        let store = Store::open_in_memory().unwrap();
        let mut local = LocalAlerts::default();
        let book = WatchlistQuoteBook::default();
        let off = Preferences::read(&store);
        assert!(
            local
                .collect(now, &off, &book, |_| panic!(
                    "disabled reminders must not fetch"
                ))
                .is_empty()
        );
        let enabled = Reminders {
            enabled: true,
            lead_minutes: 15,
            high_only: true,
        };
        store.set_setting(REMINDERS_KEY, &enabled).unwrap();
        store
            .set_calendar_filters(&week::Filters::us_highlights())
            .unwrap();
        let prefs = Preferences::read(&store);
        let due = now + 15 * 60_000;
        let high = |name| event(name, due, Importance::High);
        let events = Arc::new(vec![
            high("CPI YoY"),
            high("CPI MoM"),
            high("CPI MoM"),
            high("Retail sales"),
            EconomicEvent {
                country: "ca".to_owned(),
                ..high("Canada CPI")
            },
            EconomicEvent {
                exact_time: false,
                ..high("Untimed CPI")
            },
            event("Low CPI", due, Importance::Low),
            event("Future CPI", due + 90_000, Importance::High),
            event("Past CPI", now - 1, Importance::High),
        ]);
        let load = |monday| {
            assert_eq!(
                monday,
                week::monday_of(week::local_day(now, effective_offset_secs))
            );
            Some(Arc::clone(&events))
        };
        // An event at this exact instant is no longer upcoming.
        assert!(local.collect(now - 1, &prefs, &book, load).is_empty());
        let first = local.collect(now, &prefs, &book, load);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].body, "CPI YoY · CPI MoM");
        assert!(local.collect(now + 1_000, &prefs, &book, load).is_empty());
        // Navigating back to the calendar or toggling reminders cannot redeliver this group.
        assert!(
            local
                .collect(now + 2_000, &off, &book, |_| unreachable!())
                .is_empty()
        );
        assert!(local.collect(now + 3_000, &prefs, &book, load).is_empty());
        assert_eq!(
            local.collect(now + 90_000, &prefs, &book, load)[0].body,
            "Future CPI"
        );
        local.collect(due + 91_000, &off, &book, |_| unreachable!());
        assert!(local.reminded.is_empty());
    }

    #[test]
    fn local_notices_queue_behind_a_simultaneous_price_banner_and_expire_after_sleep() {
        let mut local = LocalAlerts::default();
        let current = SharedAlertBanner::default();
        current.show_script(1, "Price hit", "", 100);
        let notice = |name: &str| NotificationContent {
            title: name.to_owned(),
            body: String::new(),
            identifier: name.to_owned(),
            sound: false,
            user_info: Vec::new(),
        };
        local.publish_banners(100, &[notice("Calendar"), notice("SMA")], &current);
        assert_eq!(local.banners.len(), 2);
        let free = SharedAlertBanner::default();
        local.publish_banners(6_200, &[], &free);
        assert!(!free.is_empty());
        assert_eq!(local.banners.front().unwrap().1.title, "SMA");
        let resumed = SharedAlertBanner::default();
        local.publish_banners(40_000, &[], &resumed);
        assert!(local.banners.is_empty() && resumed.is_empty());
    }

    #[test]
    fn all_impacts_respects_saved_sectors_and_impact_choices() {
        let now = 1_800_000_000_000;
        let mut local = LocalAlerts::default();
        let prefs = Preferences {
            rules: Vec::new(),
            reminders: Reminders {
                enabled: true,
                lead_minutes: 5,
                high_only: false,
            },
            filters: Arc::new(week::Filters {
                sectors: [Sector::Prices].into(),
                impacts: [Importance::Medium, Importance::Low].into(),
                ..week::Filters::united_states()
            }),
        };
        let book = WatchlistQuoteBook::default();
        let events = Arc::new(vec![
            event("Medium release", now + 1_000, Importance::Medium),
            event("Low release", now + 2_000, Importance::Low),
            EconomicEvent {
                sector: Some(Sector::Jobs),
                ..event("Jobs", now + 1000, Importance::Low)
            },
            event("High release", now + 1_000, Importance::High),
        ]);
        // A retry while the shared host is refreshing must not consume the group.
        assert!(local.collect(now, &prefs, &book, |_| None).is_empty());
        let due = local.collect(now, &prefs, &book, |_| Some(events));
        assert_eq!(
            due.iter().map(|n| n.body.as_str()).collect::<Vec<_>>(),
            ["Medium release", "Low release"]
        );
    }

    #[test]
    fn a_cached_ma_rule_reads_only_the_quote_book_and_works_without_a_visible_tab() {
        let day = days_from_civil(2026, 6, 17);
        let now = session::open_ms(day) + 120_000;
        let mut local = LocalAlerts::default();
        let id = InstrumentId::new(DataSource::Yahoo, "LOCALALERT");
        let mut prefs = Preferences::read(&Store::open_in_memory().unwrap());
        ma_alerts::apply(
            &mut prefs.rules,
            &id,
            ma_alerts::Edit {
                ma_index: 0,
                within_pct: Some(0.0),
            },
        );
        let base = MovingAverages {
            day,
            close: 100.0,
            levels: [Some(100.0); 12],
        };
        local.levels.disk.insert(id.clone(), (now, Some(base)));
        let book = WatchlistQuoteBook::default();
        let mut tick = |at, price| {
            book.apply(HashMap::from([(
                id.key(),
                WatchlistQuote {
                    last: Some(price),
                    timestamp_ms: Some(at),
                    freshness: Freshness::Live,
                    ..Default::default()
                },
            )]));
            local.collect(at, &prefs, &book, |_| unreachable!())
        };
        assert!(tick(now, 102.0).is_empty());
        let notices = tick(now + 1_000, 99.0);
        assert_eq!(notices.len(), 1);
        assert!(notices[0].title.contains("LOCALALERT"));
        assert!(notices[0].title.contains("20D"));
        assert!(tick(now + 2_000, 99.0).is_empty());
        assert!(!local.levels.pending.contains(&id));
    }
}
