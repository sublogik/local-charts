//! The update mark at the right end of the tab strip, and the progress bar painter Settings ▸
//! About shares with it. Everything here draws an `UpdateView`; the host runs the update.

use crate::host::update::{Phase, UpdateView};
use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::{kit, theme};
use eframe::egui::{self, Color32, Galley, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

const HEIGHT: f32 = 24.0;
const RADIUS: f32 = 6.0;
const PADDING: f32 = 8.0;
const ICON: f32 = 14.0;
const ICON_GAP: f32 = 5.0;
/// Room between the indicator and what is to its left, and to the window's edge.
const GAP: f32 = 8.0;
const EDGE: f32 = 10.0;
/// The progress label keeps one width so the strip doesn't re-flow as the percent grows.
const PROGRESS_WIDTH: f32 = 104.0;

/// What the mark looks like and says for a phase; `None` for a phase with nothing to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub label: String,
    pub tooltip: String,
    pub icon: Option<Icon>,
    /// Overall progress, when installing.
    pub progress: Option<f32>,
    /// Whether a click does anything.
    pub clickable: bool,
}

pub fn look(view: &UpdateView) -> Option<Look> {
    let (label, tooltip, icon, progress, clickable) = match &view.phase {
        Phase::Available {
            version,
            installable,
            note,
            ..
        } => (
            tr!("Update").to_owned(),
            match (installable, note) {
                (true, _) => tr!(
                    "Local Charts {version} is available. Click to see what changed.",
                    version = version
                ),
                (false, Some(note)) => tr!(
                    "Local Charts {version} is available. {note}",
                    version = version,
                    note = note
                ),
                (false, None) => tr!("Local Charts {version} is available.", version = version),
            },
            Some(Icon::ArrowUp),
            None,
            true,
        ),
        Phase::Installing(progress) => (
            tr!("Updating {percent}%", percent = percent(progress.fraction)),
            progress.stage.label().to_owned(),
            None,
            Some(progress.fraction),
            false,
        ),
        Phase::Ready { version } => (
            tr!("Restart").to_owned(),
            tr!(
                "Local Charts {version} is ready. Restart to finish updating.",
                version = version
            ),
            Some(Icon::Restart),
            None,
            true,
        ),
        Phase::InstallFailed { message, .. } => (
            tr!("Update failed").to_owned(),
            tr!("{message} Click to try again.", message = message),
            Some(Icon::Triangle),
            None,
            true,
        ),
        Phase::Unchecked | Phase::Checking | Phase::UpToDate | Phase::CheckFailed(_) => {
            return None;
        }
    };
    Some(Look {
        label,
        tooltip,
        icon,
        progress,
        clickable,
    })
}

/// 0 to 100, for a 0 to 1 fraction.
pub fn percent(fraction: f32) -> u32 {
    (fraction.clamp(0.0, 1.0) * 100.0).floor() as u32
}

/// The mark measured for this frame, so the strip can leave room for it before laying out tabs.
pub struct Layout {
    look: Look,
    label: Arc<Galley>,
    width: f32,
}

impl Layout {
    /// How much of the strip's right end it takes, gaps included.
    pub fn reserved(&self) -> f32 {
        self.width + GAP + EDGE
    }
}

pub fn layout(ui: &Ui, view: Option<&UpdateView>) -> Option<Layout> {
    let look = look(view?)?;
    let label = kit::galley(
        ui,
        &look.label,
        kit::size::CAPTION + 1.0,
        kit::MEDIUM,
        // Painted in `show` with the colour the phase needs.
        Color32::PLACEHOLDER,
        f32::INFINITY,
    );
    let width = if look.progress.is_some() {
        PROGRESS_WIDTH.max(label.size().x + PADDING * 2.0)
    } else if look.icon.is_some() {
        PADDING + ICON + ICON_GAP + label.size().x + PADDING
    } else {
        PADDING * 2.0 + label.size().x
    };
    Some(Layout { look, label, width })
}

/// Draws the mark with its right edge `EDGE` short of `right`, centred in `top..top + height`.
/// True when it was clicked.
pub fn show(ui: &mut Ui, layout: &Layout, right: f32, top: f32, height: f32) -> bool {
    let look = &layout.look;
    let rect = Rect::from_min_size(
        pos2(
            right - EDGE - layout.width,
            top + (height - HEIGHT) / 2.0 + 1.0,
        ),
        vec2(layout.width, HEIGHT),
    );
    let sense = if look.clickable {
        crate::ui::window::chrome::title_bar_button()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, egui::Id::unique("update-indicator"), sense);
    let response = crate::ui::accessibility::button(response, &look.tooltip, look.clickable)
        .on_hover_text(&look.tooltip);
    let response = if look.clickable {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    let painter = ui.painter();
    let center = rect.center();
    let mut x = center.x - layout.label.size().x / 2.0;
    if let Some(fraction) = look.progress {
        let line = Rect::from_min_max(
            pos2(rect.left() + PADDING, rect.bottom() - 2.0),
            pos2(rect.right() - PADDING, rect.bottom()),
        );
        paint_progress(painter, line, fraction, theme::text_primary(), 1.0);
    } else {
        // Match the quiet actions beside the version. A ready download can
        // stay here for the entire session without requesting animation frames.
        let fill = if response.is_pointer_button_down_on() {
            40
        } else if response.hovered() {
            27
        } else {
            14
        };
        painter.rect_filled(rect, RADIUS, theme::ink(fill));
        painter.rect_stroke(
            rect,
            RADIUS,
            Stroke::new(1.0, theme::ink(if response.has_focus() { 105 } else { 25 })),
            StrokeKind::Inside,
        );
        if let Some(icon) = look.icon {
            x = rect.left() + PADDING;
            let ink = if icon == Icon::Triangle {
                kit::RED
            } else {
                theme::text_primary()
            };
            icons::paint(
                painter,
                Rect::from_center_size(pos2(x + ICON / 2.0, center.y), Vec2::splat(ICON)),
                icon,
                ink,
            );
            x += ICON + ICON_GAP;
        }
    }
    painter.galley(
        pos2(x, center.y - layout.label.size().y / 2.0),
        layout.label.clone(),
        theme::text_primary(),
    );
    look.clickable && response.clicked()
}

/// A bar with corners of `radius`: a faint track in `tint` with the done part filled. Settings ▸
/// About draws its install progress with this too, as a capsule (`rect.height() / 2.0`).
pub fn paint_progress(
    painter: &egui::Painter,
    rect: Rect,
    fraction: f32,
    tint: Color32,
    radius: f32,
) {
    painter.rect_filled(rect, radius, theme::with_alpha(tint, 0.16));
    let done = rect.width() * fraction.clamp(0.0, 1.0);
    if done > 0.5 {
        // Never narrower than the corner radius allows, so a bar just begun keeps its corners.
        let fill = Rect::from_min_size(
            rect.min,
            vec2(done.max(radius * 2.0).min(rect.width()), rect.height()),
        );
        painter.rect_filled(fill, radius, theme::with_alpha(tint, 0.42));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::update::install::{Progress, Stage};
    use std::time::Duration;

    fn view(phase: Phase) -> UpdateView {
        UpdateView {
            phase,
            checking: false,
            checked_ago: Some(Duration::ZERO),
        }
    }

    fn available(installable: bool) -> Phase {
        Phase::Available {
            version: "1.2.3".to_owned(),
            url: "https://example.test".to_owned(),
            installable,
            note: (!installable).then(|| "Download it manually.".to_owned()),
            notes: None,
        }
    }

    #[test]
    fn only_an_update_in_play_shows_a_mark() {
        for phase in [
            Phase::Unchecked,
            Phase::Checking,
            Phase::UpToDate,
            Phase::CheckFailed("offline".to_owned()),
        ] {
            assert_eq!(look(&view(phase)), None);
        }
        assert!(look(&view(available(true))).is_some());
    }

    #[test]
    fn each_phase_says_what_a_click_does() {
        let available = look(&view(available(true))).unwrap();
        assert_eq!(available.label, "Update");
        assert!(available.clickable && available.progress.is_none());
        assert!(available.tooltip.contains("1.2.3"));

        let manual = look(&view(self::available(false))).unwrap();
        assert!(manual.tooltip.contains("Download it manually."));

        let installing = look(&view(Phase::Installing(Progress {
            stage: Stage::Downloading,
            fraction: 0.426,
        })))
        .unwrap();
        assert_eq!(installing.label, "Updating 42%");
        assert_eq!(installing.progress, Some(0.426));
        assert!(!installing.clickable);
        assert_eq!(installing.tooltip, Stage::Downloading.label());

        let ready = look(&view(Phase::Ready {
            version: "1.2.3".to_owned(),
        }))
        .unwrap();
        assert_eq!(ready.label, "Restart");
        assert!(ready.clickable);
        assert!(ready.tooltip.contains("1.2.3"));

        let failed = look(&view(Phase::InstallFailed {
            version: "1.2.3".to_owned(),
            url: String::new(),
            message: "Checksum mismatch.".to_owned(),
        }))
        .unwrap();
        assert!(failed.clickable);
        assert!(failed.tooltip.starts_with("Checksum mismatch."));
    }

    #[test]
    fn waiting_for_a_restart_does_not_keep_the_window_repainting() {
        let update = view(Phase::Ready {
            version: "1.2.3".to_owned(),
        });
        let ctx = egui::Context::default();
        let mut delay = Duration::ZERO;
        for frame in 0..5 {
            let input = egui::RawInput {
                time: Some(f64::from(frame) / 60.0),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let layout = layout(ui, Some(&update)).unwrap();
                show(ui, &layout, 800.0, 0.0, 40.0);
            });
            output.textures_delta.clear();
            delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        }
        assert!(delay > Duration::ZERO);
    }

    #[test]
    fn percent_stays_within_bounds() {
        assert_eq!(percent(-1.0), 0);
        assert_eq!(percent(0.999), 99);
        assert_eq!(percent(1.0), 100);
        assert_eq!(percent(7.0), 100);
    }

    #[test]
    fn the_strip_reserves_room_for_the_mark_and_nothing_without_one() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            assert!(layout(ui, None).is_none());
            assert!(layout(ui, Some(&view(Phase::UpToDate))).is_none());
            let update = layout(ui, Some(&view(available(true)))).unwrap();
            assert!(update.reserved() > GAP + EDGE);
            let progress = layout(
                ui,
                Some(&view(Phase::Installing(Progress::new(Stage::Downloading)))),
            )
            .unwrap();
            assert_eq!(progress.reserved(), PROGRESS_WIDTH + GAP + EDGE);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn the_mark_draws_in_every_phase_and_reports_a_click_only_when_clicked() {
        let ctx = egui::Context::default();
        let phases = [
            available(true),
            Phase::Installing(Progress::new(Stage::Downloading)),
            Phase::Ready {
                version: "1.2.3".to_owned(),
            },
            Phase::InstallFailed {
                version: "1.2.3".to_owned(),
                url: String::new(),
                message: "Checksum mismatch.".to_owned(),
            },
        ];
        for phase in phases {
            let update = view(phase);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let layout = layout(ui, Some(&update)).unwrap();
                assert!(!show(ui, &layout, 800.0, 0.0, 40.0));
            });
            output.textures_delta.clear();
        }
    }

    /// The mark as pictures. Run by hand:
    /// `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib update_indicator_gallery -- --ignored`.
    #[test]
    #[ignore = "writes pictures; run by hand"]
    fn update_indicator_gallery() {
        use crate::ui::render_tests::Screen;
        let phases = [
            ("available", available(true)),
            (
                "installing",
                Phase::Installing(Progress {
                    stage: Stage::Downloading,
                    fraction: 0.42,
                }),
            ),
            (
                "ready",
                Phase::Ready {
                    version: "1.2.3".to_owned(),
                },
            ),
            (
                "failed",
                Phase::InstallFailed {
                    version: "1.2.3".to_owned(),
                    url: String::new(),
                    message: "Checksum mismatch.".to_owned(),
                },
            ),
        ];
        for (name, phase) in phases {
            for light in [false, true] {
                for (state, hover, frames) in [("rest", false, 5), ("hover", true, 6)] {
                    let mut screen = Screen::new(Vec2::new(220.0, 44.0));
                    screen.ctx.set_theme(if light {
                        egui::ThemePreference::Light
                    } else {
                        egui::ThemePreference::Dark
                    });
                    let update = view(phase.clone());
                    let mut last = None;
                    for _ in 0..frames {
                        let events = if hover {
                            vec![egui::Event::PointerMoved(pos2(150.0, 22.0))]
                        } else {
                            vec![]
                        };
                        last = Some(screen.run(events, |ui| {
                            theme::sync(ui.ctx());
                            let full = ui.max_rect();
                            ui.painter().rect_filled(full, 0.0, theme::chrome());
                            let layout = layout(ui, Some(&update)).unwrap();
                            show(ui, &layout, full.right(), 0.0, 44.0);
                        }));
                    }
                    let theme = if light { "light" } else { "dark" };
                    screen.save(&format!("update-{name}-{state}-{theme}"), last.unwrap());
                }
            }
        }
    }
}
