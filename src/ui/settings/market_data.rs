//! Settings ▸ Market Data: the outside services DegenView reads market data and company
//! information from, one folding card each. Each card draws the service's own form; this page
//! only says how the service is doing and which cards are unfolded.

use std::collections::HashSet;

use crate::i18n::{tr, tr_c};
use crate::ui::account;
use crate::ui::icons::Icon;
use crate::ui::kit::Tone;
use crate::ui::settings::api_keys::{self, KeyPage};
use crate::ui::settings::forms::{FormAction, FormInputs, KeyForms};
use crate::ui::settings::tiingo::{self, TiingoAction, TiingoState};
use crate::ui::settings::{dxfeed, fold_card, ibkr, ibkr_desktop, sec_edgar};
use crate::ui::{kit, theme};
use eframe::egui;
use local_charts_market_core::DataSource;

/// One service on the page.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Service {
    Alpaca,
    Ibkr,
    Schwab,
    Massive,
    Finnhub,
    TwelveData,
    DxFeed,
    Oanda,
    Tiingo,
    Bitpanda,
    CoinMarketCap,
    SecEdgar,
}

impl Service {
    /// In the order the page lists them.
    pub const ALL: [Self; 12] = [
        Self::Alpaca,
        Self::SecEdgar,
        Self::Ibkr,
        Self::Schwab,
        Self::Massive,
        Self::Finnhub,
        Self::TwelveData,
        Self::DxFeed,
        Self::Oanda,
        Self::Tiingo,
        Self::Bitpanda,
        Self::CoinMarketCap,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Alpaca => "Alpaca",
            Self::Oanda => "Oanda",
            Self::Tiingo => "Tiingo",
            Self::TwelveData => "Twelve Data",
            Self::DxFeed => "dxFeed",
            Self::Bitpanda => "Bitpanda",
            Self::Ibkr => "Interactive Brokers",
            Self::Schwab => "Charles Schwab",
            Self::Massive => "Massive (Polygon)",
            Self::Finnhub => "Finnhub",
            Self::CoinMarketCap => "CoinMarketCap",
            Self::SecEdgar => "SEC EDGAR",
        }
    }

    /// The service's line mark, which the Setup Assistant shows.
    pub(in crate::ui) fn icon(self) -> Icon {
        match self {
            Self::Alpaca => Icon::AlpacaMark,
            Self::Oanda => Icon::OandaMark,
            Self::Tiingo => Icon::TiingoMark,
            Self::TwelveData => Icon::TwelveDataMark,
            Self::DxFeed => Icon::DxFeedMark,
            Self::Bitpanda => Icon::BitpandaMark,
            Self::Ibkr => Icon::IbkrMark,
            Self::Schwab => Icon::BuildingColumns,
            Self::Massive => Icon::ChartLine,
            Self::Finnhub => Icon::DocText,
            Self::CoinMarketCap => Icon::CoinMarketCapMark,
            Self::SecEdgar => Icon::SecEdgarMark,
        }
    }

    /// A feed links to the same card that displays its logo.
    pub(crate) fn for_source(source: DataSource) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|card| card.source() == Some(source))
    }

    /// The market data source whose logo the card wears; the SEC is not one.
    fn source(self) -> Option<DataSource> {
        Some(match self {
            Self::Alpaca => DataSource::Alpaca,
            Self::Oanda => DataSource::Oanda,
            Self::Tiingo => DataSource::Tiingo,
            Self::TwelveData => DataSource::TwelveData,
            Self::Bitpanda => DataSource::Bitpanda,
            Self::Ibkr => DataSource::Ibkr,
            Self::Schwab => DataSource::Schwab,
            Self::Massive => DataSource::Massive,
            Self::CoinMarketCap => DataSource::CoinMarketCap,
            Self::DxFeed => DataSource::DxFeed,
            Self::SecEdgar | Self::Finnhub => return None,
        })
    }

    /// The line under the name: what the service is for.
    pub(super) fn summary(self) -> &'static str {
        match self {
            Self::Alpaca => tr!("US stocks and ETFs"),
            Self::Oanda => tr!("Forex, metals and index CFDs"),
            Self::Tiingo => tr!("Forex history kept on this computer"),
            Self::TwelveData => tr!("Stocks, forex, metals and coins"),
            Self::DxFeed => tr!("US stocks, indices, forex and futures"),
            Self::Bitpanda => tr!("Crypto markets"),
            Self::Ibkr | Self::Schwab | Self::Massive => tr!("US shares and funds"),
            Self::CoinMarketCap => tr!("Market sentiment charts"),
            Self::Finnhub => tr!("Market news"),
            Self::SecEdgar => tr!("Earnings dates and filings"),
        }
    }

    /// What sets the service apart, shown beside its name. "Free" is one anybody can use without
    /// paying: a free plan, a practice account, a public demo or no account at all.
    fn chips(self) -> Vec<&'static str> {
        let free = match self {
            Self::Alpaca
            | Self::TwelveData
            | Self::Oanda
            | Self::Tiingo
            | Self::CoinMarketCap
            | Self::Finnhub
            | Self::SecEdgar => Some(tr_c!("price", "Free")),
            Self::DxFeed => Some(tr!("Free demo")),
            Self::Ibkr | Self::Bitpanda | Self::Schwab | Self::Massive => None,
        };
        let preferred = if crate::paths::PERSONAL {
            Self::Ibkr
        } else {
            Self::Alpaca
        };
        let recommended = (self == preferred).then(|| tr!("Recommended"));
        recommended.into_iter().chain(free).collect()
    }

    /// What the unfolded card says first.
    pub(in crate::ui) fn about(self) -> &'static str {
        match self {
            Self::Alpaca => tr!("Connect Alpaca to chart US stocks and ETFs in Local Charts."),
            Self::Oanda => {
                tr!("Connect Oanda to chart forex, metals and index CFDs in Local Charts.")
            }
            Self::Tiingo => tr!(
                "Connect Tiingo's free plan to chart forex pairs, metals and index CFDs, with their history kept on this computer."
            ),
            Self::TwelveData => tr!(
                "Connect a Twelve Data API key to search and chart US stocks and ETFs, forex pairs, metals and coins. The free plan is enough."
            ),
            Self::DxFeed => tr!(
                "Chart markets from dxFeed: its public demo, or the data your own dxFeed account has."
            ),
            Self::Bitpanda => tr!(
                "Connect a Bitpanda Fusion API key to search and chart the crypto markets Bitpanda trades."
            ),
            Self::Ibkr => tr!(
                "Chart US shares and funds from Trader Workstation, IB Gateway or IBKR Desktop, with the prices your Interactive Brokers account has."
            ),
            Self::Schwab => tr!("Chart US stocks with your own approved Schwab Market Data app."),
            Self::Massive => tr!(
                "Use your own Massive or Polygon key. History and snapshots depend on your plan."
            ),
            Self::CoinMarketCap => {
                tr!("Market sentiment charts, with optional higher API rate limits.")
            }
            Self::Finnhub => tr!(
                "Use your free Finnhub key for market headlines. Your watchlists and positions stay private. For personal use only."
            ),
            Self::SecEdgar => tr!("Load earnings dates and company filings from the SEC."),
        }
    }

    /// The key form the card draws, for the services that are one.
    fn key_page(self) -> Option<KeyPage> {
        match self {
            Self::Alpaca => Some(KeyPage::Alpaca),
            Self::Oanda => Some(KeyPage::Oanda),
            Self::Tiingo => Some(KeyPage::Tiingo),
            Self::TwelveData => Some(KeyPage::TwelveData),
            Self::Bitpanda => Some(KeyPage::Bitpanda),
            Self::CoinMarketCap => Some(KeyPage::CoinMarketCap),
            Self::DxFeed
            | Self::Ibkr
            | Self::SecEdgar
            | Self::Schwab
            | Self::Massive
            | Self::Finnhub => None,
        }
    }
}

/// Which cards are unfolded.
#[derive(Default)]
pub struct MarketDataState {
    open: HashSet<Service>,
    /// Folded by the click of the last frame: drawn once more, for what its form has not saved.
    folding: Option<Service>,
    /// The card to bring into view, set by whoever asked for one service.
    reveal: Option<Service>,
}

impl MarketDataState {
    pub fn is_open(&self, service: Service) -> bool {
        self.open.contains(&service)
    }

    /// Unfolds `service` and scrolls to it at the next draw.
    pub fn open(&mut self, service: Service) {
        self.unfold(service);
        self.reveal = Some(service);
    }

    /// A search inside a card scrolls to the control, not the card's header.
    pub(super) fn unfold(&mut self, service: Service) {
        self.reveal = None;
        self.open.insert(service);
        self.folding.take_if(|folding| *folding == service);
    }
}

/// What the cards read and write.
pub(in crate::ui) struct Page<'a> {
    pub state: &'a mut MarketDataState,
    pub forms: &'a mut KeyForms,
    pub tiingo: &'a mut TiingoState,
    pub inputs: &'a FormInputs,
}

/// What the cards ask for.
#[derive(Default)]
pub(in crate::ui) struct Asked {
    pub forms: Vec<FormAction>,
    pub tiingo: Vec<TiingoAction>,
}

pub(in crate::ui) fn body(ui: &mut egui::Ui, page: &mut Page<'_>) -> Asked {
    let mut asked = Asked::default();
    for service in Service::ALL {
        ui.push_id(service.title(), |ui| {
            card(ui, page, service, &mut asked);
        });
        ui.add_space(10.0);
    }
    if !page.state.is_open(Service::Tiingo) {
        // Unfolding the card again reads the history again.
        page.tiingo.leave();
    }
    asked
}

fn card(ui: &mut egui::Ui, page: &mut Page<'_>, service: Service, asked: &mut Asked) {
    let open = page.state.is_open(service);
    let folding = page.state.folding.take_if(|folding| *folding == service);
    let badge = badge(ui.ctx(), page, service);
    let chips = service.chips();
    let head = fold_card::Header {
        name: service.title(),
        summary: service.summary(),
        chips: &chips,
        badge: badge.as_ref().map(|(text, tone)| (text.as_str(), *tone)),
    };
    let (response, rect) = fold_card::show(
        ui,
        &head,
        open,
        |ui, tile| match service.source() {
            Some(source) => fold_card::brand_mark(ui, source, tile),
            None => kit::paint_card_badge(ui, tile, service.icon()),
        },
        |ui| {
            if folding.is_some() {
                kit::last_look(&ui.ctx().clone(), || unfolded(ui, page, service, asked));
            } else {
                unfolded(ui, page, service, asked);
            }
        },
    );
    if folding.is_some() {
        page.state.open.remove(&service);
    } else if response.clicked() && open {
        page.state.folding = Some(service);
        ui.ctx().request_repaint();
    } else if response.clicked() {
        page.state.open.insert(service);
    }
    if page.state.reveal == Some(service) {
        page.state.reveal = None;
        ui.scroll_to_rect(rect, Some(egui::Align::TOP));
    }
}

fn saved_badge(saved: bool) -> (String, Tone) {
    if saved {
        (tr!("Saved").to_owned(), Tone::Good)
    } else {
        (tr!("Not configured").to_owned(), Tone::Neutral)
    }
}

/// How the service is doing, where the app knows without asking it. Nothing until it has looked.
fn badge(ctx: &egui::Context, page: &mut Page<'_>, service: Service) -> Option<(String, Tone)> {
    if let Some(key_page) = service.key_page() {
        let (text, tone) = api_keys::saved_badge(&page.forms.api_keys, key_page);
        return Some((text.to_owned(), tone));
    }
    match service {
        Service::Finnhub => page.forms.finnhub.saved(ctx).map(saved_badge),
        Service::Schwab | Service::Massive => {
            crate::service::equity_access::configured(service.source()?).map(saved_badge)
        }
        Service::DxFeed => Some(match &page.inputs.dxfeed {
            settings if !settings.enabled => (tr!("Off").to_owned(), Tone::Neutral),
            settings if !settings.is_ready() => (tr!("Not configured").to_owned(), Tone::Neutral),
            _ => (tr!("On").to_owned(), Tone::Good),
        }),
        Service::SecEdgar => {
            let (text, tone) = sec_edgar::badge(&page.inputs.sec_contact);
            Some((text.to_owned(), tone))
        }
        // Whether the program answers is only known from a test.
        _ => None,
    }
}

fn unfolded(ui: &mut egui::Ui, page: &mut Page<'_>, service: Service, asked: &mut Asked) {
    // The forms space themselves, as they do on a page.
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.add(
        egui::Label::new(kit::text(
            service.about(),
            kit::size::SUBHEADLINE + 1.0,
            kit::REGULAR,
            theme::text_secondary(),
        ))
        .wrap(),
    );
    ui.add_space(14.0);
    if let Some(key_page) = service.key_page() {
        api_keys::page_body(ui, &mut page.forms.api_keys, key_page);
    }
    match service {
        Service::Schwab => page.forms.schwab.show(ui, DataSource::Schwab),
        Service::Finnhub => page.forms.finnhub.show(ui),
        Service::Massive => page.forms.massive.show(ui, DataSource::Massive),
        Service::DxFeed => {
            if let Some((settings, token)) =
                dxfeed::body(ui, &mut page.forms.dxfeed, &page.inputs.dxfeed)
            {
                asked.forms.push(FormAction::SetDxFeed(settings, token));
            }
        }
        Service::Tiingo => tiingo::history_body(ui, page.tiingo, &mut asked.tiingo),
        Service::Ibkr => {
            if let Some(connection) = ibkr::body(ui, &mut page.forms.ibkr, &page.inputs.ibkr) {
                asked.forms.push(FormAction::SetIbkrConnection(connection));
            }
            ui.add_space(18.0);
            if let Some(change) =
                ibkr_desktop::body(ui, &mut page.forms.ibkr_desktop, &page.inputs.ibkr_desktop)
            {
                asked.forms.push(FormAction::SetIbkrDesktop(change));
            }
            let saved = crate::service::ibkr::preview::enabled();
            let mut keep = saved;
            ui.add_space(12.);
            let title = tr!("Keep chart previews on this device");
            super::window::reveal(ui, title);
            kit::switch_row(ui, title, &mut keep);
            if keep != saved {
                asked.forms.push(FormAction::SetIbkrPreviews(keep));
            }
            ui.add(egui::Label::new(kit::text(
                tr!("Show up to 300 recent candles while a chart loads. Previews expire after three days. Clear the cache to remove them."),
                kit::size::CALLOUT, kit::REGULAR, theme::text_secondary(),
            )).wrap());
            if let Some(ask) =
                account::settings::body(ui, &mut page.forms.flex, &page.inputs.account)
            {
                asked.forms.push(FormAction::Account(ask));
            }
        }
        Service::SecEdgar => {
            if let Some(contact) =
                sec_edgar::body(ui, &mut page.forms.sec_edgar, &page.inputs.sec_contact)
            {
                asked.forms.push(FormAction::SetSecContact(contact));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::{Clicker, Screen, gallery_dir};
    use crate::ui::settings::window::{SIDEBAR_WIDTH, SettingsSection, WINDOW_SIZE, page_shell};
    use crate::ui::theme::{AppTheme, RestoreDefaultTheme, apply};

    #[test]
    fn asking_for_a_service_unfolds_its_card() {
        let mut state = MarketDataState::default();
        assert!(!state.is_open(Service::Tiingo));
        state.open(Service::Tiingo);
        state.open(Service::Tiingo);
        assert!(state.is_open(Service::Tiingo));
    }

    #[test]
    fn folding_a_card_saves_what_was_typed_in_it() {
        let mut clicker = Clicker::new(WINDOW_SIZE - egui::Vec2::new(SIDEBAR_WIDTH, -900.0));
        egui_extras::install_image_loaders(&clicker.context());
        let mut state = MarketDataState::default();
        state.open(Service::SecEdgar);
        let (mut forms, mut tiingo) = (KeyForms::default(), TiingoState::default());
        let inputs = FormInputs::default();
        let mut asked = Vec::new();
        let mut draw = |ui: &mut egui::Ui| {
            let mut page = Page {
                state: &mut state,
                forms: &mut forms,
                tiingo: &mut tiingo,
                inputs: &inputs,
            };
            asked.extend(body(ui, &mut page).forms);
        };
        clicker.frame(Vec::new(), &mut draw);
        let field = kit::field_id("sec-contact");
        let ctx = clicker.context();
        ctx.memory_mut(|memory| memory.request_focus(field));
        clicker.frame(Vec::new(), &mut draw);
        let typed = "jane@example.com".to_owned();
        clicker.frame(vec![egui::Event::Text(typed.clone())], &mut draw);
        clicker.click_text("SEC EDGAR", &mut draw);
        assert_eq!(asked, [FormAction::SetSecContact(typed)]);
        assert!(!state.is_open(Service::SecEdgar));
    }

    /// The page folded and with cards open, in both themes; with `DEGENVIEW_GALLERY_DIR` set it
    /// is written out to look at. Run it with `DEGENVIEW_NO_KEYCHAIN=1`.
    #[test]
    #[ignore = "reads the key stores and writes images for a person to look at"]
    fn gallery_of_the_market_data_page() {
        let _theme = RestoreDefaultTheme;
        for (name, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            for (shown, open) in [
                ("folded", vec![]),
                ("alpaca", vec![Service::Alpaca]),
                ("tiingo", vec![Service::Tiingo]),
                ("ibkr", vec![Service::Ibkr]),
                ("dxfeed", vec![Service::DxFeed]),
                ("sec", vec![Service::SecEdgar]),
                ("finnhub", vec![Service::Finnhub]),
            ] {
                let mut screen = Screen::new(WINDOW_SIZE - egui::Vec2::new(SIDEBAR_WIDTH, -500.0));
                egui_extras::install_image_loaders(&screen.ctx);
                apply(&screen.ctx, app_theme);
                let mut state = MarketDataState::default();
                open.into_iter().for_each(|one| state.open(one));
                let mut forms = KeyForms::default();
                let mut tiingo = TiingoState::default();
                let inputs = FormInputs::default();
                let mut last = None;
                for _ in 0..12 {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    last = Some(screen.run(Vec::new(), |ui| {
                        let mut shell =
                            ui.new_child(egui::UiBuilder::new().max_rect(ui.max_rect()));
                        page_shell(
                            &mut shell,
                            SettingsSection::MarketData,
                            "Connect the services Local Charts reads market data and company filings from.",
                            |ui| {
                                body(
                                    ui,
                                    &mut Page {
                                        state: &mut state,
                                        forms: &mut forms,
                                        tiingo: &mut tiingo,
                                        inputs: &inputs,
                                    },
                                );
                            },
                        );
                    }));
                }
                if gallery_dir().is_some() {
                    screen.save(
                        &format!("settings-market-data-{shown}-{name}"),
                        last.expect("a frame"),
                    );
                }
            }
        }
    }
}
