//! Compact, read-only view of the same rules and coverage as the Alerts window.
mod empty;
mod rows;

use super::{
    center::Destination,
    monitor::{self, Group},
    script_list::ScriptAlertRow,
};
use crate::i18n::{self, tr};
use crate::model::alert::{
    AlertId, AlertRuntimeHealth, AlertState, PriceAlert, health::Coverage, pine::PineAlertState,
};
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
    watchlist::frame,
};
use eframe::egui::{self, Rect, Sense, Ui, pos2, vec2};
use std::{collections::HashSet, sync::Arc};

pub(crate) enum Action {
    Close,
    Create,
    Edit(AlertId),
    Open(Destination),
}

pub(crate) struct Quote {
    pub last: f64,
    pub trail: Vec<f64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Hash, Debug)]
enum Filter {
    #[default]
    All,
    Live,
    InTurn,
    Waiting,
    Off,
    Paused,
    Fired,
}

impl Filter {
    const ALL: [Self; 7] = [
        Self::All,
        Self::Live,
        Self::InTurn,
        Self::Waiting,
        Self::Off,
        Self::Paused,
        Self::Fired,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => tr!("All"),
            Self::Live => tr!("Live"),
            Self::InTurn => tr!("In turn"),
            Self::Waiting => tr!("Waiting for data"),
            Self::Off => tr!("Not watching"),
            Self::Paused => tr!("Paused"),
            Self::Fired => tr!("Fired"),
        }
    }
}

#[derive(Clone, Copy)]
enum Rule {
    Price {
        index: usize,
        coverage: Coverage,
        muted: bool,
    },
    Script(usize),
}

pub(crate) struct List {
    prices: Arc<[PriceAlert]>,
    scripts: Vec<ScriptAlertRow>,
    groups: [Vec<Rule>; Filter::ALL.len()],
    counts: [usize; 4],
    as_of: i64,
    locale: i18n::Locale,
}

impl List {
    pub(crate) fn current(&self, prices: &Arc<[PriceAlert]>, now: i64) -> bool {
        Arc::ptr_eq(&self.prices, prices)
            && (0..1_000).contains(&now.saturating_sub(self.as_of))
            && self.locale == i18n::current()
    }

    pub(crate) fn new(
        prices: Arc<[PriceAlert]>,
        health: &AlertRuntimeHealth,
        muted: &HashSet<AlertId>,
        scripts: Vec<ScriptAlertRow>,
        now: i64,
    ) -> Self {
        let mut counts = [0; 4];
        let mut watched = |group: Group| {
            counts[group as usize] += 1;
            match group {
                Group::Live => Filter::Live,
                Group::InTurn => Filter::InTurn,
                Group::Waiting => Filter::Waiting,
                Group::Off => Filter::Off,
            }
        };
        let mut rows = Vec::with_capacity(prices.len() + scripts.len());
        for (index, alert) in prices.iter().enumerate() {
            let muted = muted.contains(&alert.id);
            let coverage = if muted {
                Coverage::Stopped
            } else {
                health.coverage(alert, now)
            };
            let filter = match alert.state {
                AlertState::Paused => Filter::Paused,
                AlertState::Triggered => Filter::Fired,
                _ => watched(monitor::price_group(coverage)),
            };
            rows.push((
                Rule::Price {
                    index,
                    coverage,
                    muted,
                },
                filter,
            ));
        }
        for (index, script) in scripts.iter().enumerate() {
            let filter = match script.state {
                PineAlertState::Paused => Filter::Paused,
                PineAlertState::Triggered => Filter::Fired,
                PineAlertState::Active => watched(monitor::script_group(script.tone)),
                _ => Filter::Off,
            };
            rows.push((Rule::Script(index), filter));
        }
        rows.sort_by_key(|(row, _)| {
            std::cmp::Reverse(match *row {
                Rule::Price { index, .. } => prices[index].updated_at_ms,
                Rule::Script(index) => scripts[index].created_at_ms,
            })
        });
        let mut groups = std::array::from_fn(|_| Vec::new());
        for (rule, filter) in rows {
            groups[Filter::All as usize].push(rule);
            groups[filter as usize].push(rule);
        }
        Self {
            prices,
            scripts,
            groups,
            counts,
            as_of: now,
            locale: i18n::current(),
        }
    }

    fn rows(&self, filter: Filter) -> &[Rule] {
        &self.groups[filter as usize]
    }
}

#[derive(Default)]
pub(crate) struct State {
    filter: Filter,
}

pub(crate) struct Input<'a> {
    pub list: Result<Option<&'a List>, &'a str>,
    pub unavailable: Option<&'a str>,
    pub candles: &'a [local_charts_market_core::Kline],
    pub now: i64,
}

pub(crate) fn show(
    ui: &mut Ui,
    state: &mut State,
    input: Input<'_>,
    mut quote: impl FnMut(&PriceAlert, bool) -> Option<Quote>,
) -> Option<Action> {
    let list = input.list.ok().flatten();
    let can_create = input.unavailable.is_none() && list.is_some();
    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
    let mut action = None;
    let count = list.map_or(0, |list| list.rows(Filter::All).len());
    let title = tr!("Alerts");
    let counted = format!("{title}  {count}");
    let title_width = |text| {
        kit::galley(
            ui,
            text,
            kit::size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x
    };
    // Leave the shared head room for its bell, padding and close control.
    let room = ui.available_width() - frame::controls_width(ui) - 42. - 25. * 4.;
    let search = tr!("Search asset or name");
    let mut labels: Vec<_> = Filter::ALL.iter().map(|f| f.label().to_owned()).collect();
    let picker = kit::fitted_picker_width(ui, 0., &labels);
    let compact = room < title_width(&counted) + picker;
    let filter_width = if count == 0 {
        0.
    } else if compact {
        25.
    } else {
        picker
    };
    let search_in_menu = count > 0 && room < title_width(title) + filter_width;
    let search_width = if search_in_menu { 0. } else { 25. };
    if search_in_menu {
        labels.push(search.to_owned());
    }
    let title = if count > 0 && room + 25. - search_width >= title_width(&counted) + filter_width {
        &counted
    } else {
        title
    };
    let closed = frame::head(
        ui,
        Icon::Bell,
        title,
        tr!("Close"),
        "",
        50. + search_width + filter_width,
        |ui| {
            let ink = theme::text_secondary();
            if icons::button(ui, Icon::Maximize, 25., ink, tr!("Manage alerts")).clicked() {
                action = Some(Action::Open(Destination::All));
            }
            let add = ui
                .add_enabled_ui(can_create, |ui| {
                    icons::button(ui, Icon::Plus, 25., ink, tr!("Create Alert"))
                })
                .inner;
            if let Some(why) = input.unavailable {
                add.clone().on_disabled_hover_text(why);
            }
            if add.clicked() {
                action = Some(Action::Create);
            }
            if !search_in_menu && icons::button(ui, Icon::Magnifier, 25., ink, search).clicked() {
                action = Some(Action::Open(Destination::Search));
            }
            if count > 0 {
                if compact {
                    let color = if state.filter == Filter::All {
                        ink
                    } else {
                        theme::text_primary()
                    };
                    let button = icons::button(ui, Icon::Filter, 25., color, state.filter.label());
                    kit::fitted_menu(ui, &button, egui::RectAlign::BOTTOM_END, &labels, |ui| {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, true])
                            .max_height((ui.ctx().content_rect().height() - 16.).max(32.))
                            .show(ui, |ui| {
                                for filter in Filter::ALL {
                                    if kit::menu_item_marked(
                                        ui,
                                        Icon::Check,
                                        filter.label(),
                                        filter == state.filter,
                                    ) {
                                        state.filter = filter;
                                        ui.close();
                                    }
                                }
                                if search_in_menu {
                                    kit::menu_separator(ui);
                                    if kit::menu_item(ui, Icon::Magnifier, search, true, false) {
                                        action = Some(Action::Open(Destination::Search));
                                        ui.close();
                                    }
                                }
                            });
                    });
                } else if let Some(next) =
                    kit::menu_picker(ui, picker, &labels, state.filter as usize, true)
                {
                    state.filter = Filter::ALL[next];
                }
            }
        },
    );
    if closed {
        return Some(Action::Close);
    }
    kit::panel_divider(ui);
    let area = ui.available_rect_before_wrap();
    let body = footer(ui, area, list.filter(|_| count > 0), &mut action);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body));
    child.set_clip_rect(body.intersect(ui.clip_rect()));
    if let Err(error) = input.list {
        child.colored_label(
            kit::Tone::Warning.text(),
            tr!("Alerts unavailable: {error}", error = error),
        );
    } else if let Some(list) = list {
        if list.rows(Filter::All).is_empty() {
            state.filter = Filter::All;
            empty::show(&mut child, input.candles, input.unavailable, &mut action);
        } else if let Some(selected) =
            rows::show(&mut child, list, state.filter, input.now, &mut quote)
        {
            action = Some(selected);
        }
    } else {
        kit::loading::message(&child, body, tr!("Loading…"));
    }
    action
}

fn footer(ui: &Ui, area: Rect, list: Option<&List>, action: &mut Option<Action>) -> Rect {
    let ink = theme::text_secondary();
    let label = tr!("History");
    let history = kit::galley(
        ui,
        label,
        kit::size::CALLOUT,
        kit::MEDIUM,
        ink,
        f32::INFINITY,
    );
    let end = area.right() - history.size().x - 35.;
    let summary = list.map(|list| {
        let color = if list.counts[Group::Off as usize] > 0 {
            kit::Tone::Warning.text()
        } else {
            ink
        };
        let [live, rotating, waiting, off] = list.counts;
        let summary = if waiting == 0 && off == 0 {
            tr!(
                "Live {live} · In turn {rotating}",
                live = live,
                rotating = rotating
            )
        } else {
            monitor::summary(list.counts)
        };
        kit::paragraph(
            ui,
            &summary,
            kit::size::SUBHEADLINE,
            kit::REGULAR,
            color,
            (end - area.left() - 40.).max(40.),
        )
    });
    let height = summary
        .as_ref()
        .map_or(35., |g| (g.size().y + 10.).max(35.));
    let rect = area.with_min_y((area.bottom() - height).max(area.top()));
    ui.painter()
        .hline(rect.x_range(), rect.top(), (1., theme::separator()));
    if let Some(g) = summary {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(rect.left() + 19., rect.center().y), vec2(14., 14.)),
            Icon::Waveform,
            ink,
        );
        ui.painter().galley(
            pos2(rect.left() + 33., rect.center().y - g.size().y * 0.5),
            g,
            ink,
        );
    }
    let link = rect.with_min_x(end);
    let response = crate::ui::accessibility::label(
        ui.interact(link, ui.scope_id().with("history"), Sense::click()),
        label,
    );
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(link.shrink(3.), 4., theme::selected_tint(true));
    }
    let at = pos2(end + 6., link.center().y - history.size().y / 2.);
    ui.painter().hline(
        at.x..=at.x + history.size().x,
        at.y + history.size().y,
        (1., ink),
    );
    ui.painter().galley(at, history, ink);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(link.right() - 16., link.center().y), vec2(12., 12.)),
        Icon::ChevronRight,
        ink,
    );
    if response.clicked() {
        *action = Some(Action::Open(Destination::History));
    }
    area.with_max_y(rect.top())
}
