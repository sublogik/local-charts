//! Direct workspace access is explicit and separate from read-only charts.
//! Settings and the Setup Assistant reuse the same phone list and pairing flow.

mod controls;

use super::{card, conflict_groups, conflict_title, phase_label, section, small};
use crate::host::link::{LinkAction, LinkPage};
use crate::host::sync::{DeviceIssue, SyncAction, SyncHost, SyncPrompt, SyncView};
use crate::i18n::{join_list, tr};
use crate::sync::engine::{
    core::Phase,
    initial::{Counts, JoinMode},
};
use crate::sync::record::policy::Category;
use crate::sync::transport::ErrorKind;
use crate::ui::{
    icons::Icon,
    kit::{self, Tone, time_text::relative_time},
    settings::link,
    theme,
};
use eframe::egui;

fn failure(issue: DeviceIssue) -> &'static str {
    match issue {
        DeviceIssue::Occupied => tr!("This database is linked to another sync service."),
        DeviceIssue::Incomplete => {
            tr!("The workspace changed. Pause sync and check the pairing.")
        }
        DeviceIssue::Permission | DeviceIssue::Unpaired => tr!("Check pairing"),
        _ => tr!("Cannot open sync storage. Check that it is available on this device."),
    }
}

/// The parent window may hold the Store lock. Read snapshots only. The
/// phone worker applies grants and the main app handles link actions.
pub(in crate::ui) fn page(
    ui: &mut egui::Ui,
    host: &SyncHost,
    view: &SyncView,
    now: i64,
    state: &mut link::LinkState,
    page: &LinkPage,
    actions: &mut Vec<LinkAction>,
) {
    if let Some(reason) = &view.unavailable {
        controls::callout(ui, Icon::TriangleFill, Tone::Bad, reason, None);
        return;
    }
    if !crate::platform::has_phone_link() {
        controls::callout(
            ui,
            Icon::InfoCircle,
            Tone::Neutral,
            tr!("Phone sync currently requires Local Charts on Windows."),
            None,
        );
        return;
    }
    let (busy, problem) = host.device_job();
    // Avoid showing the same failure twice when the status card below already explains it.
    let show_connected = view.environment.is_some() || view.enabled || view.joined;
    let inline_issue = show_connected.then(|| status_warning(view)).flatten();
    if let Some(issue) = problem {
        let message = failure(issue);
        if inline_issue.as_ref().is_none_or(|(shown, _)| shown != message) {
            controls::callout(ui, Icon::TriangleFill, Tone::Bad, message, None);
            ui.add_space(12.);
        }
    }
    // Discovery and gateway diagnostics belong to Phone link. Show the full
    // form only if the server needs attention or the user must enable it.
    let needs_link = page.elsewhere
        || page.unreadable
        || !page.enabled
        || !page.view.is_listening()
        || page.problem.is_some();
    if needs_link {
        link::setup(ui, state, page, now, actions);
        if page.elsewhere || page.unreadable {
            return;
        }
    }
    let approved = host.sharing_with();
    let approved_names: Vec<String> = page
        .view
        .phones
        .iter()
        .filter(|phone| approved.contains(&phone.id))
        .map(|phone| phone.name.clone())
        .collect();
    if !page.view.phones.is_empty() {
        phones(
            ui,
            page,
            &approved,
            busy,
            !needs_link,
            actions,
            |id, on| host.share_phone(id, on),
        );
    } else if !needs_link {
        setup_card(ui, page, actions);
    }
    if !needs_link {
        link::pairing_sheet(ui, state, page, actions);
    }
    if show_connected {
        connected(ui, host, view, &approved_names, now, busy);
    }
}

fn setup_card(ui: &mut egui::Ui, page: &LinkPage, actions: &mut Vec<LinkAction>) {
    let ready = page.enabled
        && page.view.is_listening()
        && page.view.phones.len() < crate::model::link::MAX_PHONES;
    section(ui, tr!("Phone link"), None, |ui| {
        kit::card_frame(false)
            .inner_margin(egui::Margin::symmetric(14, 11))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.;
                controls::detail_colored(
                    ui,
                    Icon::Phone,
                    theme::text_primary(),
                    theme::text_primary(),
                    tr!(
                        "On Android, open Settings → Charts from your PC. Scan the code, then check that both screens show the same number."
                    ),
                );
                let button_label = tr!("Add phone");
                let note_text = tr!(
                    "Charts and workspace sync are approved separately. Broker accounts and credentials stay on this computer."
                );
                let button_w = kit::neutral_button_width(ui, button_label, 0.);
                let avail = ui.available_width();
                if avail - button_w - 16. >= 180. {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.;
                        ui.allocate_ui(egui::vec2(avail - button_w - 12., 32.), |ui| {
                            controls::detail(ui, Icon::Shield, theme::text_secondary(), note_text);
                        });
                        if controls::primary_action(ui, button_label, ready, false) {
                            actions.push(LinkAction::AddPhone);
                        }
                    });
                } else {
                    controls::detail(ui, Icon::Shield, theme::text_secondary(), note_text);
                    if controls::actions(ui, button_label, None, ready, false).0 {
                        actions.push(LinkAction::AddPhone);
                    }
                }
            });
    });
}

fn phones(
    ui: &mut egui::Ui,
    page: &LinkPage,
    approved: &[String],
    busy: bool,
    show_add: bool,
    actions: &mut Vec<LinkAction>,
    mut change: impl FnMut(String, bool),
) {
    section(
        ui,
        tr!("Sync with"),
        Some(tr!(
            "Choose which paired phones can read and edit your workspace."
        )),
        |ui| {
            controls::list_card(ui, |ui| {
                // Revocation must stay available while the link is off.
                let grant = page.enabled && page.problem.is_none();
                for (index, phone) in page.view.phones.iter().enumerate() {
                    if index > 0 {
                        kit::divider(ui);
                    }
                    let on = approved.contains(&phone.id);
                    let enabled = !busy && (on || grant);
                    if controls::phone_row(ui, phone, on, enabled) {
                        change(phone.id.clone(), !on);
                    }
                }
            });
            if show_add && page.view.phones.len() < crate::model::link::MAX_PHONES {
                ui.add_space(10.);
                let ready = page.enabled && page.view.is_listening() && !busy;
                if controls::secondary_button(ui, Some(Icon::Plus), tr!("Add phone"), ready)
                    .clicked()
                {
                    actions.push(LinkAction::AddPhone);
                }
            }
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
        settings: if selected(view, Category::Preferences) {
            counts.settings
        } else {
            0
        },
        ..Counts::default()
    }
}

fn review(
    ui: &mut egui::Ui,
    host: &SyncHost,
    view: &SyncView,
    approved_names: &[String],
    busy: bool,
) {
    let Some(SyncPrompt::Join(summary)) = &view.prompt else {
        return;
    };
    let local = scope_counts(view, summary.local);
    let cloud = scope_counts(view, summary.cloud);
    let first = cloud.total() == 0;
    let subtitle = if approved_names.is_empty() {
        tr!("Choose what to include in your shared workspace.").to_owned()
    } else {
        tr!(
            "Sharing with {devices}. Choose what to include.",
            devices = join_list(approved_names)
        )
    };
    section(ui, tr!("Review before syncing"), Some(&subtitle), |ui| {
        controls::list_card(ui, |ui| {
            controls::categories(ui, host, view, Some([local, cloud]));
            kit::divider(ui);
            ui.add_space(10.);
            let ready = crate::sync::hub::CATEGORIES
                .iter()
                .any(|&c| selected(view, c));
            if !ready {
                controls::callout(
                    ui,
                    Icon::TriangleFill,
                    Tone::Warning,
                    tr!("Nothing selected"),
                    Some(tr!(
                        "Select at least one category to sync, or cancel to keep this computer unchanged."
                    )),
                );
            } else if first {
                controls::detail(
                    ui,
                    Icon::Cycle,
                    theme::text_secondary(),
                    tr!("Start with the selected data from this device."),
                );
            } else {
                controls::callout(
                    ui,
                    Icon::Shield,
                    Tone::Neutral,
                    tr!("A backup is saved on this device before the selected data is combined."),
                    None,
                );
            }
            ui.add_space(12.);
            let accept = if first {
                tr!("Start syncing")
            } else {
                tr!("Merge and sync")
            };
            let (approve, cancel) = controls::actions(ui, accept, Some(tr!("Cancel")), ready, busy);
            ui.add_space(6.);
            if approve {
                host.act(SyncAction::ChooseJoin(JoinMode::Merge));
            } else if cancel {
                host.act(SyncAction::Disable);
            }
        });
    });
}

/// Warn before the next edit may exceed the workspace limit.
const NEARLY_FULL: u8 = 80;

fn status(view: &SyncView) -> (String, Tone) {
    if view.joined && !view.enabled {
        return (tr!("Paused").into(), Tone::Neutral);
    }
    match view.phase {
        Phase::CheckingAccount => (tr!("Checking…").into(), Tone::Neutral),
        Phase::WaitingForAccount | Phase::Paused(_) => (tr!("Check pairing").into(), Tone::Warning),
        Phase::Error(_) => (tr!("Sync interrupted").into(), Tone::Bad),
        phase => phase_label(phase),
    }
}

/// A single warning or error message and its semantic tone for the status card.
fn status_warning(view: &SyncView) -> Option<(String, Tone)> {
    match view.phase {
        Phase::Error(ErrorKind::Quota) => Some((
            tr!("Sync storage is full. Local changes are still saved here.").to_owned(),
            Tone::Bad,
        )),
        Phase::Error(ErrorKind::Permission) => {
            Some((failure(DeviceIssue::Permission).to_owned(), Tone::Bad))
        }
        Phase::Error(ErrorKind::Storage) => {
            Some((failure(DeviceIssue::Unavailable).to_owned(), Tone::Bad))
        }
        _ if view.enabled
            && matches!(
                view.prompt,
                Some(SyncPrompt::AccountChanged | SyncPrompt::RemoteDataDeleted)
            ) =>
        {
            Some((
                tr!("The workspace changed. Pause sync and check the pairing.").to_owned(),
                Tone::Warning,
            ))
        }
        _ => view
            .storage_percent
            .filter(|p| *p >= NEARLY_FULL)
            .map(|percent| {
                (
                    tr!("Your shared workspace is {percent}% full.", percent = percent),
                    Tone::Warning,
                )
            }),
    }
}

fn connected(
    ui: &mut egui::Ui,
    host: &SyncHost,
    view: &SyncView,
    approved_names: &[String],
    now: i64,
    busy: bool,
) {
    let reviewing = view.enabled && matches!(view.prompt, Some(SyncPrompt::Join(_)));
    let notice = status_warning(view);
    if reviewing {
        if let Some((message, tone)) = &notice {
            controls::callout(ui, Icon::TriangleFill, *tone, message, None);
            ui.add_space(12.);
        }
        review(ui, host, view, approved_names, busy);
    } else {
        let (message, tone) = status(view);
        section(ui, tr!("This computer"), None, |ui| {
            card(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.;
                status_header(ui, &message, tone, view, now);
                if let Some((warning, warning_tone)) = &notice {
                    controls::callout(ui, Icon::TriangleFill, *warning_tone, warning, None);
                } else if view.joined && !view.enabled {
                    controls::detail(
                        ui,
                        Icon::PauseFill,
                        theme::text_secondary(),
                        tr!("Changes stay on this computer until you resume."),
                    );
                } else if view.enabled && matches!(view.prompt, Some(SyncPrompt::ConfirmAccount)) {
                    controls::detail(
                        ui,
                        Icon::Shield,
                        theme::text_secondary(),
                        tr!("Confirm this workspace before syncing changes."),
                    );
                }
                kit::divider(ui);
                let toggle = if view.enabled {
                    tr!("Pause sync")
                } else {
                    tr!("Resume sync")
                };
                if view.enabled && matches!(view.prompt, Some(SyncPrompt::ConfirmAccount)) {
                    let (confirm, pause) =
                        controls::actions(ui, tr!("Check workspace"), Some(toggle), true, busy);
                    if confirm {
                        host.act(SyncAction::ConfirmAccount);
                    } else if pause {
                        host.act(SyncAction::Disable);
                    }
                } else if view.enabled && view.prompt.is_none() {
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
        attention(ui, host, view, now, busy);
        if !reviewing {
            section(
                ui,
                tr!("What syncs"),
                Some(tr!("These choices apply to this computer only.")),
                |ui| {
                    controls::list_card(ui, |ui| controls::categories(ui, host, view, None));
                },
            );
        }
    }
}

fn status_header(ui: &mut egui::Ui, label: &str, tone: Tone, view: &SyncView, now: i64) {
    let mut meta = Vec::new();
    if view.joined
        && let Some(last) = view.last_send_ms.max(view.last_fetch_ms)
    {
        meta.push(tr!("Last synced {when}", when = relative_time(now, last)));
    }
    if view.pending != 0 {
        meta.push(super::changes_text(view.pending));
    }
    let meta_text = meta.join(" · ");
    let badge_w = kit::status_badge_size(ui, label).x;
    let meta_w = if meta_text.is_empty() {
        0.
    } else {
        kit::galley(
            ui,
            &meta_text,
            kit::size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
            f32::INFINITY,
        )
        .size()
        .x
    };
    if !meta_text.is_empty() && badge_w + 10. + meta_w <= ui.available_width() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.;
            kit::status_badge(ui, label, tone);
            ui.label(kit::text(
                &meta_text,
                kit::size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        });
    } else {
        kit::status_badge(ui, label, tone);
        if !meta_text.is_empty() {
            small(ui, &meta_text);
        }
    }
}

fn attention(ui: &mut egui::Ui, host: &SyncHost, view: &SyncView, now: i64, busy: bool) {
    if view.held > 0 {
        section(ui, &super::held_title(view.held), None, |ui| {
            card(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.;
                controls::detail_colored(
                    ui,
                    Icon::TriangleFill,
                    Tone::Warning.dot(),
                    theme::text_primary(),
                    tr!("Review these removals before they reach your other devices."),
                );
                kit::divider(ui);
                let (keep, confirm) = controls::destructive_actions(
                    ui,
                    tr!("Keep shared copies"),
                    tr!("Confirm removals"),
                    busy,
                );
                if keep {
                    host.act(SyncAction::KeepHeldDeletes);
                } else if confirm {
                    host.act(SyncAction::ConfirmHeldDeletes);
                }
            });
        });
    }
    if view.blocked > 0 {
        controls::callout(
            ui,
            Icon::TriangleFill,
            Tone::Warning,
            &super::too_large_title(view.blocked),
            None,
        );
        ui.add_space(18.);
    }
    if !view.conflicts.is_empty() {
        let groups = conflict_groups(&view.conflicts);
        section(ui, tr!("Conflicting changes"), None, |ui| {
            card(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 10.;
                controls::detail_colored(
                    ui,
                    Icon::TriangleFill,
                    Tone::Warning.dot(),
                    theme::text_primary(),
                    tr!("Both versions were kept. Review the copies before removing either one."),
                );
                for group in &groups {
                    kit::divider(ui);
                    let title = conflict_title(&group.kind, group.count);
                    let when = relative_time(now, group.newest_ms);
                    let title_w = kit::galley(
                        ui,
                        &title,
                        kit::size::BODY,
                        kit::MEDIUM,
                        theme::text_primary(),
                        f32::INFINITY,
                    )
                    .size()
                    .x;
                    let when_w = kit::galley(
                        ui,
                        &when,
                        kit::size::CAPTION + 0.5,
                        kit::REGULAR,
                        theme::text_tertiary(),
                        f32::INFINITY,
                    )
                    .size()
                    .x;
                    if title_w + when_w + 12. <= ui.available_width() {
                        ui.horizontal(|ui| {
                            ui.label(kit::text(
                                &title,
                                kit::size::BODY,
                                kit::MEDIUM,
                                theme::text_primary(),
                            ));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(kit::text(
                                        &when,
                                        kit::size::CAPTION + 0.5,
                                        kit::REGULAR,
                                        theme::text_tertiary(),
                                    ));
                                },
                            );
                        });
                    } else {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.;
                            ui.add(
                                egui::Label::new(kit::text(
                                    &title,
                                    kit::size::BODY,
                                    kit::MEDIUM,
                                    theme::text_primary(),
                                ))
                                .wrap(),
                            );
                            ui.label(kit::text(
                                &when,
                                kit::size::CAPTION + 0.5,
                                kit::REGULAR,
                                theme::text_tertiary(),
                            ));
                        });
                    }
                }
                kit::divider(ui);
                if controls::quiet_action(ui, tr!("Dismiss"), busy) {
                    host.act(SyncAction::DismissConflicts(None));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};
    use crate::store::sync::ConflictSummary;
    use crate::sync::engine::core::PauseReason;
    use crate::sync::engine::initial::JoinSummary;
    use crate::ui::render_tests::{Screen, gallery_dir};
    use std::sync::{Arc, Mutex};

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
        let mut screen = Screen::new(egui::vec2(460., 720.));
        let mut nodes = AccessNodes::start(&screen.ctx);
        let names = vec!["Pixel 9".to_owned()];
        let mut body = |ui: &mut egui::Ui| {
            connected(ui, &host, &view, &names, 0, false);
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
            connected(ui, &host, &view, &names, 0, false);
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
            (Category::Preferences, true),
        ];
        let projected = scope_counts(
            &view,
            Counts {
                watchlists: 1,
                layouts: 3,
                templates: 2,
                scripts: 4,
                settings: 7,
                ..Counts::default()
            },
        );
        assert_eq!(projected.total(), 8);
        assert_eq!(projected.settings, 7);
        assert_eq!(projected.watchlists, 1);
    }

    fn paired() -> LinkPage {
        let mut page = link::tests::on();
        page.view.phones = vec![
            crate::model::link::PhoneView {
                id: "a".into(),
                name: "Pixel 9".into(),
                connected: true,
                last_connected_ms: Some(12000),
            },
            crate::model::link::PhoneView {
                id: "b".into(),
                name: "Other phone".into(),
                connected: false,
                last_connected_ms: None,
            },
        ];
        page
    }

    #[test]
    fn chart_access_does_not_make_a_phone_a_workspace_participant() {
        use crate::ui::accessibility::AccessNodes;
        use egui::accesskit::Toggled;
        let mut screen = Screen::new(egui::vec2(460., 720.));
        let mut nodes = AccessNodes::start(&screen.ctx);
        let mut grants = Vec::new();
        let mut draw = |ui: &mut egui::Ui| {
            phones(
                ui,
                &paired(),
                &["b".into()],
                false,
                true,
                &mut Vec::new(),
                |id, on| grants.push((id, on)),
            );
        };
        for _ in 0..3 {
            nodes.absorb(screen.run(vec![], &mut draw));
        }
        assert!(grants.is_empty());
        assert_eq!(
            nodes.find("Pixel 9").unwrap().toggled(),
            Some(Toggled::False)
        );
        assert_eq!(
            nodes.find("Other phone").unwrap().toggled(),
            Some(Toggled::True)
        );
    }

    #[test]
    fn full_row_phone_switch_toggles_access_and_preserves_revocation_when_link_is_off() {
        let mut off = paired();
        off.enabled = false;
        let mut screen = Screen::new(egui::vec2(460., 720.));
        let grants = std::cell::RefCell::new(Vec::new());
        let mut draw = |ui: &mut egui::Ui| {
            phones(
                ui,
                &off,
                &["b".into()],
                false,
                false,
                &mut Vec::new(),
                |id, on| grants.borrow_mut().push((id, on)),
            );
        };
        // Granting is blocked while the link is off; revoking an existing grant still works.
        click(&mut screen, &mut draw, "Pixel 9");
        assert!(grants.borrow().is_empty());
        click(&mut screen, &mut draw, "Other phone");
        assert_eq!(*grants.borrow(), vec![("b".to_owned(), false)]);
    }

    #[test]
    fn an_unpaired_workspace_uses_the_chart_pairing_controls() {
        if !crate::platform::has_phone_link() {
            return;
        }
        let host = host();
        let mut screen = Screen::new(egui::vec2(520., 1100.));
        let mut state = link::LinkState::default();
        let mut asked = Vec::new();
        let mut draw = |ui: &mut egui::Ui| {
            page(
                ui,
                &host,
                &SyncView::initial(None),
                0,
                &mut state,
                &link::tests::on(),
                &mut asked,
            );
        };
        let opened = click(&mut screen, &mut draw, "Add phone");
        let text = Screen::words(&opened).join(" ");
        assert!(!text.contains("Interactive Brokers"));
        assert!(text.contains("Charts from your PC"));
        assert!(matches!(asked.as_slice(), [LinkAction::AddPhone]));
        assert!(host.sharing_with().is_empty());
    }

    fn review_view(cloud: Counts, categories: Vec<(Category, bool)>) -> SyncView {
        let mut view = SyncView::initial(None);
        view.enabled = true;
        view.phase = Phase::AwaitingJoin;
        view.categories = categories;
        view.prompt = Some(SyncPrompt::Join(JoinSummary {
            local: Counts {
                watchlists: 3,
                layouts: 2,
                settings: 12,
                ..Counts::default()
            },
            cloud,
            cloud_devices: Default::default(),
        }));
        view
    }

    fn steady_view(enabled: bool) -> SyncView {
        let mut view = SyncView::initial(None);
        view.enabled = enabled;
        view.joined = true;
        view.phase = if enabled { Phase::UpToDate } else { Phase::Off };
        view.last_fetch_ms = Some(12_000);
        view.categories = vec![
            (Category::Watchlists, true),
            (Category::Layouts, true),
            (Category::Templates, false),
            (Category::Preferences, true),
        ];
        view
    }

    fn recovery_view() -> SyncView {
        let mut view = steady_view(true);
        view.phase = Phase::NeedsAttention;
        view.storage_percent = Some(89);
        view.held = 3;
        view.blocked = 1;
        view.conflicts = vec![
            ConflictSummary {
                id: 1,
                entity_type: "layout".into(),
                sync_id: "l1".into(),
                kind: "layout".into(),
                copy_sync_id: None,
                created_ms: 10_000,
            },
            ConflictSummary {
                id: 2,
                entity_type: "layout".into(),
                sync_id: "l2".into(),
                kind: "layout".into(),
                copy_sync_id: None,
                created_ms: 11_000,
            },
        ];
        view
    }

    #[test]
    fn every_device_sync_state_fits_without_truncation_in_pseudo_locale_and_narrow_widths() {
        let host = host();
        let default_cats = vec![
            (Category::Watchlists, true),
            (Category::Layouts, true),
            (Category::Templates, false),
            (Category::Preferences, true),
        ];
        let mut confirm = steady_view(true);
        confirm.joined = false;
        confirm.phase = Phase::NeedsSetup;
        confirm.prompt = Some(SyncPrompt::ConfirmAccount);
        let mut paused_mismatch = steady_view(true);
        paused_mismatch.phase = Phase::Paused(PauseReason::AccountChanged);
        paused_mismatch.prompt = Some(SyncPrompt::AccountChanged);
        let mut quota = steady_view(true);
        quota.phase = Phase::Error(ErrorKind::Quota);
        let cases: [(&str, Option<SyncView>); 9] = [
            ("setup", None),
            ("join", Some(review_view(Counts::default(), default_cats.clone()))),
            ("join-empty", Some(review_view(Counts::default(), Vec::new()))),
            (
                "review",
                Some(review_view(
                    Counts {
                        watchlists: 1,
                        layouts: 2,
                        templates: 4,
                        ..Counts::default()
                    },
                    default_cats,
                )),
            ),
            ("paired", Some(steady_view(true))),
            ("paused", Some(steady_view(false))),
            ("confirm", Some(confirm)),
            ("recovery", Some(recovery_view())),
            ("error", Some(quota)),
        ];
        let known = ["Pixel 9", "Other phone", "Android", "Local Charts"];
        with_locale(Locale::PSEUDO, || {
            for width in [560., 360., 296.] {
                for (name, maybe_view) in &cases {
                    let mut screen = Screen::new(egui::vec2(width, 1400.));
                    let mut state = link::LinkState::default();
                    let link_page = paired();
                    let approved = vec!["Pixel 9".to_owned()];
                    let mut last = None;
                    for _ in 0..4 {
                        last = Some(screen.run(Vec::new(), |ui| {
                            egui::Frame::new()
                                .inner_margin(14)
                                .fill(theme::background())
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    if let Some(view) = maybe_view {
                                        phones(
                                            ui,
                                            &link_page,
                                            &["a".into()],
                                            false,
                                            true,
                                            &mut Vec::new(),
                                            |_, _| {},
                                        );
                                        connected(ui, &host, view, &approved, 14_000, false);
                                    } else {
                                        setup_card(ui, &link::tests::on(), &mut Vec::new());
                                        link::pairing_sheet(
                                            ui,
                                            &mut state,
                                            &link::tests::on(),
                                            &mut Vec::new(),
                                        );
                                    }
                                });
                        }));
                    }
                    let frame = last.expect("a frame");
                    assert_eq!(
                        Screen::truncated_text(&frame),
                        Vec::<String>::new(),
                        "{name} at {width}px had truncated text"
                    );
                    let words = Screen::words(&frame);
                    assert_eq!(
                        Screen::untranslated(&words, &known),
                        Vec::<&str>::new(),
                        "{name} at {width}px had untranslated text"
                    );
                }
            }
        });
    }

    #[test]
    fn paused_and_recovery_actions_dispatch_expected_sync_actions() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let fired = Arc::new(AtomicUsize::new(0));
        let count = fired.clone();
        let host = SyncHost::for_app(
            Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap())),
            None,
            None,
            std::env::temp_dir(),
            Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let names = vec!["Pixel 9".to_owned()];
        let mut screen = Screen::new(egui::vec2(520., 1100.));

        let paused = steady_view(false);
        let mut draw_paused = |ui: &mut egui::Ui| {
            connected(ui, &host, &paused, &names, 14_000, false);
        };
        let before = fired.load(Ordering::SeqCst);
        click(&mut screen, &mut draw_paused, "Resume sync");
        assert_eq!(fired.load(Ordering::SeqCst), before + 1);

        let recovery = recovery_view();
        let mut draw_recovery = |ui: &mut egui::Ui| {
            connected(ui, &host, &recovery, &names, 14_000, false);
        };
        click(&mut screen, &mut draw_recovery, "Keep shared copies");
        assert_eq!(fired.load(Ordering::SeqCst), before + 2);
        click(&mut screen, &mut draw_recovery, "Confirm removals");
        assert_eq!(fired.load(Ordering::SeqCst), before + 3);
        click(&mut screen, &mut draw_recovery, "Dismiss");
        assert_eq!(fired.load(Ordering::SeqCst), before + 4);
    }

    #[test]
    #[ignore = "visual review of the shared phone link and workspace approval"]
    fn gallery_of_device_sync() {
        if gallery_dir().is_none() {
            return;
        }
        let _restore = theme::RestoreDefaultTheme;
        let host = host();
        let default_cats = vec![
            (Category::Watchlists, true),
            (Category::Layouts, true),
            (Category::Templates, false),
            (Category::Preferences, true),
        ];
        let merge_cloud = Counts {
            watchlists: 1,
            layouts: 2,
            templates: 4,
            ..Counts::default()
        };
        let scenarios: [(&str, f32, f32, bool, Locale); 16] = [
            ("setup-dark", 560., 700., false, Locale::ENGLISH),
            ("setup-light", 560., 700., true, Locale::ENGLISH),
            ("join-dark", 560., 860., false, Locale::ENGLISH),
            ("join-empty-dark", 560., 860., false, Locale::ENGLISH),
            ("review-dark", 560., 860., false, Locale::ENGLISH),
            ("review-light", 560., 860., true, Locale::ENGLISH),
            ("review-narrow-dark", 392., 920., false, Locale::ENGLISH),
            ("review-ultra-narrow-dark", 296., 1060., false, Locale::ENGLISH),
            ("review-pseudo-dark", 460., 1020., false, Locale::PSEUDO),
            ("paired-dark", 560., 900., false, Locale::ENGLISH),
            ("paired-light", 560., 900., true, Locale::ENGLISH),
            ("paused-dark", 560., 780., false, Locale::ENGLISH),
            ("paused-light", 560., 780., true, Locale::ENGLISH),
            ("recovery-dark", 560., 1240., false, Locale::ENGLISH),
            ("recovery-light", 560., 1240., true, Locale::ENGLISH),
            ("recovery-error-dark", 560., 900., false, Locale::ENGLISH),
        ];
        for (scenario, width, height, light, locale) in scenarios {
            with_locale(locale, || {
                let mut screen = Screen::new(egui::vec2(width, height));
                screen.ctx.set_theme(if light {
                    egui::ThemePreference::Light
                } else {
                    egui::ThemePreference::Dark
                });
                let view = match scenario {
                    "join-dark" => review_view(Counts::default(), default_cats.clone()),
                    "join-empty-dark" => review_view(Counts::default(), Vec::new()),
                    s if s.starts_with("review-") => {
                        review_view(merge_cloud, default_cats.clone())
                    }
                    "paused-dark" | "paused-light" => {
                        let mut v = steady_view(false);
                        v.pending = 2;
                        v
                    }
                    "recovery-dark" | "recovery-light" => recovery_view(),
                    "recovery-error-dark" => {
                        let mut v = steady_view(true);
                        v.phase = Phase::Error(ErrorKind::Quota);
                        v.pending = 4;
                        v
                    }
                    _ => steady_view(true),
                };
                let mut state = link::LinkState::default();
                let mut draw = |ui: &mut egui::Ui| {
                    theme::sync(ui.ctx());
                    egui::Frame::new()
                        .inner_margin(20)
                        .fill(theme::background())
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if scenario.starts_with("setup-") {
                                page(
                                    ui,
                                    &host,
                                    &SyncView::initial(None),
                                    14_000,
                                    &mut state,
                                    &link::tests::on(),
                                    &mut Vec::new(),
                                );
                            } else {
                                let link_page = paired();
                                let approved = vec!["Pixel 9".to_owned()];
                                phones(
                                    ui,
                                    &link_page,
                                    &["a".into()],
                                    false,
                                    true,
                                    &mut Vec::new(),
                                    |_, _| {},
                                );
                                connected(ui, &host, &view, &approved, 14_000, false);
                            }
                        });
                };
                for _ in 0..4 {
                    screen.run(vec![], &mut draw);
                }
                let output = screen.run(vec![], &mut draw);
                screen.save(&format!("device-{scenario}"), output);
            });
        }
    }
}
