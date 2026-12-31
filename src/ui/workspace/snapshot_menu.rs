//! The menu under the toolbar's camera button: local chart, grid, window and sidebar captures.
//!
//! The button is the toolbar's and reports the row picked; the workspace routes it to the right renderer.
//! Window and sidebar captures are clipboard only. A row that cannot
//! work says why instead of doing nothing: the hosted ones need a host in Settings, and every
//! row waits while a snapshot is being made.

use crate::i18n::tr;
use crate::model::chart::snapshot::SnapshotAction;
use crate::ui::icons::Icon;
use crate::ui::kit;
use eframe::egui;

/// What the menu needs to know besides the chart.
pub struct SnapshotMenu<'a> {
    pub multiple: bool,
    pub sidebar_visible: bool,
    pub include_sidebar: bool,
    /// A snapshot is already being made (or waits for the user's answer to a question about it).
    pub busy: bool,
    /// Something is being done for it right now, not only waited for: the camera turns.
    pub working: bool,
    /// Why the rows that upload cannot be used, if they cannot.
    pub hosting_unavailable: Option<&'a str>,
    /// The shortcut each row shows, if it has one that works.
    pub shortcut: &'a dyn Fn(SnapshotAction) -> Option<String>,
}

/// What the menu reports when a row is picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// Take a snapshot and do this with it.
    Take(SnapshotAction),
    CopyLayout,
    CopyWindow,
    CopySidebar,
    IncludeSidebar(bool),
    /// Drag a rectangle over the charts to say which part of them to capture.
    SelectPortion,
    /// Open Settings on the Snapshots page.
    Configure,
}

/// The row after the separator, which opens the Snapshots page of Settings.
fn configure_label() -> &'static str {
    tr!("Configure Snapshots…")
}

/// The row that starts the selection of a portion: it takes no snapshot by itself.
fn select_portion_label() -> &'static str {
    tr!("Select portion")
}

/// A row above the separator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Take(SnapshotAction),
    CopyLayout,
    CopyWindow,
    CopySidebar,
    SelectPortion,
}

impl Row {
    /// Every row in the order the menu shows them: the local actions, the selection, then the
    /// ones that upload.
    fn all(multiple: bool) -> impl Iterator<Item = Self> {
        let actions = SnapshotAction::ALL;
        let extras = [
            multiple.then_some(Self::CopyLayout),
            Some(Self::SelectPortion),
            Some(Self::CopyWindow),
            Some(Self::CopySidebar),
        ];
        actions
            .into_iter()
            .filter(|a| !a.is_hosted())
            .map(Self::Take)
            .chain(extras.into_iter().flatten())
            .chain(
                actions
                    .into_iter()
                    .filter(|a| a.is_hosted())
                    .map(Self::Take),
            )
    }

    fn label(self) -> &'static str {
        match self {
            Self::Take(SnapshotAction::CopyImage) => tr!("Copy selected chart"),
            Self::Take(action) => action.label(),
            Self::CopyLayout => tr!("Copy all charts"),
            Self::CopyWindow => tr!("Copy window"),
            Self::CopySidebar => tr!("Copy sidebar only"),
            Self::SelectPortion => select_portion_label(),
        }
    }

    const fn icon(self) -> Icon {
        match self {
            Self::Take(action) => icon(action),
            Self::CopyLayout => Icon::ChartGrid,
            Self::CopyWindow => Icon::MacWindow,
            Self::CopySidebar => Icon::SidebarRight,
            Self::SelectPortion => Icon::SelectArea,
        }
    }

    const fn pick(self) -> Pick {
        match self {
            Self::Take(action) => Pick::Take(action),
            Self::CopyLayout => Pick::CopyLayout,
            Self::CopyWindow => Pick::CopyWindow,
            Self::CopySidebar => Pick::CopySidebar,
            Self::SelectPortion => Pick::SelectPortion,
        }
    }

    /// Why this row cannot be used now, or `None` when it can.
    fn unavailable(self, menu: &SnapshotMenu) -> Option<String> {
        match self {
            Self::Take(action) => unavailable(action, menu),
            Self::CopySidebar if !menu.sidebar_visible => {
                Some(tr!("Open a sidebar first.").to_owned())
            }
            Self::CopyLayout | Self::CopyWindow | Self::CopySidebar | Self::SelectPortion => menu
                .busy
                .then(|| tr!("A snapshot is already being made.").to_owned()),
        }
    }

    /// Only display active shortcuts for actions that are available in this window.
    fn shortcut(self, menu: &SnapshotMenu) -> Option<String> {
        use crate::ui::shortcut;
        if self.unavailable(menu).is_some() {
            return None;
        }
        match self {
            Self::Take(action) => (menu.shortcut)(action),
            Self::CopyLayout => Some(shortcut::COPY_GRID.label()),
            Self::CopyWindow => Some(shortcut::COPY_WINDOW.label()),
            Self::CopySidebar => Some(shortcut::COPY_SIDEBAR.label()),
            Self::SelectPortion => Some(shortcut::SELECT_PORTION.label()),
        }
        .filter(|s| !s.is_empty())
    }
}

const fn icon(action: SnapshotAction) -> Icon {
    match action {
        SnapshotAction::Download => Icon::Download,
        SnapshotAction::CopyImage => Icon::CopyDoc,
        SnapshotAction::CopyLink => Icon::Link,
        SnapshotAction::OpenInTab => Icon::ArrowUpRightSquare,
        SnapshotAction::ShareOnX => Icon::XLogo,
    }
}

/// Why `action` cannot be used now, or `None` when it can.
fn unavailable(action: SnapshotAction, menu: &SnapshotMenu) -> Option<String> {
    if menu.busy {
        return Some(tr!("A snapshot is already being made.").to_owned());
    }
    action
        .is_hosted()
        .then(|| menu.hosting_unavailable.map(str::to_owned))
        .flatten()
}

/// The menu under the toolbar's camera button `response`, opened by a click on it. Returns the
/// row picked this frame.
pub fn menu(ui: &mut egui::Ui, response: &egui::Response, menu: &SnapshotMenu) -> Option<Pick> {
    let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response));
    let mut picked = None;
    if !(open || response.clicked()) {
        return picked;
    }
    // As wide as the rows and their shortcuts need, worked out only while the menu is open.
    let hints: Vec<Option<String>> = Row::all(menu.multiple)
        .map(|row| row.shortcut(menu))
        .collect();
    let rows: Vec<(&str, Option<&str>)> = Row::all(menu.multiple)
        .zip(&hints)
        .map(|(row, hint)| (row.label(), hint.as_deref()))
        .chain([(tr!("Include sidebar"), None), (configure_label(), None)])
        .collect();
    let popup = kit::menu_popup(response).width(kit::menu_width_for_rows(ui, &rows, 0.0));
    kit::show_popup(response, popup, |ui| {
        kit::menu_scope(ui, 0.0);
        kit::menu_fit_rows(ui, &rows);
        kit::menu_heading(ui, tr!("Chart snapshot"));
        for (row, shortcut) in Row::all(menu.multiple).zip(&hints) {
            if matches!(row, Row::CopyWindow | Row::Take(SnapshotAction::CopyLink)) {
                kit::menu_separator(ui);
            }
            let blocked = row.unavailable(menu);
            let item = kit::menu_row(
                ui,
                kit::MenuRow {
                    icon: Some(row.icon()),
                    shortcut: shortcut.as_deref(),
                    enabled: blocked.is_none(),
                    ..kit::MenuRow::new(row.label())
                },
            );
            if let Some(reason) = &blocked {
                item.on_hover_text(reason);
            } else if item.clicked() {
                picked = Some(row.pick());
                ui.close();
            } else if row == Row::CopyWindow {
                item.on_hover_text(if menu.include_sidebar {
                    tr!("Copies this window with all visible side panels.")
                } else {
                    tr!("Copies this window without the right sidebar.")
                });
            } else if row == Row::CopyLayout {
                item.on_hover_text(if menu.include_sidebar {
                    tr!("Copies all charts with all visible side panels.")
                } else {
                    tr!("Copies the chart grid without toolbars or side panels.")
                });
            }
            if row == Row::CopyWindow {
                let switch = |painter: &egui::Painter, rect: egui::Rect, _| {
                    kit::paint_switch(
                        painter,
                        egui::Rect::from_center_size(rect.center(), egui::vec2(22.0, 13.0)),
                        if menu.include_sidebar { 1.0 } else { 0.0 },
                        false,
                    );
                };
                let toggle = kit::menu_row(
                    ui,
                    kit::MenuRow {
                        glyph: Some(&switch),
                        ..kit::MenuRow::new(tr!("Include sidebar"))
                    },
                )
                .on_hover_text(tr!(
                    "Applies to Copy all charts and Copy window. Includes docked and floating side panels."
                ));
                if toggle.clicked() {
                    picked = Some(Pick::IncludeSidebar(!menu.include_sidebar));
                }
            }
        }
        // Never blocked: it is where a missing host is fixed.
        kit::menu_separator(ui);
        let configure = kit::menu_row(
            ui,
            kit::MenuRow {
                icon: Some(Icon::Sliders),
                ..kit::MenuRow::new(configure_label())
            },
        );
        if configure.clicked() {
            picked = Some(Pick::Configure);
            ui.close();
        }
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Rect, Vec2, vec2};

    fn none(_: SnapshotAction) -> Option<String> {
        None
    }

    #[test]
    fn every_row_has_its_own_icon_and_label() {
        let icons: Vec<_> = Row::all(true).map(Row::icon).collect();
        for (i, a) in icons.iter().enumerate() {
            assert!(icons.iter().skip(i + 1).all(|b| a != b), "{a:?} repeats");
        }
        let labels: Vec<_> = Row::all(true).map(Row::label).collect();
        assert_eq!(
            labels,
            [
                "Download image",
                "Copy selected chart",
                "Copy all charts",
                "Select portion",
                "Copy window",
                "Copy sidebar only",
                "Copy link",
                "Open in new tab",
                "Tweet image"
            ]
        );
    }

    #[test]
    fn the_selection_sits_after_copy_image_and_before_the_hosted_rows() {
        let rows: Vec<_> = Row::all(true).collect();
        assert_eq!(
            rows[..6],
            [
                Row::Take(SnapshotAction::Download),
                Row::Take(SnapshotAction::CopyImage),
                Row::CopyLayout,
                Row::SelectPortion,
                Row::CopyWindow,
                Row::CopySidebar
            ]
        );
        assert!(!Row::all(false).any(|row| row == Row::CopyLayout));
        assert!(rows[6..].iter().all(|row| matches!(
            row,
            Row::Take(action) if action.is_hosted()
        )));
        let actions: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Take(action) => Some(*action),
                _ => None,
            })
            .collect();
        assert_eq!(actions, SnapshotAction::ALL, "every action, in its order");
    }

    #[test]
    fn the_selection_has_no_shortcut_and_waits_only_for_a_snapshot_in_progress() {
        let everything = |_: SnapshotAction| Some("⌥⌘S".to_owned());
        let menu = SnapshotMenu {
            multiple: true,
            sidebar_visible: true,
            include_sidebar: false,
            busy: false,
            working: false,
            hosting_unavailable: Some("Set a host"),
            shortcut: &everything,
        };
        assert_eq!(Row::SelectPortion.shortcut(&menu), None);
        assert_eq!(
            Row::Take(SnapshotAction::Download)
                .shortcut(&menu)
                .as_deref(),
            Some("⌥⌘S"),
            "the other rows keep theirs"
        );
        assert_eq!(
            Row::SelectPortion.unavailable(&menu),
            None,
            "it never uploads, so a missing host does not matter"
        );
        let busy = SnapshotMenu { busy: true, ..menu };
        assert!(Row::SelectPortion.unavailable(&busy).is_some());
    }

    #[test]
    fn only_the_hosted_rows_wait_for_a_host() {
        let menu = SnapshotMenu {
            multiple: true,
            sidebar_visible: true,
            include_sidebar: false,
            busy: false,
            working: false,
            hosting_unavailable: Some("Set a host"),
            shortcut: &none,
        };
        let blocked: Vec<_> = SnapshotAction::ALL
            .into_iter()
            .map(|action| unavailable(action, &menu).is_some())
            .collect();
        assert_eq!(blocked, [false, false, true, true, true]);
        let ready = SnapshotMenu {
            hosting_unavailable: None,
            ..menu
        };
        assert!(
            SnapshotAction::ALL
                .into_iter()
                .all(|action| unavailable(action, &ready).is_none())
        );
    }

    #[test]
    fn every_row_waits_while_a_snapshot_is_made() {
        let menu = SnapshotMenu {
            multiple: true,
            sidebar_visible: true,
            include_sidebar: false,
            busy: true,
            working: false,
            hosting_unavailable: None,
            shortcut: &none,
        };
        assert!(
            SnapshotAction::ALL
                .into_iter()
                .all(|action| unavailable(action, &menu).is_some())
        );
    }

    /// A 27-point camera button, as the toolbar draws one, with the menu under it.
    fn button(ui: &mut egui::Ui, snapshot: &SnapshotMenu) -> Option<Pick> {
        let (_, response) = ui.allocate_exact_size(Vec2::splat(27.0), egui::Sense::click());
        menu(ui, &response, snapshot)
    }

    /// One frame of a button in a row, with the pointer events given: where the button is and
    /// what it reported.
    fn frame(
        ctx: &egui::Context,
        menu: &SnapshotMenu,
        events: Vec<egui::Event>,
    ) -> (Rect, Option<Pick>) {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 400.0),
            )),
            events,
            ..Default::default()
        };
        let (mut rect, mut picked) = (Rect::NOTHING, None);
        let mut out = ctx.run_ui(raw, |ui| {
            ui.horizontal(|ui| {
                let at = ui.next_widget_position();
                picked = button(ui, menu);
                rect = Rect::from_min_size(at, egui::vec2(27.0, 27.0));
            });
        });
        out.textures_delta.clear();
        (rect, picked)
    }

    fn click(position: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos: position,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        vec![
            egui::Event::PointerMoved(position),
            button(true),
            button(false),
        ]
    }

    /// The menu drawn headlessly: its button opens it, and a row is a click away.
    #[test]
    fn the_menu_opens_from_the_button_and_a_click_picks_a_row() {
        let ctx = egui::Context::default();
        let shortcut =
            |action: SnapshotAction| crate::ui::shortcut::snapshot(action).map(|s| s.label());
        let menu = SnapshotMenu {
            multiple: true,
            sidebar_visible: true,
            include_sidebar: false,
            busy: false,
            working: false,
            hosting_unavailable: None,
            shortcut: &shortcut,
        };
        let (button_rect, _) = frame(&ctx, &menu, Vec::new());
        assert!(button_rect.width() > 0.0);
        frame(&ctx, &menu, click(button_rect.center()));
        let (_, picked) = frame(&ctx, &menu, Vec::new());
        assert_eq!(picked, None, "opening the menu picks nothing");
        // The first row sits under the heading, below the button.
        let row = egui::pos2(
            button_rect.left() + 40.0,
            button_rect.bottom() + 6.0 + 24.0 + 12.0,
        );
        let (_, first) = frame(&ctx, &menu, click(row));
        let (_, second) = frame(&ctx, &menu, Vec::new());
        assert_eq!(first.or(second), Some(Pick::Take(SnapshotAction::Download)));
    }

    /// The last row, after the separator, asks for the Snapshots page of Settings, and it works
    /// while a snapshot is being made and when no host is set.
    #[test]
    fn the_last_row_configures_snapshots_even_when_the_others_wait() {
        let ctx = egui::Context::default();
        let menu = SnapshotMenu {
            multiple: true,
            sidebar_visible: true,
            include_sidebar: false,
            busy: true,
            working: false,
            hosting_unavailable: Some("Set a host"),
            shortcut: &none,
        };
        let (button_rect, _) = frame(&ctx, &menu, Vec::new());
        frame(&ctx, &menu, click(button_rect.center()));
        frame(&ctx, &menu, Vec::new());
        // Heading, local and hosted rows, then the separator, each row 24 points tall.
        let row = egui::pos2(
            button_rect.left() + 40.0,
            button_rect.bottom()
                + 6.0
                + 24.0
                + (Row::all(true).count() + 1) as f32 * 24.0
                + 3.0 * 9.0
                + 12.0,
        );
        let (_, first) = frame(&ctx, &menu, click(row));
        let (_, second) = frame(&ctx, &menu, Vec::new());
        assert_eq!(first.or(second), Some(Pick::Configure));
    }

    /// The opened menu, written as PNGs in both themes to look at (rows fit, the new icon reads).
    /// Run by hand: `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib gallery_of_the_snapshot_menu -- --ignored`.
    #[test]
    #[ignore = "writes images for a person to look at"]
    fn gallery_of_the_snapshot_menu() {
        use crate::ui::render_tests::{Screen, gallery_dir};
        use crate::ui::theme::{self, AppTheme};
        if gallery_dir().is_none() {
            return;
        }
        let _theme = theme::RestoreDefaultTheme;
        let shortcut =
            |action: SnapshotAction| crate::ui::shortcut::snapshot(action).map(|s| s.label());
        for (look, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
            let mut screen = Screen::new(vec2(394.0, 425.0));
            theme::apply(&screen.ctx, app_theme);
            let menu_input = SnapshotMenu {
                multiple: true,
                sidebar_visible: true,
                include_sidebar: false,
                busy: false,
                working: false,
                hosting_unavailable: Some("Set a host"),
                shortcut: &shortcut,
            };
            let button = std::cell::Cell::new(Rect::NOTHING);
            let run = |screen: &mut Screen, events| {
                screen.run(events, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, response) =
                            ui.allocate_exact_size(Vec2::splat(27.0), egui::Sense::click());
                        button.set(rect);
                        menu(ui, &response, &menu_input);
                    });
                })
            };
            run(&mut screen, Vec::new());
            run(&mut screen, click(button.get().center()));
            let mut last = None;
            for _ in 0..3 {
                last = Some(run(&mut screen, Vec::new()));
            }
            screen.save(&format!("snapshot-menu-{look}"), last.expect("a frame"));
        }
    }
}
