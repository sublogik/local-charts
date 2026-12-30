//! The row and the company header each have their own identity style.
//! One lead is mandatory, the other name may be added alongside it or below.
use super::{appearance::Density, rows};
use crate::i18n::tr;
use crate::model::watchlist::{WatchlistInstrument, WatchlistSymbolDisplay as Lead};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

mod paint;
pub(super) use paint::Place;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Identity {
    pub lead: Lead,
    pub both: bool,
    pub subtitle: bool,
    pub logo: bool,
    pub logo_size: u16,
    pub font_size: u16,
    pub exchange: bool,
    pub flag: bool,
    pub position: bool,
    pub alert: bool,
    pub earnings: bool,
    pub dividend: bool,
    pub status: bool,
}

impl Identity {
    pub fn row(density: Density) -> Self {
        let two = density == Density::Comfortable;
        let slim = density == Density::Slim;
        Self {
            lead: Lead::Ticker,
            both: two,
            subtitle: two,
            logo: true,
            logo_size: if two { 22 } else { 16 },
            font_size: 12,
            exchange: two,
            flag: true,
            position: !slim,
            alert: !slim,
            earnings: density == Density::Detailed,
            dividend: density == Density::Detailed,
            status: false,
        }
    }

    pub fn company(density: Density) -> Self {
        let slim = density == Density::Slim;
        Self {
            both: !slim,
            subtitle: !slim,
            logo_size: if slim { 18 } else { 28 },
            font_size: if slim { 12 } else { 14 },
            exchange: !slim,
            position: false,
            alert: false,
            earnings: false,
            dividend: false,
            status: true,
            ..Self::row(density)
        }
    }

    pub fn valid(&self) -> bool {
        (12..=32).contains(&self.logo_size) && (10..=18).contains(&self.font_size)
    }

    pub fn shows(&self, piece: Lead) -> bool {
        self.both || self.lead == piece
    }

    pub fn set(&mut self, piece: Lead, show: bool) {
        if show {
            self.both |= self.lead != piece;
        } else {
            self.both = false;
            self.lead = match piece {
                Lead::Ticker => Lead::CompanyName,
                Lead::CompanyName => Lead::Ticker,
            };
        }
    }

    pub fn min_height(&self) -> u16 {
        let text = if self.subtitle {
            (2 * self.font_size + 12).max(38)
        } else {
            self.font_size + 6
        };
        text.max(if self.logo { self.logo_size + 4 } else { 0 })
            .max(24)
    }

    /// Row actions occupy this slot even without a logo. For a large logo the
    /// button stays centered on its artwork.
    pub fn slot(&self) -> f32 {
        f32::from(if self.logo {
            self.logo_size.max(22)
        } else {
            22
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Naming {
    Ticker,
    Name,
    Beside,
    Below,
    Everything,
}

impl Naming {
    pub const ALL: [Self; 5] = [
        Self::Ticker,
        Self::Name,
        Self::Beside,
        Self::Below,
        Self::Everything,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ticker => tr!("Ticker only"),
            Self::Name => tr!("Name only"),
            Self::Beside => tr!("Side by side"),
            Self::Below => tr!("Two lines"),
            Self::Everything => tr!("Everything"),
        }
    }

    pub fn apply(self, style: &mut Identity, chart: &mut bool) {
        let all = self == Self::Everything;
        *style = Identity {
            lead: if self == Self::Name {
                Lead::CompanyName
            } else {
                Lead::Ticker
            },
            both: !matches!(self, Self::Ticker | Self::Name),
            subtitle: matches!(self, Self::Below | Self::Everything),
            logo: all,
            exchange: all,
            flag: all,
            position: all,
            alert: all,
            earnings: all,
            dividend: all,
            status: all,
            ..*style
        };
        *chart = all;
    }

    pub fn matches(self, style: Identity, chart: bool) -> bool {
        let (mut candidate, mut trend) = (style, chart);
        self.apply(&mut candidate, &mut trend);
        (candidate, trend) == (style, chart)
    }
}

struct Names<'a> {
    first: Cow<'a, str>,
    second: Option<Cow<'a, str>>,
    exchange: Option<&'static str>,
}

impl Identity {
    pub fn primary<'a>(&self, item: &'a WatchlistInstrument) -> Cow<'a, str> {
        self.names(item, None).first
    }

    /// Resolve the two labels from market metadata. Never surface an opaque
    /// prediction token in place of a name, or duplicate an unresolved ticker.
    fn names<'a>(&self, item: &'a WatchlistInstrument, known: Option<&'a str>) -> Names<'a> {
        let id = &item.instrument;
        let exchange =
            (self.exchange && item.card.is_none()).then(|| id.source.name_beside(&id.symbol));
        if let Some(option) = rows::contract(item) {
            return Names {
                first: Cow::Owned(option.strike_name()),
                second: self
                    .both
                    .then(|| Cow::Owned(format!("{} {}", option.root, option.expiry_text()))),
                exchange,
            };
        }
        if item.card.is_some() || id.source.is_prediction_market() {
            return Names {
                first: Cow::Borrowed(item.shown_name()),
                second: (self.both && item.card.is_some())
                    .then_some(Cow::Borrowed(item.label.as_str())),
                exchange,
            };
        }
        let name = if item.is_named_by_ticker() {
            known
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(item.shown_name())
        } else {
            item.shown_name()
        };
        let mut first = Cow::Borrowed(name);
        let mut second = None;
        if self.shows(Lead::Ticker) || name.trim().is_empty() {
            let ticker = rows::title(item, Lead::Ticker);
            if self.both && !name.trim().is_empty() && !ticker.eq_ignore_ascii_case(name) {
                second = Some(if self.lead == Lead::Ticker {
                    std::mem::replace(&mut first, ticker)
                } else {
                    ticker
                });
            } else if !ticker.trim().is_empty() {
                first = ticker;
            }
        }
        Names {
            first,
            second,
            exchange,
        }
    }
}

#[cfg(test)]
mod tests;
