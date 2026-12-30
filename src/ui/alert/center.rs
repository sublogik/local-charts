//! The Alerts window: price and Pine alerts by state, and their trigger history.
//! A pure view: it reads rules, history and runtime health and returns
//! `AlertCenterAction`s; the host owns the alert store, the editor sheet and the
//! "seen" bookkeeping (`UnseenAlerts`).

use super::alert_icon;
use crate::i18n::{tr, tr_n};
use crate::model::alert::AlertNotificationPermission;
use crate::model::alert::batch::{SelectedRule, SelectionChange};
use crate::model::alert::feed::day_sections;
use crate::model::alert::pine::PineAlertState;
use crate::model::alert::{
    AlertAsset, AlertCondition, AlertDeliveryState, AlertEventOrigin, AlertFrequency, AlertId,
    AlertRuntimeHealth, AlertServiceState, AlertState, AlertTriggerEvent, PriceAlert, PriceUnit,
};
use crate::model::webhook::WebhookDeliveryState;
use crate::store::pine::PineAlertHistoryEvent;
use crate::ui::alert::script_list::{self, ScriptAlertRow};
use crate::ui::icons::{self, Icon};
use crate::ui::kit::Tone;
use crate::ui::kit::time_text::{clock_time, relative_time};
use crate::ui::{accessibility, kit, theme};
use eframe::egui::{self, Color32, Id, Pos2, Rect, Sense, Stroke, Vec2};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum AlertTab {
    Active,
    Triggered,
    Paused,
    #[default]
    All,
    History,
    Scripts,
}

impl AlertTab {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Active,
        Self::Triggered,
        Self::Paused,
        Self::Scripts,
        Self::History,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Active => tr!("Active"),
            Self::Triggered => tr!("Triggered"),
            Self::Paused => tr!("Paused"),
            Self::All => tr!("All"),
            Self::History => tr!("History"),
            Self::Scripts => tr!("Scripts"),
        }
    }

    fn matches(self, alert: &PriceAlert) -> bool {
        match self {
            Self::Active => alert.state == AlertState::Active,
            Self::Triggered => alert.state == AlertState::Triggered,
            Self::Paused => alert.state == AlertState::Paused,
            Self::All => true,
            Self::History | Self::Scripts => false,
        }
    }

    fn matches_script(self, alert: &ScriptAlertRow) -> bool {
        match self {
            Self::Active => !alert.needs_review() && alert.state == PineAlertState::Active,
            Self::Triggered => alert.state == PineAlertState::Triggered,
            Self::Paused => alert.state == PineAlertState::Paused,
            Self::All | Self::Scripts => true,
            Self::History => false,
        }
    }
}

/// The market price an alert row compares against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QuoteSummary {
    pub price: f64,
    pub unit: PriceUnit,
    pub fresh: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AlertCenterAction {
    Test,
    #[cfg(windows)]
    KeepRunning(bool),
    Edit(AlertId),
    /// Pause an active alert, resume a paused one, re-enable a triggered one.
    Toggle(AlertId),
    /// Watch an alert on this Mac, or stop. A choice about this Mac only; it never syncs.
    SetEvaluateHere(AlertId, bool),
    Duplicate(AlertId),
    Selected(SelectionChange, Vec<SelectedRule>),
    ClearHistory,
    OpenNotificationSettings,
    CreateScript,
    EditScript(u64),
    ToggleScript(u64, Option<u64>),
    DuplicateScript(u64),
    UpdateScript(u64),
    OpenScriptChart(u64),
    DismissError,
}

pub struct AlertCenterInput<'a> {
    pub load_error: Option<&'a str>,
    pub alerts: &'a [PriceAlert],
    pub history: &'a [AlertTriggerEvent],
    pub script_history: &'a [PineAlertHistoryEvent],
    pub action_error: Option<&'a str>,
    pub health: &'a AlertRuntimeHealth,
    pub service_state: AlertServiceState,
    /// By asset key (`AlertAsset::key`).
    pub quote: &'a dyn Fn(&str) -> Option<QuoteSummary>,
    /// `(delivered, total)` webhook results for a trigger, if it posted to any.
    pub webhook_summary: &'a dyn Fn(u64) -> Option<(usize, usize)>,
    pub script_alerts: &'a [ScriptAlertRow],
    /// Alerts defined here but not watched on this Mac (they came from another Mac).
    pub muted: &'a std::collections::HashSet<AlertId>,
    /// iCloud Sync is on, so the per-Mac watch choice is offered.
    pub sync_enabled: bool,
    pub now_ms: i64,
    pub utc_offset_secs: i64,
}

/// The chart panel may navigate or start an edit, never perform a manager write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    All,
    Search,
    History,
    CreateScript,
    EditScript(u64),
}

#[derive(Default)]
pub struct AlertCenterState {
    destination: Option<Destination>,
    pub tab: AlertTab,
    pub search: String,
    pending_delete: Vec<SelectedRule>,
    confirming_clear: bool,
    cursor: Option<Id>,
    selection: kit::row_keys::Selection<Id>,
    scroll_to: Option<Id>,
    /// The logos of the cards scrolled out of view.
    hidden_logos: kit::scroll::HiddenPictures,
}

impl AlertCenterState {
    pub(crate) fn navigate(&mut self, target: Destination) {
        if self.pending_delete.is_empty() && !self.confirming_clear {
            self.destination = Some(target);
        }
    }

    pub(crate) fn cancel_navigation(&mut self) {
        self.destination = None;
    }

    fn clear_rows(&mut self) {
        self.cursor = None;
        self.selection.clear();
        self.scroll_to = None;
    }

    /// Resolve the keyboard against *this* tab's filtered order, including both
    /// alert engines. History rows can be selected but never delete a rule.
    fn row_keys(&mut self, ui: &egui::Ui, order: &[Id]) -> bool {
        self.scroll_to = None;
        if self.cursor.is_some_and(|id| !order.contains(&id)) {
            self.clear_rows();
        }
        self.selection.retain(order.iter());
        if order.is_empty()
            || self.confirming_clear
            || !self.pending_delete.is_empty()
            || !kit::focus::chords_reach(ui)
            || kit::focus::any_menu_open(ui.ctx())
            || kit::popover::is_open(ui.ctx())
            || ui.input(|i| i.pointer.any_pressed())
        {
            return false;
        }
        if let Some(intent) = kit::row_keys::Intent::take(ui, true, false) {
            self.selection.apply(intent, &mut self.cursor, order);
            self.scroll_to = self.cursor;
            return false;
        }
        self.tab != AlertTab::History
            && self.cursor.is_some()
            && ui.input_mut(|i| crate::ui::shortcut::DELETE_ALERTS.consume_once(i))
    }

    pub(super) fn select_card(&mut self, ui: &egui::Ui, response: &egui::Response) {
        let id = response.id;
        if response.clicked() {
            if ui.input(|i| i.modifiers.command) {
                self.selection.toggle(&mut self.cursor, id);
            } else {
                self.selection.clear();
                self.cursor = Some(id);
            }
        }
        if self.selection.contains(self.cursor.as_ref(), &id) {
            ui.painter().rect_filled(response.rect, 10., theme::ink(16));
        }
        if self.cursor == Some(id) {
            ui.painter().rect_stroke(
                response.rect,
                10.,
                Stroke::new(1., theme::ink(76)),
                egui::StrokeKind::Inside,
            );
        }
        if self.scroll_to == Some(id) {
            response.scroll_to_me(None);
        }
    }

    pub(super) fn confirm_script_delete(&mut self, row: &ScriptAlertRow) {
        self.pending_delete = vec![Row::Script(row).selected()];
    }
}

// MARK: Pure derivations

/// The search matches the symbol, the name and the provider's own id, ignoring case.
pub fn matches_search(asset: &AlertAsset, search: &str) -> bool {
    let needle = search.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    [
        asset.symbol.as_str(),
        asset.name.as_str(),
        asset.instrument.symbol.as_str(),
        asset.source().display_name(),
    ]
    .iter()
    .any(|field| field.to_lowercase().contains(&needle))
}

/// Rules of a tab matching the search, newest-edited first.
pub fn rules_for<'a>(alerts: &'a [PriceAlert], tab: AlertTab, search: &str) -> Vec<&'a PriceAlert> {
    let mut rules: Vec<&PriceAlert> = alerts
        .iter()
        .filter(|alert| tab.matches(alert) && matches_search(&alert.asset, search))
        .collect();
    rules.sort_by_key(|alert| std::cmp::Reverse(alert.updated_at_ms));
    rules
}

pub fn history_for<'a>(
    history: &'a [AlertTriggerEvent],
    search: &str,
) -> Vec<&'a AlertTriggerEvent> {
    history
        .iter()
        .filter(|event| matches_search(&event.asset, search))
        .collect()
}

pub fn tab_count(tab: AlertTab, input: &AlertCenterInput) -> usize {
    if tab == AlertTab::History {
        return input.history.len() + input.script_history.len();
    }
    input
        .alerts
        .iter()
        .filter(|alert| tab.matches(alert))
        .count()
        + input
            .script_alerts
            .iter()
            .filter(|alert| tab.matches_script(alert))
            .count()
}

fn summary(input: &AlertCenterInput) -> String {
    let active = tab_count(AlertTab::Active, input);
    let triggered = tab_count(AlertTab::Triggered, input);
    let paused = tab_count(AlertTab::Paused, input);
    let parts = [
        (active > 0).then(|| tr_n!(active, "{count} active", "{count} active")),
        (triggered > 0).then(|| tr_n!(triggered, "{count} triggered", "{count} triggered")),
        (paused > 0).then(|| tr!("{count} paused", count = paused)),
    ];
    let detail = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
    if !detail.is_empty() {
        return detail;
    }
    let count = tab_count(AlertTab::All, input);
    if count == 0 {
        tr!("No alerts yet").to_owned()
    } else {
        tr_n!(count, "{count} alert", "{count} alerts")
    }
}

/// The newest trigger of each rule, shown on a triggered card.
pub fn last_fired_by_rule(history: &[AlertTriggerEvent]) -> HashMap<AlertId, &AlertTriggerEvent> {
    let mut latest: HashMap<AlertId, &AlertTriggerEvent> = HashMap::new();
    for event in history {
        match latest.get(&event.alert_id) {
            Some(existing) if existing.timestamp_ms >= event.timestamp_ms => {}
            _ => {
                latest.insert(event.alert_id, event);
            }
        }
    }
    latest
}

/// `(text, tone, help)` for a rule's status badge.
pub fn status(alert: &PriceAlert, quote_is_fresh: bool) -> (&'static str, Tone, &'static str) {
    match alert.state {
        AlertState::Active if !alert.armed => (
            tr!("Re-arming"),
            Tone::Warning,
            tr!("Waiting for the price to move back across the level before it can fire again."),
        ),
        AlertState::Active if !quote_is_fresh => (
            tr!("Waiting for data"),
            Tone::Warning,
            tr!("Waiting for current market data."),
        ),
        AlertState::Active => (tr!("Active"), Tone::Good, tr!("Watching the market.")),
        AlertState::Paused => (
            tr!("Paused"),
            Tone::Neutral,
            tr!("Paused. It will not fire until resumed."),
        ),
        AlertState::Triggered => (
            tr!("Triggered"),
            Tone::Warning,
            tr!("Fired. Re-enable it to watch again."),
        ),
        AlertState::Unsupported => (
            tr!("Unsupported"),
            Tone::Bad,
            tr!("This rule type is not supported by this version."),
        ),
    }
}

/// [`status`], but an alert this Mac is not watching says so instead of claiming to be active.
pub fn status_here(
    alert: &PriceAlert,
    quote_is_fresh: bool,
    muted: bool,
) -> (&'static str, Tone, &'static str) {
    if muted && alert.state == AlertState::Active {
        return (
            tr!("Not watching here"),
            Tone::Neutral,
            tr!(
                "This alert came from another Mac and is switched off on this one, so it notifies from one Mac only. Choose Watch on This Mac to turn it on here too."
            ),
        );
    }
    status(alert, quote_is_fresh)
}

pub fn toggle_title(state: AlertState) -> &'static str {
    match state {
        AlertState::Active => tr!("Pause"),
        AlertState::Triggered => tr!("Re-enable"),
        _ => tr!("Resume"),
    }
}

/// The market price, when it is fresh and already in the alert's unit.
pub fn live_price(alert: &PriceAlert, quote: Option<QuoteSummary>) -> Option<f64> {
    quote
        .filter(|quote| quote.fresh && quote.unit == alert.unit)
        .map(|quote| quote.price)
}

/// "0.8% away" for a live rule, "Fired 3 hr. ago" once it has.
pub fn secondary_text(
    alert: &PriceAlert,
    last_fired: Option<&AlertTriggerEvent>,
    live: Option<f64>,
    now_ms: i64,
) -> Option<String> {
    if alert.state == AlertState::Triggered
        && let Some(event) = last_fired
    {
        return Some(tr!(
            "Fired {time}",
            time = relative_time(now_ms, event.timestamp_ms)
        ));
    }
    if alert.state != AlertState::Active {
        return None;
    }
    let (price, target) = (live?, alert.condition.target()?);
    // A percentage of zero is nowhere.
    if price == 0.0 {
        return None;
    }
    let away = (target - price).abs() / price.abs() * 100.0;
    Some(if away < 10.0 {
        tr!("{away}% away", away = format!("{away:.1}"))
    } else {
        tr!("{away}% away", away = format!("{away:.0}"))
    })
}

/// What an alert waits for as `(glyph, label, bullish)`: "Crosses above", "Falls 5%".
pub fn condition_chip(condition: &AlertCondition) -> (&'static str, String, Option<bool>) {
    let percent = |value: f64| {
        let text = format!("{value:.2}");
        format!("{}%", text.trim_end_matches('0').trim_end_matches('.'))
    };
    match condition {
        AlertCondition::CrossesAbove { .. } => ("↗", tr!("Crosses above").to_owned(), Some(true)),
        AlertCondition::CrossesBelow { .. } => ("↘", tr!("Crosses below").to_owned(), Some(false)),
        AlertCondition::Crosses { .. } => ("↕", tr!("Crosses a level").to_owned(), None),
        AlertCondition::RisesBy { percent: p, .. } => (
            "↑",
            tr!("Rises {percent}", percent = percent(*p)),
            Some(true),
        ),
        AlertCondition::FallsBy { percent: p, .. } => (
            "↓",
            tr!("Falls {percent}", percent = percent(*p)),
            Some(false),
        ),
        AlertCondition::Unsupported { .. } => ("?", tr!("Unsupported").to_owned(), None),
    }
}

/// A trigger record carries no condition, so a deleted rule's direction is read off the prices.
pub fn crossed_chip(observed: f64, target: f64) -> (&'static str, String, Option<bool>) {
    if observed >= target {
        ("↗", tr!("Crossed above").to_owned(), Some(true))
    } else {
        ("↘", tr!("Crossed below").to_owned(), Some(false))
    }
}

/// The sentence under the history list.
pub fn history_note(count: usize) -> String {
    if count == 0 {
        tr!("Every time an alert fires it is logged here.").to_owned()
    } else {
        tr_n!(
            count,
            "{count} trigger logged. Clearing history keeps your alerts.",
            "{count} triggers logged. Clearing history keeps your alerts."
        )
    }
}

pub fn runtime_badge(
    owner: crate::model::alert::AlertRuntimeOwner,
    service_state: AlertServiceState,
) -> (&'static str, Tone, &'static str) {
    if cfg!(any(windows, target_os = "macos")) && service_state == AlertServiceState::Enabled {
        let label = if owner == crate::model::alert::AlertRuntimeOwner::Agent {
            tr!("Background agent active")
        } else {
            tr!("Background monitoring available")
        };
        (
            label,
            Tone::Good,
            tr!("Alerts keep being checked when Local Charts is closed."),
        )
    } else {
        (
            tr!("Alerts run while the app is open"),
            Tone::Warning,
            tr!("Alerts are only checked while Local Charts is open."),
        )
    }
}

pub fn empty_message(
    tab: AlertTab,
    searching: bool,
    any_in_tab: bool,
) -> (&'static str, &'static str) {
    if searching && any_in_tab {
        return (
            tr!("No Results"),
            tr!("Check the spelling or try a new search."),
        );
    }
    match tab {
        AlertTab::Active => (
            tr!("No Active Alerts"),
            tr!("Click the bell on a chart to alert on a price."),
        ),
        AlertTab::Triggered => (
            tr!("Nothing Triggered"),
            tr!("An alert that fires once waits here until you re-enable it."),
        ),
        AlertTab::Paused => (
            tr!("Nothing Paused"),
            tr!("Paused alerts wait here until you resume them."),
        ),
        AlertTab::All => (
            tr!("No Alerts"),
            tr!("Click the bell on a chart to alert on a price."),
        ),
        AlertTab::History => (
            tr!("No Trigger History"),
            tr!("Every time an alert fires it is logged here."),
        ),
        AlertTab::Scripts => (
            tr!("No Script Alerts"),
            tr!("Alerts raised by your Pine scripts appear here."),
        ),
    }
}

// MARK: View

pub(in crate::ui) const GUTTER: f32 = 20.0;
const CARD_HEIGHT: f32 = 58.0;
const ICON: f32 = 34.0;
const SEARCH_ID: &str = "alert-center-search";

impl AlertTab {
    fn icon(self) -> Icon {
        match self {
            Self::Active => Icon::BellBadge,
            Self::Triggered => Icon::CheckCircle,
            Self::Paused => Icon::PauseCircle,
            Self::All => Icon::List,
            Self::History => Icon::ClockArrow,
            Self::Scripts => Icon::AngleBrackets,
        }
    }

    fn empty_icon(self) -> Icon {
        match self {
            Self::Active => Icon::BellSlash,
            Self::Triggered => Icon::CheckCircle,
            Self::Paused => Icon::PauseCircle,
            Self::All => Icon::Bell,
            Self::History => Icon::ClockArrow,
            Self::Scripts => Icon::AngleBrackets,
        }
    }
}

pub fn show(
    ui: &mut egui::Ui,
    state: &mut AlertCenterState,
    input: &AlertCenterInput,
) -> Vec<AlertCenterAction> {
    let mut actions = Vec::new();
    let full = ui.max_rect();
    ui.ctx()
        .layer_painter(egui::LayerId::background())
        .rect_filled(ui.ctx().content_rect(), 0.0, kit::window());
    ui.spacing_mut().item_spacing = Vec2::ZERO;

    if let Some(error) = input.load_error {
        ui.add_space(24.0);
        padded(ui, |ui| {
            ui.colored_label(
                theme::ORANGE,
                tr!("Alerts unavailable: {error}", error = error),
            );
        });
        return actions;
    }

    if let Some(target) = state.destination.take() {
        state.clear_rows();
        state.search.clear();
        state.tab = AlertTab::All;
        match target {
            Destination::All => {}
            Destination::History => state.tab = AlertTab::History,
            Destination::Search => ui.memory_mut(|m| m.request_focus(Id::unique(SEARCH_ID))),
            Destination::CreateScript => actions.push(AlertCenterAction::CreateScript),
            Destination::EditScript(id) => actions.push(AlertCenterAction::EditScript(id)),
        }
    }
    let tab = state.tab;
    let query = state.search.clone();
    header(ui, state, input, &mut actions);
    if state.tab != tab || state.search != query {
        state.clear_rows();
    }
    ui.painter().hline(
        full.x_range(),
        ui.cursor().top(),
        Stroke::new(1.0, theme::separator()),
    );
    ui.add_space(1.0);

    if let Some(error) = input.action_error {
        ui.add_space(12.0);
        padded(ui, |ui| {
            if kit::notice_card(
                ui,
                Icon::Triangle,
                kit::ORANGE,
                tr!("Alert action failed"),
                Some(error),
                Some(tr!("Dismiss")),
            ) {
                actions.push(AlertCenterAction::DismissError);
            }
        });
    }

    match state.tab {
        AlertTab::History => history_view(ui, state, input),
        tab => rules_view(ui, state, input, tab, &mut actions),
    }

    delete_dialog(ui.ctx(), state, &mut actions);
    clear_dialog(ui.ctx(), state, &mut actions);
    actions
}

/// Lays `content` out inside the window's side gutters.
pub(in crate::ui) fn padded<R>(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(GUTTER as i8, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            content(ui)
        })
        .inner
}

fn header(
    ui: &mut egui::Ui,
    state: &mut AlertCenterState,
    input: &AlertCenterInput,
    actions: &mut Vec<AlertCenterAction>,
) {
    ui.add_space(18.0);
    padded(ui, |ui| {
        let (row, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), crate::ui::alert::art::SIZE.y),
            Sense::hover(),
        );
        let art = Rect::from_min_size(row.min, crate::ui::alert::art::SIZE);
        crate::ui::alert::art::paint(ui, art, state.tab);

        let create = tr!("Create Script Alert");
        let button_width = kit::push_button_width(ui, Some(Icon::BellPlus), create);
        let controls_y = row.center().y - 12.0;
        let button_rect = Rect::from_min_size(
            Pos2::new(row.right() - button_width, controls_y - 12.0),
            Vec2::new(button_width, 24.0),
        );
        let mut button = ui.new_child(egui::UiBuilder::new().max_rect(button_rect));
        if kit::push_button(&mut button, Some(Icon::BellPlus), create, true).clicked() {
            actions.push(AlertCenterAction::CreateScript);
        }

        let search_width = (row.width() * 0.26).min(260.0);
        let search = Rect::from_min_size(
            Pos2::new(button_rect.left() - 10.0 - search_width, controls_y - 13.0),
            Vec2::new(search_width, 26.0),
        );
        let mut field = ui.new_child(egui::UiBuilder::new().max_rect(search));
        kit::search_field(
            &mut field,
            Id::unique(SEARCH_ID),
            &mut state.search,
            tr!("Search asset or name"),
            search_width,
        );
        let (badge_text, tone, help) = runtime_badge(input.health.owner, input.service_state);
        let runtime =
            kit::paint_status_badge(ui, row.right(), row.center().y + 17.0, badge_text, tone);
        let _ = ui
            .interact(runtime, Id::unique("alert-runtime-badge"), Sense::hover())
            .on_hover_text(help);

        let left = art.right() + 16.0;
        let width = (search.left() - 12.0 - left).max(0.0);
        let title = kit::galley(
            ui,
            tr!("Alerts"),
            kit::size::TITLE2 + 1.0,
            kit::SEMIBOLD,
            theme::text_primary(),
            width,
        );
        let detail = kit::galley(
            ui,
            &summary(input),
            kit::size::SUBHEADLINE + 1.0,
            kit::REGULAR,
            theme::text_secondary(),
            width,
        );
        let top = row.center().y - (title.size().y + 2.0 + detail.size().y) / 2.0;
        let painter = ui.painter();
        painter.galley(Pos2::new(left, top), title.clone(), theme::text_primary());
        painter.galley(
            Pos2::new(left, top + title.size().y + 2.0),
            detail,
            theme::text_secondary(),
        );

        ui.add_space(14.0);
        super::monitor::line(ui, input, actions);
        ui.add_space(10.);
        let items: Vec<kit::TabItem<AlertTab>> = AlertTab::ALL
            .into_iter()
            .map(|tab| kit::TabItem {
                value: tab,
                title: tab.title(),
                icon: tab.icon(),
                count: tab_count(tab, input),
            })
            .collect();
        kit::tab_bar(ui, Id::unique("alert-center-tabs"), &items, &mut state.tab);
    });
    ui.add_space(14.0);

    if input.health.notification_permission == AlertNotificationPermission::Denied {
        padded(ui, |ui| {
            if kit::notice_card(
                ui,
                Icon::BellSlash,
                kit::ORANGE,
                tr!("Notifications are turned off"),
                Some(crate::platform::desktop_notifications_denied()),
                Some(tr!("Open Settings")),
            ) {
                actions.push(AlertCenterAction::OpenNotificationSettings);
            }
        });
        ui.add_space(14.0);
    }
}

/// The empty or no-results page of a list, centred in what is left of the window.
fn empty_page(ui: &mut egui::Ui, tab: AlertTab, search: &str, any_in_tab: bool, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let query = search.trim();
    if !query.is_empty() && any_in_tab {
        kit::empty_state(
            ui,
            rect,
            Icon::Magnifier,
            &tr!("No Results for “{query}”", query = query),
            tr!("Check the spelling or try a new search."),
        );
    } else {
        let (title, detail) = empty_message(tab, false, any_in_tab);
        kit::empty_state(ui, rect, tab.empty_icon(), title, detail);
    }
}

/// The scrolling stack every tab lays its cards in: even gutters and spaced cards.
pub(in crate::ui) fn card_scroll(
    ui: &mut egui::Ui,
    height: f32,
    content: impl FnOnce(&mut egui::Ui),
) {
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .max_height(height)
        .show(ui, |ui| {
            padded(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.add_space(8.0);
                content(ui);
                ui.add_space(16.0);
            });
        });
}

/// A day's heading in a history list ("Today", "Monday, 29 September") with how many fired.
pub(in crate::ui) fn day_header(ui: &mut egui::Ui, title: &str, count: usize) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
    let y = rect.bottom() - 11.0;
    let title = kit::galley(
        ui,
        title,
        kit::size::SUBHEADLINE + 1.0,
        kit::SEMIBOLD,
        theme::text_secondary(),
        rect.width() - 50.0,
    );
    let right = rect.left() + title.size().x;
    ui.painter().galley(
        Pos2::new(rect.left(), y - title.size().y / 2.0),
        title,
        theme::text_secondary(),
    );
    kit::paint_count(
        ui,
        right + 6.0,
        y,
        count,
        theme::text_secondary(),
        theme::quaternary(1.0),
    );
}

fn card_size(ui: &egui::Ui) -> Vec2 {
    Vec2::new(ui.available_width(), CARD_HEIGHT)
}

/// Where the next [`card`] goes when that is out of view. Such a card takes its room and no more,
/// so that a frame costs what it shows and not what was ever logged.
fn hidden_card(ui: &egui::Ui) -> Option<Rect> {
    let rect = Rect::from_min_size(ui.next_widget_position(), card_size(ui));
    (!ui.is_rect_visible(rect)).then_some(rect)
}

/// The card chrome shared by every alerts row; returns the card and its response.
pub(in crate::ui) fn card(ui: &mut egui::Ui, id: Id) -> (Rect, egui::Response) {
    let (rect, _) = ui.allocate_exact_size(card_size(ui), Sense::hover());
    let response = ui.interact(rect, id, Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    ui.painter()
        .rect_filled(rect, 10.0, kit::primary(if hovered { 0.07 } else { 0.035 }));
    ui.painter().rect_stroke(
        rect,
        10.0,
        Stroke::new(1.0, kit::hairline()),
        egui::StrokeKind::Inside,
    );
    (rect, response)
}

/// The icon slot at the left of a card, leaving room for the source badge.
pub(in crate::ui) fn icon_rect(card: Rect) -> Rect {
    Rect::from_min_size(
        Pos2::new(card.left() + 14.0, card.center().y - ICON / 2.0 - 1.5),
        Vec2::splat(ICON),
    )
}

/// The headline and caption of a card, from `left` up to `right`; `extras` paints after the
/// headline (frequency and webhook marks, the delayed capsule) and returns how wide it was.
pub(in crate::ui) fn identity(
    ui: &egui::Ui,
    card: Rect,
    left: f32,
    right: f32,
    headline: &str,
    caption: &str,
    extras: impl FnOnce(&egui::Ui, Pos2, f32) -> f32,
) {
    let width = (right - left).max(40.0);
    let title = kit::galley(
        ui,
        headline,
        kit::size::HEADLINE,
        kit::BOLD,
        theme::text_primary(),
        width - 60.0,
    );
    let detail = kit::galley(
        ui,
        caption,
        kit::size::CAPTION + 0.5,
        kit::REGULAR,
        theme::text_secondary(),
        width,
    );
    let top = card.center().y - (title.size().y + 2.0 + detail.size().y) / 2.0;
    let title_size = title.size();
    ui.painter()
        .galley(Pos2::new(left, top), title, theme::text_primary());
    extras(
        ui,
        Pos2::new(left + title_size.x + 6.0, top + title_size.y / 2.0),
        width - title_size.x - 6.0,
    );
    ui.painter().galley(
        Pos2::new(left, top + title_size.y + 2.0),
        detail,
        theme::text_secondary(),
    );
}

/// A small secondary glyph after a card's headline, with a tooltip.
fn mark(ui: &egui::Ui, at: Pos2, icon: Icon, id: Id, tip: &str) -> f32 {
    let rect = Rect::from_min_size(Pos2::new(at.x, at.y - 5.5), Vec2::splat(11.0));
    icons::paint(ui.painter(), rect, icon, theme::text_secondary());
    let _ = ui
        .interact(rect.expand(3.0), id, Sense::hover())
        .on_hover_text(tip);
    11.0 + 6.0
}

/// The "D" of a market published late, among a row's marks: the alert fires that much after the
/// price traded.
fn late_mark(ui: &egui::Ui, at: Pos2, delay: std::time::Duration, alert: AlertId) -> f32 {
    let rect = kit::paint_delay_badge(ui, ui.painter(), at.x, at.y);
    let _ = ui
        .interact(rect, Id::unique(("alert-delay", alert)), Sense::hover())
        .on_hover_text(crate::model::labels::data_delay(delay));
    rect.width() + 6.0
}

/// A two-line, right-aligned column: a semibold value over a caption.
pub(in crate::ui) fn value_column(
    ui: &egui::Ui,
    right: f32,
    center_y: f32,
    value: &str,
    caption: Option<&str>,
    weight: f32,
) {
    let value = kit::digits(
        ui,
        value,
        kit::size::BODY,
        weight,
        theme::text_primary(),
        132.0,
    );
    let caption = caption.map(|caption| {
        kit::galley(
            ui,
            caption,
            kit::size::CAPTION + 0.5,
            kit::REGULAR,
            theme::text_secondary(),
            132.0,
        )
    });
    let total = value.size().y + caption.as_ref().map_or(0.0, |c| 2.0 + c.size().y);
    let top = center_y - total / 2.0;
    let value_height = value.size().y;
    ui.painter().galley(
        Pos2::new(right - value.size().x, top),
        value,
        theme::text_primary(),
    );
    if let Some(caption) = caption {
        ui.painter().galley(
            Pos2::new(right - caption.size().x, top + value_height + 2.0),
            caption,
            theme::text_secondary(),
        );
    }
}

/// The always-visible "More actions" button at the right of a card; its menu is `items`, as wide
/// as the longest of `labels` (every row `items` can show) needs.
pub(in crate::ui) fn more_button(
    ui: &mut egui::Ui,
    rect: Rect,
    id: Id,
    labels: &[&str],
    items: impl FnOnce(&mut egui::Ui),
) {
    let response = kit::hover_button(
        ui,
        rect,
        id,
        Icon::Ellipsis,
        tr!("More actions"),
        true,
        true,
    );
    kit::fitted_menu(ui, &response, egui::RectAlign::BOTTOM_END, labels, items);
}

fn condition_chip_parts(chip: &(&'static str, String, Option<bool>)) -> (Icon, Color32) {
    let icon = match chip.0 {
        "↗" => Icon::ArrowUpRight,
        "↘" => Icon::ArrowDownRight,
        "↑" => Icon::ArrowUp,
        "↓" => Icon::ArrowDown,
        "↕" => Icon::ArrowUpDown,
        _ => Icon::CircleDashed,
    };
    let tint = match chip.2 {
        Some(true) => kit::GREEN,
        Some(false) => kit::RED,
        None => theme::text_secondary(),
    };
    (icon, tint)
}

/// Only explicit actions capture whole rule definitions. Keeping the selection
/// visible on a busy chart should not clone every selected price alert per frame.
#[derive(Clone, Copy)]
enum Row<'a> {
    Price(&'a PriceAlert),
    Script(&'a ScriptAlertRow),
}

impl Row<'_> {
    fn selected(self) -> SelectedRule {
        match self {
            Self::Price(rule) => SelectedRule::Price(Box::new(rule.clone())),
            Self::Script(rule) => SelectedRule::Script {
                id: rule.id,
                revision: rule.revision,
                state: rule.state,
                name: rule.name.clone(),
            },
        }
    }

    fn allows(self, change: SelectionChange, now: i64) -> bool {
        match self {
            Self::Price(rule) => change.price(rule.state),
            Self::Script(rule) => change.script(rule.state, rule.revision, rule.expires_at_ms, now),
        }
    }
}

fn selection_bar(ui: &mut egui::Ui, rows: &[Row<'_>], now: i64) -> Option<SelectionChange> {
    let mut action = None;
    ui.add_space(8.);
    padded(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            ui.label(kit::text(
                tr!("{count} selected", count = rows.len()),
                kit::size::CALLOUT,
                kit::MEDIUM,
                theme::text_secondary(),
            ));
            for (label, change) in [
                (tr!("Pause"), SelectionChange::Pause),
                (tr!("Resume"), SelectionChange::Resume),
                (tr!("Delete…"), SelectionChange::Delete),
            ] {
                let count = rows.iter().filter(|row| row.allows(change, now)).count();
                let title = format!("{label} ({count})");
                if kit::sheet_button(ui, &title, false, count != 0).clicked() {
                    action = Some(change);
                }
            }
        });
    });
    ui.add_space(4.);
    action
}

fn rules_view(
    ui: &mut egui::Ui,
    state: &mut AlertCenterState,
    input: &AlertCenterInput,
    tab: AlertTab,
    actions: &mut Vec<AlertCenterAction>,
) {
    let prices = rules_for(input.alerts, tab, &state.search)
        .into_iter()
        .map(Row::Price);
    let scripts = input
        .script_alerts
        .iter()
        .filter(|row| tab.matches_script(row) && row.matches_search(&state.search))
        .map(Row::Script);
    let mut rows: Vec<_> = prices.chain(scripts).collect();
    let height = ui.available_height();
    if rows.is_empty() {
        state.clear_rows();
        empty_page(ui, tab, &state.search, tab_count(tab, input) > 0, height);
        return;
    }

    rows.sort_by_key(|row| {
        std::cmp::Reverse(match row {
            Row::Price(alert) => alert.updated_at_ms,
            Row::Script(alert) => alert.created_at_ms,
        })
    });
    let order: Vec<_> = rows
        .iter()
        .map(|row| match row {
            Row::Price(row) => Id::unique(("alert-card", row.id)),
            Row::Script(row) => Id::unique(("script-alert-card", row.id)),
        })
        .collect();
    let delete = state.row_keys(ui, &order);
    if delete || state.selection.multiple() {
        let selected: Vec<_> = rows
            .iter()
            .copied()
            .zip(&order)
            .filter_map(|(row, id)| {
                state
                    .selection
                    .contains(state.cursor.as_ref(), id)
                    .then_some(row)
            })
            .collect();
        let change = if delete {
            Some(SelectionChange::Delete)
        } else {
            selection_bar(ui, &selected, input.now_ms)
        };
        if let Some(change) = change {
            let targets: Vec<_> = selected
                .into_iter()
                .filter(|row| row.allows(change, input.now_ms))
                .map(Row::selected)
                .collect();
            if change == SelectionChange::Delete {
                state.pending_delete = targets;
            } else if !targets.is_empty() {
                actions.push(AlertCenterAction::Selected(change, targets));
                state.clear_rows();
            }
        }
    }
    let height = ui.available_height();
    let fired = last_fired_by_rule(input.history);
    let mut script_fired = HashMap::new();
    for event in input.script_history {
        let time = script_fired
            .entry(event.alert_id)
            .or_insert(event.timestamp_ms);
        *time = (*time).max(event.timestamp_ms);
    }
    card_scroll(ui, height, |ui| {
        let every_card = state.scroll_to.is_some() || kit::scroll::needs_hidden_rows(ui);
        let asks_hidden_logos = state.hidden_logos.due(ui);
        let last = rows.len().saturating_sub(1);
        for (index, row) in rows.into_iter().enumerate() {
            let hidden = hidden_card(ui);
            if let (Some(card), Row::Price(alert)) = (hidden, row)
                && asks_hidden_logos
            {
                alert_icon(ui, icon_rect(card), &alert.asset);
            }
            // Shift+Tab leads from the start of the window back to its last widget.
            if hidden.is_some() && !every_card && index != last {
                // The card and what lies on it take an id each.
                ui.allocate_space(card_size(ui));
                ui.skip_ahead_auto_ids(1);
                continue;
            }
            match row {
                Row::Price(alert) => rule_row(
                    ui,
                    state,
                    input,
                    alert,
                    fired.get(&alert.id).copied(),
                    actions,
                ),
                Row::Script(alert) => script_list::card(
                    ui,
                    state,
                    alert,
                    script_fired.get(&alert.id).copied(),
                    input.now_ms,
                    actions,
                ),
            }
        }
    });
}

fn rule_menu(
    ui: &mut egui::Ui,
    state: &mut AlertCenterState,
    alert: &PriceAlert,
    watch: Option<bool>,
    actions: &mut Vec<AlertCenterAction>,
) {
    let toggle_icon = if alert.state == AlertState::Active {
        Icon::PauseFill
    } else {
        Icon::PlayFill
    };
    if kit::menu_item(ui, Icon::Pencil, tr!("Edit…"), true, false) {
        actions.push(AlertCenterAction::Edit(alert.id));
        ui.close();
    }
    if kit::menu_item(
        ui,
        toggle_icon,
        toggle_title(alert.state),
        alert.state != AlertState::Unsupported,
        false,
    ) {
        actions.push(AlertCenterAction::Toggle(alert.id));
        ui.close();
    }
    // `watch` is `Some(currently watched here)` while iCloud Sync is on.
    if let Some(watched) = watch {
        let (icon, title) = if watched {
            (Icon::EyeSlash, tr!("Stop Watching on This Mac"))
        } else {
            (Icon::Eye, tr!("Watch on This Mac"))
        };
        if kit::menu_item(
            ui,
            icon,
            title,
            alert.state != AlertState::Unsupported,
            false,
        ) {
            actions.push(AlertCenterAction::SetEvaluateHere(alert.id, !watched));
            ui.close();
        }
    }
    if kit::menu_item(ui, Icon::Duplicate, tr!("Duplicate"), true, false) {
        actions.push(AlertCenterAction::Duplicate(alert.id));
        ui.close();
    }
    kit::menu_separator(ui);
    if kit::menu_item(ui, Icon::Trash, tr!("Delete…"), true, true) {
        state.pending_delete = vec![Row::Price(alert).selected()];
        ui.close();
    }
}

fn rule_row(
    ui: &mut egui::Ui,
    state: &mut AlertCenterState,
    input: &AlertCenterInput,
    alert: &PriceAlert,
    last_fired: Option<&AlertTriggerEvent>,
    actions: &mut Vec<AlertCenterAction>,
) {
    let (rect, response) = card(ui, Id::unique(("alert-card", alert.id)));
    state.select_card(ui, &response);
    let hovered = ui.rect_contains_pointer(rect);
    let quote = (input.quote)(&alert.asset.key());
    let group = alert.watch.list.is_some();
    let volume = alert.watch.measure == crate::model::alert::watch::Measure::Volume;
    let live = if group || volume {
        None
    } else {
        live_price(alert, quote)
    };
    let muted = input.muted.contains(&alert.id);
    let (status_text, tone, status_help) = if alert.state == AlertState::Active && !muted {
        super::monitor::status(input.health.coverage(alert, input.now_ms))
    } else {
        status_here(alert, quote.is_some_and(|q| q.fresh), muted)
    };
    let center_y = rect.center().y;

    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    if alert.state == AlertState::Paused {
        row.multiply_opacity(0.7);
    }
    let ui = &mut row;

    let icon = icon_rect(rect);
    if group {
        icons::paint(ui.painter(), icon, Icon::Watchlist, theme::text_secondary());
    } else {
        alert_icon(ui, icon, &alert.asset);
        kit::source_badge(ui, icon, alert.asset.source());
    }

    // Right to left: actions, status, target, condition.
    let mut right = rect.right() - 14.0;
    let more = Rect::from_min_size(Pos2::new(right - 26.0, center_y - 13.0), Vec2::splat(26.0));
    let watch = input.sync_enabled.then(|| !input.muted.contains(&alert.id));
    let watch_label = match watch {
        Some(true) => tr!("Stop Watching on This Mac"),
        Some(false) => tr!("Watch on This Mac"),
        None => tr!("Edit\u{2026}"),
    };
    let labels = [
        tr!("Edit\u{2026}"),
        toggle_title(alert.state),
        watch_label,
        tr!("Duplicate"),
        tr!("Delete\u{2026}"),
    ];
    more_button(
        ui,
        more,
        Id::unique(("alert-more", alert.id)),
        &labels,
        |ui| {
            rule_menu(ui, state, alert, watch, actions);
        },
    );
    let toggle = more.translate(Vec2::new(-28.0, 0.0));
    let toggle_icon = if alert.state == AlertState::Active {
        Icon::PauseFill
    } else {
        Icon::PlayFill
    };
    if kit::hover_button(
        ui,
        toggle,
        Id::unique(("alert-toggle", alert.id)),
        toggle_icon,
        toggle_title(alert.state),
        hovered,
        alert.state != AlertState::Unsupported,
    )
    .clicked()
    {
        actions.push(AlertCenterAction::Toggle(alert.id));
    }
    let edit = toggle.translate(Vec2::new(-28.0, 0.0));
    if kit::hover_button(
        ui,
        edit,
        Id::unique(("alert-edit", alert.id)),
        Icon::Pencil,
        tr!("Edit"),
        hovered,
        true,
    )
    .clicked()
    {
        actions.push(AlertCenterAction::Edit(alert.id));
    }
    right = edit.left() - 12.0;

    let badge = kit::paint_status_badge(ui, right, center_y, status_text, tone);
    let _ = ui
        .interact(
            badge,
            Id::unique(("alert-status", alert.id)),
            Sense::hover(),
        )
        .on_hover_text(status_help);
    right -= 136.0 + 12.0;

    let target = if group
        && matches!(
            alert.condition,
            AlertCondition::RisesBy { .. } | AlertCondition::FallsBy { .. }
        ) {
        tr_n!(alert.members.len(), "{count} market", "{count} markets")
    } else {
        alert.level_at(input.now_ms).map_or_else(
            || "—".to_owned(),
            |target| {
                if volume || group {
                    target.to_string()
                } else {
                    alert.format_price(target)
                }
            },
        )
    };
    let secondary = secondary_text(alert, last_fired, live, input.now_ms);
    value_column(
        ui,
        right,
        center_y,
        &target,
        secondary.as_deref(),
        kit::SEMIBOLD,
    );
    if let Some(price) = live {
        let column = Rect::from_min_max(
            Pos2::new(right - 132.0, rect.top()),
            Pos2::new(right, rect.bottom()),
        );
        let _ = ui
            .interact(
                column,
                Id::unique(("alert-target", alert.id)),
                Sense::hover(),
            )
            .on_hover_text(tr!("Now {price}", price = alert.format_price(price)));
    }
    right -= 132.0 + 12.0;

    let mut chip = condition_chip(&alert.condition);
    use crate::model::alert::watch::Measure;
    if let Some(label) = match alert.watch.measure {
        Measure::Volume => Some(tr!("Volume")),
        Measure::Trend(_) => Some(tr!("Trend line")),
        Measure::Channel(_) => Some(tr!("Channel")),
        Measure::Fibonacci { .. } => Some(tr!("Fibonacci level")),
        Measure::Price => None,
    } {
        chip.1 = label.to_owned();
    }
    let (chip_icon, tint) = condition_chip_parts(&chip);
    let chip_rect = kit::paint_chip(ui, right, center_y, chip_icon, &chip.1, tint);

    let title = if group {
        if alert.list_name.is_empty() {
            tr!("Watchlist")
        } else {
            &alert.list_name
        }
    } else {
        &alert.asset.symbol
    };
    let caption = if group && alert.note.is_empty() {
        tr_n!(alert.members.len(), "{count} market", "{count} markets")
    } else if alert.note.is_empty() {
        format!(
            "{} · {}",
            alert.asset.name,
            alert
                .asset
                .source()
                .name_beside(&alert.asset.instrument.symbol)
        )
    } else {
        alert.note.clone()
    };
    let id = alert.id;
    identity(
        ui,
        rect,
        icon.right() + 3.0 + 12.0,
        chip_rect.left() - 8.0,
        title,
        &caption,
        |ui, at, _| {
            let (frequency, tip) = if alert.frequency == AlertFrequency::Once {
                (Icon::OneCircle, tr!("Triggers once"))
            } else {
                (Icon::Repeat, tr!("Triggers every time"))
            };
            let mut width = mark(ui, at, frequency, Id::unique(("alert-frequency", id)), tip);
            if let Some(delay) = alert.asset.data_delay() {
                width += late_mark(ui, at + Vec2::new(width, 0.0), delay, id);
            }
            if !alert.webhook_endpoint_ids.is_empty() {
                let count = alert.webhook_endpoint_ids.len();
                width += mark(
                    ui,
                    at + Vec2::new(width, 0.0),
                    Icon::Webhook,
                    Id::unique(("alert-webhooks", id)),
                    &tr_n!(
                        count,
                        "Posts to {count} webhook",
                        "Posts to {count} webhooks"
                    ),
                );
            }
            width
        },
    );

    if response.double_clicked() && !ui.input(|i| i.modifiers.command) {
        actions.push(AlertCenterAction::Edit(alert.id));
    }
    let spoken = tr!(
        "{symbol} alert: {condition} {target}, {status}",
        symbol = title,
        condition = chip.1,
        target = target,
        status = status_text
    );
    let response = accessibility::label(response, spoken);
    let rows = labels.map(|label| (label, None));
    kit::fitted_context_menu(ui, &response, &rows, |ui| {
        rule_menu(ui, state, alert, watch, actions);
    });
}

fn history_view(ui: &mut egui::Ui, state: &mut AlertCenterState, input: &AlertCenterInput) {
    enum Event<'a> {
        Price(&'a AlertTriggerEvent),
        Script(&'a PineAlertHistoryEvent),
    }
    let prices = history_for(input.history, &state.search)
        .into_iter()
        .map(Event::Price);
    let search = state.search.trim().to_lowercase();
    let scripts = input
        .script_history
        .iter()
        .filter(|event| {
            [
                &event.name,
                &event.script_name,
                &event.symbol_key,
                &event.message,
            ]
            .iter()
            .any(|value| value.to_lowercase().contains(&search))
        })
        .map(Event::Script);
    let events: Vec<_> = prices.chain(scripts).collect();
    let total = tab_count(AlertTab::History, input);
    let footer_height = 45.0;
    let body_height = (ui.available_height() - footer_height).max(60.0);
    if events.is_empty() {
        state.clear_rows();
        empty_page(ui, AlertTab::History, &state.search, total > 0, body_height);
    } else {
        let rules: HashMap<AlertId, &PriceAlert> =
            input.alerts.iter().map(|alert| (alert.id, alert)).collect();
        let sections = day_sections(
            events,
            |event| match event {
                Event::Price(event) => event.timestamp_ms,
                Event::Script(event) => event.timestamp_ms,
            },
            input.now_ms,
            input.utc_offset_secs,
        );
        let order: Vec<_> = sections
            .iter()
            .flat_map(|section| &section.items)
            .map(|row| match row {
                Event::Price(event) => Id::unique(("alert-event", event.id)),
                Event::Script(event) => Id::unique(("script-alert-event", event.id)),
            })
            .collect();
        state.row_keys(ui, &order);
        ui.allocate_ui(Vec2::new(ui.available_width(), body_height), |ui| {
            card_scroll(ui, body_height, |ui| {
                let every_card = state.scroll_to.is_some() || kit::scroll::needs_hidden_rows(ui);
                let asks_hidden_logos = state.hidden_logos.due(ui);
                for section in sections {
                    day_header(ui, &section.title, section.items.len());
                    for event in section.items {
                        let hidden = hidden_card(ui);
                        if let (Some(card), Event::Price(event)) = (hidden, &event)
                            && asks_hidden_logos
                        {
                            alert_icon(ui, icon_rect(card), &event.asset);
                        }
                        if hidden.is_some() && !every_card {
                            ui.allocate_space(card_size(ui));
                            continue;
                        }
                        match event {
                            Event::Price(event) => {
                                history_row(
                                    ui,
                                    state,
                                    input,
                                    event,
                                    rules.get(&event.alert_id).copied(),
                                );
                            }
                            Event::Script(event) => script_history_row(ui, state, input, event),
                        }
                    }
                }
            });
        });
    }
    if kit::footer_bar(
        ui,
        Icon::ClockArrow,
        &history_note(total),
        Icon::Trash,
        tr!("Clear History"),
        total > 0,
        tr!("Remove every logged trigger, not just the ones matching the search"),
    ) {
        state.confirming_clear = true;
    }
}

/// "Webhooks 2/3 delivered" and its tone: green when all landed, red when none did.
pub fn webhook_chip(delivered: usize, total: usize) -> (String, Tone) {
    let tone = if delivered == total {
        Tone::Good
    } else if delivered == 0 {
        Tone::Bad
    } else {
        Tone::Warning
    };
    (
        tr!(
            "Webhooks {delivered}/{total} delivered",
            delivered = delivered,
            total = total
        ),
        tone,
    )
}

fn history_row(
    ui: &mut egui::Ui,
    state: &mut AlertCenterState,
    input: &AlertCenterInput,
    event: &AlertTriggerEvent,
    rule: Option<&PriceAlert>,
) {
    let (rect, response) = card(ui, Id::unique(("alert-event", event.id)));
    state.select_card(ui, &response);
    let center_y = rect.center().y;
    let icon = icon_rect(rect);
    alert_icon(ui, icon, &event.asset);
    kit::source_badge(ui, icon, event.asset.source());

    // Right to left: time, price, condition, webhook and delivery marks.
    let mut right = rect.right() - 14.0;
    value_column(
        ui,
        right,
        center_y,
        &clock_time(event.timestamp_ms, input.utc_offset_secs),
        Some(&relative_time(input.now_ms, event.timestamp_ms)),
        kit::REGULAR,
    );
    right -= 92.0 + 12.0;
    value_column(
        ui,
        right,
        center_y,
        &event.format_price(event.observed_value),
        Some(&tr!(
            "Target {price}",
            price = event.format_price(event.target)
        )),
        kit::SEMIBOLD,
    );
    right -= 132.0 + 12.0;

    let mut chip = match rule {
        Some(rule) => condition_chip(&rule.condition),
        None => crossed_chip(event.observed_value, event.target),
    };
    if event.delivery.volume {
        chip.1 = tr!("Volume").to_owned();
    }
    if event.delivery.test {
        chip.1 = tr!("Test alert").to_owned();
    }
    let (chip_icon, tint) = condition_chip_parts(&chip);
    let mut left = kit::paint_chip(ui, right, center_y, chip_icon, &chip.1, tint).left();

    if let Some((delivered, total)) = (input.webhook_summary)(event.id) {
        let (label, tone) = webhook_chip(delivered, total);
        left = kit::paint_chip(
            ui,
            left - 8.0,
            center_y,
            Icon::ArrowUpRightSquare,
            &label,
            tone.color(),
        )
        .left();
    }
    if !event.may_notify(event.timestamp_ms) {
        left -= mark(
            ui,
            Pos2::new(left - 14., center_y),
            Icon::BellSlash,
            Id::unique(("alert-event-quiet", event.id)),
            tr!("Outside notification hours"),
        );
    } else if event.delivery.state == AlertDeliveryState::Failed {
        let warning = Rect::from_min_size(
            Pos2::new(left - 8.0 - 14.0, center_y - 7.0),
            Vec2::splat(14.0),
        );
        icons::paint(ui.painter(), warning, Icon::TriangleFill, kit::RED);
        let _ = ui
            .interact(
                warning,
                Id::unique(("alert-event-failed", event.id)),
                Sense::hover(),
            )
            .on_hover_text(
                event
                    .delivery
                    .error
                    .as_deref()
                    .unwrap_or(tr!("The notification could not be delivered.")),
            );
        left = warning.left();
    }

    let caption = crate::model::alert::notification::timing(event).unwrap_or_else(|| {
        format!(
            "{} · {}",
            event.asset.name,
            event
                .asset
                .source()
                .name_beside(&event.asset.instrument.symbol)
        )
    });
    let _ = response.on_hover_text(format!("{}\n{}", caption, event.delivery.note));
    let event_id = event.id;
    identity(
        ui,
        rect,
        icon.right() + 3.0 + 12.0,
        left - 8.0,
        if event.delivery.test {
            tr!("Test alert")
        } else {
            &event.asset.symbol
        },
        &caption,
        |ui, at, _| {
            if event.origin != AlertEventOrigin::CatchUp {
                return 0.0;
            }
            let width = kit::chip_size(ui, tr!("Delayed")).x;
            let placed = kit::paint_chip(
                ui,
                at.x + width,
                at.y,
                Icon::ClockBadge,
                tr!("Delayed"),
                kit::ORANGE,
            );
            let _ = ui
                .interact(
                    placed,
                    Id::unique(("alert-event-delayed", event_id)),
                    Sense::hover(),
                )
                .on_hover_text(tr!(
                    "Seen late: the price crossed while Local Charts was not watching."
                ));
            width + 6.0
        },
    );
}

fn script_history_row(
    ui: &mut egui::Ui,
    state: &mut AlertCenterState,
    input: &AlertCenterInput,
    event: &PineAlertHistoryEvent,
) {
    let (rect, response) = card(ui, Id::unique(("script-alert-event", event.id)));
    state.select_card(ui, &response);
    let center_y = rect.center().y;
    let icon = icon_rect(rect);
    let (source, symbol, session) = script_list::market_parts(&event.symbol_key);
    script_list::paint_icon(ui, icon, source);

    let right = rect.right() - 14.0;
    value_column(
        ui,
        right,
        center_y,
        &clock_time(event.timestamp_ms, input.utc_offset_secs),
        Some(&relative_time(input.now_ms, event.timestamp_ms)),
        kit::REGULAR,
    );
    let mut left = right - 104.0;
    if !event.webhook_endpoint_ids.is_empty() {
        let delivered = event
            .webhook_deliveries
            .iter()
            .filter(|record| record.state == WebhookDeliveryState::Delivered)
            .count();
        let (label, mut tone) = webhook_chip(delivered, event.webhook_endpoint_ids.len());
        if event
            .webhook_deliveries
            .iter()
            .any(|record| record.state == WebhookDeliveryState::Pending)
        {
            tone = Tone::Warning;
        }
        left = kit::paint_chip(
            ui,
            left,
            center_y,
            Icon::ArrowUpRightSquare,
            &label,
            tone.color(),
        )
        .left()
            - 8.0;
    }
    let (icon_status, status_help) = match event.desktop_delivery {
        AlertDeliveryState::Pending => (Icon::Bell, tr!("Desktop notification pending")),
        AlertDeliveryState::Delivered => (Icon::BellFill, tr!("Desktop notification delivered")),
        AlertDeliveryState::Suppressed if !event.may_notify(event.timestamp_ms) => {
            (Icon::BellSlash, tr!("Outside notification hours"))
        }
        AlertDeliveryState::Suppressed => (Icon::BellSlash, tr!("Desktop notification not sent")),
        AlertDeliveryState::Failed => (
            Icon::TriangleFill,
            tr!("The notification could not be delivered."),
        ),
    };
    left -= mark(
        ui,
        Pos2::new(left - 14.0, center_y),
        icon_status,
        Id::unique(("script-alert-notification", event.id)),
        status_help,
    );

    let market = script_list::market_detail(&symbol, &event.timeframe, session);
    let detail = if event.message.is_empty() {
        market
    } else {
        format!("{market} · {}", event.message)
    };
    identity(
        ui,
        rect,
        icon.right() + 15.0,
        left,
        if event.name.is_empty() {
            &event.script_name
        } else {
            &event.name
        },
        &detail,
        |_, _, _| 0.0,
    );
    if !event.message.is_empty() {
        response.on_hover_text(&event.message);
    }
}

fn delete_dialog(
    ctx: &egui::Context,
    state: &mut AlertCenterState,
    actions: &mut Vec<AlertCenterAction>,
) {
    let (title, message) = match state.pending_delete.as_slice() {
        [] => return,
        [rule] => (
            tr!("Delete this alert?").to_owned(),
            tr!(
                "The {symbol} alert is removed. Its trigger history is kept.",
                symbol = rule.label()
            ),
        ),
        rows => (
            tr!("Delete selected alerts? ({count})", count = rows.len()),
            tr!("Only the selected alerts are removed. Trigger history is kept.").to_owned(),
        ),
    };
    match kit::confirm(
        ctx,
        Id::unique("alert-delete"),
        &kit::Confirm {
            icon: Icon::Trash,
            title: &title,
            message: &message,
            destructive: tr!("Delete"),
        },
    ) {
        Some(kit::ConfirmOutcome::Confirmed) => {
            actions.push(AlertCenterAction::Selected(
                SelectionChange::Delete,
                std::mem::take(&mut state.pending_delete),
            ));
            state.clear_rows();
        }
        Some(kit::ConfirmOutcome::Cancelled) => state.pending_delete.clear(),
        None => {}
    }
}

fn clear_dialog(
    ctx: &egui::Context,
    state: &mut AlertCenterState,
    actions: &mut Vec<AlertCenterAction>,
) {
    if !state.confirming_clear {
        return;
    }
    match kit::confirm(
        ctx,
        Id::unique("alert-clear"),
        &kit::Confirm {
            icon: Icon::Trash,
            title: tr!("Clear all trigger history?"),
            message: tr!("This can't be undone. Your alerts are kept."),
            destructive: tr!("Clear History"),
        },
    ) {
        Some(kit::ConfirmOutcome::Confirmed) => {
            actions.push(AlertCenterAction::ClearHistory);
            state.confirming_clear = false;
        }
        Some(kit::ConfirmOutcome::Cancelled) => state.confirming_clear = false,
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertCurrency, AlertDeliveryRecord, AlertNotificationPermission};
    use local_charts_market_core::{DataSource, InstrumentId};

    fn asset(symbol: &str, name: &str) -> AlertAsset {
        AlertAsset::new(
            InstrumentId::new(DataSource::Binance, format!("{symbol}USDT")),
            symbol,
            name,
        )
    }

    fn alert(symbol: &str, name: &str, state: AlertState, updated: i64) -> PriceAlert {
        let mut alert = PriceAlert::new(
            asset(symbol, name),
            AlertCondition::CrossesAbove { target: 100.0 },
            0,
        );
        alert.state = state;
        alert.updated_at_ms = updated;
        alert
    }

    fn event(alert: &PriceAlert, at: i64) -> AlertTriggerEvent {
        AlertTriggerEvent {
            id: at as u64,
            alert_id: alert.id,
            asset: alert.asset.clone(),
            observed_value: 101.0,
            target: 100.0,
            unit: PriceUnit::Quote,
            timestamp_ms: at,
            quote_fingerprint: "f".into(),
            origin: AlertEventOrigin::Live,
            delivery: AlertDeliveryRecord::default(),
            sound: None,
        }
    }

    static NO_MUTED: std::sync::LazyLock<std::collections::HashSet<AlertId>> =
        std::sync::LazyLock::new(Default::default);

    fn input<'a>(
        alerts: &'a [PriceAlert],
        history: &'a [AlertTriggerEvent],
        health: &'a AlertRuntimeHealth,
    ) -> AlertCenterInput<'a> {
        AlertCenterInput {
            load_error: None,
            action_error: None,
            script_history: &[],
            alerts,
            history,
            health,
            service_state: health.service_state,
            quote: &|_| None,
            webhook_summary: &|_| None,
            script_alerts: &[],
            muted: &NO_MUTED,
            sync_enabled: false,
            now_ms: 10_000_000,
            utc_offset_secs: 0,
        }
    }

    const WINDOW: Vec2 = Vec2::new(960.0, 710.0);

    /// Vietnamese shares, for which no logo is looked for, so nothing goes to the network.
    fn long_lists(count: usize) -> (Vec<PriceAlert>, Vec<AlertTriggerEvent>) {
        let alerts: Vec<_> = (0..count)
            .map(|index| {
                let state = match index % 7 {
                    3 => AlertState::Paused,
                    5 => AlertState::Triggered,
                    _ => AlertState::Active,
                };
                let mut alert = alert(&format!("V{index}"), "Vinamilk", state, index as i64);
                alert.id = index as AlertId + 1;
                alert.asset.instrument = InstrumentId::new(DataSource::Vci, format!("V{index}"));
                alert
            })
            .collect();
        // Some thirty a day.
        let history = alerts
            .iter()
            .enumerate()
            .map(|(index, alert)| event(alert, 1_000_000_000_000 - index as i64 * 2_880_000))
            .collect();
        (alerts, history)
    }

    /// One person's session with the window, as everything it showed and did in each frame.
    fn session(seed: u64, reader: Option<bool>) -> Vec<Vec<String>> {
        use crate::ui::render_tests::{Random, Screen, random_events, seen};
        let mut random = Random(seed);
        let (alerts, history) = long_lists([2, 15, 90][random.below(3)]);
        let health = AlertRuntimeHealth::default();
        let input = AlertCenterInput {
            now_ms: 1_000_000_000_000,
            ..input(&alerts, &history, &health)
        };
        let mut state = AlertCenterState {
            tab: AlertTab::ALL[random.below(AlertTab::ALL.len())],
            ..Default::default()
        };
        let mut screen = Screen::new(WINDOW);
        let by_chance = random.one_in(3);
        if reader.unwrap_or(by_chance) {
            screen.ctx.enable_accesskit();
        }
        let (mut pointer, mut down) = (Pos2::new(300.0, 400.0), false);
        let mut frames = Vec::new();
        for _ in 0..50 {
            let events = random_events(WINDOW, &mut random, &mut pointer, &mut down);
            let mut actions = Vec::new();
            let output = screen.run(events, |ui| actions = show(ui, &mut state, &input));
            let mut log = seen(&output, WINDOW);
            log.push(format!(
                "cursor {:?} focus {:?} menu {} {:?}",
                state.cursor,
                screen.ctx.memory(|memory| memory.focused()),
                egui::Popup::is_any_open(&screen.ctx),
                output.platform_output.cursor_icon
            ));
            log.push(format!("actions {actions:?}"));
            if let Some(update) = output.platform_output.accesskit_update {
                let mut nodes: Vec<_> = update
                    .nodes
                    .iter()
                    .map(|(id, node)| format!("{id:?} {node:?}"))
                    .collect();
                nodes.sort();
                log.push(format!("spoken {:?} {nodes:?}", update.focus));
            }
            frames.push(log);
        }
        frames
    }

    /// With a screen reader every card is in every frame; without one the cards out of view are
    /// left out. Nothing a person sees or does may tell the two apart.
    #[test]
    fn leaving_out_the_cards_out_of_view_changes_nothing() {
        for seed in 0..60 {
            let all = session(seed, Some(true));
            let some = session(seed, Some(false));
            for (step, (mut all, some)) in all.into_iter().zip(some).enumerate() {
                all.retain(|line| !line.starts_with("spoken"));
                for (all, some) in all.iter().zip(&some) {
                    assert_eq!(all, some, "seed {seed} step {step}");
                }
                assert_eq!(all.len(), some.len(), "seed {seed} step {step}");
            }
        }
    }

    /// Prints one line per random session, for `diff` between two builds; `ALERT_SEED` shows
    /// one in full.
    #[test]
    #[ignore = "prints digests to compare two builds"]
    fn long_alert_digest() {
        use std::hash::{DefaultHasher, Hash, Hasher};
        for seed in 0..200 {
            let mut digest = DefaultHasher::new();
            let frames = session(seed, None);
            frames.hash(&mut digest);
            if std::env::var("ALERT_SEED").is_ok_and(|wanted| wanted == seed.to_string()) {
                for (step, frame) in frames.iter().enumerate() {
                    for line in frame {
                        println!("{step} {line}");
                    }
                }
            }
            println!("seed {seed} digest {:016x}", digest.finish());
        }
    }

    /// What a frame of the alert window costs by how many alerts or triggers it lists.
    #[test]
    #[ignore = "benchmark"]
    fn long_alert_list_frame_cost() {
        use crate::ui::render_tests::{Screen, frame_cost};
        println!("cards  tab       cpu ms/frame");
        for count in [1, 10, 50, 400, 2_000, 5_000] {
            let (alerts, history) = long_lists(count);
            let health = AlertRuntimeHealth::default();
            let input = AlertCenterInput {
                now_ms: 1_000_000_000_000,
                ..input(&alerts, &history, &health)
            };
            for tab in [AlertTab::All, AlertTab::History] {
                let mut state = AlertCenterState {
                    tab,
                    ..Default::default()
                };
                let mut screen = Screen::new(WINDOW);
                let cpu = frame_cost(|_| {
                    screen.run(Vec::new(), |ui| {
                        show(ui, &mut state, &input);
                    })
                });
                println!("{count:>5}  {tab:<8?} {cpu:>13.3}");
            }
        }
    }

    #[test]
    fn alert_dock_targets_the_existing_manager_once_and_respects_confirmations() {
        use crate::ui::render_tests::Screen;
        let mut screen = Screen::new(egui::vec2(880., 600.));
        let health = AlertRuntimeHealth::default();
        let input = input(&[], &[], &health);
        let mut state = AlertCenterState {
            tab: AlertTab::Paused,
            search: "old filter".into(),
            ..Default::default()
        };
        let mut actions = Vec::new();
        state.navigate(Destination::History);
        let output = screen.run(vec![], |ui| actions.extend(show(ui, &mut state, &input)));
        assert_eq!(state.tab, AlertTab::History);
        assert!(state.search.is_empty());
        assert!(
            Screen::words(&output)
                .iter()
                .any(|w| w == "No Trigger History")
        );
        // A trigger arriving after navigation belongs to the same history view.
        let rule = alert("LYNX", "Lynx", AlertState::Triggered, 9_900_000);
        let history = [event(&rule, 9_980_000)];
        let input = AlertCenterInput {
            alerts: std::slice::from_ref(&rule),
            history: &history,
            ..input
        };
        egui_extras::install_image_loaders(&screen.ctx);
        let output = screen.run(vec![], |ui| actions.extend(show(ui, &mut state, &input)));
        assert!(
            Screen::words(&output)
                .iter()
                .any(|word| word.contains("LYNX"))
        );
        screen.save("alerts-dock-open-history", output);
        state.navigate(Destination::Search);
        screen.run(vec![], |ui| actions.extend(show(ui, &mut state, &input)));
        assert_eq!(state.tab, AlertTab::All);
        assert!(screen.ctx.memory(|m| m.has_focus(Id::unique(SEARCH_ID))));
        for destination in [Destination::CreateScript, Destination::EditScript(42)] {
            state.navigate(destination);
            for _ in 0..2 {
                screen.run(vec![], |ui| actions.extend(show(ui, &mut state, &input)));
            }
        }
        assert_eq!(
            actions,
            [
                AlertCenterAction::CreateScript,
                AlertCenterAction::EditScript(42)
            ]
        );
        state.confirming_clear = true;
        state.navigate(Destination::History);
        assert!(state.destination.is_none());
    }

    #[test]
    fn the_monitor_distinguishes_a_live_trade_from_a_poll_and_queues_one_test() {
        let mut state = AlertCenterState::default();
        let mut rules = [
            alert("AAA", "Alpha", AlertState::Active, 10),
            alert("BBB", "Beta", AlertState::Active, 20),
            alert("CCC", "Cup", AlertState::Active, 30),
            alert("DDD", "Delta", AlertState::Active, 40),
        ];
        for r in &mut rules[..2] {
            r.previous_value = Some(100.);
            r.previous_at_ms = Some(10_000_000);
        }
        rules[3].watch.list = Some(123);
        let health = AlertRuntimeHealth {
            owner: crate::model::alert::AlertRuntimeOwner::App,
            heartbeat_ms: Some(10_000_000),
            live_trades: [(rules[0].asset.key(), 10_000_000)].into(),
            ..Default::default()
        };
        let input = input(&rules, &[], &health);
        let mut screen = crate::ui::render_tests::Clicker::new(egui::vec2(880., 600.));
        let mut actions = vec![];
        let mut body = |ui: &mut egui::Ui| actions.extend(show(ui, &mut state, &input));
        screen.frame(vec![], &mut body);
        screen.frame(vec![], &mut body);
        screen.save("alerts-health", &mut body);
        let words = screen.words();
        assert!(
            words
                .iter()
                .any(|text| text.contains("Live 1 · In turn 1 · Waiting 1 · Not watched 1")),
            "{words:?}"
        );
        screen.click_text("Test alert", &mut body);
        assert_eq!(actions, [AlertCenterAction::Test]);
    }

    #[test]
    fn arrow_ranges_are_filtered_and_history_cannot_delete_alerts() {
        use egui::{Event, Key, Modifiers as M};
        let mut state = AlertCenterState::default();
        let alerts = [
            alert("AAA", "Alpha", AlertState::Active, 10),
            alert("BBB", "Beta", AlertState::Active, 20),
            alert("CCC", "Cup", AlertState::Active, 30),
        ];
        let history = [event(&alerts[0], 220), event(&alerts[2], 110)];
        let health = AlertRuntimeHealth::default();
        let input = input(&alerts, &history, &health);
        let mut screen = crate::ui::render_tests::Screen::new(egui::vec2(960., 710.));
        let mut press = |state: &mut AlertCenterState, key, modifiers| {
            let mut commands = vec![];
            let events = [true, false]
                .into_iter()
                .map(|pressed| Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed,
                    modifiers,
                    repeat: false,
                })
                .collect();
            let _ = screen.run(events, |ui| {
                commands.extend(show(ui, state, &input));
            });
            // On dismissal the modal layer still owns that frame. Let a clean
            // frame remove it before sending a shortcut to the rules below.
            if key == Key::Escape {
                let _ = screen.run(vec![], |ui| {
                    commands.extend(show(ui, state, &input));
                });
            }
            commands
        };
        let primary = M::COMMAND
            | if crate::ui::shortcut::is_mac() {
                M::MAC_CMD
            } else {
                M::CTRL
            };
        assert!(press(&mut state, Key::Delete, M::SHIFT).is_empty());
        assert!(press(&mut state, Key::ArrowDown, M::NONE).is_empty());
        assert_eq!(state.cursor, Some(Id::unique(("alert-card", alerts[2].id))));
        assert!(press(&mut state, Key::ArrowDown, M::SHIFT).is_empty());
        assert!(press(&mut state, Key::Delete, M::SHIFT).is_empty());
        assert_eq!(
            state.pending_delete,
            vec![
                Row::Price(&alerts[2]).selected(),
                Row::Price(&alerts[1]).selected()
            ]
        );
        assert!(press(&mut state, Key::Delete, M::SHIFT).is_empty());
        assert!(press(&mut state, Key::Escape, M::NONE).is_empty());
        assert!(state.pending_delete.is_empty());
        state.search = "AAA".to_owned();
        press(&mut state, Key::A, primary);
        assert_eq!(state.cursor, Some(Id::unique(("alert-card", alerts[0].id))));
        assert!(press(&mut state, Key::Backspace, M::SHIFT).is_empty());
        assert_eq!(
            state.pending_delete,
            vec![Row::Price(&alerts[0]).selected()]
        );
        assert!(press(&mut state, Key::Escape, M::NONE).is_empty());
        assert!(state.pending_delete.is_empty());
        state.search.clear();
        state.tab = AlertTab::History;
        press(&mut state, Key::Space, M::NONE);
        assert_eq!(
            state.cursor,
            Some(Id::unique(("alert-event", history[0].id)))
        );
        press(&mut state, Key::A, primary);
        assert!(state.selection.multiple());
        assert!(press(&mut state, Key::Delete, M::SHIFT).is_empty());
    }

    #[test]
    fn a_muted_alert_says_it_is_not_watching_here_and_other_states_are_unchanged() {
        let active = alert("BTC", "Bitcoin", AlertState::Active, 0);
        assert_eq!(status_here(&active, true, true).0, "Not watching here");
        assert_eq!(status_here(&active, true, false), status(&active, true));
        let paused = alert("BTC", "Bitcoin", AlertState::Paused, 0);
        assert_eq!(status_here(&paused, true, true), status(&paused, true));
        assert!(status_here(&active, true, true).2.contains("another Mac"));
    }

    #[test]
    fn tabs_filter_by_state_and_sort_newest_edit_first() {
        let alerts = vec![
            alert("BTC", "Bitcoin", AlertState::Active, 10),
            alert("ETH", "Ethereum", AlertState::Active, 30),
            alert("SOL", "Solana", AlertState::Paused, 20),
            alert("XRP", "Ripple", AlertState::Triggered, 5),
        ];
        let symbols = |tab| {
            rules_for(&alerts, tab, "")
                .iter()
                .map(|alert| alert.asset.symbol.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(symbols(AlertTab::Active), ["ETH", "BTC"]);
        assert_eq!(symbols(AlertTab::Paused), ["SOL"]);
        assert_eq!(symbols(AlertTab::Triggered), ["XRP"]);
        assert_eq!(symbols(AlertTab::All), ["ETH", "SOL", "BTC", "XRP"]);
        assert!(symbols(AlertTab::History).is_empty());
        assert!(symbols(AlertTab::Scripts).is_empty());
    }

    #[test]
    fn search_matches_symbol_name_provider_id_and_source() {
        let a = asset("BTC", "Bitcoin");
        for hit in ["btc", "BIT", " coin ", "btcusdt", "binance", ""] {
            assert!(matches_search(&a, hit), "{hit:?}");
        }
        for miss in ["eth", "coinbase", "xyz"] {
            assert!(!matches_search(&a, miss), "{miss:?}");
        }
    }

    #[test]
    fn counts_and_summary_follow_the_states() {
        let alerts = vec![
            alert("BTC", "Bitcoin", AlertState::Active, 0),
            alert("ETH", "Ethereum", AlertState::Active, 0),
            alert("SOL", "Solana", AlertState::Triggered, 0),
        ];
        let history = vec![event(&alerts[0], 1), event(&alerts[2], 2)];
        let health = AlertRuntimeHealth::default();
        let input = input(&alerts, &history, &health);
        assert_eq!(tab_count(AlertTab::Active, &input), 2);
        assert_eq!(tab_count(AlertTab::Triggered, &input), 1);
        assert_eq!(tab_count(AlertTab::Paused, &input), 0);
        assert_eq!(tab_count(AlertTab::All, &input), 3);
        assert_eq!(tab_count(AlertTab::History, &input), 2);
        assert_eq!(tab_count(AlertTab::Scripts, &input), 0);
        assert_eq!(summary(&input), "2 active · 1 triggered");
        let empty = AlertCenterInput {
            alerts: &[],
            ..input
        };
        assert_eq!(summary(&empty), "No alerts yet");
    }

    #[test]
    fn the_all_tab_combines_price_rules_with_frozen_pine_alerts_and_their_latest_trigger() {
        use crate::host::pine::subscription::PineAlertDataStatus;
        use crate::model::alert::pine::{
            PineAlertSelector, PineAlertSnapshot, PineAlertSubscription,
        };
        use crate::ui::render_tests::Screen;

        let mut subscription = PineAlertSubscription {
            id: 8,
            workspace_id: None,
            chart_id: 0,
            instance_id: None,
            script_id: None,
            script_name: "Momentum".into(),
            source: String::new(),
            inputs: Default::default(),
            symbol_key: "BINANCE:ETHUSDT".into(),
            timeframe: "1h".into(),
            source_hash: "s".into(),
            note: String::new(),
            state: PineAlertState::Active,
            created_at_ms: 10,
            webhook_endpoint_ids: vec![],
            snapshot: Some(PineAlertSnapshot {
                selector: PineAlertSelector::Condition(14),
                condition_title: Some("Breakout".into()),
                name: "Momentum".into(),
                revision: 1,
                ..Default::default()
            }),
        };
        let script = ScriptAlertRow::from_subscription(
            &subscription,
            Some(&PineAlertDataStatus::Ready),
            None,
        );
        assert!(script.matches_search("breakout"));
        assert!(!script.needs_review());
        subscription.id += 1;
        subscription.snapshot = None;
        let old = ScriptAlertRow::from_subscription(
            &subscription,
            Some(&PineAlertDataStatus::Ready),
            None,
        );
        assert!(old.needs_review());

        let scripts = [script, old];
        let prices = [alert("BTC", "Bitcoin", AlertState::Active, 1)];
        let health = AlertRuntimeHealth::default();
        let historical = [PineAlertHistoryEvent {
            id: 15,
            alert_id: scripts[0].id,
            revision: 1,
            name: "Momentum".into(),
            script_name: "Momentum".into(),
            symbol_key: "BINANCE:ETHUSDT".into(),
            timeframe: "1h".into(),
            timestamp_ms: 1_000,
            bar_time_ms: 0,
            site: 14,
            message: "Signal fired".into(),
            frequency: String::new(),
            condition_frequency: None,
            confirmed: true,
            realtime: true,
            desktop_delivery: AlertDeliveryState::Delivered,
            schedule: None,
            webhook_endpoint_ids: vec![],
            webhook_deliveries: vec![],
        }];
        let input = AlertCenterInput {
            script_alerts: &scripts,
            script_history: &historical,
            ..input(&prices, &[], &health)
        };
        assert_eq!(tab_count(AlertTab::All, &input), 3);
        assert_eq!(tab_count(AlertTab::Active, &input), 2);
        assert_eq!(tab_count(AlertTab::History, &input), 1);

        let mut state = AlertCenterState::default();
        let mut screen = Screen::new(egui::vec2(880.0, 600.0));
        let frame = screen.run(Vec::new(), |ui| {
            assert!(show(ui, &mut state, &input).is_empty());
        });
        let words = Screen::words(&frame).join(" ");
        for phrase in ["Bitcoin", "Breakout", "Fired", "Review required"] {
            assert!(words.contains(phrase), "missing {phrase} in {words}");
        }

        // A mixed selection respects review-only scripts, and neither the keyboard
        // nor the selection bar can destroy a rule before explicit confirmation.
        let all = [
            Id::unique(("script-alert-card", scripts[0].id)),
            Id::unique(("script-alert-card", scripts[1].id)),
            Id::unique(("alert-card", prices[0].id)),
        ];
        for change in [SelectionChange::Pause, SelectionChange::Delete] {
            let mut clicker = crate::ui::render_tests::Clicker::new(egui::vec2(880., 600.));
            state
                .selection
                .apply(kit::row_keys::Intent::All, &mut state.cursor, &all);
            let mut commands = vec![];
            {
                let mut body = |ui: &mut egui::Ui| commands.extend(show(ui, &mut state, &input));
                for _ in 0..3 {
                    clicker.frame(vec![], &mut body);
                }
                if change == SelectionChange::Pause {
                    clicker.save("alert-selection", &mut body);
                    // No paused or resumable rows. This leaves the selection and actions intact.
                    clicker.click_text("Resume (0)", &mut body);
                    clicker.click_text("Pause (2)", &mut body);
                } else {
                    clicker.click_text("Delete… (3)", &mut body);
                    clicker.save("alert-delete", &mut body);
                    clicker.click_text("Delete", &mut body);
                }
            }
            let mut targets = vec![Row::Script(&scripts[0]).selected()];
            if change == SelectionChange::Delete {
                targets.push(Row::Script(&scripts[1]).selected());
            }
            targets.push(Row::Price(&prices[0]).selected());
            assert_eq!(commands, vec![AlertCenterAction::Selected(change, targets)]);
        }
        state.tab = AlertTab::History;
        state.search = "Signal fired".into();
        let frame = screen.run(Vec::new(), |ui| {
            assert!(show(ui, &mut state, &input).is_empty());
        });
        assert!(Screen::words(&frame).join(" ").contains("Signal fired"));
    }

    #[test]
    fn the_newest_trigger_of_each_rule_wins() {
        let a = alert("BTC", "Bitcoin", AlertState::Triggered, 0);
        let b = alert("ETH", "Ethereum", AlertState::Triggered, 0);
        let history = vec![event(&a, 5), event(&a, 9), event(&b, 7), event(&a, 3)];
        let latest = last_fired_by_rule(&history);
        assert_eq!(latest[&a.id].timestamp_ms, 9);
        assert_eq!(latest[&b.id].timestamp_ms, 7);
    }

    #[test]
    fn status_badges_explain_why_a_rule_is_not_yet_firing() {
        let mut a = alert("BTC", "Bitcoin", AlertState::Active, 0);
        assert_eq!(status(&a, true).0, "Active");
        assert_eq!(
            status(&a, false),
            (
                "Waiting for data",
                Tone::Warning,
                "Waiting for current market data."
            )
        );
        a.armed = false;
        assert_eq!(status(&a, true).0, "Re-arming");
        a.state = AlertState::Paused;
        assert_eq!(status(&a, true).1, Tone::Neutral);
        a.state = AlertState::Triggered;
        assert_eq!(status(&a, true).0, "Triggered");
        a.state = AlertState::Unsupported;
        assert_eq!(status(&a, true).1, Tone::Bad);
        assert_eq!(toggle_title(AlertState::Active), "Pause");
        assert_eq!(toggle_title(AlertState::Triggered), "Re-enable");
        assert_eq!(toggle_title(AlertState::Paused), "Resume");
    }

    /// An alert on a late market says so in its row: it fires that much after the price traded.
    #[test]
    fn a_late_markets_alert_row_is_marked() {
        use crate::ui::render_tests::Screen;
        let rows = |symbol: &str| {
            let mut late = alert(symbol, symbol, AlertState::Active, 0);
            late.asset =
                AlertAsset::new(InstrumentId::new(DataSource::Yahoo, symbol), symbol, symbol);
            let alerts = [late];
            let health = AlertRuntimeHealth::default();
            let muted = Default::default();
            let input = AlertCenterInput {
                load_error: None,
                action_error: None,
                script_history: &[],
                alerts: &alerts,
                history: &[],
                health: &health,
                service_state: health.service_state,
                quote: &|_| None,
                webhook_summary: &|_| None,
                script_alerts: &[],
                muted: &muted,
                sync_enabled: false,
                now_ms: 0,
                utc_offset_secs: 0,
            };
            let mut state = AlertCenterState::default();
            let mut screen = Screen::new(egui::vec2(720.0, 480.0));
            let mut output = None;
            for _ in 0..3 {
                output = Some(screen.run(Vec::new(), |ui| {
                    show(ui, &mut state, &input);
                }));
            }
            Screen::words(&output.expect("ran"))
        };
        assert!(rows("^VIX").iter().any(|word| word == "D"));
        assert!(!rows("^GSPC").iter().any(|word| word == "D"));
    }

    #[test]
    fn the_live_price_is_used_only_when_fresh_and_in_the_alerts_unit() {
        let a = alert("BTC", "Bitcoin", AlertState::Active, 0);
        let quote = QuoteSummary {
            price: 95.0,
            unit: PriceUnit::Quote,
            fresh: true,
        };
        assert_eq!(live_price(&a, Some(quote)), Some(95.0));
        assert_eq!(
            live_price(
                &a,
                Some(QuoteSummary {
                    fresh: false,
                    ..quote
                })
            ),
            None
        );
        assert_eq!(
            live_price(
                &a,
                Some(QuoteSummary {
                    unit: PriceUnit::Converted(AlertCurrency::Eur),
                    ..quote
                })
            ),
            None
        );
        assert_eq!(live_price(&a, None), None);
    }

    #[test]
    fn the_secondary_line_shows_distance_or_when_it_fired() {
        let active = alert("BTC", "Bitcoin", AlertState::Active, 0);
        assert_eq!(
            secondary_text(&active, None, Some(95.0), 0).as_deref(),
            Some("5.3% away")
        );
        assert_eq!(
            secondary_text(&active, None, Some(50.0), 0).as_deref(),
            Some("100% away")
        );
        assert_eq!(secondary_text(&active, None, None, 0), None);
        assert_eq!(secondary_text(&active, None, Some(0.0), 0), None);

        let mut triggered = alert("BTC", "Bitcoin", AlertState::Triggered, 0);
        let fired = event(&triggered, 1_000_000);
        assert_eq!(
            secondary_text(&triggered, Some(&fired), None, 1_000_000 + 3 * 3_600_000).as_deref(),
            Some("Fired 3 hr. ago")
        );
        triggered.state = AlertState::Paused;
        assert_eq!(
            secondary_text(&triggered, Some(&fired), Some(95.0), 0),
            None
        );
    }

    #[test]
    fn condition_chips_name_the_direction() {
        assert_eq!(
            condition_chip(&AlertCondition::CrossesAbove { target: 1.0 }).1,
            "Crosses above"
        );
        assert_eq!(
            condition_chip(&AlertCondition::CrossesBelow { target: 1.0 }).2,
            Some(false)
        );
        assert_eq!(
            condition_chip(&AlertCondition::Crosses { target: 1.0 }),
            ("↕", "Crosses a level".to_owned(), None)
        );
        assert_eq!(
            condition_chip(&AlertCondition::rises_by(5.0, 100.0)).1,
            "Rises 5%"
        );
        assert_eq!(
            condition_chip(&AlertCondition::falls_by(2.5, 100.0)).1,
            "Falls 2.5%"
        );
        assert_eq!(condition_chip(&AlertCondition::unsupported("x")).2, None);
        assert_eq!(crossed_chip(101.0, 100.0).1, "Crossed above");
        assert_eq!(crossed_chip(100.0, 100.0).1, "Crossed above");
        assert_eq!(crossed_chip(99.0, 100.0).1, "Crossed below");
    }

    #[test]
    fn notes_badges_and_empty_states_read_right() {
        assert_eq!(
            history_note(0),
            "Every time an alert fires it is logged here."
        );
        assert_eq!(
            history_note(1),
            "1 trigger logged. Clearing history keeps your alerts."
        );
        assert_eq!(
            history_note(7),
            "7 triggers logged. Clearing history keeps your alerts."
        );

        let mut health = AlertRuntimeHealth::default();
        assert_eq!(
            runtime_badge(health.owner, health.service_state).0,
            "Alerts run while the app is open"
        );
        health.service_state = AlertServiceState::Enabled;
        health.owner = crate::model::alert::AlertRuntimeOwner::Agent;
        assert_eq!(
            runtime_badge(health.owner, health.service_state).1,
            if cfg!(any(windows, target_os = "macos")) {
                Tone::Good
            } else {
                Tone::Warning
            }
        );

        assert_eq!(empty_message(AlertTab::Active, true, true).0, "No Results");
        assert_eq!(
            empty_message(AlertTab::Active, true, false).0,
            "No Active Alerts"
        );
        assert_eq!(
            empty_message(AlertTab::History, false, false).0,
            "No Trigger History"
        );
        assert_eq!(
            empty_message(AlertTab::Paused, false, false).0,
            "Nothing Paused"
        );
        let denied = AlertRuntimeHealth {
            notification_permission: AlertNotificationPermission::Denied,
            ..Default::default()
        };
        assert_eq!(
            denied.notification_permission,
            AlertNotificationPermission::Denied
        );
    }

    #[test]
    fn history_search_filters_by_asset_and_keeps_order() {
        let a = alert("BTC", "Bitcoin", AlertState::Active, 0);
        let b = alert("ETH", "Ethereum", AlertState::Active, 0);
        let history = vec![event(&a, 1), event(&b, 2), event(&a, 3)];
        let found = history_for(&history, "eth");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].asset.symbol, "ETH");
        assert_eq!(history_for(&history, "").len(), 3);
    }
}
