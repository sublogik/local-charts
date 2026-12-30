//! Settings and Setup Assistant share the same pairing form. The form lives in
//! this viewport only. Secrets are cleared after use and never persisted by egui.

mod controls;

use super::{card, phase_label, section, small, status_message};
use crate::host::sync::{SyncAction, SyncHost, SyncPrompt, SyncView};
use crate::i18n::tr;
use crate::service::{
    system::file_dialog,
    work_queue::{self, Pending},
};
use crate::sync::engine::{
    core::Phase,
    initial::{Counts, JoinMode},
};
use crate::sync::record::policy::Category;
use crate::sync::transport::{
    ErrorKind,
    portable::{Destination, Fault, Key, Location},
};
use crate::ui::{
    icons::Icon,
    kit::{
        self,
        dialog::{self, Dialog},
        time_text::relative_time,
    },
    theme,
};
use eframe::egui;
use std::sync::{Arc, Mutex};
use zeroize::Zeroizing;

#[derive(Default)]
struct Form {
    join: bool,
    location: Location,
    address: String,
    code: Zeroizing<String>,
    token: Zeroizing<String>,
    picker: Option<Pending<Result<Option<std::path::PathBuf>, String>>>,
    copying: Option<Pending<Result<Copying, Fault>>>,
    fault: Option<Fault>,
    copy_refused: bool,
    copied: Option<std::time::Instant>,
    confirm: bool,
}

/// What became of the pairing code after it was read for copying.
enum Copying {
    #[cfg(windows)]
    Done,
    #[cfg(windows)]
    Refused,
    /// The window's own clipboard takes it, where there is no history to keep it out of.
    #[cfg(not(windows))]
    Give(Zeroizing<String>),
}

fn copy_code(code: Zeroizing<String>) -> Copying {
    #[cfg(windows)]
    if crate::service::system::clipboard::copy_secret(&code) {
        Copying::Done
    } else {
        Copying::Refused
    }
    #[cfg(not(windows))]
    Copying::Give(code)
}

fn label(place: Location) -> &'static str {
    match place {
        Location::OneDrive => "OneDrive",
        Location::GoogleDrive => "Google Drive",
        Location::Folder => tr!("Synced folder"),
        Location::PrivateCloud => "Cloudflare Workers",
        Location::Server => tr!("Own server"),
    }
}

fn failure(issue: Fault) -> &'static str {
    match issue {
        Fault::Code => tr!("Check the pairing code. Copy the full code from the other device."),
        Fault::Secret => tr!("Unlock your system credential store and try again."),
        Fault::Invalid | Fault::Newer => tr!(
            "A sync file could not be read. Check both app versions and let the folder finish syncing."
        ),
        Fault::Occupied => tr!(
            "This storage holds a different workspace. Choose Join existing and use its pairing code, or choose other storage."
        ),
        Fault::Full => tr!("Sync storage is full. Local changes are still saved here."),
        Fault::Address => tr!("Enter the HTTPS server address without a path or sign-in details."),
        Fault::Permission => tr!("Check folder access or the server token."),
        Fault::Incomplete | Fault::Unpaired => tr!(
            "No complete workspace here yet. Check the location and wait for the files to sync."
        ),
        Fault::Network | Fault::RateLimited => {
            tr!("The server is unavailable. Check the connection and try again.")
        }
        Fault::Random | Fault::Unavailable | Fault::Stopped => {
            tr!("Cannot open sync storage. Check that it is available on this device.")
        }
    }
}

pub(super) fn page(ui: &mut egui::Ui, host: &SyncHost, view: &SyncView, now: i64) {
    let id = ui.make_persistent_id(("device-sync", ui.ctx().viewport_id()));
    let state = ui.data_mut(|data| data.get_temp_mut_or_default::<Arc<Mutex<Form>>>(id).clone());
    let mut form = state.lock().unwrap_or_else(|e| e.into_inner());
    let (busy, problem) = host.device_job();
    if view.unavailable.is_some() {
        status_message(
            ui,
            tr!("This database is linked to another sync service."),
            true,
        );
        return;
    }
    if let Some(dest) = host.destination() {
        form.code = Zeroizing::default();
        form.token = Zeroizing::default();
        connected(ui, host, view, now, &dest, &mut form, busy);
    } else {
        configure(ui, host, &mut form, busy);
    }
    if let Some(issue) = form.fault.or(problem) {
        ui.add_space(6.0);
        status_message(ui, failure(issue), true);
    }
}

const PLACES: [Location; 5] = [
    Location::OneDrive,
    Location::GoogleDrive,
    Location::Folder,
    Location::PrivateCloud,
    Location::Server,
];

fn configure(ui: &mut egui::Ui, host: &SyncHost, form: &mut Form, busy: bool) {
    if let Some(answer) = form
        .picker
        .as_mut()
        .and_then(|p| p.poll_or(|| Err(String::new())))
    {
        form.picker = None;
        match answer {
            Ok(Some(path)) => {
                form.address = path.to_string_lossy().into_owned();
                form.fault = None;
            }
            Ok(None) => {}
            Err(_) => form.fault = Some(Fault::Unavailable),
        }
    }
    let locked = busy || form.picker.is_some();
    ui.add_enabled_ui(!locked, |ui| {
        section(ui, tr!("Pair devices"), None, |ui| {
            card(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                let before = form.join;
                kit::segmented_filling(ui,ui.make_persistent_id("device-mode"),
                    &[(false,tr!("Set up here")),(true,tr!("Join existing"))], &mut form.join,ui.available_width());
                if before != form.join {
                    form.code = Zeroizing::default();
                    form.fault = None;
                }
                let labels = PLACES.map(|location| label(location).to_string());
                let current = PLACES.iter().position(|loc| *loc == form.location).unwrap_or(0);
                super::row(ui,tr!("Storage"),|ui| {
                    if let Some(i) = kit::menu_picker_fitted(ui,0.,&labels,current,true)
                        && PLACES[i] != form.location {
                        form.location = PLACES[i];
                        form.address.clear();
                        form.token = Zeroizing::default();
                        form.fault = None;
                    }
                });
                if form.location.remote() {
                    small(ui, tr!("Use a private Local Charts sync server you control. Hosting is separate."));
                    ui.scope(|ui| {
                        kit::field(ui,("sync-origin",ui.scope_id()),tr!("Server address"),None,
                            "https://", &mut form.address,false);
                    });
                    ui.scope(|ui| {
                        kit::field(ui,("sync-token",ui.scope_id()),tr!("Server token"),None,
                            "", &mut form.token,true);
                    });
                } else {
                    small(ui,tr!("Choose the same mirrored folder on each device. Keep its files available offline."));
                    if !form.address.is_empty() {
                        ui.add(egui::Label::new(kit::text(&form.address,kit::size::BODY,kit::MEDIUM,theme::text_primary())).wrap());
                    }
                    let title = tr!("Choose folder");
                    if kit::push_button(ui,Some(Icon::Folder),title,true).clicked(){
                        form.picker = Some(work_queue::SNAPSHOTS.start(Some(ui.ctx().into()),move || file_dialog::choose_folder(title)));
                    }
                }
                if form.join {
                    ui.scope(|ui| {
                        kit::field(ui,("sync-pairing",ui.scope_id()),tr!("Pairing code"),
                            Some(tr!("On the first device, open Device sync and copy the pairing code.")),"LC1-", &mut form.code,true);
                    });
                }
                kit::divider(ui);
                let ready = !form.address.trim().is_empty() && (!form.join || !form.code.trim().is_empty())
                    && (!form.location.remote() || !form.token.trim().is_empty());
                let action = if busy {tr!("Checking storage…")} else if form.join {tr!("Check workspace")} else {tr!("Create workspace")};
                if controls::actions(ui, action, None, ready && !locked, busy).0 {
                    let code = if form.join { std::mem::take(&mut form.code) } else {
                        match Key::generate() {
                            Ok(key) => key.code(),
                            Err(issue) => { form.fault = Some(issue); return; }
                        }
                    };
                    form.fault = None;
                    host.pair(form.location,form.address.trim().to_owned(),code,std::mem::take(&mut form.token),!form.join);
                }
            });
        });
    });
    section(
        ui,
        tr!("What syncs"),
        Some(tr!(
            "Watchlists, saved layouts, drawings and templates are encrypted before upload. Layouts may include indicator code and images."
        )),
        |ui| {
            small(
                ui,
                tr!(
                    "Broker connections, API keys, trading accounts and the script library stay on each device."
                ),
            );
        },
    );
}

fn selected(view: &SyncView, kind: Category) -> bool {
    view.categories.iter().any(|(c, on)| *c == kind && *on)
}

fn scope_counts(view: &SyncView, counts: Counts) -> Counts {
    Counts {
        watchlists: if selected(view, Category::Watchlists) {
            counts.watchlists
        } else {
            0
        },
        layouts: if selected(view, Category::Layouts) {
            counts.layouts
        } else {
            0
        },
        templates: if selected(view, Category::Templates) {
            counts.templates
        } else {
            0
        },
        ..Counts::default()
    }
}

fn pairing_detail(ui: &mut egui::Ui, dest: &Destination) {
    let provider = label(dest.location);
    let address = if dest.address.starts_with(provider) {
        dest.address.clone()
    } else {
        format!("{provider}  ·  {}", dest.address)
    };
    controls::detail(
        ui,
        if dest.location.remote() {
            Icon::Storage
        } else {
            Icon::Folder
        },
        &address,
    );
}

fn review(ui: &mut egui::Ui, host: &SyncHost, view: &SyncView, dest: &Destination, busy: bool) {
    let Some(SyncPrompt::Join(summary)) = &view.prompt else {
        return;
    };
    let local = scope_counts(view, summary.local);
    let cloud = scope_counts(view, summary.cloud);
    let first = cloud.total() == 0;
    section(ui, tr!("Review before syncing"), None, |ui| {
        pairing_detail(ui, dest);
        ui.add_space(14.);
        card(ui, |ui| {
            controls::categories(ui, host, view, Some([local, cloud]));
        });
        ui.add_space(14.);
        let ready = crate::sync::transport::portable::CATEGORIES
            .iter()
            .any(|&c| selected(view, c));
        if !ready {
            controls::detail(ui, Icon::List, tr!("Nothing selected"));
        } else if first {
            controls::detail(
                ui,
                Icon::Cycle,
                tr!("Start with the selected data from this device."),
            );
        } else {
            controls::detail(
                ui,
                Icon::Shield,
                tr!("A backup is saved on this device before the selected data is combined."),
            );
        }
        ui.add_space(16.);
        let accept = if first {
            tr!("Start syncing")
        } else {
            tr!("Merge and sync")
        };
        let (approve, cancel) = controls::actions(ui, accept, Some(tr!("Cancel")), ready, busy);
        if approve {
            host.act(SyncAction::ChooseJoin(JoinMode::Merge));
        } else if cancel {
            host.act(SyncAction::Disable);
        }
    });
}

/// Why a paired device is not syncing, when there is more to say than that it waits for the
/// network.
fn reason(phase: Phase, last_error: Option<&str>) -> Option<Fault> {
    let fault = last_error.and_then(Fault::of_message);
    match phase {
        Phase::Error(kind) => Some(fault.unwrap_or(match kind {
            ErrorKind::Permission => Fault::Permission,
            ErrorKind::Quota => Fault::Full,
            ErrorKind::Storage => Fault::Unavailable,
            _ => Fault::Network,
        })),
        Phase::WaitingForNetwork => {
            fault.filter(|fault| matches!(fault, Fault::Incomplete | Fault::Unavailable))
        }
        _ => None,
    }
}

/// From how full on the user is told, while there is time to start a new workspace.
const NEARLY_FULL: u8 = 80;

fn status(phase: Phase, reason: Option<Fault>) -> (String, kit::Tone) {
    match phase {
        Phase::WaitingForNetwork if reason.is_some() => {
            (tr!("Waiting for storage").into(), kit::Tone::Warning)
        }
        Phase::CheckingAccount => (tr!("Checking storage…").into(), kit::Tone::Neutral),
        Phase::WaitingForAccount | Phase::Paused(_) => {
            (tr!("Check pairing").into(), kit::Tone::Warning)
        }
        Phase::Error(_) => (tr!("Sync interrupted").into(), kit::Tone::Bad),
        _ => phase_label(phase),
    }
}

fn connected(
    ui: &mut egui::Ui,
    host: &SyncHost,
    view: &SyncView,
    now: i64,
    dest: &Destination,
    form: &mut Form,
    busy: bool,
) {
    if let Some(result) = form
        .copying
        .as_mut()
        .and_then(|p| p.poll_or(|| Err(Fault::Secret)))
    {
        form.copying = None;
        match result {
            #[cfg(windows)]
            Ok(Copying::Refused) => form.copy_refused = true,
            Ok(_copy) => {
                #[cfg(not(windows))]
                {
                    let Copying::Give(code) = _copy;
                    ui.ctx().copy_text(code.as_str().to_owned());
                }
                form.copied = Some(std::time::Instant::now());
                form.fault = None;
            }
            Err(error) => form.fault = Some(error),
        }
    }
    if form
        .copied
        .is_some_and(|stamp| stamp.elapsed().as_secs() >= 4)
    {
        form.copied = None;
    }
    let reason = reason(view.phase, view.last_error.as_deref());
    let reviewing = view.enabled && matches!(view.prompt, Some(SyncPrompt::Join(_)));
    let warning = |ui: &mut egui::Ui| {
        if let Some(reason) = reason {
            status_message(ui, failure(reason), true);
        } else if let Some(percent) = view.storage_percent.filter(|p| *p >= NEARLY_FULL) {
            status_message(
                ui,
                &tr!(
                    "Sync storage is {percent}% full. Start a new workspace before it fills up.",
                    percent = percent
                ),
                true,
            );
        }
    };
    if reviewing {
        warning(ui);
        review(ui, host, view, dest, busy);
    } else {
        let (message, tone) = status(view.phase, reason);
        section(ui, label(dest.location), None, |ui| {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    kit::status_badge(ui, &message, tone);
                    if view.joined
                        && let Some(last) = view.last_send_ms.max(view.last_fetch_ms)
                    {
                        small(
                            ui,
                            &tr!("Last synced {when}", when = relative_time(now, last)),
                        );
                    }
                    if view.pending != 0 {
                        small(ui, &super::changes_text(view.pending));
                    }
                });
                controls::detail(
                    ui,
                    if dest.location.remote() {
                        Icon::Storage
                    } else {
                        Icon::Folder
                    },
                    &dest.address,
                );
                warning(ui);
                let toggle = if view.enabled {
                    tr!("Pause sync")
                } else {
                    tr!("Resume sync")
                };
                if view.enabled && view.prompt.is_none() {
                    let (sync, pause) =
                        controls::actions(ui, tr!("Sync now"), Some(toggle), true, busy);
                    if sync {
                        host.act(SyncAction::SyncNow);
                    } else if pause {
                        host.act(SyncAction::Disable);
                    }
                } else if controls::actions(ui, toggle, None, true, busy).0 {
                    host.act(if view.enabled {
                        SyncAction::Disable
                    } else {
                        SyncAction::Enable
                    });
                }
            });
        });
    }
    if view.enabled {
        match view.prompt {
            Some(SyncPrompt::ConfirmAccount) => {
                if controls::actions(ui, tr!("Check workspace"), None, true, busy).0 {
                    host.act(SyncAction::ConfirmAccount);
                }
            }
            Some(SyncPrompt::Join(_)) | None => {}
            _ => status_message(
                ui,
                tr!("The workspace changed. Pause sync and check the pairing."),
                true,
            ),
        }
        attention(ui, host, view);
        if !reviewing {
            section(ui, tr!("What syncs"), None, |ui| {
                card(ui, |ui| controls::categories(ui, host, view, None));
            });
        }
    }
    if view.joined || !view.enabled {
        section(
            ui,
            tr!("Pair another device"),
            Some(tr!(
                "Anyone with the code and storage access can read your workspace. Keep a private copy."
            )),
            |ui| {
                let copied = form.copied.is_some();
                let title = if copied {
                    tr!("Copied")
                } else {
                    tr!("Copy pairing code")
                };
                if kit::push_button(
                    ui,
                    Some(if copied { Icon::Check } else { Icon::CopyDoc }),
                    title,
                    form.copying.is_none() && !busy,
                )
                .clicked()
                {
                    let dest = dest.clone();
                    form.copying = Some(
                        work_queue::SIGN_IN
                            .start(Some(ui.ctx().into()), move || dest.code().map(copy_code)),
                    );
                    form.copy_refused = false;
                }
                if form.copy_refused {
                    status_message(ui, tr!("Could not copy the pairing code. Try again."), true);
                }
                if copied {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs(1));
                }
            },
        );
    }
    if !view.enabled && !busy {
        small(ui, tr!("Pausing keeps all local data and shared files."));
        ui.add_space(6.0);
        if kit::destructive_button(ui, tr!("Remove pairing")).clicked() {
            form.confirm = true;
        }
        if form.confirm {
            let mut spec = Dialog::new(
                Icon::Link,
                kit::RED,
                tr!("Remove this pairing?"),
                tr!(
                    "Keep your code before disconnecting. This device will forget the key. Local data and shared files will stay in place."
                ),
                tr!("Remove pairing"),
            );
            spec.destructive = true;
            if let Some(answer) = dialog::show(
                ui.ctx(),
                ui.make_persistent_id("remove-pair"),
                &spec,
                |_| {},
            ) {
                if matches!(answer, dialog::Outcome::Accepted) {
                    host.unpair();
                }
                form.confirm = false;
            }
        }
    }
}

fn attention(ui: &mut egui::Ui, host: &SyncHost, view: &SyncView) {
    if view.held > 0 {
        section(
            ui,
            &super::held_title(view.held),
            Some(tr!(
                "Review these removals before they reach your other devices."
            )),
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    if kit::push_button(ui, None, tr!("Keep shared copies"), true).clicked() {
                        host.act(SyncAction::KeepHeldDeletes);
                    }
                    if kit::destructive_button(ui, tr!("Confirm removals")).clicked() {
                        host.act(SyncAction::ConfirmHeldDeletes);
                    }
                });
            },
        );
    }
    if view.blocked > 0 {
        status_message(ui, &super::too_large_title(view.blocked), true);
    }
    if !view.conflicts.is_empty() {
        section(
            ui,
            tr!("Conflicting changes"),
            Some(tr!(
                "Both versions were kept. Review the copies before removing either one."
            )),
            |ui| {
                if kit::push_button(ui, None, tr!("Dismiss"), true).clicked() {
                    host.act(SyncAction::DismissConflicts(None));
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::engine::initial::JoinSummary;
    use crate::ui::render_tests::{Screen, gallery_dir};

    fn host() -> SyncHost {
        SyncHost::for_app(
            Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap())),
            None,
            None,
            std::env::temp_dir(),
            Arc::new(|| {}),
        )
    }

    fn click(
        screen: &mut Screen,
        body: &mut impl FnMut(&mut egui::Ui),
        title: &str,
    ) -> egui::FullOutput {
        let mut output = screen.run(vec![], &mut *body);
        for _ in 0..3 {
            output = screen.run(vec![], &mut *body);
        }
        let pos = Screen::rect_of(&output, title)
            .unwrap_or_else(|| panic!("missing {title}: {:?}", Screen::words(&output)))
            .center();
        for pressed in [true, false] {
            let events = vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            screen.run(events, &mut *body);
        }
        screen.run(vec![], &mut *body);
        screen.run(vec![], &mut *body)
    }

    #[test]
    fn sync_review_exposes_each_choice_and_activates_the_row_once() {
        use crate::ui::accessibility::AccessNodes;
        use egui::accesskit::Toggled;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let changes = Arc::new(AtomicUsize::new(0));
        let count = changes.clone();
        let host = SyncHost::for_app(
            Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap())),
            None,
            None,
            std::env::temp_dir(),
            Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let mut view = SyncView::initial(None);
        view.enabled = true;
        view.phase = Phase::AwaitingJoin;
        view.categories = vec![(Category::Watchlists, true), (Category::Layouts, false)];
        view.prompt = Some(SyncPrompt::Join(JoinSummary {
            local: Counts::default(),
            cloud: Counts {
                watchlists: 1,
                layouts: 4,
                ..Counts::default()
            },
            cloud_devices: Default::default(),
        }));
        let dest = Destination {
            location: Location::OneDrive,
            address: "OneDrive / Charts".into(),
            vault: "test".into(),
        };
        let mut form = Form::default();
        let mut screen = Screen::new(egui::vec2(460., 720.));
        let mut nodes = AccessNodes::start(&screen.ctx);
        let mut body = |ui: &mut egui::Ui| {
            connected(ui, &host, &view, 0, &dest, &mut form, false);
        };
        nodes.absorb(screen.run(vec![], &mut body));
        assert_eq!(
            nodes.find("Watchlists").unwrap().toggled(),
            Some(Toggled::True)
        );
        assert_eq!(
            nodes.find("Layouts and drawings").unwrap().toggled(),
            Some(Toggled::False)
        );
        let before = changes.load(Ordering::SeqCst);
        click(&mut screen, &mut body, "Layouts and drawings");
        assert_eq!(changes.load(Ordering::SeqCst), before + 1);
        click(&mut screen, &mut body, "Merge and sync");
        assert_eq!(changes.load(Ordering::SeqCst), before + 2);

        view.categories.clear();
        let mut empty = |ui: &mut egui::Ui| {
            connected(ui, &host, &view, 0, &dest, &mut form, false);
        };
        nodes.absorb(screen.run(vec![], &mut empty));
        assert!(nodes.find("Start syncing").unwrap().is_disabled());
        click(&mut screen, &mut empty, "Start syncing");
        assert_eq!(changes.load(Ordering::SeqCst), before + 2);
        click(&mut screen, &mut empty, "Cancel");
        assert_eq!(changes.load(Ordering::SeqCst), before + 3);
    }

    #[test]
    fn review_only_counts_the_categories_selected() {
        let mut view = SyncView::initial(None);
        view.categories = vec![
            (Category::Watchlists, true),
            (Category::Layouts, false),
            (Category::Templates, false),
        ];
        let projected = scope_counts(
            &view,
            Counts {
                watchlists: 1,
                layouts: 3,
                templates: 2,
                scripts: 4,
                ..Counts::default()
            },
        );
        assert_eq!(projected.total(), 1);
        assert_eq!(projected.watchlists, 1);
    }

    #[test]
    fn a_folder_that_is_missing_or_still_syncing_is_not_blamed_on_the_network() {
        let waiting = |message| reason(Phase::WaitingForNetwork, Some(message));
        assert_eq!(waiting("device-sync/Unavailable"), Some(Fault::Unavailable));
        assert_eq!(waiting("device-sync/Incomplete"), Some(Fault::Incomplete));
        assert_eq!(waiting("device-sync/Network"), None);
        assert_eq!(
            reason(
                Phase::Error(ErrorKind::Permission),
                Some("device-sync/Occupied")
            ),
            Some(Fault::Occupied)
        );
        assert_eq!(
            reason(Phase::UpToDate, Some("device-sync/Unavailable")),
            None
        );
    }

    #[test]
    fn switching_storage_removes_the_previous_destination_and_token() {
        let host = host();
        let mut form = Form {
            location: Location::Server,
            address: "https://old.example".into(),
            token: Zeroizing::new("sample".into()),
            ..Form::default()
        };
        let mut screen = Screen::new(egui::vec2(520., 820.));
        let mut body = |ui: &mut egui::Ui| configure(ui, &host, &mut form, false);
        click(&mut screen, &mut body, tr!("Own server"));
        click(&mut screen, &mut body, "OneDrive");
        assert_eq!(form.location, Location::OneDrive);
        assert!(form.token.is_empty() && form.address.is_empty());
    }

    #[test]
    #[ignore = "visual review of pairing, storage choices and merge approval"]
    fn gallery_of_device_sync() {
        if gallery_dir().is_none() {
            return;
        }
        let _restore = theme::RestoreDefaultTheme;
        let host = host();
        for scenario in [
            "folder",
            "menu",
            "join",
            "review",
            "review-light",
            "review-narrow",
            "review-default",
            "review-off",
            "paired",
            "light",
            "storage",
            "full",
        ] {
            let mut form = Form::default();
            let mut view = SyncView::initial(None);
            let reviewing = scenario.starts_with("review");
            let width = match scenario {
                "join" | "review-narrow" => 392.,
                "review-default" | "review-light" => 616.,
                _ => 520.,
            };
            let mut screen = Screen::new(egui::vec2(width, if reviewing { 430. } else { 660. }));
            if scenario != "review" {
                screen.run(vec![], |_| {});
                screen.ctx.set_pixels_per_point(1.);
            }
            let dest = Destination {
                location: Location::OneDrive,
                address: "OneDrive / Charts".into(),
                vault: "test".into(),
            };
            let paired = reviewing || matches!(scenario, "paired" | "light" | "storage" | "full");
            screen.ctx.set_theme(
                if matches!(scenario, "light" | "review-light" | "review-narrow") {
                    egui::ThemePreference::Light
                } else {
                    egui::ThemePreference::Dark
                },
            );
            if scenario == "join" {
                form.location = Location::PrivateCloud;
                form.join = true;
            }
            if paired {
                view.enabled = true;
                view.joined = !reviewing;
                view.phase = Phase::UpToDate;
                view.last_fetch_ms = Some(12000);
                view.categories = vec![
                    (Category::Watchlists, true),
                    (Category::Layouts, true),
                    (Category::Templates, false),
                ];
            }
            if scenario == "storage" {
                view.phase = Phase::WaitingForNetwork;
                view.last_error = Some("device-sync/Unavailable".into());
            }
            if scenario == "full" {
                view.storage_percent = Some(84);
            }
            if reviewing {
                if scenario == "review-off" {
                    view.categories.iter_mut().for_each(|(_, on)| *on = false);
                }
                view.phase = Phase::AwaitingJoin;
                view.prompt = Some(SyncPrompt::Join(JoinSummary {
                    local: Counts {
                        watchlists: 3,
                        layouts: 2,
                        ..Counts::default()
                    },
                    cloud: Counts {
                        watchlists: 1,
                        layouts: 2,
                        templates: 4,
                        ..Counts::default()
                    },
                    cloud_devices: Default::default(),
                }));
            }
            let mut body = |ui: &mut egui::Ui| {
                theme::sync(ui.ctx());
                egui::Frame::new()
                    .inner_margin(20)
                    .fill(theme::background())
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if paired {
                            connected(ui, &host, &view, 14000, &dest, &mut form, false);
                        } else {
                            configure(ui, &host, &mut form, false);
                        }
                    });
            };
            let output = if scenario == "menu" {
                click(&mut screen, &mut body, "OneDrive")
            } else {
                for _ in 0..4 {
                    screen.run(vec![], &mut body);
                }
                screen.run(vec![], &mut body)
            };
            screen.save(&format!("device-{scenario}"), output);
        }
    }
}
