//! A miss offers searches, never instruments. Even an exact correction has to go
//! back through the typed-query path, including its feed and venue checks.

use super::cells::{band, heading, label, paint, slice};
use super::{
    DataSource, Keys, Listing, Lookup, Rows, Scope, SearchResult, SymbolPicker, list, local, notice,
};
use crate::i18n::tr;
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Align, Rect, Sense, Ui, Vec2, pos2, vec2};

#[derive(Clone, Copy)]
enum Kind {
    Ticker,
    Venue,
    Company,
    Broaden,
    Clear,
}

pub(super) struct Suggestions {
    scope: Scope,
    lookup: Lookup,
    choices: Vec<(Kind, String)>,
    index: Option<usize>,
}

/// Try a transposition or a repeated key against the sorted, loaded ticker index.
/// No scan through the instruments and no network for a possible spelling.
fn nearby(text: &str) -> impl Iterator<Item = String> {
    let raw = text.as_bytes();
    let mut choices = Vec::new();
    if (3..=15).contains(&raw.len())
        && raw.iter().all(u8::is_ascii_alphanumeric)
        && raw.iter().any(u8::is_ascii_alphabetic)
    {
        for n in 1..raw.len() {
            let mut changed = raw.to_vec();
            if raw[n] == raw[n - 1] {
                changed.remove(n);
            } else {
                changed.swap(n - 1, n);
            }
            choices.push(String::from_utf8(changed).expect("ASCII ticker"));
        }
    }
    choices.into_iter()
}

impl SymbolPicker {
    fn correction(&self, lookup: &Lookup) -> Option<SearchResult> {
        let sources = lookup.searched(self.scope);
        for word in nearby(lookup.query.trim()) {
            for catalog in [
                &self.saved,
                self.watchlists.catalog(),
                local::Catalog::fixed(),
            ] {
                for &source in &sources {
                    if let Some(hit) = catalog.exact_ticker(source, self.scope, &word) {
                        return Some(hit.clone());
                    }
                }
            }
        }
        None
    }

    fn suggestions(&self, lookup: Lookup) -> Suggestions {
        let scope = self.scope;
        let mut choices = Vec::new();
        if let Some(hit) = self.correction(&lookup) {
            let ticker = hit.ticker();
            let corrected = self.query.split_once(':').map_or_else(
                || ticker.to_owned(),
                |(prefix, _)| format!("{prefix}:{ticker}"),
            );
            choices.push((Kind::Ticker, corrected.clone()));
            // Offer only prefixes the actual parser resolves to the same provider and ticker.
            let source = hit.source.watchlist_slug().to_ascii_uppercase();
            let prefixes = [super::listing::venue(&hit), Some(source.as_str())];
            for prefix in prefixes.into_iter().flatten() {
                let text = format!("{prefix}:{ticker}");
                let parsed = Lookup::of(&text, scope, None);
                if parsed.venue == Some(hit.source)
                    && parsed.query.eq_ignore_ascii_case(ticker)
                    && self.query.trim() != text
                    && !corrected.eq_ignore_ascii_case(&text)
                {
                    choices.push((Kind::Venue, text));
                    break;
                }
            }
            if !self.query.contains(':')
                && let Some(name) =
                    crate::service::discovery::names::listed_company(&hit).filter(|name| {
                        !name.is_empty()
                            && !name.eq_ignore_ascii_case(ticker)
                            && !name.contains(['\n', '\r', ':'])
                            && name.len() <= 128
                            && Lookup::of(name, scope, Some(hit.source)).formula.is_none()
                    })
            {
                choices.push((Kind::Company, name.to_owned()));
            }
        }
        if choices.is_empty() {
            if lookup.venue.is_some() || self.scope != Scope::All {
                choices.push((Kind::Broaden, lookup.query.clone()));
            }
            choices.push((Kind::Clear, String::new()));
        }
        Suggestions {
            scope,
            lookup,
            choices,
            index: None,
        }
    }

    pub(super) fn retry_keys(&mut self, listing: &Listing, rows: &Rows, keys: &mut Keys) {
        self.retry_pick = None;
        if !rows.is_empty() || listing.searching || self.query.trim().is_empty() {
            self.retry = None;
            return;
        }
        let lookup = self.lookup();
        if lookup.is_empty()
            || !matches!(
                self.scope,
                Scope::All
                    | Scope::Crypto
                    | Scope::Stocks
                    | Scope::Etfs
                    | Scope::Forex
                    | Scope::Indices
            )
            || lookup.requests_ibkr_future(self.scope)
            || lookup.formula.is_some()
            || lookup.unsupported.is_some()
            || lookup.outside(self.scope).is_some()
            || lookup.venue == Some(DataSource::Custom)
            || (lookup.searched(self.scope).is_empty() && !self.offers_own_series())
            || notice::empty_list_failure(listing, &lookup, self.scope).is_some()
            || self.selection_intent.missing.is_some()
        {
            self.retry = None;
            return;
        }
        if self
            .retry
            .as_ref()
            .is_none_or(|s| s.scope != self.scope || s.lookup != lookup)
        {
            self.retry = Some(self.suggestions(lookup));
        }
        let s = self.retry.as_mut().unwrap();
        let n = s.choices.len();
        if keys.down || keys.up {
            s.index = Some(if keys.down {
                s.index.map_or(0, |i| (i + 1) % n)
            } else {
                s.index.map_or(n - 1, |i| (i + n - 1) % n)
            });
            keys.down = false;
            keys.up = false;
        }
        if keys.pick {
            self.retry_pick = s.index;
            keys.pick = false;
        }
    }

    pub(super) fn apply_retry(&mut self, ctx: &egui::Context) {
        let Some(index) = self.retry_pick.take() else {
            return;
        };
        let Some(state) = self.retry.take() else {
            return;
        };
        let Some((kind, next)) = state.choices.get(index) else {
            return;
        };
        self.cancel_selection();
        if matches!(kind, Kind::Broaden) {
            self.set_scope(Scope::All);
            self.set_venue(None);
        }
        self.query = next.clone();
        self.on_edit();
        self.selection = Some(egui::text::CCursorRange::one(egui::text::CCursor::new(
            self.query.chars().count(),
        )));
        self.focus_frames = super::FOCUS_FRAMES;
        self.search.ask_now();
        ctx.request_repaint();
    }
}

impl Suggestions {
    pub(super) fn selected(&self) -> bool {
        self.index.is_some()
    }

    pub(super) fn paint(&mut self, ui: &mut Ui, detail: &str) -> Option<usize> {
        let r = ui.available_rect_before_wrap().shrink2(vec2(14., 0.));
        let w = r.width();
        let area = band(r, 10., 79.);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(area.left() + 24., area.center().y), Vec2::splat(22.)),
            Icon::Magnifier,
            theme::text_secondary(),
        );
        paint(
            ui,
            band(slice(r, 59., w - 16.), 10., 40.),
            tr!("No results"),
            18.,
            kit::SEMIBOLD,
            theme::text_primary(),
            Align::Min,
        );
        let sub = kit::paragraph(
            ui,
            detail,
            12.5,
            kit::REGULAR,
            theme::text_secondary(),
            (w - 76.).max(1.),
        );
        let top = 43. + sub.size().y + 20.;
        ui.painter().galley(
            pos2(r.left() + 59., r.top() + 43.),
            sub,
            theme::text_secondary(),
        );
        list::paint_separator(ui, band(r, 0., top));
        heading(
            ui,
            band(slice(r, 12., w - 10.), top + 3., top + 46.),
            tr!("Check the spelling or try a new search."),
        );
        ui.allocate_space(vec2(
            (w + 28.).max(1.),
            top + 46. + self.choices.len() as f32 * 48.,
        ));
        let mut chosen = None;
        for (i, (kind, text)) in self.choices.iter().enumerate() {
            let y = top + 46. + i as f32 * 48.;
            let row = band(r, y, y + 48.);
            let (icon, hint) = match kind {
                Kind::Ticker => (Icon::Magnifier, tr!("Symbol")),
                Kind::Venue => (Icon::Filter, tr!("Source")),
                Kind::Company => (Icon::Sliders, tr!("Company Name")),
                Kind::Broaden => (Icon::Filter, tr!("All markets")),
                Kind::Clear => (Icon::Xmark, tr!("Clear search")),
            };
            let name = if text.is_empty() { hint } else { text };
            let id = ui.scope_id().with(("retry", &self.lookup.query, i, text));
            let response =
                crate::ui::accessibility::label(ui.interact(row, id, Sense::click()), name);
            if response.hovered() && ui.input(|input| input.pointer.delta() != Vec2::ZERO) {
                self.index = Some(i);
            }
            if response.clicked() {
                chosen = Some(i);
            }
            list::paint_background(ui, row, self.index == Some(i), response.hovered());
            icons::paint(
                ui.painter(),
                Rect::from_center_size(pos2(row.left() + 24., row.center().y), Vec2::splat(16.)),
                icon,
                theme::text_secondary(),
            );
            heading(ui, slice(row, 53., w * 0.34), name);
            if !text.is_empty() {
                label(ui, slice(row, w * 0.37, w - 48.), hint);
            }
            icons::paint(
                ui.painter(),
                Rect::from_center_size(pos2(row.right() - 24., row.center().y), Vec2::splat(13.)),
                Icon::ChevronRight,
                theme::text_secondary(),
            );
            if i + 1 < self.choices.len() {
                list::paint_separator(ui, row);
            }
        }
        chosen
    }
}
