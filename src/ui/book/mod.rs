//! Slot, tab and detached window use the same panel. The host combines wants
//! across visible panels, supplies one read and handles the returned intents.
mod depth;
mod input;
mod ladder;
mod paint;
mod sales;
#[cfg(test)]
mod tests;

use crate::i18n::{tr, tr_c};
use crate::model::book::*;
use crate::ui::{icons::Icon, kit, theme};
use eframe::egui::{self, Align2, Key, Modifiers, Rect, Sense, Ui, UiBuilder, vec2};
pub use input::*;
use paint::*;

#[derive(Clone, Debug, PartialEq)]
struct Binding {
    contract: Contract,
    account: Option<Account>,
    generation: u64,
    private: bool,
}

impl Binding {
    fn of(s: &Snapshot<'_>) -> Self {
        Self {
            contract: s.market.contract.clone(),
            account: s.account,
            generation: s.generation,
            private: s.private,
        }
    }
}

#[derive(Default)]
struct Scroll {
    first: usize,
    fraction: f32,
}

impl Scroll {
    fn adjust(&mut self, ui: &Ui, rect: Rect, height: f32, len: usize, capacity: usize) -> bool {
        let delta = wheel(ui, rect);
        let changed = self.first;
        self.fraction -= delta / height;
        let count = self.fraction.trunc() as isize;
        self.fraction -= count as f32;
        self.first = self
            .first
            .saturating_add_signed(count)
            .min(len.saturating_sub(capacity));
        if len > capacity && capacity > 0 {
            let h = (rect.height() * capacity as f32 / len as f32)
                .max(8.)
                .min(rect.height());
            let top =
                rect.top() + (rect.height() - h) * self.first as f32 / (len - capacity) as f32;
            ui.painter().vline(
                rect.right() - 1.,
                top..=top + h,
                (2., theme::text_tertiary()),
            );
        }
        self.first != changed
    }
}

enum View {
    Ladder(ladder::Ladder),
    Depth(depth::DepthView),
    Sales(sales::Sales),
}

pub struct Panel {
    id: u64,
    page: Page,
    view: View,
    binding: Option<Binding>,
    cells: Cells,
    at: i64,
    preview: Option<Frozen>,
    first_frame: bool,
}

/// No stream, order handle, instant switch, account label, texture or font layout.
pub struct Kept {
    id: u64,
    page: Page,
    binding: Option<Binding>,
    at: i64,
    prefs: Prefs,
    rows: Frozen,
}

enum Prefs {
    Ladder(ladder::Settings),
    Depth(depth::Settings),
    Sales(sales::Settings),
}

impl Kept {
    pub fn bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.rows.bytes()
            + self.binding.as_ref().map_or(0, |b| {
                3 * 32
                    + b.contract.symbol.len()
                    + b.contract.exchange.len()
                    + b.contract.currency.len()
            })
    }
}

impl Panel {
    pub fn new(id: u64, page: Page) -> Self {
        let view = match page {
            Page::BookTrader => View::Ladder(Default::default()),
            Page::Depth => View::Depth(Default::default()),
            Page::TimeAndSales => View::Sales(Default::default()),
        };
        Self {
            id,
            page,
            view,
            binding: None,
            cells: Cells::default(),
            at: 0,
            preview: None,
            first_frame: false,
        }
    }

    /// The host removes these wishes as soon as the panel is hidden. Pause
    /// freezes only the viewport, so the tape still needs every print.
    pub fn wants(&self) -> Wants {
        let mut w = Wants {
            quote: true,
            ..Wants::default()
        };
        match &self.view {
            View::Depth(v) => {
                w.depth = true;
                w.odd_lots = v.settings.odd
                    && self
                        .binding
                        .as_ref()
                        .is_some_and(|b| matches!(b.contract.product, Product::Stock(_)));
            }
            View::Ladder(v) => {
                w.depth = true;
                w.sales = v.settings.traded && v.settings.shows_volume;
            }
            View::Sales(_) => w.sales = true,
        }
        w
    }

    pub fn sleep(self) -> Kept {
        let prefs = match self.view {
            View::Ladder(v) => Prefs::Ladder(v.settings),
            View::Depth(v) => Prefs::Depth(v.settings),
            View::Sales(v) => Prefs::Sales(v.settings),
        };
        Kept {
            id: self.id,
            page: self.page,
            binding: self.binding.filter(|b| b.contract.valid()),
            at: self.at,
            prefs,
            rows: self.preview.unwrap_or_else(|| self.cells.freeze()),
        }
    }

    pub fn wake(kept: Kept) -> Self {
        let mut p = Self::new(kept.id, kept.page);
        p.binding = kept.binding;
        p.at = kept.at;
        if p.binding.is_some() && !kept.rows.is_empty() {
            p.preview = Some(kept.rows);
            p.first_frame = true;
        }
        match (&mut p.view, kept.prefs) {
            (View::Ladder(v), Prefs::Ladder(s)) => v.settings = s,
            (View::Depth(v), Prefs::Depth(s)) => v.settings = s,
            (View::Sales(v), Prefs::Sales(s)) => v.settings = s,
            _ => unreachable!("the page and its settings are kept together"),
        }
        p
    }

    pub fn show(&mut self, parent: &mut Ui, s: &Snapshot<'_>) -> Vec<Action> {
        let mut actions = Vec::new();
        let binding = Binding::of(s);
        if self.binding.as_ref() != Some(&binding) {
            let relink = self
                .binding
                .as_ref()
                .is_some_and(|b| b.contract != binding.contract);
            if self.binding.is_some() {
                self.preview = None;
                self.cells = Cells::default();
                match &mut self.view {
                    View::Ladder(v) => v.reset(relink),
                    View::Depth(v) => v.reset(),
                    View::Sales(v) => v.reset(),
                }
            } else if let View::Ladder(v) = &mut self.view {
                v.settings.quantity =
                    Some(if matches!(s.market.contract.product, Product::Stock(_)) {
                        100
                    } else {
                        1
                    });
            }
            self.binding = Some(binding);
        }
        let (area, _) = parent.allocate_exact_size(parent.available_size(), Sense::hover());
        // Losing focus or collapsing the slot cancels the whole gesture,
        // even when there is no area to draw or both button edges arrived.
        let interrupted = parent.input(|i| !i.focused || i.key_pressed(Key::Escape));
        if s.state != State::Ready
            || s.listing != Listing::Permitted
            || interrupted
            || !area.is_positive()
        {
            match &mut self.view {
                View::Ladder(v) => v.disarm(),
                View::Depth(v) => v.ticket.clear(),
                View::Sales(v) => v.ticket.clear(),
            }
        }
        if !area.is_positive() {
            return actions;
        }
        let id = (
            "ibkr-book",
            parent.ctx().viewport_id(),
            self.id,
            self.page,
            s.account,
            s.generation,
            &s.market.contract,
            s.private,
        );
        if let View::Ladder(v) = &mut self.view {
            v.settings.shows_volume = area.width() >= 420.;
        }
        let mut ui = parent.new_child(UiBuilder::new().id_salt(id).max_rect(area));
        ui.shrink_clip_rect(area);
        let mut body = area;
        let market_at = s.market_time(self.page);
        let cold = market_at.is_none();
        let lost = matches!(s.state, State::Lost(_));
        let status = match self.page {
            Page::TimeAndSales => {
                s.market.sales_feed != SalesFeed::Unavailable || s.market.sales_error.is_some()
            }
            _ => matches!(
                s.market.depth_feed,
                DepthFeed::Full
                    | DepthFeed::NoPermission
                    | DepthFeed::Resetting
                    | DepthFeed::Interrupted
            ),
        };
        let spinner_only = cold && !status && s.market.quote_error.is_none();
        // A host can lose a subscription and its Arc at the same time. Keep
        // the last rows for this binding only, without keeping any controls.
        // A reset or refusal replaces the preview, even before the host is Ready.
        let waiting = spinner_only && s.state == State::Loading;
        if (s.state == State::Asleep || lost || waiting)
            && self.preview.is_none()
            && self.cells.has_rows()
        {
            self.preview = Some(std::mem::take(&mut self.cells).freeze());
        }
        let first = std::mem::take(&mut self.first_frame);
        let asleep =
            s.state == State::Asleep || (self.preview.is_some() && !lost && (first || waiting));
        if first && asleep {
            ui.ctx().request_repaint();
        }
        // The live ladder pins this above its footer. A preview and a cold
        // spinner have no footer, but must still surface an unresolved order.
        if self.page == Page::BookTrader
            && (asleep
                || (lost && self.preview.is_some())
                || (spinner_only && s.state == State::Loading))
            && let Some(warning) = s.warning_text()
        {
            notice(&ui, band(&mut body, 22.), warning, Ink::Alert);
        }
        if ui.input(|i| {
            i.pointer.primary_pressed()
                || (!i.pointer.primary_down() && !i.pointer.primary_released())
        }) {
            match &mut self.view {
                View::Depth(v) => v.ticket.clear(),
                View::Sales(v) => v.ticket.clear(),
                View::Ladder(_) => {}
            }
        }
        if asleep {
            let at = if self.preview.is_some() {
                self.at
            } else {
                s.confirmed_at
            };
            let head = band(&mut body, 23.);
            center(
                &ui,
                head,
                &format!(
                    "{} · {}   {}",
                    s.market.contract.symbol,
                    s.market.contract.currency,
                    tr!("Snapshot · {time}", time = clock(at))
                ),
                Ink::Soft,
            );
            if s.state == State::Loading {
                spinner(&ui, head);
            }
            rule(&ui, head);
            ui.multiply_opacity(0.72);
            if let Some(rows) = &self.preview {
                self.cells.start(&ui, body);
                rows.show(&ui, body, &mut self.cells);
                self.cells.end();
                return actions;
            }
        } else {
            if !lost {
                self.preview = None;
            }
            match s.state {
                State::Lost(reason) => {
                    let mut line = band(&mut body, 26.);
                    if button(
                        &ui,
                        right(&mut line, 76.),
                        "reconnect",
                        tr!("Reconnect"),
                        Ink::Normal,
                        true,
                    )
                    .clicked()
                    {
                        actions.push(Action::Reconnect);
                    }
                    let at = if self.preview.is_some() {
                        self.at
                    } else {
                        market_at.unwrap_or(s.confirmed_at)
                    };
                    let text = tr!(
                        "Connection lost · {reason} · {time}",
                        reason = reason,
                        time = clock(at)
                    );
                    let heading = format!("{}   {text}", s.market.contract.symbol);
                    notice(&ui, line, &heading, Ink::Alert);
                    ui.multiply_opacity(0.65);
                    if let Some(rows) = &self.preview {
                        self.cells.start(&ui, body);
                        rows.show(&ui, body, &mut self.cells);
                        self.cells.end();
                        return actions;
                    }
                }
                State::ReadOnly(reason) => notice(
                    &ui,
                    band(&mut body, 23.),
                    &tr!("Read only · {reason}", reason = reason),
                    Ink::Warning,
                ),
                State::Loading if spinner_only => {
                    kit::loading::message(&ui, body, tr!("Loading…"));
                    return actions;
                }
                State::Loading if !cold && self.page != Page::TimeAndSales => {
                    let mut line = band(&mut body, 20.);
                    spinner(&ui, take(&mut line, 24.));
                    label(
                        &ui,
                        line,
                        tr!("Loading…"),
                        Ink::Soft,
                        Align2::LEFT_CENTER,
                        SMALL,
                    );
                }
                State::Ready
                    if s.listing != Listing::Permitted && self.page == Page::BookTrader =>
                {
                    let reason = if s.listing == Listing::Canadian {
                        tr!("IBKR blocks orders on Canadian exchanges")
                    } else {
                        tr!("Listing not verified")
                    };
                    notice(&ui, band(&mut body, 23.), reason, Ink::Warning);
                }
                _ => {}
            }
        }
        if let Some(error) = s.market.quote_error {
            let text = match error {
                FeedError::Refused(code) => tr!("No quote · IBKR {code}", code = code),
                FeedError::Interrupted => tr!("No quote").to_owned(),
            };
            notice(&ui, band(&mut body, 20.), &text, Ink::Warning);
        }
        if body.height() < 32. {
            return actions;
        }
        let enabled = !interrupted && !matches!(s.state, State::Lost(_) | State::Asleep);
        if !enabled {
            // disable also applies its own tint. The state already set the opacity.
            let opacity = ui.opacity();
            ui.disable();
            ui.set_opacity(opacity);
        }
        self.at = market_at.unwrap_or(s.confirmed_at);
        self.cells.start(&ui, body);
        match &mut self.view {
            View::Ladder(v) => v.show(&mut ui, body, s, &mut self.cells, &mut actions),
            View::Depth(v) => v.show(&mut ui, body, s, &mut self.cells, &mut actions),
            View::Sales(v) => v.show(&mut ui, body, s, &mut self.cells, &mut actions),
        }
        self.cells.end();
        if let Some(top) = self.cells.first_print_time() {
            self.at = top;
        }
        actions
    }
}

// The pointer may have moved since the last PointerMoved event, including
// between two panels. Use the actual release, never the previous hover point.
fn primary(ui: &Ui, pressed: bool) -> Option<(egui::Pos2, Modifiers)> {
    ui.input(|i| {
        let mut matches = i.events.iter().filter_map(|e| match e {
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: down,
                modifiers,
            } if *down == pressed => Some((*pos, *modifiers)),
            _ => None,
        });
        let event = matches.next()?;
        matches.next().is_none().then_some(event)
    })
}

fn released_over(ui: &Ui, r: Rect) -> bool {
    let target = r.intersect(ui.clip_rect());
    ui.is_enabled() && primary(ui, false).is_some_and(|(p, _)| target.contains(p))
}

fn clicked(ui: &Ui, response: &egui::Response) -> bool {
    response.clicked_by(egui::PointerButton::Primary)
        && response.hovered()
        && released_over(ui, response.interact_rect)
}

/// Even a prefill must start on an enabled price. A later permission change,
/// another sample at the same price, or opening a menu invalidates the press.
#[derive(Default)]
struct Ticket {
    held: Option<(egui::Id, Price, i64)>,
}

impl Ticket {
    fn clear(&mut self) {
        self.held = None;
    }

    fn row(
        &mut self,
        ui: &Ui,
        response: &egui::Response,
        s: &Snapshot<'_>,
        price: Price,
        at: i64,
        actions: &mut Vec<Action>,
    ) {
        if panel_pressed(ui, response) {
            self.held = s.fill(price, at).map(|_| (response.id, price, at));
        }
        if clicked(ui, response)
            && let Some(action) = s.fill(price, at)
            && self.held.take() == Some((response.id, price, at))
        {
            actions.push(action);
        }
    }
}

fn panel_pressed(ui: &Ui, response: &egui::Response) -> bool {
    pressed(ui, response) && !kit::focus::any_menu_open(ui.ctx())
}

fn pressed(ui: &Ui, response: &egui::Response) -> bool {
    (response.is_pointer_button_down_on() || clicked(ui, response))
        && ui.is_enabled()
        && primary(ui, true).is_some_and(|(p, m)| {
            response.interact_rect.contains(p) && primary(ui, false).is_none_or(|(_, end)| m == end)
        })
}

fn spinner(ui: &Ui, head: Rect) {
    kit::loading::LoadingIndicator::new().paint_at(
        ui,
        Rect::from_center_size(head.left_center() + vec2(12., 0.), vec2(18., 18.)),
    );
}

fn notice(ui: &Ui, r: Rect, text: &str, ink: Ink) {
    ui.painter()
        .rect_filled(r, 0., theme::with_alpha(ink.color(), 0.09));
    label(ui, r, text, ink, Align2::LEFT_CENTER, BODY);
    ui.interact(
        r,
        ui.scope_id().with(("notice", r.top().to_bits())),
        Sense::hover(),
    )
    .on_hover_text(text);
}

fn key(ui: &Ui, area: Rect, k: Key) -> bool {
    ui.is_enabled()
        && ui.rect_contains_pointer(area)
        && !ui.ctx().egui_wants_keyboard_input()
        && !kit::focus::any_menu_open(ui.ctx())
        && ui.input_mut(|i| i.consume_key(Modifiers::NONE, k))
}

/// Editor menus stay open when the field itself is clicked. An outside click
/// closes them and a preset closes the menu explicitly.
fn editor_menu(
    ui: &Ui,
    response: &egui::Response,
    align: egui::RectAlign,
    labels: &[&str],
    body: impl FnOnce(&mut Ui),
) {
    if response.clicked()
        || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response))
    {
        let width = kit::menu_width_for(ui, labels, 0.);
        let popup = kit::menu_popup(response).align(align).gap(4.).width(width);
        kit::show_popup(response, popup, |ui| {
            kit::menu_fit(ui, labels);
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            body(ui);
        });
    }
}

fn route(ui: &Ui, r: Rect, m: &Market, actions: &mut Vec<Action>) {
    let resp = button(
        ui,
        r,
        "route",
        &m.contract.exchange,
        Ink::Normal,
        !m.venues.is_empty(),
    );
    if !m.venues.is_empty() {
        kit::fitted_menu(ui, &resp, egui::RectAlign::BOTTOM_END, &m.venues, |ui| {
            for v in &*m.venues {
                if check(ui, v, v == &m.contract.exchange) {
                    if v != &m.contract.exchange {
                        actions.push(Action::Exchange(v.clone()));
                    }
                    ui.close();
                }
            }
        });
    }
}

fn mode(m: &Market) -> &'static str {
    if m.catching_up {
        return tr!("Updating");
    }
    match (m.quotes.mode, m.depth_feed) {
        (_, DepthFeed::Resetting) => tr!("Resetting depth…"),
        (Mode::Delayed, _) => tr!("Delayed"),
        (Mode::Frozen, _) => tr!("Frozen"),
        (Mode::Unknown, DepthFeed::Full | DepthFeed::NoPermission | DepthFeed::Interrupted)
            if m.quotes.bid.price.is_none() && m.quotes.ask.price.is_none() =>
        {
            tr!("Top of book only")
        }
        (Mode::Unknown, _) => tr!("Unverified"),
        (Mode::Live, DepthFeed::Level2) => tr!("Level 2"),
        (Mode::Live, DepthFeed::Waiting) => tr!("Loading…"),
        (Mode::Live, DepthFeed::Full | DepthFeed::NoPermission | DepthFeed::Interrupted) => {
            tr!("Top of book only")
        }
    }
}
