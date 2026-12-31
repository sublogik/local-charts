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
        bls: None,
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

fn sample_week() -> Vec<EconomicEvent> {
    use local_charts_calendar::Importance::{High, Low, Medium};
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
        (
            1,
            15,
            0,
            "Consumer confidence",
            Medium,
            Some(104.1),
            Some(103.5),
            false,
        ),
        (
            2,
            15,
            30,
            "Crude oil inventories",
            Medium,
            Some(-1.2),
            Some(-0.8),
            false,
        ),
        (3, 13, 30, "Core PCE m/m", High, None, Some(0.2), true),
        (3, 15, 0, "New home sales", Medium, None, Some(701.), false),
    ];
    data.into_iter()
        .map(
            |(day, hour, minute, name, importance, actual, forecast, percent)| EconomicEvent {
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
            },
        )
        .collect()
}

#[test]
fn calendar_controls_filter_the_list_and_keep_future_actuals_private_in_replay() {
    use crate::model::timezone::{ChartTimezone, with_timezone};
    use crate::store::Store;
    use crate::ui::render_tests::Clicker;
    use local_charts_calendar::Importance::{High, Medium};
    with_timezone(ChartTimezone::NewYork, || {
        let releases = sample_week();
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
                    bls: None,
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
            screen.click("Filters", &mut body);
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

use crate::model::timezone::{ChartTimezone, with_timezone};
use crate::ui::render_tests::{Clicker, gallery_dir};

fn calendar_input<'a>(
    events: &'a [EconomicEvent],
    filters: &'a Filters,
    reminders: &'a Reminders,
) -> Input<'a> {
    Input {
        releases: events,
        answered: true,
        failed: false,
        countries: &[],
        filters,
        reminders,
        now_ms: (MONDAY + 2) * 86_400_000 + 18 * 3_600_000 + 42 * 60_000 + 18_000,
        replay: false,
        monday: MONDAY,
        tab: 19,
        bls: None,
    }
}

#[test]
fn upcoming_skips_all_day_events_and_respects_the_shown_week_and_filters() {
    let mut events = sample_week();
    let mut holiday = events[0].clone();
    holiday.exact_time = false;
    holiday.at_ms = MONDAY * 86_400_000;
    let mut outside = events[0].clone();
    outside.at_ms = (MONDAY + 7) * 86_400_000;
    events.extend([holiday, outside]);
    let days = week::days(&events, MONDAY, &Filters::us_highlights(), |_| 0);
    let now = MONDAY * 86_400_000;
    assert_eq!(
        week_view::next_release(&days, now - 1).unwrap().name,
        "Core CPI m/m"
    );
    assert_eq!(
        week_view::next_release(&days, events[0].at_ms)
            .unwrap()
            .name,
        "Initial Jobless Claims"
    );
    assert!(week_view::next_release(&days, now + 5 * 86_400_000).is_none());
}

#[test]
fn calendar_moves_between_dock_overlay_and_window_without_resetting_the_week() {
    use crate::ui::watchlist::frame::{self, Outcome, WindowOutcome};

    let mut screen = Clicker::new(vec2(1100., 720.));
    let mut state = PanelState::at(MONDAY);
    let mut detached = false;
    let events = sample_week();
    let reminders = Reminders::default();
    let filters = Filters::united_states();
    let mut body = |ui: &mut Ui| {
        if detached {
            if matches!(
                frame::window(ui, egui::Id::unique("calendar_placement"), |ui| {
                    show(
                        ui,
                        &mut state,
                        &calendar_input(&events, &filters, &reminders),
                    )
                }),
                WindowOutcome::Dock(_)
            ) {
                detached = false;
            }
            return;
        }
        if matches!(
            frame::panel(
                ui,
                egui::Id::unique("calendar_placement"),
                [402., 300., 620.],
                |ui| {
                    show(
                        ui,
                        &mut state,
                        &calendar_input(&events, &filters, &reminders),
                    )
                },
            ),
            Outcome::Detach(_)
        ) {
            detached = true;
        }
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut body);
    }
    screen.click("Next week", &mut body);
    for label in [
        "Show over chart",
        "Dock in sidebar",
        "Open in a window",
        "Dock in sidebar",
    ] {
        screen.click(label, &mut body);
        screen.frame(vec![], &mut body);
    }
    assert!(!detached);
    assert_eq!(state.monday, MONDAY + 7);
}

#[test]
fn reminders_and_week_navigation_work_with_a_filter_preview_open() {
    let mut screen = Clicker::new(vec2(1200., 700.));
    let mut state = PanelState::at(MONDAY);
    let events = sample_week();
    let mut reminders = Reminders::default();
    let mut filters = Filters::united_states();
    let mut body = |ui: &mut Ui| {
        let rect = ui.max_rect().with_min_x(606.);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            let input = calendar_input(&events, &filters, &reminders);
            match show(ui, &mut state, &input) {
                Some(Action::SetReminders(new)) => reminders = new,
                Some(Action::SetFilters(new)) => filters = new,
                _ => {}
            }
        });
    };
    screen.frame(vec![], &mut body);
    screen.frame(vec![], &mut body);
    screen.click("Filters", &mut body);
    screen.click_text("U.S. highlights", &mut body);
    screen.click("Event reminders", &mut body);
    screen.click_text("30m", &mut body);
    screen.click("Next week", &mut body);
    assert_eq!(state.monday, MONDAY + 7);
    assert!(state.filter_view.open);
    assert_eq!(filters, Filters::us_highlights());
    assert!(reminders.enabled);
    assert_eq!(reminders.lead_minutes, 30);
}

/// Physical window widths. The host's dock grows to 620 points. When the filter
/// panel fits next to it the same window shows both, otherwise it replaces the list.
#[test]
#[ignore = "writes the economic calendar design matrix"]
fn calendar_design_gallery() {
    use crate::i18n::{Locale, with_locale};
    use filters::Page;
    if gallery_dir().is_none() {
        return;
    }
    let _theme = theme::RestoreDefaultTheme;
    let mut week = sample_week();
    let mut holiday = week[0].clone();
    holiday.name = "Christmas Day".into();
    holiday.at_ms = (MONDAY + 4) * 86_400_000;
    holiday.exact_time = false;
    holiday.importance = Default::default();
    holiday.sector = Some(Sector::Holidays);
    holiday.actual = None;
    holiday.forecast = None;
    holiday.prior = None;
    week.push(holiday);
    let countries: Vec<_> = [
        "us", "gb", "cn", "de", "fr", "ch", "jp", "kr", "ca", "au", "br", "nz", "mx", "se", "tr",
        "za", "in", "no", "es", "id", "it", "dk",
    ]
    .into_iter()
    .map(|code| Country {
        code: code.into(),
        name: code.to_ascii_uppercase(),
    })
    .collect();
    let all = Filters::united_states();
    let preset = Filters::us_highlights();
    let reminders = Reminders {
        enabled: true,
        ..Default::default()
    };
    with_timezone(ChartTimezone::NewYork, || {
        for lang in ["en", "de", "en-XA"] {
            with_locale(Locale::from_tag(lang).unwrap(), || {
                for (name, look) in [
                    ("dark", theme::AppTheme::Dark),
                    ("light", theme::AppTheme::Light),
                ] {
                    for width in [620, 960, 1280, 1920] {
                        for scale in [1., 1.5, 2.] {
                            if lang != "de" && (width != 1280 || scale != 1.) {
                                continue;
                            }
                            let size = vec2(
                                width as f32 / scale,
                                (width as f32 * 0.56).clamp(720., 1080.) / scale,
                            );
                            let dock = (size.x * 0.495).clamp(300., 620.);
                            for scene in [
                                "week",
                                "events",
                                "countries",
                                "categories",
                                "search",
                                "empty",
                                "filtered",
                                "loading",
                                "error",
                                "cached",
                                "replay",
                                "reminders",
                                "date",
                            ] {
                                let mut input = calendar_input(&week, &all, &reminders);
                                input.countries = &countries;
                                let mut state = PanelState::at(MONDAY);
                                state.reveal = None;
                                state.filter_view.open = matches!(
                                    scene,
                                    "events" | "countries" | "categories" | "search"
                                );
                                match scene {
                                    "events" => input.filters = &preset,
                                    "countries" => state.filter_view.page = Page::Countries,
                                    "categories" => state.filter_view.page = Page::Categories,
                                    "search" => state.filter_view.query = "XYZ".into(),
                                    "loading" => {
                                        input.answered = false;
                                        input.releases = &[];
                                    }
                                    "empty" => input.releases = &[],
                                    "filtered" => {
                                        input.releases = &week[2..3];
                                        input.filters = &preset;
                                    }
                                    "error" => {
                                        input.failed = true;
                                        input.releases = &[];
                                    }
                                    "cached" => input.failed = true,
                                    "replay" => {
                                        input.replay = true;
                                        input.now_ms = MONDAY * 86_400_000 + 60_000_000;
                                    }
                                    _ => {}
                                }
                                let mut screen = Clicker::new(size);
                                // Screen starts with a pending 2x zoom. Apply it before
                                // choosing 1x, otherwise egui treats 1x as a no-op.
                                screen.frame(vec![], &mut |_| {});
                                let ctx = screen.context();
                                theme::apply(&ctx, look);
                                ctx.set_pixels_per_point(scale);
                                let mut body = |ui: &mut Ui| {
                                    let rect = ui.max_rect().with_min_x(size.x - dock);
                                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                                        show(ui, &mut state, &input);
                                    });
                                };
                                for _ in 0..3 {
                                    screen.frame(vec![], &mut body);
                                }
                                assert_eq!(ctx.pixels_per_point(), scale);
                                if scene == "reminders" {
                                    screen.click(tr!("Event reminders"), &mut body);
                                }
                                if scene == "date" {
                                    let label = tr!(
                                        "{from} – {to}",
                                        from = short_date(MONDAY),
                                        to = short_date(MONDAY + 6)
                                    );
                                    screen.click_text(&label, &mut body);
                                }
                                screen.save(
                                    &format!(
                                        "calendar-{scene}-{lang}-{name}-{width}-{}",
                                        (scale * 100.) as i32
                                    ),
                                    &mut body,
                                );
                            }
                        }
                    }
                }
            });
        }
    });
}

#[test]
fn counts_hold_the_other_filters_fixed_and_ignore_the_padding_days() {
    use filters::Page;
    use local_charts_calendar::Importance;
    let mut base = sample_week()[0].clone();
    base.sector = Some(Sector::Prices);
    base.country = "us".into();
    base.importance = Importance::High;
    let mut other_country = base.clone();
    other_country.country = "is".into();
    let mut other_category = base.clone();
    other_category.sector = Some(Sector::Money);
    let mut other_name = base.clone();
    other_name.name = "PPI m/m".to_owned();
    let mut last_week = base.clone();
    last_week.at_ms -= 7 * 86_400_000;
    let mut other_impact = base.clone();
    other_impact.importance = Importance::Low;
    let week = [
        base,
        other_name,
        other_category,
        other_country,
        last_week,
        other_impact,
    ];
    let mut filters = Filters::united_states();
    filters.sectors.insert(Sector::Prices);
    filters.impacts.insert(Importance::High);
    filters.reports.insert(week::Report::Cpi);
    let reminders = Reminders::default();
    let input = calendar_input(&week, &filters, &reminders);
    for (page, index) in [
        (Page::Events, 1),
        (Page::Categories, 2),
        (Page::Countries, 3),
    ] {
        assert_eq!(
            filters::candidates(&input, page),
            vec![&week[0], &week[index]],
            "{page:?}"
        );
    }
}

#[test]
fn removing_one_member_from_top_economies_keeps_the_others_and_saved_countries() {
    let mut screen = Clicker::new(vec2(402., 720.));
    let mut state = PanelState::at(MONDAY);
    state.filter_view.open = true;
    state.filter_view.page = filters::Page::Countries;
    let events = sample_week();
    let reminders = Reminders::default();
    let mut filters = Filters::default();
    filters.countries.insert("is".into());
    let mut body = |ui: &mut Ui| {
        let input = calendar_input(&events, &filters, &reminders);
        if let Some(Action::SetFilters(chosen)) = show(ui, &mut state, &input) {
            filters = chosen;
        }
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut body);
    }
    screen.click_text("United States", &mut body);
    assert!(!filters.top_economies);
    assert!(!filters.countries.contains("us"));
    assert!(filters.countries.contains("is"));
    assert!(
        week::TOP_ECONOMIES
            .iter()
            .filter(|&&code| code != "us")
            .all(|&code| filters.countries.contains(code))
    );
}

fn synthetic_series(id: &str, base: f64, deltas: &[f64]) -> serde_json::Value {
    // Builds 14 chronological monthly observations ending in Nov 2026 (2025-10 .. 2026-11).
    let mut vals = Vec::with_capacity(deltas.len() + 1);
    let mut cur = base;
    vals.push(cur);
    for &d in deltas {
        cur += d;
        vals.push(cur);
    }
    let months = [
        (2025, "M10"),
        (2025, "M11"),
        (2025, "M12"),
        (2026, "M01"),
        (2026, "M02"),
        (2026, "M03"),
        (2026, "M04"),
        (2026, "M05"),
        (2026, "M06"),
        (2026, "M07"),
        (2026, "M08"),
        (2026, "M09"),
        (2026, "M10"),
        (2026, "M11"),
    ];
    let data: Vec<serde_json::Value> = months
        .iter()
        .zip(vals.iter())
        .rev()
        .map(|((year, period), val)| {
            serde_json::json!({
                "year": year.to_string(),
                "period": period,
                "value": format!("{val:.3}"),
            })
        })
        .collect();
    serde_json::json!({
        "seriesID": id,
        "data": data,
    })
}

fn sample_cpi_view() -> BlsView {
    let payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                synthetic_series("CUSR0000SA0", 327.0, &[0.6, 0.7, 0.5, 0.8, 0.7, 0.6, 0.8, 0.7, 0.9, 0.6, 0.8, 1.0, 1.0]),
                synthetic_series("CUSR0000SA0L1E", 318.0, &[0.7, 0.8, 0.9, 0.8, 0.7, 0.8, 0.9, 0.7, 0.8, 0.9, 0.8, 0.9, 1.0]),
                synthetic_series("CUSR0000SAH1", 402.0, &[1.2, 1.3, 1.1, 1.4, 1.3, 1.2, 1.1, 1.3, 1.2, 1.4, 1.3, 1.2, 1.5]),
                synthetic_series("CUSR0000SEHC", 415.0, &[1.3, 1.2, 1.3, 1.4, 1.2, 1.1, 1.3, 1.2, 1.3, 1.4, 1.2, 1.3, 1.4]),
                synthetic_series("CUSR0000SEHA", 422.0, &[1.4, 1.3, 1.2, 1.5, 1.3, 1.2, 1.4, 1.3, 1.2, 1.3, 1.4, 1.3, 1.3]),
                synthetic_series("CUSR0000SAF1", 331.0, &[0.4, 0.5, 0.3, 0.6, 0.5, 0.4, 0.6, 0.5, 0.7, 0.4, 0.6, 0.7, 0.8]),
                synthetic_series("CUSR0000SA0E", 282.0, &[-2.1, 1.4, -3.2, 2.5, -1.8, 1.1, -0.9, 2.2, -1.5, 0.8, -1.2, 1.9, 0.6]),
                synthetic_series("CUSR0000SASLE", 418.0, &[1.1, 1.2, 1.0, 1.3, 1.1, 1.2, 1.0, 1.1, 1.2, 1.3, 1.1, 1.2, 1.4]),
                synthetic_series("CUSR0000SETA02", 184.0, &[-1.2, -0.8, -0.5, 0.6, 1.1, 0.9, -0.4, -0.7, 0.5, 1.2, 1.5, 1.8, 2.1]),
                synthetic_series("CUSR0000SETA01", 178.0, &[0.1, -0.1, 0.0, 0.2, 0.1, -0.1, 0.1, 0.2, 0.0, 0.1, 0.2, 0.1, 0.3]),
                synthetic_series("CUSR0000SAM", 564.0, &[1.0, 1.2, 1.1, 1.4, 1.3, 1.2, 1.1, 1.4, 1.3, 1.2, 1.5, 1.4, 1.6]),
            ]
        }
    })
    .to_string();
    let parsed = local_charts_calendar::bls::parse_response(BlsReport::Cpi, &payload).unwrap();
    BlsView {
        data: Some(std::sync::Arc::new(parsed)),
        error: None,
        loading: false,
        answered: true,
    }
}

fn sample_employment_view() -> BlsView {
    let payload = serde_json::json!({
        "status": "REQUEST_SUCCEEDED",
        "Results": {
            "series": [
                synthetic_series("CES0000000001", 157_000.0, &[180.0, 195.0, 210.0, 165.0, 190.0, 150.0, 175.0, 140.0, 205.0, 160.0, 185.0, 112.0, 227.0]),
                synthetic_series("CES0500000001", 134_500.0, &[145.0, 160.0, 170.0, 130.0, 155.0, 120.0, 140.0, 110.0, 170.0, 125.0, 150.0, 80.0, 194.0]),
                synthetic_series("CES3000000001", 12_910.0, &[4.0, -6.0, 8.0, -12.0, 5.0, -3.0, 7.0, -10.0, 2.0, -8.0, -15.0, -22.0, 22.0]),
                synthetic_series("CES6562000001", 17_600.0, &[48.0, 52.0, 55.0, 44.0, 50.0, 46.0, 53.0, 49.0, 58.0, 51.0, 54.0, 50.0, 54.0]),
                synthetic_series("CES7000000001", 16_850.0, &[25.0, 32.0, 28.0, 18.0, 30.0, 22.0, 35.0, 20.0, 38.0, 27.0, 31.0, 15.0, 53.0]),
                synthetic_series("CES9000000001", 23_200.0, &[35.0, 35.0, 40.0, 35.0, 35.0, 30.0, 35.0, 30.0, 35.0, 35.0, 35.0, 32.0, 33.0]),
                synthetic_series("LNS14000000", 3.8, &[0.0, 0.1, 0.0, 0.1, 0.0, -0.1, 0.1, 0.1, 0.0, 0.1, -0.1, 0.1, 0.1]),
                synthetic_series("LNS13327709", 7.3, &[0.1, 0.1, 0.0, 0.1, 0.0, 0.1, 0.0, 0.1, 0.0, -0.1, 0.1, 0.0, 0.1]),
                synthetic_series("LNS11300000", 62.7, &[0.0, -0.1, 0.0, 0.1, 0.0, -0.1, 0.0, 0.1, -0.1, 0.0, -0.1, 0.0, -0.1]),
                synthetic_series("CES0500000003", 34.20, &[0.10, 0.11, 0.12, 0.09, 0.11, 0.12, 0.10, 0.12, 0.11, 0.10, 0.12, 0.13, 0.14]),
                synthetic_series("CES0500000002", 34.4, &[0.0, -0.1, 0.0, 0.1, -0.1, 0.0, 0.0, -0.1, 0.1, -0.1, 0.0, 0.0, 0.1]),
            ]
        }
    })
    .to_string();
    let parsed =
        local_charts_calendar::bls::parse_response(BlsReport::Employment, &payload).unwrap();
    BlsView {
        data: Some(std::sync::Arc::new(parsed)),
        error: None,
        loading: false,
        answered: true,
    }
}

#[test]
fn clicking_a_bls_release_opens_breakdown_switches_reports_returns_and_survives_detach_redock() {
    use crate::ui::watchlist::frame::{self, Outcome, WindowOutcome};
    use std::cell::{Cell, RefCell};

    let mut screen = Clicker::new(vec2(1100., 720.));
    let state = RefCell::new(PanelState::at(MONDAY));
    let detached = Cell::new(false);
    let refreshed = Cell::new(None);
    let events = sample_week();
    let reminders = Reminders::default();
    let filters = Filters::united_states();
    let cpi_view = sample_cpi_view();
    let emp_view = sample_employment_view();

    let mut body = |ui: &mut Ui| {
        let mut st = state.borrow_mut();
        let bls = match st.breakdown {
            Some(BlsReport::Cpi) => Some(&cpi_view),
            Some(BlsReport::Employment) => Some(&emp_view),
            _ => None,
        };
        let mut input = calendar_input(&events, &filters, &reminders);
        input.bls = bls;
        if detached.get() {
            match frame::window(ui, egui::Id::unique("calendar_bls_placement"), |ui| {
                show(ui, &mut st, &input)
            }) {
                WindowOutcome::Dock(action) => {
                    if let Some(Action::RefreshBls(r)) = action {
                        refreshed.set(Some(r));
                    }
                    detached.set(false);
                }
                WindowOutcome::Shown(action) => {
                    if let Some(Action::RefreshBls(r)) = action {
                        refreshed.set(Some(r));
                    }
                }
            }
            return;
        }
        match frame::panel(
            ui,
            egui::Id::unique("calendar_bls_placement"),
            [360., 300., 620.],
            |ui| show(ui, &mut st, &input),
        ) {
            Outcome::Detach(action) => {
                if let Some(Action::RefreshBls(r)) = action {
                    refreshed.set(Some(r));
                }
                detached.set(true);
            }
            Outcome::Shown(action) => {
                if let Some(Action::RefreshBls(r)) = action {
                    refreshed.set(Some(r));
                }
            }
            Outcome::Closed => {}
        }
    };

    for _ in 0..3 {
        screen.frame(vec![], &mut body);
    }
    assert_eq!(state.borrow().breakdown, None);

    // Clicking a US CPI release row opens the CPI breakdown inside the sidebar.
    screen.click("CPI y/y", &mut body);
    screen.frame(vec![], &mut body);
    assert_eq!(state.borrow().breakdown, Some(BlsReport::Cpi));
    assert!(screen.words().iter().any(|w| w == "All items (headline)"));
    assert!(screen.words().iter().any(|w| w == "Shelter"));

    // Switching to Jobs via the report switcher renders Employment breakdown.
    screen.click_text("Jobs", &mut body);
    screen.frame(vec![], &mut body);
    assert_eq!(state.borrow().breakdown, Some(BlsReport::Employment));
    assert!(screen.words().iter().any(|w| w == "Total nonfarm payrolls"));
    assert!(screen.words().iter().any(|w| w == "Unemployment rate (U-3)"));

    // Detaching to a window and docking back preserves the open Breakdown view.
    screen.click("Open in a window", &mut body);
    screen.frame(vec![], &mut body);
    assert!(detached.get());
    assert_eq!(state.borrow().breakdown, Some(BlsReport::Employment));
    assert!(screen.words().iter().any(|w| w == "Total nonfarm payrolls"));

    screen.click("Dock in sidebar", &mut body);
    screen.frame(vec![], &mut body);
    assert!(!detached.get());
    assert_eq!(state.borrow().breakdown, Some(BlsReport::Employment));

    // Refresh emits Action::RefreshBls for the active report.
    screen.click("Refresh breakdown", &mut body);
    assert_eq!(refreshed.get(), Some(BlsReport::Employment));

    // Back returns cleanly to the week list.
    screen.click("Back to calendar", &mut body);
    screen.frame(vec![], &mut body);
    assert_eq!(state.borrow().breakdown, None);
    assert!(screen.words().iter().any(|w| w == "CPI y/y"));
}

#[test]
fn bls_breakdown_shows_rate_limit_error_and_retry_and_respects_replay_cutoff() {
    use local_charts_calendar::bls::BlsError;
    use local_charts_market_core::calendar::parse_iso8601;

    let mut screen = Clicker::new(vec2(340., 640.));
    let mut state = PanelState::at(MONDAY);
    state.breakdown = Some(BlsReport::Cpi);
    let events = sample_week();
    let reminders = Reminders::default();
    let filters = Filters::united_states();
    let limited = BlsView {
        data: None,
        error: Some(BlsError::RateLimited),
        loading: false,
        answered: true,
    };
    let mut retried = None;
    let mut body = |ui: &mut Ui| {
        let mut input = calendar_input(&events, &filters, &reminders);
        input.bls = Some(&limited);
        if let Some(Action::RefreshBls(r)) = show(ui, &mut state, &input) {
            retried = Some(r);
        }
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut body);
    }
    assert!(
        screen
            .words()
            .iter()
            .any(|w| w.contains("daily limit reached"))
    );
    screen.click_text("Retry", &mut body);
    assert_eq!(retried, Some(BlsReport::Cpi));

    // Replay mode at June 10, 2026 (pre-release) hides May 2026 CPI and shows April 2026 · Replay;
    // June 18, 2026 (post-release) reveals May 2026 · Replay while still hiding June..Nov 2026.
    let cpi_view = sample_cpi_view();
    let pre_release_ms = parse_iso8601("2026-06-10T12:00:00Z").unwrap();
    let mut pre_body = |ui: &mut Ui| {
        let mut input = calendar_input(&events, &filters, &reminders);
        input.replay = true;
        input.now_ms = pre_release_ms;
        input.bls = Some(&cpi_view);
        show(ui, &mut state, &input);
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut pre_body);
    }
    assert!(screen.words().iter().any(|w| w.contains("April 2026")));
    assert!(!screen.words().iter().any(|w| w.contains("May 2026")));

    let post_release_ms = parse_iso8601("2026-06-18T12:00:00Z").unwrap();
    let mut replay_body = |ui: &mut Ui| {
        let mut input = calendar_input(&events, &filters, &reminders);
        input.replay = true;
        input.now_ms = post_release_ms;
        input.bls = Some(&cpi_view);
        show(ui, &mut state, &input);
    };
    for _ in 0..3 {
        screen.frame(vec![], &mut replay_body);
    }
    assert!(screen.words().iter().any(|w| w.contains("May 2026")));
    assert!(!screen.words().iter().any(|w| w.contains("November 2026")));
}

#[test]
#[ignore = "writes BLS breakdown verification screenshots"]
fn bls_breakdown_screenshots() {
    if gallery_dir().is_none() {
        return;
    }
    let _theme = theme::RestoreDefaultTheme;
    let events = sample_week();
    let filters = Filters::united_states();
    let reminders = Reminders::default();
    let cpi_view = sample_cpi_view();
    let emp_view = sample_employment_view();

    with_timezone(ChartTimezone::NewYork, || {
        for (theme_name, look) in [
            ("dark", theme::AppTheme::Dark),
            ("light", theme::AppTheme::Light),
        ] {
            for width in [340.0_f32, 460.0_f32] {
                for (scene, report) in [
                    ("week", None),
                    ("cpi", Some(BlsReport::Cpi)),
                    ("jobs", Some(BlsReport::Employment)),
                ] {
                    if scene == "week" && width > 400.0 {
                        continue;
                    }
                    let mut screen = Clicker::new(vec2(width, 680.0));
                    screen.frame(vec![], &mut |_| {});
                    let ctx = screen.context();
                    theme::apply(&ctx, look);
                    ctx.set_pixels_per_point(2.0);
                    let mut state = PanelState::at(MONDAY);
                    state.reveal = None;
                    state.breakdown = report;
                    let bls = match report {
                        Some(BlsReport::Cpi) => Some(&cpi_view),
                        Some(BlsReport::Employment) => Some(&emp_view),
                        _ => None,
                    };
                    let mut body = |ui: &mut Ui| {
                        let mut input = calendar_input(&events, &filters, &reminders);
                        input.bls = bls;
                        show(ui, &mut state, &input);
                    };
                    for _ in 0..3 {
                        screen.frame(vec![], &mut body);
                    }
                    screen.save(
                        &format!("bls-{scene}-{theme_name}-{}", width as i32),
                        &mut body,
                    );
                }
            }
        }
    });
}
