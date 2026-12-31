//! The screener as a panel: a screener of its own, with its own screen and results. The app's one
//! screener, its dock and its tab know nothing of it.
//!
//! It never starts a scan by itself. Out of view its scan stops, and once asleep its results are a
//! table of what they were until the person runs it again.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::model::panel::Panel;
use crate::model::panel::sleep::Kept;
use crate::model::screener::Preferences;
use crate::model::screener::place::Place;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::store::SharedStore;
use crate::store::watchlist::WatchlistStore;
use crate::ui::workspace::screener::Spot;
use crate::workspace::screener::{How, Outcome, Request, Screener, Seat};
use eframe::egui;
use std::sync::{Arc, Mutex};

/// The screen chosen in it.
const SCREEN: &str = "screen";

pub(super) struct ScreenerPanel {
    screener: Screener,
    asleep: bool,
    /// What its layout has of it. None until it is first drawn and has read that.
    kept: Option<Preferences>,
}

impl ScreenerPanel {
    pub(super) fn new(
        panel: &Panel,
        store: SharedStore,
        watchlist: Arc<Mutex<WatchlistStore>>,
    ) -> Self {
        let screener = Screener::for_panel(store, watchlist, panel.setting(SCREEN));
        Self {
            screener,
            asleep: false,
            kept: None,
        }
    }
}

impl PanelView for ScreenerPanel {
    fn wants(&self) -> Wants {
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let outcome = self.screener.show(
            ui,
            Seat {
                spot: Spot {
                    place: Place::Docked,
                    in_panel: true,
                    ..Spot::default()
                },
                quiet: !shots.keys,
                follow: shots.linked,
                feed: shots.market.map(|market| market.source),
                ..Seat::default()
            },
        );
        let mut asked = Vec::new();
        let choices = self.screener.choices();
        // The first frame reads what there was: nothing of that is a choice made now.
        let before = self.kept.replace(choices.clone());
        if before.is_some_and(|before| before != choices)
            && let Ok(value) = serde_json::to_value(&choices)
        {
            asked.push(PanelAction::Keep { key: SCREEN, value });
        }
        match outcome {
            Some(Outcome::Ask(Request::Open(pick))) => asked.push(match pick.how {
                How::Show | How::Browse => PanelAction::Open(pick.item),
                How::NewTab => PanelAction::OpenInNewTab(pick.item),
                How::Add => PanelAction::AddChart(pick.item),
            }),
            Some(Outcome::Ask(Request::SecSettings)) => asked.push(PanelAction::SecSettings),
            // The places are the slot's to change, and its bar has the controls.
            Some(
                Outcome::Ask(
                    Request::Toggle { .. }
                    | Request::OpenTab { .. }
                    | Request::Move(_)
                    | Request::Connect(_),
                )
                | Outcome::Close
                | Outcome::Release,
            )
            | None => {}
        }
        asked
    }

    fn release(&mut self, _quotes: &WatchlistQuoteCoordinator) {
        self.screener.stop();
    }

    fn sleep(&mut self, _shots: &Snapshots<'_>) -> Kept {
        self.asleep = true;
        self.screener.give_up_results()
    }

    fn wake(&mut self, kept: Option<&Kept>) {
        // With no results to go back to there is nothing to wait for.
        self.asleep = kept.is_some_and(|kept| !kept.rows.is_empty());
    }

    fn is_ready(&mut self, _shots: &Snapshots<'_>, _ctx: &egui::Context) -> bool {
        !self.asleep
    }

    fn waits_to_run(&self) -> bool {
        true
    }

    fn run(&mut self, ctx: &egui::Context) {
        self.asleep = false;
        self.screener.run(ctx);
    }
}
