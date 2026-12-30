//! The workspace group on Appearance. Each picker keeps the full list of choices
//! and all changes go through the same host actions as the other entry points.
use super::window::{SettingsAction, reveal};
use crate::i18n::{Locale, Preference, tr};
use crate::model::pages::{ListPages, PageSettings, PagedList};
use crate::model::tab::title::TabTitleStyle;
use crate::model::timezone::ChartTimezone;
use crate::model::watchlist::daily_change::DailyChange;
use crate::ui::icons::{self, Icon};
use crate::ui::watchlist::appearance::{Look, Preferences};
use crate::ui::{kit, theme};
use eframe::egui::{self, Ui, vec2};

/// The setting's title and control share a line while both fit. The control keeps
/// its natural width in translation and gets a line of its own if needed.
pub(super) fn row<R>(
    ui: &mut Ui,
    title: &str,
    hint: Option<&str>,
    width: f32,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let room = ui.available_width();
    let natural = kit::galley(
        ui,
        title,
        kit::size::BODY,
        kit::REGULAR,
        theme::text_primary(),
        f32::INFINITY,
    )
    .size()
    .x;
    let label = |ui: &mut Ui| {
        let response = ui.add(
            egui::Label::new(kit::text(
                title,
                kit::size::BODY,
                kit::REGULAR,
                theme::text_primary(),
            ))
            .wrap(),
        );
        if let Some(hint) = hint {
            response.on_hover_text(hint);
        }
    };
    if natural + width + 16. > room {
        label(ui);
        ui.horizontal(control).inner
    } else {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.allocate_ui_with_layout(
                vec2(room - width, kit::outline::HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_width(room - width);
                    label(ui);
                },
            );
            control(ui)
        })
        .inner
    }
}

pub(super) fn workspace(
    ui: &mut Ui,
    current: TabTitleStyle,
    saved: Preference,
    actions: &mut Vec<SettingsAction>,
) -> Option<Preference> {
    let mut language_choice = None;
    super::window::section(ui, tr!("Workspace"), None, |ui| {
        kit::card_frame(false)
            .inner_margin(egui::Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 7.;
                if let Some(style) = tabs(ui, current) {
                    actions.push(SettingsAction::SetTabTitleStyle(style));
                }
                kit::divider(ui);
                if let Some(zone) = timezone(ui, crate::model::timezone::active_timezone()) {
                    actions.push(SettingsAction::SetChartTimezone(zone));
                }
                kit::divider(ui);
                if let Some(on) = name_mark(ui, crate::model::chart::name_mark::shown()) {
                    actions.push(SettingsAction::SetNameMark(on));
                }
                kit::divider(ui);
                if let Some(choice) =
                    daily_change(ui, crate::model::watchlist::daily_change::active())
                {
                    actions.push(SettingsAction::SetDailyChange(choice));
                }
                if Locale::selectable().len() > 1 {
                    kit::divider(ui);
                    language_choice = language(ui, saved);
                }
            });
    });
    language_choice
}

pub fn tabs(ui: &mut Ui, current: TabTitleStyle) -> Option<TabTitleStyle> {
    reveal(ui, tr!("Tabs"));
    let names = TabTitleStyle::ALL.map(|style| tr!("{style} tab title", style = style.label()));
    let choices: [_; 3] = std::array::from_fn(|index| {
        let style = TabTitleStyle::ALL[index];
        kit::Segment::new(style, style.label()).tooltip(&names[index])
    });
    let track = kit::segments_width(ui, &choices);
    let reset = current != TabTitleStyle::default();
    let reserve = track + if reset { 30. } else { 0. };
    let hint = tr!(
        "What a chart tab shows. The layout name and the price follow the tab's focused chart."
    );
    let mut picked = None;
    if reserve <= ui.available_width() {
        row(ui, tr!("Tabs"), Some(hint), reserve, |ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            picked = kit::segments(
                ui,
                egui::Id::unique("settings-tab-title"),
                &choices,
                current,
                true,
            );
            if reset
                && icons::button(
                    ui,
                    Icon::Undo,
                    24.,
                    theme::text_secondary(),
                    tr!("Restore default"),
                )
                .clicked()
            {
                picked = Some(TabTitleStyle::default());
            }
        });
    } else {
        ui.label(kit::text(
            tr!("Tabs"),
            kit::size::BODY,
            kit::MEDIUM,
            theme::text_primary(),
        ))
        .on_hover_text(hint);
        ui.horizontal_wrapped(|ui| {
            for choice in choices {
                if kit::sheet_button(ui, choice.label, current == choice.value, true)
                    .on_hover_text(choice.tooltip.unwrap_or_default())
                    .clicked()
                {
                    picked = Some(choice.value);
                }
            }
            if reset
                && icons::button(
                    ui,
                    Icon::Undo,
                    24.,
                    theme::text_secondary(),
                    tr!("Restore default"),
                )
                .clicked()
            {
                picked = Some(TabTitleStyle::default());
            }
        });
    }
    picked.filter(|style| *style != current)
}

pub fn language(ui: &mut Ui, current: Preference) -> Option<Preference> {
    reveal(ui, tr!("Language"));
    let languages = Locale::selectable();
    if languages.len() <= 1 {
        return None;
    }
    let choices: Vec<Preference> = std::iter::once(Preference::System)
        .chain(languages.into_iter().map(Preference::Fixed))
        .collect();
    let name = |choice: &Preference| match choice {
        Preference::System => tr!("Same as the system").to_owned(),
        Preference::Fixed(locale) => locale.native_name().to_owned(),
    };
    let labels: Vec<String> = choices.iter().map(name).collect();
    let selected = choices
        .iter()
        .position(|choice| *choice == current)
        .unwrap_or(usize::MAX);
    let hint = name(&current);
    let width =
        kit::fitted_picker_width(ui, 0., std::slice::from_ref(&hint)).min(ui.available_width());
    row(ui, tr!("Interface language"), None, width, |ui| {
        kit::menu_picker_hinted(ui, width, &labels, selected, true, &hint).map(|i| choices[i])
    })
    .filter(|choice| *choice != current)
}

pub fn timezone(ui: &mut Ui, current: ChartTimezone) -> Option<ChartTimezone> {
    reveal(ui, tr!("Time zone"));
    let label = super::clock::label(current);
    let width =
        kit::fitted_picker_width(ui, 0., std::slice::from_ref(&label)).min(ui.available_width());
    row(
        ui,
        tr!("Chart time zone"),
        Some(tr!("Time zone shown on chart scales and tooltips.")),
        width,
        |ui| {
            let trigger =
                kit::picker_trigger(ui, width, kit::outline::HEIGHT, Some(&label), "", true);
            super::clock::popup(ui, &trigger, current, None, crate::clock::now_ms())
        },
    )
    .filter(|choice| *choice != current)
}

pub fn name_mark(ui: &mut Ui, shown: bool) -> Option<bool> {
    reveal(ui, tr!("Charts"));
    let mut on = shown;
    let title = tr!(
        "Show the {app} name on charts",
        app = crate::build_info::PICTURE_NAME
    );
    kit::switch_row(ui, &title, &mut on).on_hover_text(tr!(
        "The icon and name in the bottom left corner of every chart, in all tabs and windows."
    ));
    (on != shown).then_some(on)
}

pub fn daily_change(ui: &mut Ui, current: DailyChange) -> Option<DailyChange> {
    reveal(ui, tr!("Watchlist"));
    let labels: Vec<String> = DailyChange::ALL
        .iter()
        .map(|choice| choice.label().to_owned())
        .collect();
    let selected = DailyChange::ALL
        .iter()
        .position(|choice| *choice == current)
        .unwrap_or(0);
    let width = kit::fitted_picker_width(ui, 0., &labels).min(ui.available_width());
    row(ui, tr!("Daily change"), Some(tr!("What a crypto or forex market's change is measured from. TradingView measures it since the previous daily close: 00:00 UTC for crypto, 17:00 New York for forex.")),width, |ui|{
        kit::menu_picker(ui, width, &labels, selected, true).map(|i| DailyChange::ALL[i])
    }).filter(|choice| *choice != current)
}

#[derive(Clone, Debug, PartialEq)]
pub struct SidebarChoice {
    pub(crate) list: crate::model::watchlist::EntryId,
    pub(crate) look: Look,
}

pub(crate) fn sidebar(
    ui: &mut egui::Ui,
    lists: &ListPages,
    preferences: &Preferences,
    failed: bool,
) -> Option<SidebarChoice> {
    if lists.watchlists.is_empty() {
        return None;
    }
    ui.add_space(22.0);
    let mut picked = None;
    let width = kit::fitted_picker_width(ui, 0.0, &preferences.preset_labels(true));
    super::window::section(ui, tr!("Sidebar appearance"), None, |ui| {
        super::card::group(ui, false, Icon::SplitColumns, None, |ui, room| {
            let width = width.min(room);
            for (id, name, _) in &lists.watchlists {
                ui.push_id(("sidebar", id), |ui| {
                    let mut trigger = |ui: &mut egui::Ui| {
                        let shown = preferences
                            .lists
                            .get(id)
                            .map_or(tr!("Custom"), |look| preferences.title(look));
                        let trigger = kit::picker_trigger(
                            ui,
                            width,
                            kit::outline::HEIGHT,
                            Some(shown),
                            "",
                            true,
                        );
                        let trigger = crate::ui::accessibility::label(
                            trigger,
                            tr!("{label}: {value}", label = name, value = shown),
                        );
                        if let Some(look) = crate::ui::watchlist::sidebar::settings_preset(
                            ui,
                            &trigger,
                            preferences,
                            *id,
                        ) {
                            picked = Some(SidebarChoice { list: *id, look });
                        }
                    };
                    let title = kit::text(name, 12.0, kit::REGULAR, theme::text_primary());
                    let name_width = kit::galley(
                        ui,
                        name,
                        12.,
                        kit::REGULAR,
                        theme::text_primary(),
                        f32::INFINITY,
                    )
                    .size()
                    .x;
                    if name_width.min(80.) + width + 12. > room {
                        ui.add(egui::Label::new(title).truncate())
                            .on_hover_text(name);
                        trigger(ui);
                    } else {
                        ui.horizontal(|ui| {
                            ui.set_width(room);
                            let left = (room - width - 12.).max(0.);
                            ui.allocate_ui_with_layout(
                                egui::vec2(left, kit::outline::HEIGHT),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(left);
                                    ui.add(egui::Label::new(title).truncate())
                                        .on_hover_text(name);
                                },
                            );
                            trigger(ui);
                        });
                    }
                });
            }
        });
        if failed {
            super::window::status_message(
                ui,
                tr!(
                    "The sidebar settings changed or could not be read. Your saved choices were kept."
                ),
                true,
            );
        }
    });
    picked
}

/// Scrolling or pages, for every watchlist and the portfolio's positions. The same choice each
/// list's own menu makes. Returns the one changed this frame.
pub fn list_pages(ui: &mut egui::Ui, lists: &ListPages) -> Option<(PagedList, PageSettings)> {
    let mut picked = None;
    let width = kit::pages::picker_width(ui);
    super::window::section(ui, tr!("Long lists"), None, |ui| {
        super::card::group(
            ui,
            false,
            Icon::List,
            Some(tr!(
                "One scrolling list, or pages of as many rows as you choose. Sorting and search always cover the whole list."
            )),
            |ui, room| {
                let named = lists
                    .watchlists
                    .iter()
                    .map(|(id, name, pages)| (PagedList::Watchlist(*id), name.as_str(), *pages))
                    .chain(Some((
                        PagedList::Positions,
                        tr!("Portfolio positions"),
                        lists.positions,
                    )));
                for (list, name, pages) in named {
                    let id = match list {
                        PagedList::Watchlist(id) => Some(id),
                        PagedList::Positions => None,
                    };
                    ui.push_id(id, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_width(room);
                            let title = kit::text(name, 12.0, kit::REGULAR, theme::text_primary());
                            ui.allocate_ui_with_layout(
                                egui::vec2((room - width - 12.0).max(40.0), kit::outline::HEIGHT),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.add(egui::Label::new(title).truncate());
                                },
                            );
                            if let Some(choice) = kit::pages::picker(ui, name, pages) {
                                picked = Some((list, choice));
                            }
                        });
                    });
                }
            },
        );
    });
    picked
}
