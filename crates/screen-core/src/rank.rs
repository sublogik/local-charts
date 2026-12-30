use super::*;

#[derive(Debug, Clone, Copy)]
pub struct Weight {
    pub factor: Factor,
    pub direction: Direction,
    pub weight: f32,
}

impl Weight {
    pub fn new(factor: Factor, weight: f32) -> Self {
        Self {
            factor,
            direction: factor.direction(),
            weight,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Ranked {
    pub row: usize,
    /// Weighted mean percentile in [0, 1]. Absent for an incomplete row.
    pub score: Option<f64>,
    /// First missing figure in the caller's factor order.
    pub missing: Option<Factor>,
}

struct Index {
    factor: Factor,
    weight: f64,
    // Worst first. Only the order is fixed. Percentiles change with every mask.
    ordered: Vec<u32>,
    ties: Vec<std::ops::Range<usize>>,
    missing: Vec<usize>,
}

impl Index {
    fn new(table: &Table<'_>, spec: Weight) -> Result<Self, Error> {
        let factor = spec.factor;
        let column = table.column(factor).ok_or(Error::Absent(factor))?;
        if !spec.weight.is_finite() || spec.weight <= 0. {
            return Err(Error::InvalidWeight(factor));
        }
        let mut ordered = Vec::with_capacity(column.values.len());
        let mut missing = Vec::new();
        for (row, &x) in column.values.iter().enumerate() {
            if x.is_nan() {
                missing.push(row);
            } else {
                ordered.push((x, row as u32));
            }
        }
        ordered.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        if spec.direction == Direction::Lower {
            ordered.reverse();
        }
        let mut ties = Vec::new();
        let mut pos = 0;
        for group in ordered.chunk_by(|a, b| a.0 == b.0) {
            if group.len() > 1 {
                ties.push(pos..pos + group.len());
            }
            pos += group.len();
        }
        let ordered = ordered.into_iter().map(|(_, row)| row).collect();
        Ok(Self {
            ties,
            factor,
            weight: spec.weight.into(),
            ordered,
            missing,
        })
    }

    fn contribute(
        &self,
        mask: &Mask,
        count: usize,
        scores: &mut [f64],
        missing: &mut [Option<Factor>],
    ) {
        // With the full universe the sorted positions are already the ranks.
        let all = count == scores.len();
        let included = |row| all || mask.contains(row);
        let mut present = count;
        for &row in &self.missing {
            if included(row) {
                missing[row].get_or_insert(self.factor);
                present -= 1;
            }
        }
        if present == 0 {
            return;
        }
        // Singletons form long runs in price and ratio columns. Keep their
        // inner loop free of tie handling. Only matched scores are read back.
        let percentile = |position: f64| {
            if present == 1 {
                0.5
            } else {
                position / (present - 1) as f64
            }
        };
        let mut below = 0usize;
        let mut from = 0;
        let end = self.ordered.len();
        for tie in self.ties.iter().chain([&(end..end)]) {
            for &row in &self.ordered[from..tie.start] {
                let row = row as usize;
                scores[row] += self.weight * percentile(below as f64);
                below += usize::from(included(row));
            }
            from = tie.end;
            let group = &self.ordered[tie.clone()];
            let start = below;
            below += group.iter().filter(|&&row| included(row as usize)).count();
            if start != below {
                let midpoint = (start as f64 + (below - 1) as f64) * 0.5;
                let points = self.weight * percentile(midpoint);
                for &row in group {
                    scores[row as usize] += points;
                }
            }
        }
    }
}

pub(crate) struct Ranking {
    indices: Vec<Index>,
    total: f64,
    scores: Vec<f64>,
    missing: Vec<Option<Factor>>,
    results: Vec<Ranked>,
    keys: Vec<u64>,
}

impl Ranking {
    pub(crate) fn new(table: &Table<'_>, specs: &[Weight]) -> Result<Self, Error> {
        let mut indices = Vec::new();
        let mut total = 0.;
        for &spec in specs {
            if indices.iter().any(|i: &Index| i.factor == spec.factor) {
                return Err(Error::DuplicateFactor(spec.factor));
            }
            let index = Index::new(table, spec)?;
            total += index.weight;
            indices.push(index);
        }
        let n = table.listings.len();
        Ok(Self {
            indices,
            total,
            scores: vec![0.; n],
            missing: vec![None; n],
            results: Vec::with_capacity(n),
            keys: Vec::with_capacity(n),
        })
    }

    pub(crate) fn run(&mut self, mask: &Mask, mut observe: impl FnMut(usize)) -> &[Ranked] {
        let count = mask.count();
        self.scores.fill(0.);
        self.missing.fill(None);
        for index in &self.indices {
            index.contribute(mask, count, &mut self.scores, &mut self.missing);
        }
        // Sort compact keys to keep the records out of the sort. A positive f32
        // has the same order as its bits. Reserve zero for missing (even a
        // zero score beats it). Resolve close scores at full precision below.
        self.keys.clear();
        for row in mask.rows() {
            observe(row);
            self.scores[row] /= self.total;
            let key = if self.missing[row].is_some() {
                0
            } else {
                (self.scores[row] as f32).to_bits() + 1
            };
            self.keys.push((u64::from(!key) << 32) | row as u64);
        }
        self.keys.sort_unstable();
        self.results.clear();
        for group in self.keys.chunk_by_mut(|a, b| a >> 32 == b >> 32) {
            if group.len() > 1 && group[0] >> 32 != u64::from(u32::MAX) {
                group.sort_unstable_by(|&a, &b| {
                    self.scores[b as u32 as usize]
                        .total_cmp(&self.scores[a as u32 as usize])
                        .then(a.cmp(&b))
                });
            }
            for &key in group.iter() {
                let row = key as u32 as usize;
                let missing = self.missing[row];
                let score = missing.is_none().then_some(self.scores[row]);
                self.results.push(Ranked {
                    row,
                    score,
                    missing,
                });
            }
        }
        self.share_equal_scores();
        &self.results
    }

    /// The same sum in another order can differ in its last bits. Give rows that
    /// differ by no more than that one score, in table order. Each of the two
    /// scores is off by at most half an epsilon per multiplication, addition and
    /// division, which this doubles for safety; real steps are far larger.
    fn share_equal_scores(&mut self) {
        let rounding = (self.indices.len() + 2) as f64 * 2. * f64::EPSILON;
        let tied = |a: &Ranked, b: &Ranked| match (a.score, b.score) {
            (Some(a), Some(b)) => a - b <= rounding,
            _ => false,
        };
        for group in self.results.chunk_by_mut(tied) {
            if group.len() > 1 {
                let score = group[0].score;
                group.sort_unstable_by_key(|ranked| ranked.row);
                for ranked in group {
                    ranked.score = score;
                }
            }
        }
    }
}
