//! Compact right-side tools. Every item is also reachable from the
//! launcher, including on a short window or with the rail turned off.
use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::{accessibility, kit, theme};
use eframe::egui::{self, Rect, Response, Sense, Ui, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};

pub(crate) const WIDTH: f32 = 42.;
const STEP: f32 = 38.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tool {
    Watchlist,
    Alerts,
    Tree,
    Data,
    Assistant,
    Screener,
    Calendar,
    Portfolio,
    Scripts,
    Flow,
    Indicators,
    Compare,
    Templates,
    Replay,
    Settings,
    Help,
}

use Tool::*;

impl Tool {
    pub(crate) const ALL: [Self; 16] = [
        Watchlist, Alerts, Tree, Data, Assistant, Screener, Calendar, Portfolio, Scripts, Flow,
        Indicators, Compare, Templates, Replay, Settings, Help,
    ];

    fn title(self) -> &'static str {
        match self {
            Watchlist => tr!("Watchlists"),
            Alerts => tr!("Alerts"),
            Tree => tr!("Object tree"),
            Data => tr!("Data window"),
            Assistant => "Doji",
            Screener => tr!("Stock screener"),
            Calendar => tr!("Economic calendar"),
            Portfolio => tr!("Portfolio Tracker"),
            Scripts => "Pine Studio",
            Flow => tr!("Market Flow"),
            Indicators => tr!("Indicators"),
            Compare => tr!("Compare"),
            Templates => tr!("Indicator templates"),
            Replay => tr!("Bar Replay"),
            Settings => tr!("Chart settings"),
            Help => tr!("Help & FAQ"),
        }
    }

    fn icon(self) -> Icon {
        match self {
            Watchlist => Icon::List,
            Alerts => Icon::Bell,
            Tree => Icon::Layers,
            Data => Icon::DocText,
            Assistant => Icon::Doji,
            Screener => Icon::Filter,
            Calendar => Icon::Calendar,
            Portfolio => Icon::Briefcase,
            Scripts => Icon::AngleBrackets,
            Flow => Icon::Flame,
            Indicators => Icon::Waveform,
            Compare => Icon::Compare,
            Templates => Icon::Books,
            Replay => Icon::Rewind,
            Settings => Icon::Gear,
            Help => Icon::InfoCircle,
        }
    }

    fn id(self) -> &'static str {
        match self {
            Watchlist => "watchlist",
            Alerts => "alerts",
            Tree => "tree",
            Data => "data",
            Assistant => "doji",
            Screener => "screener",
            Calendar => "calendar",
            Portfolio => "portfolio",
            Scripts => "scripts",
            Flow => "flow",
            Indicators => "indicators",
            Compare => "compare",
            Templates => "templates",
            Replay => "replay",
            Settings => "settings",
            Help => "help",
        }
    }

    fn top(self) -> bool {
        matches!(self, Watchlist | Alerts | Tree | Data)
    }
}

/// Store identifiers rather than menu positions. Unknown tools survive
/// edits on another version. New tools stay available in the launcher.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) hidden: bool,
    pinned: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            hidden: false,
            pinned: [
                Watchlist, Alerts, Tree, Assistant, Screener, Calendar, Portfolio, Scripts, Flow,
                Settings,
            ]
            .map(|t| t.id().to_owned())
            .into(),
        }
    }
}

impl Preferences {
    fn has(&self, tool: Tool) -> bool {
        self.pinned.iter().any(|slug| slug == tool.id())
    }

    pub(crate) fn edit(&mut self, action: Action) {
        match action {
            Action::Pin(tool, on) => {
                self.pinned.retain(|slug| slug != tool.id());
                if on {
                    self.pinned.push(tool.id().to_owned());
                }
            }
            Action::Hide(hidden) => self.hidden = hidden,
            Action::Reset => *self = Self::default(),
            Action::Launch(_) => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Launch(Tool),
    Pin(Tool, bool),
    Hide(bool),
    Reset,
}

#[derive(Clone, Copy)]
pub(crate) struct Entry {
    pub tool: Tool,
    pub enabled: bool,
    pub open: bool,
}

fn icon_at(
    ui: &mut Ui,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    selected: bool,
    enabled: bool,
) -> Response {
    // Pinning changes the number of buttons drawn before the launcher.
    // Tie focus and popup ownership to the tool, not its sequence number.
    let response = ui.interact(
        rect,
        ui.make_persistent_id("quick_icon"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let response = accessibility::label(response, label);
    let hover = enabled && (response.hovered() || response.has_focus());
    let fg = if !enabled {
        theme::ink(72)
    } else if selected || hover {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    if selected || hover {
        ui.painter().rect_filled(
            rect.shrink(2.),
            6.,
            if selected {
                theme::selected_tint(true)
            } else {
                theme::ink(15)
            },
        );
    }
    if let Some(icon) = icon {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(19.)),
            icon,
            fg,
        );
    } else {
        for i in -1..=1 {
            for j in -1..=1 {
                ui.painter().circle_filled(
                    rect.center() + vec2(i as f32 * 6., j as f32 * 6.),
                    1.65,
                    fg,
                );
            }
        }
    }
    (if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    })
    .on_hover_text(label)
}

/// The pin is a separate accessible target; changing it keeps the menu
/// open, so the person can organize the entire bar in one pass.
fn menu(ui: &mut Ui, response: &Response, prefs: &Preferences, tools: &[Entry]) -> Option<Action> {
    if !response.clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response))
    {
        return None;
    }
    let labels: Vec<_> = tools.iter().map(|e| e.tool.title()).collect();
    let controls = [tr!("Quick access bar"), tr!("Restore defaults")];
    let width =
        (kit::menu_width_for(ui, &labels, 0.) + 32.).max(kit::menu_width_for(ui, &controls, 0.));
    let mut action = None;
    let popup = kit::menu_popup(response)
        .align(if prefs.hidden {
            egui::RectAlign::TOP_END
        } else {
            egui::RectAlign::LEFT_END
        })
        .width(width);
    kit::show_popup(response, popup, |ui| {
        kit::menu_scope(ui, 0.);
        kit::menu_fit(ui, &labels);
        ui.set_width(width - kit::MENU_FRAME_MARGIN);
        let limit = (ui.ctx().content_rect().height() - 120.).max(62.);
        egui::ScrollArea::vertical()
            .max_height(limit)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for &Entry {
                    tool,
                    enabled,
                    open,
                } in tools
                {
                    ui.push_id(tool, |ui| {
                        let can_pin = tool != Help;
                        let mut available = ui.available_rect_before_wrap();
                        if can_pin {
                            available.max.x -= 32.;
                        }
                        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(available));
                        let r = kit::menu_row(
                            &mut row,
                            kit::MenuRow {
                                icon: Some(tool.icon()),
                                current: open,
                                enabled,
                                ..kit::MenuRow::new(tool.title())
                            },
                        );
                        let mut shape = r.rect;
                        if can_pin {
                            let mut star = shape;
                            star.min.x = shape.max.x;
                            star.max.x += 32.;
                            shape.max.x = star.max.x;
                            let pinned = prefs.has(tool);
                            let name = if pinned {
                                tr!("Unpin {tool}", tool = tool.title())
                            } else {
                                tr!("Pin {tool}", tool = tool.title())
                            };
                            let mut star_ui = ui.new_child(egui::UiBuilder::new().max_rect(star));
                            let icon = if pinned { Icon::StarFill } else { Icon::Star };
                            if icon_at(&mut star_ui, star, &name, Some(icon), false, true).clicked()
                            {
                                action = Some(Action::Pin(tool, !pinned));
                            }
                        }
                        ui.advance_cursor_after_rect(shape);
                        if r.clicked() {
                            action = Some(Action::Launch(tool));
                            ui.close();
                        }
                    });
                }
            });
        kit::menu_separator(ui);
        if kit::menu_item_marked(ui, Icon::Check, controls[0], !prefs.hidden) {
            action = Some(Action::Hide(!prefs.hidden));
            ui.close();
        }
        if kit::menu_item(
            ui,
            Icon::Undo,
            controls[1],
            *prefs != Preferences::default(),
            false,
        ) {
            action = Some(Action::Reset);
            ui.close();
        }
    });
    action
}

pub(crate) fn launcher(
    ui: &mut Ui,
    rect: Rect,
    prefs: &Preferences,
    tools: &[Entry],
) -> Option<Action> {
    let response = icon_at(ui, rect, tr!("All tools"), None, false, true);
    menu(ui, &response, prefs, tools)
}

pub(crate) fn bar(ui: &mut Ui, prefs: &Preferences, tools: &[Entry]) -> Option<Action> {
    let rect = ui.max_rect();
    ui.painter().vline(
        rect.left(),
        rect.y_range(),
        egui::Stroke::new(1., theme::separator()),
    );
    let slots = ((rect.height() - 8.) / STEP).floor().max(1.) as usize;
    let help = slots > 1;
    let visible: Vec<_> = tools
        .iter()
        .filter(|e| prefs.has(e.tool) && e.tool != Help)
        .take(slots.saturating_sub(1 + usize::from(help)))
        .collect();
    let size = Vec2::splat(STEP - 2.);
    let slot = |centre| Rect::from_center_size(pos2(rect.center().x, centre), size);
    let mut top = rect.top() + 4. + STEP / 2.;
    let bottom = rect.bottom() - 4. - STEP / 2.;
    let launcher_y = bottom - if help { STEP } else { 0. };
    let count = visible.iter().filter(|e| !e.tool.top()).count();
    let mut rest = launcher_y - STEP * count as f32;
    let mut action = None;
    for &Entry {
        tool,
        enabled,
        open,
    } in visible
    {
        let y = if tool.top() { &mut top } else { &mut rest };
        let cell = slot(*y);
        *y += STEP;
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(tool).max_rect(cell));
        let r = icon_at(
            &mut child,
            cell,
            tool.title(),
            Some(tool.icon()),
            open,
            enabled,
        );
        if r.clicked() {
            action = Some(Action::Launch(tool));
        }
        if r.secondary_clicked() {
            action = Some(Action::Pin(tool, false));
        }
    }
    let cell = slot(launcher_y);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("all_tools").max_rect(cell));
    action = launcher(&mut child, cell, prefs, tools).or(action);
    if help {
        let cell = slot(bottom);
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt("quick_help").max_rect(cell));
        if icon_at(
            &mut child,
            cell,
            Help.title(),
            Some(Help.icon()),
            false,
            true,
        )
        .clicked()
        {
            action = Some(Action::Launch(Help));
        }
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::{Clicker, gallery_dir};

    #[test]
    fn pins_stay_in_the_launcher_and_launching_uses_the_same_action_as_the_rail() {
        let mut clicker = Clicker::new(vec2(430., 720.));
        let mut prefs = Preferences::default();
        let mut actions = vec![];
        let tools = Tool::ALL.map(|tool| Entry {
            tool,
            enabled: tool != Assistant,
            open: tool == Tree,
        });
        let mut frame = |ui: &mut Ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0., theme::background());
            let mut area = ui.max_rect();
            area.min.x = area.max.x - WIDTH;
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(area));
            if let Some(action) = bar(&mut child, &prefs, &tools) {
                prefs.edit(action);
                actions.push(action);
            }
        };
        for _ in 0..3 {
            clicker.frame(vec![], &mut frame);
        }
        clicker.click("All tools", &mut frame);
        assert!(clicker.popup_open());
        if gallery_dir().is_some() {
            clicker.save("quick-access-menu", &mut frame);
        }
        clicker.click("Pin Data window", &mut frame);
        assert!(clicker.popup_open());
        clicker.click_text("Object tree", &mut frame);
        assert!(!clicker.popup_open());
        clicker.click("Data window", &mut frame);
        assert_eq!(
            actions,
            [
                Action::Pin(Data, true),
                Action::Launch(Tree),
                Action::Launch(Data)
            ]
        );
    }

    #[test]
    fn changing_a_pin_preserves_future_tools_and_never_duplicates_pins() {
        let mut prefs: Preferences =
            serde_json::from_str(r#"{"hidden":true,"pinned":["future","tree","tree"]}"#).unwrap();
        prefs.edit(Action::Pin(Tree, true));
        assert_eq!(prefs.pinned, ["future", "tree"]);
        prefs.edit(Action::Pin(Tree, false));
        assert!(prefs.hidden && !prefs.has(Tree));
        assert_eq!(prefs.pinned, ["future"]);
    }
}
