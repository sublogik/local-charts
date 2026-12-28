//! Broker futures are grouped from returned contract metadata. A family is not a market:
//! only a genuine continuous series can open from its header. Dated rows retain their IDs.
use super::columns::{self, Columns};
use super::list::{self, RowOutput, RowState};
use super::{Item, Keys, PickMode, Rows, SymbolPicker};
use crate::i18n::{datetime, tr};
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Key as Arrow, Modifiers, Rect, Response, Sense, Ui, Vec2, pos2, vec2};
use local_charts_market::venue::search::SearchResult;
use local_charts_market_core::{
    DataSource,
    market::ibkr_listing::{self, FutureExpiry, Kind},
};
use std::collections::HashSet;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct Key {
    pub root: String,
    exchange: String,
    currency: String,
}

impl Key {
    /// The provider can return the same root on several venues or in multiple currencies.
    /// Never substitute one of those listings for the chart's own contract family.
    pub(super) fn matches(&self, result: &SearchResult) -> bool {
        result.source == DataSource::Ibkr
            && result
                .future
                .as_ref()
                .is_some_and(|details| details.root == self.root)
            && ibkr_listing::parse(&result.full_symbol).is_some_and(|listing| {
                matches!(listing.kind, Kind::Future | Kind::ContinuousFuture)
                    && listing.exchange == self.exchange
                    && listing.currency == self.currency
            })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Family {
    pub key: Key,
    pub open: bool,
    pub count: usize,
    // A dated sample supplies a title and terms if the provider has no continuous series.
    example: SearchResult,
    pick_continuous: bool,
}

impl Family {
    pub fn market(&self) -> Option<&SearchResult> {
        self.pick_continuous.then_some(&self.example)
    }

    pub fn action(&self) -> &'static str {
        if self.open {
            tr!("Hide contracts")
        } else {
            tr!("Show contracts")
        }
    }

    fn name(&self) -> &str {
        self.example
            .company()
            .and_then(|name| name.split(" · ").next())
            .unwrap_or(&self.key.root)
    }

    pub fn description(&self) -> &'static str {
        if self.pick_continuous {
            tr!("Continuous")
        } else {
            tr!("Dated contracts")
        }
    }

    fn point(&self) -> Option<String> {
        let id = &self.example.full_symbol;
        let source = self.example.source;
        let point = source.money_point_value(id);
        if !point.is_finite() || point <= 0.0 {
            return None;
        }
        let amount = if (point * 100.).fract().abs() < 1e-8 {
            format!("{point:.2}")
        } else {
            point.to_string()
        };
        let value = crate::format::in_currency(&amount, Some(&source.money_currency(id)));
        Some(tr!("1 pt = {value}", value = value))
    }
}

pub(super) fn is_dated(hit: &SearchResult) -> bool {
    hit.source == DataSource::Ibkr
        && hit.future.as_deref().is_some_and(|f| !f.continuous)
        && ibkr_listing::parse(&hit.full_symbol).is_some_and(|listing| listing.kind == Kind::Future)
}

/// Delivery and expiry differ for some markets. Sort by the last day where known, without
/// inventing a last trading day for a contract whose broker supplied only its month.
fn date_order(hit: &SearchResult) -> (u32, &str) {
    let date = hit
        .future
        .as_deref()
        .and_then(|f| f.expiry.or_else(|| f.month?.checked_mul(100)))
        .unwrap_or(u32::MAX);
    (date, &hit.full_symbol)
}

fn expiry(details: &FutureExpiry) -> String {
    if let Some(day) = details.expiry {
        let day = i64::from(day);
        datetime::date(day / 10000, day / 100 % 100, day % 100)
    } else if let Some(month) = details.month {
        datetime::month_year(i64::from(month / 100), i64::from(month % 100))
    } else {
        tr!("Expiry unavailable").to_owned()
    }
}

pub(super) fn group(
    hits: &[SearchResult],
    query: &str,
    expanded: &HashSet<Key>,
    mode: PickMode,
) -> Option<Vec<Item>> {
    // One root can trade on more than one venue. Every venue and currency
    // owns a separate fold state and only the dated contracts it actually lists.
    struct Group<'a> {
        key: Key,
        named_month: bool,
        continuous: Option<&'a SearchResult>,
        dates: Vec<&'a SearchResult>,
    }
    let mut groups: Vec<Group<'_>> = Vec::new();
    let mut other = Vec::new();
    let mut seen = HashSet::new();
    for hit in hits {
        let target = hit.future.as_deref().and_then(|details| {
            if hit.source != DataSource::Ibkr {
                return None;
            }
            let listing = ibkr_listing::parse(&hit.full_symbol)?;
            if !matches!(listing.kind, Kind::Future | Kind::ContinuousFuture) {
                return None;
            }
            let requested = ibkr_listing::future_query_for(
                query,
                &details.root,
                listing.exchange,
                listing.currency,
            )?;
            Some((details, requested))
        });
        let Some((details, requested)) = target else {
            other.push(hit);
            continue;
        };
        if !seen.insert(&hit.full_symbol) {
            continue;
        }
        let index = groups
            .iter()
            .position(|group| {
                group.key.root == requested.root
                    && group.key.exchange == requested.exchange
                    && group.key.currency == requested.currency
            })
            .unwrap_or_else(|| {
                groups.push(Group {
                    key: Key {
                        root: requested.root.to_owned(),
                        exchange: requested.exchange.to_owned(),
                        currency: requested.currency.to_owned(),
                    },
                    named_month: requested.month.is_some(),
                    dates: Vec::new(),
                    continuous: None,
                });
                groups.len() - 1
            });
        let group = &mut groups[index];
        if details.continuous && hit.source.is_continuous_future(&hit.full_symbol) {
            group.continuous.get_or_insert(hit);
        } else if is_dated(hit) && requested.matches_listing(hit.ticker(), details) {
            group.dates.push(hit);
        }
    }
    if groups.is_empty() {
        return None;
    }
    let preferred = ibkr_listing::future_query(query);
    groups.sort_by_key(|group| {
        let known = preferred.is_some_and(|request| {
            group.key.root == request.root
                && group.key.exchange == request.exchange
                && group.key.currency == request.currency
        });
        (
            group.continuous.is_none() && mode != PickMode::Watchlist,
            !known,
        )
    });
    let mut rows = Vec::new();
    for Group {
        key,
        named_month,
        continuous,
        mut dates,
    } in groups
    {
        dates.sort_by(|a, b| date_order(a).cmp(&date_order(b)));
        if named_month {
            // A typed expiry is already a choice. No parent or empty group above it.
            rows.extend(dates.into_iter().cloned().map(Item::Market));
            continue;
        }
        // CONTFUT is a history feed. A watchlist needs a quote-capable dated instrument.
        let pick_continuous = continuous.is_some() && mode != PickMode::Watchlist;
        if !pick_continuous && dates.is_empty() {
            continue;
        }
        let Some(example) = continuous.or_else(|| dates.first().copied()) else {
            continue;
        };
        let open = expanded.contains(&key);
        rows.push(Item::Family(Box::new(Family {
            key,
            open,
            count: dates.len(),
            example: example.clone(),
            pick_continuous,
        })));
        if open {
            rows.extend(dates.into_iter().cloned().map(Item::Market));
        }
    }
    rows.extend(other.into_iter().cloned().map(Item::Market));
    Some(rows)
}

impl SymbolPicker {
    /// An explicit lookup, like typing the prefix, works for a hidden source without
    /// changing feed preferences. Only unfold the chart's venue and currency.
    pub fn open_contracts(&mut self, ctx: &egui::Context, symbol: &str) {
        self.open_family(ctx, symbol, None);
    }

    /// Keep the normal watchlist picker semantics (including duplicates and keyboard actions).
    /// The chart that supplied the family is never a destination for this pick.
    pub fn open_watchlist_contracts(&mut self, ctx: &egui::Context, name: &str, symbol: &str) {
        self.open_family(ctx, symbol, Some(name));
    }

    fn open_family(&mut self, ctx: &egui::Context, symbol: &str, list: Option<&str>) {
        let Some(listing) =
            ibkr_listing::parse(symbol).filter(|listing| listing.kind == Kind::ContinuousFuture)
        else {
            return;
        };
        // A keyboard activation of the header or new-list dialog can open the picker in
        // this very frame. That Enter belongs to its opener, not the pending broker answer.
        kit::focus::take_return(ctx);
        let mode = if list.is_some() {
            PickMode::Watchlist
        } else {
            PickMode::Chart
        };
        self.open_seed(&format!("IBKR:{}", listing.ticker), mode);
        if let Some(name) = list {
            self.list_name = name.to_owned();
        }
        self.set_scope(super::Scope::Futures);
        let key = Key {
            root: listing.ticker.to_owned(),
            exchange: listing.exchange.to_owned(),
            currency: listing.currency.to_owned(),
        };
        self.expanded_futures.insert(key.clone());
        self.contract_target = Some(key);
    }

    /// Typing a delivery code into a chart shortcut stays on the same venue; replacing the
    /// query with a different symbol or provider resumes ordinary search.
    pub(super) fn retain_contract_target(&mut self) {
        let Some(key) = &self.contract_target else {
            return;
        };
        let lookup = self.lookup();
        let same_family = |query: &str| {
            ibkr_listing::future_query_for(query, &key.root, &key.exchange, &key.currency).is_some()
        };
        // A delivery suffix with no year yet or three of four digits entered becomes
        // parseable with one more digit. Only the user's own query goes to the broker.
        if lookup.venue == Some(DataSource::Ibkr)
            && (same_family(&lookup.query) || same_family(&format!("{}0", lookup.query)))
        {
            self.expanded_futures.insert(key.clone());
        } else {
            self.contract_target = None;
        }
    }

    pub(super) fn fold_family(&mut self, family: &Family) {
        self.pending_future = None;
        if family.count == 0 {
            return;
        }
        if family.open {
            self.expanded_futures.remove(&family.key);
        } else {
            self.expanded_futures.insert(family.key.clone());
        }
        self.reveal = true;
    }

    /// Enter while the Gateway is still looking up the requested contract waits for *that*
    /// reply. Editing the query or changing filters clears the request. Never auto-pick an
    /// unrelated stock if IBKR lacks the contract or rejects the request.
    pub(super) fn future_keys(&mut self, ctx: &egui::Context, rows: &Rows, keys: &mut Keys) {
        if keys.close || keys.scope || keys.up || keys.down {
            self.pending_future = None;
            return;
        }
        if keys.pick {
            self.pending_future = None;
            if self.selection_intent.manual.is_none()
                && self.lookup().requests_ibkr_future(self.scope)
            {
                self.pending_future = Some(std::mem::take(keys));
                self.search.ask_now();
                ctx.request_repaint();
            }
            return;
        }
        let (parent, family) = match rows.items.get(self.highlight) {
            Some(Item::Family(family)) if family.count > 0 => (self.highlight, family),
            Some(Item::Market(hit)) if is_dated(hit) => {
                let Some((index, Item::Family(family))) = rows.items[..self.highlight]
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, item)| matches!(item, Item::Family(_)))
                else {
                    return;
                };
                if !family.open || index + family.count < self.highlight {
                    return;
                }
                (index, family)
            }
            _ => return,
        };
        let key = if family.open {
            Arrow::ArrowLeft
        } else {
            Arrow::ArrowRight
        };
        if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key)) {
            self.highlight = parent;
            self.fold_family(family);
            ctx.request_repaint();
        }
    }

    /// This runs *after* the search field. An edit or a change of scope in the same
    /// frame as a broker reply must win over the Enter pressed for the old search.
    pub(super) fn take_future_selection(&mut self) -> Option<(Item, Keys)> {
        if self.pending_future.is_none()
            || self.search.waiting_for_future(&self.lookup(), self.scope)
        {
            return None;
        }
        let keys = self.pending_future.take()?;
        // Never trust the top-ranked row alone. An answered search can still
        // contain unrelated stocks, a different family, or a different month.
        let lookup = self.lookup();
        let matches = |item: &Item| match item {
            Item::Family(f) => ibkr_listing::future_query_for(
                &lookup.query,
                &f.key.root,
                &f.key.exchange,
                &f.key.currency,
            )
            .is_some_and(|query| query.month.is_none()),
            Item::Market(hit) if is_dated(hit) => {
                let Some(details) = hit.future.as_deref() else {
                    return false;
                };
                let Some(listing) = ibkr_listing::parse(&hit.full_symbol) else {
                    return false;
                };
                ibkr_listing::future_query_for(
                    &lookup.query,
                    &details.root,
                    listing.exchange,
                    listing.currency,
                )
                .is_some_and(|request| {
                    request.month.is_some() && request.matches_listing(hit.ticker(), details)
                })
            }
            _ => false,
        };
        if self.search.succeeded(&lookup, self.scope, DataSource::Ibkr)
            && let Some(item) = self.highlighted.as_ref().filter(|item| matches(item))
        {
            Some((item.clone(), keys))
        } else {
            self.selection_intent.missing = Some(DataSource::Ibkr);
            None
        }
    }
}

/// Keep the exchange and the feed on the parent. A contract only needs its
/// code, expiry and time remaining. Never draw a tree over the results.
const ACTIONS: f32 = columns::END + 2. * columns::MARK + 8.;
const INDENT: f32 = columns::PAD + columns::ICON + 10.;

fn text_at(
    ui: &Ui,
    at: egui::Pos2,
    text: &str,
    width: f32,
    size: f32,
    weight: f32,
    secondary: bool,
) -> f32 {
    let color = if secondary {
        theme::text_secondary()
    } else {
        theme::text_primary()
    };
    let line = kit::galley(ui, text, size, weight, color, width.max(1.));
    let right = at.x + line.size().x;
    ui.painter()
        .galley(at - vec2(0., line.size().y / 2.), line, color);
    right
}

pub(super) fn row(
    ui: &mut Ui,
    family: &Family,
    state: RowState,
    replacing: Option<&str>,
) -> (Response, RowOutput) {
    let history = if family.pick_continuous {
        tr!("Periodic updates")
    } else {
        tr!("Choose a dated contract to see quotes.")
    };
    let venue = format!("{} · IBKR · {}", family.key.exchange, family.key.currency);
    let width = ui.available_width();
    let narrow = width < 665.;
    let height = if narrow { 74. } else { 62. };
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let response = crate::ui::accessibility::label(
        response,
        format!(
            "{} · {} · {} · {} · {history}",
            family.key.root,
            family.name(),
            venue,
            family.description()
        ),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut out = RowOutput {
        hovered: response.hovered(),
        ..RowOutput::default()
    };
    list::paint_background(ui, rect, state.highlighted, response.hovered());
    if let Some(hit) = family.market() {
        out.opened_menu = response.secondary_clicked();
        list::context_menu(ui, &response, replacing, state, &mut out);
        list::marks(ui, rect, hit, state, &mut out);
    }
    let mid = rect.center().y;
    let count = format!("+{}", family.count);
    let right = rect.right() - ACTIONS;
    let fold_width = if family.count == 0 {
        0.
    } else {
        kit::digits(
            ui,
            &count,
            13.,
            kit::MEDIUM,
            theme::text_primary(),
            f32::INFINITY,
        )
        .size()
        .x + 34.
    };
    if family.count != 0 {
        let button =
            Rect::from_min_size(pos2(right - fold_width, mid - 17.), vec2(fold_width, 34.));
        let expand = ui.interact(
            button,
            ui.scope_id().with(("family", &family.key)),
            Sense::click(),
        );
        let expand = crate::ui::accessibility::label(expand, family.action())
            .on_hover_text(family.action())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        out.fold = expand.clicked();
        out.hovered |= expand.hovered();
        if expand.hovered() || expand.has_focus() {
            ui.painter().rect_filled(button, 5., theme::ink(16));
        }
        text_at(
            ui,
            pos2(button.left() + 6., mid),
            &count,
            fold_width - 27.,
            13.,
            kit::MEDIUM,
            false,
        );
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(button.right() - 12., mid), Vec2::splat(12.)),
            if family.open {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            },
            theme::text_secondary(),
        );
    }
    let logo = Rect::from_center_size(
        pos2(rect.left() + columns::PAD + columns::ICON * 0.5, mid),
        Vec2::splat(22.),
    );
    kit::source_logo::paint(ui, DataSource::Ibkr, logo);
    let left = rect.left() + INDENT;
    let edge = right - fold_width - 12.;
    let point = family.point();
    let meta = if narrow {
        venue
    } else {
        point
            .as_ref()
            .map_or_else(|| venue.clone(), |pt| format!("{venue}  ·  {pt}"))
    };
    let y = mid - if narrow { 18. } else { 10. };
    let ticker_end = text_at(
        ui,
        pos2(left, y),
        &family.key.root,
        (edge - left) * 0.4,
        15.,
        kit::SEMIBOLD,
        false,
    );
    let label = family.description();
    let end = text_at(
        ui,
        pos2(ticker_end + 10., y),
        label,
        (edge - ticker_end - 10.).max(0.),
        13.,
        kit::MEDIUM,
        true,
    );
    if !narrow {
        text_at(
            ui,
            pos2(end + 16., y),
            family.name(),
            edge - end - 16.,
            13.,
            kit::REGULAR,
            false,
        );
    } else {
        text_at(
            ui,
            pos2(left, mid),
            family.name(),
            edge - left,
            12.,
            kit::REGULAR,
            false,
        );
    }
    let y2 = mid + if narrow { 18. } else { 10. };
    let meta_end = text_at(
        ui,
        pos2(left, y2),
        &meta,
        (edge - left) * 0.56,
        12.,
        kit::REGULAR,
        true,
    );
    text_at(
        ui,
        pos2(meta_end + 14., y2),
        history,
        edge - meta_end - 14.,
        12.,
        kit::REGULAR,
        true,
    );
    out.pick |= response.clicked() && !out.fold && !out.add && !out.overlay;
    let tip = [family.name(), point.as_deref().unwrap_or(""), history]
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (response.on_hover_text(tip), out)
}

/// One column layout for the heading and all the contracts below it.
fn contract_cells(ui: &Ui, rect: Rect, row: Option<(&str, &str, &str)>) {
    let left = rect.left() + INDENT;
    let right = rect.right() - ACTIONS - 8.;
    let width = right - left;
    let show_days = width > 288.;
    let expiry = left
        + if show_days {
            width * 0.37
        } else {
            width * 0.45
        };
    let y = rect.center().y;
    let (symbol, date, days) =
        row.unwrap_or_else(|| (tr!("Symbol"), tr!("Expiry date"), tr!("Days")));
    let heading = row.is_none();
    let size = if heading { 11.5 } else { 13. };
    text_at(
        ui,
        pos2(left, y),
        symbol,
        expiry - left - 8.,
        size,
        if heading { kit::MEDIUM } else { kit::SEMIBOLD },
        heading,
    );
    text_at(
        ui,
        pos2(expiry, y),
        date,
        right - expiry - if show_days { 70. } else { 0. },
        size,
        kit::REGULAR,
        heading,
    );
    if show_days {
        let ink = theme::text_secondary();
        let line = kit::digits(ui, days, size, kit::MEDIUM, ink, 65.);
        ui.painter().galley(
            pos2(right - line.size().x, y - line.size().y / 2.),
            line,
            ink,
        );
    }
}

pub(super) fn contract_heading(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::hover());
    contract_cells(ui, rect, None);
}

/// Dated rows use the same comparison, context-menu and plus actions as ordinary markets.
pub(super) fn contract(
    ui: &mut Ui,
    hit: &SearchResult,
    state: RowState,
    replacing: Option<&str>,
    columns: &Columns,
    grouped: bool,
) -> (Response, RowOutput) {
    let details = hit.future.as_deref().expect("a dated future");
    let listing = ibkr_listing::parse(&hit.full_symbol).expect("a qualified future");
    let date = expiry(details);
    let different = details
        .month
        .zip(details.expiry)
        .is_some_and(|(month, day)| month != day / 100);
    let height = if different || !grouped { 48. } else { 35. };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    let response = crate::ui::accessibility::label(
        response,
        format!("{} · {date} · {}", hit.ticker(), listing.exchange),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut out = RowOutput {
        hovered: response.hovered(),
        opened_menu: response.secondary_clicked(),
        ..RowOutput::default()
    };
    list::context_menu(ui, &response, replacing, state, &mut out);
    if !ui.is_rect_visible(rect) {
        return (response, out);
    }
    list::paint_background(ui, rect, state.highlighted, response.hovered());
    list::marks(ui, rect, hit, state, &mut out);
    out.pick |= response.clicked() && !out.add && !out.overlay;
    let month = details
        .month
        .filter(|_| different)
        .map(|month| datetime::month_year(i64::from(month / 100), i64::from(month % 100)));
    if grouped {
        let remaining = details.expiry.map_or_else(
            || "—".to_owned(),
            |date| {
                use local_charts_market_core::{calendar::days_from_civil, market::session};
                let date = i64::from(date);
                let day = days_from_civil(date / 10000, date / 100 % 100, date % 100);
                (day - session::local_day(crate::clock::now_ms()))
                    .max(0)
                    .to_string()
            },
        );
        let body = if let Some(month) = month.as_ref() {
            text_at(
                ui,
                pos2(rect.left() + INDENT, rect.center().y + 9.),
                month,
                rect.width() * 0.28,
                11.5,
                kit::REGULAR,
                true,
            );
            rect.translate(vec2(0., -8.))
        } else {
            rect
        };
        contract_cells(ui, body, Some((hit.ticker(), &date, &remaining)));
    } else {
        let x = rect.left() + columns.symbol;
        let under = if columns.description.is_none() {
            &date
        } else {
            month.as_deref().unwrap_or_default()
        };
        list::two_lines(ui, rect, x, columns.symbol_width, hit.ticker(), under);
        if let Some(offset) = columns.description {
            text_at(
                ui,
                pos2(rect.left() + offset, rect.center().y),
                &date,
                columns.description_width,
                13.,
                kit::REGULAR,
                false,
            );
        }
        list::venue_block(
            ui,
            rect,
            columns,
            (DataSource::Ibkr, listing.exchange),
            &format!("IBKR · {}", listing.currency),
        );
    }
    (response, out)
}
