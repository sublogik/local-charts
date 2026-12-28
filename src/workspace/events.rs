//! Events on this tab's charts: handing each card its security's dividends, splits and results, or
//! the releases of its market's economies, from the shared services, and what the settings sheet
//! says when they cannot be had.

use super::{ChartWorkspace, WorkspaceAction};
use crate::host::calendar::{Calendar, CalendarHost};
use crate::host::fundamentals::FundamentalsHost;
use crate::model::chart::events::EventMarkers;
use crate::ui::ChartCard;
use crate::ui::chart::settings::{EventData, EventStatus};
use degenview_fundamentals::{Part, Priority, Slot};
use eframe::egui;
use local_charts_calendar::concern;
use local_charts_market_core::InstrumentId;

impl ChartWorkspace {
    /// The stocks whose financials an event popover or the watchlist's detail card asked for.
    pub(super) fn take_financials_requests(&mut self) -> Vec<WorkspaceAction> {
        let from_card = self
            .watchlist_pane
            .take_financials_request()
            .map(|(instrument, place)| WorkspaceAction::OpenFinancials(instrument, Some(place)));
        self.charts
            .iter_mut()
            .filter_map(|chart| {
                chart.chart.take_financials_request().map(|place| {
                    let instrument = InstrumentId::new(chart.source, &chart.symbol);
                    WorkspaceAction::OpenFinancials(instrument, Some(place))
                })
            })
            .chain(from_card)
            .collect()
    }

    pub fn set_calendar(&mut self, host: &CalendarHost) {
        if self.calendar.is_none() {
            self.calendar = Some(host.clone());
        }
    }

    /// The charts whose marker menu asked for the Events page of their settings.
    pub(super) fn take_event_settings_requests(&mut self) {
        let asked = self
            .charts
            .iter_mut()
            .filter_map(|chart| {
                chart
                    .chart
                    .take_events_settings_request()
                    .then_some(chart.id)
            })
            .last();
        if let Some(chart_id) = asked {
            self.settings_state.tab = crate::ui::chart::settings::Tab::Events;
            self.settings_chart = Some(chart_id);
        }
    }

    /// The service every window shares; without one (no folder to cache in) charts mark nothing.
    pub fn set_fundamentals(&mut self, host: Option<&FundamentalsHost>) {
        if self.fundamentals.is_none() {
            self.fundamentals = host.cloned();
        }
    }
}

/// What a chart marking `shown` needs, so that a chart with every marker off costs no request.
fn parts(shown: EventMarkers) -> Vec<Part> {
    let actions = shown.actions().then_some(Part::Actions);
    let filings = shown.earnings.then_some(Part::Filings);
    actions.into_iter().chain(filings).collect()
}

/// Gives a card what is known of its market.
pub(super) fn feed(
    host: Option<&FundamentalsHost>,
    ctx: &egui::Context,
    card: &mut ChartCard,
    instrument: &InstrumentId,
    focused: bool,
) {
    let priority = if focused {
        Priority::Interactive
    } else {
        Priority::Visible
    };
    let scripts = card.needs_company_data();
    let parts = if scripts {
        vec![Part::Actions, Part::Filings, Part::Facts]
    } else {
        parts(card.appearance().canvas.events)
    };
    let snapshot = host
        .filter(|_| !parts.is_empty())
        .and_then(|host| host.view(ctx, instrument, &parts, priority));
    card.set_company_data(instrument, snapshot.as_ref().filter(|_| scripts));
    let (actions, company) = snapshot.map_or((None, None), |snapshot| {
        (
            snapshot.actions.data.map(|dataset| dataset.value),
            snapshot.filings.data.map(|dataset| dataset.value),
        )
    });
    card.set_corporate_events(actions, company);
}

/// Gives a card the releases of its market's economies. A chart that marks none asks for none.
pub(super) fn feed_releases(
    host: Option<&CalendarHost>,
    ctx: &egui::Context,
    card: &mut ChartCard,
    instrument: &InstrumentId,
) {
    let offer = concern::offered(instrument.source, &instrument.symbol);
    let countries = if card.appearance().canvas.events.resolved(offer).economic {
        concern::countries(instrument.source, &instrument.symbol)
    } else {
        Vec::new()
    };
    let releases = host
        .filter(|_| !countries.is_empty())
        .map(|host| host.view(ctx).events);
    card.set_releases(releases, countries);
}

/// Only read what this chart asked for. A missing service, a disabled source and a
/// successful empty answer mean different things. Opening Settings must never start a load.
pub(super) fn event_data(
    host: Option<&FundamentalsHost>,
    calendar: Option<&CalendarHost>,
    ctx: &egui::Context,
    instrument: &InstrumentId,
    card: &ChartCard,
    replay: bool,
) -> EventData {
    let source = instrument.source;
    let symbol = &instrument.symbol;
    let shown = card
        .appearance()
        .canvas
        .events
        .resolved(concern::offered(source, symbol));
    let mut data = EventData::default();
    if shown.economic {
        data.economic = match calendar {
            None => EventStatus::Unavailable,
            Some(calendar) => {
                let countries = concern::countries(source, symbol);
                calendar_status(
                    &calendar.known(),
                    &countries,
                    shown.economic_only_future,
                    replay,
                    crate::clock::now_ms(),
                )
            }
        };
    }
    if !source.is_us_stock(symbol) || !(shown.earnings || shown.actions()) {
        return data;
    }
    let Some(snapshot) = host.and_then(|service| service.known(ctx, instrument)) else {
        let status = if host.is_none() {
            EventStatus::Unavailable
        } else {
            EventStatus::Unsupported
        };
        data.earnings = status.clone();
        data.dividends = status.clone();
        data.splits = status;
        return data;
    };
    if shown.earnings {
        data.earnings = corporate_status(&snapshot.filings, replay, |filings| {
            card.has_results(filings)
        });
    }
    if shown.dividends {
        data.dividends = corporate_status(&snapshot.actions, replay, |actions| {
            Some(!actions.dividends.is_empty())
        });
    }
    if shown.splits {
        data.splits = corporate_status(&snapshot.actions, replay, |actions| {
            Some(!actions.splits.is_empty())
        });
    }
    data
}

fn corporate_status<T>(
    slot: &Slot<T>,
    replay: bool,
    has_events: impl FnOnce(&std::sync::Arc<T>) -> Option<bool>,
) -> EventStatus {
    if let Some(reason) = &slot.error {
        let cached = slot
            .data
            .as_ref()
            .is_some_and(|d| replay || has_events(&d.value) == Some(true));
        return EventStatus::Failed {
            reason: reason.clone(),
            cached,
        };
    }
    match &slot.data {
        // A replay must not disclose whether a future report or action exists.
        Some(_) if replay => EventStatus::Replay,
        Some(dataset) => match has_events(&dataset.value) {
            Some(true) => EventStatus::Available,
            Some(false) => EventStatus::Empty,
            None => EventStatus::Loading,
        },
        None if slot.loading => EventStatus::Loading,
        None => EventStatus::Waiting,
    }
}

fn calendar_status(
    calendar: &Calendar,
    countries: &[&str],
    only_future: bool,
    replay: bool,
    now_ms: i64,
) -> EventStatus {
    let matching = || {
        local_charts_calendar::placement::marked(&calendar.events, countries, only_future, now_ms)
            .next()
            .is_some()
    };
    if countries.is_empty() {
        EventStatus::Unsupported
    } else if calendar.error.is_some() {
        EventStatus::CalendarFailed {
            cached: !replay && matching(),
        }
    } else if !calendar.answered {
        EventStatus::Loading
    } else if replay {
        EventStatus::Replay
    } else if matching() {
        EventStatus::Available
    } else {
        EventStatus::Empty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_fundamentals::testing::{
        FakeAlpaca, FakeContact, FakeTransport, ManualClock, TempDir,
    };
    use degenview_fundamentals::{Config, Fundamentals, Symbol};
    use local_charts_market_core::DataSource;
    use std::sync::Arc;

    /// The settings sheet says why events are missing. Opening it, whatever for, asks nobody:
    /// what a chart marks is all that is ever asked for.
    #[test]
    fn saying_why_events_are_missing_asks_for_nothing() {
        let cache = TempDir::new();
        let transport = Arc::new(FakeTransport::new());
        let service = Fundamentals::new(Config {
            cache_dir: cache.path().to_path_buf(),
            transport: transport.clone(),
            alpaca: Arc::new(FakeAlpaca::new(true)),
            sec: Arc::new(FakeContact::new(true)),
            product: "Local Charts/test".into(),
            clock: Arc::new(ManualClock::at(1_800_000_000_000)),
            on_change: Arc::new(|| {}),
        });
        let host = FundamentalsHost::over(service.clone());
        let stock = InstrumentId::new(DataSource::Alpaca, "AAPL");
        let ctx = egui::Context::default();
        let mut card = ChartCard::default();
        let status = event_data(Some(&host), None, &ctx, &stock, &card, false);
        assert_eq!(status.earnings, EventStatus::Waiting);
        assert_eq!(status.dividends, EventStatus::Waiting);
        let status = event_data(None, None, &ctx, &stock, &card, false);
        assert_eq!(status.earnings, EventStatus::Unavailable);
        assert_eq!(status.dividends, EventStatus::Unavailable);
        card.appearance_mut().canvas.events.earnings = false;
        card.appearance_mut().canvas.events.splits = false;
        card.appearance_mut().canvas.events.dividends = false;
        assert!(parts(card.appearance().canvas.events).is_empty());
        assert_eq!(
            event_data(None, None, &ctx, &stock, &card, false),
            EventData::default()
        );
        let known = service.snapshot(&Symbol::new("AAPL").expect("a symbol"));
        assert!(!known.actions.loading && !known.filings.loading);
        assert!(transport.sent().is_empty());
    }

    #[test]
    fn action_types_are_independent_and_setup_is_distinct_from_empty_or_stale() {
        use degenview_fundamentals::{Error, Provider};
        let mut sample = crate::ui::fundamentals::sample::snapshot();
        let card = &mut ChartCard::default();
        let earnings = |card: &ChartCard| {
            corporate_status(&sample.filings, false, |filings| card.has_results(filings))
        };
        assert_eq!(earnings(card), EventStatus::Loading);
        let filings = sample.filings.data.as_ref().expect("filings").value.clone();
        card.set_corporate_events(None, Some(filings));
        assert_eq!(earnings(card), EventStatus::Available);
        let slot = &mut sample.actions;
        assert_eq!(
            corporate_status(slot, false, |v| Some(!v.dividends.is_empty())),
            EventStatus::Available
        );
        assert_eq!(
            corporate_status(slot, false, |v| Some(!v.splits.is_empty())),
            EventStatus::Empty
        );
        assert_eq!(
            corporate_status(slot, true, |_| panic!("replay inspected future actions")),
            EventStatus::Replay
        );
        let reason = Error::MissingCredentials(Provider::Alpaca);
        slot.error = Some(reason.clone());
        assert_eq!(
            corporate_status(slot, false, |_| Some(true)),
            EventStatus::Failed {
                reason: reason.clone(),
                cached: true
            }
        );
        slot.data = None;
        assert_eq!(
            corporate_status(slot, false, |_| Some(false)),
            EventStatus::Failed {
                reason,
                cached: false
            }
        );
        slot.error = None;
        slot.loading = true;
        assert_eq!(
            corporate_status(slot, false, |_| Some(false)),
            EventStatus::Loading
        );
    }

    #[test]
    fn calendar_status_observes_the_chart_currencies_and_future_filter() {
        use local_charts_calendar::{EconomicEvent, Error, Importance};
        let release = EconomicEvent {
            at_ms: 1234,
            country: "us".to_owned(),
            name: "CPI".to_owned(),
            actual: None,
            forecast: None,
            prior: None,
            unit: Default::default(),
            digits: 1,
            exact_time: true,
            importance: Importance::High,
            sector: None,
        };
        let mut calendar = Calendar::default();
        assert_eq!(
            calendar_status(&calendar, &["us"], false, false, 0),
            EventStatus::Loading
        );
        calendar.answered = true;
        calendar.events = Arc::new(vec![release]);
        assert_eq!(
            calendar_status(&calendar, &["us"], true, false, 1233),
            EventStatus::Available
        );
        assert_eq!(
            calendar_status(&calendar, &["us"], true, false, 1235),
            EventStatus::Empty
        );
        assert_eq!(
            calendar_status(&calendar, &["us"], false, false, 1235),
            EventStatus::Available
        );
        assert_eq!(
            calendar_status(&calendar, &["ca"], false, false, 1235),
            EventStatus::Empty
        );
        calendar.error = Some(Error::Unreadable);
        assert_eq!(
            calendar_status(&calendar, &["us"], false, false, 1235),
            EventStatus::CalendarFailed { cached: true }
        );
        assert_eq!(
            calendar_status(&calendar, &["ca"], false, false, 1235),
            EventStatus::CalendarFailed { cached: false }
        );
        calendar.events = Arc::default();
        assert_eq!(
            calendar_status(&calendar, &["us"], false, false, 1235),
            EventStatus::CalendarFailed { cached: false }
        );
    }
}
