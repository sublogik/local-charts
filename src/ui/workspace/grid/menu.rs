//! The toolbar's chart grid menu. Each row offers arrangements of the same chart count.

use crate::i18n::{tr, tr_n};
use crate::model::ChartSyncSettings;
use crate::model::panel::desk::DeskPreset;
use crate::model::panel::{PanelKind, RightSlotSpan};
use crate::ui::icons::Icon;
use crate::ui::kit;
use crate::ui::theme;
use crate::ui::workspace::link_charts;
use eframe::egui::{self, Color32, Rect, Response, Sense, Stroke, Ui, Vec2, vec2};
use local_charts_chart_core::grid;

const ROW_HEIGHT: f32 = kit::MENU_ROW_HEIGHT + 5.0;

/// What the menu needs of the tab.
#[derive(Clone, Debug)]
pub struct GridMenu {
    /// The preset the grid is in, if it is in one.
    pub current: Option<grid::Preset>,
    /// The most charts a preset may ask for.
    pub most: usize,
    /// `None` with fewer than two market charts: there is nothing to link.
    pub link: Option<Linking>,
    /// A panel can also go on top of the chart in use.
    pub can_stack: bool,
    /// `Some(active)` when the grid's right-hand column has two stacked rows (e.g. a ten-chart
    /// 5×2 grid or any `N×2` grid), offering quick 1-cell and 2-cell placement for any panel tool.
    pub right_slot: Option<Option<(PanelKind, RightSlotSpan)>>,
}

/// What the link column shows.
#[derive(Clone, Debug)]
pub struct Linking {
    pub sync: ChartSyncSettings,
    /// Charts that cannot take part in time linking, by title.
    pub excluded: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pick {
    Preset(grid::Preset),
    /// One of the 4 curated Trading Desk starting layouts.
    Desk(DeskPreset),
    Sync(ChartSyncSettings),
    /// A panel in a place of its own.
    Panel(&'static PanelKind),
    /// A panel on top of the chart in use.
    Stack(&'static PanelKind),
    /// Place any panel in the top-right or both right-hand slots, or restore original charts (`None`).
    RightSlot(Option<(&'static PanelKind, RightSlotSpan)>),
}

/// Draws the menu hanging off `response`, and returns what was picked. A preset ends the menu; a
/// switch leaves it open.
pub fn show(ui: &Ui, response: &Response, menu: &GridMenu) -> Option<Pick> {
    // The button is drawn every frame: measure only once the menu is wanted.
    let id = egui::Popup::default_response_id(response);
    if !response.clicked() && !egui::Popup::is_id_open(ui.ctx(), id) {
        return None;
    }
    let labels =
        grid::PRESETS.map(|preset| tr_n!(preset.charts(), "{count} chart", "{count} charts"));
    let widest = labels
        .iter()
        .map(|t| {
            kit::galley(
                ui,
                t,
                kit::size::SUBHEADLINE,
                kit::MEDIUM,
                theme::text_primary(),
                f32::INFINITY,
            )
            .size()
            .x
        })
        .fold(0.0_f32, f32::max);
    let label_width = widest.ceil() + 15.0;
    let choices = grid::PRESET_GROUPS
        .iter()
        .map(|group| group.len())
        .max()
        .unwrap_or(1);
    let right_slot_width = if menu.right_slot.is_some() {
        let rows = [
            (tr!("Top-right slot"), None),
            (tr!("Both right-hand slots"), None),
            (tr!("Restore original charts"), None),
        ];
        kit::menu_width_for_rows(ui, &rows, 0.0) + 18.0
    } else {
        0.0
    };
    let desk_rows: Vec<(&str, Option<&str>)> = DeskPreset::ALL
        .into_iter()
        .map(|preset| (preset.title(), None))
        .collect();
    let desk_width = kit::menu_width_for_rows(ui, &desk_rows, 0.0);
    let width = (label_width + choices as f32 * 33.0 + 4.0)
        .max(link_charts::width(ui))
        .max(right_slot_width)
        .max(desk_width)
        .min((ui.ctx().content_rect().width() - 32.0).max(label_width + 200.0));
    let popup = kit::menu_popup(response)
        .align(egui::RectAlign::BOTTOM)
        .gap(4.0)
        .width(width + kit::MENU_FRAME_MARGIN);
    let mut pick = None;
    kit::show_popup(response, popup, |ui| {
        ui.set_width(width);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let room = (ui.ctx().content_rect().bottom() - response.rect.bottom() - 28.0).max(160.0);
        // A popup initially reserves egui's default 400 pt window. Give its scroll viewport
        // the actual available height so sync controls are clickable on a tall display.
        ui.set_max_height(room);
        egui::ScrollArea::vertical()
            .max_height(room)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(width);
                if let Some(active) = &menu.right_slot {
                    kit::menu_heading(ui, tr!("Right-hand slots"));
                    let panel_titles: Vec<&str> =
                        PanelKind::OFFERED.iter().map(PanelKind::title).collect();
                    for (span, icon, label) in [
                        (RightSlotSpan::TopRight, Icon::ChartGrid, tr!("Top-right slot")),
                        (
                            RightSlotSpan::BothRight,
                            Icon::Maximize,
                            tr!("Both right-hand slots"),
                        ),
                    ] {
                        let is_span = active.as_ref().is_some_and(|(_, s)| *s == span);
                        kit::menu_submenu(
                            ui,
                            kit::MenuRow {
                                icon: Some(icon),
                                current: is_span,
                                ..kit::MenuRow::new(label)
                            },
                            0.0,
                            |ui| {
                                kit::menu_fit(ui, &panel_titles);
                                for kind in PanelKind::OFFERED {
                                    let checked = active
                                        .as_ref()
                                        .is_some_and(|(k, s)| k == kind && *s == span);
                                    if kit::menu_row(
                                        ui,
                                        kit::MenuRow {
                                            icon: Some(crate::ui::panel::icon(kind)),
                                            checked,
                                            ..kit::MenuRow::new(kind.title())
                                        },
                                    )
                                    .clicked()
                                    {
                                        pick = Some(Pick::RightSlot(Some((kind, span))));
                                        ui.close();
                                    }
                                }
                            },
                        );
                    }
                    if active.is_some()
                        && kit::menu_item(
                            ui,
                            Icon::ResetView,
                            tr!("Restore original charts"),
                            true,
                            false,
                        )
                    {
                        pick = Some(Pick::RightSlot(None));
                        ui.close();
                    }
                    kit::menu_separator(ui);
                }
                let pitch = ((width - label_width - 4.0) / choices as f32).min(33.0);
                for (idx, (options, label)) in
                    grid::PRESET_GROUPS.into_iter().zip(labels).enumerate()
                {
                    // Nothing here to arrange yet.
                    if menu.most == 0 {
                        break;
                    }
                    let default = grid::PRESETS[idx];
                    let active = default.charts() <= menu.most;
                    let (row, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
                    if idx > 0 {
                        ui.painter().hline(
                            row.x_range(),
                            row.top(),
                            Stroke::new(1.0, theme::separator()),
                        );
                    }
                    let label_area = Rect::from_min_size(row.min, vec2(label_width, ROW_HEIGHT));
                    let title = ui.interact(
                        label_area,
                        response.id.with(("preset-default", idx)),
                        Sense::click(),
                    );
                    title.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, active, &label)
                    });
                    let ink = if !active {
                        theme::text_tertiary()
                    } else if title.hovered() || menu.current.is_some_and(|p| options.contains(&p))
                    {
                        theme::text_primary()
                    } else {
                        theme::text_secondary()
                    };
                    let text = kit::galley(
                        ui,
                        &label,
                        kit::size::SUBHEADLINE,
                        kit::MEDIUM,
                        ink,
                        f32::INFINITY,
                    );
                    ui.painter().galley(
                        egui::pos2(row.left() + 6.0, row.center().y - text.size().y / 2.0),
                        text,
                        ink,
                    );
                    if active && title.clicked() {
                        pick = Some(Pick::Preset(default));
                        ui.close();
                    }
                    for (n, &preset) in options.iter().enumerate() {
                        let at = row.min + vec2(label_width + n as f32 * pitch, 0.0);
                        let area = Rect::from_min_size(at, vec2(pitch, ROW_HEIGHT));
                        let hit =
                            ui.interact(area, response.id.with(("preset", idx, n)), Sense::click());
                        let selected = menu.current == Some(preset);
                        let description = format!("{} · {}", label, n + 1);
                        hit.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                active,
                                selected,
                                &description,
                            )
                        });
                        let hot = active && (hit.hovered() || hit.has_focus());
                        if hot || selected {
                            ui.painter().rect_filled(
                                area.shrink(2.0),
                                4.0,
                                if selected {
                                    theme::selected_plate()
                                } else {
                                    kit::primary(0.09)
                                },
                            );
                        }
                        let color = if selected {
                            theme::on_selected_plate()
                        } else if hot {
                            theme::text_primary()
                        } else if active {
                            theme::text_secondary()
                        } else {
                            theme::text_tertiary()
                        };
                        preset_glyph(
                            ui.painter(),
                            Rect::from_center_size(area.center(), vec2(pitch - 10.0, 17.0)),
                            preset,
                            color,
                        );
                        if active && hit.clicked() {
                            pick = Some(Pick::Preset(preset));
                            ui.close();
                        }
                    }
                }
                if let Some(link) = &menu.link {
                    kit::menu_separator(ui);
                    let column =
                        ui.vertical(|ui| link_charts::show(ui, link.sync, &link.excluded, width));
                    if let Some(sync) = column.inner {
                        pick = Some(Pick::Sync(sync));
                    }
                }
                if menu.most > 0 || menu.link.is_some() {
                    kit::menu_separator(ui);
                }
                kit::menu_heading(ui, tr!("Desk layouts"));
                for preset in DeskPreset::ALL {
                    let icon = match preset {
                        DeskPreset::OptionsDesk => Icon::ChainLinked,
                        DeskPreset::ActiveTrading => Icon::Screener,
                        DeskPreset::FuturesMacro => Icon::Calendar,
                        DeskPreset::MultiChartFocus => Icon::ChartGrid,
                    };
                    let row = kit::menu_row(
                        ui,
                        kit::MenuRow {
                            icon: Some(icon),
                            ..kit::MenuRow::new(preset.title())
                        },
                    )
                    .on_hover_text(preset.subtitle());
                    if row.clicked() {
                        pick = Some(Pick::Desk(preset));
                        ui.close();
                    }
                }
                kit::menu_separator(ui);
                kit::menu_heading(ui, tr!("Add panel"));
                if let Some(kind) = crate::ui::panel::bar::kinds(ui) {
                    pick = Some(Pick::Panel(kind));
                }
                if menu.can_stack {
                    kit::menu_heading(ui, tr!("Stack on this chart"));
                    ui.push_id("stack", |ui| {
                        if let Some(kind) = crate::ui::panel::bar::kinds(ui) {
                            pick = Some(Pick::Stack(kind));
                        }
                    });
                }
            });
    });
    pick
}

fn preset_glyph(painter: &egui::Painter, rect: Rect, preset: grid::Preset, color: Color32) {
    let stroke = Stroke::new(crate::ui::icons::STROKE_SCALE, color);
    painter.rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
    let (width, height) = if preset.horizontal() {
        (rect.height(), rect.width())
    } else {
        (rect.width(), rect.height())
    };
    let point = |x, y| {
        rect.min
            + if preset.horizontal() {
                vec2(y, x)
            } else {
                vec2(x, y)
            }
    };
    let columns = grid::spans(width, &preset.column_shares());
    for (&(from, to), &rows) in columns.iter().zip(preset.rows()) {
        if from > 0.0 {
            painter.line_segment([point(from, 0.0), point(from, height)], stroke);
        }
        for n in 1..rows {
            let y = height * n as f32 / rows as f32;
            painter.line_segment([point(from, y), point(to, y)], stroke);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Pos2, Shape};

    /// A button that owns the menu, and where each text was drawn in the last frame.
    struct Rig {
        ctx: egui::Context,
        time: f64,
        menu: GridMenu,
        button: Pos2,
        /// Where the open menu was drawn.
        popup: Option<Rect>,
        words: Vec<(String, Pos2)>,
    }

    impl Rig {
        fn new(link: Option<Linking>) -> Self {
            Self {
                ctx: egui::Context::default(),
                time: 0.0,
                menu: GridMenu {
                    current: None,
                    most: 16,
                    link,
                    can_stack: true,
                    right_slot: None,
                },
                button: Pos2::ZERO,
                popup: None,
                words: Vec::new(),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Option<Pick> {
            self.time += 0.1;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (menu, mut pick, mut button) = (self.menu.clone(), None, Pos2::ZERO);
            let mut popup = None;
            let mut output = self.ctx.clone().run_ui(raw, |ui| {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.add_space(600.0);
                    let response = ui.button("grid");
                    button = response.rect.center();
                    pick = show(ui, &response, &menu).or(pick);
                    let id = egui::Popup::default_response_id(&response);
                    popup = ui.ctx().memory(|memory| memory.area_rect(id));
                });
            });
            output.textures_delta.clear();
            self.button = button;
            self.popup = popup;
            self.words = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    Shape::Text(text) => Some((
                        text.galley.text().to_owned(),
                        text.pos + text.galley.size() / 2.0,
                    )),
                    _ => None,
                })
                .collect();
            pick
        }

        fn click(&mut self, at: Pos2) -> Option<Pick> {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            let mut pick = self.frame(vec![egui::Event::PointerMoved(at)]);
            pick = self.frame(vec![button(true)]).or(pick);
            pick = self.frame(vec![button(false)]).or(pick);
            for _ in 0..3 {
                pick = self.frame(Vec::new()).or(pick);
            }
            pick
        }

        fn open(&mut self) {
            self.frame(Vec::new());
            assert_eq!(self.click(self.button), None, "opening picks nothing");
        }

        fn at(&self, word: &str) -> Option<Pos2> {
            self.words
                .iter()
                .find(|(text, _)| text == word)
                .map(|&(_, at)| at)
        }
    }

    fn linking() -> Linking {
        Linking {
            sync: ChartSyncSettings::default(),
            excluded: Vec::new(),
        }
    }

    #[test]
    fn the_link_switches_stand_below_the_presets_and_leave_the_menu_open() {
        let mut rig = Rig::new(Some(linking()));
        rig.open();
        let preset = rig.at("4 charts").expect("the presets");
        let switch = rig.at("Sync zoom level").expect("the link column");
        assert!(switch.y > preset.y);

        let mut wanted = ChartSyncSettings::default();
        wanted.horizontal_zoom = !wanted.horizontal_zoom;
        assert_eq!(rig.click(switch), Some(Pick::Sync(wanted)));
        assert!(rig.at("4 charts").is_some(), "still open");

        let preset_pick = Pick::Preset(grid::PRESETS[3]);
        assert_eq!(rig.click(preset), Some(preset_pick));
        assert!(rig.at("4 charts").is_none(), "a preset ends the menu");
    }

    #[test]
    fn a_tab_with_nothing_to_link_has_only_the_presets() {
        let mut rig = Rig::new(None);
        rig.open();
        assert!(rig.at("4 charts").is_some());
        assert_eq!(rig.at("Sync zoom level"), None);
    }

    #[test]
    fn the_menu_hangs_centred_under_its_button() {
        let mut rig = Rig::new(Some(linking()));
        rig.open();
        let popup = rig.popup.expect("open");
        assert!(
            (popup.center().x - rig.button.x).abs() <= 1.0,
            "{popup:?} under {:?}",
            rig.button
        );
    }

    #[test]
    fn all_layouts_come_before_the_link_switches() {
        let mut rig = Rig::new(Some(linking()));
        rig.open();
        let heading = rig.at("Link charts").expect("the link heading");
        let note = rig
            .at("Vertical scales remain independent.")
            .expect("the note");
        let first = rig.at("1 chart").expect("the first preset");
        let last = rig.at("16 charts").expect("the last preset");
        assert!(first.y < last.y && last.y < heading.y && heading.y < note.y);
        let eight = rig.at("8 charts").unwrap();
        assert_eq!(rig.click(eight), Some(Pick::Preset(grid::PRESETS[7])));
    }
}
