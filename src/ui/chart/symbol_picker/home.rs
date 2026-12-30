//! An empty search is a local view. Read the ledger off the frame thread. Rank the changes
//! already in the quote book once, then refresh figures in place without moving a row.

use super::cells::{band, heading, label, market, paint, right, slice};
use super::{
    Env, Item, Pick, PickKind, PickMode, Rows, Scope, SearchResult, SymbolPicker, describe, graph,
    list, search,
};
use crate::host::account::AccountView;
use crate::i18n::tr;
use crate::model::portfolio::{
    PortfolioLedgerSnapshot, accounting,
    format::{PortfolioValueFormatter, QuantitySign},
};
use crate::service::watchlist_quotes::WatchlistQuoteBook;
use crate::service::work_queue::{self, Pending};
use crate::store::frame_cache::ChangeStamp;
use crate::ui::account::holdings::{Holdings, Position};
use crate::ui::chart::picker_kit::artwork::result_icon;
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Align, Context, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Home {
    ibkr: Holdings,
    pending: Option<Pending<Read>>,
    ready: Option<Read>,
    /// A worker can be scanning a large saved directory when the box changes.
    ticket: Option<Arc<()>>,
    checked: Option<std::time::Instant>,
}

#[derive(Default)]
struct Read {
    stamp: Option<ChangeStamp>,
    quotes: Option<u64>,
    privacy: bool,
    holdings: Option<Vec<Holding>>,
    movers: Vec<SearchResult>,
}

#[cfg(test)]
impl Home {
    pub(super) fn loading(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn recheck(&mut self) {
        self.checked = None;
    }
}

struct Holding {
    hit: SearchResult,
    quantity: f64,
}

fn holdings(snapshot: &PortfolioLedgerSnapshot) -> Option<Vec<Holding>> {
    let scope = snapshot
        .portfolios
        .iter()
        .filter(|p| !p.is_archived && snapshot.selected_portfolio_id.is_none_or(|id| id == p.id))
        .map(|p| p.id)
        .collect();
    let now = crate::clock::now_ms();
    let rows = accounting::holdings(
        &snapshot.transactions,
        &scope,
        Some(now),
        &Default::default(),
        now,
    )
    .ok()?;
    let mut positions: Vec<_> = rows
        .into_iter()
        .filter(|h| h.quantity.is_finite() && search::opens_as_market(h.asset.source))
        .map(|h| {
            let asset = h.asset;
            let symbol = asset.market_symbol();
            let hit = SearchResult::new(asset.source, asset.source.display_symbol(symbol), symbol);
            Holding {
                hit,
                quantity: h.quantity,
            }
        })
        .collect();
    positions.sort_by(|a, b| a.hit.symbol.cmp(&b.hit.symbol));
    Some(positions)
}

fn movers(
    book: &WatchlistQuoteBook,
    hits: impl Iterator<Item = SearchResult>,
) -> Vec<SearchResult> {
    let mut seen = HashSet::new();
    let mut top = Vec::new();
    let now = crate::clock::now_ms();
    for hit in hits {
        let id = market(&hit);
        let Some(q) = book.get(&id) else { continue };
        let Some(percent) = q.shown().change_percent.filter(|p| p.is_finite()) else {
            continue;
        };
        if super::quotes::status(&id, Some(&q), now).is_current()
            && q.shown().last.is_some_and(f64::is_finite)
            && seen.insert(id.key())
        {
            top.push((percent.abs(), hit));
        }
    }
    top.sort_by(|(a, _), (b, _)| b.total_cmp(a));
    top.into_iter().take(4).map(|(_, hit)| hit).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct List {
    pub(super) first: usize,
    pub(super) name: String,
    pub(super) count: usize,
    pub(super) icons: Vec<SearchResult>,
}

pub(super) struct Layout {
    parts: [Range<usize>; 4],
    amounts: Vec<Position>,
    privacy: bool,
    pending: bool,
    failed: bool,
}

impl SymbolPicker {
    pub(crate) fn wants_home(&self) -> bool {
        self.scope == Scope::All
            && matches!(self.mode, PickMode::Chart | PickMode::Add)
            && self.venue.is_none()
            && self.query.trim().is_empty()
    }

    pub(crate) fn set_account(&mut self, view: Option<&AccountView>) {
        self.home.ibkr.update(view);
    }

    fn read_home(&mut self, ctx: &Context) -> Option<(&Read, &Holdings)> {
        if let Some(read) = self
            .home
            .pending
            .as_mut()
            .and_then(|job| job.poll_or(Read::default))
        {
            self.home.pending = None;
            self.home.ready = Some(read);
        }
        // A change in any window invalidates the snapshot. Never use the old amounts while
        // privacy is unknown, or display another selection's holdings after it changes.
        let Some(stamp) = self
            .store
            .try_lock()
            .ok()
            .and_then(|store| store.change_stamp())
        else {
            ctx.request_repaint_after(std::time::Duration::from_millis(40));
            return None;
        };
        if self
            .home
            .ready
            .as_ref()
            .is_some_and(|read| read.stamp != Some(stamp))
        {
            self.home.ready = None;
        }
        // The first price can arrive after the empty sheet is drawn. Fill
        // an empty movers panel then, without resorting populated rows on ticks.
        let book = self.prices.book();
        let revision = book.as_ref().map(WatchlistQuoteBook::revision);
        let first_prices = self
            .home
            .ready
            .as_ref()
            .is_some_and(|read| read.movers.is_empty() && read.quotes != revision);
        let due = self
            .home
            .checked
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(1));
        if first_prices && !due {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
        if (self.home.ready.is_none() || (first_prices && due)) && self.home.pending.is_none() {
            let db = self.store.clone();
            self.home.checked = Some(std::time::Instant::now());
            let ticket = Arc::new(());
            let current = Arc::downgrade(&ticket);
            self.home.ticket = Some(ticket);
            let items = Arc::clone(&self.watchlists.catalog().items);
            let recent = self.recents.clone();
            let lookup = self.lookup();
            self.home.pending = Some(work_queue::start(Some(ctx.into()), move || {
                if current.strong_count() == 0 {
                    return Read::default();
                }
                let Ok((ledger, privacy)) = db.lock().map(|store| {
                    let privacy = store.privacy_mode();
                    (store.portfolio_ledger().ok(), privacy)
                }) else {
                    return Read::default();
                };
                if current.strong_count() == 0 {
                    return Read::default();
                }
                let holdings = ledger.as_ref().and_then(holdings);
                let movers = book.map_or_else(Vec::new, |book| {
                    let saved = items
                        .iter()
                        .take_while(|_| current.strong_count() != 0)
                        .filter_map(Item::market)
                        .cloned();
                    let hits = recent
                        .iter()
                        .map(super::RecentMarket::result)
                        .chain(saved)
                        .chain(search::popular_for(&lookup))
                        .filter(|hit| lookup.allows(hit.source));
                    movers(&book, hits)
                });
                Read {
                    stamp: Some(stamp),
                    quotes: revision,
                    privacy,
                    holdings,
                    movers,
                }
            }));
        }
        Some((self.home.ready.as_ref()?, &self.home.ibkr))
    }

    pub(super) fn home_rows(&mut self, ctx: &Context, size: Vec2, rows: &mut Rows) {
        if !self.wants_home() || size.x < super::DETAIL_MIN_WIDTH || size.y < 400. {
            self.home = Default::default();
            return;
        }
        let lookup = self.lookup();
        if lookup.searched(self.scope).is_empty() && !self.offers_own_series() {
            return;
        }
        let recent = 0..rows.len();
        let lists = self.watchlists.rows(&lookup, self.mode);
        for (i, (first, name)) in lists.heads.iter().enumerate() {
            let end = lists
                .heads
                .get(i + 1)
                .map_or(lists.len(), |(start, _)| *start);
            let icons = (*first..end)
                .take(3)
                .filter_map(|n| lists.get(n)?.market().cloned())
                .collect();
            rows.items.push(Item::List(List {
                first: *first,
                name: name.clone(),
                count: end - first,
                icons,
            }));
        }
        let groups = recent.end..rows.len();
        let (data, ibkr) = self.read_home(ctx).unzip();
        let privacy = data.is_none_or(|d| d.privacy);
        if let Some(read) = data {
            rows.items.extend(
                read.movers
                    .iter()
                    .filter(|h| lookup.allows(h.source))
                    .cloned()
                    .map(Item::Market),
            );
        }
        let moves = groups.end..rows.len();
        let mut amounts = Vec::new();
        let ibkr = ibkr.filter(|_| !privacy);
        if let Some(ibkr) = ibkr {
            for (id, position) in ibkr.iter().filter(|(id, _)| lookup.allows(id.source)) {
                rows.items.push(Item::Market(SearchResult::new(
                    id.source,
                    id.source.display_symbol(&id.symbol),
                    &id.symbol,
                )));
                amounts.push(position);
            }
        }
        for holding in data.and_then(|d| d.holdings.as_ref()).into_iter().flatten() {
            if lookup.allows(holding.hit.source)
                && ibkr.is_none_or(|b| b.get(&market(&holding.hit).key()).is_none())
            {
                rows.items.push(Item::Market(holding.hit.clone()));
                amounts.push(Position::manual(holding.quantity, None));
            }
        }
        let positions = moves.end..rows.len();
        rows.home = Some(Layout {
            parts: [recent, moves, groups, positions],
            amounts,
            privacy,
            pending: data.is_none(),
            failed: data.is_some_and(|r| r.holdings.is_none()),
        });
    }
}

impl SymbolPicker {
    pub(super) fn show_home(
        &mut self,
        ui: &mut Ui,
        area: Rect,
        rows: &Rows,
        layout: &Layout,
        env: &Env,
    ) -> Option<(Pick, PickKind)> {
        let mut picked = None;
        let area = area.shrink2(vec2(10., 7.));
        ui.painter().vline(
            area.center().x,
            area.top() + 7. ..=area.bottom() - 7.,
            Stroke::new(1., theme::separator()),
        );
        let cut = (area.height() * 0.526).round();
        let recent = rows.head_before(0).unwrap_or(tr!("Recent"));
        let captions = [
            (Icon::Clock, recent, tr!("Last")),
            (Icon::ArrowUpRight, tr!("Change %"), tr!("Today")),
            (Icon::Watchlist, tr!("Watchlists"), tr!("Symbol")),
            (Icon::Briefcase, tr!("Positions"), tr!("Value")),
        ];
        let reveal = std::mem::take(&mut self.reveal);
        for (part, indices) in layout.parts.iter().enumerate() {
            let column = if part % 2 == 0 {
                slice(area, 9., area.width() / 2. - 19.)
            } else {
                slice(area, area.width() / 2. + 19., area.width() - 9.)
            };
            let section = if part < 2 {
                band(column, 0., cut)
            } else {
                band(column, cut + 5., area.height())
            };
            let title = band(section, 0., 37.);
            let (icon, name, unit) = captions[part];
            icons::paint(
                ui.painter(),
                Rect::from_center_size(
                    pos2(title.left() + 22., title.center().y),
                    Vec2::splat(16.),
                ),
                icon,
                theme::text_secondary(),
            );
            heading(ui, slice(title, 43., title.width() * 0.72), name);
            right(
                ui,
                slice(title, title.width() * 0.72, title.width() - 11.),
                unit,
            );
            list::paint_separator(ui, title);
            let space = band(section, 37., section.height());
            if indices.is_empty() {
                let empty = match part {
                    1 | 3 if layout.pending => tr!("Loading…"),
                    1 => tr!("No quote"),
                    2 => tr!("No watchlist markets yet"),
                    3 if layout.failed => tr!("Portfolio Unavailable"),
                    3 => tr!("No open positions"),
                    _ => tr!("No results"),
                };
                label(ui, band(space.shrink2(vec2(12., 0.)), 0., 44.), empty);
                continue;
            }
            let mut block = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(space)
                    .id_salt(("home", part)),
            );
            block.set_clip_rect(space.intersect(ui.clip_rect()));
            block.spacing_mut().item_spacing = Vec2::ZERO;
            let mut scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
            if reveal && indices.contains(&self.highlight) {
                let index = self.highlight - indices.start;
                scroll = scroll.vertical_scroll_offset(
                    (index as f32 * 46. - space.height() * 0.5 + 23.).max(0.),
                );
            }
            scroll.show_rows(&mut block, 46., indices.len(), |ui, range| {
                for i in range {
                    let index = indices.start + i;
                    let Some(item) = rows.get(index) else {
                        continue;
                    };
                    let (_, r) = ui.allocate_space(vec2(ui.available_width(), 46.));
                    if !ui.is_rect_visible(r) {
                        continue;
                    }
                    let mut out = list::RowOutput::default();
                    let state = self.row_state(index, item, env);
                    let id = ui.scope_id().with((part, index));
                    let id = match item {
                        Item::Market(h) => id.with((h.source as u8, &h.full_symbol)),
                        Item::List(l) => id.with(&l.name),
                        _ => continue,
                    };
                    let response = ui.interact(r, id, Sense::click());
                    list::paint_background(ui, r, state.highlighted, response.hovered());
                    if index + 1 < indices.end && !state.highlighted && index + 1 != self.highlight
                    {
                        list::paint_separator(ui, r);
                    }
                    match item {
                        Item::Market(hit) => {
                            let f = self.figures(ui, market(hit), part != 3);
                            let position = (part == 3).then(|| layout.amounts[i]);
                            let description = describe::column(hit, &self.caches.names.of(hit));
                            home_market(ui, r, hit, &description, &f, position, layout.privacy);
                            list::context_menu(ui, &response, self.replacing(env), state, &mut out);
                        }
                        Item::List(group) => list_row(ui, r, group),
                        _ => continue,
                    }
                    let label = match item {
                        Item::List(l) => l.name.clone(),
                        Item::Market(hit) => list::result_label(hit),
                        _ => continue,
                    };
                    let response = crate::ui::accessibility::label(response, label);
                    if response.clicked()
                        || response.secondary_clicked()
                        || (response.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO))
                    {
                        self.highlight = index;
                        self.chose_row(item);
                    }
                    if (response.clicked() || out.pick || out.add || out.overlay)
                        && !self.open_row(item)
                    {
                        let kind = if out.overlay {
                            PickKind::Overlay
                        } else if out.add {
                            self.add_kind()
                        } else {
                            self.default_kind()
                        };
                        picked = self.pick_of(item).map(|pick| (pick, kind));
                    }
                }
            });
        }
        picked
    }
}

fn list_row(ui: &mut Ui, r: Rect, group: &List) {
    for (i, hit) in group.icons.iter().enumerate().rev() {
        let rect = Rect::from_center_size(
            pos2(r.left() + 26. + i as f32 * 18., r.center().y),
            Vec2::splat(24.),
        );
        result_icon(ui, rect, hit);
    }
    let w = r.width();
    paint(
        ui,
        slice(r, 94., w - 75.),
        &group.name,
        13.5,
        kit::MEDIUM,
        theme::text_primary(),
        Align::Min,
    );
    right(ui, slice(r, w - 74., w - 44.), &group.count.to_string());
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(r.right() - 19., r.center().y), Vec2::splat(13.)),
        Icon::ChevronRight,
        theme::text_secondary(),
    );
}

fn home_market(
    ui: &mut Ui,
    r: Rect,
    hit: &SearchResult,
    description: &str,
    f: &super::cells::Figures,
    position: Option<Position>,
    privacy: bool,
) {
    let w = r.width();
    result_icon(
        ui,
        Rect::from_center_size(pos2(r.left() + 26., r.center().y), Vec2::splat(27.)),
        hit,
    );
    let ticker = slice(r, 53., w * 0.267);
    heading(ui, ticker, list::name(hit));
    let change = slice(r, w * 0.81, w - 12.);
    if let Some(position) = position {
        let currency = hit.source.price_currency(&hit.full_symbol);
        let formatter = PortfolioValueFormatter::new(Default::default(), privacy);
        let quantity = formatter.quantity(position.quantity, QuantitySign::None);
        let mut cell = slice(r, w * 0.27, w * 0.49);
        if let Some(source) = position.label() {
            label(
                ui,
                cell.translate(vec2(0., 10.)),
                &format!("IBKR · {source}"),
            );
            cell = cell.translate(vec2(0., -6.));
        }
        label(ui, cell, &format!("× {quantity}"));
        let last = f
            .quote
            .as_ref()
            .and_then(|q| q.shown().last)
            .filter(|_| f.status.is_current());
        let value = if privacy {
            formatter.money(0.)
        } else {
            last.and_then(|last| position.value(last)).map_or_else(
                || "—".to_owned(),
                |v| {
                    format!(
                        "{} {currency}",
                        crate::format::group_thousands(&format!("{v:.2}"))
                    )
                },
            )
        };
        let cell = slice(r, w * 0.5, w * 0.80);
        paint(
            ui,
            cell.translate(vec2(0., -6.)),
            &value,
            13.,
            kit::MEDIUM,
            theme::text_primary(),
            Align::Max,
        );
        right(ui, cell.translate(vec2(0., 10.)), f.note());
        if !privacy {
            f.percent(ui, change, 12.5);
        }
    } else {
        label(ui, slice(r, w * 0.27, w * 0.505), description);
        graph::spark(ui, slice(r, w * 0.515, w * 0.645).shrink2(vec2(0., 13.)), f);
        f.last(ui, slice(r, w * 0.65, w * 0.80), 13., true);
        f.percent(ui, change, 12.5);
    }
}
