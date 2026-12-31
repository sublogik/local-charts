//! News as a first-class grid panel: shares the app's live [`NewsHost`] worker and archive with a
//! panel-scoped page id so it never collides with a sidebar or detached News window and never
//! duplicates feed subscriptions.

use super::{PanelAction, PanelView, Snapshots, Wants};
use crate::clock::now_ms;
use crate::host::news::{NewsHost, Saved, Settings};
use crate::i18n::tr;
use crate::model::news::StoryTarget;
use crate::model::panel::Panel;
use crate::model::panel::sleep::Kept;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::WatchlistQuoteCoordinator;
use crate::ui::icons::Icon;
use crate::ui::kit;
use crate::ui::news::{NewsTab, Wish};
use eframe::egui;
use std::sync::atomic::{AtomicU64, Ordering};

/// Persisted News filters/sources on a `PanelKind::News` panel.
pub(in crate::workspace) const NEWS_SETTINGS: &str = "news";

/// Globally unique `NewsHost` page ids for grid panels: clear of tab ids (`1..`), quote owners
/// (`1 << 59`), tab strips (`1 << 60`), portfolio cards (`1 << 61`) and alerts (`1 << 62`).
static NEXT_NEWS_PAGE: AtomicU64 = AtomicU64::new(1 << 58);

fn next_page_id() -> u64 {
    NEXT_NEWS_PAGE.fetch_add(1, Ordering::Relaxed)
}

pub(super) struct NewsPanel {
    tab: NewsTab,
    saved: Saved,
    /// Cloned handle so `release`, `sleep` and `Drop` can always release our page on the host.
    host: Option<NewsHost>,
}

impl NewsPanel {
    pub(super) fn new(panel: &Panel) -> Self {
        let saved: Saved = panel.setting(NEWS_SETTINGS).unwrap_or_default();
        let settings = Settings::from(&saved);
        Self {
            tab: NewsTab::new(next_page_id(), settings),
            saved,
            host: None,
        }
    }
}

impl Drop for NewsPanel {
    fn drop(&mut self) {
        if let Some(host) = &self.host {
            self.tab.sleep(host);
        }
    }
}

impl PanelView for NewsPanel {
    fn wants(&self) -> Wants {
        Wants::default()
    }

    fn show(&mut self, ui: &mut egui::Ui, shots: &Snapshots<'_>) -> Vec<PanelAction> {
        let Some(host) = shots.news else {
            kit::empty_state(
                ui,
                ui.max_rect(),
                Icon::News,
                tr!("News"),
                tr!("News is unavailable here."),
            );
            return Vec::new();
        };
        if self.host.is_none() {
            self.host = Some(host.clone());
        }
        let wish = self.tab.show_embedded(ui, host, shots.news_prices);
        let mut actions = Vec::new();
        let saved = self.tab.saved();
        if saved != self.saved {
            self.saved = saved.clone();
            if let Ok(value) = serde_json::to_value(&saved) {
                actions.push(PanelAction::Keep {
                    key: NEWS_SETTINGS,
                    value,
                });
            }
        }
        if let Some(wish) = wish {
            match wish {
                Wish::Chart(instrument) => {
                    let label = instrument.source.display_symbol(&instrument.symbol);
                    actions.push(PanelAction::Open(WatchlistInstrument::new(
                        instrument,
                        label.clone(),
                        label,
                    )));
                }
                Wish::Finnhub => actions.push(PanelAction::FinnhubSettings),
                Wish::Window | Wish::Dock | Wish::Tab | Wish::Close | Wish::Grid(_) => {}
            }
        }
        actions
    }

    fn release(&mut self, _quotes: &WatchlistQuoteCoordinator) {
        if let Some(host) = &self.host {
            self.tab.sleep(host);
        }
    }

    fn sleep(&mut self, shots: &Snapshots<'_>) -> Kept {
        let host = shots.news.or(self.host.as_ref());
        let rows = host
            .and_then(|host| host.snapshot(self.tab.id()))
            .map(|snap| {
                snap.page
                    .rows
                    .iter()
                    .take(24)
                    .map(|row| vec![row.key.source.label().to_owned(), row.title.to_string()])
                    .collect()
            })
            .unwrap_or_default();
        if let Some(host) = host {
            self.tab.sleep(host);
        }
        Kept {
            at_ms: now_ms(),
            rows,
            ..Kept::default()
        }
    }

    fn wake(&mut self, _kept: Option<&Kept>) {}

    fn is_ready(&mut self, _shots: &Snapshots<'_>, _ctx: &egui::Context) -> bool {
        // `NewsTab` itself preserves its sleeping preview through `View::wake` until live data
        // arrives from `NewsHost`, so let it draw directly on wake.
        true
    }

    fn keep_news(&mut self, host: &NewsHost, now_ms: i64, visible: bool) -> Option<u64> {
        self.tab.rest(host, now_ms, visible);
        Some(self.tab.id())
    }

    fn read_news(&mut self, target: &StoryTarget) -> bool {
        if target.page != self.tab.id() {
            return false;
        }
        self.tab.read(target.clone());
        true
    }
}
