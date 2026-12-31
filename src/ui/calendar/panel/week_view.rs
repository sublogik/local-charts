//! One time axis for the release list and its preview. Dates on either side of the
//! requested week can be present in the response, including in an otherwise empty week.
use super::*;
use crate::i18n::tr_n;
use crate::model::chart::countdown;
use crate::model::timezone::{self, ChartTimezone};
use egui::{Align2, Color32, pos2};

type Days<'a> = [(i64, Vec<&'a EconomicEvent>)];

pub(super) fn zone() -> String {
    crate::ui::settings::timezone_label(match timezone::active_timezone() {
        ChartTimezone::Exchange => ChartTimezone::System,
        other => other,
    })
}

pub(super) fn clock(at: i64) -> String {
    let seconds = (at.div_euclid(1000) + effective_offset_secs(at)).rem_euclid(86400) as u32;
    moment_format::active().time_text(seconds / 3600, seconds / 60 % 60, None)
}

pub(super) fn next_release<'a>(days: &Days<'a>, now: i64) -> Option<&'a EconomicEvent> {
    days.iter()
        .flat_map(|(_, events)| events.iter().copied())
        .filter(|event| event.exact_time && event.at_ms > now)
        .min_by_key(|event| event.at_ms)
}

fn upcoming(ui: &mut Ui, event: &EconomicEvent, input: &Input) -> bool {
    let left = event.at_ms.saturating_sub(input.now_ms);
    if !input.replay {
        ui.ctx()
            .request_repaint_after(countdown::next_repaint(left));
    }
    let time = match left / 1000 {
        s @ 0..60 => tr!("{seconds} s", seconds = s),
        s @ 60..3600 => tr!(
            "{minutes} min {seconds} s",
            minutes = s / 60,
            seconds = s % 60
        ),
        s @ 3600..86400 => tr!(
            "{hours}h {minutes}m",
            hours = s / 3600,
            minutes = s / 60 % 60
        ),
        _ => countdown::format(left),
    };
    let ink = theme::text_primary();
    let timer = kit::galley(
        ui,
        &time,
        kit::size::CALLOUT,
        kit::SEMIBOLD,
        ink,
        f32::INFINITY,
    );
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.), Sense::click());
    ui.painter()
        .rect_filled(rect, 0., theme::selected_tint(response.hovered()));
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            pos2(rect.left() + MARGIN + 7., rect.center().y),
            Vec2::splat(15.),
        ),
        Icon::Clock,
        ink,
    );
    let end = rect.right() - MARGIN - timer.size().x;
    let start = rect.left() + MARGIN + 25.;
    let label = format!("{} · {}", tr!("Upcoming"), event.name);
    let name = kit::galley_rows(
        ui,
        &label,
        kit::size::CALLOUT,
        kit::SEMIBOLD,
        ink,
        (end - start - 8.).max(1.),
        2,
    );
    ui.painter()
        .galley(pos2(start, rect.center().y - name.size().y / 2.), name, ink);
    ui.painter()
        .galley(pos2(end, rect.center().y - timer.size().y / 2.), timer, ink);
    crate::ui::accessibility::label(response, &label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{} · {} · {}",
            event.country.to_uppercase(),
            time_of(event),
            event.name
        ))
        .clicked()
}

fn cell(ui: &Ui, rect: Rect, align: Align2, text: &str, size: f32, ink: Color32, strong: bool) {
    if rect.width() < 1. {
        return;
    }
    let weight = if strong { kit::SEMIBOLD } else { kit::REGULAR };
    let galley = if align == Align2::RIGHT_CENTER {
        kit::galley_fitted(ui, text, size, weight, ink, rect.width())
    } else {
        kit::galley(ui, text, size, weight, ink, rect.width())
    };
    let pos = align.align_size_within_rect(galley.size(), rect).min;
    ui.painter().galley(pos, galley, ink);
}

struct Columns {
    time: f32,
    country: bool,
    figure: f32,
    stacked: bool,
}

impl Columns {
    fn new(ui: &Ui, input: &Input) -> Self {
        let time = time_width(ui);
        let country = input.filters.top_economies || input.filters.countries.len() != 1;
        let width = ui.available_width() - 2. * MARGIN;
        let figure = [tr!("Actual"), tr!("Forecast"), tr!("Prior")]
            .into_iter()
            .map(|title| {
                kit::galley(
                    ui,
                    title,
                    kit::size::SUBHEADLINE,
                    kit::REGULAR,
                    theme::text_secondary(),
                    f32::INFINITY,
                )
                .size()
                .x
                .ceil()
                    + 10.
            })
            .fold(70., f32::max)
            .max(width * 0.14);
        let stacked = width < time + 24. + if country { 28. } else { 0. } + 144. + 3. * figure;
        Self {
            time,
            country,
            figure: if stacked {
                (width / 3.).min(figure.max(84.))
            } else {
                figure
            },
            stacked,
        }
    }
    fn name_left(&self, rect: Rect) -> f32 {
        rect.left() + self.time + 25. + if self.country { 29. } else { 0. }
    }
    fn figure(&self, rect: Rect, i: usize) -> Rect {
        let end = rect.right() - (2 - i) as f32 * self.figure;
        Rect::from_min_max(
            pos2(end - self.figure + 5., rect.top()),
            pos2(end, rect.bottom()),
        )
    }
    fn heading(&self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.), Sense::hover());
        let rect = rect.shrink2(vec2(MARGIN, 0.));
        let muted = theme::text_secondary();
        if !self.stacked {
            cell(
                ui,
                rect,
                Align2::LEFT_CENTER,
                tr!("Time"),
                kit::size::SUBHEADLINE,
                muted,
                false,
            );
            cell(
                ui,
                rect.with_min_x(self.name_left(rect)),
                Align2::LEFT_CENTER,
                tr!("Event"),
                kit::size::SUBHEADLINE,
                muted,
                false,
            );
        }
        for (i, name) in [tr!("Actual"), tr!("Forecast"), tr!("Prior")]
            .iter()
            .enumerate()
        {
            cell(
                ui,
                self.figure(rect, i),
                Align2::RIGHT_CENTER,
                name,
                kit::size::SUBHEADLINE,
                muted,
                false,
            );
        }
    }

    fn row(
        &self,
        ui: &mut Ui,
        event: &EconomicEvent,
        input: &Input,
        next: bool,
        reveal: bool,
    ) -> Option<local_charts_calendar::bls::BlsReport> {
        let bls = local_charts_calendar::bls::BlsReport::for_event(event);
        let actual = local_charts_calendar::placement::actual_at(event, input.now_ms, input.replay);
        let figures = [actual, event.forecast, event.prior];
        let has_figures = figures.iter().any(Option::is_some);
        let height = if self.stacked && has_figures {
            48.
        } else {
            28.
        };
        let sense = if bls.is_some() {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (outer, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
        if reveal {
            ui.scroll_to_rect(outer, Some(Align::Center));
        }
        if !ui.is_rect_visible(outer) {
            return None;
        }
        if response.hovered() {
            ui.painter().rect_filled(outer, 0., theme::ink(11));
        }
        let rect = outer.shrink2(vec2(MARGIN, 0.));
        let top = rect.with_max_y(rect.top() + 28.);
        let ink = theme::text_primary();
        let muted = theme::text_secondary();
        let time = time_of(event);
        let code = event.country.to_ascii_uppercase();
        cell(
            ui,
            top.with_max_x(top.left() + self.time),
            Align2::LEFT_CENTER,
            &time,
            kit::size::SUBHEADLINE,
            muted,
            false,
        );
        let x = top.left() + self.time;
        let bars = Rect::from_center_size(pos2(x + 7., top.center().y), vec2(11., 10.));
        let level = super::super::paint_importance(ui, bars, event.importance);
        if self.country {
            cell(
                ui,
                top.with_min_x(x + 22.),
                Align2::LEFT_CENTER,
                &code,
                kit::size::SUBHEADLINE,
                muted,
                false,
            );
        }
        let right = if self.stacked {
            rect.right()
        } else {
            rect.right() - 3. * self.figure - 4.
        };
        let name_right = if bls.is_some() { right - 16. } else { right };
        cell(
            ui,
            top.with_min_x(self.name_left(top)).with_max_x(name_right),
            Align2::LEFT_CENTER,
            &event.name,
            kit::size::CALLOUT,
            ink,
            next,
        );
        if bls.is_some() {
            let chevron = Rect::from_center_size(
                pos2(right - 6., top.center().y),
                Vec2::splat(11.),
            );
            icons::paint(
                ui.painter(),
                chevron,
                Icon::ChevronRight,
                if response.hovered() { ink } else { muted },
            );
        }
        if has_figures {
            let line = if self.stacked {
                rect.with_min_y(rect.top() + 21.)
            } else {
                rect
            };
            for (i, value) in figures.iter().enumerate() {
                let primary = i == 0 && value.is_some();
                cell(
                    ui,
                    self.figure(line, i),
                    Align2::RIGHT_CENTER,
                    &event.figure(*value),
                    kit::size::CALLOUT,
                    if primary { ink } else { muted },
                    primary,
                );
            }
        }
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            egui::Stroke::new(1., theme::ink(19)),
        );
        let response = if bls.is_some() {
            crate::ui::accessibility::label(response, &event.name)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            response
        };
        let clicked = response.clicked();
        response.on_hover_ui(|ui| {
            ui.label(&event.name);
            ui.weak(
                [
                    Some(code.as_str()),
                    Some(time.as_str()),
                    Some(&zone()),
                    level,
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · "),
            );
            if has_figures {
                super::super::figures(ui, event, input.now_ms, input.replay);
            }
            if bls.is_some() {
                ui.add_space(2.);
                ui.weak(tr!("Click to view BLS breakdown"));
            }
        });
        clicked.then_some(bls).flatten()
    }
}

pub(super) fn show(ui: &mut Ui, state: &mut PanelState, input: &Input, days: &Days<'_>) {
    let next = next_release(days, input.now_ms);
    let jump = next.is_some_and(|e| upcoming(ui, e, input));
    let columns = Columns::new(ui, input);
    if !days.is_empty() {
        columns.heading(ui);
    }
    let preview = state.filter_view.open
        && input.answered
        && !input.releases.is_empty()
        && ui.available_height() > 254.;
    let room = (ui.available_height() - 28. - if preview { 150. } else { 0. }).max(1.);
    let today = week::local_day(input.now_ms, effective_offset_secs);
    let mut list = ui.new_child(
        egui::UiBuilder::new().max_rect(
            ui.available_rect_before_wrap()
                .with_max_y(ui.cursor().top() + room),
        ),
    );
    list.set_clip_rect(list.clip_rect().intersect(list.max_rect()));
    if days.is_empty() {
        empty(&mut list, input, state.monday);
    } else {
        let mut open_bls = None;
        egui::ScrollArea::vertical()
            .id_salt(("economic-calendar", input.tab, state.monday))
            .auto_shrink([false, false])
            .show(&mut list, |ui| {
                let reveal = state.reveal.take();
                let mut listed = days.iter().peekable();
                state.top = None;
                for day in state.monday..state.monday + 7 {
                    if !listed.peek().is_some_and(|(of, _)| *of == day)
                        && state.picked_day != Some(day)
                    {
                        continue;
                    }
                    let heading = day_heading(ui, day, day == today);
                    if !jump && reveal == Some(day) {
                        ui.scroll_to_rect(heading, Some(Align::TOP));
                    }
                    if heading.top() <= ui.clip_rect().top() + heading.height() / 2.
                        || state.top.is_none()
                    {
                        state.top = Some(day);
                    }
                    match listed.next_if(|(of, _)| *of == day) {
                        Some((_, events)) => {
                            for &event in events {
                                let is_next = next.is_some_and(|e| std::ptr::eq(e, event));
                                if let Some(report) =
                                    columns.row(ui, event, input, is_next, jump && is_next)
                                {
                                    open_bls = Some(report);
                                }
                            }
                        }
                        None => no_events(ui),
                    }
                }
            });
        if let Some(report) = open_bls {
            state.breakdown = Some(report);
            state.filter_view.open = false;
            ui.ctx().request_repaint();
        }
    }
    ui.add_space(room);
    let count: usize = days.iter().map(|(_, events)| events.len()).sum();
    if preview {
        distribution(ui, days, input, count);
    }
    let (footer, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
    ui.painter().hline(
        footer.x_range(),
        footer.top(),
        egui::Stroke::new(1., theme::separator()),
    );
    let footer = footer.shrink2(vec2(MARGIN, 0.));
    if input.answered && !(input.failed && input.releases.is_empty()) {
        let total = tr_n!(count, "{count} event", "{count} events");
        let caption = if !columns.country {
            format!(
                "{} · {}",
                total,
                input
                    .filters
                    .countries
                    .first()
                    .unwrap()
                    .to_ascii_uppercase()
            )
        } else {
            total
        };
        cell(
            ui,
            footer.with_max_x(footer.center().x),
            Align2::LEFT_CENTER,
            &caption,
            kit::size::SUBHEADLINE,
            theme::text_secondary(),
            false,
        );
    }
    cell(
        ui,
        footer.with_min_x(footer.center().x),
        Align2::RIGHT_CENTER,
        &zone(),
        kit::size::SUBHEADLINE,
        theme::text_secondary(),
        false,
    );
}

fn distribution(ui: &mut Ui, days: &Days<'_>, input: &Input, count: usize) {
    let all = week::days(
        input.releases,
        input.monday,
        &Filters {
            top_economies: false,
            ..Default::default()
        },
        effective_offset_secs,
    );
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 150.), Sense::hover());
    let area = area.shrink2(vec2(MARGIN, 0.));
    let title = area.with_max_y(area.top() + 34.);
    let total: usize = all.iter().map(|(_, events)| events.len()).sum();
    cell(
        ui,
        title,
        Align2::LEFT_CENTER,
        tr!("Events"),
        kit::size::CALLOUT,
        theme::text_primary(),
        true,
    );
    cell(
        ui,
        title,
        Align2::RIGHT_CENTER,
        &format!("{count} / {total}"),
        kit::size::CALLOUT,
        theme::text_secondary(),
        false,
    );
    let peak = all
        .iter()
        .map(|(_, events)| events.len())
        .max()
        .unwrap_or(1);
    let width = area.width() / all.len().max(1) as f32;
    for (i, (day, events)) in all.iter().enumerate() {
        let shown = days
            .iter()
            .find(|(d, _)| d == day)
            .map_or(0, |(_, list)| list.len());
        let x = area.left() + i as f32 * width;
        let base = area.bottom() - 41.;
        let bar = Rect::from_min_max(pos2(x + 4., base), pos2(x + width - 4., base));
        for (n, tint) in [(events.len(), theme::ink(35)), (shown, theme::ink(168))] {
            if n > 0 {
                ui.painter().rect_filled(
                    bar.with_min_y(base - 65. * n as f32 / peak as f32),
                    2.,
                    tint,
                );
            }
        }
        if peak <= 12 {
            for at in 1..events.len() {
                ui.painter().hline(
                    bar.x_range(),
                    base - 65. * at as f32 / peak as f32,
                    egui::Stroke::new(2., theme::background()),
                );
            }
        }
        let label = bar.with_max_y(area.bottom()).expand2(vec2(4., 0.));
        let weekday = datetime::weekday_short((day - input.monday) as usize);
        let fraction = format!("{shown}/{}", events.len());
        if width >= 78. {
            cell(
                ui,
                label,
                Align2::CENTER_CENTER,
                &format!("{weekday} {fraction}"),
                kit::size::SUBHEADLINE,
                theme::text_secondary(),
                false,
            );
        } else {
            cell(
                ui,
                label.with_max_y(base + 21.),
                Align2::CENTER_CENTER,
                &weekday,
                kit::size::CAPTION,
                theme::text_secondary(),
                false,
            );
            cell(
                ui,
                label.with_min_y(base + 16.),
                Align2::CENTER_CENTER,
                &fraction,
                kit::size::CAPTION,
                theme::text_secondary(),
                false,
            );
        }
    }
}
