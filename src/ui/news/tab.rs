//! News in a tab: the bar over the page, and when the page is read for.
use super::*;
use crate::host::news::NewsHost;
use crate::ui::kit::bar::{self, Button, Item};
use local_charts_market_core::InstrumentId;
use std::time::Duration;

/// After this long out of sight the page keeps only what it needs to come back.
const REST_MS: i64 = 30_000;

/// What the tab asks of the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Chart(InstrumentId),
    /// Settings ▸ Market Data ▸ Finnhub.
    Finnhub,
    /// A window of its own.
    Window,
    Dock,
    Tab,
    Close,
}

enum Page {
    /// Out of sight, or not seen yet in this run: nothing is read for it.
    Asleep(Option<Box<Kept>>),
    Awake(Box<View>),
}

pub struct NewsTab {
    id: u64,
    page: Page,
    /// As the page stood last, for the next showing and the next launch.
    settings: Settings,
    drawn_ms: i64,
    requested: Option<StoryTarget>,
}

impl NewsTab {
    /// Asks for nothing until it is drawn.
    pub fn new(id: u64, settings: Settings) -> Self {
        Self {
            id,
            page: Page::Asleep(None),
            settings,
            drawn_ms: 0,
            requested: None,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn read(&mut self, target: StoryTarget) {
        // An explicit footer or watchlist choice replaces the previous article.
        if let Page::Asleep(Some(kept)) = &mut self.page {
            kept.reader = None;
        }
        self.requested = Some(target);
    }

    pub fn saved(&self) -> Saved {
        Saved::from(&self.settings)
    }

    /// Hidden and minimized windows release their demand immediately. The
    /// timeout covers a window that stopped drawing without reporting a change.
    pub(crate) fn rest(&mut self, host: &NewsHost, now_ms: i64, visible: bool) {
        if visible && now_ms.saturating_sub(self.drawn_ms) <= REST_MS {
            return;
        }
        self.sleep(host);
    }

    fn sleep(&mut self, host: &NewsHost) {
        if let Page::Awake(_) = &self.page
            && let Page::Awake(view) = std::mem::replace(&mut self.page, Page::Asleep(None))
        {
            let kept = host
                .snapshot(self.id)
                .map(|snapshot| Box::new(view.sleep(&snapshot)));
            self.page = Page::Asleep(kept);
            host.hide(self.id);
        }
    }

    /// `alone` is whether its window holds nothing else.
    pub(crate) fn ui(
        &mut self,
        ui: &mut Ui,
        host: &NewsHost,
        alone: bool,
        can_dock: bool,
        prices: Option<&Prices>,
    ) -> Option<Wish> {
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, theme::background());
        let mut wish = None;
        egui::Panel::top(egui::Id::unique(("news-bar", self.id)))
            .exact_size(bar::HEIGHT)
            .frame(egui::Frame::new())
            .show_separator_line(true)
            .show(ui, |ui| wish = title_bar(ui, alone, can_dock));
        self.body(ui, host, prices).or(wish)
    }

    /// The same page, including the article and its filters, while the chart is in front.
    pub(crate) fn panel(
        &mut self,
        ui: &mut Ui,
        host: &NewsHost,
        prices: Option<&Prices>,
    ) -> Option<Wish> {
        let result = panel_frame(ui, self.id, |ui| self.body(ui, host, prices));
        if result == Some(Wish::Close) {
            self.sleep(host);
        }
        result
    }

    fn body(&mut self, ui: &mut Ui, host: &NewsHost, prices: Option<&Prices>) -> Option<Wish> {
        self.drawn_ms = crate::clock::now_ms();
        let mut wish = None;
        if let Page::Asleep(kept) = &mut self.page {
            let kept = kept.take();
            host.show(self.id, self.settings.clone(), kept.as_deref());
            self.page = Page::Awake(Box::new(match kept {
                Some(kept) => View::wake(self.id, *kept),
                None => View::new(self.id),
            }));
        }
        let Page::Awake(view) = &mut self.page else {
            return wish;
        };
        // Drawn now and then even when nothing moves: the times on it go on, and a page that is
        // not drawn counts as out of sight.
        ui.ctx().request_repaint_after(Duration::from_secs(10));
        let Some(snapshot) = host.snapshot(self.id) else {
            view.wait(ui);
            return wish;
        };
        // A click on another surface may have woken this page. Only its current
        // list is allowed to open the story, never a stale preview from another login.
        if let Some(target) = self.requested.take()
            && target.page == self.id
            && target.audience == snapshot.audience
            && snapshot.page.rows.iter().any(|row| row.key == target.key)
        {
            host.act(self.id, Action::Open(target.key));
        }
        let prices = prices.filter(|_| host.allows_reactions(self.id, &snapshot));
        for action in view.show_with_prices(ui, &snapshot, prices) {
            match action {
                Action::Intent(intent) => match intent {
                    Intent::Browse(link) => {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(link.as_str()))
                    }
                    Intent::Copy(text) => ui.ctx().copy_text(text.to_string()),
                    Intent::LinkSymbol(topic) => {
                        wish = host
                            .around()
                            .linked_instrument(&topic, &snapshot.context)
                            .map(Wish::Chart)
                            .or(wish);
                    }
                    Intent::ConfigureFinnhub => wish = Some(Wish::Finnhub),
                    Intent::Reconnect => host.reconnect(),
                },
                action => host.act(self.id, action),
            }
        }
        if self.settings != snapshot.settings {
            self.settings = snapshot.settings.clone();
        }
        wish
    }
}

fn title_bar(ui: &mut Ui, alone: bool, can_dock: bool) -> Option<Wish> {
    #[derive(Clone, Copy)]
    enum Place {
        Dock,
        Window,
    }
    let mut right: Vec<Item<Place, ()>> = Vec::new();
    if can_dock {
        right.push(Item::Button(
            Button::new("dock", tr!("Dock in sidebar"))
                .icon(Icon::Pin)
                .on_click(Place::Dock),
        ));
    }
    if !alone {
        right.push(Item::Button(
            Button::new("window", tr!("Open in a separate window"))
                .icon(Icon::MacWindow)
                .on_click(Place::Window),
        ));
    }
    let rect = ui.max_rect();
    let clicked = bar::show(ui, &[], &right, |_, (), _, _| {}).pop();
    let ink = theme::text_primary();
    let mark = Rect::from_center_size(rect.left_center() + vec2(22., 0.), vec2(16., 16.));
    icons::paint(ui.painter(), mark, Icon::News, ink);
    let title = kit::galley(
        ui,
        tr!("News"),
        kit::size::BODY,
        kit::MEDIUM,
        ink,
        f32::INFINITY,
    );
    let at = egui::pos2(mark.right() + 8., rect.center().y - title.size().y / 2.);
    ui.painter().galley(at, title, ink);
    clicked.map(|place| match place {
        Place::Dock => Wish::Dock,
        Place::Window => Wish::Window,
    })
}

pub(super) fn panel_frame(
    ui: &mut Ui,
    id: u64,
    mut body: impl FnMut(&mut Ui) -> Option<Wish>,
) -> Option<Wish> {
    use crate::ui::watchlist::frame;
    let title = tr!("News");
    frame::panel(
        ui,
        egui::Id::unique(("news-panel", id)),
        title,
        [420., 320., 720.],
        |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            let mut expand = false;
            let close = frame::head(ui, Icon::News, title, tr!("Close"), "", 25., |ui| {
                expand = icons::button(
                    ui,
                    Icon::ArrowUpRight,
                    25.,
                    theme::text_secondary(),
                    tr!("Open in tab"),
                )
                .clicked();
            });
            if close {
                return Some(Wish::Close);
            }
            kit::panel_divider(ui);
            body(ui).or(expand.then_some(Wish::Tab))
        },
    )
    .unwrap_or(Some(Wish::Close))
}
