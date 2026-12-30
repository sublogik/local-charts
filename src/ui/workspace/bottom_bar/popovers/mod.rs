use super::{
    labels::{duration, icon, name},
    strip::{ink, quote_change, quote_price, spark, time},
    *,
};
use crate::i18n::{datetime, tr};
use crate::model::{
    ReplaySpeed, ReplayStatus,
    bottom_bar::{Block, Change},
    timezone::{self, active_timezone},
};
use crate::ui::{
    icons::{self, Icon},
    kit, shortcut, theme,
};
use egui::{Rect, Response, pos2, vec2};
use local_charts_market_core::calendar::civil_from_days;

mod chart;
mod markets;
/// Each open card has its own date, tab and search. A popup can come and
/// go without changing the card behind it.
#[derive(Default)]
pub(super) struct Details {
    expanded: Option<(Kind, Option<u64>)>,
    height_menu: bool,
    pub(super) tab: u8,
    zone_search: String,
    zones: labels::Zones,
    date: Option<chart::Date>,
    pub(super) selected_quote: Option<(u64, InstrumentId)>,
}

pub(super) fn context(ui: &Ui, response: &Response, bar: &Bar, b: &Block) -> Option<Action> {
    let mut trigger = response.clone();
    trigger.id = kit::child_button_id(response.id, "options");
    if !trigger.secondary_clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&trigger))
    {
        return None;
    }
    block_menu(ui, &trigger, bar, b, true)
}

pub(super) fn options(ui: &Ui, trigger: &Response, bar: &Bar, b: &Block) -> Option<Action> {
    if trigger.clicked()
        || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(trigger))
    {
        block_menu(ui, trigger, bar, b, false)
    } else {
        context(ui, trigger, bar, b)
    }
}

fn block_menu(
    ui: &Ui,
    trigger: &Response,
    bar: &Bar,
    b: &Block,
    at_pointer: bool,
) -> Option<Action> {
    let index = bar.blocks.iter().position(|v| v.id == b.id)?;
    let labels = [
        (tr!("Options"), None),
        (tr!("Move left"), None),
        (tr!("Move right"), None),
        (tr!("Only when expanded"), None),
        (tr!("Hide"), None),
    ];
    let rows = |ui: &mut Ui| {
        for (i, (label, _)) in labels.iter().enumerate() {
            let enabled = match i {
                1 => index > 0,
                2 => index + 1 < bar.blocks.len(),
                _ => true,
            };
            if kit::menu_row(
                ui,
                kit::MenuRow {
                    enabled,
                    checked: i == 3 && b.expanded_only,
                    ..kit::MenuRow::new(label)
                },
            )
            .clicked()
            {
                ui.close();
                return Some(match i {
                    0 => Action::Edit(b.id),
                    1 => Action::Move(b.id, index - 1),
                    2 => Action::Move(b.id, index + 1),
                    3 => Action::ExpandedOnly(b.id),
                    _ => Action::HideBlock(b.id),
                });
            }
        }
        None
    };
    if at_pointer {
        kit::fitted_context_menu(ui, trigger, &labels, rows)
    } else {
        kit::fitted_menu_rows(ui, trigger, egui::RectAlign::TOP_END, &labels, rows)
    }
    .flatten()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &Ui,
    response: &Response,
    state: &mut State,
    data: &Snapshot,
    bar: &Bar,
    block: Option<&Block>,
    overflow: &[&Block],
    key: bool,
) -> Option<Action> {
    let id = egui::Popup::default_response_id(response);
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    if !open && !response.clicked() && !key {
        return None;
    }
    if !open {
        state.popup = Some(id);
        state.details.expanded = None;
        state.details.height_menu = false;
        state.details.tab = 0;
        state.details.zone_search.clear();
        state.details.date = None;
    }
    let tray = &mut state.tray;
    let state = &mut state.details;
    if key {
        egui::Popup::toggle_id(ui.ctx(), id);
    }
    const INSET: i8 = 8;
    let width = if state.height_menu {
        tray::height_width(ui) + 2. * f32::from(INSET)
    } else {
        (ui.ctx().content_rect().width() - 24.).clamp(210., 376.)
    };
    let height = (response.rect.top() - ui.ctx().content_rect().top() - 36.).max(100.);
    let popup = kit::menu_popup(response)
        .align(
            if response.rect.center().x < ui.ctx().content_rect().center().x {
                egui::RectAlign::TOP_START
            } else {
                egui::RectAlign::TOP_END
            },
        )
        .gap(7.)
        .width(width);
    kit::show_popup(response, popup, |ui| {
        ui.set_width(width - kit::MENU_FRAME_MARGIN);
        ui.set_max_height(height);
        ui.spacing_mut().item_spacing = vec2(6., 6.);
        kit::scroll::keep_bars_visible(ui);
        let area = egui::ScrollArea::vertical()
            .max_height(height)
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(INSET)
                    .show(ui, |ui| {
                        let chosen = state
                            .expanded
                            .map(|(k, _)| k)
                            .or_else(|| block.map(|b| b.kind));
                        let selected = if let Some((k, id)) = state.expanded {
                            bar.blocks
                                .iter()
                                .find(|b| b.kind == k && id.is_none_or(|v| v == b.id))
                        } else {
                            block
                        };
                        if state.expanded.is_some()
                            && icons::button(
                                ui,
                                Icon::ChevronLeft,
                                16.,
                                theme::text_secondary(),
                                tr!("Back"),
                            )
                            .clicked()
                        {
                            state.expanded = None;
                            state.selected_quote = None;
                        }
                        if let Some(b) = selected {
                            tray.show(b, b.picks.len());
                        }
                        body(ui, state, data, chosen, selected, overflow, bar)
                    })
                    .inner
            });
        kit::scroll::fade_page(ui, &area, kit::menu_fill());
        if area.inner.is_some()
            && !matches!(
                area.inner,
                Some(
                    Action::Seconds(_)
                        | Action::SetPrivacy(_)
                        | Action::Remind(_)
                        | Action::Replay(_)
                        | Action::Unpin(_, _)
                        | Action::Autosave(_)
                )
            )
        {
            ui.close();
        }
        area.inner
    })
    .and_then(|r| r.inner)
}

fn heading(ui: &mut Ui, title: &str, detail: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(kit::text(
            title,
            kit::size::BODY + 2.,
            kit::SEMIBOLD,
            theme::text_primary(),
        ));
        if !detail.is_empty() {
            right(
                ui,
                detail,
                kit::size::CALLOUT,
                kit::REGULAR,
                theme::text_secondary(),
            );
        }
    });
    ui.add_space(2.);
}

fn hint(ui: &mut Ui, text: impl Into<String>) {
    ui.label(kit::text(
        text,
        kit::size::CALLOUT,
        kit::REGULAR,
        theme::text_secondary(),
    ));
}

fn row(ui: &mut Ui, label: &str, shortcut: Option<&str>, checked: bool) -> bool {
    kit::menu_row(
        ui,
        kit::MenuRow {
            checked,
            focused: checked,
            shortcut,
            ..kit::MenuRow::new(label)
        },
    )
    .clicked()
}

fn right(ui: &mut Ui, text: &str, size: f32, weight: f32, ink: egui::Color32) {
    let width = kit::galley(ui, text, size, weight, ink, f32::INFINITY)
        .size()
        .x;
    ui.add_space((ui.available_size_before_wrap().x - width - 2.).max(0.));
    ui.label(kit::text(text, size, weight, ink));
}

fn line(ui: &mut Ui, label: &str, value: &str) {
    ui.horizontal_wrapped(|ui| {
        hint(ui, label);
        right(
            ui,
            value,
            kit::size::BODY,
            kit::MEDIUM,
            theme::text_primary(),
        );
    });
}

pub(super) fn link(ui: &mut Ui, text: &str) -> bool {
    ui.add(
        egui::Label::new(
            kit::text(text, kit::size::BODY, kit::REGULAR, theme::text_secondary()).underline(),
        )
        .sense(egui::Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

fn button(ui: &mut Ui, label: &str) -> bool {
    kit::sheet_button(ui, label, true, true).clicked()
}

fn body(
    ui: &mut Ui,
    state: &mut Details,
    data: &Snapshot,
    kind: Option<Kind>,
    b: Option<&Block>,
    overflow: &[&Block],
    bar: &Bar,
) -> Option<Action> {
    use Kind::*;
    let Some(k) = kind else {
        return more(ui, state, data, overflow, bar);
    };
    let f = data.focus.as_ref();
    let detail = match k {
        Date => shortcut::GO_TO_DATE.label(),
        Session => shortcut::SWITCH_SESSION.label(),
        Calendar => shortcut::ECONOMIC_CALENDAR.label(),
        Clock => tr!("All windows").to_owned(),
        Scale | Ranges | Company | Headlines => f.map_or_else(String::new, |f| {
            f.instrument.source.display_symbol(&f.instrument.symbol)
        }),
        Profit | Positions => data.account.as_ref().map_or_else(String::new, |a| {
            if a.paper { tr!("Paper") } else { tr!("Live") }.to_owned()
        }),
        Version => format!("{} · {}", std::env::consts::OS, std::env::consts::ARCH),
        Feeds => tr!("Oldest quote").to_owned(),
        Replay => data.replay.as_ref().map_or_else(String::new, |view| {
            if view.status == ReplayStatus::Playing {
                tr!("Running")
            } else {
                tr!("Paused")
            }
            .to_owned()
        }),
        _ => String::new(),
    };
    heading(
        ui,
        match k {
            Clock => tr!("Time zone"),
            Version => crate::build_info::PICTURE_NAME,
            Layout => data.layout.as_deref().unwrap_or(tr!("Unnamed")),
            _ => name(k),
        },
        &detail,
    );
    content(ui, state, data, k, b, false)
}

pub(super) fn content(
    ui: &mut Ui,
    state: &mut Details,
    data: &Snapshot,
    k: Kind,
    b: Option<&Block>,
    inline: bool,
) -> Option<Action> {
    use Kind::*;
    let id = b.map_or(0, |b| b.id);
    let now = data.now;
    let f = data.focus.as_ref();
    let mut result = None;
    match k {
        Date | Ranges => return chart::date(ui, state, f?, now, k == Ranges && !inline),
        Scale => return chart::scale(ui, f?),
        Session => return chart::session(ui, f?, now),
        Sessions => {
            for (market, hours) in strip::sessions(b?) {
                let label = market.source.display_symbol(&market.symbol);
                if row(
                    ui,
                    &label,
                    Some(strip::phase_label(hours.phase(now))),
                    false,
                ) {
                    result = Some(Action::OpenChart(market.clone()));
                }
                line(
                    ui,
                    hours.zone(),
                    &kit::time_text::clock_time(hours.local_ms(now), 0),
                );
                if let Some((at, next)) = hours.timeline(now).next {
                    line(
                        ui,
                        strip::phase_label(next),
                        &kit::time_text::date_time_text(hours.local_ms(at), 0),
                    );
                }
                kit::menu_separator(ui);
            }
            if link(ui, tr!("Options")) {
                result = Some(Action::Edit(id));
            }
        }
        Clock | World => return chart::zones(ui, state, f.map_or(Grid::Utc, |f| f.grid), b, now),
        Quotes | Watchlist | Sectors | Breadth => return markets::quotes(ui, state, data, b?),
        Calendar => return markets::calendar(ui, data),
        Headlines => return super::news::stories(ui, data.headlines.as_deref()?),
        Company | Dividend => {
            let events = if k == Company {
                data.companies.as_slice()
            } else {
                data.dividend.as_slice()
            };
            for event in events {
                let (y, m, d) = civil_from_days(event.day);
                let day = datetime::date(y, m, d);
                if row(
                    ui,
                    &event.instrument.symbol,
                    Some(&format!("{} · {day}", event.kind)),
                    false,
                ) {
                    return Some(Action::Financials(event.instrument.clone()));
                }
            }
            kit::menu_separator(ui);
            if f.is_some_and(|f| f.events) && link(ui, tr!("Event settings")) {
                result = Some(Action::Events);
            }
        }
        Alerts => {
            let alerts = data.alerts.as_ref()?;
            let labels = [
                (0, format!("{} {}", tr!("Fired"), alerts.fired.len())),
                (1, format!("{} {}", tr!("Running"), alerts.active.len())),
                (2, format!("{} {}", tr!("Paused"), alerts.paused.len())),
            ];
            let tabs = labels.each_ref().map(|(i, t)| (*i, t.as_str()));
            super::choices(
                ui,
                ui.scope_id().with("alerts"),
                &tabs,
                &mut state.tab,
                ui.available_width(),
            );
            if state.tab == 0 {
                for (title, t) in &alerts.fired {
                    line(
                        ui,
                        title,
                        &kit::time_text::date_time_text(*t, timezone::effective_offset_secs(*t)),
                    );
                }
                if alerts.unseen > 0 && link(ui, tr!("Mark as read")) {
                    result = Some(Action::ReadAlerts);
                }
            } else {
                for label in if state.tab == 1 {
                    &alerts.active
                } else {
                    &alerts.paused
                } {
                    hint(ui, label);
                }
            }
            kit::menu_separator(ui);
            ui.horizontal_wrapped(|ui| {
                if f.is_some_and(|f| crate::ui::chart::card::supports_alerts(f.instrument.source))
                    && kit::push_button(ui, Some(Icon::Plus), tr!("New alert"), true).clicked()
                {
                    result = Some(Action::NewAlert);
                }
                if link(ui, tr!("Manage alerts")) {
                    result = Some(Action::Alerts);
                }
            });
        }
        Feeds => {
            let mut feeds = data.feeds.iter().collect::<Vec<_>>();
            feeds.sort_by_key(|feed| !feed.trouble);
            for feed in feeds {
                let market = &feed.instrument;
                let age = feed
                    .at
                    .map_or_else(|| "—".into(), |t| duration(now.saturating_sub(t)));
                line(
                    ui,
                    market.source.display_name(),
                    &format!("{} · {age}", market.symbol),
                );
                ui.label(kit::text(
                    &feed.state,
                    kit::size::BODY,
                    kit::MEDIUM,
                    if feed.trouble || feed.delayed {
                        kit::Tone::Warning.text()
                    } else {
                        theme::text_secondary()
                    },
                ));
                if (market.source == DataSource::Yahoo
                    || crate::ui::settings::market_data::Service::for_source(market.source)
                        .is_some())
                    && link(ui, tr!("Market data settings"))
                {
                    result = Some(Action::Settings(market.source));
                }
                kit::menu_separator(ui);
            }
            if button(
                ui,
                if data.warning().is_some() {
                    tr!("Retry")
                } else {
                    tr!("Reload")
                },
            ) {
                result = Some(Action::Retry);
            }
        }
        Portfolio | Holdings | Profit | Positions => {
            let trading = matches!(k, Profit | Positions);
            if trading {
                let account = data.account.as_ref()?;
                if let Some(profit) = &account.profit {
                    ui.label(kit::text(
                        profit,
                        kit::size::TITLE2 + 4.,
                        kit::SEMIBOLD,
                        ink(account.direction),
                    ));
                }
                for (label, value) in &account.details {
                    line(ui, label, value);
                }
                if account.masked_orders {
                    hint(ui, crate::model::portfolio::format::MASK);
                }
                if let Some(n) = account.positions {
                    line(ui, tr!("Positions"), &n.to_string());
                }
                if let Some(n) = account.orders {
                    line(ui, tr!("Working orders"), &n.to_string());
                }
            } else {
                let p = data.portfolio.as_ref()?;
                ui.label(kit::text(
                    &p.value,
                    kit::size::TITLE2 + 4.,
                    kit::SEMIBOLD,
                    theme::text_primary(),
                ));
                ui.label(kit::text(
                    &p.day,
                    kit::size::BODY,
                    kit::MEDIUM,
                    ink(p.direction),
                ));
                if p.delayed {
                    hint(ui, tr!("Delayed"));
                }
                for Mover {
                    symbol,
                    amount,
                    percent: pct,
                    ..
                } in p.ranked(b).take(10)
                {
                    line(
                        ui,
                        symbol,
                        &format!("{amount:+.2} {} · {pct:+.2}%", p.currency),
                    );
                }
            }
            kit::menu_separator(ui);
            ui.horizontal_wrapped(|ui| {
                if kit::push_button(
                    ui,
                    Some(if data.private {
                        Icon::EyeSlash
                    } else {
                        Icon::Eye
                    }),
                    if data.private {
                        tr!("Show figures")
                    } else {
                        tr!("Hide figures")
                    },
                    true,
                )
                .clicked()
                {
                    result = Some(Action::SetPrivacy(!data.private));
                }
                let (label, action) = match &data.account {
                    Some(account) if trading => account.destination(),
                    _ => (tr!("Portfolio"), Action::Portfolio),
                };
                if link(ui, label) {
                    result = Some(action);
                }
            });
        }
        Replay => return replay(ui, data.replay.as_ref()?),
        Layout => {
            hint(
                ui,
                if data.layout_error {
                    tr!("Save failed")
                } else if data.layout_dirty || data.layout.is_none() {
                    tr!("Unsaved")
                } else {
                    tr!("Saved")
                },
            );
            if let Some(mut auto) = data.layout_auto
                && kit::switch_row(ui, tr!("Autosave"), &mut auto).clicked()
            {
                result = Some(Action::Autosave(auto));
            }
            kit::menu_separator(ui);
            if row(ui, tr!("Save now"), Some(&shortcut::SAVE.label()), false) {
                result = Some(Action::Save);
            }
            if data.layout.is_some() && row(ui, tr!("Make a Copy"), None, false) {
                result = Some(Action::Copy);
            }
            if link(ui, tr!("Manage layouts")) {
                result = Some(Action::Layouts);
            }
        }
        Version => {
            line(ui, tr!("Installed"), crate::build_info::VERSION);
            kit::menu_separator(ui);
            if link(ui, tr!("Version & updates")) {
                result = Some(Action::About);
            }
        }
        Note if inline => {
            if let Some(note) = &data.note {
                hint(ui, note);
            }
            if button(ui, name(Note)) {
                return Some(Action::Note);
            }
        }
        Note => return Some(Action::Note),
        Countdown => {
            hint(ui, f?.countdown.as_deref()?);
            if link(ui, tr!("Options")) {
                result = Some(Action::Edit(id));
            }
        }
    }
    result
}

fn more(
    ui: &mut Ui,
    state: &mut Details,
    data: &Snapshot,
    overflow: &[&Block],
    bar: &Bar,
) -> Option<Action> {
    let hidden = bar.hidden;
    if state.height_menu {
        return tray::height_menu(ui, data.tray, &mut state.height_menu);
    }
    heading(ui, tr!("Status bar"), "F6");
    let item = |ui: &mut Ui, b: &Block| {
        let detail = strip::summary(b, data);
        let stacked = !detail.is_empty()
            && kit::menu_width_for_rows(ui, &[(name(b.kind), Some(detail.as_str()))], 0.) + 22.
                - kit::MENU_FRAME_MARGIN
                > ui.available_width();
        let response = kit::menu_row(
            ui,
            kit::MenuRow {
                icon: Some(icon(b.kind)),
                chevron: true,
                shortcut: (!stacked && !detail.is_empty()).then_some(detail.as_str()),
                ..kit::MenuRow::new(name(b.kind))
            },
        );
        if stacked {
            let label = ui.add(
                egui::Label::new(kit::text(
                    detail,
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                ))
                .wrap()
                .sense(egui::Sense::click()),
            );
            response.clicked() || label.clicked()
        } else {
            response.clicked()
        }
    };
    for b in overflow {
        if item(ui, b) {
            state.expanded = Some((b.kind, Some(b.id)));
            state.selected_quote = None;
        }
    }
    if !hidden {
        for b in bar.blocks.iter().filter(|b| b.expanded_only && b.visible) {
            if kit::menu_item(ui, icon(b.kind), name(b.kind), true, false) {
                return Some(Action::Reveal(b.id));
            }
        }
        if !overflow.is_empty() || bar.blocks.iter().any(|b| b.visible && b.expanded_only) {
            kit::menu_separator(ui);
        }
        if tray::height_row(ui, data.tray) {
            state.height_menu = true;
        }
    }
    for k in [
        Kind::Layout,
        Kind::Replay,
        Kind::Session,
        Kind::Profit,
        Kind::Version,
    ] {
        if overflow.iter().any(|b| b.kind == k) {
            continue;
        }
        if k == Kind::Replay && data.replay.is_none() {
            if data.focus.is_some() && kit::menu_item(ui, icon(k), name(k), true, false) {
                return Some(Action::ToggleReplay);
            }
        } else if data.available(k) && item(ui, &Block::new(k, 0)) {
            state.expanded = Some((k, None));
        }
    }
    if data.focus.as_ref().is_some_and(|f| f.events)
        && kit::menu_item(ui, Icon::Calendar, tr!("Chart events"), true, false)
    {
        return Some(Action::Events);
    }
    kit::menu_separator(ui);
    if kit::menu_item(ui, Icon::Sliders, tr!("Customize status bar…"), true, false) {
        return Some(Action::Edit(0));
    }
    let shortcut = crate::ui::shortcut::STATUS_BAR.label();
    if row(
        ui,
        if hidden {
            tr!("Show bar")
        } else {
            tr!("Hide status bar")
        },
        (!shortcut.is_empty()).then_some(shortcut.as_str()),
        false,
    ) {
        return Some(Action::Hide);
    }
    None
}

fn replay(ui: &mut Ui, view: &ReplayView) -> Option<Action> {
    let playing = view.status == ReplayStatus::Playing;
    if let Some(ms) = view.current_ms {
        line(
            ui,
            view.symbol.as_deref().unwrap_or_default(),
            &kit::time_text::date_time_text(ms, timezone::effective_offset_secs(ms)),
        );
    }
    let mut cmd = None;
    if let Some(index) = view.bar_index.filter(|i| *i < view.bars_total) {
        ui.spacing_mut().slider_width = ui.available_width();
        ui.spacing_mut().interact_size.y = 23.;
        let mut at = index as f32;
        if ui
            .add(
                egui::Slider::new(&mut at, 0.0..=view.bars_total.saturating_sub(1) as f32)
                    .show_value(false),
            )
            .changed()
        {
            cmd = Some(if at > index as f32 {
                ReplayCommand::StepForward(at as usize - index)
            } else {
                ReplayCommand::StepBack(index - at as usize)
            });
        }
        ui.horizontal_wrapped(|ui| {
            for (ic, tip, c) in [
                (Icon::Cycle, tr!("Restart"), ReplayCommand::Restart),
                (
                    Icon::ChevronLeft,
                    tr!("Previous bar"),
                    ReplayCommand::StepBack(1),
                ),
                if playing {
                    (Icon::PauseFill, tr!("Pause"), ReplayCommand::Pause)
                } else {
                    (Icon::PlayFill, tr!("Play"), ReplayCommand::Play)
                },
                (
                    Icon::ChevronRight,
                    tr!("Next bar"),
                    ReplayCommand::StepForward(1),
                ),
            ] {
                if icons::button(ui, ic, 18., theme::text_primary(), tip).clicked() {
                    cmd = Some(c);
                }
            }
            let mut speed = view.speed.unwrap_or(ReplaySpeed::Normal);
            let choices = [ReplaySpeed::Normal, ReplaySpeed::Double, ReplaySpeed::Five]
                .map(|s| (s, s.label()));
            kit::segmented(ui, ui.scope_id().with("speed"), &choices, &mut speed);
            if view.speed.is_some_and(|old| old != speed) {
                cmd = Some(ReplayCommand::SetSpeed(speed));
            }
        });
    }
    kit::menu_separator(ui);
    if link(ui, tr!("Start date")) {
        return Some(Action::StartDate);
    }
    if button(ui, tr!("Return to live")) {
        return Some(Action::ToggleReplay);
    }
    cmd.map(Action::Replay)
}
