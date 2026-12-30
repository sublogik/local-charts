//! A projection for the editor. Never schedules a leg or infers active protection
//! from a role. The port must agree with every slice before a review can open.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GapLimit {
    pub numerator: u32,
    pub denominator: u32,
}

impl Default for GapLimit {
    fn default() -> Self {
        Self {
            numerator: 1,
            denominator: 3,
        }
    }
}

/// Round the exposed percentage up. For a very large position a real
/// one-unit gap must never be displayed as zero.
pub fn gap_percent(gap: u32, total: u32) -> Number {
    if total == 0 {
        return Number::ZERO;
    }
    Number::from((u64::from(gap) * 10_000).div_ceil(u64::from(total))) / Number::ONE_HUNDRED
}

impl GapLimit {
    pub fn allows(self, gap: u32, held: u32) -> bool {
        self.denominator > 0
            && self.numerator <= self.denominator
            && u64::from(gap) * u64::from(self.denominator)
                <= u64::from(held) * u64::from(self.numerator)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    /// One entry with nothing attached. Requires explicit consent.
    #[default]
    Naked,
    /// Attach the master to the entry and split only when the entry ends.
    Master,
    Bracket,
    Existing,
    AfterFill,
    /// A single stop. The target levels are alerts, never orders.
    Alerts,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub fields: Fields,
    pub amount: String,
    pub percent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slice {
    pub quantity: u32,
    pub target: Option<usize>,
    pub stop: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub targets: Vec<u32>,
    pub stops: Vec<u32>,
    pub slices: Vec<Slice>,
    pub uncovered: u32,
    /// Largest slice apart from the one retained on the master.
    pub gap: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exits {
    pub method: Method,
    pub targets: Vec<Terms>,
    pub stops: Vec<Terms>,
    pub coverage: Coverage,
    pub master: Option<Terms>,
    pub different_stops: bool,
    pub tif: Tif,
}

/// Percentages apply to the entire editable quantity. The uncovered share of
/// the position participates in rounding, so a partial allocation stays partial.
fn allocate(rows: &[Step], quantity: u32) -> Result<Vec<u32>, Issue> {
    if rows.len() > 15 {
        return Err(Issue::Capacity);
    }
    let mut amounts = Vec::with_capacity(rows.len() + 1);
    let mut remainders = Vec::with_capacity(rows.len() + 1);
    let mut left = Number::from(quantity);
    let mut remaining = quantity;
    for row in rows {
        let amount = positive(&row.amount).ok_or(Issue::ExitSize)?;
        let exact = if row.percent {
            if amount.normalize().scale() > 2 {
                return Err(Issue::ExitSize);
            }
            if amount > Number::ONE_HUNDRED {
                return Err(Issue::Excess);
            }
            amount * Number::from(quantity) / Number::ONE_HUNDRED
        } else {
            whole(amount).ok_or(Issue::ExitSize)?;
            amount
        };
        if exact > left {
            return Err(Issue::Excess);
        }
        left -= exact;
        let floor = exact.floor().normalize().mantissa() as u32;
        remaining -= floor;
        remainders.push((exact.fract(), amounts.len()));
        amounts.push(floor);
    }
    remainders.push((left.fract(), amounts.len()));
    let rest = left.floor().normalize().mantissa() as u32;
    amounts.push(rest);
    remainders.sort_by_key(|v| std::cmp::Reverse(v.0));
    for &(_, i) in remainders.iter().take((remaining - rest) as usize) {
        amounts[i] += 1;
    }
    amounts.pop();
    if amounts.contains(&0) {
        return Err(Issue::ZeroStep);
    }
    Ok(amounts)
}

impl Coverage {
    pub fn new(targets: &[Step], stops: &[Step], quantity: u32) -> Result<Self, Issue> {
        let targets = allocate(targets, quantity)?;
        let stops = allocate(stops, quantity)?;
        let uncovered = quantity - stops.iter().sum::<u32>();
        let (mut ti, mut si) = (0, 0);
        let mut slices = Vec::with_capacity(targets.len() + stops.len());
        let (mut t, mut s) = (0, 0);
        let (mut largest, mut gap) = (0, 0);
        while ti < targets.len() || si < stops.len() {
            if t == 0 {
                t = targets.get(ti).copied().unwrap_or(u32::MAX);
            }
            if s == 0 {
                s = stops.get(si).copied().unwrap_or(u32::MAX);
            }
            let n = t.min(s);
            slices.push(Slice {
                quantity: n,
                target: (ti < targets.len()).then_some(ti),
                stop: (si < stops.len()).then_some(si),
            });
            gap = gap.max(largest.min(n));
            largest = largest.max(n);
            t -= n;
            s -= n;
            ti += usize::from(t == 0);
            si += usize::from(s == 0);
        }
        Ok(Self {
            targets,
            stops,
            slices,
            uncovered,
            gap,
        })
    }
}

impl Draft {
    pub(super) fn exits(
        &self,
        market: &Market,
        route: &Route,
        quantity: u32,
        entry: Number,
        limit: GapLimit,
    ) -> Result<Exits, Issue> {
        let coverage = Coverage::new(&self.targets, &self.stops, quantity)?;
        let method = self.method;
        let proof = market.proof;
        let mut targets = Vec::new();
        let mut stops = Vec::new();
        let long = self.side == Side::Buy;
        for (rows, target, out) in [
            (&self.targets, true, &mut targets),
            (&self.stops, false, &mut stops),
        ] {
            for row in rows {
                let terms = row.fields.terms(route)?;
                let price = terms.price().ok_or(Issue::Price)?;
                if target {
                    if terms.kind != Kind::Limit {
                        return Err(Issue::Type);
                    }
                } else if !(matches!(terms.kind, Kind::Stop | Kind::StopLimit)
                    || terms.kind.trailing())
                {
                    return Err(Issue::Type);
                }
                if price == entry || (price > entry) != (target == long) {
                    return Err(Issue::ExitSide);
                }
                if !(target && method == Method::Alerts) {
                    market.allows(route, terms.kind, self.exit_tif, self.session)?;
                }
                out.push(terms);
            }
        }
        let paired = !targets.is_empty() && !stops.is_empty() && method != Method::Alerts;
        if paired
            && (!proof.pairs
                || coverage.slices.iter().any(|s| {
                    s.target.is_some()
                        && s.stop
                            .is_some_and(|i| stops[i].kind.trailing() && !proof.paired_trails)
                }))
        {
            return Err(Issue::Pairs);
        }
        let mut master = None;
        match method {
            Method::Naked if !coverage.slices.is_empty() => return Err(Issue::Method),
            Method::Naked => (),
            _ if coverage.slices.is_empty() => return Err(Issue::NoExit),
            Method::Alerts
                if stops.len() != 1
                    || coverage.uncovered != 0
                    || (!self.existing && !proof.single_stop) =>
            {
                return Err(Issue::SingleStop);
            }
            Method::Master => {
                if !proof.single_stop || coverage.uncovered != 0 {
                    return Err(Issue::SingleStop);
                }
                if !limit.allows(coverage.gap, quantity) {
                    return Err(Issue::Gap);
                }
                master = closest_stop(&coverage, &stops, long);
            }
            Method::Bracket
                if market.proven_bracket.is_none() || coverage.uncovered != 0 || !paired =>
            {
                return Err(Issue::Bracket);
            }
            Method::Existing | Method::AfterFill | Method::Bracket | Method::Alerts => (),
        }
        if self.existing != matches!(method, Method::Existing)
            && !(self.existing && method == Method::Alerts)
        {
            return Err(Issue::Method);
        }
        if method == Method::Alerts && !self.existing {
            master = stops.first().copied();
        }
        let different_stops = master.is_some_and(|m| stops.iter().any(|s| *s != m));
        Ok(Exits {
            method,
            targets,
            stops,
            coverage,
            master,
            different_stops,
            tif: self.exit_tif,
        })
    }
}

impl Exits {
    pub fn working_count(&self) -> usize {
        if self.method == Method::Alerts {
            1
        } else {
            self.coverage
                .slices
                .iter()
                .map(|s| usize::from(s.stop.is_some()) + usize::from(s.target.is_some()))
                .sum()
        }
    }

    pub fn gap(&self) -> u32 {
        if self.method == Method::Master {
            self.coverage.gap
        } else {
            0
        }
    }
}
