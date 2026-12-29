//! What is set up for IBKR Desktop, the program Interactive Brokers charts are read from where
//! neither Trader Workstation nor IB Gateway runs: its port and certificate, saved in the store
//! (`ibkr.desktop`, this computer only), and its access token, kept with the providers' keys.

use crate::service::keychain::api_keys::ApiKeyStore;
use crate::service::webhook::delivery::SecretStoreError;
pub use crate::service::wiring::desktop::{
    CertificateProblem, DEFAULT_PORT, SETTINGS_KEY, Settings, looks_like_token, read_certificate,
};
use crate::service::wiring::{self, ibkr::Road};
use crate::store::Store;

/// Which of Interactive Brokers' programs answers now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    /// Trader Workstation or IB Gateway.
    Tws,
    Desktop,
    /// None has answered yet, or none does any more.
    None,
}

/// Reads the saved settings; the ones to use from now on.
pub(super) fn load(store: &Store) {
    apply(store.setting(SETTINGS_KEY).unwrap_or_default());
}

/// Uses `settings` from now on.
pub fn apply(settings: Settings) {
    if wiring::desktop::configure(settings) {
        wiring::gateway().desktop_changed();
    }
}

/// The settings in force.
pub fn settings() -> Settings {
    wiring::desktop::settings()
}

/// Saves the access token; an empty one removes it. Waits for the system's password storage.
pub fn save_token(token: &str) -> Result<(), SecretStoreError> {
    ApiKeyStore::ibkr_desktop().save(token)?;
    wiring::gateway().desktop_changed();
    Ok(())
}

/// Finds out whether a token is saved. Waits for the system's password storage.
pub fn sample_token() -> bool {
    ApiKeyStore::ibkr_desktop().is_configured()
}

/// Whether a token is known to be saved: what a frame may ask.
pub fn has_token() -> bool {
    ApiKeyStore::ibkr_desktop().stamp().configured == Some(true)
}

/// The program that answers now. Reads memory only.
pub fn source() -> Source {
    match wiring::gateway().connected_road() {
        Some(Road::Tws) => Source::Tws,
        Some(Road::Desktop) => Source::Desktop,
        None => Source::None,
    }
}
