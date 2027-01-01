use super::*;
use local_charts_market_core::market::option::{self, OptionContract};
use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sides {
    Calls,
    #[default]
    Both,
    Puts,
}

/// Parsed quick-jump / strike filter typed in the Option Chain header.
#[derive(Clone, Debug, PartialEq)]
pub enum ContractFilter {
    None,
    /// Full OCC contract symbol such as `NVDA260116C00135000`.
    Occ(OptionContract),
    /// Strike and right such as `135C`, `135.5P`, or `200 c`.
    StrikeRight { strike: f64, right: Right },
    /// Numeric strike prefix / exact match such as `135` or `202.5`.
    Strike(String),
}

pub fn parse_contract_query(raw: &str) -> ContractFilter {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ContractFilter::None;
    }
    if let Some(occ) = option::parse(trimmed) {
        return ContractFilter::Occ(occ);
    }
    let upper = trimmed.to_ascii_uppercase();
    let compact: String = upper.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some(last) = compact.chars().last()
        && matches!(last, 'C' | 'P')
    {
        let prefix = &compact[..compact.len() - 1];
        if !prefix.is_empty()
            && let Ok(strike) = prefix.parse::<f64>()
            && strike.is_finite()
            && strike > 0.0
        {
            return ContractFilter::StrikeRight {
                strike,
                right: if last == 'C' { Right::Call } else { Right::Put },
            };
        }
    }
    let numeric = compact.trim_start_matches('$');
    if !numeric.is_empty() && numeric.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return ContractFilter::Strike(numeric.to_owned());
    }
    ContractFilter::None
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
    /// Quick strike / contract filter typed in the header (e.g. `135`, `135C`, OCC symbol).
    pub filter: String,
    /// Bounded Undo/Redo history for Strategy Builder edits.
    pub basket_undo: Vec<Basket>,
    pub basket_redo: Vec<Basket>,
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
            filter: String::new(),
            basket_undo: Vec::new(),
            basket_redo: Vec::new(),
        }
    }
}

impl Selection {
    /// Snapshots `self.basket` onto the undo stack before a Strategy Builder edit.
    pub fn record_basket(&mut self) {
        if self.basket_undo.last() != Some(&self.basket) {
            self.basket_undo.push(self.basket.clone());
            if self.basket_undo.len() > 32 {
                self.basket_undo.remove(0);
            }
        }
        self.basket_redo.clear();
    }

    pub fn undo_basket(&mut self) -> bool {
        let Some(prev) = self.basket_undo.pop() else {
            return false;
        };
        self.basket_redo.push(self.basket.clone());
        self.basket = prev;
        self.edited_legs();
        true
    }

    pub fn redo_basket(&mut self) -> bool {
        let Some(next) = self.basket_redo.pop() else {
            return false;
        };
        self.basket_undo.push(self.basket.clone());
        self.basket = next;
        self.edited_legs();
        true
    }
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
                self.basket_undo.clear();
                self.basket_redo.clear();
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
            let loaded = (self.expiry.is_none() && s.chains.len() == 1)
                .then(|| &s.chains[0].expiry);
            self.select(same.or(loaded).or_else(|| s.available().next()).cloned());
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

    /// Matching row indices when `self.filter` targets a strike or contract.
    /// Returns `None` when no strike filter is active.
    pub fn filtered_indices(&self, chain: &Chain) -> Option<Vec<usize>> {
        fn strike_starts_with(strike: f64, prefix: &str) -> bool {
            use std::io::Write;
            let mut buf = [0u8; 32];
            let mut cursor = std::io::Cursor::new(&mut buf[..]);
            if write!(cursor, "{strike:.2}").is_err() {
                return false;
            }
            let len = cursor.position() as usize;
            let fixed = std::str::from_utf8(&buf[..len]).unwrap_or("");
            if fixed.starts_with(prefix) {
                return true;
            }
            // Trim trailing fractional zeros & dot (same prefix space as `option::strike_text`).
            let plain = fixed.trim_end_matches('0').trim_end_matches('.');
            plain.starts_with(prefix)
        }

        if self.filter.trim().is_empty() {
            return None;
        }
        match parse_contract_query(&self.filter) {
            ContractFilter::None => None,
            ContractFilter::Occ(occ) => {
                let target = occ.strike();
                let mut indices = Vec::with_capacity(2);
                let pos = chain.rows.partition_point(|r| r.strike < target - 1e-4);
                for (i, r) in chain.rows.iter().enumerate().skip(pos) {
                    if r.strike > target + 1e-4 {
                        break;
                    }
                    indices.push(i);
                }
                if indices.is_empty() && !chain.rows.is_empty() {
                    let near = if pos == 0 {
                        0
                    } else if pos >= chain.rows.len()
                        || (target - chain.rows[pos - 1].strike).abs()
                            <= (chain.rows[pos].strike - target).abs()
                    {
                        pos - 1
                    } else {
                        pos
                    };
                    indices.push(near);
                }
                Some(indices)
            }
            ContractFilter::StrikeRight { strike, .. } => {
                let mut exact = Vec::with_capacity(2);
                let pos = chain.rows.partition_point(|r| r.strike < strike - 1e-4);
                for (i, r) in chain.rows.iter().enumerate().skip(pos) {
                    if r.strike > strike + 1e-4 {
                        break;
                    }
                    exact.push(i);
                }
                if !exact.is_empty() {
                    return Some(exact);
                }
                let prefix = option::strike_text(strike);
                Some(
                    chain
                        .rows
                        .iter()
                        .enumerate()
                        .filter(|(_, r)| strike_starts_with(r.strike, &prefix))
                        .map(|(i, _)| i)
                        .collect(),
                )
            }
            ContractFilter::Strike(prefix) => Some(
                chain
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| strike_starts_with(r.strike, &prefix))
                    .map(|(i, _)| i)
                    .collect(),
            ),
        }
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

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Restored by broker OptionChain::wake")
)]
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
        frame.mode = s.mode;
        frame.source = s.source;
        frame.unsupported_reason = s.unsupported_reason.clone();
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
