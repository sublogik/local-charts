use super::*;
use crate::model::link::AddressState;
use crate::service::net::interfaces::{Category, Network};
use crate::store::Store;
use std::net::IpAddr;
use std::path::Path;

/// Private, and on no computer that runs tests: nothing here listens.
const NOWHERE: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(10, 255, 254, 253));

fn adapter(id: &str, name: &str, category: Category, is_default: bool) -> Adapter {
    Adapter {
        id: id.to_owned(),
        name: name.to_owned(),
        description: "Wi-Fi card".to_owned(),
        kind: 71,
        is_virtual: false,
        is_default,
        addresses: vec![(NOWHERE, 24)],
        network: Some(Network {
            id: format!("net-{id}"),
            name: name.to_owned(),
            category,
        }),
    }
}

/// A data folder of its own, gone with the test.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        let name = format!("lc-phone-link-{:016x}", getrandom::u64().unwrap());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir(&folder).unwrap();
        Self(folder)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn store() -> SharedStore {
    Arc::new(Mutex::new(Store::open_in_memory().unwrap()))
}

fn host_on(store: &SharedStore, dir: &Path) -> LinkHost {
    LinkHost::on(
        Arc::clone(store),
        Notify::new(|| {}),
        Ground {
            adapters: Arc::new(|| {
                Ok(vec![
                    adapter("home", "Home", Category::Private, true),
                    adapter("lab", "Lab", Category::Private, false),
                    adapter("cafe", "Cafe", Category::Public, false),
                ])
            }),
            source: Arc::new(Desktop),
            dir: Some(dir.to_owned()),
        },
    )
}

/// Runs frames with the page open until `done`.
fn until(host: &LinkHost, what: &str, done: impl Fn(&LinkPage) -> bool) -> Arc<LinkPage> {
    let begun = Instant::now();
    loop {
        host.tick();
        let page = host.page();
        if done(&page) {
            return page;
        }
        assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn phone(id: &str) -> Phone {
    Phone {
        id: id.to_owned(),
        name: format!("Phone {id}"),
        key: "00".repeat(32),
        added_ms: 1,
        last_connected_ms: None,
    }
}

fn saved(store: &SharedStore) -> LinkSettings {
    lock(store).setting(SETTINGS_KEY).unwrap_or_default()
}

/// The server got as far as its address, which this computer does not have.
fn tried(page: &LinkPage) -> bool {
    page.view
        .addresses
        .iter()
        .any(|view| matches!(view.state, AddressState::Failed(_)))
}

#[test]
fn it_is_off_until_turned_on_and_starts_with_the_home_network() {
    let (store, dir) = (store(), Folder::new());
    let host = host_on(&store, &dir.0);
    let page = until(&host, "the networks", |page| page.networks.is_some());
    assert!(!page.enabled && page.view.state == ServerState::Off);
    assert!(!dir.0.join(LINK.file_name).exists());
    let on: Vec<bool> = page.networks.iter().flatten().map(|row| row.on).collect();
    assert_eq!(on, [true, false, false]);

    host.act(LinkAction::Enable(true));
    let page = until(&host, "a start", tried);
    assert!(page.enabled && !page.view.is_listening());
    let settings = saved(&store);
    assert!(settings.enabled);
    let names: Vec<String> = settings
        .networks
        .into_iter()
        .flatten()
        .map(|network| network.name)
        .collect();
    assert_eq!(names, ["Home"]);
    assert!(dir.0.join(LINK.file_name).is_file());

    host.act(LinkAction::Enable(false));
    until(&host, "off", |page| page.view.state == ServerState::Off);
    assert!(!saved(&store).enabled);
    host.stop();
}

/// The choice made before the switch is what the switch serves.
#[test]
fn networks_can_be_chosen_first() {
    let (store, dir) = (store(), Folder::new());
    let host = host_on(&store, &dir.0);
    let page = until(&host, "the networks", |page| page.networks.is_some());
    let rows = page.networks.clone().unwrap();
    host.act(LinkAction::Network(rows[0].network.clone(), false));
    host.act(LinkAction::Network(rows[1].network.clone(), true));
    host.act(LinkAction::Enable(true));
    host.tick();
    assert_eq!(saved(&store).networks, Some(vec![rows[1].network.clone()]));
    host.stop();
}

#[test]
fn only_a_currently_paired_and_approved_phone_counts_for_workspace_setup() {
    let (store, dir) = (store(), Folder::new());
    lock(&store)
        .set_setting(PHONES_KEY, &[phone("a"), phone("b")])
        .unwrap();
    let host = host_on(&store, &dir.0);
    let approved = ["a".to_owned()];
    assert!(!host.has_shared_phone(&approved));
    until(&host, "the networks", |page| page.networks.is_some());
    host.act(LinkAction::Enable(true));
    until(&host, "phone link", |page| {
        page.enabled && page.view.phones.len() == 2
    });
    assert!(!host.has_shared_phone(&[]));
    assert!(host.has_shared_phone(&approved));
    host.act(LinkAction::Remove("a".to_owned()));
    until(&host, "one paired phone", |page| {
        page.view.phones.len() == 1
    });
    assert!(host.has_phone());
    assert!(!host.has_shared_phone(&approved));
    host.stop();
}

#[test]
fn a_phone_can_be_removed_while_the_link_is_off() {
    let (store, dir) = (store(), Folder::new());
    lock(&store)
        .set_setting(PHONES_KEY, &[phone("a"), phone("b")])
        .unwrap();
    let host = host_on(&store, &dir.0);
    assert_eq!(host.page().view.phones.len(), 2);
    host.act(LinkAction::Remove("a".to_owned()));
    host.tick();
    assert_eq!(host.page().view.phones.len(), 1);
    let left: Vec<Phone> = lock(&store).setting(PHONES_KEY).unwrap();
    assert_eq!(left, [phone("b")]);
}

/// A list that cannot be read must not become an empty one, nor let the link run without it. The user can
/// start over.
#[test]
fn an_unreadable_list_serves_nothing_until_a_new_identity() {
    let (store, dir) = (store(), Folder::new());
    lock(&store).set_setting(PHONES_KEY, &"damaged").unwrap();
    change(&store, |settings| {
        settings.enabled = true;
        settings.networks = Some(Vec::new());
    })
    .unwrap();
    let host = host_on(&store, &dir.0);
    for _ in 0..5 {
        host.tick();
    }
    let page = host.page();
    assert!(page.unreadable && page.view.state == ServerState::Off);
    assert!(
        lock(&store)
            .setting_strict::<Vec<Phone>>(PHONES_KEY)
            .is_err()
    );
    assert!(!dir.0.join(LINK.file_name).exists());

    host.act(LinkAction::NewIdentity);
    let page = until(&host, "a start", |page| page.view.state == ServerState::On);
    assert!(!page.unreadable);
    host.stop();
}

#[test]
fn a_new_identity_removes_every_phone_and_replaces_a_damaged_file() {
    let (store, dir) = (store(), Folder::new());
    lock(&store).set_setting(PHONES_KEY, &[phone("a")]).unwrap();
    change(&store, |settings| {
        settings.enabled = true;
        settings.networks = Some(Vec::new());
    })
    .unwrap();
    let file = dir.0.join(LINK.file_name);
    std::fs::write(&file, "damaged").unwrap();
    let host = host_on(&store, &dir.0);
    let page = until(&host, "the damage", |page| {
        matches!(page.view.state, ServerState::Failed(_))
    });
    assert_eq!(page.view.phones.len(), 1);
    assert_eq!(std::fs::read(&file).unwrap(), b"damaged");

    host.act(LinkAction::NewIdentity);
    let page = until(&host, "a start", |page| page.view.state == ServerState::On);
    assert!(page.view.phones.is_empty());
    assert_ne!(std::fs::read(&file).unwrap(), b"damaged");
    let left: Vec<Phone> = lock(&store).setting(PHONES_KEY).unwrap();
    assert!(left.is_empty());
    host.stop();
}

/// The page is drawn with the store locked. It must get its answer without waiting for the link.
#[test]
fn the_page_reads_while_the_store_is_held() {
    let (store, dir) = (store(), Folder::new());
    let host = host_on(&store, &dir.0);
    let held = lock(&store);
    host.act(LinkAction::AddPhone);
    assert!(!host.page().enabled);
    drop(held);
}

#[test]
fn a_code_ends_with_the_page() {
    let (store, dir) = (store(), Folder::new());
    change(&store, |settings| {
        settings.enabled = true;
        settings.networks = Some(Vec::new());
    })
    .unwrap();
    let host = host_on(&store, &dir.0);
    until(&host, "a start", |page| page.view.state == ServerState::On);
    host.act(LinkAction::AddPhone);
    let page = until(&host, "a code", |page| page.adding);
    assert!(matches!(page.view.code, CodeState::Waiting { .. }));
    // Nothing is served, so there is no code a phone could use.
    assert!(page.code.is_none());
    *lock(&host.shared.seen) = Instant::now().checked_sub(PAGE_GONE * 2);
    host.tick();
    let page = Arc::clone(&lock(&host.shared.page));
    assert!(!page.adding && page.view.code == CodeState::None);
    host.stop();
}

/// Two copies of the app on one profile: a phone removed in one must not be let in, and written back, by
/// the other.
#[test]
fn only_one_open_copy_of_the_app_has_the_link() {
    let (store, dir) = (store(), Folder::new());
    lock(&store).set_setting(PHONES_KEY, &[phone("a")]).unwrap();
    change(&store, |settings| {
        settings.enabled = true;
        settings.networks = Some(Vec::new());
    })
    .unwrap();
    let first = host_on(&store, &dir.0);
    until(&first, "a start", |page| page.view.state == ServerState::On);
    let second = host_on(&store, &dir.0);
    for action in [
        LinkAction::Remove("a".to_owned()),
        LinkAction::Enable(false),
        LinkAction::NewIdentity,
    ] {
        second.act(action);
        second.tick();
    }
    assert!(second.page().elsewhere && !first.page().elsewhere);
    let kept: Vec<Phone> = lock(&store).setting(PHONES_KEY).unwrap();
    assert_eq!(kept, [phone("a")], "the first still lets it in");
    assert!(saved(&store).enabled);
    // It takes over, with what the first left, once that one is closed.
    first.act(LinkAction::Remove("a".to_owned()));
    first.tick();
    first.stop();
    drop(first);
    let page = until(&second, "it takes over", |page| {
        page.view.state == ServerState::On
    });
    assert!(page.view.phones.is_empty());
    second.stop();
}

#[test]
fn a_phone_removed_while_the_link_ends_is_gone() {
    let (store, dir) = (store(), Folder::new());
    lock(&store)
        .set_setting(PHONES_KEY, &[phone("a"), phone("b")])
        .unwrap();
    change(&store, |settings| {
        settings.enabled = true;
        settings.networks = Some(Vec::new());
    })
    .unwrap();
    let host = host_on(&store, &dir.0);
    until(&host, "a start", |page| page.view.state == ServerState::On);
    host.act(LinkAction::Enable(false));
    host.act(LinkAction::Remove("a".to_owned()));
    host.tick();
    let left: Vec<Phone> = lock(&store).setting(PHONES_KEY).unwrap();
    assert_eq!(left, [phone("b")]);
    assert_eq!(host.page().view.phones.len(), 1);
}

/// The old certificate may be in somebody else's hands: once a new one was asked for it is never served
/// again, whether the link is off, the file cannot be replaced or the app closes meanwhile.
#[test]
fn a_new_identity_is_made_whatever_comes_between() {
    let (store, dir) = (store(), Folder::new());
    let old = tls_identity::load_or_create(&LINK, &dir.0, LINK_SUBJECT)
        .unwrap()
        .digest();
    let now =
        || tls_identity::load_or_create(&LINK, &dir.0, LINK_SUBJECT).map(|held| held.digest());
    lock(&store).set_setting(PHONES_KEY, &[phone("a")]).unwrap();
    change(&store, |settings| settings.networks = Some(Vec::new())).unwrap();

    // Another process has the file, for longer than this waits.
    let busy = std::fs::File::create(dir.0.join(LINK.lock_file_name)).unwrap();
    busy.lock().unwrap();
    let host = host_on(&store, &dir.0);
    host.act(LinkAction::NewIdentity);
    let page = until(&host, "it is said", |page| page.problem.is_some());
    assert!(page.view.phones.is_empty());
    host.stop();
    drop(host);
    drop(busy);
    // The app starts again, and the link is off.
    let host = host_on(&store, &dir.0);
    until(&host, "a new certificate", |_| {
        now().is_ok_and(|digest| digest != old)
    });
    let new = now();
    for _ in 0..20 {
        host.tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(now(), new, "made once");
}
