//! The Windows About page keeps release checks and file transfer independent.
use crate::host::update::desktop::{Desktop, Task};
use crate::i18n::tr;
use crate::service::update::desktop::{Problem, RELEASES};
use crate::ui::{kit, theme};
use eframe::egui::{self, Ui, vec2};
use std::time::Duration;

fn heading(ui: &mut Ui, text: &str) {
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
pub(super) fn show(ui: &mut Ui, desktop: &Desktop) -> bool {
    let state = desktop.view();
    let mut quit = false;
    kit::card_frame(false).show(ui,|ui|{
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y=8.;
        heading(ui,tr!("Updates"));
        let mut on=state.auto;
        kit::switch_row(ui,tr!("Check GitHub daily"),&mut on);
        if on!=state.auto{desktop.schedule(on,ui.ctx());}
        note(ui,tr!("Checks go directly to GitHub. No settings are sent. You choose when to download and install."),false);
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
        }else if let Some(done)=state.downloaded{
            let total=state.available.as_ref().map_or(1,|v|v.size);
            ui.add(egui::ProgressBar::new(done as f32/total.max(1) as f32).show_percentage());
            ui.ctx().request_repaint_after(Duration::from_millis(200));
        }else if state.ready{
            note(ui,tr!("SHA-256 verified. The installer will open after all windows close. Your profile is kept."),false);
            row(ui,|ui|{
                let enabled=!matches!(state.status,Task::Busy|Task::Confirm(_));
                if kit::sheet_button(ui,tr!("Install and exit"),true,enabled).clicked(){quit=desktop.arm();}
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
        note(ui,tr!("Includes appearance, chart preferences, screener filters and templates made with built-in indicators. Excludes keys, accounts, custom scripts, lists and workspaces."),false);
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
            Task::Staged=>{
                note(ui,tr!("Import scheduled. Close and reopen Local Charts to apply it."),false);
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
    fn about_checks_and_daily_switch_survive_a_locked_profile() {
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
                .expect("daily switch");
            click(switch);
            assert!(target.view().auto);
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
}
