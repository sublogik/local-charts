use super::*;
use egui::{Align, Layout, RectAlign};

impl View {
    pub(super) fn controls(&mut self, ui: &mut Ui, snap: &Snapshot, actions: &mut Vec<Action>) {
        let asleep = snap.state == State::Asleep;
        let settings = &snap.settings;
        let mut focus = false;
        let search_id = ui.scope_id().with("search");
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 32.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 3.;
                ui.add_space(3.);
                scope(ui, snap, actions);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(3.);
                    if snap.refreshing || asleep || snap.state == State::Loading {
                        let (rect, _) =
                            ui.allocate_exact_size(vec2(24., 24.), egui::Sense::hover());
                        kit::loading::LoadingIndicator::new()
                            .size(12.)
                            .paint_at(ui, rect.shrink(6.));
                    } else if icon(ui, Icon::Cycle, tr!("Refresh"), false).clicked() {
                        actions.push(Action::Refresh);
                    }
                    if toggle(
                        ui,
                        Icon::Magnifier,
                        tr!("Search"),
                        self.search_open || !settings.search.is_empty(),
                    ) {
                        self.search_open = !self.search_open;
                        if self.search_open {
                            focus = true;
                        } else if !self.input.is_empty() || !settings.search.is_empty() {
                            self.input.clear();
                            actions.push(Action::Search(String::new()));
                        }
                    }
                    if toggle(ui, Icon::BellBadge, tr!("Unread only"), settings.unread) {
                        actions.push(Action::Unread(!settings.unread));
                    }
                    sources(ui, snap, actions);
                });
            },
        );
        if self.search_open {
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(6, 3))
                .show(ui, |ui| {
                    let nonempty = !self.input.is_empty();
                    let field = kit::search_field(
                        ui,
                        search_id,
                        &mut self.input,
                        tr!("Search headlines"),
                        ui.available_width(),
                    );
                    if focus {
                        field.request_focus();
                    }
                    if field.changed() || nonempty && self.input.is_empty() {
                        if let Some((at, _)) = self.input.char_indices().nth(MAX_SEARCH) {
                            self.input.truncate(at);
                        }
                        actions.push(Action::Search(self.input.clone()));
                    }
                });
        }
        kit::divider(ui);
    }
}

fn toggle(ui: &mut Ui, mark: Icon, title: &str, active: bool) -> bool {
    let response = icon(ui, mark, title, active);
    if active {
        ui.painter().hline(
            response.rect.shrink(5.).x_range(),
            response.rect.bottom(),
            egui::Stroke::new(1.5, theme::text_primary()),
        );
    }
    response.clicked()
}

fn scope(ui: &mut Ui, snap: &Snapshot, actions: &mut Vec<Action>) {
    let symbol = snap
        .context
        .symbol
        .as_ref()
        .map_or(tr!("Symbol"), |s| s.ticker.as_ref());
    let full = [
        kit::Segment::new(Scope::Symbol, symbol).tooltip(tr!("Symbol")),
        kit::Segment::new(Scope::Watchlist, tr!("Watchlist")),
        kit::Segment::new(Scope::Positions, tr!("Positions")),
        kit::Segment::new(Scope::Market, tr!("All")).tooltip(tr!("Market news")),
    ];
    let short = [
        full[0],
        kit::Segment::new(Scope::Watchlist, tr!("List")).tooltip(tr!("Watchlist")),
        kit::Segment::new(Scope::Positions, tr!("Pos.")).tooltip(tr!("Positions")),
        full[3],
    ];
    let room = ui.available_width() - 120.;
    let id = ui.scope_id().with("scope");
    let selected = snap.settings.scope;
    let choice = if kit::segments_width(ui, &full) <= room {
        kit::segments(ui, id, &full, selected, true)
    } else if kit::segments_width(ui, &short) <= room {
        kit::segments(ui, id, &short, selected, true)
    } else {
        let choices = [
            (Scope::Symbol, symbol),
            (Scope::Watchlist, tr!("Watchlist")),
            (Scope::Positions, tr!("Positions")),
            (Scope::Market, tr!("All")),
        ];
        let label = choices
            .iter()
            .find(|(s, _)| *s == selected)
            .map(|(_, label)| *label);
        let trigger = kit::picker_trigger(ui, room.max(56.), 24., label, "", true);
        if !menu_active(&trigger) {
            return;
        }
        kit::fitted_menu(
            ui,
            &trigger,
            RectAlign::BOTTOM_START,
            &choices.map(|(_, label)| label),
            |ui| {
                for (s, label) in choices {
                    if checked(ui, label, s == selected).clicked() {
                        ui.close();
                        return Some(s);
                    }
                }
                None
            },
        )
        .flatten()
    };
    if let Some(scope) = choice
        && scope != selected
    {
        actions.push(Action::Scope(scope));
    }
}

fn checked(ui: &mut Ui, label: &str, checked: bool) -> egui::Response {
    kit::menu_row(
        ui,
        kit::MenuRow {
            checked,
            ..kit::MenuRow::new(label)
        },
    )
}

/// The same providers can be chosen from the menu and suggested by an empty list.
pub(super) fn offered(snap: &Snapshot) -> impl Iterator<Item = &Provider> {
    snap.providers
        .iter()
        .filter(|provider| !snap.missing.contains(&provider.source))
}

fn sources(ui: &mut Ui, snap: &Snapshot, actions: &mut Vec<Action>) {
    let title = tr!("Sources");
    let trigger = if ui.available_width() > 140. {
        let width = kit::galley(
            ui,
            title,
            kit::size::BODY,
            kit::REGULAR,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x + 38.;
        if width < ui.available_width() {
            kit::picker_trigger(ui, width, 24., Some(title), "", true)
        } else {
            icon(ui, Icon::Sliders, title, false)
        }
    } else {
        icon(ui, Icon::Sliders, title, !snap.settings.disabled.is_empty())
    };
    if !menu_active(&trigger) {
        return;
    }
    if !trigger.clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&trigger))
    {
        return;
    }
    let all = tr!("All sources");
    let setup = tr!("Finnhub settings…");
    let missing: Vec<_> = snap.missing.iter().map(why_missing).collect();
    let offered: Vec<_> = offered(snap).collect();
    let names: Vec<_> = offered
        .iter()
        .map(|p| p.source.label())
        .chain(missing.iter().map(String::as_str))
        .chain([all, setup])
        .collect();
    let screen = ui.ctx().content_rect();
    let room = (screen.bottom() - trigger.rect.bottom()).max(trigger.rect.top() - screen.top());
    let max_height = (room.min(kit::MENU_MAX_HEIGHT)
        - (2 + missing.len()) as f32 * kit::MENU_ROW_HEIGHT
        - 18.
        - kit::MENU_FRAME_MARGIN
        - 8.)
        .max(kit::MENU_ROW_HEIGHT);
    kit::fitted_menu(ui, &trigger, RectAlign::BOTTOM_END, &names, |ui| {
        let enabled = |source: &Source| !snap.settings.disabled.contains(source);
        if offered.is_empty() {
            kit::menu_row(
                ui,
                kit::MenuRow {
                    enabled: false,
                    ..kit::MenuRow::new(all)
                },
            );
        } else {
            let on = offered.iter().all(|p| enabled(&p.source));
            if checked(ui, all, on).clicked() {
                actions.push(Action::AllSources(!on));
            }
        }
        kit::menu_separator(ui);
        egui::ScrollArea::vertical()
            .max_height((max_height / kit::MENU_ROW_HEIGHT).floor() * kit::MENU_ROW_HEIGHT)
            .show_rows(ui, kit::MENU_ROW_HEIGHT, offered.len(), |ui, range| {
                for provider in &offered[range] {
                    let source = &provider.source;
                    let response = checked(ui, source.label(), enabled(source));
                    if response.clicked() {
                        actions.push(Action::Source(source.clone(), !enabled(source)));
                    }
                    if !provider.name.is_empty() {
                        response.on_hover_text(&*provider.name);
                    }
                }
            });
        for why in &missing {
            kit::menu_row(
                ui,
                kit::MenuRow {
                    enabled: false,
                    ..kit::MenuRow::new(why)
                },
            );
        }
        kit::menu_separator(ui);
        if kit::menu_item(ui, Icon::Key, setup, true, false) {
            actions.push(Action::Intent(Intent::ConfigureFinnhub));
            ui.close();
        }
    });
}

/// A source that cannot be read, and what it lacks.
fn why_missing(source: &Source) -> String {
    match source {
        Source::Finnhub => tr!("{source} · Needs an API key", source = source.label()),
        _ => tr!(
            "{source} · Not available in this version",
            source = source.label()
        ),
    }
}

pub(super) fn status(ui: &mut Ui, snap: &Snapshot, actions: &mut Vec<Action>) {
    match &snap.state {
        State::Lost => {
            let recent;
            let message = if let Some(time) = snap.checks.ibkr {
                recent = tr!(
                    "IBKR news paused · {time}",
                    time = list::short_time(time, snap.now)
                );
                &recent
            } else {
                tr!("Gateway disconnected · IBKR news paused")
            };
            let public = [
                (Source::Sec, snap.checks.sec),
                (Source::Finnhub, snap.checks.finnhub),
            ];
            let names: Vec<_> = public
                .iter()
                .filter(|(source, time)| time.is_some() && !snap.unavailable.contains(source))
                .map(|(source, _)| source.label())
                .collect();
            let active = (!names.is_empty())
                .then(|| tr!("Active · {sources}", sources = i18n::join_list(&names)));
            band(ui, message, active.as_deref(), true, Some(actions));
        }
        State::ReadOnly(reason) => {
            let wants = snap.wants();
            let codes: Vec<_> = wants
                .sources()
                .filter(|s| matches!(s, Source::Ibkr(_)) && !snap.unavailable.contains(*s))
                .map(Source::label)
                .collect();
            let names = (!codes.is_empty())
                .then(|| tr!("IBKR · {sources}", sources = i18n::join_list(&codes)));
            band(ui, reason, names.as_deref(), false, None);
        }
        State::Loading if !snap.page.rows.is_empty() => {
            band(ui, tr!("Loading…"), None, false, None)
        }
        State::Asleep => {
            let message = tr!("Snapshot · {time}", time = list::timestamp(snap.as_of));
            band(ui, &message, None, false, None);
        }
        _ => {}
    }
    let mut failures = Vec::new();
    if snap.storage_error {
        failures.push(tr!("News history unavailable").to_owned());
    }
    if !snap.unavailable.is_empty() {
        let codes: Vec<_> = snap.unavailable.iter().map(Source::label).collect();
        failures.push(tr!(
            "Unavailable · {sources}",
            sources = i18n::join_list(&codes)
        ));
    }
    if snap.incomplete {
        failures.push(tr!("Some headlines may be missing").to_owned());
    }
    if !failures.is_empty() {
        band(ui, &failures.join("  ·  "), None, true, None);
    }
}

fn band(
    ui: &mut Ui,
    message: &str,
    detail: Option<&str>,
    error: bool,
    reconnect: Option<&mut Vec<Action>>,
) {
    let tint = if error {
        kit::RED
    } else {
        theme::text_secondary()
    };
    egui::Frame::NONE
        .fill(theme::with_alpha(tint, 0.09))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 24.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 3.;
                    ui.add_space(6.);
                    if let Some(actions) = reconnect
                        && icon(ui, Icon::Bolt, tr!("Reconnect"), false).clicked()
                    {
                        actions.push(Action::Intent(Intent::Reconnect));
                    }
                    let width = ui.available_width();
                    ui.add_sized(
                        vec2(
                            if detail.is_some() {
                                width * 0.54
                            } else {
                                width
                            },
                            22.,
                        ),
                        egui::Label::new(kit::text(
                            message,
                            kit::size::SUBHEADLINE,
                            kit::REGULAR,
                            tint,
                        ))
                        .truncate()
                        .halign(Align::Min),
                    )
                    .on_hover_text(message);
                    if let Some(text) = detail {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(6.);
                            ui.add(
                                egui::Label::new(kit::text(
                                    text,
                                    kit::size::CAPTION,
                                    kit::REGULAR,
                                    theme::text_secondary(),
                                ))
                                .truncate(),
                            )
                            .on_hover_text(text);
                        });
                    }
                },
            );
        });
}
