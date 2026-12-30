//! The Financials window: one, for whichever stock was last asked about.

use crate::clock::now_ms;
use crate::host::fundamentals::FundamentalsHost;
use crate::i18n::tr;
use crate::model::chart::events::new_york;
use crate::service::watchlist_quotes::{WatchlistQuoteBook, WatchlistQuoteCoordinator};
use crate::ui::fundamentals::financials::{self, FinancialsState, Input, Place};
use degenview_fundamentals::{Part, Priority};
use eframe::egui;
use local_charts_market_core::InstrumentId;
use local_charts_market_core::lock::lock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The quote-demand owner of this window, clear of the tabs', sidebars' and alerts'.
const QUOTE_OWNER: u64 = 1 << 59;

/// How often the open window draws, as a workspace does. Nothing else wakes it for a quote (the
/// coordinator asks the root window), and its quote lease lapses unless it keeps drawing.
const FRAME_EVERY: Duration = Duration::from_millis(250);

/// Asks for `instrument`'s quote while the window draws, and for its next frame.
fn follow_quote(
    ctx: &egui::Context,
    coordinator: &WatchlistQuoteCoordinator,
    instrument: &InstrumentId,
) {
    // Leased: the demand lapses by itself once the window stops drawing.
    coordinator.set_sidebar_demand(QUOTE_OWNER, vec![instrument.clone()], true);
    ctx.request_repaint_after(FRAME_EVERY);
}

/// Where the window gets what it shows.
#[derive(Clone)]
pub(super) struct Sources {
    pub fundamentals: FundamentalsHost,
    pub quotes: WatchlistQuoteBook,
    pub coordinator: WatchlistQuoteCoordinator,
}

#[derive(Default)]
struct Shown {
    instrument: Option<InstrumentId>,
    view: FinancialsState,
}

/// A cheap handle; clones are the same window.
#[derive(Clone, Default)]
pub(super) struct FinancialsWindow {
    shown: Arc<Mutex<Shown>>,
    open_sec: Arc<AtomicBool>,
}

pub(in crate::app) fn viewport_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("degenview-financials")
}

impl FinancialsWindow {
    pub(super) fn is_open(&self) -> bool {
        lock(&self.shown).instrument.is_some()
    }

    /// Shows `instrument`'s financials, bringing the window forward if it is already open. With
    /// no `place` the window stays on the page it was on.
    pub(super) fn open(&self, ctx: &egui::Context, instrument: InstrumentId, place: Option<Place>) {
        let mut shown = lock(&self.shown);
        if shown.instrument.as_ref() != Some(&instrument) {
            shown.view.reset();
            shown.instrument = Some(instrument);
        }
        if let Some(place) = place {
            shown.view.go(place);
        }
        drop(shown);
        ctx.send_viewport_cmd_to(viewport_id(), egui::ViewportCommand::Focus);
        ctx.request_repaint();
    }

    /// Keeps the window up while a stock is chosen. Returns `true` when the user asked to open
    /// SEC EDGAR settings.
    pub(super) fn sync_viewport(
        &self,
        ctx: &egui::Context,
        sources: Option<Sources>,
        desktop: &crate::host::update::desktop::Desktop,
    ) -> bool {
        let open_sec = self.open_sec.swap(false, Ordering::AcqRel);
        let (Some(sources), Some(symbol)) = (
            sources,
            lock(&self.shown)
                .instrument
                .as_ref()
                .map(|instrument| instrument.symbol.clone()),
        ) else {
            desktop.note_viewport_focus(viewport_id(), false);
            return open_sec;
        };
        let builder = crate::ui::window::chrome::branded(
            egui::ViewportBuilder::default()
                .with_title(tr!("{symbol} financials", symbol = symbol))
                .with_inner_size([920.0, 700.0])
                .with_min_inner_size([financials::MIN_WIDTH, 480.0]),
        );
        let window = self.clone();
        let desktop = desktop.clone();
        ctx.show_viewport_deferred(viewport_id(), builder, move |ui, _class| {
            window.show(ui, &sources, &desktop);
        });
        open_sec
    }

    fn show(
        &self,
        ui: &mut egui::Ui,
        sources: &Sources,
        desktop: &crate::host::update::desktop::Desktop,
    ) {
        let mut shown = lock(&self.shown);
        if ui.input(|input| input.viewport().close_requested()) {
            shown.instrument = None;
            desktop.note_viewport_focus(ui.ctx().viewport_id(), false);
            return;
        }
        let focused = ui.input(|input| {
            input.viewport().focused == Some(true) && input.viewport().minimized != Some(true)
        });
        desktop.note_viewport_focus(ui.ctx().viewport_id(), focused);
        let Shown { instrument, view } = &mut *shown;
        let Some(instrument) = instrument else {
            return;
        };
        let snapshot = sources.fundamentals.view(
            ui.ctx(),
            instrument,
            &[Part::Actions, Part::Filings, Part::Facts],
            Priority::Interactive,
        );
        follow_quote(ui.ctx(), &sources.coordinator, instrument);
        let price = sources
            .quotes
            .get(instrument)
            .and_then(|quote| quote.shown().last)
            .map(|last| (last, "USD"));
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(crate::ui::theme::chrome())
                    .inner_margin(egui::Margin::same(20)),
            )
            .show(ui, |ui| {
                if let Some(snapshot) = &snapshot {
                    let input = Input {
                        symbol: &instrument.symbol,
                        snapshot,
                        price,
                        today: new_york(now_ms()).0,
                    };
                    if financials::show(ui, view, &input) == Some(financials::Asked::SecSettings) {
                        self.open_sec.store(true, Ordering::Release);
                        ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                    }
                }
            });
    }
}

#[cfg(test)]
mod tests;
