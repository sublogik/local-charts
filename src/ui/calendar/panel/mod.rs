//! The economic calendar: a docked panel listing one week's releases day by day, as TradingView's
//! Calendar panel does. A header, the week and the filters, then the rows. It reads what it is
//! handed and returns what it was asked to change.

mod breakdown;
mod filters;
mod week_view;
use crate::host::calendar::BlsView;
use crate::i18n::{datetime, tr, tr_c};
use crate::model::chart::moment_format;
use crate::model::timezone::effective_offset_secs;
use crate::ui::icons::{self, Icon};
use crate::ui::kit;
use crate::ui::kit::date_picker;
use crate::ui::theme;
use eframe::egui::{self, Align, Id, Layout, Rect, Sense, Ui, Vec2, vec2};
use local_charts_calendar::bls::BlsReport;
use local_charts_calendar::week::{self, Filters};
use local_charts_calendar::{Country, EconomicEvent, Sector};
use local_charts_market_core::calendar::{civil_from_days, days_from_civil};

const TOOLBAR_HEIGHT: f32 = 44.0;
const WEEK_HEIGHT: f32 = 36.0;
const MARGIN: f32 = 16.0;
/// The column of a row's time, flag and importance.
const TIME_WIDTH: f32 = 46.0;
const BUTTON: f32 = 26.0;

/// What the panel keeps between frames; not saved.
pub struct PanelState {
    /// The Monday of the week listed, in days from 1970.
    pub monday: i64,
    /// A day to bring into view once its releases are listed.
    pub reveal: Option<i64>,
    /// The day at the top of the list, which a change of filters keeps in place.
    top: Option<i64>,
    filter_view: filters::View,
    picked_day: Option<i64>,
    /// When `Some`, the panel shows the BLS release breakdown drill-down for that report family.
    pub breakdown: Option<BlsReport>,
}

impl PanelState {
    /// The week of `day`, scrolled to it.
    pub fn at(day: i64) -> Self {
        Self {
            monday: week::monday_of(day),
            reveal: Some(day),
            top: None,
            filter_view: filters::View::default(),
            picked_day: Some(day),
            breakdown: None,
        }
    }
}

pub(crate) const REMINDERS_KEY: &str = "calendar.reminders.v1";

/// Local notification preferences for upcoming economic releases.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Reminders {
    pub enabled: bool,
    /// Minutes before the release to notify (5, 15, or 30).
    pub lead_minutes: i64,
    /// Only remind on high-impact releases.
    pub high_only: bool,
}

impl Default for Reminders {
    fn default() -> Self {
        Self {
            enabled: false,
            lead_minutes: 15,
            high_only: true,
        }
    }
}

/// What the panel lists.
pub struct Input<'a> {
    pub releases: &'a [EconomicEvent],
    /// Whether an answer for this week has come.
    pub answered: bool,
    pub failed: bool,
    pub countries: &'a [Country],
    pub filters: &'a Filters,
    pub reminders: &'a Reminders,
    /// The moment the charts stand at: a replay has no figure for what came out later.
    pub now_ms: i64,
    pub replay: bool,
    /// The Monday of the week [`Self::releases`] were asked for.
    pub monday: i64,
    /// The tab the panel is in: popovers of two windows must not share an id.
    pub tab: u64,
    /// Cached BLS breakdown for `state.breakdown`, when the drill-down view is open.
    pub bls: Option<&'a BlsView>,
}

/// What the panel asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Close,
    SetFilters(Filters),
    SetReminders(Reminders),
    RefreshBls(BlsReport),
}

pub fn show(ui: &mut Ui, state: &mut PanelState, input: &Input) -> Option<Action> {
    let mut action = None;
    // The content fills the panel however short it is.
    ui.set_min_height(ui.available_height());
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    let area = ui.available_rect_before_wrap();
    ui.painter().rect_filled(area, 0., theme::floating());
    if let Some(report) = state.breakdown {
        return breakdown::show(ui, state, input, report);
    }
    let room = area.left() - ui.ctx().content_rect().left();
    let beside = room >= 300.;
    if state.filter_view.open && !beside {
        let change = state.filter_view.show(ui, input);
        if change.is_some() {
            state.reveal = state.top.or(state.reveal);
        }
        return change.map(Action::SetFilters);
    }
    header(ui, &mut action, input);
    week_bar(ui, state, input);
    kit::panel_divider(ui);
    if state.filter_view.open && beside && action.is_none() {
        // Cover the neighbouring chart only while editing. Keep the actual week in its
        // dock, with the same scroll state and live filter preview.
        let width = room.min(area.width().max(480.));
        let size = vec2(width, area.height());
        let choice = egui::Area::new(Id::unique(("calendar-filters", input.tab)))
            .order(egui::Order::Foreground)
            .movable(false)
            .fade_in(false)
            .fixed_pos(area.min - vec2(width, 0.))
            .default_size(size)
            .show(ui.ctx(), |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                ui.set_clip_rect(ui.max_rect());
                ui.painter()
                    .rect_filled(ui.max_rect(), 0., theme::surface());
                ui.painter().vline(
                    ui.max_rect().right() - 0.5,
                    ui.max_rect().y_range(),
                    egui::Stroke::new(1., theme::separator()),
                );
                state.filter_view.show(ui, input)
            })
            .inner;
        if let Some(filters) = choice {
            action = Some(Action::SetFilters(filters));
        }
    }
    if matches!(action, Some(Action::SetFilters(_))) {
        state.reveal = state.top.or(state.reveal);
    }
    if input.failed && !input.releases.is_empty() {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 8))
            .show(ui, |ui| {
                ui.label(kit::text(
                    tr!("Calendar refresh failed. Showing the last available events."),
                    kit::size::SUBHEADLINE,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            });
    }
    // Another week was just picked: the releases at hand are still the last one's.
    if state.monday != input.monday {
        ui.ctx().request_repaint();
        return action;
    }
    let days = week::days(
        input.releases,
        state.monday,
        input.filters,
        effective_offset_secs,
    );
    week_view::show(ui, state, input, &days);
    action
}

fn header(ui: &mut Ui, action: &mut Option<Action>, input: &Input) {
    let reminders = input.reminders;
    let width = ui.available_width();
    if !input.replay {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(
                60_000 - input.now_ms.rem_euclid(60_000) as u64,
            ));
    }
    ui.allocate_ui_with_layout(
        vec2(width, TOOLBAR_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(MARGIN);
            let height = kit::size::TITLE2;
            let words = kit::galley_fitted(
                ui,
                tr!("Economic calendar"),
                height,
                kit::SEMIBOLD,
                theme::text_primary(),
                (width - 98. - crate::ui::watchlist::frame::controls_width(ui)).max(1.),
            );
            let (rect, _) = ui.allocate_exact_size(words.size(), Sense::hover());
            ui.painter().galley(rect.min, words, theme::text_primary());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                let close = icons::button(
                    ui,
                    Icon::Xmark,
                    BUTTON,
                    theme::text_secondary(),
                    tr!("Close economic calendar"),
                );
                if close.clicked() {
                    *action = Some(Action::Close);
                }
                crate::ui::watchlist::frame::controls(ui);
                let bell_tint = if reminders.enabled {
                    theme::text_primary()
                } else {
                    theme::text_secondary()
                };
                let bell = icons::button(ui, Icon::Bell, BUTTON, bell_tint, tr!("Event reminders"));
                let items = [tr!("Off"), "5m", "15m", "30m", tr!("High impact only")];
                kit::fitted_menu(ui, &bell, egui::RectAlign::BOTTOM_END, &items, |ui| {
                    if kit::menu_item_marked(ui, Icon::Check, tr!("Off"), !reminders.enabled) {
                        *action = Some(Action::SetReminders(Reminders {
                            enabled: false,
                            ..*reminders
                        }));
                        ui.close();
                    }
                    for mins in [5_i64, 15, 30] {
                        let label = match mins {
                            5 => "5m",
                            15 => "15m",
                            _ => "30m",
                        };
                        if kit::menu_item_marked(
                            ui,
                            Icon::Check,
                            label,
                            reminders.enabled && reminders.lead_minutes == mins,
                        ) {
                            *action = Some(Action::SetReminders(Reminders {
                                enabled: true,
                                lead_minutes: mins,
                                ..*reminders
                            }));
                            ui.close();
                        }
                    }
                    kit::menu_separator(ui);
                    if kit::menu_item_marked(
                        ui,
                        Icon::Check,
                        tr!("High impact only"),
                        reminders.high_only,
                    ) {
                        *action = Some(Action::SetReminders(Reminders {
                            high_only: !reminders.high_only,
                            ..*reminders
                        }));
                        ui.close();
                    }
                });
                let mut time = week_view::clock(input.now_ms);
                if width >= 460. {
                    time.push_str("  ");
                    time.push_str(&week_view::zone());
                }
                let text = kit::galley(
                    ui,
                    &time,
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                    f32::INFINITY,
                );
                if ui.available_width() > text.size().x + 12. {
                    ui.add_space(8.);
                    let (area, response) = ui.allocate_exact_size(text.size(), Sense::hover());
                    ui.painter().galley(area.min, text, theme::text_secondary());
                    response.on_hover_text(week_view::zone());
                }
            });
        },
    );
}

/// One click for either adjacent week or today. The date opens the month picker.
fn week_bar(ui: &mut Ui, state: &mut PanelState, input: &Input) {
    let width = ui.available_width();
    let range = tr!(
        "{from} – {to}",
        from = short_date(state.monday),
        to = short_date(state.monday + 6)
    );
    let today = kit::push_button_width(ui, None, tr!("Today"));
    let range_width = kit::push_button_width(ui, None, &range);
    let inline = width >= 2. * MARGIN + BUTTON * 2. + range_width + today + 148.;
    ui.allocate_ui_with_layout(
        vec2(width, WEEK_HEIGHT + 8.),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(MARGIN - 6.);
            let nav = |ui: &mut Ui, icon, title| {
                icons::button(ui, icon, BUTTON, theme::text_secondary(), title).clicked()
            };
            if nav(ui, Icon::ChevronLeft, tr!("Previous week")) {
                state.move_week(-7);
            }
            week_button(ui, state, input.now_ms, input.tab, &range);
            if nav(ui, Icon::ChevronRight, tr!("Next week")) {
                state.move_week(7);
            }
            if ui.available_width() >= today + MARGIN + 4. {
                ui.add_space(6.);
                if kit::push_button(ui, None, tr!("Today"), true).clicked() {
                    state.pick(week::local_day(input.now_ms, effective_offset_secs));
                }
            } else if nav(ui, Icon::Calendar, tr!("Today")) {
                state.pick(week::local_day(input.now_ms, effective_offset_secs));
            }
            if inline {
                filters::summary(ui, input, &mut state.filter_view, true);
            }
        },
    );
    if !inline {
        filters::summary(ui, input, &mut state.filter_view, false);
    }
}

impl PanelState {
    fn pick(&mut self, day: i64) {
        let filters = std::mem::take(&mut self.filter_view);
        *self = Self::at(day);
        self.filter_view = filters;
    }

    fn move_week(&mut self, days: i64) {
        self.pick(self.monday + days);
        self.reveal = None;
        self.picked_day = None;
    }
}

fn short_date(day: i64) -> String {
    let (year, month, day) = civil_from_days(day);
    datetime::month_day(year, month, day)
}

fn week_button(ui: &mut Ui, state: &mut PanelState, now_ms: i64, tab: u64, range: &str) {
    let response = ui.add(
        egui::Button::new(kit::text(
            range,
            kit::size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
        ))
        .frame(false)
        .min_size(vec2(0., BUTTON)),
    );
    let id = Id::unique(("calendar-week", tab));
    let today = week::local_day(now_ms, effective_offset_secs);
    let picked =
        date_picker::show_week_popover(ui, id, &response, date_of(state.monday), date_of(today));
    if let Some(day) = picked {
        let day = days_from_civil(day.year, day.month, day.day);
        state.pick(day);
    }
}

fn date_of(day: i64) -> date_picker::Day {
    let (year, month, day) = civil_from_days(day);
    date_picker::Day { year, month, day }
}

fn sector_label(sector: Sector) -> &'static str {
    match sector {
        Sector::Gdp => tr_c!("economic category", "GDP"),
        Sector::Jobs => tr_c!("economic category", "Jobs"),
        Sector::Prices => tr_c!("economic category", "Prices"),
        Sector::Money => tr_c!("economic category", "Money"),
        Sector::Trade => tr_c!("economic category", "Trade"),
        Sector::Government => tr_c!("economic category", "Government"),
        Sector::Business => tr_c!("economic category", "Business"),
        Sector::Consumer => tr_c!("economic category", "Consumer"),
        Sector::Housing => tr_c!("economic category", "Housing"),
        Sector::Market => tr_c!("economic category", "Markets"),
        Sector::Holidays => tr_c!("economic category", "Holidays"),
    }
}

/// The day's name over its releases, today's with a bar at its side; returns where it was drawn.
fn day_heading(ui: &mut Ui, day: i64, today: bool) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 25.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::quaternary(0.35));
    if today {
        let bar = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
        ui.painter().rect_filled(bar, 0.0, theme::text_primary());
    }
    let name = datetime::weekday_month_day(civil_from_days(day), false);
    let name = if today {
        format!("{} · {}", name, tr!("Today"))
    } else {
        name
    };
    let galley = kit::galley(
        ui,
        &name,
        kit::size::SUBHEADLINE,
        kit::SEMIBOLD,
        if today {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
        rect.width() - 2.0 * MARGIN,
    );
    ui.painter().galley(
        egui::pos2(
            rect.left() + MARGIN,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        egui::Color32::PLACEHOLDER,
    );
    rect
}

/// The clock time of a release in the chart's zone, empty where only its date is known.
pub(crate) fn time_of(release: &EconomicEvent) -> String {
    if !release.exact_time {
        return "—".to_owned();
    }
    week_view::clock(release.at_ms)
}

/// What stands under the heading of a day with nothing listed.
fn no_events(ui: &mut Ui) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(MARGIN as i8, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(kit::text(
                tr!("No events"),
                kit::size::SUBHEADLINE,
                kit::REGULAR,
                theme::text_secondary(),
            ));
        });
}

/// The width of the times' column: a 12-hour clock writes longer ones.
fn time_width(ui: &Ui) -> f32 {
    [0, 10, 22]
        .map(|hour| moment_format::active().time_text(hour, 30, None))
        .iter()
        .map(|time| {
            kit::galley(
                ui,
                time,
                kit::size::SUBHEADLINE,
                kit::REGULAR,
                theme::text_secondary(),
                f32::INFINITY,
            )
            .size()
            .x
            .ceil()
        })
        .fold(TIME_WIDTH, f32::max)
}

/// What stands where the rows would: loading, a failure, or a week with nothing to list.
fn empty(ui: &mut Ui, input: &Input, monday: i64) {
    let area = ui.available_rect_before_wrap();
    if !input.answered && !input.failed {
        kit::loading::message(ui, area, tr!("Loading the economic calendar…"));
        return;
    }
    // The days either side of the week come with it, and are not the week's.
    let none = !input.releases.iter().any(|release| {
        (monday..monday + 7).contains(&week::day_of(release, effective_offset_secs))
    });
    let text = if none && input.failed {
        tr!("The economic calendar could not be loaded.")
    } else if none {
        tr!("No releases for this week. The calendar reaches about 90 days back and ahead.")
    } else {
        tr!("No releases match the filters this week.")
    };
    egui::Frame::new()
        .inner_margin(egui::Margin::same(MARGIN as i8))
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(kit::text(
                    text,
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                ))
                .wrap(),
            );
        });
}

#[cfg(test)]
mod tests;
