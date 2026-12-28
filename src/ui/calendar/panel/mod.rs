//! The economic calendar: a docked panel listing one week's releases day by day, as TradingView's
//! Calendar panel does. A header, the week and the filters, then the rows. It reads what it is
//! handed and returns what it was asked to change.

mod filters;
use crate::i18n::{datetime, tr, tr_c};
use crate::model::chart::moment_format;
use crate::model::timezone::effective_offset_secs;
use crate::ui::icons::{self, Icon};
use crate::ui::kit;
use crate::ui::kit::date_picker;
use crate::ui::theme;
use eframe::egui::{self, Align, Id, Layout, Rect, Sense, Ui, Vec2, vec2};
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
}

/// What the panel asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Close,
    SetFilters(Filters),
    SetReminders(Reminders),
}

pub fn show(ui: &mut Ui, state: &mut PanelState, input: &Input) -> Option<Action> {
    let mut action = None;
    // The content fills the panel however short it is.
    ui.set_min_height(ui.available_height());
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    header(ui, &mut action, &mut state.filter_view, input.reminders);
    kit::panel_divider(ui);
    if state.filter_view.open {
        if let Some(filters) = state.filter_view.show(ui, input) {
            state.reveal = state.top.or(state.reveal);
            return Some(Action::SetFilters(filters));
        }
        return action;
    }
    week_bar(ui, state, input);
    filters::summary(ui, input, &mut state.filter_view);
    kit::panel_divider(ui);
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
    if days.is_empty() {
        empty(ui, input, state.monday);
        return action;
    }
    let today = week::local_day(input.now_ms, effective_offset_secs);
    let time_width = time_width(ui);
    egui::ScrollArea::vertical()
        .id_salt(("economic-calendar", state.monday))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let reveal = state.reveal.take();
            let mut listed = days.iter().peekable();
            // Omit empty dates except for the requested day. This keeps weekends from
            // burying the last release and acknowledges a deliberately chosen empty date.
            state.top = None;
            for day in state.monday..state.monday + 7 {
                if !listed.peek().is_some_and(|(of, _)| *of == day) && state.picked_day != Some(day)
                {
                    continue;
                }
                let heading = day_heading(ui, day, day == today);
                if reveal == Some(day) {
                    ui.scroll_to_rect(heading, Some(Align::TOP));
                }
                // The clip reaches a little past the list, and a scroll stops a little short.
                let slack = heading.height() / 2.0;
                if heading.top() <= ui.clip_rect().top() + slack || state.top.is_none() {
                    state.top = Some(day);
                }
                match listed.next_if(|(of, _)| *of == day) {
                    Some((_, releases)) => {
                        for release in releases {
                            row(ui, release, input, time_width);
                            kit::divider(ui);
                        }
                    }
                    None => no_events(ui),
                }
            }
        });
    action
}

fn header(
    ui: &mut Ui,
    action: &mut Option<Action>,
    filters: &mut filters::View,
    reminders: &Reminders,
) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, TOOLBAR_HEIGHT),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(MARGIN);
            ui.label(kit::text(
                tr!("Economic calendar"),
                kit::size::HEADLINE,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                if filters.open {
                    if kit::push_button(ui, None, tr!("Done"), true).clicked() {
                        filters.open = false;
                        filters.query.clear();
                    }
                    return;
                }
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
            });
        },
    );
}

/// One click for either adjacent week or today. The date opens the month picker.
fn week_bar(ui: &mut Ui, state: &mut PanelState, input: &Input) {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, WEEK_HEIGHT + 8.),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.add_space(MARGIN - 6.);
            let nav = |ui: &mut Ui, icon, title| {
                icons::button(ui, icon, BUTTON, theme::text_secondary(), title).clicked()
            };
            if nav(ui, Icon::ChevronLeft, tr!("Previous week")) {
                *state = PanelState::at(state.monday - 7);
                state.reveal = None;
                state.picked_day = None;
            }
            week_button(ui, state, input.now_ms, input.tab);
            if nav(ui, Icon::ChevronRight, tr!("Next week")) {
                *state = PanelState::at(state.monday + 7);
                state.reveal = None;
                state.picked_day = None;
            }
            if ui.available_width() >= kit::push_button_width(ui, None, tr!("Today")) + MARGIN {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(MARGIN);
                    if kit::push_button(ui, None, tr!("Today"), true).clicked() {
                        *state =
                            PanelState::at(week::local_day(input.now_ms, effective_offset_secs));
                    }
                });
            }
        },
    );
}

fn short_date(day: i64) -> String {
    let (year, month, day) = civil_from_days(day);
    datetime::month_day(year, month, day)
}

fn week_button(ui: &mut Ui, state: &mut PanelState, now_ms: i64, tab: u64) {
    let range = tr!(
        "{from} – {to}",
        from = short_date(state.monday),
        to = short_date(state.monday + 6)
    );
    let response = kit::push_button(ui, Some(Icon::Calendar), &range, true);
    let id = Id::unique(("calendar-week", tab));
    let today = week::local_day(now_ms, effective_offset_secs);
    let picked =
        date_picker::show_week_popover(ui, id, &response, date_of(state.monday), date_of(today));
    if let Some(day) = picked {
        let day = days_from_civil(day.year, day.month, day.day);
        *state = PanelState::at(day);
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
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, theme::quaternary(0.35));
    if today {
        let bar = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
        ui.painter().rect_filled(bar, 0.0, theme::text_primary());
    }
    let name = datetime::weekday_month_day(civil_from_days(day), false);
    let galley = kit::galley(
        ui,
        &name,
        kit::size::SUBHEADLINE,
        kit::SEMIBOLD,
        theme::text_primary(),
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
    let offset_ms = effective_offset_secs(release.at_ms).saturating_mul(1_000);
    let seconds = (release.at_ms + offset_ms)
        .div_euclid(1_000)
        .rem_euclid(86_400) as u32;
    moment_format::active().time_text(seconds / 3_600, seconds % 3_600 / 60, None)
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

fn row(ui: &mut Ui, release: &EconomicEvent, input: &Input, time_width: f32) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(MARGIN as i8, 8))
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(time_width);
                    ui.label(kit::text(
                        time_of(release),
                        kit::size::SUBHEADLINE,
                        kit::MEDIUM,
                        theme::text_primary(),
                    ))
                    .on_hover_text({
                        use crate::model::timezone::{self, ChartTimezone};
                        crate::ui::settings::timezone_label(match timezone::active_timezone() {
                            ChartTimezone::Exchange => ChartTimezone::System,
                            other => other,
                        })
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(kit::text(
                            release.country.to_ascii_uppercase(),
                            kit::size::CAPTION,
                            kit::MEDIUM,
                            theme::text_secondary(),
                        ));
                        super::importance_bars(ui, release.importance);
                    });
                });
                ui.vertical(|ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(kit::text(
                            release.name.as_str(),
                            kit::size::CALLOUT,
                            kit::MEDIUM,
                            theme::text_primary(),
                        ))
                        .wrap(),
                    );
                    super::figures(ui, release, input.now_ms, input.replay);
                });
            });
        });
}

/// What stands where the rows would: loading, a failure, or a week with nothing to list.
fn empty(ui: &mut Ui, input: &Input, monday: i64) {
    let area = ui.available_rect_before_wrap();
    if !input.answered {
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
mod tests {
    use super::*;

    /// Monday 2026-12-21, in days from 1970.
    const MONDAY: i64 = 20_808;

    /// Thirty releases on each of `days`, at noon UTC.
    fn releases_on(days: &[i64]) -> Vec<EconomicEvent> {
        days.iter()
            .flat_map(|&day| std::iter::repeat_n(day, 30))
            .map(|day| EconomicEvent {
                at_ms: day * 86_400_000 + 43_200_000,
                country: "us".into(),
                name: "CPI".into(),
                actual: None,
                forecast: None,
                prior: None,
                unit: Default::default(),
                digits: 1,
                exact_time: true,
                importance: Default::default(),
                sector: None,
            })
            .collect()
    }

    /// Draws the panel for a few frames with the releases of the week from `monday`.
    fn draw(state: &mut PanelState, releases: &[EconomicEvent], monday: i64) {
        let filters = Filters::default();
        let reminders = Reminders::default();
        let input = Input {
            releases,
            answered: true,
            failed: false,
            countries: &[],
            filters: &filters,
            reminders: &reminders,
            now_ms: MONDAY * 86_400_000,
            replay: false,
            monday,
            tab: 1,
        };
        let ctx = egui::Context::default();
        crate::ui::theme::install_offscreen(&ctx);
        for frame in 0..6 {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Default::default(), vec2(340.0, 600.0))),
                time: Some(f64::from(frame)),
                ..Default::default()
            };
            let mut output = ctx.run_ui(raw, |ui| {
                show(ui, state, &input);
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn the_day_asked_for_is_the_one_a_change_of_filters_keeps() {
        let mut state = PanelState::at(MONDAY + 1);
        draw(&mut state, &releases_on(&[MONDAY, MONDAY + 1]), MONDAY);
        assert_eq!(state.top, Some(MONDAY + 1));
    }

    /// The frame a week is picked in still has the last week's releases, which reach into the
    /// next Monday: listing them would scroll to a day that is about to move.
    #[test]
    fn a_picked_day_waits_for_its_own_week() {
        let thursday = MONDAY + 10;
        let mut state = PanelState::at(thursday);
        draw(&mut state, &releases_on(&[MONDAY + 1, MONDAY + 7]), MONDAY);
        assert_eq!(state.reveal, Some(thursday));
        draw(
            &mut state,
            &releases_on(&[MONDAY + 7, thursday]),
            MONDAY + 7,
        );
        assert_eq!(state.top, Some(thursday));
    }

    #[test]
    fn calendar_controls_filter_the_list_and_keep_future_actuals_private_in_replay() {
        use crate::model::timezone::{ChartTimezone, with_timezone};
        use crate::store::Store;
        use crate::ui::render_tests::Clicker;
        use local_charts_calendar::Importance::{High, Low, Medium};
        with_timezone(ChartTimezone::NewYork, || {
            let data = [
                (0, 13, 30, "Core CPI m/m", High, Some(0.3), Some(0.2), true),
                (0, 13, 30, "CPI y/y", High, Some(2.9), Some(2.7), true),
                (
                    0,
                    15,
                    0,
                    "Business inventories",
                    Low,
                    Some(0.2),
                    Some(0.3),
                    true,
                ),
                (
                    1,
                    13,
                    30,
                    "Initial Jobless Claims",
                    High,
                    Some(999.0),
                    Some(218.),
                    false,
                ),
                (
                    1,
                    13,
                    30,
                    "Continuing Jobless Claims",
                    Medium,
                    None,
                    Some(1850.),
                    false,
                ),
                (
                    2,
                    19,
                    0,
                    "Fed Interest Rate Decision",
                    High,
                    None,
                    Some(4.0),
                    true,
                ),
                (2, 19, 30, "FOMC Press Conference", High, None, None, false),
            ];
            let releases: Vec<_> = data
                .into_iter()
                .map(
                    |(day, hour, minute, name, importance, actual, forecast, percent)| {
                        EconomicEvent {
                            at_ms: (MONDAY + day) * 86_400_000 + hour * 3_600_000 + minute * 60_000,
                            name: name.into(),
                            importance,
                            actual,
                            forecast,
                            prior: forecast.map(|v| if percent { v - 0.1 } else { v + 4. }),
                            unit: local_charts_calendar::Unit {
                                percent,
                                scale: if percent { None } else { Some('K') },
                            },
                            digits: if percent { 1 } else { 0 },
                            sector: Some(Sector::Prices),
                            ..releases_on(&[MONDAY]).pop().unwrap()
                        }
                    },
                )
                .collect();
            for width in [402., 300.] {
                let mut screen = Clicker::new(vec2(width, 760.));
                let db = Store::open_in_memory().unwrap();
                let mut state = PanelState::at(MONDAY);
                let mut body = |ui: &mut Ui| {
                    let filters = db.calendar_filters();
                    let reminders = Reminders::default();
                    let input = Input {
                        releases: &releases,
                        answered: true,
                        failed: false,
                        countries: &[],
                        filters: &filters,
                        reminders: &reminders,
                        now_ms: MONDAY * 86_400_000 + 60_000_000,
                        replay: true,
                        monday: state.monday,
                        tab: 5,
                    };
                    if let Some(Action::SetFilters(next)) = show(ui, &mut state, &input) {
                        db.set_calendar_filters(&next).unwrap();
                    }
                };
                for _ in 0..4 {
                    screen.frame(vec![], &mut body);
                }
                assert!(screen.words().iter().any(|s| s == "Business inventories"));
                assert!(!screen.words().iter().any(|s| s.contains("999K")));
                screen.save(&format!("calendar-week-{width}"), &mut body);
                let label = screen
                    .words()
                    .into_iter()
                    .find(|w| w.contains("All impact"))
                    .unwrap();
                screen.click_text(&label, &mut body);
                screen.click_text("U.S. highlights", &mut body);
                assert_eq!(*db.calendar_filters(), Filters::us_highlights());
                screen.save(&format!("calendar-preset-{width}"), &mut body);
                screen.click_text("High", &mut body);
                assert_eq!(db.calendar_filters().impacts, [High].into());
                screen.click_text("Medium", &mut body);
                assert_eq!(db.calendar_filters().impacts, [High, Medium].into());
                screen.frame(vec![egui::Event::PointerGone], &mut body);
                screen.save(&format!("calendar-filters-{width}"), &mut body);
                screen.click_text("Done", &mut body);
                assert!(
                    screen
                        .words()
                        .iter()
                        .any(|s| s == "Continuing Jobless Claims")
                );
                assert!(!screen.words().iter().any(|s| s == "Business inventories"));
                assert!(!screen.words().iter().any(|s| s.contains("999K")));
            }
        });
    }
}
