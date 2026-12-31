//! News in a tab: the bar over the page, and when the page is read for.
use super::*;
use crate::host::news::NewsHost;
use crate::model::panel::RightSlotSpan;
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
    /// Open or update News in the right-hand slot(s) of a multi-row grid (`None` restores charts).
    Grid(Option<RightSlotSpan>),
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

    pub(crate) fn sleep(&mut self, host: &NewsHost) {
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

    /// The docked sidebar News panel, optionally offering right-hand grid placement when the
    /// owning chart tab has two stacked right-hand rows (such as a ten-chart 5×2 grid).
    pub(crate) fn panel_with_grid(
        &mut self,
        ui: &mut Ui,
        host: &NewsHost,
        prices: Option<&Prices>,
        grid_news: Option<Option<RightSlotSpan>>,
    ) -> Option<Wish> {
        let result = panel_frame(ui, self.id, grid_news, |ui| self.body(ui, host, prices));
        if matches!(result, Some(Wish::Close | Wish::Grid(_))) {
            self.sleep(host);
        }
        result
    }

    /// Draws the News body embedded directly inside a grid panel slot without a tab bar or
    /// right-side panel frame.
    pub(crate) fn show_embedded(
        &mut self,
        ui: &mut Ui,
        host: &NewsHost,
        prices: Option<&Prices>,
    ) -> Option<Wish> {
        self.body(ui, host, prices)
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

fn panel_contents(
    ui: &mut Ui,
    grid_news: Option<Option<RightSlotSpan>>,
    mut body: impl FnMut(&mut Ui) -> Option<Wish>,
) -> Option<Wish> {
    use crate::ui::watchlist::frame;
    let title = tr!("News");
    ui.spacing_mut().item_spacing.y = 0.;
    let mut header_wish = None;
    let close = frame::head(ui, Icon::News, title, tr!("Close"), "", 25., |ui| {
        if icons::button(
            ui,
            Icon::ArrowUpRight,
            25.,
            theme::text_secondary(),
            tr!("Open in tab"),
        )
        .clicked()
        {
            header_wish = Some(Wish::Tab);
        }
        if let Some(active) = grid_news {
            let trigger = icons::button(
                ui,
                Icon::ChartGrid,
                25.,
                if active.is_some() {
                    theme::text_primary()
                } else {
                    theme::text_secondary()
                },
                tr!("Open News in grid"),
            );
            let top = tr!("Top-right slot");
            let both = tr!("Both right-hand slots");
            let restore = tr!("Restore original charts");
            let labels: &[&str] = if active.is_some() {
                &[top, both, restore]
            } else {
                &[top, both]
            };
            if let Some(picked) = kit::fitted_menu(
                ui,
                &trigger,
                egui::RectAlign::BOTTOM_END,
                labels,
                |ui| {
                    let mut pick = None;
                    if kit::menu_row(
                        ui,
                        kit::MenuRow {
                            icon: Some(Icon::News),
                            checked: active == Some(RightSlotSpan::TopRight),
                            ..kit::MenuRow::new(top)
                        },
                    )
                    .clicked()
                    {
                        pick = Some(Wish::Grid(Some(RightSlotSpan::TopRight)));
                        ui.close();
                    }
                    if kit::menu_row(
                        ui,
                        kit::MenuRow {
                            icon: Some(Icon::News),
                            checked: active == Some(RightSlotSpan::BothRight),
                            ..kit::MenuRow::new(both)
                        },
                    )
                    .clicked()
                    {
                        pick = Some(Wish::Grid(Some(RightSlotSpan::BothRight)));
                        ui.close();
                    }
                    if active.is_some() {
                        kit::menu_separator(ui);
                        if kit::menu_item(ui, Icon::ResetView, restore, true, false) {
                            pick = Some(Wish::Grid(None));
                            ui.close();
                        }
                    }
                    pick
                },
            )
            .flatten()
            {
                header_wish = Some(picked);
            }
        }
    });
    if close {
        return Some(Wish::Close);
    }
    kit::panel_divider(ui);
    body(ui).or(header_wish)
}

pub(super) fn panel_frame(
    ui: &mut Ui,
    id: u64,
    grid_news: Option<Option<RightSlotSpan>>,
    mut body: impl FnMut(&mut Ui) -> Option<Wish>,
) -> Option<Wish> {
    use crate::ui::watchlist::frame::{self, Outcome};
    match frame::panel(
        ui,
        egui::Id::unique(("news-panel", id)),
        [420., 320., 720.],
        |ui| panel_contents(ui, grid_news, &mut body),
    ) {
        Outcome::Shown(wish) => wish,
        Outcome::Detach(wish) => wish.or(Some(Wish::Window)),
        Outcome::Closed => Some(Wish::Close),
    }
}
