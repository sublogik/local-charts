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
    overrides: BTreeMap<String, bool>,
}

#[derive(Clone, Copy)]
pub(super) enum Change {
    Set(DataSource, bool),
    All(bool),
    Restore,
}

#[derive(Default)]
pub(in crate::ui) struct Feeds {
    preferences: Preferences,
    recommended: Vec<DataSource>,
    pub(in crate::ui) visible: Arc<[DataSource]>,
    pub(in crate::ui) editing: bool,
    revision: u64,
    failed: bool,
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
        self.read(&store);
        self.revision = revision;
        self.visible != before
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
                Change::All(all) => Preferences {
                    all: Some(all),
                    ..Preferences::default()
                },
                Change::Set(source, shown) => {
                    let mut edited = store
                        .setting_strict::<Preferences>(KEY)?
                        .unwrap_or_default();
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
        self.pending_future = None;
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
                let rows = sources.len().div_ceil(count);
                ui.spacing_mut().item_spacing.x = 24.0;
                ui.columns(count, |columns| {
                    for (col, group) in columns.iter_mut().zip(sources.chunks(rows)) {
                        col.spacing_mut().item_spacing.y = 0.;
                        for &source in group {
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
        ui.allocate_exact_size(vec2(ui.available_width(), 39.), egui::Sense::click());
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
