//! The watchlist panel: header (list selector, add, filter, options), column header,
//! rows with native-feeling drag reorder, and the prompts around them.
//!
//! A pure view. It reads the lists, flags and quotes it is handed and returns
//! `WatchlistAction`s; the workspace applies them to the store. Which list a window
//! shows, its filter and its highlighted row live in `WatchlistSidebarState`.

use crate::i18n::tr;
use crate::model::watchlist;
use crate::model::watchlist::layout::{Filter, Flags, Row};
use crate::model::watchlist::quote::WatchlistQuote;
use crate::model::watchlist::text::ImportReport;
use crate::model::watchlist::{
    EntryId, Watchlist, WatchlistDisplaySettings, WatchlistError, WatchlistFlag,
    WatchlistInstrument, WatchlistNotice, WatchlistSort, WatchlistSortKey,
};
use crate::service::work_queue::Pending;
use crate::ui::fundamentals::financials::Place;
use crate::ui::icons::{self, Icon};
use crate::ui::kit;
use crate::ui::theme;
use crate::ui::watchlist::style;
use content::content;
use degenview_fundamentals::{Day, Snapshot};
use eframe::egui::{self, Align, Rect, RichText, Sense, Stroke, Vec2};
use header::{filter_field, header};
use local_charts_market_core::InstrumentId;
use local_charts_market_core::market::trend::{DayVolume, Trend};
use modals::modals;
use std::collections::{HashMap, HashSet};

mod content;
mod detail;
mod editor;
pub(crate) use editor::settings_preset;
#[cfg(test)]
mod pictures;
mod plan;
use super::appearance::{Look, Preferences};
use super::values::Needs;
use std::sync::Arc;
mod header;
mod menus;
mod modals;
mod pages;
mod stock;

/// What the workspace should do on the sidebar's behalf.
#[derive(Clone, Debug, PartialEq)]
pub enum WatchlistAction {
    // Charts.
    /// Open in the tab's focused chart.
    Open(WatchlistInstrument),
    AddChart(WatchlistInstrument),
    OpenInNewTab(WatchlistInstrument),
    /// The "+" button: the host shows its Add Symbol sheet for the current list.
    AddSymbol {
        list: Option<EntryId>,
    },
    CreateAlert(WatchlistInstrument),
    EditAlert(crate::model::alert::AlertId),
    SetAlertState {
        id: crate::model::alert::AlertId,
        state: crate::model::alert::AlertState,
    },
    OpenAlerts,
    OpenPortfolio,
    ReadNews(crate::model::news::StoryTarget),
    /// A button under the detail card's fundamentals.
    OpenFinancials {
        instrument: InstrumentId,
        place: Place,
    },
    /// The button that sets up the SEC contact address.
    OpenSecSettings,
    // Lists.
    CreateList {
        name: String,
        /// Seed the new list with this market ("New Watchlist…" from a membership menu).
        with: Option<WatchlistInstrument>,
    },
    RenameList {
        id: EntryId,
        name: String,
    },
    DuplicateList {
        id: EntryId,
        name: String,
    },
    DeleteList(EntryId),
    // Contents.
    AddToList {
        list: EntryId,
        item: WatchlistInstrument,
    },
    RemoveFromList {
        list: EntryId,
        instrument: InstrumentId,
    },
    RemoveEntry {
        list: EntryId,
        entry: EntryId,
    },
    MoveToSection {
        list: EntryId,
        entry: EntryId,
        section: Option<EntryId>,
    },
    Move {
        list: EntryId,
        mv: watchlist::layout::Move,
    },
    MoveToSectionByDrop {
        list: EntryId,
        mv: watchlist::layout::SectionMove,
    },
    AddSection {
        list: EntryId,
        title: String,
    },
    RenameSection {
        list: EntryId,
        section: EntryId,
        title: String,
    },
    DeleteSection {
        list: EntryId,
        section: EntryId,
    },
    SetSectionCollapsed {
        list: EntryId,
        section: EntryId,
        collapsed: bool,
    },
    // Display.
    SetPages {
        list: EntryId,
        pages: watchlist::PageSettings,
    },
    SetSort {
        list: EntryId,
        sort: WatchlistSort,
    },
    SetFlag {
        instrument: InstrumentId,
        flag: Option<WatchlistFlag>,
    },
    ToggleFlags(Vec<InstrumentId>),
    // Exchange.
    Import {
        list: EntryId,
        text: String,
    },
    BeginImport,
    /// "Open File…" in the import sheet: the host owns the open dialog and hands the job back
    /// through [`WatchlistSidebarState::read_import_file`].
    ChooseImportFile,
    /// "Export to File…": the host owns the save dialog.
    Export {
        list: EntryId,
    },
    CopyText(String),
    DismissError,
}

pub struct WatchlistSidebarInput<'a> {
    pub(crate) extra: super::values::Extra<'a>,
    pub lists: &'a [Watchlist],
    pub flags: &'a Flags,
    pub quote: &'a dyn Fn(&InstrumentId) -> Option<WatchlistQuote>,
    /// Each market's last month of closes, by `InstrumentId::key()`, for the row charts.
    pub trends: &'a HashMap<String, Trend>,
    /// The market the tab's focused chart shows; the matching row is highlighted.
    pub focused_market: Option<&'a InstrumentId>,
    /// The saved lists couldn't be read, so changes are off.
    pub load_failed: bool,
    pub error: Option<&'a WatchlistNotice>,
    /// What the last import did, shown in the import sheet.
    pub import_report: Option<&'a ImportReport>,
    /// What is known about a market that is a stock, asking for it to be refreshed; `None` for
    /// any other market. Asked only for the market the detail card shows.
    pub fundamentals: &'a dyn Fn(&InstrumentId) -> Option<Snapshot>,
    /// The date in New York.
    pub today: Day,
    /// The market's newest daily volume and its average, once read.
    pub volume: &'a dyn Fn(&InstrumentId) -> Option<DayVolume>,
}

#[derive(Clone, Debug)]
enum PromptKind {
    NewList,
    RenameList(EntryId),
    CopyList(EntryId),
    NewSection(EntryId),
    RenameSection { list: EntryId, section: EntryId },
    NewListWith(Box<WatchlistInstrument>),
}

impl PromptKind {
    fn title(&self) -> &'static str {
        match self {
            Self::NewList | Self::NewListWith(_) => tr!("New Watchlist"),
            Self::RenameList(_) => tr!("Rename Watchlist"),
            Self::CopyList(_) => tr!("Make a Copy"),
            Self::NewSection(_) => tr!("New Section"),
            Self::RenameSection { .. } => tr!("Rename Section"),
        }
    }

    fn message(&self) -> String {
        match self {
            Self::NewList => tr!("Name the new watchlist.").to_owned(),
            Self::NewListWith(item) => {
                tr!(
                    "Name the new watchlist. {name} will be added to it.",
                    name = item.shown_name()
                )
            }
            Self::RenameList(_) => tr!("Enter a new name.").to_owned(),
            Self::CopyList(_) => tr!("Name the copy.").to_owned(),
            Self::NewSection(_) => tr!("Sections group symbols under a heading.").to_owned(),
            Self::RenameSection { .. } => tr!("Enter a new name.").to_owned(),
        }
    }

    fn confirm(&self) -> &'static str {
        match self {
            Self::NewList | Self::NewListWith(_) => tr!("Create"),
            Self::RenameList(_) | Self::RenameSection { .. } => tr!("Rename"),
            Self::CopyList(_) => tr!("Copy"),
            Self::NewSection(_) => tr!("Create"),
        }
    }
}

struct Drag {
    entry: EntryId,
}

pub struct WatchlistSidebarState {
    pub(crate) preferences: Arc<Preferences>,
    look: Look,
    plan: plan::Plan,
    day_bars: content::DayBars,
    editor: editor::Editor,
    pub(crate) pinned: Option<WatchlistInstrument>,
    demand_key: Option<(u64, std::ops::Range<usize>, Option<String>, bool)>,
    pub(crate) demand_generation: u64,
    trend_count: usize,

    selected_list: Option<EntryId>,
    pub filter: Filter,
    pub filter_visible: bool,
    focus_filter: bool,
    pub selected_entry: Option<EntryId>,
    /// Whether Enter and Delete act on the selected row. Only the person's own pick arms it: a
    /// row lit because the focused chart shows that market is not theirs to remove, or the key
    /// that deletes a drawing would also drop the symbol from its list. A press outside the
    /// sidebar takes it back.
    keys_armed: bool,
    group: crate::ui::kit::row_keys::Selection<EntryId>,
    /// Passive browsing uses the chart's spare arrow and space keys only.
    pub(crate) browse: bool,
    pub(crate) show_lists: bool,
    pub(crate) add_to: Option<WatchlistInstrument>,
    prompt: Option<PromptKind>,
    prompt_text: String,
    confirm_delete: bool,
    import_text: Option<String>,
    import_picker: Option<Pending<Result<Option<String>, String>>>,
    import_error: Option<String>,
    shows_detail: bool,
    pub(crate) stock: stock::Detail,
    company: detail::State,
    /// The market the detail card drew this frame, for the volume feed.
    detail_demand: Option<InstrumentId>,
    drag: Option<Drag>,
    hidden_logos: kit::scroll::HiddenPictures,
    navigation: pages::Navigation,
    /// Rows of other pages whose place depends on a live figure, for the quote feed's turns.
    ranked_elsewhere: Vec<InstrumentId>,
    /// The list's other markets while it is in pages: they keep their last price.
    kept_elsewhere: Vec<InstrumentId>,
    synced_focus: Option<String>,
    synced_list: Option<EntryId>,
    /// Markets of the rows drawn this frame, for the quote feed.
    demand: Vec<InstrumentId>,
    pub(crate) columns: Needs,
    pub(crate) sorting: Needs,
    pub(crate) detail_days: u32,
    pub(crate) detail_day: bool,
    pub(crate) detail_month: bool,
    /// The filter box gave up focus this frame, so its Enter must not reach the rows.
    filter_blurred: bool,
}

impl Default for WatchlistSidebarState {
    fn default() -> Self {
        Self {
            selected_list: None,
            preferences: Default::default(),
            look: Look::from_display(&WatchlistDisplaySettings::default()),
            plan: Default::default(),
            day_bars: Default::default(),
            editor: Default::default(),
            pinned: None,
            demand_key: None,
            demand_generation: 0,
            trend_count: 0,
            filter: Filter::default(),
            filter_visible: false,
            focus_filter: false,
            selected_entry: None,
            keys_armed: false,
            group: Default::default(),
            browse: false,
            show_lists: false,
            add_to: None,
            prompt: None,
            prompt_text: String::new(),
            confirm_delete: false,
            import_text: None,
            import_picker: None,
            import_error: None,
            shows_detail: Self::default_shows_detail(),
            stock: stock::Detail::default(),
            company: detail::State::default(),
            detail_demand: None,
            drag: None,
            hidden_logos: Default::default(),
            navigation: Default::default(),
            ranked_elsewhere: Vec::new(),
            kept_elsewhere: Vec::new(),
            synced_focus: None,
            synced_list: None,
            demand: Vec::new(),
            columns: Needs::default(),
            sorting: Needs::default(),
            detail_days: 0,
            detail_day: false,
            detail_month: false,
            filter_blurred: false,
        }
    }
}

impl WatchlistSidebarState {
    /// The detail card stays visible until the user hides it.
    pub(crate) const fn default_shows_detail() -> bool {
        true
    }

    /// The import sheet's file being chosen and read, as the host started it for
    /// [`WatchlistAction::ChooseImportFile`]; its text fills the sheet when it arrives.
    pub fn read_import_file(&mut self, job: Pending<Result<Option<String>, String>>) {
        self.import_picker = Some(job);
    }

    fn detail_item(
        &self,
        list: Option<&Watchlist>,
        input: &WatchlistSidebarInput,
    ) -> Option<WatchlistInstrument> {
        self.pinned
            .clone()
            .or_else(|| {
                let selected = self.selected_entry?;
                list?.instruments().find(|i| i.id == selected).cloned()
            })
            .or_else(|| {
                let id = input.focused_market?;
                Some(WatchlistInstrument::from_market(
                    id.source, &id.symbol, &id.symbol,
                ))
            })
    }

    /// Whether the detail card under the watchlist rows is shown.
    pub fn shows_detail(&self) -> bool {
        self.shows_detail
    }

    /// Sets whether the detail card under the watchlist rows is shown.
    pub fn set_shows_detail(&mut self, shows: bool) {
        self.shows_detail = shows;
    }

    pub fn selected_list_id(&self) -> Option<EntryId> {
        self.selected_list
    }

    /// Restores the tab's saved pick, whether or not its list is here yet.
    pub fn restore_selected_list(&mut self, id: Option<EntryId>) {
        self.selected_list = id;
    }

    pub(crate) fn owns_keys(&self) -> bool {
        self.keys_armed && !self.stock.list_folded
    }

    pub(crate) fn disarm(&mut self) {
        self.keys_armed = false;
        self.group.clear();
    }

    /// Selects a row the person picked, so that Enter and Delete act on it.
    pub fn select_entry(&mut self, id: EntryId) {
        self.group.clear();
        self.selected_entry = Some(id);
        self.keys_armed = true;
    }

    /// Takes the keys back from the rows when a press lands outside `panel`: the person is
    /// working somewhere else, and Delete there is not for a symbol.
    fn disarm_keys_outside(&mut self, ui: &egui::Ui, panel: Rect) {
        let pressed_elsewhere = ui.input(|input| {
            input.pointer.any_pressed()
                && input
                    .pointer
                    .interact_pos()
                    .is_some_and(|pos| !panel.contains(pos))
        });
        if pressed_elsewhere {
            self.disarm();
        }
    }

    pub fn select_list(&mut self, id: EntryId) {
        self.disarm();
        self.selected_list = Some(id);
    }

    /// Opens the "name your watchlist" prompt seeded with a market, for a membership
    /// menu's "New Watchlist…" elsewhere in the app.
    pub fn prompt_new_list_with(&mut self, item: WatchlistInstrument) {
        self.prompt_text.clear();
        self.prompt = Some(PromptKind::NewListWith(Box::new(item)));
    }

    fn open_prompt(&mut self, kind: PromptKind, text: String) {
        self.prompt_text = text;
        self.prompt = Some(kind);
    }

    fn clear_filter(&mut self) {
        self.filter = Filter::default();
    }

    /// The list this window shows: its pick if it exists, else Favorites, else the first. The
    /// pick itself stays as chosen, so a list that is unreadable or not yet synced comes back.
    pub fn shown_list<'a>(&self, lists: &'a [Watchlist]) -> Option<&'a Watchlist> {
        self.selected_list
            .and_then(|id| lists.iter().find(|list| list.id == id))
            .or_else(|| lists.iter().find(|list| list.is_favorites))
            .or_else(|| lists.first())
    }

    /// The markets whose quotes the rows drawn last frame need: nothing for a hidden row,
    /// a collapsed section, a filtered-out row or a portfolio card.
    pub fn quote_demand(&self) -> &[InstrumentId] {
        &self.demand
    }

    pub(crate) fn ranked_elsewhere(&self) -> &[InstrumentId] {
        &self.ranked_elsewhere
    }

    pub(crate) fn kept_elsewhere(&self) -> &[InstrumentId] {
        &self.kept_elsewhere
    }

    /// What the quote feed is asked of a drawn list: prices for the rows on screen, a turn now
    /// and then for the rows of other pages a live sort may bring forward, and nothing but
    /// patience for the rest. Those a filter or a folded section hides are among the rest, or
    /// clearing the filter would show them without the price they had.
    fn note_demand(
        &mut self,
        list: &Watchlist,
        plan: &plan::Plan,
        shown: std::ops::Range<usize>,
        folded: bool,
    ) {
        let pin = self
            .pinned
            .as_ref()
            .filter(|i| self.shows_detail && i.card.is_none())
            .map(|i| &i.instrument);
        let pin_key = pin.map(InstrumentId::key);
        let key = (plan.generation, shown.clone(), pin_key.clone(), folded);
        if self.demand_key.as_ref() == Some(&key) {
            return;
        }
        self.demand_key = Some(key);
        self.demand_generation = self.demand_generation.wrapping_add(1);
        self.demand.clear();
        self.ranked_elsewhere.clear();
        self.kept_elsewhere.clear();
        if !folded {
            for row in &plan.rows[shown.clone()] {
                if let Row::Instrument { item, .. } = row
                    && item.card.is_none()
                {
                    self.demand.push(item.instrument.clone());
                }
            }
        }
        self.trend_count = self.demand.len();
        if let Some(pin) = pin
            && !self.demand.iter().any(|id| Some(id.key()) == pin_key)
        {
            self.demand.push(pin.clone());
        }
        if !folded && plan.live() {
            for (i, row) in plan.rows.iter().enumerate() {
                if !shown.contains(&i)
                    && let Row::Instrument { item, .. } = row
                    && item.card.is_none()
                    && !plan.settled(item.id)
                    && pin_key.as_ref().is_none_or(|k| *k != item.instrument.key())
                {
                    self.ranked_elsewhere.push(item.instrument.clone());
                }
            }
        }
        if !folded && (list.display.pages.enabled || plan.live()) {
            let asked: HashSet<_> = self
                .demand
                .iter()
                .chain(&self.ranked_elsewhere)
                .map(InstrumentId::key)
                .collect();
            self.kept_elsewhere.extend(
                list.instruments()
                    .filter(|item| item.card.is_none() && !asked.contains(&item.instrument.key()))
                    .map(|item| item.instrument.clone()),
            );
        }
    }

    fn clear_demand(&mut self) {
        if self.demand_key.take().is_some() {
            self.demand_generation = self.demand_generation.wrapping_add(1);
        }
        self.demand.clear();
        self.ranked_elsewhere.clear();
        self.kept_elsewhere.clear();
        self.trend_count = 0;
    }

    /// The market whose daily candles the detail card drawn last frame needs, for its volume.
    pub fn detail_demand(&self) -> Option<&InstrumentId> {
        self.detail_demand.as_ref()
    }

    pub(crate) fn drawn_markets(&self) -> &[InstrumentId] {
        &self.demand[..self.trend_count]
    }

    /// A stable walk over other rows. Only the value in the sort column needs a turn.
    pub(crate) fn candidates(&self, start: usize) -> impl Iterator<Item = (usize, &InstrumentId)> {
        let rows = &self.plan.rows;
        let offset = start.min(rows.len());
        rows.iter()
            .enumerate()
            .skip(offset)
            .chain(rows.iter().enumerate().take(offset))
            .filter_map(|(index, row)| match row {
                Row::Instrument { item, .. } if item.card.is_none() => {
                    Some((index, &item.instrument))
                }
                _ => None,
            })
    }

    /// Markets whose month of closes the rows drawn this frame chart; none when the chart is off.
    pub fn trend_demand(&self) -> &[InstrumentId] {
        if self.columns.month {
            &self.demand[..self.trend_count]
        } else {
            &[]
        }
    }

    /// The market the person's highlighted row names, once drawn: what a socket that follows the
    /// focused row streams, and nothing for an unselected or filtered-out row.
    pub fn selected_instrument(&self, list: &Watchlist) -> Option<InstrumentId> {
        let id = self.selected_entry?;
        list.instruments()
            .find(|item| item.id == id)
            .map(|item| item.instrument.clone())
    }

    /// Keeps the highlight on a row of the list as filtered: a filter, a collapsed section or
    /// another list can hide it, and the detail card follows it. A row on another page stays the
    /// one the card is about, since a page turn or a live sort says nothing about what the person
    /// is reading, but Enter and Delete only act on a row that is drawn.
    fn reconcile_selection(&mut self, rows: &[Row], shown: std::ops::Range<usize>) {
        if let Some(id) = self.selected_entry {
            let at = rows
                .iter()
                .position(|row| matches!(row, Row::Instrument { item, .. } if item.id == id));
            if at.is_none() {
                self.selected_entry = None;
            }
            if at.is_none_or(|at| !shown.contains(&at)) {
                self.disarm();
            }
        }
        self.group
            .retain(rows[shown].iter().filter_map(|row| match row {
                Row::Instrument { item, .. } => Some(&item.id),
                _ => None,
            }));
    }

    /// The highlighted row follows the focused chart's market.
    fn sync_selection(&mut self, list: &Watchlist, focused: Option<&InstrumentId>) {
        let key = focused.map(InstrumentId::key);
        if self.synced_focus == key && self.synced_list == Some(list.id) {
            return;
        }
        self.synced_focus = key.clone();
        self.synced_list = Some(list.id);
        let followed = key.and_then(|key| {
            list.instruments()
                .find(|item| item.instrument.key() == key)
                .map(|item| item.id)
        });
        if followed != self.selected_entry {
            self.disarm();
        }
        self.selected_entry = followed;
    }
}

pub fn show(
    ui: &mut egui::Ui,
    state: &mut WatchlistSidebarState,
    input: &WatchlistSidebarInput,
) -> Vec<WatchlistAction> {
    let mut actions = Vec::new();
    if let Some(picker) = &mut state.import_picker {
        match picker.poll() {
            Some(Ok(Some(text))) => state.import_text = Some(text),
            Some(Ok(None)) => {}
            Some(Err(error)) => state.import_error = Some(error),
            None => {}
        }
        if !picker.is_pending() {
            state.import_picker = None;
        }
    }
    ui.spacing_mut().item_spacing.y = 0.0;
    state.columns = Needs::default();
    state.sorting = Needs::default();
    state.detail_days = 0;
    state.detail_day = false;
    state.detail_month = false;
    state.detail_demand = None;
    state.stock.request = None;
    state.filter_blurred = false;
    state.disarm_keys_outside(ui, ui.max_rect());
    let list = state.shown_list(input.lists);

    if let Some(list) = list {
        state.read_look(list);
        state.sync_selection(list, input.focused_market);
    }
    let previous = state.look.clone();
    header(ui, state, input, list, &mut actions);
    let has_detail = state.detail_item(list, input).is_some();
    let folded = has_detail && state.shows_detail && state.stock.list_folded;
    if state.filter_visible && !folded {
        filter_field(ui, state);
    }
    if input.load_failed || list.is_none() {
        state.clear_demand();
    }
    if input.load_failed {
        centered_message(
            ui,
            Icon::Triangle,
            tr!("Watchlists Unavailable"),
            &WatchlistError::PersistenceUnavailable.to_string(),
        );
    } else if let Some(list) = list {
        let mut plan = std::mem::take(&mut state.plan);
        plan.refresh(
            list,
            &state.filter,
            input,
            state.extra_sort(list),
            state.look.list.height(),
        );
        if !folded
            && state.selected_entry.is_some_and(|selected| {
                !plan.rows.iter().any(|row| row.entry_id() == Some(selected))
            })
        {
            state.selected_entry = None;
            state.disarm();
        }
        if has_detail {
            detail::show(ui, state, input, Some(list), &mut actions, folded);
        }
        if folded {
            state.disarm();
            state.note_demand(list, &plan, 0..0, true);
        } else {
            let range = pages::visible(ui, state, list, &plan, &mut actions);
            state.reconcile_selection(&plan.rows, range.clone());
            let drawn = content(ui, state, input, list, &plan, range.clone(), &mut actions);
            let shown = if list.display.pages.enabled {
                range
            } else {
                drawn
            };
            state.note_demand(list, &plan, shown, false);
        }
        state.plan = plan;
        editor::show(ui.ctx(), state, input, list, &mut actions);
        if previous != state.look {
            Arc::make_mut(&mut state.preferences)
                .lists
                .insert(list.id, state.look.clone());
        }
    } else if has_detail && state.shows_detail {
        detail::show(ui, state, input, None, &mut actions, true);
    } else {
        centered_message(
            ui,
            Icon::Watchlist,
            tr!("No Watchlists"),
            tr!("Create a watchlist from the menu above."),
        );
    }
    modals(ui.ctx(), state, input, list, &mut actions);
    actions
}

fn centered_message(ui: &mut egui::Ui, icon: Icon, title: &str, detail: &str) {
    ui.add_space(((ui.available_height() - 170.0) / 2.0).max(24.0));
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
        icons::paint(ui.painter(), rect, icon, theme::text_tertiary());
        ui.add_space(12.0);
        ui.label(
            RichText::new(title)
                .strong()
                .size(16.0)
                .color(theme::text_primary()),
        );
        ui.add_space(5.0);
        ui.add_sized(
            [ui.available_width() - 36.0, 0.0],
            egui::Label::new(
                RichText::new(detail)
                    .size(12.0)
                    .color(ui.visuals().weak_text_color()),
            )
            .wrap()
            .halign(Align::Center),
        );
    });
}

#[cfg(test)]
mod scroll_tests;
#[cfg(test)]
mod tests;
