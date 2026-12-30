//! Broker futures are grouped from returned contract metadata. A family is not a market:
//! only a genuine continuous series can open from its header. Dated rows retain their IDs.
use super::cells::{band, heading, label, market, paint, right, slice};
use super::contracts::{self, Kind, ibkr_listing};
use super::graph;
use super::list::{self, RowOutput, RowState};
use super::{Item, Keys, PickMode, Rows, SymbolPicker};
use crate::i18n::tr;
use crate::model::watchlist::quote;
use crate::ui::chart::picker_kit::artwork::result_icon;
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Key as Arrow, Modifiers, Rect, Response, Sense, Ui, Vec2, pos2, vec2};
use local_charts_market::venue::search::SearchResult;
use local_charts_market_core::DataSource;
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
            self.chose_row(&rows.items[parent]);
            self.highlighted = Some(rows.items[parent].clone());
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

/// The family is a heading, followed by the continuous series only when one exists.
/// Keep the disclosure distinct from the historical market's own hit target.
pub(super) fn row(
    ui: &mut Ui,
    family: &Family,
    state: RowState,
    replacing: Option<&str>,
) -> (Response, RowOutput) {
    let w = ui.available_width();
    let (_, area) = ui.allocate_space(vec2(w, 126.));
    let r = band(area, 78., 126.);
    let response = ui.interact(
        r,
        ui.scope_id()
            .with(("series", &family.key, &family.example.full_symbol)),
        Sense::click(),
    );
    let response = crate::ui::accessibility::label(
        response,
        format!(
            "{} · {} · {} · {}",
            family.key.root,
            family.name(),
            family.key.exchange,
            family.description()
        ),
    );
    let mut out = RowOutput {
        hovered: response.hovered(),
        ..Default::default()
    };
    if !ui.is_rect_visible(area) {
        return (response, out);
    }
    let head = band(area, 0., 78.);
    let icon = Rect::from_center_size(pos2(head.left() + 34., head.center().y), Vec2::splat(40.));
    result_icon(ui, icon, &family.example);
    let compact = w < 700.;
    let main = slice(head, 69., if compact { w - 15. } else { w * 0.72 - 8. });
    let ticker = paint(
        ui,
        band(main, 11., 42.),
        &family.key.root,
        18.,
        kit::SEMIBOLD,
        theme::text_primary(),
        egui::Align::Min,
    );
    let mut title = band(main, 11., 42.);
    title.min.x = ticker.right() + 14.;
    paint(
        ui,
        title,
        family.name(),
        15.,
        kit::REGULAR,
        theme::text_primary(),
        egui::Align::Min,
    );
    let venue = format!("{} · {} · IBKR", family.key.exchange, family.key.currency);
    let mut line = band(main, 40., 65.);
    if compact {
        line.max.x = head.left() + w * 0.66;
    }
    line.min.x = label(ui, line, &venue).right() + 12.;
    if let Some(terms) = contracts::terms(&family.example) {
        let amount = crate::format::in_currency(&terms.point.to_string(), Some(&terms.currency));
        label(ui, line, &tr!("1 pt = {value}", value = amount));
        let price = quote::market_price_text(
            family.example.source,
            &family.example.full_symbol,
            terms.tick,
        );
        let value = crate::format::in_currency(
            &(terms.tick * terms.point).to_string(),
            Some(&terms.currency),
        );
        let ticks = format!("{}  {price}  ·  {value}", tr!("Tick size"));
        let tick_slot = if compact {
            slice(band(head, 40., 65.), w * 0.67, w - 15.)
        } else {
            slice(head, w * 0.72, w - 18.)
        };
        right(ui, tick_slot, &ticks);
    }
    list::paint_separator(ui, head);
    list::paint_background(ui, r, state.highlighted, response.hovered());
    let end = if family.market().is_some() {
        w - 74.
    } else {
        w - 10.
    };
    let count = format!("+{}", family.count);
    let fold_width = if family.count > 0 {
        let text = if compact {
            0.
        } else {
            kit::galley(
                ui,
                family.action(),
                12.,
                kit::REGULAR,
                theme::text_primary(),
                f32::INFINITY,
            )
            .size()
            .x
        };
        (text + 74.).min(w * 0.31)
    } else {
        0.
    };
    if family.count > 0 {
        let button = slice(r, end - fold_width, end).shrink2(vec2(0., 5.));
        let fold = ui.interact(
            button,
            ui.scope_id().with(("family", &family.key)),
            Sense::click(),
        );
        let fold =
            crate::ui::accessibility::label(fold, family.action()).on_hover_text(family.action());
        out.fold = fold.clicked();
        out.hovered |= fold.hovered();
        if fold.hovered() {
            ui.painter().rect_filled(button, 6., theme::ink(16));
        }
        label(ui, slice(button, 4., 41.), &count);
        if !compact {
            label(ui, slice(button, 43., fold_width - 22.), family.action());
        }
        icons::paint(
            ui.painter(),
            Rect::from_center_size(
                pos2(button.right() - 12., button.center().y),
                Vec2::splat(13.),
            ),
            if family.open {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            },
            theme::text_secondary(),
        );
    }
    let left = if compact { 12. } else { 26. };
    let right = end - fold_width - 7.;
    if let Some(hit) = family.market() {
        out.opened_menu = response.secondary_clicked();
        list::context_menu(ui, &response, replacing, state, &mut out);
        list::marks(ui, r, hit, state, &mut out);
        heading(ui, slice(r, left, w * 0.16), hit.ticker());
        paint(
            ui,
            slice(r, w * 0.165, w * 0.325),
            family.description(),
            13.5,
            kit::MEDIUM,
            theme::text_primary(),
            egui::Align::Min,
        );
        let info = slice(r, w * 0.33, right);
        let end = label(ui, info, tr!("Historical"));
        let mut cadence = info;
        cadence.min.x = end.right() + 10.;
        label(ui, cadence, tr!("Periodic updates"));
    } else {
        heading(ui, slice(r, left, w * 0.31), family.description());
        label(
            ui,
            slice(r, w * 0.32, right),
            tr!("Choose a dated contract to see quotes."),
        );
    }
    out.pick |= response.clicked() && !out.fold && !out.overlay && !out.add;
    (response, out)
}

struct MonthColumns {
    symbol: Rect,
    delivery: Rect,
    expiry: Rect,
    days: Rect,
    volume: Rect,
    last: Rect,
    change: Rect,
    spark: Rect,
}

impl MonthColumns {
    fn new(r: Rect) -> Self {
        let width = r.width() - 74.;
        let cell = |a: f32, b: f32| slice(r, width * a, width * b - 5.);
        if width < 665. {
            // On a small chart, keep the full month and the actual last trade date.
            // Putting the two dates on separate lines also leaves room for the year.
            let with_days = width >= 400.;
            let dates = cell(0.195, if with_days { 0.49 } else { 0.58 });
            return Self {
                symbol: slice(r, 12., width * 0.19 - 4.),
                delivery: dates.translate(vec2(0., -8.)),
                expiry: dates.translate(vec2(0., 9.)),
                days: if with_days {
                    cell(0.49, 0.59)
                } else {
                    Rect::NOTHING
                },
                volume: Rect::NOTHING,
                last: cell(0.60, 0.81),
                change: cell(0.82, 1.),
                spark: Rect::NOTHING,
            };
        }
        Self {
            symbol: slice(r, 26., width * 0.16 - 4.),
            delivery: cell(0.16, 0.34),
            expiry: cell(0.345, 0.485),
            days: cell(0.485, 0.55),
            volume: cell(0.565, 0.73),
            last: cell(0.73, 0.84),
            change: cell(0.84, 0.925),
            spark: cell(0.935, 1.),
        }
    }
}

pub(super) fn contract_heading(ui: &mut Ui) {
    let w = ui.available_width();
    let (_, r) = ui.allocate_space(vec2(w, 37.));
    let c = MonthColumns::new(r);
    label(ui, c.symbol, tr!("Symbol"));
    label(ui, c.delivery, tr!("Delivery"));
    label(ui, c.expiry, tr!("Expiry date"));
    right(ui, c.days, tr!("Days"));
    if w >= 739. {
        right(ui, c.volume, tr!("Volume"));
        right(ui, c.spark, tr!("Today"));
    }
    right(ui, c.last, tr!("Last"));
    right(ui, c.change, tr!("Change"));
}

impl SymbolPicker {
    pub(super) fn max_volume(&self, rows: &Rows, index: usize, count: usize) -> f64 {
        (index..index + count)
            .filter_map(|n| {
                let hit = rows.get(n)?.market()?;
                let quote = self.prices.read(&market(hit))?;
                let volume = quote.volume?;
                (volume.is_finite() && volume > 0. && quote.freshness.is_current())
                    .then_some(volume)
            })
            .fold(0., f64::max)
    }

    pub(super) fn contract_row(
        &mut self,
        ui: &mut Ui,
        hit: &SearchResult,
        state: RowState,
        replacing: Option<&str>,
        grouped: bool,
        max: f64,
    ) -> (Response, RowOutput) {
        let details = hit.future.as_deref().expect("dated contract");
        let w = ui.available_width();
        let (_, r) = ui.allocate_space(vec2(w, 46.));
        let response = ui.interact(r, list::row_id(ui, hit, "month"), Sense::click());
        let mut out = RowOutput::default();
        if !ui.is_rect_visible(r) {
            return (response, out);
        }
        let dates = contracts::dates(details, crate::clock::now_ms());
        let expiry = dates.expiry.as_deref().unwrap_or("—");
        let delivery = dates.delivery.as_deref().unwrap_or("—");
        let days = dates
            .remaining
            .map_or_else(|| "—".to_owned(), |n| n.to_string());
        let response = crate::ui::accessibility::label(
            response,
            format!("{} · {delivery} · {expiry}", hit.ticker()),
        );
        out.hovered = response.hovered();
        out.opened_menu = response.secondary_clicked();
        list::context_menu(ui, &response, replacing, state, &mut out);
        list::paint_background(ui, r, state.highlighted, out.hovered);
        list::marks(ui, r, hit, state, &mut out);
        out.pick |= response.clicked() && !out.add && !out.overlay;
        let c = MonthColumns::new(r);
        let wide = w >= 739.;
        let f = self.figures(ui, market(hit), wide);
        if grouped {
            heading(ui, c.symbol, hit.ticker());
        } else {
            heading(ui, c.symbol.translate(vec2(0., -8.)), hit.ticker());
            if let Some(listing) = super::describe::listing(hit) {
                label(ui, c.symbol.translate(vec2(0., 9.)), &listing);
            }
        }
        paint(
            ui,
            c.delivery,
            delivery,
            13.,
            kit::REGULAR,
            theme::text_primary(),
            egui::Align::Min,
        );
        label(ui, c.expiry, expiry);
        right(ui, c.days, &days);
        if wide {
            let volume = f
                .quote
                .as_ref()
                .and_then(|q| q.volume)
                .filter(|n| n.is_finite() && *n >= 0. && f.status.is_current());
            let number = volume.map_or_else(
                || "—".to_owned(),
                |n| crate::format::group_thousands(&n.to_string()),
            );
            let text = right(ui, c.volume, &number);
            if let Some(volume) = volume.filter(|v| *v > 0. && max > 0.) {
                let width = (text.left() - c.volume.left() - 10.).clamp(0., 47.);
                if width > 5. {
                    let track = Rect::from_min_size(
                        pos2(c.volume.left(), r.center().y - 3.),
                        vec2(width, 6.),
                    );
                    ui.painter().rect_filled(track, 1., theme::ink(22));
                    ui.painter().rect_filled(
                        slice(track, 0., width * (volume / max).min(1.) as f32),
                        1.,
                        theme::ink(155),
                    );
                }
            }
            graph::spark(ui, c.spark.shrink2(vec2(0., 10.)), &f);
        }
        f.last(ui, c.last, 13.5, true);
        f.percent(ui, c.change, 12.5);
        let tip = format!(
            "{}\n{delivery} · {expiry}\n{}",
            hit.symbol,
            f.status.label()
        );
        (response.on_hover_text(tip), out)
    }
}
