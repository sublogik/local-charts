use super::*;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sides {
    Calls,
    #[default]
    Both,
    Puts,
}

impl Sides {
    pub fn rights(self) -> &'static [Right] {
        match self {
            Self::Calls => &[Right::Call],
            Self::Both => &[Right::Call, Right::Put],
            Self::Puts => &[Right::Put],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Demand {
    /// Use the shared underlying line and catalog. No second spot subscription.
    pub underlying: Option<Arc<Underlying>>,
    pub expiry: Option<Expiry>,
    pub calendar: Option<Expiry>,
    /// In priority order, before the host grants its share of the global limit.
    pub quotes: Vec<Arc<Contract>>,
    /// Prefix of quotes used by the visible strategy drawer.
    pub focused: usize,
}

/// Visible rows plus the builder. Keep enough for a 4K monitor without ever
/// retaining an unbounded expiry in a sleeping view.
pub const MAX_ROWS: usize = 80;

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub expiry: Option<Expiry>,
    pub sides: Sides,
    pub strikes: Option<usize>,
    /// Empty means the standard columns for the current width.
    pub columns: Vec<Column>,
    pub first: Option<usize>,
    pub paused: bool,
    pub builder: bool,
    pub basket: Basket,
    pub preset: Option<math::Strategy>,
    pub failed_preset: bool,
    pub selected_leg: usize,
    pub calendar: Option<Expiry>,
}

impl Default for Selection {
    fn default() -> Self {
        Self {
            expiry: None,
            sides: Sides::Both,
            strikes: Some(10),
            columns: Vec::new(),
            first: None,
            paused: false,
            builder: false,
            basket: Basket::default(),
            preset: None,
            failed_preset: false,
            selected_leg: 0,
            calendar: None,
        }
    }
}

impl Selection {
    pub fn edited_legs(&mut self) {
        self.calendar = None;
        self.preset = None;
        self.failed_preset = false;
        self.selected_leg = self
            .selected_leg
            .min(self.basket.legs().len().saturating_sub(1));
    }

    pub fn select(&mut self, expiry: Option<Expiry>) {
        if expiry != self.expiry {
            if expiry.as_ref().map(|e| &e.series) != self.expiry.as_ref().map(|e| &e.series) {
                self.basket = Basket::default();
                self.edited_legs();
            }
            self.expiry = expiry;
            self.first = None;
            self.calendar = None;
        }
    }

    pub fn sync(&mut self, s: &Snapshot) {
        if self
            .expiry
            .as_ref()
            .is_some_and(|e| e.series.underlying != s.underlying)
        {
            self.select(None);
        }
        if s.catalog_ms.is_none() || matches!(s.state, State::Asleep) {
            return;
        }
        if !self.expiry.as_ref().is_some_and(|e| s.has_expiry(e)) {
            let same = self
                .expiry
                .as_ref()
                .and_then(|e| s.dates(&e.series).first());
            self.select(same.or_else(|| s.available().next()).cloned());
        }
    }

    pub fn visible(&self, s: &Snapshot, capacity: usize) -> Range<usize> {
        let Some(chain) = self.expiry.as_ref().and_then(|e| s.chain(e)) else {
            return 0..0;
        };
        let count = capacity
            .min(MAX_ROWS)
            .min(self.strikes.unwrap_or(usize::MAX))
            .min(chain.rows.len());
        let start = self
            .first
            .unwrap_or_else(|| chain.nearest(s.spot_price()).saturating_sub(count / 2))
            .min(chain.rows.len() - count);
        start..start + count
    }

    /// On a wake `display` may be a sleeping slice. Only the incoming state
    /// decides whether to ask for data and which listings are still valid.
    pub fn demand(
        &self,
        s: &Snapshot,
        display: &Snapshot,
        rows: Range<usize>,
        sides: Sides,
        drawer: bool,
        out: &mut Demand,
    ) {
        out.quotes.clear();
        out.focused = 0;
        out.underlying = None;
        out.expiry = None;
        out.calendar = None;
        if self.paused || matches!(s.state, State::Lost(_) | State::Asleep) {
            return;
        }
        out.underlying = Some(s.underlying.clone());
        let catalog = if s.catalog_ms.is_some() { s } else { display };
        let available = |e: &Expiry| {
            e.series.underlying == s.underlying
                && e.day >= s.today
                && (catalog.catalog_ms.is_none() || catalog.has_expiry(e))
        };
        let Some(expiry) = self.expiry.as_ref().filter(|e| available(e)) else {
            return;
        };
        out.expiry = Some(expiry.clone());
        if self.builder && drawer && !s.masked {
            out.calendar = self.calendar.clone().filter(|next| {
                next.series == expiry.series && next.day > expiry.day && available(next)
            });
            for leg in self.basket.legs() {
                // Do not check membership in a cropped table. It can lack a
                // wing, the other side or an entire back month.
                if available(&leg.contract.expiry) && s.matches_details(&leg.contract) {
                    out.quotes.push(leg.contract.clone());
                }
            }
        }
        let priority = out.quotes.len();
        out.focused = priority;
        if let Some(chain) = display.chain(expiry)
            && let Some(rows) = chain.rows.get(rows)
        {
            for row in rows {
                for &right in sides.rights() {
                    if let Some(contract) = row.contract(right)
                        && !out.quotes[..priority].iter().any(|c| c.id == contract.id)
                    {
                        out.quotes.push(contract.clone());
                    }
                }
            }
            if let Some(spot) = s.spot_price().or_else(|| display.spot_price()) {
                out.quotes[priority..].sort_unstable_by(|a, b| {
                    (a.strike - spot.value)
                        .abs()
                        .total_cmp(&(b.strike - spot.value).abs())
                        .then(a.strike.total_cmp(&b.strike))
                        .then_with(|| (a.right == Right::Put).cmp(&(b.right == Right::Put)))
                });
            }
        }
    }
}

pub struct Kept {
    pub selection: Selection,
    pub frame: Snapshot,
}

impl Kept {
    pub fn capture(selection: &Selection, s: &Snapshot, range: Range<usize>, sides: Sides) -> Self {
        let mut frame = Snapshot::loading(s.underlying.clone(), s.today, s.now_ms, s.generation);
        frame.state = State::Asleep;
        frame.confirmed_ms = s.confirmed_ms;
        frame.spot = s.spot_price();
        frame.change_pct = s.change_pct;
        frame.spot_feed = s.spot_feed;
        frame.masked = s.masked;
        frame.needs_opra = s.needs_opra;
        frame.catalog_ms = s.catalog_ms;
        if let Some(expiry) = &selection.expiry {
            frame.retained_iv = Some((expiry.clone(), s.atm_iv(expiry)));
            // A calendar's selected back month can be outside the viewport.
            // Keep its identity, never a second table or the full catalogue.
            let mut dates = vec![expiry.clone()];
            for e in selection
                .basket
                .legs()
                .iter()
                .filter(|_| selection.builder)
                .map(|leg| &leg.contract.expiry)
                .chain(&selection.calendar)
            {
                if !dates.contains(e) && s.has_expiry(e) {
                    dates.push(e.clone());
                }
            }
            frame.expiries = dates.into();
        }
        if let Some(expiry) = &selection.expiry
            && let Some(chain) = s.chain(expiry)
        {
            let mut rows = chain
                .rows
                .get(range)
                .unwrap_or_default()
                .iter()
                .take(MAX_ROWS)
                .cloned()
                .collect::<Vec<_>>();
            for row in &mut rows {
                if sides == Sides::Calls {
                    row.put = None;
                }
                if sides == Sides::Puts {
                    row.call = None;
                }
            }
            frame.chains.push(Arc::new(Chain {
                expiry: expiry.clone(),
                at_ms: chain.at_ms,
                rows,
            }));
        }
        for contract in frame
            .chains
            .iter()
            .flat_map(|c| &c.rows)
            .flat_map(|row| row.call.iter().chain(&row.put))
            .chain(
                selection
                    .basket
                    .legs()
                    .iter()
                    .filter(|_| selection.builder && !s.masked)
                    .map(|leg| &leg.contract),
            )
        {
            if let Some(quote) = s.quote(contract) {
                let mut quote = quote.clone();
                quote.active = false;
                frame.quotes.insert(contract.id, quote);
            }
            if !s.masked
                && let Some(p) = s.positions.get(&contract.id)
            {
                frame.positions.insert(contract.id, *p);
            }
        }
        Self {
            selection: selection.clone(),
            frame,
        }
    }
}
