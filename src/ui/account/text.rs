//! Every amount, quantity and account number of the account pages becomes text here, and only here,
//! so that the eye in the bar covers all of them: on screen, in what is copied and in pictures.
//! Percentages and market prices are nobody's secret and stay.

use crate::format::group_thousands;
use crate::trading::ibkr::standing::AccountId;
use crate::ui::theme;
use eframe::egui::Color32;

/// What stands in for a figure that is covered: always as long, so it tells nothing.
pub const COVER: &str = "••••";
/// What stands in for a figure IBKR has not sent.
pub const NONE: &str = "—";

/// Whether the figures are covered.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Mask(pub bool);

impl Mask {
    fn cover(self, text: String) -> String {
        if self.0 { COVER.to_owned() } else { text }
    }

    /// `1,234.50 USD`
    pub fn money(self, amount: Option<f64>, currency: &str) -> String {
        self.of(amount, |amount| with_unit(fixed(amount), currency))
    }

    /// `+1,234.50 USD`
    pub fn gain(self, amount: Option<f64>, currency: &str) -> String {
        self.of(amount, |amount| {
            with_unit(format!("{}{}", plus(amount), fixed(amount)), currency)
        })
    }

    /// Every digit IBKR reports: `100.3`, never rounded.
    pub fn quantity(self, quantity: f64) -> String {
        self.cover(exact(quantity))
    }

    pub fn account(self, account: &AccountId) -> String {
        self.cover(account.number().to_owned())
    }

    /// A name a person typed, which can be their own.
    pub fn name(self, name: &str) -> String {
        self.cover(name.to_owned())
    }

    /// A sentence of IBKR's, which can name amounts and account numbers: every word with a digit in
    /// it is covered.
    pub fn sentence(self, text: &str) -> String {
        if !self.0 {
            return text.to_owned();
        }
        let words = text.split_whitespace().map(|word| {
            if word.contains(char::is_numeric) {
                COVER
            } else {
                word
            }
        });
        words.collect::<Vec<_>>().join(" ")
    }

    fn of(self, amount: Option<f64>, write: impl Fn(f64) -> String) -> String {
        amount
            .filter(|amount| amount.is_finite())
            .map_or_else(|| NONE.to_owned(), |amount| self.cover(write(amount)))
    }

    /// Green and red say which way an amount went, so a covered one has no colour.
    pub fn tint(self, amount: Option<f64>) -> Color32 {
        if self.0 {
            theme::text_primary()
        } else {
            direction(amount)
        }
    }
}

pub fn direction(amount: Option<f64>) -> Color32 {
    match amount {
        Some(amount) if amount > 0.0 => theme::up(),
        Some(amount) if amount < 0.0 => theme::down(),
        _ => theme::text_primary(),
    }
}

fn with_unit(text: String, unit: &str) -> String {
    if unit.is_empty() {
        text
    } else {
        format!("{text} {unit}")
    }
}

fn plus(amount: f64) -> &'static str {
    if (amount * 100.0).round() > 0.0 {
        "+"
    } else {
        ""
    }
}

fn fixed(amount: f64) -> String {
    let text = group_thousands(&format!("{amount:.2}"));
    if text == "-0.00" { "0.00".into() } else { text }
}

fn exact(value: f64) -> String {
    let text = format!("{value:.8}");
    group_thousands(text.trim_end_matches('0').trim_end_matches('.'))
}

/// A price as the market writes it: at least cents, and finer where it is finer.
pub fn price(value: Option<f64>) -> String {
    let Some(value) = value.filter(|value| value.is_finite()) else {
        return NONE.to_owned();
    };
    let text = format!("{value:.6}");
    let trimmed = text.trim_end_matches('0');
    let decimals = trimmed.len() - trimmed.find('.').map_or(trimmed.len(), |dot| dot + 1);
    if decimals < 2 {
        group_thousands(&format!("{value:.2}"))
    } else {
        group_thousands(trimmed)
    }
}

/// `+1.84%`
pub fn percent(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite())
        .map_or_else(|| NONE.to_owned(), |value| format!("{value:+.2}%"))
}

/// A count in few letters: `1.2M`.
pub fn count(value: Option<f64>) -> String {
    let Some(value) = value.filter(|value| value.is_finite()) else {
        return NONE.to_owned();
    };
    crate::format::COUNT_UNITS
        .iter()
        .find(|(unit, _)| value >= *unit)
        .map_or_else(
            || format!("{value:.0}"),
            |(unit, letter)| format!("{:.1}{letter}", value / unit),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_are_written_whole_and_covered_alike() {
        let open = Mask(false);
        assert_eq!(open.quantity(100.3), "100.3");
        assert_eq!(open.quantity(-1_250.0), "-1,250");
        assert_eq!(open.money(Some(-0.001), "USD"), "0.00 USD");
        assert_eq!(open.gain(Some(1_234.5), "CAD"), "+1,234.50 CAD");
        assert_eq!(open.gain(Some(-3.0), ""), "-3.00");
        assert_eq!(open.money(None, "USD"), NONE);
        assert_eq!(price(Some(5.0)), "5.00");
        assert_eq!(price(Some(0.12345)), "0.12345");
        let shut = Mask(true);
        assert_eq!(shut.money(Some(5.0), "USD"), COVER);
        assert_eq!(shut.quantity(7.0), COVER);
        assert_eq!(shut.account(&AccountId::new("DU0000001")), COVER);
        assert_eq!(shut.tint(Some(5.0)), shut.tint(Some(-5.0)));
    }
}
