use super::*;
use crate::model::labels::session_name;
use crate::ui::kit::date_picker::{self as dates, Day};
use local_charts_market_core::market::session::clock::Phase;

pub(crate) struct Date {
    day: Day,
    month: (i64, i64),
    clock: String,
}

impl Date {
    fn at(now: i64, grid: Grid) -> Self {
        let (day, h, m) = dates::fields(now, active_timezone().chart_offset_secs(grid, now));
        Self {
            day,
            month: (day.year, day.month),
            clock: format!("{h:02}:{m:02}"),
        }
    }
    fn instant(&self, zone: ChartTimezone, grid: Grid) -> Option<i64> {
        let (h, m) = self.clock.split_once(':')?;
        if h.len() > 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
            return None;
        }
        let (h, m) = (h.parse().ok()?, m.parse().ok()?);
        if !(0..24).contains(&h) || !(0..60).contains(&m) {
            return None;
        }
        let local = dates::instant(self.day, h, m, 0);
        let offset = zone.chart_zone(grid).map_or_else(
            || timezone::system_offset_secs(local),
            |z| z.offset_for_local(local),
        );
        let t = dates::instant(self.day, h, m, offset);
        // A nonexistent civil time in a DST gap must not jump an hour.
        (dates::fields(t, zone.chart_offset_secs(grid, t)) == (self.day, h, m)).then_some(t)
    }
}

pub(super) fn date(
    ui: &mut Ui,
    state: &mut Details,
    f: &Focus,
    now: i64,
    ranges_only: bool,
) -> Option<Action> {
    let mut action = None;
    let choices = Range::ALL.map(|r| (Some(r), labels::range(r)));
    let mut selected = f.range;
    if super::super::choices(
        ui,
        ui.scope_id().with("periods"),
        &choices,
        &mut selected,
        ui.available_width(),
    ) {
        action = selected.map(Action::Range);
    }
    kit::menu_separator(ui);
    if ranges_only {
        for kind in [Kind::Date, Kind::Scale] {
            if kit::menu_item(ui, icon(kind), name(kind), true, false) {
                state.expanded = Some((kind, None));
            }
        }
        return action;
    }
    let date = state
        .date
        .get_or_insert_with(|| Date::at(f.newest.unwrap_or(now), f.grid));
    ui.horizontal_wrapped(|ui| {
        ui.label(datetime::month_year(date.month.0, date.month.1));
        for (ic, delta, label) in [
            (Icon::ChevronLeft, -1, tr!("Previous month")),
            (Icon::ChevronRight, 1, tr!("Next month")),
        ] {
            if icons::button(ui, ic, 15., theme::text_secondary(), label).clicked() {
                let next = dates::shift_month(date.month.0, date.month.1, delta);
                if (1..=9999).contains(&next.0) {
                    date.month = next;
                }
            }
        }
        if kit::push_button(ui, None, tr!("Today"), true).clicked() {
            *date = Date::at(now, f.grid);
        }
    });
    let width = (ui.available_width() / 7.).floor();
    let (calendar, _) = ui.allocate_exact_size(vec2(width * 7., 7. * 25.), egui::Sense::hover());
    for col in 0..7 {
        let x = calendar.left() + width * (col as f32 + 0.5);
        ui.painter().text(
            pos2(x, calendar.top() + 12.),
            egui::Align2::CENTER_CENTER,
            datetime::weekday_short(col),
            egui::FontId::proportional(kit::size::SUBHEADLINE),
            theme::text_secondary(),
        );
    }
    for (i, (day, inside)) in dates::month_grid(date.month.0, date.month.1)
        .into_iter()
        .flatten()
        .enumerate()
    {
        if !inside {
            continue;
        }
        let area = Rect::from_min_size(
            calendar.min + vec2(width * (i % 7) as f32, 25. * (1 + i / 7) as f32),
            vec2(width, 25.),
        )
        .shrink(1.);
        let response = ui.interact(area, ui.scope_id().with(("pick", i)), egui::Sense::click());
        if response.clicked() {
            date.day = day;
        }
        let selected = day == date.day;
        if selected || response.hovered() {
            ui.painter().rect_filled(
                area,
                5.,
                if selected {
                    theme::text_primary()
                } else {
                    theme::selected_tint(false)
                },
            );
        }
        ui.painter().text(
            area.center(),
            egui::Align2::CENTER_CENTER,
            day.day.to_string(),
            egui::FontId::proportional(kit::size::CALLOUT),
            if selected {
                theme::chrome()
            } else if i % 7 >= 5 {
                theme::text_secondary()
            } else {
                theme::text_primary()
            },
        );
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(datetime::date(date.day.year, date.day.month, date.day.day));
        ui.add(
            kit::TextEdit::singleline(&mut date.clock)
                .char_limit(5)
                .desired_width(55.),
        );
        hint(ui, crate::ui::settings::timezone_label(active_timezone()));
    });
    kit::menu_separator(ui);
    let instant = date.instant(active_timezone(), f.grid);
    ui.horizontal_wrapped(|ui| {
        hint(ui, &f.instrument.symbol);
        let w = kit::sheet_button_width(ui, tr!("Go to bar"), true);
        ui.add_space((ui.available_size_before_wrap().x - w - 2.).max(0.));
        if kit::sheet_button(ui, tr!("Go to bar"), true, instant.is_some()).clicked() {
            action = instant.map(Action::Jump);
        }
    });
    action
}

pub(super) fn scale(ui: &mut Ui, f: &Focus) -> Option<Action> {
    let mut result = None;
    for (label, checked, action) in [
        (tr!("Auto (fits data to screen)"), f.auto, Action::Auto),
        (
            tr!("Scale price chart only"),
            f.chart_only,
            Action::ChartOnly,
        ),
        (tr!("Invert scale"), f.inverted, Action::Invert),
    ] {
        let shortcut =
            matches!(action, Action::Invert).then(|| crate::ui::shortcut::SCALE_INVERT.label());
        if row(ui, label, shortcut.as_deref(), checked) {
            result = Some(action);
        }
    }
    kit::menu_separator(ui);
    for mode in PriceScaleMode::ALL {
        if row(
            ui,
            mode.label(),
            crate::ui::shortcut::scale_mode(mode)
                .map(|key| key.label())
                .as_deref(),
            mode == f.mode,
        ) {
            result = Some(Action::Scale(mode));
        }
    }
    if let Some(reference) = f.reference {
        kit::menu_separator(ui);
        line(
            ui,
            tr!("First visible close"),
            &crate::model::PriceFormat::quoted(f.instrument.source, &f.instrument.symbol)
                .format(reference),
        );
    }
    result
}

pub(super) fn session(ui: &mut Ui, f: &Focus, now: i64) -> Option<Action> {
    let mut result = None;
    if let Some((hours, timeline)) = &f.timeline {
        let phase = hours.phase(now);
        line(
            ui,
            match phase {
                Phase::Closed => tr!("Market closed"),
                Phase::Open => tr!("Market open"),
                Phase::Extended(s) => crate::model::labels::extended_session(s),
            },
            hours.zone(),
        );
        if let (Some(first), Some(last)) = (timeline.spans.first(), timeline.spans.last()) {
            let (r, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 42.), egui::Sense::hover());
            let x = |t: i64| {
                r.left()
                    + r.width()
                        * ((t - first.start_ms) as f32
                            / (last.end_ms - first.start_ms).max(1) as f32)
                            .clamp(0., 1.)
            };
            for span in &timeline.spans {
                let color = match span.phase {
                    Phase::Open => theme::text_primary(),
                    Phase::Closed => theme::separator(),
                    Phase::Extended(_) => theme::text_secondary(),
                };
                ui.painter().hline(
                    x(span.start_ms)..=x(span.end_ms),
                    r.top() + 10.,
                    egui::Stroke::new(4., color),
                );
            }
            for i in 0..=24 {
                let pos = r.left() + r.width() * (i as f32 / 24.);
                ui.painter().vline(
                    pos,
                    r.top() + 15. ..=r.top() + if i % 4 == 0 { 22. } else { 18. },
                    egui::Stroke::new(1., theme::text_tertiary()),
                );
            }
            ui.painter().vline(
                x(now),
                r.top() + 3. ..=r.top() + 22.,
                egui::Stroke::new(1.5, theme::text_primary()),
            );
            for span in timeline.spans.iter().filter(|s| s.phase == Phase::Open) {
                for at in [span.start_ms, span.end_ms] {
                    let clock = kit::time_text::clock_time(hours.local_ms(at), 0);
                    ui.painter().text(
                        pos2(x(at).clamp(r.left() + 20., r.right() - 20.), r.bottom()),
                        egui::Align2::CENTER_BOTTOM,
                        clock,
                        egui::FontId::proportional(kit::size::SUBHEADLINE),
                        theme::text_secondary(),
                    );
                }
            }
        }
    }
    for &mode in f.session.offered {
        let enabled = !(mode == SessionMode::ExtendedDays && f.session.dividends);
        let response = kit::menu_row(
            ui,
            kit::MenuRow {
                checked: mode == f.session.shown,
                focused: mode == f.session.shown,
                enabled,
                shortcut: (!f.session.own.contains(&mode)).then_some("Alpaca"),
                ..kit::MenuRow::new(session_name(mode))
            },
        );
        if response.on_hover_text(f.session.about(mode)).clicked() {
            result = Some(Action::Session(mode));
        }
    }
    if f.session.multiple
        && !f.session.offered.is_empty()
        && row(ui, tr!("Apply to charts…"), None, false)
    {
        result = Some(Action::ChooseCharts);
    }
    kit::menu_separator(ui);
    if let Some(current) = f.adjustment {
        for (adjust, label, tag, description) in [
            (
                false,
                tr!("As traded"),
                tr!("TRD"),
                tr!("Use the prices from your feed without a dividend adjustment."),
            ),
            (
                true,
                tr!("Adjusted for dividends"),
                tr!("ADJ"),
                tr!(
                    "Adjust past prices for known cash dividends. Orders and alerts keep their original prices."
                ),
            ),
        ] {
            if kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: current == adjust,
                    focused: current == adjust,
                    shortcut: Some(tag),
                    ..kit::MenuRow::new(label)
                },
            )
            .on_hover_text(description)
            .clicked()
                && adjust != current
            {
                result = Some(Action::Adjustment(adjust));
            }
        }
    }
    if let Some(current) = f.continuous_adjustment {
        use local_charts_market_core::ContinuousAdjustment;
        kit::menu_heading(ui, tr!("Continuous contract"));
        for (mode, label, tag, description) in [
            (
                ContinuousAdjustment::AsTraded,
                crate::model::labels::continuous_adjustment_name(ContinuousAdjustment::AsTraded),
                crate::model::labels::continuous_adjustment_tag(ContinuousAdjustment::AsTraded),
                tr!("Use unadjusted front-contract prices with rollover gaps visible."),
            ),
            (
                ContinuousAdjustment::BackAdjusted,
                crate::model::labels::continuous_adjustment_name(
                    ContinuousAdjustment::BackAdjusted,
                ),
                crate::model::labels::continuous_adjustment_tag(ContinuousAdjustment::BackAdjusted),
                tr!(
                    "Adjust historical contracts by the roll spread so prices and indicators stay continuous across rolls."
                ),
            ),
        ] {
            if kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: current == mode,
                    focused: current == mode,
                    shortcut: Some(tag),
                    ..kit::MenuRow::new(label)
                },
            )
            .on_hover_text(description)
            .clicked()
                && mode != current
            {
                result = Some(Action::ContinuousAdjustment(mode));
            }
        }
    }
    if let Some(current) = f.close_basis {
        use local_charts_market_core::CloseBasis;
        if f.continuous_adjustment.is_some() {
            kit::menu_separator(ui);
        }
        kit::menu_heading(ui, tr!("Daily close"));
        for (basis, label, tag, description) in [
            (
                CloseBasis::LastTrade,
                crate::model::labels::close_basis_name(CloseBasis::LastTrade),
                crate::model::labels::close_basis_tag(CloseBasis::LastTrade),
                tr!("Close daily bars on the last trade of the session."),
            ),
            (
                CloseBasis::Settlement,
                crate::model::labels::close_basis_name(CloseBasis::Settlement),
                crate::model::labels::close_basis_tag(CloseBasis::Settlement),
                tr!("Close daily bars on the official exchange settlement price."),
            ),
        ] {
            if kit::menu_row(
                ui,
                kit::MenuRow {
                    checked: current == basis,
                    focused: current == basis,
                    shortcut: Some(tag),
                    ..kit::MenuRow::new(label)
                },
            )
            .on_hover_text(description)
            .clicked()
                && basis != current
            {
                result = Some(Action::CloseBasis(basis));
            }
        }
    }
    if f.events && link(ui, tr!("Event settings")) {
        result = Some(Action::Events);
    }
    result
}

pub(super) fn zones(
    ui: &mut Ui,
    state: &mut Details,
    grid: Grid,
    b: Option<&Block>,
    now: i64,
) -> Option<Action> {
    let b = b?;
    let mut action = None;
    if b.kind == Kind::World {
        for &zone in &b.zones {
            line(
                ui,
                &crate::ui::settings::timezone_label(zone),
                &time(zone, grid, now, b.seconds),
            );
        }
        if link(ui, tr!("Options")) {
            action = Some(Action::Edit(b.id));
        }
    } else {
        kit::search_field(
            ui,
            ui.scope_id().with("find-zone"),
            &mut state.zone_search,
            tr!("City, time zone or UTC offset"),
            ui.available_width(),
        );
        let current = active_timezone();
        let choices = state
            .zones
            .choices(grid, now, &state.zone_search, &[current]);
        let list = egui::ScrollArea::vertical().max_height(238.).show_rows(
            ui,
            kit::MENU_ROW_HEIGHT,
            choices.len(),
            |ui, rows| {
                for index in rows {
                    let (zone, label, offset) = &choices[index];
                    let value = format!("{}    {}", offset, time(*zone, grid, now, false));
                    if row(ui, label, Some(&value), current == *zone) {
                        action = Some(Action::Zone(*zone));
                    }
                }
            },
        );
        kit::scroll::fade_page(ui, &list, kit::menu_fill());
    }
    kit::menu_separator(ui);
    let mut seconds = b.seconds;
    if kit::switch_row(ui, tr!("Show seconds"), &mut seconds).clicked() {
        action = Some(Action::Seconds(b.id));
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_local_time_rejects_bad_input_and_a_nonexistent_dst_hour() {
        let mut date = Date {
            day: Day {
                year: 2026,
                month: 3,
                day: 8,
            },
            month: (2026, 3),
            clock: "02:30".into(),
        };
        let grid = Grid::UsEquities;
        let zone = ChartTimezone::Exchange;
        assert_eq!(date.instant(zone, grid), None);
        assert!(date.instant(ChartTimezone::Utc, grid).is_some());
        for input in ["", "-1:20", "1:4", "24:00", "23:60", "0x:05", "10:2a"] {
            date.clock = input.to_owned();
            assert_eq!(date.instant(zone, grid), None, "{input}");
        }
        date.clock = "03:42".into();
        let at = date.instant(zone, grid).unwrap();
        assert_eq!(
            dates::fields(at, zone.chart_offset_secs(grid, at)),
            (date.day, 3, 42)
        );
    }
}
