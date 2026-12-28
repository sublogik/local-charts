//! Which markers are enabled on this chart, and what each source could actually supply.

use super::canvas::dash_picker;
use super::style::color_control;
use super::{ChartSettingsAction, ChartSettingsContext};
use crate::i18n::tr;
use crate::model::chart::events::EventMarkers;
use crate::ui::fundamentals::message;
use crate::ui::icons::Icon;
use crate::ui::kit;
use crate::ui::settings::card;
use crate::ui::theme;
use degenview_fundamentals::{Error, Provider};
use eframe::egui::{self, Ui};
use local_charts_calendar::concern::{self, Offer};

/// Per-marker availability. An empty split history says nothing about dividends, even
/// though one Alpaca response supplies both of them.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct EventData {
    pub earnings: EventStatus,
    pub dividends: EventStatus,
    pub splits: EventStatus,
    pub economic: EventStatus,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) enum EventStatus {
    #[default]
    Waiting,
    Loading,
    Empty,
    Available,
    Replay,
    Unavailable,
    Unsupported,
    Failed {
        reason: Error,
        cached: bool,
    },
    CalendarFailed {
        cached: bool,
    },
}

impl EventStatus {
    fn setup(&self) -> Option<Provider> {
        let Self::Failed { reason, .. } = self else {
            return None;
        };
        match reason {
            Error::MissingContact | Error::Forbidden(Provider::Sec) => Some(Provider::Sec),
            Error::MissingCredentials(provider) | Error::Unauthorized(provider) => Some(*provider),
            _ => None,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Waiting => tr!("Waiting to load"),
            Self::Loading => tr!("Loading…"),
            Self::Empty => tr!("No events"),
            Self::Available => tr!("Available"),
            Self::Replay => tr!("Replay"),
            Self::Failed { cached: true, .. } | Self::CalendarFailed { cached: true } => {
                tr!("Cached")
            }
            _ if self.setup().is_some() => tr!("Setup needed"),
            _ => tr!("Unavailable"),
        }
    }

    fn explanation(&self) -> Option<String> {
        match self {
            Self::Unavailable => {
                Some(tr!("Local storage for company events is unavailable.").to_owned())
            }
            Self::Unsupported => {
                Some(tr!("Company events are unavailable for this symbol.").to_owned())
            }
            Self::Failed { reason, .. } => Some(match reason {
                Error::MissingContact | Error::MissingCredentials(Provider::Sec) => {
                    tr!("Enter a contact email for SEC filing requests.").to_owned()
                }
                Error::MissingCredentials(Provider::Alpaca) => {
                    tr!("Sign in to Alpaca or add your API keys.").to_owned()
                }
                _ => message::error(reason),
            }),
            _ => None,
        }
    }
}

pub(super) fn events_page(
    ui: &mut Ui,
    c: &mut ChartSettingsContext,
) -> Option<ChartSettingsAction> {
    card::section_title(
        ui,
        tr!("Events"),
        Some(tr!(
            "Mark events along the bottom of the chart. Prices are not changed."
        )),
    );
    ui.spacing_mut().item_spacing.y = 8.0;
    let offer = concern::offered(c.source, c.symbol);
    let events = &mut c.card.appearance_mut().canvas.events;
    let data = &c.event_data;
    let mut action = None;
    if c.source.is_us_stock(c.symbol) {
        company_cards(ui, events, data);
        action = company_notes(ui, events, data);
    }
    if let Some(offer) = offer {
        release_card(ui, events, offer, &data.economic);
        if events.resolved(Some(offer)).economic {
            match data.economic {
                EventStatus::CalendarFailed { cached: true } => note(
                    ui,
                    tr!("Calendar refresh failed. Previously loaded releases may be out of date."),
                ),
                EventStatus::CalendarFailed { .. } | EventStatus::Unavailable => {
                    note(ui, tr!("The economic calendar could not be loaded."))
                }
                EventStatus::Unsupported => note(
                    ui,
                    tr!("No economic calendar is available for this symbol."),
                ),
                _ => {}
            }
        }
    }
    action
}

fn company_cards(ui: &mut Ui, events: &mut EventMarkers, data: &EventData) {
    for (title, hint, switch, status) in [
        (
            tr!("Earnings"),
            tr!(
                "E · Reported earnings only. SEC EDGAR needs a contact email and Alpaca verifies the company."
            ),
            &mut events.earnings,
            &data.earnings,
        ),
        (
            tr!("Dividends"),
            tr!("D · Ex-dividend dates from Alpaca."),
            &mut events.dividends,
            &data.dividends,
        ),
        (
            tr!("Splits"),
            tr!("S · Effective split dates from Alpaca."),
            &mut events.splits,
            &data.splits,
        ),
    ] {
        card::card_reserving(
            ui,
            Icon::Calendar,
            title,
            Some(hint),
            reserve(ui, status),
            |ui| status_switch(ui, switch, status),
        );
    }
}

/// Leave space for the actual localized state and the switch, including longer translations.
fn reserve(ui: &Ui, status: &EventStatus) -> f32 {
    let width = kit::galley(
        ui,
        status.label(),
        kit::size::CAPTION,
        kit::REGULAR,
        theme::text_secondary(),
        f32::INFINITY,
    )
    .size()
    .x;
    card::CONTROL_RESERVE.max(width + 36.0 + 14.0)
}

fn status_switch(ui: &mut Ui, on: &mut bool, status: &EventStatus) {
    card::switch(ui, on);
    if *on {
        ui.label(kit::text(
            status.label(),
            kit::size::CAPTION,
            kit::REGULAR,
            theme::text_secondary(),
        ));
    }
}

/// Show shared failures once, even when all three controls depend on the same login.
/// Only a source that actually rejected or needs setup gets a link.
fn company_notes(
    ui: &mut Ui,
    events: &EventMarkers,
    data: &EventData,
) -> Option<ChartSettingsAction> {
    let mut action = None;
    let mut seen = Vec::new();
    for (on, status) in [
        (events.earnings, &data.earnings),
        (events.dividends, &data.dividends),
        (events.splits, &data.splits),
    ] {
        if !on {
            continue;
        }
        let Some(text) = status.explanation() else {
            continue;
        };
        if seen.contains(&text) {
            continue;
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(provider) = status.setup() {
                let (title, next) = match provider {
                    Provider::Alpaca => (
                        tr!("Set up Alpaca"),
                        ChartSettingsAction::OpenAlpacaSettings,
                    ),
                    Provider::Sec => (
                        tr!("Set up SEC EDGAR"),
                        ChartSettingsAction::OpenSecSettings,
                    ),
                };
                let link = kit::text(
                    title,
                    kit::size::CALLOUT,
                    kit::MEDIUM,
                    theme::text_secondary(),
                )
                .underline();
                if ui
                    .add(egui::Label::new(link).sense(egui::Sense::click()))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    action = Some(next);
                }
            }
            note(ui, &text);
        });
        seen.push(text);
    }
    action
}

/// The releases of the market's economies, and under them what only matters while they are on.
fn release_card(ui: &mut Ui, events: &mut EventMarkers, offer: Offer, status: &EventStatus) {
    let on = events.resolved(Some(offer)).economic;
    let EventMarkers {
        economic,
        economic_on_stocks,
        economic_only_future: only_future,
        economic_breaks: breaks,
        ..
    } = events;
    let switch = match offer {
        Offer::Marked => economic,
        Offer::OnRequest => economic_on_stocks,
    };
    let title = tr!("Events breaks");
    let below = on.then_some(|ui: &mut Ui| {
        card::sub_row(ui, tr!("Only future events"), None, |ui| {
            card::switch(ui, only_future);
        });
        card::sub_row(ui, title, None, |ui| {
            card::switch(ui, &mut breaks.visible);
            if breaks.visible {
                dash_picker(ui, &mut breaks.dash);
                let default = theme::event_break().to_srgba_unmultiplied();
                color_control(ui, title, &mut breaks.color, default);
            }
        });
    });
    card::card_below(
        ui,
        Icon::Calendar,
        tr!("Economic events"),
        Some(tr!(
            "High-impact releases from biquote for this market’s currencies. No account needed."
        )),
        reserve(ui, status),
        |ui| status_switch(ui, switch, status),
        below,
    );
}

fn note(ui: &mut Ui, text: impl Into<String>) {
    ui.add(
        eframe::egui::Label::new(kit::text(
            text,
            kit::size::CALLOUT,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
}
