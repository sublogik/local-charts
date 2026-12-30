//! The forms that set up a key or an address, which more than one view draws: Settings' Alpaca,
//! Oanda, CoinMarketCap, Tiingo, AI Assistant and SEC EDGAR pages, and the Setup Assistant's steps.
//! They hold what is typed, so every view that draws one has to draw the same instance: a key
//! half-typed in one is then still there in the other. The host that owns the instance, and acts on
//! what the forms ask for, is `host::settings::forms::SharedForms`.

use crate::host::account::{AccountAsk, AccountInputs};
use crate::model::custom::Secret;
use crate::service::llm::prefs::AiPrefs;
use crate::ui::account::flex_form::FlexForm;
use crate::ui::settings::ai::{AiAction, AiSettingsState};
use crate::ui::settings::api_keys::ApiKeysState;
use crate::ui::settings::dxfeed::DxFeedState;
use crate::ui::settings::ibkr::IbkrState;
use crate::ui::settings::ibkr_desktop::{self, IbkrDesktopState};
use crate::ui::settings::link::LinkState;
use crate::ui::settings::sec_edgar::SecEdgarState;

/// What the key and address forms have typed in them.
#[derive(Default)]
pub struct KeyForms {
    pub api_keys: ApiKeysState,
    pub ai: AiSettingsState,
    pub sec_edgar: SecEdgarState,
    pub ibkr: IbkrState,
    pub ibkr_desktop: IbkrDesktopState,
    pub flex: FlexForm,
    pub(in crate::ui) schwab: super::equity_access::Form,
    pub(in crate::ui) finnhub: super::finnhub::Form,
    pub(in crate::ui) massive: super::equity_access::Form,
    pub dxfeed: DxFeedState,
    pub link: LinkState,
}

/// What a form asks the host to do.
#[derive(Clone, Debug, PartialEq)]
pub enum FormAction {
    /// The AI Assistant form changed the provider or model, or asked to forget conversations.
    Ai(AiAction),
    /// The SEC contact address, empty to remove it.
    SetSecContact(String),
    /// Where Trader Workstation or IB Gateway listens.
    SetIbkrConnection(crate::service::ibkr::Connection),
    SetIbkrPreviews(bool),
    /// The port, certificate or access token of IBKR Desktop.
    SetIbkrDesktop(ibkr_desktop::Change),
    /// The account pages, what each account is, and the Flex reports.
    Account(AccountAsk),
    /// MetaTrader was turned on or off.
    SetMetaTrader(bool),
    /// Settings ▸ Market Data ▸ dxFeed, and a token typed there (empty: none).
    SetDxFeed(crate::model::dxfeed::Settings, Secret),
}

/// What the forms show that they do not keep themselves: the saved values. Read once per frame by
/// the host, so a change another window or another Mac made reaches the fields.
#[derive(Clone, Debug, Default)]
pub struct FormInputs {
    pub ai_prefs: AiPrefs,
    /// The saved contact address for the SEC; empty when none.
    pub sec_contact: String,
    /// The saved connection to Trader Workstation or IB Gateway.
    pub ibkr: crate::service::ibkr::Connection,
    pub ibkr_desktop: ibkr_desktop::Saved,
    pub account: AccountInputs,
    pub metatrader: crate::model::metatrader::Settings,
    pub dxfeed: crate::model::dxfeed::Settings,
}
