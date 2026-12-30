//! The watchlist as a panel: the sidebar's view with a list and a card of its own.

use super::{PanelAction, PanelView, Snapshots, Wants, quote_owner};
use crate::clock::now_ms;
use crate::i18n::tr;
use crate::model::panel::Panel;
use crate::model::panel::sleep::Kept;
use crate::model::watchlist::EntryId;
use crate::model::watchlist::quote::{MISSING, market_price_text, percent_text};
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::watchlist::sidebar::WatchlistAction;
use crate::workspace::watchlist::WatchlistPane;
use eframe::egui;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::lock::lock;
use std::time::{Duration, Instant};

/// The list shown, and whether the card under the rows is.
const LIST: &str = "list";
const DETAIL: &str = "detail";

/// How long prices may take before the rows are drawn without them.
const PATIENCE: Duration = Duration::from_secs(1);

pub(super) struct WatchlistPanel {
    pane: WatchlistPane,
    owner: u64,
    /// The rows it last drew, asked for at once when it wakes.
    wanted: Vec<InstrumentId>,
    selected: Option<InstrumentId>,
    woke: Option<Instant>,
    /// Chosen in it, and kept through its sleep.
    list: Option<EntryId>,
    detail: bool,
}

impl WatchlistPanel {
    pub(super) fn new(panel: &Panel) -> Self {
        let list = panel.setting(LIST);
        // A slot is seldom as tall as the sidebar.
        let detail = panel.setting(DETAIL).unwrap_or(false);
        Self {
            pane: pane(list, detail),
            owner: quote_owner(),
            wanted: Vec::new(),
            selected: None,
            woke: None,
            list,
            detail,
        }
    }
}

fn pane(list: Option<EntryId>, detail: bool) -> WatchlistPane {
    let mut pane = WatchlistPane::default();
    pane.restore_selected_list(list);
    pane.set_shows_detail(detail);
    pane
}

impl PanelView for WatchlistPanel {
    fn wants(&self) -> Wants {
        let page = if self.wanted.is_empty() {
            self.pane.wanted_quotes()
        } else {
            &self.wanted
        };
        Wants {
            quotes: page.to_vec(),
            focus: self.selected.clone(),
        }
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let ctx = ui.ctx().clone();
        let drawn = self.pane.draw(ui, &ctx, shots, self.owner);
        self.wanted.clear();
        self.selected = drawn.selected;
        let mut asked = Vec::new();
        let mut edits = Vec::new();
        for action in drawn.actions {
            match action {
                WatchlistAction::Open(item) => asked.push(PanelAction::Open(item)),
                WatchlistAction::AddChart(item) => asked.push(PanelAction::AddChart(item)),
                WatchlistAction::OpenInNewTab(item) => asked.push(PanelAction::OpenInNewTab(item)),
                edit => edits.push(edit),
            }
        }
        if !edits.is_empty() {
            asked.push(PanelAction::Lists(edits));
        }
        let messages = drawn.messages.into_iter();
        asked.extend(messages.map(|(text, error)| PanelAction::Say(text, error)));
        let list = self.pane.selected_list_id();
        if list != std::mem::replace(&mut self.list, list) {
            asked.push(PanelAction::Keep {
                key: LIST,
                value: serde_json::json!(list),
            });
        }
        let detail = self.pane.shows_detail();
        if detail != std::mem::replace(&mut self.detail, detail) {
            asked.push(PanelAction::Keep {
                key: DETAIL,
                value: serde_json::json!(detail),
            });
        }
        asked
    }

    fn release(&mut self, quotes: &WatchlistQuoteCoordinator) {
        self.pane.release_keys();
        self.pane.forget_demand();
        quotes.release(self.owner);
    }

    fn sleep(&mut self, shots: &Snapshots<'_>) -> Kept {
        let at_ms = now_ms();
        // A second sleep while waiting for prices keeps the same page.
        if self.wanted.is_empty() {
            self.wanted = self.pane.wanted_quotes().to_vec();
        }
        let rows = self
            .wanted
            .iter()
            .map(|market| {
                let quote = shots.quotes.get_at_chart(market, at_ms);
                let last = quote
                    .as_ref()
                    .and_then(|quote| quote.shown().last)
                    .map_or_else(
                        || MISSING.to_owned(),
                        |last| market_price_text(market.source, &market.symbol, last),
                    );
                vec![
                    market.source.display_symbol(&market.symbol),
                    last,
                    percent_text(quote.as_ref(), Some(market.source)),
                ]
            })
            .collect();
        let kept = Kept {
            at_ms,
            columns: vec![
                tr!("Symbol").to_owned(),
                tr!("Last").to_owned(),
                tr!("Change").to_owned(),
            ],
            rows,
            selection: self
                .pane
                .selected_entry()
                .and_then(|entry| serde_json::to_string(&entry).ok()),
            ..Kept::default()
        };
        self.pane = pane(self.list, self.detail);
        // Its rows come back with the names it asked for, not with what it knew of them.
        self.wanted.shrink_to_fit();
        kept
    }

    fn wake(&mut self, kept: Option<&Kept>) {
        self.woke = Some(Instant::now());
        let selection = kept
            .and_then(|kept| kept.selection.as_deref())
            .and_then(|entry| serde_json::from_str(entry).ok());
        self.pane.select_entry(selection);
    }

    fn is_ready(&mut self, shots: &Snapshots<'_>, _ctx: &egui::Context) -> bool {
        self.wanted
            .iter()
            .any(|market| shots.quotes.get(market).is_some())
            || self.wanted.is_empty()
            || self.woke.is_none_or(|woke| woke.elapsed() >= PATIENCE)
            || lock(shots.watchlist).lists().is_empty()
    }

    fn quote_owner(&self) -> Option<u64> {
        Some(self.owner)
    }

    fn lists(&mut self) -> Option<&mut WatchlistPane> {
        Some(&mut self.pane)
    }
}
