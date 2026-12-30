use super::*;
use std::ops::RangeInclusive;

struct Filter {
    mask: Mask,
    active: bool,
    extent: Option<(f32, f32)>,
    #[cfg(test)]
    scans: usize,
}

/// Scratch space belongs to one snapshot and can be dropped when the view closes.
pub struct Screen<'a> {
    ranking: Option<rank::Ranking>,
    table: &'a Table<'a>,
    filters: BTreeMap<Factor, Filter>,
    universe: Mask,
    matches: Mask,
    selection: Mask,
    order: Vec<usize>,
    sample: Vec<f32>,
}

impl<'a> Screen<'a> {
    pub fn new(table: &'a Table<'a>) -> Self {
        let n = table.listings.len();
        let filters = table
            .columns
            .iter()
            .map(|(&factor, col)| {
                let extent = col
                    .values
                    .iter()
                    .copied()
                    .filter(|x| x.is_finite())
                    .map(|x| (x, x))
                    .reduce(|(min, max), (x, _)| (min.min(x), max.max(x)));
                (
                    factor,
                    Filter {
                        mask: Mask::new(n, false),
                        extent,
                        active: false,
                        #[cfg(test)]
                        scans: 0,
                    },
                )
            })
            .collect();
        Self {
            table,
            ranking: None,
            filters,
            universe: Mask::new(n, true),
            matches: Mask::new(n, true),
            selection: Mask::new(n, false),
            order: Vec::with_capacity(n),
            sample: Vec::with_capacity(n),
        }
    }

    /// Restrict by listing codes or membership of a list. Numeric filters still apply.
    pub fn set_universe(&mut self, include: impl FnMut(&Listing) -> bool) {
        self.universe.fill(&self.table.listings, include);
        self.combine();
    }

    /// Inclusive endpoints. Use infinities for open ends, None to remove the
    /// condition (only then can missing readings pass). Errors leave results intact.
    pub fn set_range(
        &mut self,
        factor: Factor,
        range: Option<RangeInclusive<f32>>,
    ) -> Result<(), Error> {
        let filter = self.filters.get_mut(&factor).ok_or(Error::Absent(factor))?;
        if let Some(range) = range {
            if range.is_empty() {
                return Err(Error::InvalidRange);
            }
            let (low, high) = range.into_inner();
            filter.mask.fill(&self.table.columns[&factor].values, |&x| {
                x >= low && x <= high
            });
            filter.active = true;
            #[cfg(test)]
            {
                filter.scans += 1;
            }
        } else {
            filter.active = false;
        }
        self.combine();
        Ok(())
    }

    fn combine(&mut self) {
        self.matches.words.copy_from_slice(&self.universe.words);
        for filter in self.filters.values().filter(|f| f.active) {
            for (out, word) in self.matches.words.iter_mut().zip(&filter.mask.words) {
                *out &= word;
            }
        }
    }

    pub fn filter_mask(&self, factor: Factor) -> Option<&Mask> {
        self.filters
            .get(&factor)
            .filter(|f| f.active)
            .map(|f| &f.mask)
    }

    pub fn matches(&self) -> &Mask {
        &self.matches
    }

    /// Selection is independent of sort order. Hidden selections stay selected.
    pub fn select(&mut self, row: usize, selected: bool) -> Result<(), Error> {
        if row >= self.table.listings.len() {
            return Err(Error::InvalidRow);
        }
        let word = &mut self.selection.words[row / 64];
        let bit = 1 << (row % 64);
        if selected {
            *word |= bit;
        } else {
            *word &= !bit;
        }
        Ok(())
    }

    pub fn clear_selection(&mut self) {
        self.selection.words.fill(0);
    }

    pub fn select_matches(&mut self) {
        self.selection.words.copy_from_slice(&self.matches.words);
    }

    pub fn selection(&self) -> &Mask {
        &self.selection
    }

    /// Missing values last in either direction. Ties keep original listing order.
    pub fn sorted(&mut self, factor: Factor, direction: Direction) -> Result<&[usize], Error> {
        let values = &self
            .table
            .column(factor)
            .ok_or(Error::Absent(factor))?
            .values;
        self.order.clear();
        self.order.extend(self.matches.rows());
        self.order.sort_unstable_by(|&a, &b| {
            let (x, y) = (values[a], values[b]);
            match x.partial_cmp(&y) {
                Some(order) if direction == Direction::Higher => order.reverse(),
                Some(order) => order,
                None => x.is_nan().cmp(&y.is_nan()),
            }
            .then(a.cmp(&b))
        });
        Ok(&self.order)
    }

    /// Index just the chosen columns once, when a ranked screen is opened or
    /// edited. An empty list frees the indexes. Slider movement never rebuilds them.
    pub fn set_ranking(&mut self, factors: &[Weight]) -> Result<(), Error> {
        self.ranking = if factors.is_empty() {
            None
        } else {
            Some(rank::Ranking::new(self.table, factors)?)
        };
        Ok(())
    }

    /// Recompute every percentile and the complete order for the current matches.
    /// Each factor uses all its present values. Worst is 0 and best is 1.
    /// Tied values share their midpoint. A singleton scores 0.5. Missing rows
    /// follow every complete row. Equal scores are reported equal and keep table order,
    /// whatever order the factors were chosen in.
    pub fn rank(&mut self) -> Result<&[Ranked], Error> {
        Ok(self
            .ranking
            .as_mut()
            .ok_or(Error::NoRanking)?
            .run(&self.matches, |_| {}))
    }

    /// Count and collect the sample in the same pass that emits the ranked rows.
    pub fn rank_with_distribution(
        &mut self,
        factor: Factor,
        bins: &mut [usize],
    ) -> Result<(&[Ranked], Distribution<'_>), Error> {
        self.scan(factor, bins, true)
    }

    /// Equal-width bins over the full column so slider motion leaves the axis
    /// fixed. Endpoints go in the outside bins. A constant goes in the first.
    pub fn distribution(
        &mut self,
        factor: Factor,
        bins: &mut [usize],
    ) -> Result<Distribution<'_>, Error> {
        self.scan(factor, bins, false)
            .map(|(_, distribution)| distribution)
    }

    fn scan(
        &mut self,
        factor: Factor,
        bins: &mut [usize],
        rank: bool,
    ) -> Result<(&[Ranked], Distribution<'_>), Error> {
        let values = &self
            .table
            .column(factor)
            .ok_or(Error::Absent(factor))?
            .values;
        let extent = self.filters[&factor].extent;
        let (low, high) = extent.unwrap_or_default();
        let width = f64::from(high) - f64::from(low);
        self.sample.clear();
        bins.fill(0);
        let mut count = 0;
        let mut observe = |row: usize| {
            count += 1;
            let x = values[row];
            if x.is_nan() {
                return;
            }
            self.sample.push(x);
            if !bins.is_empty() {
                let bin = if width == 0. {
                    0
                } else {
                    ((f64::from(x) - f64::from(low)) * bins.len() as f64 / width) as usize
                };
                bins[bin.min(bins.len() - 1)] += 1;
            }
        };
        let rows = if rank {
            self.ranking
                .as_mut()
                .ok_or(Error::NoRanking)?
                .run(&self.matches, observe)
        } else {
            self.matches.rows().for_each(&mut observe);
            &[]
        };
        Ok((
            rows,
            Distribution {
                extent,
                count,
                missing: count - self.sample.len(),
                sample: &mut self.sample,
            },
        ))
    }
}

pub struct Distribution<'a> {
    pub extent: Option<(f32, f32)>,
    pub count: usize,
    pub missing: usize,
    sample: &'a mut [f32],
}

impl Distribution<'_> {
    /// Linear interpolation between adjacent order statistics, excluding missing rows.
    pub fn quantile(&mut self, probability: f64) -> Option<f32> {
        if !(0.0..=1.0).contains(&probability) || self.sample.is_empty() {
            return None;
        }
        let pos = probability * (self.sample.len() - 1) as f64;
        let (_, left, rest) = self
            .sample
            .select_nth_unstable_by(pos as usize, f32::total_cmp);
        if pos.fract() == 0. {
            return Some(*left);
        }
        let right = rest.iter().copied().reduce(f32::min)?;
        Some((f64::from(*left) * (1. - pos.fract()) + f64::from(right) * pos.fract()) as f32)
    }
}

#[cfg(test)]
mod tests;
