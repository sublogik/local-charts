//! The Windows About page keeps release checks and file transfer independent.
use crate::host::update::desktop::{Cadence, Desktop, Display, Plan, Task};
use crate::i18n::tr;
use crate::service::update::desktop::{Problem, RELEASES};
use crate::ui::{kit, theme};
use eframe::egui::{self, Ui, vec2};
use std::time::Duration;

fn heading(ui: &mut Ui, text: &str) {
    super::window::reveal(ui, text);
    ui.label(kit::text(text, 15., kit::SEMIBOLD, theme::text_primary()));
}
fn note(ui: &mut Ui, text: &str, warning: bool) {
    let fg = if warning {
        kit::ORANGE
    } else {
        theme::text_secondary()
    };
    ui.add(egui::Label::new(kit::text(text, 12.5, kit::REGULAR, fg)).wrap());
}
fn row(ui: &mut Ui, draw: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8., 6.);
        draw(ui);
    });
}

fn animated_fraction(ui: &Ui, id: egui::Id, fraction: f32) -> f32 {
    let id = id.with(("download", ui.ctx().viewport_id()));
    let duration = ui.style().animation_time.min(0.08);
    let mut shown = ui.ctx().animate_value_with_time(id, fraction, duration);
    if shown > fraction {
        // A retry must never glide backwards through the previous attempt.
        shown = ui.ctx().animate_value_with_time(id, fraction, 0.0);
    }
    // Interpolation schedules its own frames. When stalled, sample the worker
    // occasionally instead of continuously redrawing the charts.
    if shown == fraction {
        ui.ctx().request_repaint_after(Duration::from_millis(50));
    }
    shown
}

/// The card and the chart notice have independent viewports. Let egui interpolate
/// only the fill, keeping the numeric readout tied to the latest byte count.
fn download_progress(ui: &mut Ui, width: f32, received: u64, total: u64) {
    let (row, response) =
        ui.allocate_exact_size(vec2(width, kit::SHEET_BUTTON_HEIGHT), egui::Sense::hover());
    let total = total.max(1);
    let received = received.min(total);
    // A large installer can round to 1.0 in f32 with several bytes still missing.
    let percent = received * 100 / total;
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(
            egui::Role::ProgressIndicator,
            ui.is_enabled(),
            tr!("Downloading the new version…"),
        );
        info.value = Some(percent as f64);
        info
    });
    if !ui.is_rect_visible(row) {
        return;
    }

    let shown = animated_fraction(ui, response.id, received as f32 / total as f32);
    let color = theme::text_primary();
    let digits = |s: &str| kit::digits(ui, s, kit::size::CALLOUT, kit::MEDIUM, color, row.width());
    let label = digits(&format!("{percent}%"));
    let room = row.width() - digits("100%").size().x - 10.0;
    if room > 0.0 {
        let track = egui::Rect::from_center_size(
            row.left_center() + vec2(room * 0.5, 0.0),
            vec2(room, 6.0),
        );
        ui.painter()
            .rect_filled(track, 3.0, theme::with_alpha(color, 0.14));
        if shown > 0.0 {
            let fill = track.with_max_x(track.left() + room * shown);
            ui.painter()
                .rect_filled(fill, 3.0, theme::with_alpha(color, 0.82));
        }
    }
    ui.painter().galley(
        row.right_center() - vec2(label.size().x, label.size().y * 0.5),
        label,
        color,
    );
}

fn schedule(ui: &mut Ui, plan: &mut Plan, state: &Display) {
    let options = [
        (Cadence::Live, tr!("Live")),
        (Cadence::Fast, tr!("5 min")),
        (Cadence::HalfHour, tr!("30 min")),
        (Cadence::Daily, tr!("Daily")),
    ];
    let width = ui.available_width();
    kit::segmented_filling(
        ui,
        ui.scope_id().with("check interval"),
        &options,
        &mut plan.cadence,
        width,
    );
    match plan.cadence {
        Cadence::Live => note(
            ui,
            tr!(
                "Cloudflare sends public version numbers. The app checks GitHub on each notice, on return and every five minutes."
            ),
            false,
        ),
        Cadence::Fast => note(
            ui,
            tr!("Checks GitHub every five minutes and when you return after two minutes away."),
            false,
        ),
        _ => {}
    }
    if state.plan == *plan
        && !state.checking
        && state.downloaded.is_none()
        && let Some(next) = state.next
    {
        let seconds = next
            .as_secs()
            .saturating_add(u64::from(next.subsec_nanos() > 0));
        let time = format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            (seconds / 60) % 60,
            seconds % 60
        );
        let status = match plan.cadence {
            Cadence::Live if state.connected => tr!(
                "Listening for releases · Next GitHub check in {time}",
                time = time
            ),
            Cadence::Live => tr!(
                "Connecting to notices · Next GitHub check in {time}",
                time = time
            ),
            _ => tr!("Next GitHub check in {time}", time = time),
        };
        note(ui, &status, false);
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }
}

pub(super) fn show(ui: &mut Ui, desktop: &Desktop) -> bool {
    let state = desktop.view();
    let mut quit = false;
    kit::card_frame(false).show(ui,|ui|{
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y=8.;
        heading(ui,tr!("Updates"));
        let mut plan = state.plan;
        kit::switch_row(ui, tr!("Check GitHub in the background"), &mut plan.enabled);
        if plan.enabled {
            schedule(ui, &mut plan, &state);
            kit::switch_row(ui, tr!("Download updates automatically"), &mut plan.download);
            if plan.download {
                kit::switch_row(ui, tr!("Install updates when I exit"), &mut plan.install_on_exit);
            }
        }
        if plan != state.plan {desktop.configure(plan, ui.ctx());}
        if !plan.enabled || plan.cadence != Cadence::Live {
            note(ui,tr!("Checks go directly to GitHub. No settings are sent. You choose when to restart."),false);
        }
        if state.save_failed {
            note(ui, tr!("Could not save update settings. Automatic updates are paused for this session."), true);
        }
        if let Some(problem)=state.problem{
            note(ui,match problem{
                Problem::Offline=>tr!("Could not reach GitHub. Try again later."),
                Problem::Missing=>tr!("No Windows installer is available on GitHub."),
                Problem::Invalid|Problem::Integrity=>tr!("The release or its checksum could not be verified. Installation blocked."),
                Problem::Disk=>tr!("Could not save the update. Check disk space and permissions."),
            },true);
        }
        if let Some(release)=&state.available{
            let title=format!("Local Charts   {}     ·     {:.1} MiB",release.version,release.size as f64/1048576.);
            ui.label(kit::text(&title,13.,kit::SEMIBOLD,theme::text_primary()));
        }
        if state.checking{
            note(ui,tr!("Checking for updates…"),false);
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        } else if let (Some(done), Some(release)) = (state.downloaded, &state.available) {
            download_progress(ui, ui.available_width(), done, release.size);
        } else if state.ready {
            if plan.installs_on_exit() {
                note(ui, tr!("Update verified. Exit to install without reopening, or restart now."), false);
            } else {
                note(ui,tr!("SHA-256 verified. Local Charts will save your session, install the update and reopen."),false);
            }
            row(ui,|ui|{
                let enabled=!matches!(state.status,Task::Busy|Task::Confirm(_));
                if kit::sheet_button(ui,tr!("Restart to update"),true,enabled).clicked(){quit=desktop.arm();}
                kit::open_button(ui,tr!("View Release"),RELEASES);
            });
        }else{
            if state.checked&&state.problem.is_none()&&state.available.is_none(){
                note(ui,tr!("Up to date"),false);
            }
            row(ui,|ui|{
                if state.available.is_some()&&kit::sheet_button(ui,tr!("Download update"),true,true).clicked(){desktop.download(ui.ctx());}
                if kit::sheet_button(ui,tr!("Check for Updates…"),false,true).clicked(){desktop.check(ui.ctx());}
                kit::open_button(ui,tr!("View Release"),RELEASES);
            });
        }
    });
    ui.add_space(12.);
    kit::card_frame(false).show(ui,|ui|{
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y=10.;
        heading(ui,tr!("Settings backup"));
        note(ui,tr!("Includes appearance, chart settings, shortcuts, calendar and screener filters, and templates made with built-in indicators. Excludes API keys, accounts, custom scripts, lists and workspaces."),false);
        match state.status{
            Task::Busy=>note(ui,tr!("Loading…"),false),
            Task::Confirm(count)=>{
                let text=format!("{}   ·   {count}",tr!("Templates"));
                ui.label(kit::text(&text,13.,kit::MEDIUM,theme::text_primary()));
                note(ui,tr!("Apply these preferences on next launch? Templates with the same name are kept separately."),false);
                row(ui,|ui|{
                    if kit::sheet_button(ui,tr!("Apply"),true,true).clicked(){desktop.confirm(ui.ctx(),true);}
                    if kit::sheet_button(ui,tr!("Cancel"),false,true).clicked(){desktop.confirm(ui.ctx(),false);}
                });
            }
            Task::Staged | Task::ImportFailed | Task::UndoFailed=>{
                if state.status == Task::ImportFailed {
                    note(ui, tr!("Settings import failed. Your previous settings are intact. Choose Undo to cancel the next attempt."), true);
                } else if state.status == Task::UndoFailed {
                    note(ui, tr!("Could not read or write these settings. Check file access and try again."), true);
                } else {
                    note(ui,tr!("Import scheduled. Close and reopen Local Charts to apply it."),false);
                }
                if kit::sheet_button(ui,tr!("Undo"),false,true).clicked(){desktop.confirm(ui.ctx(),false);}
            }
            status=>{
                row(ui,|ui|{
                    if kit::sheet_button(ui,tr!("Export settings"),false,true).clicked(){desktop.file(ui.ctx(),true);}
                    if kit::sheet_button(ui,tr!("Import settings"),false,true).clicked(){desktop.file(ui.ctx(),false);}
                });
                match status{
                    Task::Exported=>note(ui,tr!("Settings exported."),false),
                    Task::Invalid=>note(ui,tr!("Choose a supported Local Charts settings file."),true),
                    Task::Failed=>note(ui,tr!("Could not read or write these settings. Check file access and try again."),true),
                    _=>{}
                }
            }
        }
    });
    quit
}

#[derive(PartialEq, Debug, Clone, Copy)]
pub(crate) enum UpdateAction {
    Review,
    Restart,
}

/// A single quiet, dismissible action above the lower toolbar in the focused window.
/// The version opens the full status page even after a failed background transfer.
pub(crate) fn prompt(ctx: &egui::Context, desktop: &Desktop) -> Option<UpdateAction> {
    let state = desktop.notice()?;
    let release = state.available.as_ref()?;
    let mut action = None;
    egui::Area::new(egui::Id::unique("local charts update"))
        .order(egui::Order::Foreground)
        // Beside the drawing toolbar, never over its buttons.
        .anchor(
            egui::Align2::LEFT_BOTTOM,
            vec2(crate::ui::workspace::tool_sidebar::WIDTH + 12., -38.),
        )
        .movable(false)
        .show(ctx, |ui| {
            kit::menu_frame()
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = vec2(8., 4.);
                    ui.horizontal_wrapped(|ui| {
                        ui.set_height(kit::SHEET_BUTTON_HEIGHT);
                        let title = format!("Local Charts  {}", release.version);
                        if ui
                            .add(
                                egui::Label::new(kit::text(
                                    &title,
                                    12.5,
                                    kit::MEDIUM,
                                    theme::text_secondary(),
                                ))
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_text(tr!("Review update"))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            action = Some(UpdateAction::Review);
                        }
                        if let Some(bytes) = state.downloaded {
                            let width = kit::sheet_button_width(ui, tr!("Download update"), true);
                            download_progress(ui, width, bytes, release.size);
                        } else if state.ready {
                            let enabled = !matches!(state.status, Task::Busy | Task::Confirm(_));
                            if kit::sheet_button(ui, tr!("Restart to update"), true, enabled)
                                .clicked()
                                && desktop.arm()
                            {
                                action = Some(UpdateAction::Restart);
                            }
                        } else if state.problem.is_some() {
                            if kit::sheet_button(ui, tr!("Review update"), false, true).clicked() {
                                action = Some(UpdateAction::Review);
                            }
                        } else if kit::sheet_button(
                            ui,
                            tr!("Download update"),
                            true,
                            !state.checking,
                        )
                        .clicked()
                        {
                            desktop.download(ctx);
                        }
                        if crate::ui::icons::button(
                            ui,
                            crate::ui::icons::Icon::Xmark,
                            24.,
                            theme::text_secondary(),
                            if state.plan.installs_on_exit()
                                && (state.ready || state.downloaded.is_some())
                            {
                                tr!("Hide this notice. Ready updates still install on exit.")
                            } else {
                                tr!("Later")
                            },
                        )
                        .clicked()
                        {
                            desktop.dismiss_notice();
                        }
                    });
                });
        });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use egui::{Event, Pos2, Rect, Shape};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Instant;

    // The real Settings viewport renders while the profile mutex is held.
    // Hold it in the test driver so an accidental blocking read fails on a
    // timeout instead of locking the test runner forever.
    #[test]
    fn about_checks_and_background_switch_survive_a_locked_profile() {
        let db = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        let desktop = Desktop::default();
        desktop.connect(&db);
        desktop.simulate_check(|| Ok(None));
        let guard = db.lock().unwrap();
        let ctx = egui::Context::default();
        let (send, receive) = mpsc::channel();
        let target = desktop.clone();
        let ui = ctx.clone();
        let worker = std::thread::spawn(move || {
            let frame = |events| {
                let mut output = ui.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 710.))),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        show(ui, &target);
                    },
                );
                output.textures_delta.clear();
                output
            };
            let click = |pos| {
                frame(vec![Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    frame(vec![Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    }]);
                }
            };
            let at = |label: &str| {
                frame(Vec::new())
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        Shape::Text(t) if t.galley.text() == label => {
                            Some(t.pos + t.galley.size() / 2.)
                        }
                        _ => None,
                    })
                    .expect("button visible")
            };
            let switch = frame(Vec::new())
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    Shape::Rect(r) if (r.rect.size() - vec2(32., 18.)).length() < 0.5 => {
                        Some(r.rect.center())
                    }
                    _ => None,
                })
                .expect("background switch");
            assert!(target.view().plan.installs_on_exit());
            click(switch);
            assert!(!target.view().plan.enabled);
            assert!(!target.view().plan.installs_on_exit());
            click(switch);
            assert!(target.view().plan.installs_on_exit());
            click(at("Check for Updates…"));
            assert!(target.view().checking);
            let start = Instant::now();
            while target.view().checking && start.elapsed() < Duration::from_secs(2) {
                target.tick(&ui);
                std::thread::yield_now();
            }
            assert!(target.view().checked && !target.view().checking);
            at("Up to date");
            send.send(()).unwrap();
        });
        let answer = receive.recv_timeout(Duration::from_secs(5));
        drop(guard);
        worker.join().unwrap();
        answer.expect("checking from Settings blocked on the profile");
        desktop.tick(&ctx);
        let db = db.lock().unwrap();
        assert_eq!(
            db.setting::<bool>("localCharts.checkForUpdates"),
            Some(true)
        );
        assert!(db.setting::<i64>("localCharts.updateCheckTime").is_some());
    }

    #[test]
    fn download_eases_toward_received_bytes_and_resets_on_retry() {
        let ctx = egui::Context::default();
        let frame = |time, fraction| {
            let mut shown = 0.0;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    shown = animated_fraction(ui, ui.scope_id(), fraction);
                },
            );
            output.textures_delta.clear();
            shown
        };
        assert_eq!(frame(0.0, 0.0), 0.0);
        frame(0.02, 0.5);
        let moving = frame(0.04, 0.5);
        assert!(moving > 0.0 && moving < 0.5);
        let next = frame(0.06, 0.7);
        assert!(next > moving && next <= 0.5);
        assert_eq!(frame(0.25, 0.7), 0.7);
        assert_eq!(frame(1.0, 0.7), 0.7);
        assert_eq!(frame(1.01, 0.0), 0.0);
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        assert_eq!(frame(1.02, 0.75), 0.75);
    }

    #[test]
    fn restart_is_only_available_when_verified_and_quit_can_be_cancelled() {
        use crate::ui::render_tests::Clicker;
        let host = Desktop::default();
        host.present_sample();
        let mut screen = Clicker::new(vec2(680., 185.));
        let outcome = std::cell::Cell::new(None);
        let mut draw = |ui: &mut egui::Ui| {
            if let Some(value) = prompt(ui.ctx(), &host) {
                outcome.set(Some(value));
            }
        };
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        assert!(screen.words().iter().any(|word| word == "Download update"));
        assert!(!host.arm());
        let (bytes, finish) = host.sample_download();
        let size = host.view().available.unwrap().size;
        for (received, expected) in [(0, "0%"), (size - 1, "99%"), (size, "100%")] {
            bytes.store(received, std::sync::atomic::Ordering::Relaxed);
            screen.frame(vec![], &mut draw);
            let words = screen.words();
            assert!(words.iter().any(|word| word == expected));
            assert!(!words.iter().any(|word| word == "Restart to update"));
            assert!(!host.arm());
        }
        finish();
        host.tick(&egui::Context::default());
        for _ in 0..3 {
            screen.frame(vec![], &mut draw);
        }
        screen.click_text("Restart to update", &mut draw);
        assert_eq!(outcome.get(), Some(UpdateAction::Restart));
        assert!(host.notice().is_none());
        host.disarm();
        assert!(host.notice().unwrap().ready);
        // Putting the card away leaves the mark in the tab strip, which brings it back.
        host.dismiss_notice();
        assert!(host.notice().is_none());
        assert!(matches!(
            host.mark(),
            Some(crate::host::update::Phase::Ready { .. })
        ));
        host.recall_notice();
        assert!(host.notice().is_some());
    }
    #[test]
    #[ignore = "renders local previews with a simulated release"]
    fn gallery_of_background_updates() {
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::settings::window::{MIN_SIZE, SIDEBAR_WIDTH};
        use crate::ui::theme::{self, AppTheme};
        if gallery_dir().is_none() {
            return;
        }
        let _theme = theme::RestoreDefaultTheme;
        for (look, mode) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            let host = Desktop::default();
            let mut screen = Screen::new(vec2(540., 720.));
            theme::apply(&screen.ctx, mode);
            let mut save = |name: &str, width: f32| {
                let draw = |ui: &mut Ui| {
                    egui::Panel::left("rail")
                        .exact_size(crate::ui::workspace::tool_sidebar::WIDTH)
                        .resizable(false)
                        .frame(egui::Frame::new().fill(theme::chrome()))
                        .show(ui, |_| {});
                    egui::CentralPanel::default().show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            vec2(width, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(width);
                                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                                show(ui, &host);
                            },
                        );
                    });
                    prompt(ui.ctx(), &host);
                };
                for _ in 0..4 {
                    screen.run(vec![], draw);
                }
                let out = screen.run(vec![], draw);
                screen.save(&format!("update-{look}-{name}"), out);
            };
            host.present_sample();
            save("available", 480.0);
            let original = host.view().plan;
            let ctx = egui::Context::default();
            host.configure(
                Plan {
                    cadence: Cadence::Live,
                    ..original
                },
                &ctx,
            );
            save("live", MIN_SIZE.x - SIDEBAR_WIDTH - 56.0);
            host.configure(original, &ctx);
            let (bytes, finish) = host.sample_download();
            let total = host.view().available.unwrap().size;
            for percent in [0, 1, 43, 99, 100] {
                let count = (total * percent).div_ceil(100);
                bytes.store(count, std::sync::atomic::Ordering::Relaxed);
                save(&percent.to_string(), 480.0);
                if percent == 43 {
                    save("narrow", MIN_SIZE.x - SIDEBAR_WIDTH - 56.0);
                }
            }
            finish();
            host.tick(&egui::Context::default());
            save("ready", 480.0);
            let mut plan = host.view().plan;
            plan.download = true;
            plan.install_on_exit = true;
            host.configure(plan, &egui::Context::default());
            save("exit", 480.0);
            save("exit-narrow", MIN_SIZE.x - SIDEBAR_WIDTH - 56.0);
        }
    }
}
