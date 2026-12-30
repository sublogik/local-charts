//! A keyboard choice belongs to the ticker the person typed, not to the
//! first network response. A deliberate row selection always takes priority.
use super::{
    DataSource, InstrumentId, Item, Keys, Lookup, Rows, Scope, SearchResult, SymbolPicker,
};
use crate::i18n::tr;
use crate::ui::{kit, theme};
use eframe::egui::{Context, Rect, Ui, pos2};

#[derive(Default)]
pub(super) struct Selection {
    waiting: Option<(DataSource, Keys)>,
    waiting_best: Option<Keys>,
    waiting_contract: Option<Keys>,
    pub(super) missing: Option<DataSource>,
    pub(super) announced: bool,
    /// Keep a keyboard-selected listing stable if another feed inserts
    /// rows above it. A stationary cursor does not count as a choice.
    pub(super) manual: Option<InstrumentId>,
    pub(super) after_edit: Option<Keys>,
}

fn identity(item: &Item) -> Option<InstrumentId> {
    item.market()
        .map(|hit| InstrumentId::new(hit.source, &hit.full_symbol))
}

/// A complete pair is unambiguous even when the preferred feeds serve other markets.
/// Never interpret a base alone as a request for an arbitrary quote or derivative.
fn pair_rank(hit: &SearchResult, query: &str) -> Option<u8> {
    let base = hit.base.as_deref()?;
    let quote = hit.quote.as_deref()?;
    let query = query.trim();
    if base.is_empty()
        || quote.is_empty()
        || base.eq_ignore_ascii_case(query)
        || !Scope::Crypto.shows(hit)
        || hit.event.is_some()
    {
        return None;
    }
    if hit.ticker().eq_ignore_ascii_case(query) || hit.full_symbol.eq_ignore_ascii_case(query) {
        return Some(0);
    }
    let clean = |s: &str| s.replace(['.', '/', '_', '-'], "").to_ascii_uppercase();
    let pair = clean(query);
    (pair == clean(hit.ticker()) && pair == clean(&format!("{base}{quote}"))).then_some(1)
}

fn exact(hit: &SearchResult, source: DataSource, query: &str) -> bool {
    if hit.source != source || hit.event.is_some() {
        return false;
    }
    let query = query.trim();
    if hit.ticker().eq_ignore_ascii_case(query) || hit.full_symbol.eq_ignore_ascii_case(query) {
        return true;
    }
    // Pairs have multiple provider spellings (EUR.USD, EUR_USD, BTC-USD).
    // A class share's punctuation is significant: BRK.B is not BRKB.
    if hit.base.is_some() && hit.quote.is_some() {
        let clean = |s: &str| s.replace(['.', '/', '_', '-'], "").to_ascii_uppercase();
        return clean(hit.ticker()) == clean(query)
            || hit
                .base
                .as_deref()
                .is_some_and(|base| base.eq_ignore_ascii_case(query));
    }
    if matches!(
        source,
        DataSource::Ibkr
            | DataSource::Yahoo
            | DataSource::Schwab
            | DataSource::Alpaca
            | DataSource::Massive
    ) && source.is_us_stock(&hit.full_symbol)
        && let Some((root, class)) = query.rsplit_once(['.', '-', '/'])
        && !root.is_empty()
        && root.bytes().all(|b| b.is_ascii_alphabetic())
        && class.len() == 1
        && class.as_bytes()[0].is_ascii_alphabetic()
        && let Some((ticker, suffix)) = hit.ticker().rsplit_once(['.', '-', '/'])
        && root.eq_ignore_ascii_case(ticker)
        && class.eq_ignore_ascii_case(suffix)
    {
        return true;
    }
    if source == DataSource::Ibkr {
        return local_charts_market_core::market::ibkr_listing::parse(&hit.full_symbol)
            .is_some_and(|listing| {
                listing.kind == local_charts_market_core::market::ibkr_listing::Kind::Forex
            })
            && hit
                .ticker()
                .replace('.', "")
                .eq_ignore_ascii_case(&query.replace('/', ""));
    }
    false
}

impl SymbolPicker {
    pub(super) fn cancel_selection(&mut self) {
        self.pending_future = None;
        self.selection_intent = Selection::default();
    }

    fn priority(&self, lookup: &Lookup) -> Vec<DataSource> {
        if !self.scope.searches()
            || self.scope == Scope::Predictions
            || self.in_chain()
            || lookup.is_empty()
            || lookup.formula.is_some()
            || lookup.unsupported.is_some()
            || lookup.requests_ibkr_future(self.scope)
            || lookup.query.trim().contains(char::is_whitespace)
        {
            return Vec::new();
        }
        let order = match lookup.venue {
            Some(only) => [Some(only), None, None],
            None => self.feeds.order(),
        };
        order
            .into_iter()
            .flatten()
            .filter(|&feed| {
                self.scope.includes(feed)
                    && lookup.allows(feed)
                    && !matches!(
                        feed,
                        DataSource::Custom
                            | DataSource::Formula
                            | DataSource::Polymarket
                            | DataSource::Kalshi
                    )
            })
            .collect()
    }

    pub(super) fn rank_preferred(&self, lookup: &Lookup, hits: &mut [SearchResult]) {
        let order = self.priority(lookup);
        if !order.is_empty() {
            // Stable, so the provider's own tie-breaks between same-ticker listings stand.
            hits.sort_by_key(|hit| {
                order
                    .iter()
                    .position(|&source| exact(hit, source, &lookup.query))
                    .unwrap_or(order.len())
            });
        }
    }

    pub(super) fn restore_highlight(&mut self, rows: &Rows) {
        if let Some(manual) = &self.selection_intent.manual
            && rows.get(self.highlight).and_then(identity).as_ref() != Some(manual)
            && let Some(i) = rows
                .iter()
                .position(|row| identity(row).as_ref() == Some(manual))
        {
            self.highlight = i;
        }
    }

    pub(super) fn chose_row(&mut self, row: &Item) {
        self.cancel_selection();
        if self.scope.searches() && !self.in_chain() && self.scope != Scope::Predictions {
            self.selection_intent.manual = identity(row);
        }
    }

    pub(super) fn prefer_on_enter(&mut self, ctx: &Context, keys: &mut Keys, searching: bool) {
        if keys.close || keys.scope || keys.back {
            self.cancel_selection();
            return;
        }
        if keys.up || keys.down {
            if let Some(row) = self.highlighted.clone() {
                self.chose_row(&row);
            } else {
                self.cancel_selection();
            }
            return;
        }
        if self.in_chain() {
            if self.options.requested().is_some() {
                if keys.pick && searching {
                    self.selection_intent.waiting_contract = Some(std::mem::take(keys));
                    ctx.request_repaint();
                } else if !searching
                    && let Some(saved) = self.selection_intent.waiting_contract.take()
                {
                    *keys = saved;
                }
            }
            return;
        }
        if !keys.pick {
            return;
        }
        if let Some(manual) = &self.selection_intent.manual {
            if self.highlighted.as_ref().and_then(identity).as_ref() != Some(manual) {
                // A disappearing or filtered row must not switch the chart.
                keys.pick = false;
                self.cancel_selection();
            }
            return;
        }
        let lookup = self.lookup();
        let Some(&feed) = self.priority(&lookup).first() else {
            if searching
                && self
                    .highlighted
                    .as_ref()
                    .and_then(Item::market)
                    .is_none_or(|hit| !self.search.answered(&lookup, self.scope, hit.source))
                && !lookup.is_empty()
                && !lookup.requests_ibkr_future(self.scope)
                && !self.in_chain()
                && self.scope.searches()
                && self.scope != Scope::Predictions
            {
                self.selection_intent.waiting_best = Some(std::mem::take(keys));
                self.search.ask_now();
                ctx.request_repaint();
            }
            return;
        };
        let answered = self.search.answered(&lookup, self.scope, feed);
        // A filtered venue has no competing provider. Preserve ordinary
        // Enter for its already-visible name / prefix matches.
        if lookup.venue.is_some() && answered {
            return;
        }
        self.selection_intent.missing = None;
        self.selection_intent.announced = false;
        self.selection_intent.waiting = Some((feed, std::mem::take(keys)));
        self.search.ask_now();
        ctx.request_repaint();
    }

    /// Called after TextEdit and the filter controls: edits on the same
    /// frame as a completion supersede the old request.
    pub(super) fn take_preferred(&mut self, rows: &Rows, searching: bool) -> Option<(Item, Keys)> {
        if self.selection_intent.waiting_best.is_some() {
            // With no preferred feed and no visible result at the time of
            // submission, an early partial name is not the user's ticker.
            let lookup = self.lookup();
            if let Some(row) = rows.iter().find(|row| {
                row.market().is_some_and(|hit| {
                    self.search.succeeded(&lookup, self.scope, hit.source)
                        && exact(hit, hit.source, &lookup.query)
                })
            }) {
                return Some((row.clone(), self.selection_intent.waiting_best.take()?));
            }
            if !searching {
                self.selection_intent.waiting_best = None;
            }
            return None;
        }
        self.selection_intent.waiting.as_ref()?;
        let lookup = self.lookup();
        let order = self.priority(&lookup);
        // All requests run concurrently. A fast fallback must never
        // overtake a slower exact match higher in the user's list.
        let mut needs_setup = None;
        for &source in &order {
            if !self.search.answered(&lookup, self.scope, source) {
                let waiting = self.selection_intent.waiting.as_mut()?;
                waiting.0 = source;
                return None;
            }
            if self.search.succeeded(&lookup, self.scope, source)
                && let Some(item) = rows.items.iter().find(|row| {
                    row.market()
                        .is_some_and(|hit| exact(hit, source, &lookup.query))
                })
            {
                // A feed can have a searchable public catalogue even when its
                // price service needs a key. Try the user's next exact match.
                if order.len() > 1
                    && super::SettingsPage::for_source(source)
                        .is_some_and(|page| !page.has_credentials())
                {
                    needs_setup.get_or_insert(item);
                    continue;
                }
                let (_, keys) = self.selection_intent.waiting.take()?;
                return Some((item.clone(), keys));
            }
        }
        if let Some(item) = needs_setup {
            let (_, keys) = self.selection_intent.waiting.take()?;
            return Some((item.clone(), keys));
        }
        // The search also shows enabled venues outside the priority list. A typed
        // pair can use one of those after the user's choices have been exhausted.
        // The literal ticker wins over a punctuation alias in the same list.
        if lookup.venue.is_none() && matches!(self.scope, Scope::All | Scope::Crypto) {
            let candidate = rows
                .items
                .iter()
                .filter_map(|row| {
                    let hit = row.market()?;
                    let rank = pair_rank(hit, &lookup.query)?;
                    (lookup.allows(hit.source)
                        && !order.contains(&hit.source)
                        && self.search.succeeded(&lookup, self.scope, hit.source))
                    .then_some((rank, row))
                })
                .min_by_key(|(rank, _)| *rank);
            if let Some((_, item)) = candidate {
                let (_, keys) = self.selection_intent.waiting.take()?;
                return Some((item.clone(), keys));
            }
            // Enter can arrive in the same frame as the final character. Keep
            // the intent until the enabled crypto providers have answered.
            if searching
                && let Some(pending) = Scope::Crypto.venues().into_iter().find(|&source| {
                    self.scope.includes(source)
                        && lookup.allows(source)
                        && self.search.pending_for(&lookup, self.scope, source)
                })
            {
                self.selection_intent.waiting.as_mut()?.0 = pending;
                return None;
            }
        }
        self.selection_intent.waiting = None;
        self.selection_intent.missing = order.first().copied();
        None
    }

    pub(super) fn preferred_status(&self, ui: &Ui, full: Rect, top: f32) -> f32 {
        let message = if let Some((source, _)) = &self.selection_intent.waiting {
            tr!("Waiting for {feed}…", feed = source.display_name())
        } else if self.selection_intent.missing.is_some() {
            tr!(
                "No exact match from your selected feeds. Use the arrows or click a result to choose another listing."
            ).to_owned()
        } else {
            return top;
        };
        let galley = kit::paragraph(
            ui,
            &message,
            kit::size::BODY,
            kit::MEDIUM,
            theme::text_secondary(),
            full.width() - 40.,
        );
        let bottom = top + galley.size().y + 16.;
        ui.painter().galley(
            pos2(full.left() + 20., top + 8.),
            galley,
            theme::text_secondary(),
        );
        bottom
    }
}
