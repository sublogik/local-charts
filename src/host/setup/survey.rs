//! What the Setup Assistant knows about this computer: which steps exist here and which are set
//! up. Read once on a worker when the assistant starts or is opened by hand (`Survey::look`),
//! because a Keychain question, a folder scan and the database are not for a frame; and read again
//! each frame, from what is already known, while the sheet is open (`done_now`).

use crate::host::account::FlexSettings;
use crate::host::link::LinkHost;
use crate::host::sync::{SyncHost, SyncView};
use crate::model::setup::{StepKey, StepSet};
use crate::platform;
use crate::service::fundamentals;
use crate::service::ibkr::desktop;
use crate::service::keychain::api_keys;
use crate::service::metatrader;
use crate::service::tradingview;
use crate::store::SharedStore;
use crate::ui::settings::forms::FormInputs;
use local_charts_market_core::DataSource;
use local_charts_market_core::lock::lock;

/// The steps that are one key of a data source, and the source.
const KEY_STEPS: [(StepKey, DataSource); 6] = [
    (StepKey::Alpaca, DataSource::Alpaca),
    (StepKey::Oanda, DataSource::Oanda),
    (StepKey::Tiingo, DataSource::Tiingo),
    (StepKey::CoinMarketCap, DataSource::CoinMarketCap),
    (StepKey::Schwab, DataSource::Schwab),
    (StepKey::Massive, DataSource::Massive),
];

/// How this computer stands, as of one look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Survey {
    /// The steps this computer can do at all, in the assistant's order.
    pub available: Vec<StepKey>,
    /// The steps that were set up at the time.
    pub done: StepSet,
    /// The steps whose key or address the environment gives. They stay set up whatever the
    /// Keychain says, so they are kept apart from the ones a person typed in.
    pub from_env: StepSet,
}

impl Survey {
    /// What can be known before the look is over: the steps this build has, no TradingView data,
    /// nothing set up. The sheet opened by hand shows this much while the look runs.
    pub fn provisional() -> Self {
        Self {
            available: available(
                platform::has_icloud_sync() || platform::has_device_sync(),
                false,
                false,
                false,
            ),
            ..Self::default()
        }
    }

    /// Looks at this computer. Blocks on the Keychain and the store, so it runs on a worker. The
    /// store is locked only while it is read. Of TradingView it asks only whether the app is here
    /// (`tradingview::installed`, a folder that exists): its data is read when the person chooses
    /// to import, never before.
    pub fn look(store: &SharedStore, sync: &SyncHost, link: &LinkHost) -> Self {
        Self::look_with(store, sync, link, tradingview::installed)
    }

    /// [`Survey::look`] with the answer to "is TradingView's app on this computer" given. It is
    /// the survey's only way into TradingView: a test passes its own, and nothing here can read
    /// the app's data.
    pub fn look_with(
        store: &SharedStore,
        sync: &SyncHost,
        link: &LinkHost,
        tradingview_installed: impl FnOnce() -> bool,
    ) -> Self {
        let tradingview_installed = tradingview_installed();
        let mut done = StepSet::new();
        let mut from_env = StepSet::new();
        for (step, source) in KEY_STEPS {
            let in_environment = api_keys::from_environment(source);
            if in_environment {
                from_env.insert(step);
            }
            let saved =
                api_keys::sample_key(source).is_some_and(|stamp| stamp.configured == Some(true));
            if saved || in_environment {
                done.insert(step);
            }
        }

        if api_keys::ApiKeyStore::finnhub().is_configured() {
            done.insert(StepKey::Finnhub);
        }

        let (contact, sync_enabled, reads_terminal, dxfeed, has_account, flex) = {
            let store = lock(store);
            (
                store.setting::<String>(fundamentals::CONTACT_KEY),
                store.sync_enabled(),
                store.metatrader().enabled,
                store.dxfeed(),
                // Known from an earlier run: the program is looked for only after this look.
                store
                    .account_standings()
                    .is_ok_and(|known| known.known().next().is_some()),
                store
                    .setting::<FlexSettings>(crate::host::account::FLEX_KEY)
                    .unwrap_or_default(),
            )
        };
        if dxfeed.enabled && dxfeed.is_ready() {
            done.insert(StepKey::DxFeed);
        }
        if flex.is_ready() {
            done.insert(StepKey::IbkrFlex);
        }
        if desktop::sample_token() {
            done.insert(StepKey::IbkrDesktop);
        }
        if reads_terminal {
            done.insert(StepKey::MetaTrader);
        }
        let contact_in_environment = fundamentals::contact_in_environment();
        if contact_in_environment {
            from_env.insert(StepKey::SecEdgar);
        }
        if contact_in_environment || contact.is_some_and(|contact| !contact.trim().is_empty()) {
            done.insert(StepKey::SecEdgar);
        }

        if configured(sync_enabled, sync, link) && sync_ready(&sync.view()) {
            done.insert(StepKey::Sync);
        }
        if link.has_phone() {
            done.insert(StepKey::PhoneLink);
        }
        Self {
            available: available(
                platform::has_icloud_sync() || platform::has_device_sync(),
                tradingview_installed,
                metatrader::found(),
                has_account,
            ),
            done,
            from_env,
        }
    }
}

pub(super) fn configured(enabled: bool, sync: &SyncHost, link: &LinkHost) -> bool {
    enabled && (!sync.is_device_sync() || link.has_shared_phone(&sync.sharing_with()))
}

fn sync_ready(sync: &SyncView) -> bool {
    sync.unavailable.is_none()
        && sync.prompt.is_none()
        && (sync.environment.as_deref() != Some(crate::sync::hub::ENVIRONMENT) || sync.joined)
}

/// The steps a computer has: the phone link only on a build that can serve it, sync only where a backend is available, the TradingView import only when
/// the TradingView app is on this computer, MetaTrader only where a terminal is running, past IBKR trades only where an IBKR account is read.
/// Everything else is on every computer.
fn available(
    icloud_sync: bool,
    tradingview_installed: bool,
    metatrader: bool,
    has_account: bool,
) -> Vec<StepKey> {
    StepKey::ORDER
        .into_iter()
        .filter(|step| match step {
            StepKey::PhoneLink => platform::has_phone_link(),
            StepKey::Sync => icloud_sync,
            StepKey::TradingView => tradingview_installed,
            StepKey::MetaTrader => metatrader,
            StepKey::IbkrFlex => has_account,
            _ => true,
        })
        .collect()
}

/// What is set up now, answered from what the app already knows: atomics, the frame's own reads and
/// the host's view. Nothing here may wait on the Keychain, the database or the network, so a key
/// saved on the page being shown turns its step green on the next frame.
///
/// A key the app has not been asked about yet counts as not saved; the look has asked, and a key
/// saved or used since is known. `sync_enabled` is the store's answer, which the caller keeps
/// until the database changes.
pub fn done_now(
    from_env: &StepSet,
    inputs: &FormInputs,
    sync_enabled: bool,
    sync: &SyncView,
    has_phone: bool,
) -> StepSet {
    let mut done = StepSet::new();
    for (step, source) in KEY_STEPS {
        let saved = api_keys::key_stamp(source).is_some_and(|stamp| stamp.configured == Some(true));
        if saved || from_env.contains(&step) {
            done.insert(step);
        }
    }
    if api_keys::ApiKeyStore::finnhub().stamp().configured == Some(true) {
        done.insert(StepKey::Finnhub);
    }
    if inputs.ibkr_desktop.token {
        done.insert(StepKey::IbkrDesktop);
    }
    if inputs.metatrader.enabled {
        done.insert(StepKey::MetaTrader);
    }
    if inputs.dxfeed.enabled && inputs.dxfeed.is_ready() {
        done.insert(StepKey::DxFeed);
    }
    if inputs.account.flex.settings.is_ready() {
        done.insert(StepKey::IbkrFlex);
    }
    if has_phone {
        done.insert(StepKey::PhoneLink);
    }
    if !inputs.sec_contact.trim().is_empty() || from_env.contains(&StepKey::SecEdgar) {
        done.insert(StepKey::SecEdgar);
    }
    // A switch that is on but waits for the person to agree to the account is not done yet.
    if sync_enabled && sync_ready(sync) {
        done.insert(StepKey::Sync);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::sync::SyncPrompt;
    use crate::store::Store;
    use std::sync::{Arc, Mutex};

    fn view(prompt: Option<SyncPrompt>) -> SyncView {
        let mut view = SyncView::initial(None);
        view.prompt = prompt;
        view
    }

    fn link(store: &SharedStore) -> LinkHost {
        LinkHost::load(store.clone(), crate::service::notify::Notify::new(|| {}))
    }

    fn inputs(sec_contact: &str) -> FormInputs {
        FormInputs {
            sec_contact: sec_contact.to_owned(),
            ..FormInputs::default()
        }
    }

    #[test]
    fn sync_is_a_step_only_where_there_is_sync_and_the_import_only_with_the_app_here() {
        let everything: Vec<StepKey> = StepKey::ORDER
            .into_iter()
            .filter(|step| *step != StepKey::PhoneLink || platform::has_phone_link())
            .collect();
        assert_eq!(available(true, true, true, true), everything);

        let no_sync = available(false, true, true, true);
        assert!(!no_sync.contains(&StepKey::Sync));
        assert!(no_sync.contains(&StepKey::TradingView));

        let no_terminal = available(true, true, false, true);
        assert!(!no_terminal.contains(&StepKey::MetaTrader));

        assert!(!available(true, true, true, false).contains(&StepKey::IbkrFlex));

        let no_app = available(true, false, true, true);
        assert!(!no_app.contains(&StepKey::TradingView));
        assert!(no_app.contains(&StepKey::Sync));

        assert_eq!(
            available(true, true, true, true).last(),
            Some(&StepKey::TradingView),
            "the import is last"
        );
    }

    #[test]
    fn what_a_build_can_know_before_the_look_has_no_import_and_nothing_set_up() {
        let provisional = Survey::provisional();
        assert!(provisional.done.is_empty());
        assert!(!provisional.available.contains(&StepKey::TradingView));
        assert!(provisional.available.contains(&StepKey::Alpaca));
        assert!(provisional.available.contains(&StepKey::Finnhub));
        assert_eq!(
            provisional.available.contains(&StepKey::Sync),
            platform::has_icloud_sync() || platform::has_device_sync()
        );
    }

    #[test]
    fn a_contact_address_sets_up_sec_whether_typed_or_from_the_environment() {
        let none = StepSet::new();
        let off = view(None);
        assert!(!done_now(&none, &inputs(""), false, &off, false).contains(&StepKey::SecEdgar));
        assert!(
            !done_now(&none, &inputs("  "), false, &off, false).contains(&StepKey::SecEdgar),
            "blanks are no address"
        );
        assert!(
            done_now(&none, &inputs("me@example.com"), false, &off, false)
                .contains(&StepKey::SecEdgar)
        );
        let env: StepSet = [StepKey::SecEdgar].into();
        assert!(done_now(&env, &inputs(""), false, &off, false).contains(&StepKey::SecEdgar));
    }

    #[test]
    fn dxfeed_is_set_up_once_it_is_on_with_all_it_needs() {
        let done = |enabled, account| {
            let mut inputs = inputs("");
            inputs.dxfeed.enabled = enabled;
            inputs.dxfeed.account = account;
            done_now(&StepSet::new(), &inputs, false, &view(None), false).contains(&StepKey::DxFeed)
        };
        assert!(!done(false, false));
        assert!(done(true, false), "the demo needs nothing");
        assert!(!done(true, true), "an account without address and token");
    }

    #[test]
    fn the_environment_alone_sets_up_a_key() {
        let env: StepSet = [StepKey::Alpaca, StepKey::Oanda].into();
        let done = done_now(&env, &inputs(""), false, &view(None), false);
        assert!(done.contains(&StepKey::Alpaca) && done.contains(&StepKey::Oanda));
        assert!(
            !done.contains(&StepKey::Tiingo),
            "not named by the environment"
        );
    }

    #[test]
    fn sync_is_set_up_once_it_is_on_and_nothing_waits_for_an_answer() {
        let none = StepSet::new();
        let done = |enabled, prompt| {
            done_now(&none, &inputs(""), enabled, &view(prompt), false).contains(&StepKey::Sync)
        };
        assert!(!done(false, None));
        assert!(done(true, None));
        assert!(
            !done(true, Some(SyncPrompt::ConfirmAccount)),
            "the account was not agreed to"
        );
        assert!(!done(false, Some(SyncPrompt::ConfirmAccount)));
        let mut paired = view(None);
        paired.environment = Some(crate::sync::hub::ENVIRONMENT.to_owned());
        assert!(
            !sync_ready(&paired),
            "setting up credentials is not approving the merge"
        );
        paired.joined = true;
        assert!(sync_ready(&paired));
        paired.unavailable = Some("This workspace cannot be opened.".into());
        assert!(!sync_ready(&paired));
    }

    /// The switch alone is not it: a phone has to have been paired.
    #[test]
    fn the_phone_link_is_set_up_once_a_phone_is_paired_and_it_is_on() {
        use crate::model::link::{LinkSettings, PHONES_KEY, Phone, SETTINGS_KEY};
        let phone = Phone {
            id: "a".to_owned(),
            name: "Pixel 9".to_owned(),
            key: "00".to_owned(),
            added_ms: 0,
            last_connected_ms: None,
        };
        for (enabled, phones, wanted) in [
            (true, vec![phone.clone()], true),
            (true, Vec::new(), false),
            (false, vec![phone], false),
        ] {
            let store: SharedStore =
                Arc::new(Mutex::new(Store::open_in_memory().expect("a store")));
            let settings = LinkSettings {
                enabled,
                ..LinkSettings::default()
            };
            lock(&store).set_setting(SETTINGS_KEY, &settings).unwrap();
            lock(&store).set_setting(PHONES_KEY, &phones).unwrap();
            assert_eq!(link(&store).has_phone(), wanted);
        }
        let done = |has_phone| {
            done_now(&StepSet::new(), &inputs(""), false, &view(None), has_phone)
                .contains(&StepKey::PhoneLink)
        };
        assert!(done(true) && !done(false));
    }

    #[test]
    fn the_import_is_never_set_up() {
        let all: StepSet = StepKey::ORDER.into_iter().collect();
        let done = done_now(&all, &inputs("me@example.com"), true, &view(None), false);
        assert!(!done.contains(&StepKey::TradingView));
    }

    #[test]
    fn a_look_reads_the_address_and_the_switch_from_the_store() {
        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().expect("a store")));
        let sync = SyncHost::new(
            store.clone(),
            None,
            None,
            std::env::temp_dir().join("degenview-host-setup-survey"),
            Arc::new(|| {}),
        );
        let link = link(&store);
        let before = Survey::look_with(&store, &sync, &link, || false);
        assert!(!before.done.contains(&StepKey::SecEdgar));
        assert!(!before.done.contains(&StepKey::Sync));
        assert!(!before.available.is_empty());

        lock(&store)
            .set_setting(fundamentals::CONTACT_KEY, &"me@example.com")
            .expect("saved");
        let after = Survey::look_with(&store, &sync, &link, || false);
        assert!(after.done.contains(&StepKey::SecEdgar));
        assert!(
            !after.from_env.contains(&StepKey::SecEdgar),
            "typed in, not from the environment"
        );
    }

    #[test]
    fn the_look_asks_whether_the_app_is_here_and_nothing_of_its_data() {
        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().expect("a store")));
        let sync = SyncHost::new(
            store.clone(),
            None,
            None,
            std::env::temp_dir().join("degenview-host-setup-survey-probe"),
            Arc::new(|| {}),
        );
        let link = link(&store);
        let asked = std::cell::Cell::new(0);
        let here = Survey::look_with(&store, &sync, &link, || {
            asked.set(asked.get() + 1);
            true
        });
        assert_eq!(asked.get(), 1, "one existence check");
        assert!(here.available.contains(&StepKey::TradingView));
        let away = Survey::look_with(&store, &sync, &link, || false);
        assert!(!away.available.contains(&StepKey::TradingView));
    }

    /// The survey runs at every launch, unasked. The only thing of TradingView's service it may
    /// name is the existence check; reading the app's data (`scan`, the cache) is for after a click.
    #[test]
    fn the_survey_names_nothing_of_the_service_but_the_existence_check() {
        let source = include_str!("survey.rs");
        let code = &source[..source.find("#[cfg(test)]").expect("tests follow")];
        let uses: Vec<&str> = code
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .filter(|line| line.contains("tradingview::"))
            .collect();
        assert_eq!(uses.len(), 1, "{uses:?}");
        assert!(uses[0].contains("tradingview::installed"), "{uses:?}");
    }
}
