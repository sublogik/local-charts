//! What the Setup Assistant says about each step: its name, what it is for, what it costs, why it
//! is asked and what it gives. The wording of the key forms themselves stays with Settings, whose
//! pieces the steps draw; this is the part around them.

use crate::i18n::tr;
use crate::model::setup::{Occasion, StepKey};
use crate::ui::icons::Icon;
use crate::ui::settings::api_keys::KeyPage;
use crate::ui::settings::market_data::Service;
use crate::ui::settings::window::SettingsSection;

/// The Settings page a step is the setup of; the import has none.
pub fn section(step: StepKey) -> Option<SettingsSection> {
    match step {
        StepKey::PhoneLink => Some(SettingsSection::PhoneLink),
        StepKey::Sync => Some(SettingsSection::Sync),
        StepKey::MetaTrader => Some(SettingsSection::MetaTrader),
        StepKey::TradingView => None,
        _ => service(step).map(|_| SettingsSection::MarketData),
    }
}

/// The card of the Market Data page a step is the setup of.
pub fn service(step: StepKey) -> Option<Service> {
    match step {
        StepKey::Alpaca => Some(Service::Alpaca),
        StepKey::Oanda => Some(Service::Oanda),
        StepKey::Tiingo => Some(Service::Tiingo),
        StepKey::Schwab => Some(Service::Schwab),
        StepKey::Massive => Some(Service::Massive),
        StepKey::Finnhub => Some(Service::Finnhub),
        StepKey::DxFeed => Some(Service::DxFeed),
        StepKey::IbkrDesktop => Some(Service::Ibkr),
        StepKey::CoinMarketCap => Some(Service::CoinMarketCap),
        StepKey::SecEdgar => Some(Service::SecEdgar),
        StepKey::IbkrFlex => Some(Service::Ibkr),
        StepKey::MetaTrader | StepKey::PhoneLink | StepKey::Sync | StepKey::TradingView => None,
    }
}

/// The key form a step draws, for the steps that are one.
pub fn key_page(step: StepKey) -> Option<KeyPage> {
    match step {
        StepKey::Alpaca => Some(KeyPage::Alpaca),
        StepKey::Oanda => Some(KeyPage::Oanda),
        StepKey::Tiingo => Some(KeyPage::Tiingo),
        StepKey::CoinMarketCap => Some(KeyPage::CoinMarketCap),
        _ => None,
    }
}

/// The step's logo, for the steps that are a provider: the line mark Settings' sidebar shows, so
/// the two match. The others have only an icon.
pub fn mark(step: StepKey) -> Option<Icon> {
    match step {
        StepKey::Alpaca
        | StepKey::Oanda
        | StepKey::Tiingo
        | StepKey::Schwab
        | StepKey::Massive
        | StepKey::Finnhub
        | StepKey::DxFeed
        | StepKey::IbkrDesktop
        | StepKey::CoinMarketCap
        | StepKey::SecEdgar
        | StepKey::IbkrFlex => Some(icon(step)),
        StepKey::MetaTrader | StepKey::PhoneLink | StepKey::Sync | StepKey::TradingView => None,
    }
}

pub fn icon(step: StepKey) -> Icon {
    service(step).map_or_else(
        || section(step).map_or(Icon::Download, SettingsSection::icon),
        Service::icon,
    )
}

pub fn title(step: StepKey) -> &'static str {
    match step {
        StepKey::TradingView => tr!("Import from TradingView"),
        StepKey::IbkrFlex => tr!("IBKR trade history"),
        StepKey::IbkrDesktop => "IBKR Desktop",
        _ => service(step).map_or_else(
            || section(step).map_or("", SettingsSection::title),
            Service::title,
        ),
    }
}

/// One line on what the step is for.
pub fn subtitle(step: StepKey) -> &'static str {
    match step {
        StepKey::Alpaca => tr!("US stocks and ETFs"),
        StepKey::Oanda => tr!("Forex, metals and index CFDs"),
        StepKey::Tiingo => tr!("Forex history kept on this computer"),
        StepKey::Schwab | StepKey::Massive => tr!("US stocks and ETFs"),
        StepKey::DxFeed => tr!("US stocks and indices"),
        StepKey::CoinMarketCap => tr!("Market sentiment charts"),
        StepKey::IbkrDesktop => tr!("Interactive Brokers without Trader Workstation"),
        StepKey::MetaTrader => tr!("Your broker's markets"),
        StepKey::Finnhub => tr!("Market news"),
        StepKey::IbkrFlex => tr!("Your past trades from Interactive Brokers"),
        StepKey::SecEdgar => tr!("Earnings dates and filings"),
        StepKey::PhoneLink => tr!("Your Interactive Brokers charts on Android"),
        StepKey::Sync if crate::platform::has_device_sync() => {
            tr!("Use your charts on another device")
        }
        StepKey::Sync => tr!("The same setup on every Mac"),
        StepKey::TradingView => tr!("Bring layouts, drawings, watchlists and scripts over"),
    }
}

/// What it costs, as short chips. The first one is also what the list on the welcome page says.
pub fn chips(step: StepKey) -> Vec<&'static str> {
    match step {
        StepKey::Alpaca => vec![tr!("Free account")],
        StepKey::Oanda => vec![tr!("Free practice account")],
        StepKey::Tiingo => vec![tr!("Free plan")],
        StepKey::Schwab => vec![tr!("Schwab account"), tr!("App key + secret + sign-in")],
        StepKey::Massive | StepKey::Finnhub => vec![tr!("Free plan"), tr!("Optional")],
        StepKey::DxFeed => vec![tr!("Free demo"), tr!("Optional")],
        StepKey::CoinMarketCap => vec![tr!("Free Basic plan"), tr!("Optional")],
        StepKey::IbkrDesktop => vec![tr!("Interactive Brokers account"), tr!("Optional")],
        StepKey::MetaTrader => vec![tr!("Free, no account"), tr!("Optional")],
        StepKey::IbkrFlex => vec![tr!("Free with your IBKR account"), tr!("Optional")],
        StepKey::SecEdgar => vec![tr!("Free, no account")],
        StepKey::PhoneLink => vec![tr!("Free, no account"), tr!("Optional")],
        StepKey::Sync if crate::platform::has_device_sync() => {
            vec![tr!("Optional"), tr!("Use your own storage")]
        }
        StepKey::Sync => vec![tr!("Free with your Apple Account")],
        StepKey::TradingView => vec![tr!("Preview first")],
    }
}

/// Why the key, account or permission is asked for.
pub fn why(step: StepKey) -> &'static str {
    match step {
        StepKey::Alpaca => tr!(
            "Alpaca provides US stock prices, dividends and splits. It also verifies companies for SEC filings, even when another feed supplies prices."
        ),
        StepKey::Oanda => {
            tr!("Oanda's markets need an account ID and an access token. A practice account works.")
        }
        StepKey::Tiingo => tr!(
            "Tiingo's free plan covers forex pairs, metals and index CFDs. Local Charts keeps the history it downloads on this computer, so it stays within the plan's limits."
        ),
        StepKey::Schwab => Service::Schwab.about(),
        StepKey::Massive => Service::Massive.about(),
        StepKey::Finnhub => Service::Finnhub.about(),
        StepKey::DxFeed => tr!(
            "dxFeed's public demo charts a few US stocks, ETFs and indices without an account. With a dxFeed account of your own you get the markets it includes."
        ),
        StepKey::CoinMarketCap => tr!(
            "Sentiment charts such as Fear and Greed and Altcoin Season come from CoinMarketCap. They work without a key; a free one raises the request limits."
        ),
        StepKey::IbkrDesktop => tr!(
            "IBKR Desktop gives its data only to a program that knows its access token, and proves itself with its certificate. Local Charts only reads market data with it and never places orders."
        ),
        StepKey::MetaTrader => tr!(
            "MetaTrader 5 is running on this computer. Local Charts can chart your broker's symbols from it. It only reads: it never signs in or places orders."
        ),
        StepKey::IbkrFlex => tr!(
            "Trader Workstation and IB Gateway only hand over the last trades. Older ones come from IBKR's Flex Web Service, which needs a query and a token you make once in Client Portal. The token can only read reports."
        ),
        StepKey::SecEdgar => crate::ui::settings::sec_edgar::why(),
        StepKey::PhoneLink => tr!(
            "Your phone reads these charts from this computer and never signs in to Interactive Brokers. Keep Local Charts and IB Gateway open here while you use it."
        ),
        StepKey::Sync if crate::platform::has_device_sync() => tr!(
            "Sync is free in Local Charts. Your storage or hosting provider may charge for usage."
        ),
        StepKey::Sync => tr!(
            "iCloud Sync uses your Apple Account and your own iCloud storage, so there is nothing else to sign up for."
        ),
        StepKey::TradingView => {
            tr!("Layouts, drawings, watchlists and scripts the TradingView app has loaded.")
        }
    }
}

/// What the step gives, two or three lines for the "What you get" card.
pub fn benefits(step: StepKey) -> Vec<&'static str> {
    match step {
        StepKey::Alpaca => vec![
            tr!(
                "Live quotes and candles for US stocks and ETFs from an official feed, with years of intraday history"
            ),
            tr!("Company search by name, dividends and splits"),
        ],
        StepKey::Oanda => vec![
            tr!("Forex pairs, metals and index CFDs from Oanda"),
            tr!("Works with practice and live accounts"),
        ],
        StepKey::Tiingo => vec![
            tr!("Forex pairs, metals and index CFDs, live and with history"),
            tr!("History kept on this computer, within the free plan's limits"),
        ],
        StepKey::Schwab | StepKey::Massive => vec![
            tr!("Candles load as you open and scroll a chart"),
            tr!("Screen a list of tickers with your own data"),
        ],
        StepKey::DxFeed => vec![
            tr!("Live quotes and candles, searched with DXFEED: before a symbol"),
            tr!("No account needed for the demo, which runs about 15 minutes late"),
        ],
        StepKey::CoinMarketCap => vec![
            tr!("Fear and Greed and Altcoin Season charts"),
            tr!("Higher request limits with a free Basic plan key"),
        ],
        StepKey::IbkrDesktop => vec![
            tr!("Candles, prices and search from the program you already have open"),
            tr!("The market data your Interactive Brokers account includes, at no extra cost"),
        ],
        StepKey::MetaTrader => vec![
            tr!("Your broker's prices and history, under its own symbol names"),
            tr!("Candles load as you open and scroll a chart"),
        ],
        StepKey::Finnhub => vec![
            tr!("Market headlines alongside IBKR news"),
            tr!("Search and filter on this device"),
        ],
        StepKey::IbkrFlex => vec![
            tr!("Your trades of this year and the four before it, on the Trades page"),
            tr!("Commissions and results that IBKR only settles overnight"),
            tr!("Kept on this computer and fetched once each morning"),
        ],
        StepKey::SecEdgar => vec![
            tr!("Earnings dates for US stocks, marked on the chart"),
            tr!("Company filings in the Financials window"),
        ],
        StepKey::PhoneLink => vec![
            tr!("Live charts, their history and symbol search in Local Charts for Android"),
            tr!("At home on your own network, and away through your own Tailscale"),
            tr!("Prices only: no orders, accounts, files or settings"),
        ],
        StepKey::Sync if crate::platform::has_device_sync() => vec![
            tr!("Share watchlists and saved chart layouts across computers"),
            tr!("Open watchlists on Android"),
            tr!("API keys are never synced"),
        ],
        StepKey::Sync => vec![
            tr!("Watchlists, layouts, drawings, templates and scripts, the same on every Mac"),
            tr!("Portfolios and paper-trading accounts too"),
            tr!("API keys are never synced"),
        ],
        StepKey::TradingView => Vec::new(),
    }
}

/// The welcome page's headline.
pub fn welcome_title(occasion: Occasion) -> &'static str {
    match occasion {
        Occasion::First => tr!("Welcome to Local Charts"),
        Occasion::New => tr!("Something New to Set Up"),
        Occasion::Opened => tr!("Setup Assistant"),
    }
}

pub fn welcome_subtitle(occasion: Occasion) -> &'static str {
    match occasion {
        Occasion::First => {
            tr!("A few free keys unlock more markets and features. Every step is optional.")
        }
        Occasion::New => tr!("Since you last went through setup, Local Charts added these."),
        Occasion::Opened => {
            tr!("Review what is set up and finish the rest. Every step is optional.")
        }
    }
}

/// What the import brings over, kind by kind, for the TradingView step: an icon, a name and a line
/// on what it holds. Without numbers, because nothing of TradingView's data is read before the
/// person chooses to import.
pub fn import_kinds() -> [(Icon, &'static str, &'static str); 3] {
    [
        (
            Icon::BarChart,
            tr!("Layouts and drawings"),
            tr!("Your chart grids, with the markets, timeframes and drawings on them."),
        ),
        (
            Icon::List,
            tr!("Watchlists"),
            tr!("Your lists and their sections, matched to markets here."),
        ),
        (
            Icon::Code,
            tr!("Scripts"),
            tr!("The Pine scripts you wrote, saved to your script library."),
        ),
    ]
}

/// Said under the kinds: when the app looks into TradingView's data.
pub fn import_reads_on_choice() -> &'static str {
    tr!("Local Charts reads TradingView’s data only when you choose to import.")
}
