//! Frankfurter, where the fiat rates come from: its address and how it answers.

use super::error::FxError;
use serde::Deserialize;

pub(super) const RATES: &str = "https://api.frankfurter.dev/v2/rates";
/// The currencies asked for, besides the dollar every rate is quoted against.
pub(super) const QUOTES: &str = "EUR,GBP,JPY,CHF,CAD,VND";

pub(super) fn parse_frankfurter(body: &str) -> Result<Vec<(Option<String>, String, f64)>, FxError> {
    #[derive(Deserialize)]
    struct Item {
        base: Option<String>,
        date: Option<String>,
        quote: String,
        rate: f64,
    }
    let items: Vec<Item> = serde_json::from_str(body)
        .map_err(|_| FxError::InvalidResponse("Frankfurter".to_owned()))?;
    // An unusable rate is a failed response, not evidence of a holiday.
    if items
        .iter()
        .any(|item| !item.rate.is_finite() || item.rate <= 0.0)
    {
        return Err(FxError::InvalidResponse("Frankfurter".to_owned()));
    }
    Ok(items
        .into_iter()
        .filter(|item| item.base.as_deref().is_none_or(|code| code == "USD"))
        .map(|item| (item.date, item.quote, item.rate))
        .collect())
}
