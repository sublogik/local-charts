//! The lower part of the sidebar. A pin fixes the market, not a snapshot of
//! its quote. The two folds are independent and at least one pane stays open.
mod alerts;
mod card;
mod figures;
mod prices;

use super::{WatchlistAction, WatchlistSidebarInput, WatchlistSidebarState, editor, stock};
use crate::i18n::tr;
use crate::model::watchlist::{Watchlist, WatchlistInstrument, WatchlistSortKey, quote};
use crate::ui::{
    accessibility,
    fundamentals::{
        financials::{Page, Place},
        summary,
    },
    icons::{self, Icon},
    kit, theme,
    watchlist::{
        appearance::{Block, Density},
        company::Company,
        rows, style,
        values::Reading,
    },
};
use eframe::egui::{
    self, Align2, Color32, Id, Rect, Response, Sense, Stroke, Ui, Vec2, pos2, vec2,
};
use local_charts_market_core::InstrumentId;
use std::sync::Arc;

const PAD: f32 = 10.0;

#[derive(Default)]
pub(super) struct State {
    pub overview: bool,
    summary: summary::SummaryState,
    month: bool,
    statement: usize,
    annual: bool,
    release: Option<i64>,
    resizing: Option<u16>,
}

struct Card<'a> {
    reading: Reading<'a>,
    company: Option<Company<'a>>,
    headlines: Option<crate::model::news::Briefs>,
    slim: bool,
}

impl Card<'_> {
    fn id(&self) -> &InstrumentId {
        &self.reading.item.instrument
    }
    fn symbol(&self) -> String {
        self.id()
            .short_name(&rows::icon_base_symbol(self.reading.item))
    }
    fn can_alert(&self) -> bool {
        let id = self.id();
        self.reading.item.card.is_none()
            && !id.source.is_prediction_market()
            && id.source != local_charts_market_core::DataSource::CoinMarketCap
    }
    fn financials(&self, place: Place) -> WatchlistAction {
        WatchlistAction::OpenFinancials {
            instrument: self.id().clone(),
            place,
        }
    }
    fn supports(&self, block: Block) -> bool {
        let company = self.company.as_ref();
        match block {
            Block::Averages => stock::supported(self.id()),
            Block::Alerts => self.can_alert() || !self.reading.alerts().is_empty(),
            Block::Position => self.reading.position().is_some(),
            Block::Upcoming => company.is_some_and(Company::has_upcoming),
            Block::Reaction => company.is_some_and(Company::has_report),
            Block::News => {
                self.headlines.is_some() || company.is_some_and(|c| c.notices().next().is_some())
            }
            Block::About => company.is_some_and(|c| c.name().is_some()),
            Block::Stats => company.is_some(),
            Block::Earnings | Block::Statements => company.is_some_and(|c| c.has_facts()),
            Block::Dividends => company.is_some_and(|c| c.has_dividends()),
            Block::History | Block::Ranges => self.reading.item.card.is_none(),
        }
    }
}

/// Allocate a single band. Every icon and label has its own finite hit / clip
/// rectangle, even at the minimum width or with a long translation.
fn band(ui: &mut Ui, height: f32) -> Rect {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    r.shrink2(vec2(PAD, 0.))
}
fn hairline(ui: &Ui, r: Rect) {
    ui.painter().hline(
        r.left() - PAD..=r.right() + PAD,
        r.top(),
        Stroke::new(1., theme::separator()),
    );
}
fn text(ui: &Ui, r: Rect, words: &str, size: f32, color: Color32, right: bool) -> Rect {
    if r.width() <= 2. || r.height() <= 0. {
        return Rect::from_min_size(r.min, Vec2::ZERO);
    }
    let galley = kit::galley(
        ui,
        words,
        size,
        if size >= 12. {
            kit::MEDIUM
        } else {
            kit::REGULAR
        },
        color,
        r.width(),
    );
    let x = if right {
        r.right() - galley.size().x
    } else {
        r.left()
    };
    let box_ = Rect::from_min_size(pos2(x, r.center().y - galley.size().y / 2.), galley.size());
    ui.painter_at(r).galley(box_.min, galley, color);
    box_
}
fn caption(ui: &mut Ui, words: &str) {
    let r = band(ui, 19.);
    text(ui, r, words, 11., theme::text_secondary(), false);
    ui.interact(r, ui.next_auto_id().with("caption"), Sense::hover())
        .on_hover_text(words);
}
fn pair(ui: &mut Ui, label: &str, value: &str) {
    let r = band(ui, 21.);
    let value_rect = text(
        ui,
        r.with_min_x(r.left() + r.width() * 0.43),
        value,
        11.5,
        theme::text_primary(),
        true,
    );
    text(
        ui,
        r.with_max_x(value_rect.left() - 6.),
        label,
        11.,
        theme::text_secondary(),
        false,
    );
    ui.interact(r, ui.next_auto_id().with("pair"), Sense::hover())
        .on_hover_text(format!("{label}  {value}"));
}
fn icon(ui: &Ui, id: &'static str, r: Rect, icon: Icon, label: &str, selected: bool) -> Response {
    let response = accessibility::label(
        ui.interact(r, ui.scope_id().with(id), Sense::click()),
        label,
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = response.hovered() || response.has_focus();
    if selected || hovered {
        ui.painter()
            .rect_filled(r.shrink(1.), 4., theme::ink(if hovered { 34 } else { 22 }));
    }
    icons::paint(
        ui.painter(),
        Rect::from_center_size(r.center(), Vec2::splat(14.)),
        icon,
        if selected || hovered {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    response.on_hover_text(label)
}
fn slot(r: Rect, index: usize, side: f32) -> Rect {
    Rect::from_center_size(
        pos2(r.right() - (index as f32 + 0.5) * side, r.center().y),
        Vec2::splat(side),
    )
}
fn link(ui: &Ui, r: Rect, label: &str) -> bool {
    let ink = theme::text_secondary();
    let rect = text(ui, r, label, 10.5, ink, true);
    ui.painter()
        .hline(rect.x_range(), rect.bottom(), Stroke::new(1., ink));
    accessibility::label(
        ui.interact(
            rect.expand2(vec2(0., 3.)),
            ui.scope_id().with(("link", label)),
            Sense::click(),
        ),
        label,
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .on_hover_text(label)
    .clicked()
}

/// Reuse the actual header, including the price and its warnings. Previewing
/// never creates quote demand or starts a fundamentals request.
pub(super) fn preview(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    input: &WatchlistSidebarInput,
    list: &Watchlist,
    item: &WatchlistInstrument,
) {
    let id = &item.instrument;
    let quote = (input.quote)(id);
    let snapshot = input.extra.known.and_then(|peek| peek(id));
    let card = Card {
        reading: Reading::new(input, item, quote.as_ref()),
        company: snapshot.as_ref().map(|snapshot| Company {
            snapshot,
            price: None,
            today: input.today,
            expected: None,
        }),
        headlines: None,
        slim: state.look.company.density == Density::Slim,
    };
    card::header(ui, state, &card, Some(list), &mut Vec::new());
}

pub(super) fn show(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    input: &WatchlistSidebarInput,
    list: Option<&Watchlist>,
    actions: &mut Vec<WatchlistAction>,
    folded: bool,
) {
    let Some(item) = state.detail_item(list, input) else {
        return;
    };
    let id = &item.instrument;
    let available = ui.available_height().max(1.);
    let slim = state.look.company.density == Density::Slim;
    let compact = !state.shows_detail;
    let fraction = state
        .company
        .resizing
        .or(state.preferences.split)
        .unwrap_or(if slim { 265 } else { 490 });
    let height = if folded {
        available
    } else if compact {
        32_f32.min(available)
    } else {
        let max = (available - 112.).max(available * 0.42);
        (available * f32::from(fraction) / 1000.).clamp(132_f32.min(max), max)
    };
    let panel = egui::Panel::bottom(ui.scope_id().with("watchlist-company"))
        .frame(
            egui::Frame::new()
                .fill(theme::chrome())
                .inner_margin(egui::Margin::ZERO),
        )
        .exact_size(height)
        .resizable(false);
    panel.show(ui, |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
        style::scroll_bars(ui);
        if compact || item.card.is_some() {
            card::collapsed(ui, state, &item, input, actions);
            return;
        }
        if !folded {
            divider(ui, state, available);
        }
        if stock::supported(id) {
            state.stock.select(id);
        }
        let opened = |block| {
            state
                .look
                .company
                .sections
                .iter()
                .any(|s| s.block == block && s.visible && !s.folded)
        };
        let asks = state.company.overview
            || state.look.company.identity.dividend
            || state.look.company.identity.earnings
            || [
                Block::Stats,
                Block::Upcoming,
                Block::Earnings,
                Block::Reaction,
                Block::Statements,
                Block::Dividends,
                Block::About,
                Block::News,
            ]
            .into_iter()
            .any(opened);
        let snapshot = if asks {
            (input.fundamentals)(id)
        } else {
            input.extra.known.and_then(|peek| peek(id))
        };
        let quote = (input.quote)(id);
        let reading = Reading::new(input, &item, quote.as_ref());
        let currency = id.source.price_currency(&id.symbol);
        let company = snapshot.as_ref().map(|snapshot| Company {
            snapshot,
            price: reading
                .quote
                .and_then(|q| q.shown().last)
                .map(|price| (price, currency.as_str())),
            today: input.today,
            expected: input
                .extra
                .expected
                .and_then(|d| d.get(&reading.key))
                .copied(),
        });
        let headlines = state
            .look
            .company
            .sections
            .iter()
            .any(|s| s.block == Block::News && s.visible)
            .then(|| input.extra.headlines.and_then(|read| read(id)))
            .flatten();
        let card = Card {
            headlines,
            reading,
            company,
            slim,
        };
        state.detail_demand = Some(id.clone());
        let history = opened(Block::History);
        state.detail_day = history && !state.company.month;
        state.detail_month = state.look.company.chart || (history && state.company.month);
        if opened(Block::Ranges) {
            state.detail_days = if slim { 2 } else { 366 };
        }
        if opened(Block::Reaction) && card.supports(Block::Reaction) {
            state.detail_days = state.detail_days.max(500);
        }
        let pinned = state.look.company.sticky && height >= 213.;
        if !slim && height > 180. {
            egui::Panel::bottom(ui.scope_id().with("company-footer"))
                .frame(egui::Frame::new().fill(theme::chrome()))
                .exact_size(30.)
                .resizable(false)
                .show(ui, |ui| card::footer(ui, state, &card, actions));
        }
        if pinned {
            card::header(ui, state, &card, list, actions);
        }
        egui::ScrollArea::vertical()
            .id_salt(("company-content", &card.reading.key))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !pinned {
                    card::header(ui, state, &card, list, actions);
                }
                card::session(ui, &card);
                sections(ui, state, &card, actions);
                ui.add_space(5.);
            });
        if state.company.overview {
            card::overview(ui, state, &card, actions);
        }
    });
}

fn divider(ui: &mut Ui, state: &mut WatchlistSidebarState, available: f32) {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 7.), Sense::drag());
    ui.painter()
        .hline(r.x_range(), r.top(), Stroke::new(1., theme::separator()));
    ui.painter().hline(
        r.center().x - 16.0..=r.center().x + 16.,
        r.center().y,
        Stroke::new(
            2.,
            theme::ink(if response.hovered() || response.dragged() {
                110
            } else {
                38
            }),
        ),
    );
    let response = response.on_hover_cursor(egui::CursorIcon::ResizeVertical);
    if response.dragged()
        && let Some(p) = response.interact_pointer_pos()
    {
        state.company.resizing = Some(
            ((ui.max_rect().bottom() - p.y) / available * 1000.)
                .round()
                .clamp(1., 999.) as u16,
        );
        ui.ctx().request_repaint();
    } else if let Some(new) = state.company.resizing.take() {
        Arc::make_mut(&mut state.preferences).split = Some(new);
    }
}

fn sections(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    card: &Card<'_>,
    actions: &mut Vec<WatchlistAction>,
) {
    for section in &mut state.look.company.sections {
        if !section.visible || !card.supports(section.block) {
            continue;
        }
        let block = section.block;
        ui.push_id(block, |ui| {
            if block == Block::Averages {
                state.stock.folded = section.folded;
                state.stock.show(ui, card.id());
                section.folded = state.stock.folded;
                return;
            }
            let r = band(ui, if card.slim { 24. } else { 30. });
            hairline(ui, r);
            let mut end = r.right();
            let place = match block {
                Block::Stats => Some((tr!("Financials"), Place::page(Page::Overview))),
                Block::Earnings => Some((tr!("All earnings"), Place::page(Page::Earnings))),
                Block::Statements => {
                    Some((tr!("Financials"), Place::statement(state.company.statement)))
                }
                Block::Dividends => Some((tr!("History"), Place::page(Page::Dividends))),
                Block::About => Some((tr!("Filings"), Place::page(Page::Filings))),
                Block::News if card.company.as_ref().is_some_and(|c| c.filings().is_some()) => {
                    Some((tr!("Filings"), Place::page(Page::Filings)))
                }
                _ => None,
            };
            if let Some((label, place)) = place
                && !section.folded
                && r.width() > 200.
            {
                end -= (r.width() * 0.39).min(96.);
                if link(ui, r.with_min_x(end), label) {
                    actions.push(card.financials(place));
                }
            } else if block == Block::Alerts && card.can_alert() {
                end -= 24.;
                if icon(
                    ui,
                    "new",
                    slot(r, 0, 24.),
                    Icon::Plus,
                    tr!("Create Price Alert…"),
                    false,
                )
                .clicked()
                {
                    actions.push(WatchlistAction::CreateAlert(card.reading.item.clone()));
                }
            } else if block == Block::Position && r.width() > 185. {
                end -= (r.width() * 0.4).min(92.);
                if link(ui, r.with_min_x(end), tr!("Portfolio")) {
                    actions.push(WatchlistAction::OpenPortfolio);
                }
            } else if block == Block::History && !section.folded {
                end -= 64.;
                let choices = [tr!("1D"), tr!("1M")];
                let mut selection = usize::from(state.company.month);
                tabs(ui, r.with_min_x(end), &choices, &mut selection);
                state.company.month = selection == 1;
            }
            let title = if card.slim && block == Block::Ranges {
                tr!("Day range")
            } else {
                block.title()
            };
            let target = r.with_max_x(end - 3.);
            let fold = accessibility::label(
                ui.interact(target, ui.scope_id().with("fold"), Sense::click()),
                title,
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(title);
            if fold.clicked() {
                section.folded = !section.folded;
            }
            let glyph = if section.folded {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            };
            icons::paint(
                ui.painter(),
                Rect::from_center_size(pos2(r.left() + 5., r.center().y), Vec2::splat(11.)),
                glyph,
                theme::text_secondary(),
            );
            let fg = theme::text_primary();
            let label = kit::galley(
                ui,
                title,
                12.,
                kit::SEMIBOLD,
                fg,
                (target.width() - 15.).max(2.),
            );
            ui.painter_at(target).galley(
                pos2(r.left() + 14., r.center().y - label.size().y * 0.5),
                label,
                fg,
            );
            if section.folded {
                return;
            }
            match block {
                Block::History => prices::chart(ui, card, state.company.month),
                Block::Ranges => prices::ranges(ui, card),
                Block::Alerts => alerts::show(ui, card, actions),
                Block::Position => prices::position(ui, card),
                Block::Reaction => prices::reaction(ui, card, &mut state.company.release),
                Block::Averages => {}
                _ => figures::show(ui, card, block, &mut state.company, actions),
            }
            ui.add_space(6.);
        });
    }
}

fn tabs(ui: &Ui, r: Rect, labels: &[&str], selected: &mut usize) {
    let width = r.width() / labels.len() as f32;
    let strip = Rect::from_center_size(r.center(), vec2(r.width(), 23.));
    ui.painter().rect_stroke(
        strip,
        5.,
        Stroke::new(1., theme::separator()),
        egui::StrokeKind::Inside,
    );
    for (index, label) in labels.iter().enumerate() {
        let cell = Rect::from_min_size(
            strip.min + vec2(index as f32 * width, 0.),
            vec2(width, strip.height()),
        )
        .shrink(2.);
        let response = accessibility::label(
            ui.interact(cell, ui.scope_id().with(("period", index)), Sense::click()),
            *label,
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(*label);
        if response.clicked() {
            *selected = index;
        }
        let active = index == *selected;
        if active || response.hovered() {
            ui.painter()
                .rect_filled(cell, 3., theme::ink(if active { 32 } else { 13 }));
        }
        let fg = if active {
            theme::text_primary()
        } else {
            theme::text_secondary()
        };
        let galley = kit::galley(ui, label, 10.5, kit::MEDIUM, fg, cell.width() - 3.);
        ui.painter_at(cell)
            .galley(cell.center() - galley.size() * 0.5, galley, fg);
    }
}
