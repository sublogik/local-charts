//! The indicator legend, Object tree and template editor share the same inputs.
use crate::i18n::tr;
use crate::model::chart::kind::{LineDash, Rgba};
use crate::model::forecast::style::{MAX_ROW_TICKS, ProfileVolume, RowsLayout};
use crate::model::forecast::volume_profile::MAX_ROWS;
use crate::model::indicators::{VisibleProfile, profile::LevelLine};
mod library;
use crate::model::indicators::native::NativeStyle;
use crate::model::{
    BuiltIn, EMA_PERIODS, IndicatorConfig, VOLUME_FOLLOW_ALPHA, Visibility, VisibilityRow,
};
use crate::ui::chart::{canvas, scope::Selection, settings::style::number_field_sized};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, size};
use crate::ui::theme;
use eframe::egui::{self, Align, Color32, Id, Layout, RectAlign, Sense, Stroke, Ui, vec2};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProfilePage {
    #[default]
    Inputs,
    Style,
    Visibility,
    Charts,
    Presets,
}

pub(crate) struct ProfilePanel {
    pub library: library::Library,
    pub original: NativeStyle,
    pub candles: ([u8; 3], [u8; 3]),
    pub page: ProfilePage,
    pub docked: bool,
    pub copy_all: bool,
}

const ROW: f32 = 30.;
const GAP: f32 = 8.;

fn row(ui: &mut Ui, label: &str, width: f32, control: impl FnOnce(&mut Ui)) {
    let room = ui.available_width() - width - GAP;
    let text = kit::text(label, size::BODY, kit::REGULAR, theme::text_primary());
    if room < 72. {
        ui.add(egui::Label::new(text).wrap());
        ui.horizontal(|ui| ui.with_layout(Layout::right_to_left(Align::Center), control));
        return;
    }
    ui.horizontal(|ui| {
        ui.set_min_height(ROW);
        ui.spacing_mut().item_spacing.x = GAP;
        ui.allocate_ui_with_layout(
            vec2(room, ROW),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add(egui::Label::new(text).wrap());
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), control);
    });
}

fn divide(ui: &mut Ui) {
    ui.add_space(6.);
    kit::divider(ui);
    ui.add_space(6.);
}

fn toggle(ui: &mut Ui, label: &str, value: &mut bool) {
    row(ui, label, 40., |ui| {
        kit::switch(ui, value, label);
    });
}

fn swatch(ui: &mut Ui, label: &str, color: &mut Rgba) {
    if let Some(new) = kit::color_well(
        ui,
        vec2(38., 22.),
        label,
        *color,
        egui::color_picker::Alpha::OnlyBlend,
    ) {
        *color = new;
    }
}

/// The two menu triggers and the two integer fields occupy the same column.
fn inputs(ui: &mut Ui, id: Id, p: &mut VisibleProfile) {
    let layouts = RowsLayout::ALL.map(|l| l.label().to_owned());
    let volumes = ProfileVolume::ALL.map(|v| v.label().to_owned());
    let width = kit::fitted_picker_width(ui, 140., &layouts)
        .max(kit::fitted_picker_width(ui, 140., &volumes))
        .min((ui.available_width() - 85.).max(100.));
    let mut layout = p.layout;
    row(ui, tr!("Rows layout"), width, |ui| {
        let index = RowsLayout::ALL
            .iter()
            .position(|l| *l == p.layout)
            .unwrap_or(0);
        if let Some(i) = kit::menu_picker(ui, width, &layouts, index, true) {
            layout = RowsLayout::ALL[i];
        }
    });
    let (number, max, key) = match p.layout {
        RowsLayout::Rows => (&mut p.rows, MAX_ROWS, "rows"),
        RowsLayout::Ticks => (&mut p.ticks, MAX_ROW_TICKS, "ticks"),
    };
    row(ui, tr!("Row size"), width, |ui| {
        if let Some(n) = number_field_sized(
            ui,
            id.with(key),
            f64::from(*number),
            1.,
            1.0..=f64::from(max),
            0,
            width - 42.,
        ) {
            *number = n.round() as u32;
        }
    });
    p.layout = layout;
    row(ui, tr!("Volume"), width, |ui| {
        let index = ProfileVolume::ALL
            .iter()
            .position(|v| *v == p.volume)
            .unwrap_or(0);
        if let Some(i) = kit::menu_picker(ui, width, &volumes, index, true) {
            p.volume = ProfileVolume::ALL[i];
        }
    });
    row(ui, tr!("Value area volume (%)"), width, |ui| {
        if let Some(n) = number_field_sized(
            ui,
            id.with("area"),
            f64::from(p.value_area),
            1.,
            0.0..=100.,
            0,
            width - 42.,
        ) {
            p.value_area = n.round() as u8;
        }
    });
    if p.layout == RowsLayout::Ticks {
        ui.add_space(6.);
        super::view::subtle(ui, tr!("Uses the feed’s price step when available. Rows expand to keep the profile within {count} rows.",count=MAX_ROWS).as_str());
    }
}

fn line_row(ui: &mut Ui, label: &str, line: &mut LevelLine) {
    row(ui, label, 164., |ui| {
        kit::switch(ui, &mut line.visible, label);
        let (rect, button) = ui.allocate_exact_size(vec2(56., 22.), Sense::click());
        let color = theme::text_secondary();
        ui.painter().rect(
            rect,
            5.,
            if button.hovered() {
                theme::ink(18)
            } else {
                Color32::TRANSPARENT
            },
            Stroke::new(1., theme::ink(32)),
            egui::StrokeKind::Inside,
        );
        canvas::horizontal(
            ui.painter(),
            (rect.left() + 7., rect.right() - 7.),
            rect.center().y,
            canvas::LineStyle {
                stroke: Stroke::new(f32::from(line.width.clamp(1, 4)), color),
                dash: line.dash,
            },
        );
        let button = button
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tr!("Line style"));
        let labels = LineDash::ALL.map(crate::model::labels::line_dash);
        let widths = ["1 px", "2 px", "3 px", "4 px"];
        let rows: Vec<_> = labels.into_iter().chain(widths).collect();
        kit::fitted_menu(ui, &button, RectAlign::BOTTOM_END, &rows, |ui| {
            for (dash, title) in LineDash::ALL.into_iter().zip(labels) {
                if kit::menu_row(
                    ui,
                    kit::MenuRow {
                        checked: dash == line.dash,
                        ..kit::MenuRow::new(title)
                    },
                )
                .clicked()
                {
                    line.dash = dash;
                    ui.close();
                }
            }
            kit::menu_separator(ui);
            for (n, title) in (1..=4).zip(widths) {
                if kit::menu_row(
                    ui,
                    kit::MenuRow {
                        checked: n == line.width,
                        ..kit::MenuRow::new(title)
                    },
                )
                .clicked()
                {
                    line.width = n;
                    ui.close();
                }
            }
        });
        swatch(ui, label, &mut line.color);
    });
}

fn fills(ui: &mut Ui, p: &mut VisibleProfile, area: bool) {
    let label = if area {
        tr!("Value area")
    } else {
        tr!("Volume")
    };
    let both = p.volume != ProfileVolume::Total;
    let up = if area {
        tr!("Value area up")
    } else {
        tr!("Up volume")
    };
    let down = if area {
        tr!("Value area down")
    } else {
        tr!("Down volume")
    };
    let mut a = p.fill(true, area);
    let mut b = p.fill(false, area);
    row(ui, label, if both { 144. } else { 48. }, |ui| {
        if both {
            swatch(ui, down, &mut b);
            ui.add_space(25.);
        }
        swatch(ui, up, &mut a);
    });
    if a != p.fill(true, area) {
        p.set_fill(true, area, a);
    }
    if b != p.fill(false, area) {
        p.set_fill(false, area, b);
    }
}

fn style(ui: &mut Ui, id: Id, p: &mut VisibleProfile) {
    toggle(ui, tr!("Volume profile"), &mut p.histogram);
    ui.add_enabled_ui(p.histogram, |ui| {
        row(ui, tr!("Values"), 100., |ui| {
            kit::switch(ui, &mut p.values, tr!("Values"));
            swatch(ui, tr!("Text color"), &mut p.text_color);
        });
        row(ui, tr!("Width (%)"), 130., |ui| {
            if let Some(n) = number_field_sized(
                ui,
                id.with("width"),
                f64::from(p.width),
                1.,
                5.0..=100.,
                0,
                66.,
            ) {
                p.width = n.round() as u8;
            }
        });
        let side = [
            kit::Segment::new(false, tr!("Left")),
            kit::Segment::new(true, tr!("Right")),
        ];
        row(ui, tr!("Placement"), kit::segments_width(ui, &side), |ui| {
            if let Some(side) = kit::segments(ui, id.with("side"), &side, p.right, true) {
                p.right = side;
            }
        });
        if p.volume != ProfileVolume::Total {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let right = ui.max_rect().right();
                    let (bounds, _) = ui.allocate_exact_size(vec2(117., 18.), Sense::hover());
                    for (text, offset) in [(tr!("Up"), 90.), (tr!("Down"), 19.)] {
                        let galley = kit::galley(
                            ui,
                            text,
                            size::CALLOUT,
                            kit::REGULAR,
                            theme::text_secondary(),
                            67.,
                        );
                        ui.painter().galley(
                            egui::pos2(
                                right - offset - galley.size().x * 0.5,
                                bounds.center().y - galley.size().y / 2.,
                            ),
                            galley,
                            Color32::WHITE,
                        );
                    }
                });
            });
        }
        fills(ui, p, false);
        fills(ui, p, true);
    });
    divide(ui);
    line_row(ui, tr!("Value area high"), &mut p.vah);
    line_row(ui, tr!("Value area low"), &mut p.val);
    let mut poc = p.poc_line();
    line_row(ui, tr!("Point of control"), &mut poc);
    p.poc = poc.visible;
    p.poc_color = poc.color;
    p.poc_width = poc.width;
    p.poc_dash = poc.dash;
    line_row(ui, tr!("Developing POC"), &mut p.developing_poc);
    line_row(ui, tr!("Developing VA"), &mut p.developing_va);
    divide(ui);
    toggle(ui, tr!("Labels on price scale"), &mut p.axis_labels);
    toggle(ui, tr!("Values in status line"), &mut p.status_values);
    toggle(ui, tr!("Inputs in status line"), &mut p.status_inputs);
}

fn visibility(ui: &mut Ui, p: &mut VisibleProfile) {
    if kit::sheet_button(ui, tr!("All timeframes"), false, !p.visibility.is_all()).clicked() {
        p.visibility = Visibility::ALL;
    }
    divide(ui);
    for choice in VisibilityRow::ALL {
        let mut on = p.visibility.shows_row(choice);
        let locked = on && p.visibility.with_row(choice, false) == p.visibility;
        ui.add_enabled_ui(!locked, |ui| toggle(ui, choice.label(), &mut on));
        p.visibility = p.visibility.with_row(choice, on);
    }
}

fn pages() -> [kit::TabItem<ProfilePage>; 3] {
    use ProfilePage::*;
    [
        kit::TabItem {
            value: Inputs,
            title: tr!("Inputs"),
            icon: Icon::Sliders,
            count: 0,
        },
        kit::TabItem {
            value: Style,
            title: tr!("Style"),
            icon: Icon::Palette,
            count: 0,
        },
        kit::TabItem {
            value: Visibility,
            title: tr!("Visibility"),
            icon: Icon::Eye,
            count: 0,
        },
    ]
}

fn controls(ui: &mut Ui, id: Id, page: ProfilePage, p: &mut VisibleProfile) {
    ui.spacing_mut().item_spacing.y = 2.;
    match page {
        ProfilePage::Inputs => inputs(ui, id, p),
        ProfilePage::Style => style(ui, id, p),
        ProfilePage::Visibility => visibility(ui, p),
        ProfilePage::Charts | ProfilePage::Presets => {}
    }
}

pub fn profile_controls(ui: &mut Ui, profile: &mut VisibleProfile) {
    let id = ui.make_persistent_id("vrvp-template");
    let page = ui
        .data(|d| d.get_temp::<ProfilePage>(id))
        .unwrap_or_default();
    let mut next = page;
    kit::tab_bar_fitting(ui, id.with("tabs"), &pages(), &mut next);
    ui.add_space(10.);
    ui.scope(|ui| controls(ui, id, page, profile));
    if next != page {
        ui.data_mut(|d| d.insert_temp(id, next));
        ui.ctx().request_repaint();
    }
    if kit::sheet_button(ui, tr!("Reset"), false, true).clicked() {
        *profile = Default::default();
    }
}

/// Compact underline tabs stay the same height as the content changes. At very
/// small widths or for long translations the same choices fit a single menu.
fn tabs(ui: &mut Ui, selected: ProfilePage, targets: &Selection, kind: BuiltIn) -> ProfilePage {
    let mut items: Vec<_> = pages()
        .into_iter()
        .map(|p| (p.value, p.title.to_owned()))
        .collect();
    if kind != BuiltIn::Vrvp {
        items.truncate(1);
    }
    if targets.choices().len() > 1 {
        items.push((
            ProfilePage::Charts,
            tr!("Charts ({count})", count = targets.len()),
        ));
    }
    if items.len() == 1 {
        return selected;
    }
    let mut next = selected;
    let galleys: Vec<_> = items
        .iter()
        .map(|(p, text)| {
            kit::galley(
                ui,
                text,
                13.,
                kit::MEDIUM,
                if *p == selected {
                    theme::text_primary()
                } else {
                    theme::text_secondary()
                },
                f32::INFINITY,
            )
        })
        .collect();
    let total = galleys.iter().map(|g| g.size().x).sum::<f32>();
    let gap = ((ui.available_width() - total) / (items.len() - 1) as f32).min(25.);
    if gap < 10. {
        let labels: Vec<_> = items.iter().map(|(_, s)| s.to_owned()).collect();
        let current = items.iter().position(|(p, _)| *p == selected).unwrap_or(0);
        if let Some(i) = kit::menu_picker(ui, ui.available_width(), &labels, current, true) {
            next = items[i].0;
        }
        return next;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.), Sense::hover());
    let mut x = rect.left();
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 1.,
        Stroke::new(1., theme::separator()),
    );
    for ((p, title), galley) in items.into_iter().zip(galleys) {
        if p == ProfilePage::Charts {
            x = rect.right() - galley.size().x;
        }
        let cell = egui::Rect::from_min_size(
            egui::pos2(x, rect.top()),
            vec2(galley.size().x, rect.height()),
        );
        let response = ui
            .interact(
                cell.expand2(vec2(4., 0.)),
                ui.scope_id().with(("vrvp-tab", p as u8)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let response =
            crate::ui::accessibility::selected_as(response, egui::Role::Tab, title, p == selected);
        if response.clicked() {
            next = p;
        }
        let point = egui::pos2(x, cell.center().y - 1. - galley.size().y / 2.);
        ui.painter().galley(point, galley, Color32::WHITE);
        if p == selected || response.hovered() {
            ui.painter().hline(
                cell.x_range(),
                rect.bottom() - 1.,
                Stroke::new(
                    2.,
                    if p == selected {
                        theme::text_primary()
                    } else {
                        theme::text_secondary()
                    },
                ),
            );
        }
        x = cell.right() + gap;
    }
    next
}

fn native_inputs(
    ui: &mut Ui,
    id: Id,
    kind: BuiltIn,
    settings: &mut IndicatorConfig,
    candles: ([u8; 3], [u8; 3]),
) {
    ui.spacing_mut().item_spacing.y = 2.;
    match kind {
        BuiltIn::Ema => {
            let periods = EMA_PERIODS.map(|n| n.to_string());
            row(ui, tr!("Length"), 120., |ui| {
                let index = EMA_PERIODS
                    .iter()
                    .position(|n| *n == settings.ema_period)
                    .unwrap_or(1);
                if let Some(i) = kit::menu_picker(ui, 120., &periods, index, true) {
                    settings.ema_period = EMA_PERIODS[i];
                }
            });
        }
        BuiltIn::Volume => {
            for (label, over, [r, g, b]) in [
                (tr!("Rising volume"), &mut settings.volume_up, candles.0),
                (tr!("Falling volume"), &mut settings.volume_down, candles.1),
            ] {
                let original = over.unwrap_or([r, g, b, VOLUME_FOLLOW_ALPHA]);
                let mut fill = original;
                row(ui, label, 145., |ui| {
                    swatch(ui, label, &mut fill);
                    if over.is_some() && kit::sheet_button(ui, tr!("Reset"), false, true).clicked()
                    {
                        *over = None;
                    }
                });
                if original != fill {
                    *over = Some(fill);
                }
            }
            toggle(
                ui,
                tr!("Color based on previous close"),
                &mut settings.volume_by_previous_close,
            );
        }
        BuiltIn::Bollinger | BuiltIn::TrendFlips => {
            let params = if kind == BuiltIn::Bollinger {
                &mut settings.bands
            } else {
                &mut settings.trend
            };
            let label = if kind == BuiltIn::Bollinger {
                tr!("Length")
            } else {
                tr!("ATR length")
            };
            row(ui, label, 120., |ui| {
                if let Some(n) = number_field_sized(
                    ui,
                    id.with("length"),
                    params.length() as f64,
                    1.,
                    1.0..=1000.,
                    0,
                    78.,
                ) {
                    params.period = n.round() as u16;
                }
            });
            row(ui, tr!("Multiplier"), 120., |ui| {
                if let Some(n) = number_field_sized(
                    ui,
                    id.with("factor"),
                    params.factor(),
                    0.1,
                    0.01..=100.,
                    2,
                    78.,
                ) {
                    params.multiplier = (n * 100.).round() as u16;
                }
            });
        }
        BuiltIn::Vrvp => {}
    }
}

impl ProfilePanel {
    pub fn new(
        original: NativeStyle,
        candles: ([u8; 3], [u8; 3]),
        book: Result<crate::model::pine::presets::IndicatorPresets, String>,
    ) -> Self {
        Self {
            original,
            candles,
            library: library::Library::new(book),
            page: Default::default(),
            copy_all: false,
            docked: false,
        }
    }
    pub(crate) fn sheet(
        &mut self,
        ctx: &egui::Context,
        id: Id,
        p: &mut IndicatorConfig,
        targets: &mut Selection,
    ) -> Option<bool> {
        let size = ctx.content_rect().size();
        let width = 410.0_f32.min(size.x - 18.).max(230.);
        let room = (size.y - 24.).clamp(212., 736.);
        let typing = kit::focus::was_typing(ctx, id);
        let popup = egui::Popup::is_any_open(ctx) || kit::popover::is_open(ctx);
        let (answer, escaped) = kit::sheet::show_escapable(ctx, id, width, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(
                    if width < 340. { 14 } else { 20 },
                    14,
                ))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.body(ui, id, room - 28., p, targets)
                })
                .inner
        });
        if escaped {
            return Some(false);
        }
        if !typing
            && !self.library.editing()
            && self.page != ProfilePage::Presets
            && !popup
            && !targets.is_empty()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        {
            return Some(true);
        }
        answer
    }

    pub(crate) fn body(
        &mut self,
        ui: &mut Ui,
        id: Id,
        height: f32,
        p: &mut IndicatorConfig,
        targets: &mut Selection,
    ) -> Option<bool> {
        let mut outcome = None;
        let kind = self.original.kind();
        ui.spacing_mut().item_spacing.y = 0.;
        ui.horizontal(|ui| {
            ui.label(kit::text(
                if kind == BuiltIn::Vrvp {
                    "VRVP"
                } else {
                    kind.display_title()
                },
                17.,
                kit::SEMIBOLD,
                theme::text_primary(),
            ))
            .on_hover_text(kind.display_title());
            if let Some(source) = targets.choices().iter().find(|s| targets.contains(s.id))
                && targets.len() == 1
            {
                let space = (ui.available_width() - 100.).max(48.);
                ui.allocate_ui_with_layout(
                    vec2(space, 26.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(kit::text(
                                &source.symbol,
                                size::BODY,
                                kit::REGULAR,
                                theme::text_secondary(),
                            ))
                            .truncate()
                            .selectable(false),
                        );
                    },
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icons::button(ui, Icon::Xmark, 26., theme::text_secondary(), tr!("Close"))
                    .clicked()
                {
                    outcome = Some(false);
                }
                if self.docked || ui.ctx().content_rect().width() > 640. {
                    let (label, color) = if self.docked {
                        (tr!("Undock"), theme::text_primary())
                    } else {
                        (tr!("Dock beside the charts"), theme::text_secondary())
                    };
                    if icons::button(ui, Icon::Pin, 26., color, label).clicked() {
                        self.docked = !self.docked;
                        ui.ctx().request_repaint();
                    }
                }
            });
        });
        ui.add_space(5.);
        let mut next = if self.page == ProfilePage::Presets {
            ui.horizontal(|ui| {
                let back = kit::push_button(ui, Some(Icon::ChevronLeft), tr!("Back"), true);
                ui.label(kit::text(
                    tr!("Presets"),
                    size::BODY,
                    kit::MEDIUM,
                    theme::text_primary(),
                ));
                if back.clicked() {
                    self.library.back();
                    ProfilePage::Inputs
                } else {
                    self.page
                }
            })
            .inner
        } else {
            tabs(ui, self.page, targets, kind)
        };
        ui.add_space(10.);
        let available = (height - 133.).max(66.);
        if self.page == ProfilePage::Charts {
            ui.scope(|ui|{
                ui.set_max_height(available);
                toggle(ui,tr!("Copy all settings"),&mut self.copy_all);
                if !self.copy_all {
                    super::view::subtle(ui,tr!("Only edited fields change on existing indicators. New copies get all settings."));
                }
                ui.add_space(9.);
                targets.show(ui);
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt(id.with(("profile", self.page as u8)))
                .max_height(available)
                .min_scrolled_height(available)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if self.page == ProfilePage::Presets {
                        if self.library.show(ui, kind, p) {
                            self.copy_all = true;
                            next = ProfilePage::Inputs;
                        }
                    } else if kind == BuiltIn::Vrvp {
                        controls(ui, id, self.page, &mut p.profile);
                    } else {
                        native_inputs(ui, id, kind, p, self.candles);
                    }
                });
        }
        if self.docked {
            ui.add_space((ui.available_height() - 55.).max(0.));
        }
        ui.add_space(12.);
        kit::divider(ui);
        ui.add_space(13.);
        ui.horizontal(|ui| {
            if self.page != ProfilePage::Presets
                && kit::sheet_button(ui, tr!("Presets"), false, true).clicked()
            {
                next = ProfilePage::Presets;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if kit::sheet_button(
                    ui,
                    tr!("Apply"),
                    true,
                    !targets.is_empty() && !self.library.editing(),
                )
                .clicked()
                {
                    outcome = Some(true);
                }
                if kit::sheet_button(ui, tr!("Cancel"), false, true).clicked() {
                    outcome = Some(false);
                }
            });
        });
        // The previous tab receives the frame in which its number field loses focus.
        if self.page != next {
            self.page = next;
            ui.ctx().request_repaint();
        }
        outcome
    }
}
