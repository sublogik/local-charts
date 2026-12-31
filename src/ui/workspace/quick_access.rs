//! Compact right-side tools. Every item is also reachable from the
//! launcher, including on a short window or with the rail turned off.
use crate::i18n::tr;
use crate::ui::account::Page;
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
    OptionChain,
    OrderChains,
    Benchmarks,
    Portfolio,
    Account(Page),
    News,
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
    /// One pin for the whole account. A click opens the page picker before
    /// it emits a launch, carrying the page the person chose.
    pub(crate) const ACCOUNT: Self = Account(Page::Positions);

    pub(crate) const ALL: [Self; 21] = [
        Watchlist,
        Alerts,
        News,
        OptionChain,
        OrderChains,
        Benchmarks,
        Tree,
        Data,
        Assistant,
        Screener,
        Calendar,
        Portfolio,
        Self::ACCOUNT,
        Scripts,
        Flow,
        Indicators,
        Compare,
        Templates,
        Replay,
        Settings,
        Help,
    ];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Watchlist => tr!("Watchlists"),
            Alerts => tr!("Alerts"),
            Tree => tr!("Object tree"),
            Data => tr!("Data window"),
            Assistant => "Doji",
            Screener => tr!("Stock screener"),
            Calendar => tr!("Economic calendar"),
            OptionChain => tr!("Option chain"),
            OrderChains => tr!("Order chains"),
            Benchmarks => tr!("Benchmarks"),
            Portfolio => tr!("Portfolio Tracker"),
            Account(_) => tr!("IBKR account"),
            News => tr!("News"),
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

    pub(crate) fn icon(self) -> Icon {
        match self {
            Watchlist => Icon::Watchlist,
            Alerts => Icon::Bell,
            Tree => Icon::Layers,
            Data => Icon::DocText,
            Assistant => Icon::Doji,
            Screener => Icon::Screener,
            Calendar => Icon::Calendar,
            OptionChain => Icon::ChainLinked,
            OrderChains => Icon::Repeat,
            Benchmarks => Icon::BarChart,
            Portfolio => Icon::Briefcase,
            Account(_) => Icon::IbkrMark,
            News => Icon::News,
            Scripts => Icon::AngleBrackets,
            Flow => Icon::Flame,
            Indicators => Icon::Waveform,
            Compare => Icon::Compare,
            Templates => Icon::Books,
            Replay => Icon::Rewind,
            Settings => Icon::Sliders,
            Help => Icon::Help,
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
            OptionChain => "option_chain",
            OrderChains => "order_chains",
            Benchmarks => "benchmarks",
            Portfolio => "portfolio",
            Account(_) => "account",
            News => "news",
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
        matches!(
            self,
            Watchlist
                | Alerts
                | News
                | OptionChain
                | OrderChains
                | Benchmarks
                | Tree
                | Data
                | Calendar
        )
    }

    fn shortcut(self) -> Option<String> {
        use crate::ui::shortcut;
        Some(
            match self {
                Tree => shortcut::OBJECT_TREE,
                Calendar => shortcut::ECONOMIC_CALENDAR,
                Data => shortcut::DATA_WINDOW,
                Screener => shortcut::OPEN_SCREENER,
                _ => return None,
            }
            .label(),
        )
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
                Watchlist,
                Alerts,
                News,
                OptionChain,
                OrderChains,
                Benchmarks,
                Tree,
                Data,
                Calendar,
                Assistant,
                Screener,
                Portfolio,
                Tool::ACCOUNT,
                Scripts,
                Flow,
                Settings,
            ]
            .map(|t| t.id().to_owned())
            .into(),
        }
    }
}

impl Preferences {
    pub(super) fn has(&self, tool: Tool) -> bool {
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
            Action::Launch(_) | Action::ToggleStatusBar => {}
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Launch(Tool),
    Pin(Tool, bool),
    Hide(bool),
    ToggleStatusBar,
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

fn account_pages(ui: &mut Ui) -> Option<Page> {
    Page::ALL
        .into_iter()
        .find(|page| kit::header_controls::action(ui, page.icon(), page.title()))
}

pub(super) fn account_menu(ui: &Ui, response: &Response, align: egui::RectAlign) -> Option<Page> {
    kit::fitted_menu(
        ui,
        response,
        align,
        &Page::ALL.map(Page::title),
        account_pages,
    )
    .flatten()
}

/// The pin is a separate accessible target; changing it keeps the menu
/// open, so the person can organize the entire bar in one pass.
fn menu(
    ui: &mut Ui,
    response: &Response,
    prefs: &Preferences,
    tools: &[Entry],
    status_visible: bool,
) -> Option<Action> {
    if !response.clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response))
    {
        return None;
    }
    let hints: Vec<_> = tools.iter().map(|e| e.tool.shortcut()).collect();
    let labels: Vec<_> = tools
        .iter()
        .zip(&hints)
        .map(|(e, hint)| (e.tool.title(), hint.as_deref()))
        .collect();
    let shortcut = crate::ui::shortcut::STATUS_BAR.label();
    let status_hint = (!shortcut.is_empty()).then_some(shortcut.as_str());
    let controls = [
        (tr!("Quick access bar"), None),
        (tr!("Status bar"), status_hint),
        (tr!("Restore defaults"), None),
    ];
    let width = (kit::menu_width_for_rows(ui, &labels, 0.) + 32.)
        .max(kit::menu_width_for_rows(ui, &controls, 0.));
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
        kit::menu_fit_rows(ui, &labels);
        ui.set_width(width - kit::MENU_FRAME_MARGIN);
        let limit =
            (ui.ctx().content_rect().height() - 72. - controls.len() as f32 * kit::MENU_ROW_HEIGHT)
                .max(62.);
        let height = (tools.len() as f32 * kit::MENU_ROW_HEIGHT).min(limit);
        egui::ScrollArea::vertical()
            .min_scrolled_height(height)
            .max_height(limit)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (
                    &Entry {
                        tool,
                        enabled,
                        open,
                    },
                    hint,
                ) in tools.iter().zip(&hints)
                {
                    ui.push_id(tool, |ui| {
                        let can_pin = tool != Help;
                        let mut available = ui.available_rect_before_wrap();
                        if can_pin {
                            available.max.x -= 32.;
                        }
                        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(available));
                        let item = kit::MenuRow {
                            icon: Some(tool.icon()),
                            current: open,
                            shortcut: hint.as_deref(),
                            enabled,
                            ..kit::MenuRow::new(tool.title())
                        };
                        let r = if matches!(tool, Account(_)) {
                            kit::menu_submenu(&mut row, item, 0., |ui| {
                                kit::menu_fit(ui, &Page::ALL.map(Page::title));
                                if let Some(page) = account_pages(ui) {
                                    action = Some(Action::Launch(Account(page)));
                                }
                            })
                        } else {
                            let r = kit::menu_row(&mut row, item);
                            if r.clicked() {
                                action = Some(Action::Launch(tool));
                                ui.close();
                            }
                            r
                        };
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
                            let icon = if pinned { Icon::PinFill } else { Icon::Pin };
                            if icon_at(&mut star_ui, star, &name, Some(icon), false, true).clicked()
                            {
                                action = Some(Action::Pin(tool, !pinned));
                            }
                        }
                        ui.advance_cursor_after_rect(shape);
                    });
                }
            });
        kit::menu_separator(ui);
        if kit::menu_item_marked(ui, Icon::Check, controls[0].0, !prefs.hidden) {
            action = Some(Action::Hide(!prefs.hidden));
            ui.close();
        }
        if kit::menu_row(
            ui,
            kit::MenuRow {
                checked: status_visible,
                shortcut: status_hint,
                ..kit::MenuRow::new(controls[1].0)
            },
        )
        .clicked()
        {
            action = Some(Action::ToggleStatusBar);
            ui.close();
        }
        if kit::menu_item(
            ui,
            Icon::ResetView,
            controls[2].0,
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
    status_visible: bool,
) -> Option<Action> {
    let response = icon_at(ui, rect, tr!("All tools"), None, false, true);
    menu(ui, &response, prefs, tools, status_visible)
}

pub(crate) fn bar(
    ui: &mut Ui,
    prefs: &Preferences,
    tools: &[Entry],
    unseen: usize,
    status_visible: bool,
) -> Option<Action> {
    let rect = ui.max_rect();
    ui.painter().vline(
        rect.left(),
        rect.y_range(),
        egui::Stroke::new(1., theme::separator()),
    );
    let step = if rect.height() < 580. { 33. } else { STEP };
    let slots = ((rect.height() - 8.) / step).floor().max(1.) as usize;
    let help = slots > 1;
    let capacity = slots.saturating_sub(1 + usize::from(help));
    let mut visible = Vec::with_capacity(capacity.min(tools.len()));
    for slug in &prefs.pinned {
        if visible.len() == capacity {
            break;
        }
        if let Some(entry) = tools.iter().find(|e| e.tool != Help && e.tool.id() == slug)
            && !visible.iter().any(|e: &&Entry| e.tool == entry.tool)
        {
            visible.push(entry);
        }
    }
    let size = vec2(WIDTH - 5., step - 2.);
    let slot = |centre| Rect::from_center_size(pos2(rect.center().x, centre), size);
    let mut top = rect.top() + 4. + step / 2.;
    let bottom = (rect.bottom() - 4. - step / 2.).max(rect.center().y);
    let launcher_y = bottom - if help { step } else { 0. };
    let count = visible.iter().filter(|e| !e.tool.top()).count();
    let mut rest = launcher_y - step * count as f32;
    let end = top + (visible.len() - count) as f32 * step - step * 0.5;
    if rest - step * 0.5 - end > 24. {
        let line = egui::Stroke::new(1., theme::separator());
        ui.painter()
            .hline(rect.left() + 10.0..=rect.right() - 10., end + 7., line);
        if count > 0 {
            rest -= 12.;
            ui.painter().hline(
                rect.left() + 10.0..=rect.right() - 10.,
                launcher_y - step * 0.5 - 6.,
                line,
            );
        }
    }
    let mut action = None;
    for &Entry {
        tool,
        enabled,
        open,
    } in visible
    {
        let y = if tool.top() { &mut top } else { &mut rest };
        let cell = slot(*y);
        *y += step;
        let mut child = ui.new_child(egui::UiBuilder::new().id_salt(tool).max_rect(cell));
        let r = icon_at(
            &mut child,
            cell,
            tool.title(),
            Some(tool.icon()),
            open,
            enabled,
        );
        if open {
            ui.painter().vline(
                rect.left() + 1.,
                cell.top() + 8.0..=cell.bottom() - 8.,
                egui::Stroke::new(2., theme::text_primary()),
            );
        }
        if tool == Alerts && unseen > 0 {
            let words = if unseen > 99 {
                "99+".to_owned()
            } else {
                unseen.to_string()
            };
            let label = kit::galley(ui, &words, 9., kit::SEMIBOLD, theme::chrome(), 24.);
            let badge = Rect::from_min_size(
                pos2(
                    rect.right() - 4. - (label.size().x + 5.).max(13.),
                    cell.top(),
                ),
                vec2((label.size().x + 5.).max(13.), 13.),
            );
            ui.painter().rect_filled(badge, 3., theme::text_primary());
            ui.painter()
                .galley(badge.center() - label.size() * 0.5, label, theme::chrome());
        }
        if matches!(tool, Account(_)) {
            if let Some(page) = account_menu(ui, &r, egui::RectAlign::LEFT_END) {
                action = Some(Action::Launch(Account(page)));
            }
        } else if r.clicked() {
            action = Some(Action::Launch(tool));
        }
        if r.secondary_clicked() {
            action = Some(Action::Pin(tool, false));
        }
    }
    let cell = slot(launcher_y);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("all_tools").max_rect(cell));
    action = launcher(&mut child, cell, prefs, tools, status_visible).or(action);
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
            if let Some(action) = bar(&mut child, &prefs, &tools, 2, true) {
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
        clicker.click("Pin Indicators", &mut frame);
        assert!(clicker.popup_open());
        clicker.click_text("Object tree", &mut frame);
        assert!(!clicker.popup_open());
        clicker.click("Data window", &mut frame);
        assert_eq!(
            actions,
            [
                Action::Pin(Indicators, true),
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
