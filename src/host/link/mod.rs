//! Owns the phone link (`crate::link`) while the app runs: its settings, the paired phones and the life
//! of its server.
//!
//! The page is drawn while the store is locked, and the server saves phones into that store under a lock
//! of its own. So the page never asks the server anything: it reads the last [`LinkPage`] and leaves
//! [`LinkAction`]s, and [`LinkHost::tick`] does the work once a frame with no lock held.
//!
//! The app can be open twice on one profile. Only the copy that holds the [`claim`] serves the phones and
//! changes them; the other says so and takes over when it can.

mod claim;

use crate::i18n::tr;
use crate::link::{Desktop, Keep, LinkServer, Setup, Source, choices, places};
use crate::model::link::{
    Blocked, CodeState, LinkSettings, LinkView, NetworkChoice, PHONES_KEY, Phone, PhoneView,
    PickedNetwork, Route, SETTINGS_KEY, ServerState, TAILSCALE_NETWORK,
};
use crate::service::net::interfaces::{self, Adapter};
use crate::service::notify::Notify;
use crate::service::tls_identity::{self, LINK, LINK_SUBJECT};
use crate::service::work_queue::{self, Pending};
use crate::store::SharedStore;
use claim::Claim;
use local_charts_market_core::lock::lock;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// How often the networks are read again while the page is open.
const LOOK: Duration = Duration::from_secs(5);
/// Without a frame for this long the page is closed, and a pairing code nobody can see ends.
const PAGE_GONE: Duration = Duration::from_secs(3);
/// How often what could not be done is tried again: taking the link over, saving the phones.
const AGAIN: Duration = Duration::from_secs(2);

/// What the page asks for.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkAction {
    Enable(bool),
    /// Serves a network, or stops serving it.
    Network(PickedNetwork, bool),
    AnotherPort,
    /// Shows a new pairing code.
    AddPhone,
    /// The phone that shows this number is the user's.
    Allow(String),
    /// The phone that waits is not.
    Deny,
    /// The pairing sheet is closed.
    EndCode,
    Remove(String),
    /// A new certificate. Every phone is removed.
    NewIdentity,
}

/// A network on the page: one the computer is on, or one that was picked and is not here now.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetworkRow {
    pub network: PickedNetwork,
    pub route: Route,
    pub on: bool,
    pub here: bool,
    pub blocked: Option<Blocked>,
}

/// What the page draws.
#[derive(Clone, Default, PartialEq)]
pub struct LinkPage {
    pub enabled: bool,
    /// `None` until the networks were read once.
    pub networks: Option<Vec<NetworkRow>>,
    pub view: LinkView,
    /// The pairing sheet is open.
    pub adding: bool,
    pub code: Option<Arc<Zeroizing<String>>>,
    pub problem: Option<String>,
    /// The saved phones cannot be read. Nothing is served until the user makes a new identity.
    pub unreadable: bool,
    /// Another open copy of the app has the link. Nothing can be changed here.
    pub elsewhere: bool,
}

type Adapters = Arc<dyn Fn() -> Result<Vec<Adapter>, String> + Send + Sync>;

/// What the link stands on; tests replace it.
struct Ground {
    adapters: Adapters,
    source: Arc<dyn Source>,
    dir: Option<PathBuf>,
}

struct Shared {
    workspace: std::sync::OnceLock<Arc<dyn crate::link::Workspace>>,
    store: SharedStore,
    ground: Ground,
    redraw: Notify,
    work: Mutex<Work>,
    asked: Mutex<Vec<LinkAction>>,
    page: Mutex<Arc<LinkPage>>,
    seen: Mutex<Option<Instant>>,
}

#[derive(Default)]
struct Work {
    /// Held while the link is on, or its page is open.
    claim: Option<Claim>,
    /// Another copy has it.
    elsewhere: bool,
    /// When it was last tried to be had.
    tried: Option<Instant>,
    settings: LinkSettings,
    /// The phones, while no server has them.
    phones: Vec<Phone>,
    /// What the phones are now could not be saved, when and why. They are as the user wants them here.
    unsaved: Option<(Instant, String)>,
    unreadable: bool,
    networks: Option<Vec<NetworkChoice>>,
    looking: Option<Pending<Result<Vec<Adapter>, String>>>,
    looked: Option<Instant>,
    /// The networks could not be read.
    blind: Option<String>,
    server: Option<LinkServer>,
    /// Tells the server when Windows says that the networks changed.
    watch: Option<interfaces::Watch>,
    /// [`StoreKeep::over`] of the server that runs.
    over: Arc<AtomicBool>,
    /// Told to end. The next one waits for it, so the port and the phones are free.
    leaving: Option<LinkServer>,
    /// A new certificate is being made.
    renewing: Option<Pending<Result<(), String>>>,
    /// The server could not start, or the certificate not be made. Tried again when the user changes
    /// something.
    failed: Option<String>,
    adding: bool,
    problem: Option<String>,
}

#[derive(Clone)]
pub struct LinkHost {
    shared: Arc<Shared>,
}

fn save(store: &SharedStore, phones: &[Phone]) -> Result<(), String> {
    lock(store)
        .set_setting(PHONES_KEY, &phones)
        .map_err(|error| error.to_string())
}

/// The store as one server may use it.
struct StoreKeep {
    store: SharedStore,
    /// That server has been told to end, and the phones are the host's again. Read with the store locked,
    /// so what a server still saves is before what the host saves next.
    over: Arc<AtomicBool>,
}

impl Keep for StoreKeep {
    fn save_phones(&self, phones: &[Phone]) -> Result<(), String> {
        let store = lock(&self.store);
        if self.over.load(Ordering::Acquire) {
            return Ok(());
        }
        store
            .set_setting(PHONES_KEY, &phones)
            .map_err(|error| error.to_string())
    }

    fn save_port(&self, port: u16) -> Result<(), String> {
        change(&self.store, |settings| settings.port = Some(port)).map(|_| ())
    }
}

/// Changes the saved settings. They are read again under the lock: the server saves its port there too.
fn change(
    store: &SharedStore,
    edit: impl FnOnce(&mut LinkSettings),
) -> Result<LinkSettings, String> {
    let store = lock(store);
    let mut settings: LinkSettings = store.setting(SETTINGS_KEY).unwrap_or_default();
    edit(&mut settings);
    store
        .set_setting(SETTINGS_KEY, &settings)
        .map_err(|error| error.to_string())?;
    Ok(settings)
}

impl LinkHost {
    /// Reads what was saved. The first [`Self::tick`] starts the link when it is on.
    pub fn load(store: SharedStore, redraw: Notify) -> Self {
        Self::on(
            store,
            redraw,
            Ground {
                adapters: Arc::new(interfaces::scan),
                source: Arc::new(Desktop),
                dir: crate::paths::data_dir(),
            },
        )
    }

    fn on(store: SharedStore, redraw: Notify, ground: Ground) -> Self {
        let settings = lock(&store).setting(SETTINGS_KEY).unwrap_or_default();
        let mut work = Work {
            settings,
            ..Work::default()
        };
        work.read_phones(&store);
        let host = Self {
            shared: Arc::new(Shared {
                workspace: std::sync::OnceLock::new(),
                store,
                ground,
                redraw,
                work: Mutex::new(work),
                asked: Mutex::default(),
                page: Mutex::default(),
                seen: Mutex::default(),
            }),
        };
        host.publish(&lock(&host.shared.work));
        host
    }

    /// Called during application construction, before the first server starts.
    pub(crate) fn attach_workspace(&self, service: Arc<dyn crate::link::Workspace>) {
        let _ = self.shared.workspace.set(service);
    }

    /// What to draw now. Calling it says the page is on screen.
    pub fn page(&self) -> Arc<LinkPage> {
        let opened = lock(&self.shared.seen).replace(Instant::now()).is_none();
        if opened {
            self.shared.redraw.notify();
        }
        Arc::clone(&lock(&self.shared.page))
    }

    /// Whether the link is on and has a phone, from what is known already.
    pub fn has_phone(&self) -> bool {
        let page = lock(&self.shared.page);
        page.enabled && !page.view.phones.is_empty()
    }

    /// A removed phone may still have an entry in the workspace roster until
    /// the next mount. Check the current chart pairing without starting discovery.
    pub(crate) fn has_shared_phone(&self, approved: &[String]) -> bool {
        let page = lock(&self.shared.page);
        page.enabled
            && !page.elsewhere
            && !page.unreadable
            && page
                .view
                .phones
                .iter()
                .any(|phone| approved.contains(&phone.id))
    }

    pub fn act(&self, action: LinkAction) {
        lock(&self.shared.asked).push(action);
        self.shared.redraw.notify();
    }

    /// Does what was asked and follows the server. Runs once a frame, with the store not locked. Returns
    /// when it wants to run again though nothing else draws a frame.
    pub fn tick(&self) -> Option<Duration> {
        let mut work = lock(&self.shared.work);
        let asked = std::mem::take(&mut *lock(&self.shared.asked));
        let watched = {
            let mut seen = lock(&self.shared.seen);
            if seen.is_some_and(|at| at.elapsed() > PAGE_GONE) {
                *seen = None;
            }
            seen.is_some()
        };
        self.claim(&mut work, watched || !asked.is_empty());
        for action in asked {
            if work.claim.is_some() {
                self.apply(&mut work, action);
            }
        }
        if !watched && work.adding {
            self.apply(&mut work, LinkAction::EndCode);
        }
        self.look(&mut work, watched);
        if work.leaving.as_ref().is_some_and(LinkServer::has_ended) {
            work.leaving = None;
        }
        self.save_again(&mut work);
        self.start(&mut work);
        if self.publish(&work) {
            self.shared.redraw.notify();
        }
        let waits = work.elsewhere
            || work.leaving.is_some()
            || work.renewing.is_some()
            || work.unsaved.is_some()
            || work.adding;
        waits.then_some(AGAIN)
    }

    /// Takes the link for this copy while it has something to do with it, and lets it go after.
    fn claim(&self, work: &mut Work, asked: bool) {
        let needed = asked
            || work.settings.enabled
            || work.settings.renew
            || work.server.is_some()
            || work.leaving.is_some()
            || work.renewing.is_some()
            || work.unsaved.is_some();
        if !needed {
            work.claim = None;
            work.elsewhere = false;
            work.tried = None;
            return;
        }
        if work.claim.is_some() || work.tried.is_some_and(|at| at.elapsed() < AGAIN) {
            return;
        }
        work.tried = Some(Instant::now());
        match Claim::take(self.shared.ground.dir.as_deref()) {
            Ok(claim) => {
                work.elsewhere = claim.is_none();
                work.claim = claim;
                // As the copy that had it left them, or has them now.
                work.settings = lock(&self.shared.store)
                    .setting(SETTINGS_KEY)
                    .unwrap_or_default();
                work.read_phones(&self.shared.store);
            }
            Err(error) => work.problem = Some(error),
        }
    }

    /// Saves the phones as they are now, after that failed.
    fn save_again(&self, work: &mut Work) {
        if work
            .unsaved
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() < AGAIN)
        {
            return;
        }
        let saved = match &work.server {
            Some(server) => server.save(),
            None => save(&self.shared.store, &work.phones),
        };
        work.note_saved(saved);
    }

    /// Tells the phones and ends the link, for the app's exit.
    pub fn stop(&self) {
        let mut work = lock(&self.shared.work);
        work.watch = None;
        if let Some(server) = work.server.take() {
            server.stop();
            work.phones = server.paired();
        }
        // The last chance for a removal that could not be saved.
        if work.unsaved.is_some() {
            let saved = save(&self.shared.store, &work.phones);
            work.note_saved(saved);
        }
        // Only now may another copy have it.
        work.claim = None;
    }

    fn apply(&self, work: &mut Work, action: LinkAction) {
        let store = &self.shared.store;
        work.problem = None;
        work.failed = None;
        let done = match action {
            LinkAction::Enable(false) => {
                change(store, |settings| settings.enabled = false).map(|settings| {
                    work.settings = settings;
                    work.leave();
                })
            }
            LinkAction::Enable(true) => {
                let Some(picked) = work.picked() else { return };
                change(store, |settings| {
                    settings.enabled = true;
                    settings.networks = Some(picked);
                })
                .map(|settings| work.settings = settings)
            }
            LinkAction::Network(network, on) => {
                let Some(mut picked) = work.picked() else {
                    return;
                };
                picked.retain(|held| held.id != network.id);
                if on {
                    picked.push(network);
                }
                change(store, |settings| settings.networks = Some(picked.clone())).map(|settings| {
                    work.settings = settings;
                    if let Some(server) = &work.server {
                        server.set_networks(picked);
                    }
                })
            }
            LinkAction::AnotherPort => {
                if let Some(server) = &work.server {
                    server.use_another_port();
                }
                Ok(())
            }
            LinkAction::AddPhone => match &work.server {
                Some(server) => server.start_code().map(|()| work.adding = true),
                None => Ok(()),
            },
            LinkAction::Allow(number) => {
                if let Some(server) = &work.server {
                    server.allow(&number);
                }
                Ok(())
            }
            LinkAction::Deny => {
                if let Some(server) = &work.server {
                    server.deny();
                }
                Ok(())
            }
            LinkAction::EndCode => {
                work.adding = false;
                if let Some(server) = &work.server {
                    server.end_code();
                }
                Ok(())
            }
            LinkAction::Remove(id) => {
                let saved = match &work.server {
                    Some(server) => server.remove(&id),
                    None if work.unreadable => Ok(()),
                    None => {
                        work.phones.retain(|phone| phone.id != id);
                        save(store, &work.phones)
                    }
                };
                // It is out either way; what is left is to have that outlast the app.
                work.note_saved(saved);
                Ok(())
            }
            LinkAction::NewIdentity => {
                change(store, |settings| settings.renew = true).map(|settings| {
                    work.settings = settings;
                    work.leave();
                })
            }
        };
        if let Err(error) = done {
            work.problem = Some(tr!("Could not save: {error}", error = error));
        }
    }

    /// Reads the computer's networks while somebody is looking at them.
    fn look(&self, work: &mut Work, watched: bool) {
        let answer = work
            .looking
            .as_mut()
            .and_then(|looking| looking.poll_or(|| Err(String::new())));
        if let Some(answer) = answer {
            work.looking = None;
            match answer {
                Ok(adapters) => {
                    work.networks = Some(choices(&adapters));
                    work.blind = None;
                }
                Err(error) => work.blind = Some(error),
            }
        }
        let due = work.looked.is_none_or(|at| at.elapsed() >= LOOK);
        if watched && due && work.looking.is_none() {
            work.looked = Some(Instant::now());
            let adapters = Arc::clone(&self.shared.ground.adapters);
            work.looking = Some(work_queue::start(
                Some(self.shared.redraw.clone()),
                move || adapters(),
            ));
        }
    }

    fn start(&self, work: &mut Work) {
        if work.leaving.is_some() || work.claim.is_none() {
            return;
        }
        let store = &self.shared.store;
        if work.settings.renew {
            return self.renew(work);
        }
        if !work.settings.enabled
            || work.unreadable
            || work.server.is_some()
            || work.failed.is_some()
        {
            return;
        }
        let Some(dir) = self.shared.ground.dir.clone() else {
            work.failed = Some(tr!("Local Charts has no data folder.").to_owned());
            return;
        };
        let adapters = Arc::clone(&self.shared.ground.adapters);
        // The port may have been picked by the server before this one.
        let port = lock(store)
            .setting::<LinkSettings>(SETTINGS_KEY)
            .and_then(|settings| settings.port);
        let setup = Setup {
            phones: work.phones.clone(),
            networks: work.settings.networks.clone().unwrap_or_default(),
            port,
            keep: Arc::new(StoreKeep {
                store: Arc::clone(store),
                over: Arc::clone(&work.over),
            }),
            identity: Box::new(move || tls_identity::load_or_create(&LINK, &dir, LINK_SUBJECT)),
            scan: Arc::new(move |picked| Ok(places(&adapters()?, picked))),
            source: Arc::clone(&self.shared.ground.source),
            redraw: self.shared.redraw.clone(),
        };
        match LinkServer::start(setup) {
            Ok(server) => {
                // A failed approval reconciliation keeps this server chart-only.
                if let Some(workspace) = self.shared.workspace.get() {
                    let _ = server.install_workspace(workspace.clone());
                }
                // Without it the networks are still looked at every few seconds.
                work.watch = interfaces::watch(server.look_now()).ok();
                work.server = Some(server);
            }
            Err(error) => work.failed = Some(error),
        }
    }

    /// Removes the phones and makes a new certificate, whether the link is on or off. That it was asked for
    /// is saved until it is done, so the old one is not served again whatever comes between.
    fn renew(&self, work: &mut Work) {
        let store = &self.shared.store;
        if let Some(renewing) = &mut work.renewing {
            let lost = || Err(tr!("The certificate could not be made.").to_owned());
            let Some(made) = renewing.poll_or(lost) else {
                return;
            };
            work.renewing = None;
            let done = made.and_then(|()| change(store, |settings| settings.renew = false));
            match done {
                Ok(settings) => work.settings = settings,
                Err(error) => work.failed = Some(error),
            }
            return;
        }
        if work.failed.is_some() {
            return;
        }
        let Some(dir) = self.shared.ground.dir.clone() else {
            work.failed = Some(tr!("Local Charts has no data folder.").to_owned());
            return;
        };
        // The server that ran writes nothing any more, so this is the last word.
        if let Err(error) = save(store, &[]) {
            work.failed = Some(tr!("Could not save: {error}", error = error));
            return;
        }
        work.unsaved = None;
        work.read_phones(store);
        work.renewing = Some(work_queue::start(
            Some(self.shared.redraw.clone()),
            move || tls_identity::replace(&LINK, &dir, LINK_SUBJECT).map(|_| ()),
        ));
    }

    /// Hands the page what is so now. Whether that differs from before.
    fn publish(&self, work: &Work) -> bool {
        let next = work.page();
        let mut page = lock(&self.shared.page);
        let changed = **page != next;
        if changed {
            *page = Arc::new(next);
        }
        changed
    }
}

impl Work {
    fn read_phones(&mut self, store: &SharedStore) {
        match lock(store).setting_strict::<Vec<Phone>>(PHONES_KEY) {
            Ok(phones) => {
                self.phones = phones.unwrap_or_default();
                self.unreadable = false;
            }
            Err(_) => {
                self.phones = Vec::new();
                self.unreadable = true;
            }
        }
    }

    fn leave(&mut self) {
        self.adding = false;
        self.watch = None;
        if let Some(server) = self.server.take() {
            server.leave();
            std::mem::take(&mut self.over).store(true, Ordering::Release);
            self.phones = server.paired();
            self.leaving = Some(server);
        }
    }

    fn note_saved(&mut self, saved: Result<(), String>) {
        self.unsaved = saved.err().map(|error| (Instant::now(), error));
    }

    /// What the page says is wrong.
    fn trouble(&self) -> Option<String> {
        if let Some((_, error)) = &self.unsaved {
            return Some(tr!(
                "The phone is refused, but this could not be saved: {error}. Keep Local Charts open while it tries again.",
                error = error
            ));
        }
        // With the link on, the state says this.
        let failed = self.failed.as_ref().filter(|_| !self.settings.enabled);
        let problem = self.problem.as_ref().or(failed);
        problem.or(self.blind.as_ref()).cloned()
    }

    /// The user's networks, or the suggested ones before they chose. `None` until the networks are known.
    fn picked(&self) -> Option<Vec<PickedNetwork>> {
        if let Some(picked) = &self.settings.networks {
            return Some(picked.clone());
        }
        let networks = self.networks.as_ref()?;
        Some(
            networks
                .iter()
                .filter(|choice| choice.suggested)
                .map(NetworkChoice::picked)
                .collect(),
        )
    }

    fn rows(&self) -> Option<Vec<NetworkRow>> {
        let here = self.networks.as_ref()?;
        let picked = self.picked().unwrap_or_default();
        let mut rows: Vec<NetworkRow> = here
            .iter()
            .map(|choice| NetworkRow {
                network: choice.picked(),
                route: choice.route,
                on: picked.iter().any(|held| held.id == choice.id),
                here: true,
                blocked: choice.blocked,
            })
            .collect();
        for held in picked {
            if !rows.iter().any(|row| row.network.id == held.id) {
                let route = if held.id == TAILSCALE_NETWORK {
                    Route::Tailscale
                } else {
                    Route::Lan
                };
                rows.push(NetworkRow {
                    network: held,
                    route,
                    on: true,
                    here: false,
                    blocked: None,
                });
            }
        }
        Some(rows)
    }

    fn page(&self) -> LinkPage {
        let mut view = match &self.server {
            Some(server) => server.view(),
            None => LinkView {
                phones: self
                    .phones
                    .iter()
                    .map(|phone| PhoneView {
                        id: phone.id.clone(),
                        name: phone.name.clone(),
                        last_connected_ms: phone.last_connected_ms,
                        connected: false,
                    })
                    .collect(),
                ..LinkView::default()
            },
        };
        if let Some(error) = &self.failed {
            view.state = ServerState::Failed(error.clone());
        } else if self.server.is_none() && self.settings.enabled && !self.unreadable {
            view.state = ServerState::Starting;
        }
        let code = match (&self.server, &view.code) {
            (Some(server), CodeState::Waiting { .. }) if self.adding => server.code().map(Arc::new),
            _ => None,
        };
        LinkPage {
            enabled: self.settings.enabled,
            networks: self.rows(),
            view,
            adding: self.adding,
            code,
            problem: self.trouble(),
            unreadable: self.unreadable,
            elsewhere: self.elsewhere,
        }
    }
}

#[cfg(test)]
mod tests;
