//! Reading surfaces. Use the same type ramp for how-to steps and ordinary articles.
use super::*;
use egui::{Color32, Rect, Sense, Stroke, pos2};

fn copy_color() -> Color32 {
    theme::text_primary().lerp_to_gamma(theme::text_secondary(), 0.44)
}

pub(super) fn paragraph(ui: &mut Ui, value: &str) {
    ui.add(
        Label::new(kit::text(value, 14.0, kit::REGULAR, copy_color()).line_height(Some(20.0)))
            .wrap(),
    );
}

pub(super) fn title(ui: &mut Ui, heading: &str) {
    let small = ui.available_width() < 420.0;
    let size = if small { 19.0 } else { 22.0 };
    ui.add(
        Label::new(
            kit::text(heading, size, kit::SEMIBOLD, theme::text_primary())
                .line_height(Some(if small { 24.0 } else { 28.0 })),
        )
        .wrap(),
    );
    ui.add_space(if small { 16.0 } else { 20.0 });
}

fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, theme::ink(27)),
    );
}

/// Use columns with explicit reading and alignment order. On narrow screens
/// stack long translations rather than reducing their font to fit.
fn ports(ui: &mut Ui) {
    let width = ui.available_width();
    let titles = [tr!("Platform"), tr!("Paper trading"), tr!("Live trading")];
    let mut widths = [0.0_f32; 3];
    let rows = [
        titles,
        ["IB Gateway", "4002", "4001"],
        ["TWS", "7497", "7496"],
    ];
    for row in rows {
        for (x, text) in row.iter().enumerate() {
            widths[x] = widths[x].max(
                kit::galley(
                    ui,
                    text,
                    13.0,
                    kit::MEDIUM,
                    theme::text_primary(),
                    f32::INFINITY,
                )
                .size()
                .x
                .ceil()
                    + 24.0,
            );
        }
    }
    let required = widths.iter().sum::<f32>();
    let gutter = if width < required { 4.0 } else { 12.0 };
    if width < required {
        for row in &rows[1..] {
            ui.add_space(gutter);
            ui.label(kit::text(
                row[0],
                13.0,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            for i in 1..=2 {
                ui.horizontal_wrapped(|ui| {
                    ui.label(kit::text(
                        titles[i],
                        13.0,
                        kit::REGULAR,
                        theme::text_secondary(),
                    ));
                    ui.label(
                        kit::text(row[i], 13.0, kit::SEMIBOLD, theme::text_primary()).monospace(),
                    );
                });
            }
        }
        return;
    }
    let extra = (width - required) / 3.0;
    for (index, row) in rows.iter().enumerate() {
        let (r, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
        let mut left = r.left();
        if index == 0 {
            ui.painter().rect_filled(r, 4.0, theme::ink(12));
        } else {
            ui.painter()
                .hline(r.x_range(), r.bottom(), Stroke::new(1.0, theme::ink(24)));
        }
        for (i, &value) in row.iter().enumerate() {
            let span = widths[i] + extra;
            let ink = if index == 0 {
                theme::text_secondary()
            } else {
                theme::text_primary()
            };
            let text = kit::galley(
                ui,
                value,
                if index == 0 { 12.0 } else { 13.0 },
                kit::MEDIUM,
                ink,
                span,
            );
            let x = if i == 0 {
                left + gutter
            } else {
                left + (span - text.size().x) / 2.0
            };
            ui.painter()
                .galley(pos2(x, r.center().y - text.size().y / 2.0), text, ink);
            left += span;
        }
    }
}

pub(super) fn gateway(ui: &mut Ui, text: &str) {
    let labels = [
        tr!("Enable read-only access"),
        tr!("Match the port"),
        tr!("Test the connection"),
    ];
    for (index, line) in text.lines().enumerate() {
        if index > 0 {
            ui.add_space(20.0);
        }
        let Some(label) = labels.get(index) else {
            paragraph(ui, line);
            continue;
        };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.allocate_ui(vec2(20.0, 20.0), |ui| {
                ui.label(
                    kit::text(
                        format!("{:02}", index + 1),
                        13.0,
                        kit::MEDIUM,
                        theme::text_secondary(),
                    )
                    .monospace()
                    .line_height(Some(20.0)),
                );
            });
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(
                    Label::new(
                        kit::text(*label, 15.0, kit::SEMIBOLD, theme::text_primary())
                            .line_height(Some(20.0)),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                paragraph(ui, line);
                if index == 1 {
                    ui.add_space(12.0);
                    ports(ui);
                }
            });
        });
    }
}

pub(super) fn actions(ui: &mut Ui, goal: Action, docs: Option<&str>) -> Option<Action> {
    let label = match goal {
        Action::Settings(_) => tr!("Open Settings"),
        Action::SecSettings => tr!("Set up SEC EDGAR"),
        Action::DeviceSync => tr!("Device sync"),
        Action::Screener => tr!("Screener"),
        Action::Symbol(_) => tr!("Search symbol"),
        Action::ChartSettings => tr!("Chart settings"),
        Action::Calendar => tr!("Open calendar"),
        Action::Shortcuts => tr!("Edit shortcuts"),
        Action::Templates => tr!("Templates"),
        Action::AskForPosts => tr!("Ask before loading X previews"),
    };
    let mut action = None;
    let width = ui.available_width();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(16.0, 8.0);
        if kit::sheet_button_width(ui, label, true) + 12.0 > width {
            if ui
                .add(
                    Label::new(
                        kit::text(label, 14.0, kit::MEDIUM, theme::text_primary()).underline(),
                    )
                    .wrap()
                    .sense(Sense::click()),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                action = Some(goal);
            }
        } else if kit::large_prominent_button(ui, label, true, 0.0).clicked() {
            action = Some(goal);
        }
        if let Some(url) = docs {
            let doc = tr!("Documentation");
            let galley = kit::galley(
                ui,
                doc,
                13.0,
                kit::MEDIUM,
                theme::text_secondary(),
                width - 20.0,
            );
            let (r, click) =
                ui.allocate_exact_size(vec2(galley.size().x + 20.0, 32.0), Sense::click());
            let click = crate::ui::accessibility::label(click, doc)
                .on_hover_text(url)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let ink = if click.hovered() || click.has_focus() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            };
            ui.painter().hline(
                r.left()..=r.left() + galley.size().x,
                r.center().y + galley.size().y / 2.0,
                Stroke::new(1.0, ink),
            );
            ui.painter().galley(
                r.left_center() - vec2(0.0, galley.size().y / 2.0),
                galley,
                ink,
            );
            icons::paint(
                ui.painter(),
                Rect::from_center_size(r.right_center() - vec2(6.0, 0.0), vec2(12.0, 12.0)),
                Icon::ArrowUpRight,
                ink,
            );
            if click.clicked() {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            }
        }
    });
    action
}

/// Use the same bindings as the toolbar. Long labels wrap before the key column.
pub(super) fn shortcuts(ui: &mut Ui) {
    use crate::ui::shortcut as keys;
    let section = |ui: &mut Ui, text| {
        ui.add_space(18.0);
        ui.label(kit::text(text, 14.0, kit::SEMIBOLD, theme::text_primary()));
        ui.add_space(6.0);
        rule(ui);
    };
    let row = |ui: &mut Ui, name: &str, binding: keys::Shortcut| {
        let keys = binding.label();
        if keys.is_empty() {
            return;
        }
        let width = ui.available_width();
        let cap = kit::galley(
            ui,
            &keys,
            12.0,
            kit::MEDIUM,
            theme::text_primary(),
            f32::INFINITY,
        );
        let key_width = (cap.size().x + 14.0).ceil().max(32.0);
        let label = kit::galley(
            ui,
            name,
            13.0,
            kit::REGULAR,
            copy_color(),
            (width - key_width - 12.0).max(48.0),
        );
        let height = (label.size().y + 12.0).max(32.0);
        let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let key = Rect::from_center_size(
            pos2(r.right() - key_width * 0.5, r.center().y),
            vec2(key_width, 22.0),
        );
        let start = pos2(r.left(), r.center().y - label.size().y * 0.5);
        ui.painter().galley(start, label, copy_color());
        ui.painter().rect_filled(key, 4.0, theme::ink(18));
        ui.painter()
            .galley(key.center() - cap.size() * 0.5, cap, theme::text_primary());
    };
    let entries = keys::custom::entries();
    // Show the same commands and assignments as Settings. Omit unassigned
    // actions and keep the most frequently consulted tools near the top.
    for group in [
        tr!("Drawings"),
        tr!("Snapshots"),
        tr!("Charts"),
        tr!("Navigation"),
        tr!("Replay"),
        tr!("Watchlist"),
        tr!("Trading"),
    ] {
        let mut heading = false;
        for entry in entries.iter().filter(|entry| entry.group == group) {
            if entry.shortcut.label().is_empty() {
                continue;
            }
            if !heading {
                section(ui, group);
                heading = true;
            }
            row(ui, entry.title, entry.shortcut);
        }
    }
    section(ui, tr!("Stock screener"));
    row(ui, tr!("New screen"), keys::NEW_SCREEN);
    row(ui, tr!("Save screen"), keys::SAVE);
    row(ui, tr!("Add filter"), keys::FIND_FILTER);
    row(ui, tr!("Add column"), keys::ADD_COLUMN);
    row(ui, tr!("Maximize"), keys::MAXIMIZE_SCREEN);
    section(ui, tr!("Tabs"));
    row(ui, tr!("Save layout"), keys::SAVE);
    row(ui, tr!("Undo"), keys::UNDO);
    row(ui, tr!("Redo"), keys::REDO);
    row(ui, tr!("New tab"), keys::NEW_TAB);
    row(ui, tr!("Close Tab"), keys::CLOSE_TAB);
    row(ui, tr!("Restart Local Charts"), keys::RESTART_APP);
    if crate::build_info::WINDOW_CLOSE_EXITS {
        row(ui, tr!("Exit Local Charts"), keys::EXIT_DESKTOP);
    }
}

impl Help {
    pub(super) fn related(&mut self, ui: &mut Ui) {
        use Topic::*;
        let links = match self.chosen {
            Ibkr => [Diagnostics, Missing],
            Alpaca | Yahoo | Massive | Schwab | SecEdgar => [Feeds, Missing],
            Sessions => [Feeds, Missing],
            Layout => [Sessions, Templates],
            DeviceSync => [Layout, Privacy],
            Privacy if crate::platform::has_device_sync() => [DeviceSync, Capture],
            Studies => [Templates, Sessions],
            Templates => [Studies, Layout],
            Scan => [Layout, Missing],
            Paste => [Privacy, Shortcuts],
            Shortcuts => [Capture, Layout],
            Capture => [Shortcuts, Privacy],
            Calendar => [Sessions, Shortcuts],
            Missing => [Diagnostics, Sessions],
            Diagnostics => [Ibkr, Missing],
            Feeds | Privacy => return,
        };
        let names = links.map(|next| {
            if next == Diagnostics && self.chosen == Ibkr {
                tr!("Gateway activity")
            } else {
                next.name()
            }
        });
        // Keep the shortcuts, including Gateway activity, within reach below
        // the setup steps. On narrow windows use full-width navigation rows.
        let heading = tr!("Related topics");
        let width = |s: &str| {
            kit::galley(
                ui,
                s,
                13.0,
                kit::MEDIUM,
                theme::text_secondary(),
                f32::INFINITY,
            )
            .size()
            .x
        };
        if width(heading) + width(names[0]) + width(names[1]) + 48.0 < ui.available_width() {
            ui.add_space(16.);
            rule(ui);
            ui.add_space(10.);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.;
                ui.label(kit::text(
                    heading,
                    12.,
                    kit::SEMIBOLD,
                    theme::text_secondary(),
                ));
                for (next, name) in links.into_iter().zip(names) {
                    let label = Label::new(
                        kit::text(name, 13., kit::MEDIUM, theme::text_secondary()).underline(),
                    )
                    .sense(Sense::click());
                    if ui
                        .add(label)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.visit(next);
                    }
                }
            });
            return;
        }
        ui.add_space(24.0);
        rule(ui);
        ui.add_space(12.0);
        ui.label(kit::text(
            heading,
            12.0,
            kit::SEMIBOLD,
            theme::text_secondary(),
        ));
        ui.add_space(4.0);
        for (next, label) in links.into_iter().zip(names) {
            let (r, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
            let response = crate::ui::accessibility::label(response, label)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let hover = response.hovered() || response.has_focus();
            if hover {
                ui.painter()
                    .rect_filled(r.expand2(vec2(8.0, 0.0)), 5.0, theme::ink(12));
            }
            let ink = if hover {
                theme::text_primary()
            } else {
                copy_color()
            };
            let name = kit::galley_fitted(ui, label, 14.0, kit::MEDIUM, ink, r.width() - 24.0);
            ui.painter()
                .galley(r.left_center() - vec2(0.0, name.size().y / 2.0), name, ink);
            icons::paint(
                ui.painter(),
                Rect::from_center_size(r.right_center() - vec2(8.0, 0.0), vec2(12.0, 12.0)),
                Icon::ChevronRight,
                theme::text_secondary(),
            );
            if response.clicked() {
                self.visit(next);
            }
        }
    }
}
