//! Local preferences for symbol discovery. Source IDs, never credentials, belong here.
//! Preferences are independent of charts, watchlists and provider configuration.

use super::{SymbolPicker, search};
use crate::i18n::tr;
use crate::service::{equity_access, ibkr};
use crate::store::{SharedStore, Store};
use crate::ui::{kit, theme};
use eframe::egui::{self, Rect, Ui, Vec2, pos2, vec2};
use local_charts_market_core::DataSource;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const KEY: &str = "symbolPicker.feeds";
// Also refresh open pickers in other windows, without a per-frame store read.
static REVISION: AtomicU64 = AtomicU64::new(0);

/// Individual choices override automatic discovery, including a new connection made later.
/// A provider slug is stable across releases and an unknown one survives the next edit.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
struct Preferences {
    all: Option<bool>,
    /// Absent means use a configured broker. An empty slug explicitly
    /// chooses the ordinary ranking even after a broker has connected.
    preferred: Option<String>,
    fallbacks: Vec<String>,
    preload_ibkr: Option<bool>,
    overrides: BTreeMap<String, bool>,
}

#[derive(Clone, Copy)]
pub(super) enum Change {
    Set(DataSource, bool),
    Priority(usize, Option<DataSource>),
    Preload(bool),
    All(bool),
    Restore,
}

#[derive(Default)]
pub(in crate::ui) struct Feeds {
    preferences: Preferences,
    recommended: Vec<DataSource>,
    default_broker: Option<DataSource>,
    pub(in crate::ui) visible: Arc<[DataSource]>,
    pub(in crate::ui) editing: bool,
    revision: u64,
    failed: bool,
}

impl Preferences {
    fn order(&self, default: Option<DataSource>) -> impl Iterator<Item = &str> {
        self.preferred
            .as_deref()
            .or_else(|| default.map(|s| s.watchlist_slug()))
            .filter(|slug| !slug.is_empty())
            .into_iter()
            .chain(self.fallbacks.iter().map(String::as_str))
            .take(3)
    }

    fn set_order(&mut self, mut order: Vec<String>) {
        self.fallbacks = order.split_off(order.len().min(1));
        self.preferred = Some(order.pop().unwrap_or_default());
    }
}

impl Feeds {
    pub(in crate::ui) fn load(store: &Store, active: Option<DataSource>) -> Self {
        let revision = REVISION.load(Ordering::Acquire);
        let saved_gateway = store
            .setting::<ibkr::Connection>(ibkr::CONNECTION_KEY)
            .is_some();
        let recommended = candidates()
            .filter(|&source| {
                Some(source) == active
                    || match source {
                        DataSource::Ibkr => {
                            crate::paths::IBKR_START
                                || saved_gateway
                                || ibkr::activity().connections > 0
                        }
                        DataSource::Yahoo
                        | DataSource::Binance
                        | DataSource::Coinbase
                        | DataSource::Polymarket
                        | DataSource::Kalshi
                        | DataSource::DxFeed
                        | DataSource::MetaTrader => true,
                        // Read cached configuration flags only. Never probe an account here.
                        _ => equity_access::configured(source) == Some(true),
                    }
            })
            .collect();
        let mut feeds = Self {
            recommended,
            default_broker: (saved_gateway || ibkr::activity().connections > 0)
                .then_some(DataSource::Ibkr),
            revision,
            ..Self::default()
        };
        feeds.read(store);
        feeds
    }

    fn read(&mut self, store: &Store) {
        match store.setting_strict::<Preferences>(KEY) {
            Ok(value) => {
                self.failed = false;
                self.preferences = value.unwrap_or_default();
                self.refresh();
            }
            Err(_) => self.failed = true,
        }
    }

    fn refresh(&mut self) {
        self.visible = candidates()
            .filter(|source| {
                self.preferences
                    .overrides
                    .get(source.watchlist_slug())
                    .copied()
                    .or(self.preferences.all)
                    .unwrap_or_else(|| self.recommended.contains(source))
            })
            .collect();
    }

    fn preload_enabled(&self) -> bool {
        !self.failed
            && self.contains(DataSource::Ibkr)
            && self
                .preferences
                .preload_ibkr
                .unwrap_or_else(|| self.preferred() == Some(DataSource::Ibkr))
    }

    pub(in crate::ui) fn preferred(&self) -> Option<DataSource> {
        self.order()[0]
    }

    pub(super) fn order(&self) -> [Option<DataSource>; 3] {
        let mut result = [None; 3];
        let mut index = 0;
        for slug in self.preferences.order(self.default_broker) {
            if let Some(&source) = self.visible.iter().find(|s| s.watchlist_slug() == slug)
                && !result.contains(&Some(source))
                && index < result.len()
            {
                result[index] = Some(source);
                index += 1;
            }
        }
        result
    }

    pub(in crate::ui) fn contains(&self, source: DataSource) -> bool {
        // Locally created series and typed formulas are not external providers.
        matches!(source, DataSource::Custom | DataSource::Formula) || self.visible.contains(&source)
    }

    pub(in crate::ui) fn changed_elsewhere(&mut self, shared: &SharedStore) -> bool {
        let revision = REVISION.load(Ordering::Acquire);
        if self.revision == revision {
            return false;
        }
        let Ok(store) = shared.lock() else {
            return false;
        };
        let before = self.visible.clone();
        let old_preference = self.order();
        self.read(&store);
        self.revision = revision;
        self.visible != before || self.order() != old_preference
    }

    pub(super) fn save(&mut self, shared: &SharedStore, change: Change) -> bool {
        let Ok(store) = shared.lock() else {
            self.failed = true;
            return false;
        };
        let result: rusqlite::Result<Preferences> = store.in_transaction(|| {
            let next = match change {
                Change::Restore => {
                    store.remove_setting(KEY)?;
                    return Ok(Preferences::default());
                }
                Change::All(all) => {
                    let mut edited = store
                        .setting_strict::<Preferences>(KEY)?
                        .unwrap_or_default();
                    edited.all = Some(all);
                    edited.overrides.clear();
                    if !all {
                        edited.set_order(Vec::new());
                    }
                    edited
                }
                Change::Preload(on) => {
                    let mut edited = store
                        .setting_strict::<Preferences>(KEY)?
                        .unwrap_or_default();
                    edited.preload_ibkr = Some(on);
                    edited
                }
                Change::Priority(index, source) => {
                    let mut edited = store
                        .setting_strict::<Preferences>(KEY)?
                        .unwrap_or_default();
                    let mut order: Vec<_> = edited
                        .order(self.default_broker)
                        .map(str::to_owned)
                        .collect();
                    if let Some(source) = source {
                        let slug = source.watchlist_slug().to_owned();
                        edited.overrides.insert(slug.clone(), true);
                        if let Some(previous) = order.iter().position(|name| *name == slug) {
                            if index < order.len() {
                                order.swap(index, previous);
                            }
                        } else if let Some(slot) = order.get_mut(index) {
                            *slot = slug;
                        } else if index == order.len() {
                            order.push(slug);
                        }
                    } else if index == 0 {
                        order.clear();
                    } else if index < order.len() {
                        order.remove(index);
                    }
                    edited.set_order(order);
                    edited
                }
                Change::Set(source, shown) => {
                    let mut edited = store
                        .setting_strict::<Preferences>(KEY)?
                        .unwrap_or_default();
                    if !shown
                        && edited
                            .order(self.default_broker)
                            .any(|s| s == source.watchlist_slug())
                    {
                        let kept = edited
                            .order(self.default_broker)
                            .filter(|s| *s != source.watchlist_slug())
                            .map(str::to_owned)
                            .collect();
                        edited.set_order(kept);
                    }
                    edited
                        .overrides
                        .insert(source.watchlist_slug().to_owned(), shown);
                    edited
                }
            };
            store.set_setting(KEY, &next)?;
            Ok(next)
        });
        self.failed = result.is_err();
        let Ok(next) = result else { return false };
        self.preferences = next;
        self.refresh();
        self.revision = REVISION.fetch_add(1, Ordering::AcqRel) + 1;
        true
    }
}

fn candidates() -> impl Iterator<Item = DataSource> {
    search::PROVIDERS
        .into_iter()
        .chain(search::PREDICTION_PROVIDERS)
        .filter(|source| search::offered(*source))
}

impl SymbolPicker {
    /// Drop transient choices, never the chart, recents, or the query being edited.
    pub(super) fn feeds_changed(&mut self) {
        self.home = Default::default();
        self.cancel_selection();
        if self.venue.is_some_and(|venue| !self.feeds.contains(venue)) {
            self.venue = None;
        }
        if self
            .options
            .source()
            .is_some_and(|source| !self.feeds.contains(source))
        {
            self.options.close();
            self.query.clear();
        }
        self.ticked = None;
        self.pick_needs_credentials = None;
        self.highlight = 0;
        self.highlighted = None;
        self.caches.names = self.caches.names.reopened();
        self.search.set_visible(self.feeds.visible.clone());
    }
}

impl Feeds {
    /// A second page in the existing modal keeps the list usable at compact widths.
    pub(in crate::ui) fn page(&mut self, ui: &mut Ui, full: Rect, store: &SharedStore) -> bool {
        let mut area = ui.new_child(egui::UiBuilder::new().max_rect(full.shrink(20.0)));
        let ui = &mut area;
        ui.set_clip_rect(full.shrink(12.0));
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        let mut sources: Vec<_> = candidates().collect();
        sources.sort_by_key(|source| source.display_name().to_ascii_lowercase());
        let mut change = None;
        ui.horizontal(|ui| {
            ui.label(kit::text(
                tr!("Search feeds"),
                kit::size::TITLE2,
                kit::SEMIBOLD,
                theme::text_primary(),
            ));
            ui.label(kit::text(
                format!("{} / {}", self.visible.len(), sources.len()),
                kit::size::BODY,
                kit::MEDIUM,
                theme::text_secondary(),
            ));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::neutral_button(ui, tr!("Done"), true, true, false, 72.).clicked() {
                    self.editing = false;
                }
            });
        });
        ui.label(kit::text(
            tr!("Choose which feeds to search. Type a prefix like IBKR:NVDA to use a hidden feed once. Your charts and watchlists stay unchanged."),
            kit::size::BODY, kit::REGULAR, theme::text_secondary(),
        ));
        let order = self.order();
        let providers: Vec<_> = sources
            .iter()
            .copied()
            .filter(|s| !search::PREDICTION_PROVIDERS.contains(s))
            .collect();
        let labels = [tr!("Primary feed"), tr!("Fallback 1"), tr!("Fallback 2")];
        ui.columns(3, |columns| {
            for (index, (&selected, label)) in order.iter().zip(labels).enumerate() {
                let enabled = index == 0 || order[index - 1].is_some();
                let mut names = vec![
                    if index == 0 {
                        tr!("Best match")
                    } else {
                        tr!("None")
                    }
                    .to_owned(),
                ];
                names.extend(providers.iter().map(|s| s.display_name().to_owned()));
                let current = providers
                    .iter()
                    .position(|&s| Some(s) == selected)
                    .map_or(0, |i| i + 1);
                columns[index].push_id(("priority", index), |ui| {
                    ui.vertical(|ui| {
                        let color = if enabled {
                            theme::text_primary()
                        } else {
                            theme::text_secondary()
                        };
                        ui.label(kit::text(label, kit::size::BODY, kit::MEDIUM, color));
                        if let Some(choice) = kit::menu_picker_field(
                            ui,
                            ui.available_width(),
                            &names,
                            current,
                            enabled,
                        ) {
                            change = Some(Change::Priority(
                                index,
                                choice.checked_sub(1).map(|i| providers[i]),
                            ));
                        }
                    });
                });
            }
        });
        ui.label(kit::text(
            tr!("Enter uses the first exact match in this order. Click any result to override it."),
            kit::size::BODY,
            kit::REGULAR,
            theme::text_secondary(),
        ));
        ui.horizontal_wrapped(|ui| {
            if kit::push_button(
                ui,
                None,
                tr!("Show all"),
                self.visible.len() < sources.len(),
            )
            .clicked()
            {
                change = Some(Change::All(true));
            }
            if kit::push_button(ui, None, tr!("Hide all"), !self.visible.is_empty()).clicked() {
                change = Some(Change::All(false));
            }
            if kit::push_button(
                ui,
                None,
                tr!("Restore defaults"),
                self.failed || self.preferences != Preferences::default(),
            )
            .clicked()
            {
                change = Some(Change::Restore);
            }
            if self.contains(DataSource::Ibkr) {
                ui.add_space(10.);
                ui.label(kit::text(tr!("Preload IBKR tickers"), kit::size::BODY, kit::MEDIUM, theme::text_primary()));
                let mut on = self.preload_enabled();
                if kit::switch(ui, &mut on, tr!("Preload IBKR tickers"))
                    .on_hover_text(tr!("Look up recent and popular stocks while connected and idle. This uses no quote subscriptions."))
                    .clicked()
                {
                    change = Some(Change::Preload(on));
                }
            }
        });
        if self.failed {
            ui.label(kit::text(
                tr!("Could not access saved feed preferences. Try again."),
                kit::size::BODY,
                kit::MEDIUM,
                theme::down(),
            ));
        }
        kit::panel_divider(ui);
        kit::scroll::keep_bars_visible(ui);
        egui::ScrollArea::vertical()
            .id_salt("search_feeds")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let count = if ui.available_width() >= 782. { 3 } else { 2 };
                ui.spacing_mut().item_spacing.x = 24.0;
                ui.columns(count, |columns| {
                    for (i, col) in columns.iter_mut().enumerate() {
                        col.spacing_mut().item_spacing.y = 0.;
                        for &source in sources.iter().skip(i).step_by(count) {
                            let enabled = self.contains(source);
                            if feed_row(col, source, enabled) {
                                change = Some(Change::Set(source, !enabled));
                            }
                        }
                    }
                });
            });
        if let Some(change) = change {
            ui.ctx().request_repaint();
            return self.save(store, change);
        }
        false
    }
}

fn feed_row(ui: &mut Ui, source: DataSource, enabled: bool) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 35.), egui::Sense::click());
    let response = crate::ui::accessibility::label(response, source.display_name())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect.shrink2(vec2(0., 2.)), 6., theme::ink(13));
    }
    let middle = rect.center().y;
    let mark = Rect::from_center_size(pos2(rect.left() + 18., middle), Vec2::splat(18.));
    kit::source_logo::paint(ui, source, mark);
    let switch = Rect::from_center_size(pos2(rect.right() - 24., middle), vec2(32., 18.));
    let progress = ui.ctx().animate_bool(response.id, enabled);
    kit::paint_switch(ui.painter(), switch, progress, false);
    let x = mark.right() + 10.;
    let color = if enabled {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    let label = kit::galley(
        ui,
        source.display_name(),
        kit::size::BODY,
        kit::MEDIUM,
        color,
        switch.left() - x - 8.,
    );
    ui.painter()
        .galley(pos2(x, middle - label.size().y / 2.), label, color);
    response.clicked()
}

// A single process-wide pause covers open pickers in secondary windows.
// The app tick polls at most once a second while no provider is connected.
static PAUSE_UNTIL: AtomicU64 = AtomicU64::new(0);

fn elapsed_ms() -> u64 {
    static START: std::sync::LazyLock<std::time::Instant> =
        std::sync::LazyLock::new(std::time::Instant::now);
    START.elapsed().as_millis() as u64
}

pub(super) fn pause_preload() {
    PAUSE_UNTIL.store(elapsed_ms() + 1800, Ordering::Release);
}

fn idle() -> bool {
    elapsed_ms() >= PAUSE_UNTIL.load(Ordering::Acquire)
}

/// Warm just a short list once per live connection. No credentials,
/// portfolios, search history or prices are acquired by this worker.
#[derive(Default)]
pub(crate) struct Preload {
    due: u64,
    connection: Option<(u64, u64)>,
    queue: std::collections::VecDeque<String>,
    running: Option<crate::service::work_queue::Pending<bool>>,
}

fn warm_list(recents: &[super::RecentMarket]) -> std::collections::VecDeque<String> {
    use local_charts_market_core::market::well_known;
    let mut tickers = std::collections::VecDeque::new();
    for ticker in recents
        .iter()
        .filter(|recent| {
            recent.source == DataSource::Ibkr && recent.source.is_us_stock(&recent.full_symbol)
        })
        .map(|r| r.full_symbol.as_str())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 10
                && s.bytes().all(|b| b.is_ascii_alphabetic() || b == b'.')
        })
        .take(6)
        .chain(
            well_known::STOCKS
                .iter()
                .take(6)
                .chain(well_known::ETFS.iter().take(2))
                .map(|s| s.ticker),
        )
    {
        let ticker = ticker.to_ascii_uppercase();
        if !tickers.contains(&ticker) {
            tickers.push_back(ticker);
        }
    }
    tickers
}

impl Preload {
    pub(crate) fn tick(&mut self, shared: &SharedStore) {
        let now = elapsed_ms();
        if now < self.due || !idle() {
            return;
        }
        self.due = now + 1100;
        let Some(connection) = ibkr::connected_generation() else {
            return;
        };
        let revision = REVISION.load(Ordering::Acquire);
        if self.connection != Some((connection, revision)) {
            let Ok(store) = shared.try_lock() else {
                return;
            };
            let feeds = Feeds::load(&store, None);
            self.connection = Some((connection, revision));
            self.queue.clear();
            self.running = None;
            if feeds.preload_enabled() {
                self.queue = warm_list(&super::recents::load_recents(&store));
            }
        }
        if let Some(active) = &mut self.running {
            let Some(completed) = active.poll_or(|| true) else {
                return;
            };
            self.running = None;
            if completed {
                self.queue.pop_front();
            }
        }
        if self.queue.is_empty() || !ibkr::search_state().1.is_zero() {
            return;
        }
        let ticker = self.queue.front().unwrap().clone();
        self.running = Some(crate::service::work_queue::start_search(
            DataSource::Ibkr,
            None,
            move || {
                if !idle()
                    || revision != REVISION.load(Ordering::Acquire)
                    || ibkr::connected_generation() != Some(connection)
                    || !ibkr::search_state().1.is_zero()
                {
                    return false;
                }
                if !matches!(ibkr::cached_symbols(&ticker), Some((_, true))) {
                    let _ = crate::service::search(DataSource::Ibkr, &ticker);
                }
                true
            },
        ));
    }
}
