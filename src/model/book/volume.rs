//! Sorted volume-at-price index for the bounded tape. A reader can hold a
//! snapshot during a burst. Copy only the pages touched by the new and
//! retiring prices, even when every single trade is at a different price.
use super::{Price, Trade};
use std::sync::Arc;

const PAGE: usize = 128;

#[derive(Clone, Default)]
pub(super) struct Volume {
    pages: Vec<Arc<Vec<Bucket>>>,
}

#[derive(Clone, Copy)]
struct Bucket {
    price: Price,
    count: usize,
    sum: f64,
    correction: f64,
}

impl Bucket {
    // Neumaier summation keeps fractional prints when a large trade rolls out.
    fn add(&mut self, amount: f64) {
        let old = self.sum;
        self.sum += amount;
        self.correction += if old.abs() >= amount.abs() {
            (old - self.sum) + amount
        } else {
            (amount - self.sum) + old
        };
    }
}

impl Volume {
    fn page(&self, price: Price) -> usize {
        self.pages.partition_point(|p| p[p.len() - 1].price < price)
    }

    pub fn between(&self, low: Price, high: Price) -> f64 {
        if low > high {
            return 0.;
        }
        let mut total = 0.;
        for p in &self.pages[self.page(low)..] {
            if p[0].price > high {
                break;
            }
            let start = p.partition_point(|v| v.price < low);
            for v in &p[start..] {
                if v.price > high {
                    return total;
                }
                total += (v.sum + v.correction).max(0.);
            }
        }
        total
    }

    pub fn replace(&mut self, old: Option<&Trade>, new: &Trade) {
        if let Some(old) = old {
            if old.price == new.price && old.size == new.size {
                return;
            }
            self.remove(old);
        }
        if self.pages.is_empty() {
            self.pages.push(Arc::default());
        }
        let price = new.price;
        let i = if self.pages.len() == 1 {
            0
        } else {
            self.page(price).min(self.pages.len() - 1)
        };
        let rows = Arc::make_mut(&mut self.pages[i]);
        match rows.binary_search_by_key(&price, |v| v.price) {
            Ok(k) => {
                rows[k].count += 1;
                rows[k].add(new.size);
            }
            Err(k) => {
                rows.insert(
                    k,
                    Bucket {
                        price,
                        count: 1,
                        sum: new.size,
                        correction: 0.,
                    },
                );
                if rows.len() > PAGE {
                    let right = rows.split_off(PAGE / 2);
                    self.pages.insert(i + 1, Arc::new(right));
                }
            }
        }
    }

    fn remove(&mut self, old: &Trade) {
        let i = self.page(old.price);
        let rows = Arc::make_mut(&mut self.pages[i]);
        let k = rows
            .binary_search_by_key(&old.price, |v| v.price)
            .expect("retained price");
        if rows[k].count > 1 {
            rows[k].count -= 1;
            rows[k].add(-old.size);
            return;
        }
        rows.remove(k);
        if rows.is_empty() {
            self.pages.remove(i);
        } else if rows.len() < PAGE / 4 && self.pages.len() > 1 {
            // Merge sparse neighbours so turnover cannot strand one page per price.
            let left = i.min(self.pages.len() - 2);
            if self.pages[left].len() + self.pages[left + 1].len() <= PAGE {
                let right = self.pages.remove(left + 1);
                Arc::make_mut(&mut self.pages[left]).extend_from_slice(&right);
            }
        }
    }
}
