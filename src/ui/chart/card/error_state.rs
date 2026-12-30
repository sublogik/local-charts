//! What a chart shows in place of candles when its market failed to load: a quiet card in the
//! middle of the plot that says what went wrong in a line, why or what to do in a few more, and
//! offers the one or two things that can help (the provider's Settings page, a new attempt).
//! [`notice`] decides the words and the remedies from the typed error; [`ChartCard`] paints it.

use super::*;
use crate::i18n::tr;
use crate::service::provider_message;
use crate::ui::chart::symbol_picker::SettingsPage;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, REGULAR, SEMIBOLD, loading, size};
use eframe::egui::{Color32, FontId, Rect, Vec2, pos2, vec2};
use local_charts_market::error::ErrorKind;
use std::sync::Arc;

/// What the person chose on a chart's error card; the workspace carries it out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorAction {
    /// Ask for the candles again.
    Retry,
    /// Use this source's exchange hours, leaving the separate overnight feed out.
    UseExchangeHours,
    /// Open the Settings page of the provider that failed.
    OpenSettings(DataSource),
}

/// Whether the app has a Settings page for `source`, which its error card then offers to open.
pub fn has_settings_page(source: DataSource) -> bool {
    SettingsPage::for_source(source).is_some()
}

/// The card's content: what to say and which buttons to offer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Notice {
    pub icon: Icon,
    pub title: String,
    pub detail: String,
    /// The provider whose Settings page fixes this, when the app has one for it.
    pub settings: Option<DataSource>,
    pub exchange_hours: bool,
    /// A new attempt can succeed without anything changing in the app.
    pub retry: bool,
}

/// How `error` reads on a chart and what can be done about it.
pub(super) fn notice(error: &ProviderError) -> Notice {
    let provider = provider_message::provider(error);
    let page = has_settings_page(error.venue.source).then_some(error.venue.source);
    let said = || provider_message::message(error);
    let credentials = |title: String, detail: String, retry: bool| Notice {
        icon: Icon::Key,
        title,
        detail,
        settings: page,
        exchange_hours: false,
        retry,
    };
    let gap = |title: &str| Notice {
        icon: Icon::Magnifier,
        title: title.to_owned(),
        detail: said(),
        settings: None,
        exchange_hours: false,
        retry: false,
    };
    let failure = |icon: Icon, title: String, detail: String| Notice {
        icon,
        title,
        detail,
        settings: None,
        exchange_hours: false,
        retry: true,
    };
    match &error.kind {
        ErrorKind::MissingKey => credentials(
            tr!("{provider} isn't set up", provider = provider),
            tr!("Add your credentials in Settings to chart its markets.").to_owned(),
            true,
        ),
        ErrorKind::Unauthorized => credentials(
            tr!("{provider} refused your credentials", provider = provider),
            tr!("Check them in Settings, then try again.").to_owned(),
            true,
        ),
        ErrorKind::OvernightUnavailable => Notice {
            exchange_hours: true,
            ..gap(tr!("24-hour data unavailable"))
        },
        ErrorKind::NotInPlan => {
            credentials(tr!("Not included in your plan").to_owned(), said(), false)
        }
        ErrorKind::RateLimited => failure(Icon::Clock, tr!("Too many requests").to_owned(), said()),
        ErrorKind::Blocked => failure(
            Icon::Globe,
            tr!("{provider} turned this request away", provider = provider),
            tr!(
                "It is not available in every country, and it refuses a client that asks too often."
            )
            .to_owned(),
        ),
        // A program on this computer (Trader Workstation, IB Gateway) that is not running or not
        // signed in: its message says which, and what to start.
        ErrorKind::IbkrDesktop(fault) if fault.is_for_the_person() => credentials(
            tr!("Can't reach {provider}", provider = provider),
            said(),
            true,
        ),
        // Asking again changes nothing.
        ErrorKind::IbkrDesktop(_) => gap(tr!("Not available from IBKR Desktop")),
        ErrorKind::Transport(_) | ErrorKind::NotListening | ErrorKind::SignedOut => failure(
            Icon::BoltSlash,
            tr!("Can't reach {provider}", provider = provider),
            said(),
        ),
        ErrorKind::Refused(_) | ErrorKind::Unisolated => failure(
            Icon::Triangle,
            tr!("{provider} refused the request", provider = provider),
            said(),
        ),
        ErrorKind::Malformed(_) | ErrorKind::Interrupted | ErrorKind::Archive(_) => failure(
            Icon::Triangle,
            tr!("Couldn't load this chart").to_owned(),
            said(),
        ),
        // A MetaTrader 5 terminal that is off in Settings or not running: its own message says
        // which. Waiting for it to download is drawn as the busy indicator before this card is
        // asked for, so it only gets a card if that ever changes.
        ErrorKind::TerminalOff => Notice {
            icon: Icon::Triangle,
            title: tr!("{provider} isn't set up", provider = provider),
            detail: said(),
            settings: None,
            exchange_hours: false,
            retry: false,
        },
        ErrorKind::TerminalClosed => failure(
            Icon::BoltSlash,
            tr!("Can't reach {provider}", provider = provider),
            said(),
        ),
        ErrorKind::Downloading => failure(
            Icon::Clock,
            tr!("Couldn't load this chart").to_owned(),
            said(),
        ),
        ErrorKind::UnknownSymbol => gap(tr!("Market not found")),
        ErrorKind::Unsupported { .. }
        | ErrorKind::NoTimeRange
        | ErrorKind::NoData
        | ErrorKind::NoOlderData
        | ErrorKind::NotOnFeed { .. } => gap(tr!("No data available")),
    }
}

/// A price-based type whose size is too small for the market's prices draws no bars.
pub(super) fn size_too_small() -> Notice {
    Notice {
        icon: Icon::Triangle,
        title: tr!("The size is too small for this market").to_owned(),
        detail: tr!("Choose a larger size in the chart settings, under Style.").to_owned(),
        settings: None,
        exchange_hours: false,
        retry: false,
    }
}

/// `text` wrapped at words into at most `rows` centred lines, the last cut with an ellipsis.
fn centered(
    ui: &egui::Ui,
    text: &str,
    (font_size, weight, color): (f32, f32, Color32),
    width: f32,
    rows: usize,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(font_size),
            color,
            coords: egui::epaint::text::VariationCoords::new([("wght", weight)]),
            ..Default::default()
        },
    );
    job.wrap.max_width = width;
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('…');
    job.halign = egui::Align::Center;
    ui.painter().layout_job(job)
}

/// The widest the card's text runs; wider reads badly and a narrow chart gets less.
const TEXT_WIDTH: f32 = 340.0;
const ICON: f32 = 24.0;
const BUTTON_HEIGHT: f32 = 24.0;
const BUTTON_GAP: f32 = 8.0;

impl ChartCard {
    /// A paused read can keep its passive chart and a recovery action. If
    /// either would not fit, fall back to the regular error card.
    pub(super) fn paint_preview_error(
        &self,
        ui: &mut egui::Ui,
        mut area: Rect,
        notice: &Notice,
        chart_id: u64,
    ) -> Option<bool> {
        let buttons = Self::error_buttons(ui, notice);
        let [(ErrorAction::Retry, label, width)] = buttons.as_slice() else {
            return None;
        };
        let text_width = area.width() - 24. - BUTTON_GAP - width;
        if text_width < 60. {
            return None;
        }
        let title = kit::galley_rows(
            ui,
            &notice.title,
            size::CALLOUT,
            SEMIBOLD,
            theme::text_primary(),
            text_width,
            2,
        );
        let height = title.size().y.max(BUTTON_HEIGHT);
        area.max.y -= height + 6.;
        if !self.paint_history_preview(ui.painter(), area, false) {
            return None;
        }
        let y = area.bottom() + height / 2.;
        ui.painter().galley(
            pos2(area.left() + 12., y - title.size().y / 2.),
            title,
            theme::text_primary(),
        );
        let button = Rect::from_min_size(
            pos2(area.right() - 12. - width, y - BUTTON_HEIGHT / 2.),
            vec2(*width, BUTTON_HEIGHT),
        );
        let response = ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(("chart-error-card", chart_id))
                .max_rect(button)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| kit::push_button(ui, None, label, true),
        );
        Some(response.inner.on_hover_text(&notice.detail).clicked())
    }

    /// Paints the error card in what the header leaves of `area` and returns what a button of it
    /// asked for. `retrying`: a new attempt is on its way.
    pub(super) fn paint_error_state(
        &self,
        ui: &mut egui::Ui,
        area: Rect,
        notice: &Notice,
        retrying: bool,
        chart_id: u64,
    ) -> Option<ErrorAction> {
        let area = self.below_header(area).shrink(16.0);
        let width = area.width().min(TEXT_WIDTH);
        if width < 60.0 {
            return None;
        }
        let title = centered(
            ui,
            &notice.title,
            (size::HEADLINE + 1.0, SEMIBOLD, theme::text_primary()),
            width,
            2,
        );
        let detail = centered(
            ui,
            &notice.detail,
            (size::CALLOUT, REGULAR, theme::text_secondary()),
            width,
            4,
        );
        let buttons = Self::error_buttons(ui, notice);
        let buttons_height = if buttons.is_empty() {
            0.0
        } else {
            14.0 + BUTTON_HEIGHT
        };
        let text_height = title.size().y + 4.0 + detail.size().y + buttons_height;
        let with_icon = text_height + ICON + 12.0 <= area.height();
        let total = text_height + if with_icon { ICON + 12.0 } else { 0.0 };
        let painter = ui.painter().clone();
        let mut y = area.center().y - total / 2.0;
        let x = area.center().x;
        if with_icon {
            icons::paint(
                &painter,
                Rect::from_center_size(pos2(x, y + ICON / 2.0), Vec2::splat(ICON)),
                notice.icon,
                theme::text_tertiary(),
            );
            y += ICON + 12.0;
        }
        // A centred galley is placed by its middle.
        painter.galley(pos2(x, y), title.clone(), theme::text_primary());
        y += title.size().y + 4.0;
        painter.galley(pos2(x, y), detail.clone(), theme::text_secondary());
        y += detail.size().y + 14.0;
        if buttons.is_empty() {
            return None;
        }
        let row_width: f32 = buttons.iter().map(|(_, _, width)| width).sum::<f32>()
            + BUTTON_GAP * (buttons.len() - 1) as f32;
        let row = Rect::from_min_size(pos2(x - row_width / 2.0, y), vec2(row_width, BUTTON_HEIGHT));
        let mut chosen = None;
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(("chart-error-card", chart_id))
                .max_rect(row)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = BUTTON_GAP;
                for (action, label, width) in &buttons {
                    if *action == ErrorAction::Retry && retrying {
                        // The attempt is out: the button gives way to the busy mark, in its place.
                        let (slot, _) = ui
                            .allocate_exact_size(vec2(*width, BUTTON_HEIGHT), egui::Sense::hover());
                        loading::LoadingIndicator::new()
                            .size(16.0)
                            .paint_at(ui, Rect::from_center_size(slot.center(), Vec2::splat(16.0)));
                        continue;
                    }
                    let icon = match action {
                        ErrorAction::OpenSettings(_) => Some(Icon::Gear),
                        ErrorAction::Retry | ErrorAction::UseExchangeHours => None,
                    };
                    if kit::push_button(ui, icon, label, true).clicked() {
                        chosen = Some(*action);
                    }
                }
            },
        );
        chosen
    }

    /// The buttons a notice offers, each with its label and width.
    fn error_buttons(ui: &egui::Ui, notice: &Notice) -> Vec<(ErrorAction, &'static str, f32)> {
        let mut buttons = Vec::new();
        if notice.exchange_hours {
            let label = tr!("Use 23-hour session");
            let width = kit::push_button_width(ui, None, label);
            buttons.push((ErrorAction::UseExchangeHours, label, width));
        }
        if let Some(source) = notice.settings {
            let label = tr!("Open Settings");
            let width = kit::push_button_width(ui, Some(Icon::Gear), label);
            buttons.push((ErrorAction::OpenSettings(source), label, width));
        }
        if notice.retry {
            let label = tr!("Try again");
            let width = kit::push_button_width(ui, None, label);
            buttons.push((ErrorAction::Retry, label, width));
        }
        buttons
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market::ports::http;

    fn of(source: DataSource, kind: ErrorKind) -> Notice {
        notice(&ProviderError::new(source, kind))
    }

    #[test]
    fn only_the_supplemental_feed_refusal_offers_the_same_providers_exchange_session() {
        for source in [DataSource::Ibkr, DataSource::Alpaca] {
            let notice = of(source, ErrorKind::OvernightUnavailable);
            assert!(notice.exchange_hours);
            assert!(!notice.retry);
            assert!(notice.settings.is_none());
            assert!(!of(source, ErrorKind::NotInPlan).exchange_hours);
        }
    }

    #[test]
    fn a_missing_key_leads_to_the_providers_settings_and_a_new_attempt() {
        let notice = of(DataSource::Tiingo, ErrorKind::MissingKey);
        assert_eq!(notice.settings, Some(DataSource::Tiingo));
        assert!(notice.retry, "back from Settings, the chart asks again");
    }

    #[test]
    fn a_provider_with_no_settings_page_offers_no_button_for_one() {
        assert_eq!(
            of(DataSource::Binance, ErrorKind::MissingKey).settings,
            None
        );
    }

    #[test]
    fn a_plan_that_lacks_the_data_is_not_cured_by_asking_again() {
        let notice = of(DataSource::Alpaca, ErrorKind::NotInPlan);
        assert_eq!(notice.settings, Some(DataSource::Alpaca));
        assert!(!notice.retry);
    }

    #[test]
    fn a_failure_in_transit_is_worth_asking_again_and_a_gap_in_the_data_is_not() {
        for kind in [
            ErrorKind::Transport(http::Error::Status(500)),
            ErrorKind::RateLimited,
            ErrorKind::Interrupted,
        ] {
            let notice = of(DataSource::Bybit, kind);
            assert!(notice.retry);
            assert_eq!(notice.settings, None);
        }
        for kind in [
            ErrorKind::NoData,
            ErrorKind::UnknownSymbol,
            ErrorKind::NoOlderData,
        ] {
            let notice = of(DataSource::Bybit, kind);
            assert!(!notice.retry);
            assert_eq!(notice.settings, None);
        }
    }

    /// Pictures of the error card for each kind of failure, in both themes and at two widths.
    #[test]
    #[ignore = "writes images for a person to look at"]
    fn gallery_of_the_error_cards() {
        use crate::ui::render_tests::{Screen, gallery_dir};
        let Some(_) = gallery_dir() else {
            return;
        };
        let _restore = theme::RestoreDefaultTheme;
        let cases = [
            (
                "ibkr-interrupted",
                ProviderError::interrupted(DataSource::Ibkr),
            ),
            (
                "ibkr-rate-limited",
                ProviderError::new(DataSource::Ibkr, ErrorKind::RateLimited),
            ),
            (
                "missing-key",
                ProviderError::new(DataSource::Tiingo, ErrorKind::MissingKey),
            ),
            (
                "unauthorized",
                ProviderError::new(DataSource::Alpaca, ErrorKind::Unauthorized),
            ),
            (
                "not-in-plan",
                ProviderError::new(DataSource::Alpaca, ErrorKind::NotInPlan),
            ),
            (
                "transport",
                ProviderError::new(
                    DataSource::Bybit,
                    ErrorKind::Transport(http::Error::Status(503)),
                ),
            ),
            (
                "rate-limited",
                ProviderError::new(DataSource::Binance, ErrorKind::RateLimited),
            ),
            (
                "blocked",
                ProviderError::new(DataSource::Bybit, ErrorKind::Blocked),
            ),
            (
                "refused",
                ProviderError::refused(DataSource::Bybit, "Not supported symbols"),
            ),
            (
                "no-data",
                ProviderError::new(DataSource::Yahoo, ErrorKind::NoData),
            ),
            (
                "unknown",
                ProviderError::new(DataSource::Gate, ErrorKind::UnknownSymbol),
            ),
        ];
        for (name, error) in &cases {
            for (light, width) in [(false, 640.0), (true, 640.0), (false, 220.0)] {
                let height = if width < 300. && error.venue.source == DataSource::Ibkr {
                    154.
                } else {
                    300.
                };
                let mut screen = Screen::new(vec2(width, height));
                screen.ctx.set_theme(if light {
                    egui::ThemePreference::Light
                } else {
                    egui::ThemePreference::Dark
                });
                let mut card = ChartCard::default();
                card.set_timeframe(Timeframe::HOUR_1);
                let symbol = if error.venue.source == DataSource::Ibkr {
                    let symbol = crate::service::chart_fixture::INTERRUPTED;
                    let market =
                        local_charts_market_core::VenueSymbol::new(DataSource::Ibkr, symbol);
                    let (mut preview, finish) =
                        crate::service::ibkr::preview::Preview::pending_sample(
                            &market,
                            Timeframe::HOUR_1,
                        );
                    assert!(finish());
                    preview.poll();
                    card.opening_preview = Some(preview);
                    card.set_top_inset(super::super::HEADER_HEIGHT);
                    symbol
                } else {
                    "BTCUSDT"
                };
                let mut last = None;
                for _ in 0..4 {
                    last = Some(screen.run(Vec::new(), |ui| {
                        theme::sync(ui.ctx());
                        let mut drawing =
                            DrawingFrame::new(&[], crate::model::Tool::Cursor, None, 1);
                        let mut replay = ReplayChartFrame {
                            selecting: false,
                            active: false,
                            picked_ms: None,
                            picked_range: None,
                        };
                        card.body(
                            ui,
                            symbol,
                            &[],
                            None,
                            Some(error),
                            PriceScaleMode::Regular,
                            error.venue.source,
                            &IndicatorConfig::default(),
                            None,
                            1,
                            &mut drawing,
                            &mut replay,
                        );
                    }));
                }
                screen.save(
                    &format!(
                        "chart-error-{name}-{}-{}",
                        if light { "light" } else { "dark" },
                        width as u32
                    ),
                    last.expect("ran"),
                );
            }
        }
    }
}
