//! The calendar's filter view stays inside the panel. Every change is saved immediately.
//! Only the selected page and the search within a list are transient.
use super::*;
use crate::ui::kit::MenuRow;
use local_charts_calendar::Importance;
use local_charts_calendar::week::Report;
use std::collections::BTreeSet;

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Page {
    #[default]
    Events,
    Countries,
    Categories,
}

#[derive(Default)]
pub(super) struct View {
    pub open: bool,
    page: Page,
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

pub(super) fn summary(ui: &mut Ui, input: &Input, view: &mut View) {
    let caption = names(input.filters);
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 6,
            right: 6,
            top: 0,
            bottom: 8,
        })
        .show(ui, |ui| {
            let response = kit::menu_row(
                ui,
                MenuRow {
                    icon: Some(Icon::Filter),
                    chevron: true,
                    ..MenuRow::new(&caption)
                },
            );
            if response.clicked() {
                view.open = true;
            }
            response
                .on_hover_text(tr!("Filters"))
                .on_hover_text(caption);
        });
}

fn toggle<T: Ord>(choices: &mut BTreeSet<T>, value: T) {
    if !choices.remove(&value) {
        choices.insert(value);
    }
}

fn option(ui: &mut Ui, label: &str, selected: bool) -> bool {
    kit::menu_row(
        ui,
        MenuRow {
            current: selected,
            reserve_icon: false,
            ..MenuRow::new(label)
        },
    )
    .clicked()
}

impl View {
    pub fn show(&mut self, ui: &mut Ui, input: &Input) -> Option<Filters> {
        let mut next = input.filters.clone();
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(16, 12))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6., 10.);
                ui.horizontal_wrapped(|ui| {
                    if kit::push_button(ui, None, tr!("U.S. highlights"), true).clicked() {
                        next = Filters::us_highlights();
                        self.page = Page::Events;
                        self.query.clear();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit::push_button(
                            ui,
                            None,
                            tr!("Reset"),
                            next != Filters::united_states(),
                        )
                        .clicked()
                        {
                            next = Filters::united_states();
                            self.query.clear();
                        }
                    });
                });
                kit::divider(ui);
                ui.label(kit::text(
                    tr!("Impact"),
                    kit::size::SUBHEADLINE,
                    kit::MEDIUM,
                    theme::text_secondary(),
                ));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(12., 6.);
                    if impact_choice(ui, tr!("All"), next.impacts.is_empty(), None) {
                        next.impacts.clear();
                    }
                    for level in [Importance::Low, Importance::Medium, Importance::High] {
                        if impact_choice(
                            ui,
                            level_label(level),
                            next.impacts.contains(&level),
                            Some(level),
                        ) {
                            toggle(&mut next.impacts, level);
                        }
                    }
                });
                kit::divider(ui);
                let before = self.page;
                kit::segmented_filling(
                    ui,
                    Id::unique(("calendar-pages", input.tab)),
                    &[
                        (Page::Events, tr!("Events")),
                        (Page::Countries, tr!("Countries")),
                        (Page::Categories, tr!("Categories")),
                    ],
                    &mut self.page,
                    ui.available_width(),
                );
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
        let query = self.query.trim().to_lowercase();
        let accepts = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        egui::ScrollArea::vertical()
            .id_salt(("calendar-options", input.tab, self.page))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(0., 4.);
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(4, 4))
                    .show(ui, |ui| {
                        let mut count = 0;
                        match self.page {
                            Page::Events => {
                                if option(ui, tr!("All events"), next.reports.is_empty()) {
                                    next.reports.clear();
                                }
                                kit::divider(ui);
                                for report in Report::ALL {
                                    let name = report_label(report);
                                    if accepts(name) {
                                        count += 1;
                                        if option(ui, name, next.reports.contains(&report)) {
                                            toggle(&mut next.reports, report);
                                        }
                                    }
                                }
                            }
                            Page::Categories => {
                                if option(ui, tr!("All categories"), next.sectors.is_empty()) {
                                    next.sectors.clear();
                                }
                                kit::divider(ui);
                                for sector in Sector::ALL {
                                    let name = sector_label(sector);
                                    if accepts(name) {
                                        count += 1;
                                        if option(ui, name, next.sectors.contains(&sector)) {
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
                                ) {
                                    next.top_economies = false;
                                    next.countries.clear();
                                }
                                if option(ui, tr!("Top 20 economies"), next.top_economies) {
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
                                    super::super::countries::sort_key(
                                        super::super::countries::name(country),
                                    )
                                });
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
                    });
            });
        (next != *input.filters).then_some(next)
    }
}

fn impact_choice(ui: &mut Ui, label: &str, selected: bool, level: Option<Importance>) -> bool {
    let ink = if selected {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let words = kit::galley(ui, label, kit::size::BODY, kit::MEDIUM, ink, f32::INFINITY);
    let gap = if level.is_some() { 16. } else { 0. };
    let (rect, response) =
        ui.allocate_exact_size(vec2(words.size().x.ceil() + gap + 4., 25.), Sense::click());
    let response = crate::ui::accessibility::label(response, label)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if let Some(level) = level {
        let bars = Rect::from_center_size(
            egui::pos2(rect.left() + 7.5, rect.center().y),
            vec2(11., 10.),
        );
        super::super::paint_importance(ui, bars, level);
    }
    ui.painter().galley(
        egui::pos2(
            rect.left() + 2. + gap,
            rect.center().y - words.size().y / 2.,
        ),
        words,
        ink,
    );
    if selected || response.hovered() {
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            egui::Stroke::new(1.5, ink),
        );
    }
    response.clicked()
}
