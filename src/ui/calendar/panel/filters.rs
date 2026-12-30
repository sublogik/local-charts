//! The calendar's filter view sits beside the week or takes its place in a narrow window.
//! Only the selected page and the search within a list are transient.
use super::*;
use egui::{Stroke, StrokeKind, pos2};
use local_charts_calendar::Importance;
use local_charts_calendar::week::Report;
use std::collections::BTreeSet;

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Page {
    #[default]
    Events,
    Countries,
    Categories,
}

#[derive(Default)]
pub(super) struct View {
    pub open: bool,
    pub(super) page: Page,
    pub query: String,
}

fn report_label(report: Report) -> &'static str {
    match report {
        Report::Cpi => tr!("CPI · Consumer prices"),
        Report::Ppi => tr!("PPI · Producer prices"),
        Report::Fomc => tr!("FOMC · Fed decisions and minutes"),
        Report::Claims => tr!("Jobless claims"),
        Report::Payrolls => tr!("NFP · Nonfarm payrolls"),
        Report::Pce => tr!("PCE · Consumer spending prices"),
        Report::Gdp => tr!("GDP · Economic growth"),
        Report::Unemployment => tr!("Unemployment rate"),
        Report::RetailSales => tr!("Retail sales"),
        Report::Pmi => tr!("PMI · Purchasing managers"),
        Report::Openings => tr!("JOLTS · Job openings"),
        Report::Earnings => tr!("Hourly earnings"),
        Report::Adp => tr!("ADP · Private employment"),
        Report::Confidence => tr!("Consumer confidence"),
        Report::Housing => tr_c!("economic category", "Housing"),
        Report::Oil => tr!("Crude oil inventories"),
    }
}

fn level_label(level: Importance) -> &'static str {
    match level {
        Importance::None => tr_c!("economic category", "Holidays"),
        Importance::Low => tr!("Low"),
        Importance::Medium => tr!("Medium"),
        Importance::High => tr!("High"),
    }
}

fn names(filters: &Filters) -> String {
    let mut names = Vec::new();
    if filters.top_economies {
        names.push(tr!("Top 20 economies").to_owned());
    }
    names.extend(
        filters
            .countries
            .iter()
            .map(|code| code.to_ascii_uppercase()),
    );
    if names.is_empty() {
        names.push(tr!("All countries").to_owned());
    }
    if filters.impacts.is_empty() {
        names.push(tr!("All impact levels").to_owned());
    } else {
        names.extend(filters.impacts.iter().map(|i| level_label(*i).to_owned()));
    }
    names.extend(filters.sectors.iter().map(|s| sector_label(*s).to_owned()));
    if filters.reports.is_empty() {
        names.push(tr!("All events").to_owned());
    } else if !filters.top_economies
        && filters.countries.len() == 1
        && filters.countries.contains("us")
        && filters.reports == Filters::us_highlights().reports
    {
        names.push(tr!("U.S. highlights").to_owned());
    } else {
        names.extend(filters.reports.iter().map(|r| report_label(*r).to_owned()));
    }
    names.join("  ·  ")
}

pub(super) fn summary(ui: &mut Ui, input: &Input, view: &mut View, inline: bool) {
    let full = names(input.filters);
    let compact = if input.filters.impacts.is_empty()
        && !input.filters.top_economies
        && input.filters.sectors.is_empty()
        && input.filters.countries.len() == 1
    {
        let code = input
            .filters
            .countries
            .first()
            .unwrap()
            .to_ascii_uppercase();
        let kind = if input.filters.reports.is_empty() {
            tr!("All events").to_owned()
        } else {
            tr!("{count} selected", count = input.filters.reports.len())
        };
        format!("{code} · {kind}")
    } else {
        full.clone()
    };
    let label = &compact;
    let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::click());
    let ink = if view.open || response.hovered() {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let words = kit::galley(
        ui,
        label,
        kit::size::CALLOUT,
        kit::REGULAR,
        ink,
        (area.width() - 2. * MARGIN - 22.).max(1.),
    );
    let end = area.right() - MARGIN;
    let start = if inline {
        end - words.size().x - 22.
    } else {
        area.left() + MARGIN
    };
    ui.painter().galley(
        pos2(start, area.center().y - words.size().y / 2.),
        words,
        ink,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(end - 7., area.center().y), Vec2::splat(15.)),
        Icon::Filter,
        ink,
    );
    if crate::ui::accessibility::label(response, tr!("Filters"))
        .on_hover_text(full)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        view.open = !view.open;
        view.query.clear();
    }
}

fn toggle<T: Ord>(choices: &mut BTreeSet<T>, value: T) {
    if !choices.remove(&value) {
        choices.insert(value);
    }
}

fn option(ui: &mut Ui, label: &str, selected: bool, count: Option<usize>) -> bool {
    let width = ui.available_width();
    let ink = if selected {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let words = kit::galley_rows(
        ui,
        label,
        kit::size::CALLOUT,
        kit::REGULAR,
        ink,
        (width - MARGIN * 2. - 66.).max(1.),
        2,
    );
    let (area, response) =
        ui.allocate_exact_size(vec2(width, (words.size().y + 8.).max(28.)), Sense::click());
    if ui.is_rect_visible(area) {
        if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(area, 4., theme::ink(15));
        }
        let check = Rect::from_center_size(
            pos2(area.left() + MARGIN + 7., area.center().y),
            Vec2::splat(14.),
        );
        if selected {
            ui.painter().rect_filled(check, 3., theme::text_primary());
            icons::paint(
                ui.painter(),
                check.shrink(1.),
                Icon::Check,
                theme::on_primary(),
            );
        } else {
            ui.painter().rect_stroke(
                check,
                3.,
                Stroke::new(1., theme::ink(100)),
                StrokeKind::Inside,
            );
        }
        ui.painter().galley(
            pos2(check.right() + 12., area.center().y - words.size().y / 2.),
            words,
            ink,
        );
        if let Some(count) = count {
            let number = kit::digits(
                ui,
                &count.to_string(),
                kit::size::SUBHEADLINE,
                kit::REGULAR,
                theme::text_secondary(),
                40.,
            );
            ui.painter().galley(
                pos2(
                    area.right() - MARGIN - number.size().x,
                    area.center().y - number.size().y / 2.,
                ),
                number,
                theme::text_secondary(),
            );
        }
    }
    crate::ui::accessibility::label(response, label)
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Count each choice with the other dimensions still applied. A zero in an
/// unchecked row should mean that choosing it really would add no releases.
pub(super) fn candidates<'a>(input: &'a Input, page: Page) -> Vec<&'a EconomicEvent> {
    let mut base = input.filters.clone();
    match page {
        Page::Events => base.reports.clear(),
        Page::Categories => base.sectors.clear(),
        Page::Countries => {
            base.countries.clear();
            base.top_economies = false;
        }
    }
    week::days(input.releases, input.monday, &base, effective_offset_secs)
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .collect()
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, input: &Input) -> Option<Filters> {
        let mut next = input.filters.clone();
        let area = ui.available_rect_before_wrap();
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let margin = if area.width() < 400. { 10. } else { MARGIN };
        ui.allocate_ui_with_layout(
            vec2(area.width(), 54.),
            Layout::right_to_left(Align::Center),
            |ui| {
                ui.add_space(margin);
                if kit::neutral_button(ui, tr!("Done"), true, true, false, 76.).clicked() {
                    self.open = false;
                    self.query.clear();
                }
                ui.add_space(8.);
                if kit::push_button(ui, None, tr!("Reset"), next != Filters::united_states())
                    .clicked()
                {
                    next = Filters::united_states();
                    self.query.clear();
                }
                let room = (ui.available_width() - margin - 4.).max(1.);
                let label = kit::galley_fitted(
                    ui,
                    tr!("Filters"),
                    kit::size::TITLE2,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                    room,
                );
                ui.painter().galley(
                    pos2(area.left() + margin, area.top() + 27. - label.size().y / 2.),
                    label,
                    theme::text_primary(),
                );
            },
        );
        kit::divider(ui);
        let short = area.height() < 430.;
        if short {
            egui::ScrollArea::vertical()
                .id_salt(("filter-body", input.tab))
                .show(ui, |ui| {
                    self.controls(ui, input, &mut next, margin);
                    self.options(ui, input, &mut next);
                });
        } else {
            self.controls(ui, input, &mut next, margin);
            let height = (ui.available_height() - 38.).max(1.);
            kit::scroll::keep_bars_visible(ui);
            let output = egui::ScrollArea::vertical()
                .id_salt(("calendar-options", input.tab, self.page))
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| self.options(ui, input, &mut next));
            kit::scroll::fade_edges(
                ui.painter(),
                output.inner_rect,
                theme::surface(),
                kit::scroll::Beyond::of(
                    output.state.clamped_offset().y,
                    output.content_size.y,
                    output.inner_rect.height(),
                ),
            );
            kit::divider(ui);
            ui.add_space(10.);
            ui.horizontal(|ui| {
                ui.add_space(margin);
                ui.label(kit::text(
                    tr!("Changes apply immediately."),
                    kit::size::SUBHEADLINE,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            });
        }
        (next != *input.filters).then_some(next)
    }

    fn controls(&mut self, ui: &mut Ui, input: &Input, next: &mut Filters, margin: f32) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(margin as i8, 10))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0., 8.);
                ui.horizontal(|ui| {
                    let title = if next.top_economies && next.countries.is_empty() {
                        tr!("Top 20 economies").to_owned()
                    } else if !next.top_economies && next.countries.len() == 1 {
                        let code = next.countries.first().unwrap();
                        let country = Country {
                            code: code.clone(),
                            name: code.to_ascii_uppercase(),
                        };
                        super::super::countries::name(&country).to_owned()
                    } else if !next.top_economies && next.countries.is_empty() {
                        tr!("All countries").to_owned()
                    } else {
                        tr!("Countries").to_owned()
                    };
                    let w = (ui.available_width()
                        - kit::push_button_width(ui, None, tr!("U.S. highlights"))
                        - 6.)
                        .max(1.);
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.), Sense::click());
                    let label = kit::galley_rows(
                        ui,
                        &title,
                        kit::size::BODY,
                        kit::SEMIBOLD,
                        theme::text_primary(),
                        (w - 24.).max(1.),
                        2,
                    );
                    let x = rect.left() + label.size().x + 12.;
                    ui.painter().galley(
                        pos2(rect.left(), rect.center().y - label.size().y / 2.),
                        label,
                        theme::text_primary(),
                    );
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(12.)),
                        Icon::ChevronDown,
                        theme::text_secondary(),
                    );
                    if crate::ui::accessibility::label(resp, &title)
                        .on_hover_text(title)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        self.page = Page::Countries;
                        self.query.clear();
                    }
                    ui.add_space(6.);
                    if kit::push_button(ui, None, tr!("U.S. highlights"), true).clicked() {
                        *next = Filters::us_highlights();
                        self.page = Page::Events;
                        self.query.clear();
                    }
                });
                ui.horizontal(|ui| {
                    if ui.available_width() > 410. {
                        ui.label(kit::text(
                            tr!("Impact"),
                            kit::size::CALLOUT,
                            kit::REGULAR,
                            theme::text_secondary(),
                        ));
                        ui.add_space(26.);
                    }
                    let width = (ui.available_width() - 12.) / 4.;
                    for level in [
                        None,
                        Some(Importance::Low),
                        Some(Importance::Medium),
                        Some(Importance::High),
                    ] {
                        let label = level.map_or(tr!("All"), level_label);
                        let selected =
                            level.map_or(next.impacts.is_empty(), |l| next.impacts.contains(&l));
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(width, 29.), Sense::click());
                        let hover = response.hovered() || response.has_focus();
                        kit::outline::paint_track(
                            ui.painter(),
                            rect,
                            6.,
                            if hover {
                                kit::outline::Wash::Hover
                            } else {
                                kit::outline::Wash::Rest
                            },
                        );
                        if selected {
                            ui.painter().rect_filled(rect, 6., theme::text_primary());
                        }
                        let ink = if selected {
                            theme::on_primary()
                        } else {
                            theme::text_primary()
                        };
                        let galley = kit::galley_fitted(
                            ui,
                            label,
                            kit::size::CALLOUT,
                            kit::MEDIUM,
                            ink,
                            (width - 6.).max(1.),
                        );
                        ui.painter()
                            .galley(rect.center() - galley.size() / 2., galley, ink);
                        if crate::ui::accessibility::label(response, label)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            if let Some(l) = level {
                                toggle(&mut next.impacts, l);
                            } else {
                                next.impacts.clear();
                            }
                        }
                        ui.add_space(4.);
                    }
                });
                let before = self.page;
                ui.horizontal(|ui| {
                    let available = ui.available_width();
                    let width = (available / 3.).min(114.);
                    for (page, title) in [
                        (Page::Events, tr!("Events")),
                        (Page::Countries, tr!("Countries")),
                        (Page::Categories, tr!("Categories")),
                    ] {
                        let (rect, response) =
                            ui.allocate_exact_size(vec2(width, 38.), Sense::click());
                        let selected = self.page == page;
                        let ink = if selected || response.hovered() || response.has_focus() {
                            theme::text_primary()
                        } else {
                            theme::text_secondary()
                        };
                        let words = kit::galley_fitted(
                            ui,
                            title,
                            kit::size::CALLOUT,
                            kit::SEMIBOLD,
                            ink,
                            (width - 6.).max(1.),
                        );
                        if selected {
                            ui.painter().hline(
                                rect.left()..=rect.left() + words.size().x,
                                rect.bottom() - 1.,
                                Stroke::new(2., ink),
                            );
                        }
                        ui.painter().galley(
                            pos2(rect.left(), rect.center().y - words.size().y / 2.),
                            words,
                            ink,
                        );
                        if crate::ui::accessibility::label(response, title)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.page = page;
                        }
                    }
                });
                if before != self.page {
                    self.query.clear();
                }
                kit::search_field(
                    ui,
                    Id::unique(("calendar-find", input.tab)),
                    &mut self.query,
                    tr!("Search"),
                    ui.available_width(),
                );
            });
    }

    fn options(&self, ui: &mut Ui, input: &Input, next: &mut Filters) {
        let candidates = candidates(input, self.page);
        let tally =
            |n| (input.answered && (!input.failed || !input.releases.is_empty())).then_some(n);
        let fold = super::super::countries::sort_key;
        let query = fold(self.query.trim());
        let accepts = |name: &str| query.is_empty() || fold(name).contains(&query);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(ui.available_width());
        let mut count = 0;
        match self.page {
            Page::Events => {
                if option(
                    ui,
                    tr!("All events"),
                    next.reports.is_empty(),
                    tally(candidates.len()),
                ) {
                    next.reports.clear();
                }
                kit::divider(ui);
                let mut counts = std::collections::BTreeMap::new();
                for event in &candidates {
                    if let Some(report) = Report::of(&event.name) {
                        *counts.entry(report).or_insert(0) += 1;
                    }
                }
                for report in Report::ALL {
                    let name = report_label(report);
                    if accepts(name) {
                        count += 1;
                        if option(
                            ui,
                            name,
                            next.reports.contains(&report),
                            tally(*counts.get(&report).unwrap_or(&0)),
                        ) {
                            toggle(&mut next.reports, report);
                        }
                    }
                }
            }
            Page::Categories => {
                if option(
                    ui,
                    tr!("All categories"),
                    next.sectors.is_empty(),
                    tally(candidates.len()),
                ) {
                    next.sectors.clear();
                }
                kit::divider(ui);
                for sector in Sector::ALL {
                    let name = sector_label(sector);
                    if accepts(name) {
                        count += 1;
                        if option(
                            ui,
                            name,
                            next.sectors.contains(&sector),
                            tally(
                                candidates
                                    .iter()
                                    .filter(|e| e.sector == Some(sector))
                                    .count(),
                            ),
                        ) {
                            toggle(&mut next.sectors, sector);
                        }
                    }
                }
            }
            Page::Countries => {
                if option(
                    ui,
                    tr!("All countries"),
                    !next.top_economies && next.countries.is_empty(),
                    tally(candidates.len()),
                ) {
                    next.top_economies = false;
                    next.countries.clear();
                }
                if option(
                    ui,
                    tr!("Top 20 economies"),
                    next.top_economies,
                    tally(
                        candidates
                            .iter()
                            .filter(|e| week::TOP_ECONOMIES.contains(&e.country.as_str()))
                            .count(),
                    ),
                ) {
                    next.top_economies = !next.top_economies;
                    if next.top_economies {
                        next.countries
                            .retain(|c| !week::TOP_ECONOMIES.contains(&c.as_str()));
                    }
                }
                kit::divider(ui);
                // Until the list loads, countries in this week's releases and saved picks
                // remain editable. The US is always available, even during an outage.
                let mut regions: std::collections::BTreeMap<_, _> = input
                    .countries
                    .iter()
                    .map(|c| (&*c.code, c.clone()))
                    .collect();
                let saved = next.countries.clone();
                for code in std::iter::once("us")
                    .chain(saved.iter().map(String::as_str))
                    .chain(input.releases.iter().map(|e| e.country.as_str()))
                {
                    regions.entry(code).or_insert_with(|| Country {
                        code: code.to_owned(),
                        name: code.to_ascii_uppercase(),
                    });
                }
                let mut regions: Vec<_> = regions.into_values().collect();
                regions.sort_by_cached_key(|country| {
                    super::super::countries::sort_key(super::super::countries::name(country))
                });
                let mut counts = std::collections::HashMap::new();
                for event in &candidates {
                    *counts.entry(event.country.as_str()).or_insert(0) += 1;
                }
                for country in &regions {
                    let name = super::super::countries::name(country);
                    if accepts(name) || accepts(&country.code) {
                        count += 1;
                        let top = next.top_economies
                            && week::TOP_ECONOMIES.contains(&country.code.as_str());
                        if option(
                            ui,
                            name,
                            top || next.countries.contains(&country.code),
                            tally(*counts.get(country.code.as_str()).unwrap_or(&0)),
                        ) {
                            if top {
                                next.countries
                                    .extend(week::TOP_ECONOMIES.map(str::to_owned));
                                next.top_economies = false;
                            }
                            toggle(&mut next.countries, country.code.clone());
                        }
                    }
                }
            }
        }
        if count == 0 {
            kit::menu_heading(ui, tr!("No matches"));
        }
    }
}
