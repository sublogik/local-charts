/// One bit per table row. Unused bits in the final word are always clear.
#[derive(Debug)]
pub struct Mask {
    pub(crate) words: Vec<u64>,
}

impl Mask {
    pub(crate) fn new(rows: usize, set: bool) -> Self {
        let mut words = vec![if set { u64::MAX } else { 0 }; rows.div_ceil(64)];
        if let Some(last) = words.last_mut() {
            *last &= u64::MAX >> (rows.wrapping_neg() % 64);
        }
        Self { words }
    }

    pub fn contains(&self, row: usize) -> bool {
        self.words
            .get(row / 64)
            .is_some_and(|word| word & (1 << (row % 64)) != 0)
    }

    pub fn count(&self) -> usize {
        self.words
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum()
    }

    pub fn rows(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(|(block, &word)| {
            let mut bits = word;
            std::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let row = block * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                Some(row)
            })
        })
    }

    pub(crate) fn fill<T>(&mut self, values: &[T], mut passes: impl FnMut(&T) -> bool) {
        for (word, block) in self.words.iter_mut().zip(values.chunks(64)) {
            let mut bits = 0;
            for (i, value) in block.iter().enumerate() {
                bits |= u64::from(passes(value)) << i;
            }
            *word = bits;
        }
    }
}
