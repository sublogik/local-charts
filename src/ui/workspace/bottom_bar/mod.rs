//! Status strip and expandable tray. Controls read one snapshot and send
//! commands back to the workspace. Popovers never own a second chart model.
mod editor;
mod labels;
mod news;
mod picks;
mod popovers;
mod strip;
#[cfg(test)]
mod tests;
pub(crate) mod tray;

use crate::model::{
    ReplayCommand, ReplayView,
    bottom_bar::{Bar, Kind, Scope, Settings, range::Range},
    chart::price_scale::PriceScaleMode,
    timezone::ChartTimezone,
};
use crate::ui::calendar::panel::Reminders;
use crate::ui::chart::session_menu::SessionButton;
use egui::{self, Ui};
use local_charts_calendar::EconomicEvent;
use local_charts_market_core::{
    DataSource, InstrumentId,
    market::{
        bucket::Grid,
        session::{
            SessionMode,
            clock::{Hours, Timeline},
        },
    },
};
use std::collections::HashMap;
use std::sync::Arc;

pub(crate) struct Focus {
    pub instrument: InstrumentId,
    pub grid: Grid,
    pub session: SessionButton,
    pub timeline: Option<(Hours, Arc<Timeline>)>,
    pub adjustment: Option<bool>,
    pub continuous_adjustment: Option<local_charts_market_core::ContinuousAdjustment>,
    pub close_basis: Option<local_charts_market_core::CloseBasis>,
    pub events: bool,
    pub mode: PriceScaleMode,
    pub auto: bool,
    pub inverted: bool,
    pub chart_only: bool,
    pub reference: Option<f64>,
    pub countdown: Option<String>,
    pub range: Option<Range>,
    pub newest: Option<i64>,
}

#[derive(Clone)]
pub(crate) struct Quote {
    pub instrument: InstrumentId,
    pub last: Option<f64>,
    pub change: Option<f64>,
    pub percent: Option<f64>,
    pub freshness: Option<crate::model::watchlist::quote::Freshness>,
    pub delayed: bool,
    pub as_of: Option<i64>,
    pub spark: Vec<f64>,
}

impl Quote {
    fn live(&self) -> bool {
        !self.delayed && self.freshness == Some(crate::model::watchlist::quote::Freshness::Live)
    }

    fn status(&self) -> String {
        use crate::{i18n::tr, model::watchlist::quote::Freshness};
        match self.freshness {
            None => tr!("Screener snapshot").into(),
            Some(f) if self.delayed && f != Freshness::Delayed => {
                format!("{} · {}", tr!("Delayed"), f.label())
            }
            Some(f) => f.label().into(),
        }
    }
}

pub(crate) struct Feed {
    pub instrument: InstrumentId,
    pub at: Option<i64>,
    pub label: &'static str,
    pub state: String,
    pub trouble: bool,
    pub delayed: bool,
}

#[derive(Default)]
pub(crate) struct Alerts {
    pub unseen: usize,
    pub fired: Vec<(String, i64)>,
    pub active: Vec<String>,
    pub paused: Vec<String>,
}

#[derive(Clone)]
pub(crate) struct Company {
    pub instrument: InstrumentId,
    pub kind: &'static str,
    pub day: i64,
    pub dividend: bool,
}

/// Amounts and movements have already been masked at the point of formatting.
#[derive(Default)]
pub(crate) struct Account {
    pub ibkr: bool,
    pub paper: bool,
    pub profit: Option<String>,
    pub direction: i8,
    pub masked_orders: bool,
    pub positions: Option<usize>,
    pub rows: Vec<tray::Position>,
    pub orders: Option<usize>,
    pub details: Vec<(&'static str, String)>,
}

impl Account {
    pub(crate) fn destination(&self) -> (&'static str, Action) {
        if self.ibkr {
            (crate::i18n::tr!("IBKR account"), Action::IbkrAccount)
        } else {
            (crate::i18n::tr!("Trading panel"), Action::Trading)
        }
    }
}

/// Keep the observation used for valuation with the ranked holding.
pub(crate) struct Mover {
    pub symbol: String,
    pub amount: f64,
    pub percent: f64,
    pub quote: Quote,
}

#[derive(Default)]
pub(crate) struct Portfolio {
    pub delayed: bool,
    pub value: String,
    pub day: String,
    pub direction: i8,
    pub movers: Vec<Mover>,
    pub currency: String,
}

#[derive(Clone, Default)]
pub(crate) struct Coverage {
    pub total: usize,
    pub up: usize,
    pub down: usize,
    pub unchanged: usize,
    pub scanned: bool,
    pub at: Option<i64>,
}

impl Coverage {
    pub(crate) fn complete(&self) -> bool {
        self.total > 0 && self.up + self.down + self.unchanged == self.total
    }
}

#[derive(Default)]
pub(crate) struct Snapshot {
    pub now: i64,
    pub tray: crate::model::bottom_bar::tray::Tray,
    pub focus: Option<Focus>,
    pub layout: Option<String>,
    pub layout_dirty: bool,
    pub layout_auto: Option<bool>,
    pub layout_error: bool,
    pub replay: Option<ReplayView>,
    pub alerts: Option<Arc<Alerts>>,
    pub calendar: Option<Arc<Vec<EconomicEvent>>>,
    pub calendar_loading: bool,
    pub calendar_error: bool,
    pub reminders: Reminders,
    pub companies: Vec<Company>,
    pub dividend: Option<Company>,
    pub account: Option<Account>,
    pub portfolio: Option<Arc<Portfolio>>,
    pub private: bool,
    pub feeds: Vec<Feed>,
    pub quotes: HashMap<u64, Vec<Quote>>,
    pub tray_scans: HashMap<u64, Arc<[Quote]>>,
    pub lists_used: HashMap<u64, Coverage>,
    pub lists: Vec<(u64, String, Vec<InstrumentId>)>,
    pub charts: Vec<InstrumentId>,
    /// Additional descriptions are needed only while the gallery is open.
    pub names: HashMap<String, String>,
    pub catalog: HashMap<String, Quote>,
    pub note: Option<String>,
    pub headlines: Option<crate::model::news::Briefs>,
}

impl Snapshot {
    /// Redact before any view, including the editor and its thumbnails,
    /// can inspect the figures. Keep whether a figure actually exists.
    pub(crate) fn apply_privacy(&mut self) {
        if !self.private {
            return;
        }
        use crate::model::portfolio::format::MASK;
        if let Some(account) = self.account.as_mut() {
            account.masked_orders |= account.positions.is_some() || account.orders.is_some();
            account.positions = None;
            account.rows.clear();
            account.orders = None;
            account.direction = 0;
            account.details.clear();
            if account.profit.is_some() {
                account.profit = Some(MASK.into());
            }
        }
        if self.portfolio.is_some() {
            self.portfolio = Some(Arc::new(Portfolio {
                value: MASK.into(),
                ..Default::default()
            }));
        }
        self.dividend = None;
    }

    fn warning(&self) -> Option<&Feed> {
        self.feeds.iter().find(|f| f.trouble)
    }

    fn available(&self, kind: Kind) -> bool {
        use Kind::*;
        match kind {
            Ranges | Date | Scale | Note => self.focus.is_some(),
            Session => self.focus.as_ref().is_some_and(|f| {
                !f.session.offered.is_empty()
                    || f.adjustment.is_some()
                    || f.continuous_adjustment.is_some()
                    || f.close_basis.is_some()
                    || f.events
                    || f.timeline.is_some()
            }),
            Countdown => self.focus.as_ref().is_some_and(|f| f.countdown.is_some()),
            Headlines => self.headlines.as_ref().is_some_and(|h| !h.is_empty()),
            Calendar => self.calendar.is_some(),
            Alerts => self.alerts.is_some(),
            Feeds => !self.feeds.is_empty(),
            Company => !self.companies.is_empty(),
            Profit => self.account.as_ref().is_some_and(|a| a.profit.is_some()),
            Positions => self
                .account
                .as_ref()
                .is_some_and(|a| a.masked_orders || a.positions.is_some() || a.orders.is_some()),
            Replay => self.replay.is_some(),
            Dividend => self.dividend.is_some(),
            Holdings | Portfolio => self.portfolio.is_some(),
            _ => true,
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Action {
    Range(Range),
    Jump(i64),
    Scale(PriceScaleMode),
    Auto,
    Invert,
    ChartOnly,
    Session(SessionMode),
    ChooseCharts,
    Adjustment(bool),
    ContinuousAdjustment(local_charts_market_core::ContinuousAdjustment),
    CloseBasis(local_charts_market_core::CloseBasis),
    Events,
    Zone(ChartTimezone),
    OpenChart(InstrumentId),
    Calendar,
    Remind(Reminders),
    NewAlert,
    Alerts,
    ReadAlerts,
    ReadNews(crate::model::news::StoryTarget),
    Financials(InstrumentId),
    SetPrivacy(bool),
    Trading,
    IbkrAccount,
    Portfolio,
    Retry,
    Settings(DataSource),
    Replay(ReplayCommand),
    ToggleReplay,
    StartDate,
    Save,
    Copy,
    Layouts,
    Autosave(bool),
    About,
    Note,
    Edit(u64),
    Hide,
    Move(u64, usize),
    HideBlock(u64),
    ExpandedOnly(u64),
    Height(Option<crate::model::bottom_bar::tray::Size>),
    Reveal(u64),
    Unpin(u64, InstrumentId),
    Seconds(u64),
}

/// Equal segments when the translations fit, natural widths otherwise.
/// Keep every choice reachable, including "year to date" written out.
fn choices<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: egui::Id,
    options: &[(T, &str)],
    selected: &mut T,
    width: f32,
) -> bool {
    use crate::ui::{kit, theme};
    let previous = *selected;
    let share = width / options.len().max(1) as f32;
    if options.iter().all(|(_, label)| {
        kit::galley(
            ui,
            label,
            kit::size::SUBHEADLINE + 1.,
            kit::SEMIBOLD,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x + 10.
            <= share
    }) {
        kit::segmented_filling(ui, id, options, selected, width);
    } else {
        let choices = options
            .iter()
            .map(|(value, label)| kit::Segment::new(*value, label))
            .collect::<Vec<_>>();
        let mut start = 0;
        while start < choices.len() {
            let mut end = start + 1;
            while end < choices.len() && kit::segments_width(ui, &choices[start..=end]) <= width {
                end += 1;
            }
            if let Some(picked) =
                kit::segments(ui, id.with(start), &choices[start..end], *selected, true)
            {
                *selected = picked;
            }
            start = end;
        }
    }
    previous != *selected
}

#[derive(Default)]
pub(crate) struct State {
    pub(crate) tray: tray::Interaction,
    editor: Option<editor::Editor>,
    details: popovers::Details,
    rotation: HashMap<u64, strip::Rotation>,
    focus: Option<usize>,
    popup: Option<egui::Id>,
    enter: bool,
}

impl State {
    pub(crate) fn dismiss(&mut self, ctx: &egui::Context) {
        if let Some(id) = self.popup.take() {
            egui::Popup::close_id(ctx, id);
        }
        self.focus = None;
        self.enter = false;
        self.rotation.clear();
        self.tray = tray::Interaction::default();
    }

    pub(crate) fn popup_open(&self, ctx: &egui::Context) -> bool {
        self.popup
            .is_some_and(|id| egui::Popup::is_id_open(ctx, id))
    }

    pub fn editing(&self) -> bool {
        self.editor.is_some()
    }
    pub fn edit(&mut self, selected: u64) {
        self.editor = Some(editor::Editor::new(selected));
    }

    pub fn editor(
        &mut self,
        ctx: &egui::Context,
        id: egui::Id,
        window: u64,
        layout: Option<u64>,
        settings: &Settings,
        data: &Snapshot,
    ) -> Option<Settings> {
        let editor = self.editor.as_mut()?;
        let (close, edited) = editor.show(ctx, id, window, layout, settings, data);
        if close {
            self.editor = None;
        }
        edited
    }

    pub fn reserve_keys(&mut self, ui: &Ui) {
        let ctx = ui.ctx();
        if let Some(id) = self.popup
            && egui::Popup::is_id_open(ctx, id)
        {
            if crate::ui::kit::focus::take_escape(ctx) {
                egui::Popup::close_id(ctx, id);
                self.popup = None;
            }
            return;
        }
        if self.editing() || !crate::ui::kit::focus::keys_reach(ui) {
            return;
        }
        if (self.focus.is_some() || self.tray.engaged)
            && !crate::ui::kit::focus::any_menu_open(ctx)
            && crate::ui::kit::focus::take_escape(ctx)
        {
            self.tray.collapse();
            self.focus = None;
            self.enter = false;
            return;
        }
        ui.input_mut(|i| {
            use egui::{Key, Modifiers};
            if i.consume_key(Modifiers::NONE, Key::F6) {
                self.focus = Some(0);
            }
            if let Some(index) = self.focus.as_mut() {
                if self.tray.arrow_focused(*index) && self.tray.adjust(i) {
                    return;
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    *index = index.wrapping_add(1);
                }
                self.enter = i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Space)
                    || i.consume_key(Modifiers::NONE, Key::ArrowUp);
                if i.consume_key(Modifiers::NONE, Key::Home) {
                    *index = 0;
                }
                if i.consume_key(Modifiers::NONE, Key::End) {
                    *index = usize::MAX;
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    *index = index.checked_sub(1).unwrap_or(usize::MAX);
                }
                if i.pointer.any_pressed() {
                    self.focus = None;
                }
            }
        });
    }
}

pub(crate) fn show(
    ui: &mut Ui,
    state: &mut State,
    bar: &Bar,
    snapshot: &Snapshot,
) -> Option<Action> {
    strip::draw(ui, state, bar, snapshot, false)
}

pub(crate) fn apply(settings: &mut Settings, scope: Scope, action: Action) {
    let bar = match scope {
        Scope::Shared => Some(&mut settings.library.shared),
        Scope::Window(id) => settings.windows.get_mut(&id),
        Scope::Layout(id) => settings.library.layouts.get_mut(&id),
    };
    let Some(bar) = bar else { return };
    match action {
        Action::Hide => bar.hidden = !bar.hidden,
        Action::Move(id, to) => bar.move_to(id, to),
        Action::ExpandedOnly(id) => {
            if let Some(b) = bar.get_mut(id) {
                b.expanded_only = !b.expanded_only;
            }
        }
        Action::HideBlock(id) => {
            if let Some(b) = bar.get_mut(id) {
                b.visible = false;
            }
        }
        Action::Seconds(id) => {
            if let Some(b) = bar.get_mut(id) {
                b.seconds = !b.seconds;
            }
        }
        Action::Unpin(id, instrument) => {
            if let Some(b) = bar.get_mut(id) {
                b.picks.retain(|i| i.key() != instrument.key());
            }
        }
        _ => unreachable!("expected a preference edit"),
    }
}
