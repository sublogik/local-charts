//! Market-wide screening over an immutable snapshot. All dates and data come from the caller.
//!
//! Build a [Table] once per refresh or borrow a validated file with [Table::decode].
//! Keep a [Screen] while the table is visible. Row indices in masks, sorts,
//! selections and ranks refer to the original order in [Table::listings].
//! Resolve them to listing IDs before replacing a snapshot.
//!
//! ```
//! use local_charts_screen_core::{Factor::*, Listing, Screen, Table, Weight};
//!
//! let mut table = Table::new(vec![Listing { id: 42, ..Listing::default() }])?;
//! table.add(PriceToEarnings, 20_000, vec![14.0])?;
//! let mut screen = Screen::new(&table);
//! screen.set_ranking(&[Weight::new(PriceToEarnings, 1.)])?;
//! screen.set_range(PriceToEarnings, Some(5.0..=20.0))?;
//! let mut bars = [0; 20];
//! let (ranked, mut stats) = screen.rank_with_distribution(PriceToEarnings, &mut bars)?;
//! assert_eq!(stats.quantile(0.5), Some(14.0));
//! assert_eq!(table.listings()[ranked[0].row].id, 42);
//! # Ok::<(), local_charts_screen_core::Error>(())
//! ```
mod factor;
mod file;
mod formula;
mod mask;
mod rank;
mod screen;

pub use factor::{Direction, Domain, Factor, Unit};
pub use formula::{Inputs, Quote, Statement, growth};
pub use mask::Mask;
pub use rank::{Ranked, Weight};
pub use screen::{Distribution, Screen};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// The caller owns the listing directory (symbols, names and code dictionaries).
/// IDs identify listings, not issuers. Zero in a classification means unknown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Listing {
    pub id: u32,
    pub sector: u16,
    pub industry: u16,
    pub exchange: u16,
    pub country: u16,
}

#[derive(Debug)]
pub struct Column<'a> {
    /// Trading date in days since 1970-01-01.
    pub day: i32,
    pub values: Cow<'a, [f32]>,
}

#[derive(Debug)]
pub struct Table<'a> {
    listings: Vec<Listing>,
    columns: BTreeMap<Factor, Column<'a>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    DuplicateListing(u32),
    DuplicateFactor(Factor),
    Shape,
    Magic,
    Version(u32),
    Checksum,
    UnknownFactor(u32),
    InvalidValue(Factor),
    Absent(Factor),
    InvalidRange,
    InvalidRow,
    InvalidWeight(Factor),
    NoRanking,
}

impl<'a> Table<'a> {
    pub fn new(listings: Vec<Listing>) -> Result<Self, Error> {
        if listings.len() > u32::MAX as usize {
            return Err(Error::Shape);
        }
        let mut ids = BTreeSet::new();
        for listing in &listings {
            if !ids.insert(listing.id) {
                return Err(Error::DuplicateListing(listing.id));
            }
        }
        Ok(Self {
            listings,
            columns: BTreeMap::new(),
        })
    }

    pub fn listings(&self) -> &[Listing] {
        &self.listings
    }

    pub fn column(&self, factor: Factor) -> Option<&Column<'a>> {
        self.columns.get(&factor)
    }

    pub fn factors(&self) -> impl ExactSizeIterator<Item = Factor> + '_ {
        self.columns.keys().copied()
    }

    /// A figure outside its factor's [Domain] (a feed's -1 or 0 for "not known",
    /// an infinity) becomes missing, never a reading that can be ranked.
    pub fn add(&mut self, factor: Factor, day: i32, mut values: Vec<f32>) -> Result<(), Error> {
        for value in &mut values {
            if !factor.valid(*value) {
                *value = f32::NAN;
            }
        }
        self.insert(factor, day, Cow::Owned(values))
    }

    fn insert(&mut self, factor: Factor, day: i32, values: Cow<'a, [f32]>) -> Result<(), Error> {
        if values.len() != self.listings.len() {
            return Err(Error::Shape);
        }
        if self.columns.contains_key(&factor) {
            return Err(Error::DuplicateFactor(factor));
        }
        self.columns.insert(factor, Column { day, values });
        Ok(())
    }
}

#[cfg(test)]
mod tests;
