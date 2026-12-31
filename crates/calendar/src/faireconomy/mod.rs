//! Keyless FairEconomy / ForexFactory JSON fallback for filling missing `forecast` and `prior`
//! figures on `biquote.io` releases. Pure parsing and matching only — the caller fetches the
//! pages and caches them.

#[cfg(test)]
mod tests;

use crate::{EconomicEvent, Error, Unit};
use local_charts_market_core::calendar::parse_iso8601;
use serde::Deserialize;
use std::collections::HashMap;

pub const THIS_WEEK_URL: &str = "https://nfs.faireconomy.media/ff_calendar_thisweek.json";
pub const NEXT_WEEK_URL: &str = "https://nfs.faireconomy.media/ff_calendar_nextweek.json";

/// A parsed numeric figure together with its unit and scale letter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Figure {
    pub value: f64,
    pub unit: Unit,
}

/// One parsed FairEconomy calendar entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub at_ms: i64,
    /// Lowercase economy code (`us`, `eu`, `gb`, `jp`, `ca`, `au`, `nz`, `ch`, `cn`).
    pub country: &'static str,
    pub title: String,
    pub forecast: Option<Figure>,
    pub prior: Option<Figure>,
}

#[derive(Deserialize)]
struct Row {
    title: String,
    country: String,
    date: String,
    #[serde(default)]
    forecast: String,
    #[serde(default)]
    previous: String,
}

/// Maps a FairEconomy currency code to our lowercase economy code.
fn currency_to_country(code: &str) -> Option<&'static str> {
    match code.trim().to_ascii_uppercase().as_str() {
        "USD" => Some("us"),
        "EUR" => Some("eu"),
        "GBP" => Some("gb"),
        "JPY" => Some("jp"),
        "CAD" => Some("ca"),
        "AUD" => Some("au"),
        "NZD" => Some("nz"),
        "CHF" => Some("ch"),
        "CNY" => Some("cn"),
        _ => None,
    }
}

/// Euro area events may appear under either `eu` or `ez`.
fn country_key(code: &str) -> &str {
    match code {
        "ez" => "eu",
        other => other,
    }
}

/// Parses a FairEconomy JSON feed (`ff_calendar_thisweek.json` / `ff_calendar_nextweek.json`).
/// Invalid top-level JSON returns [`Error::Unreadable`]; individual unrecognised or malformed
/// rows are skipped.
pub fn parse(json: &str) -> Result<Vec<Entry>, Error> {
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(json).map_err(|_| Error::Unreadable)?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in rows {
        let Ok(row) = serde_json::from_value::<Row>(row) else {
            continue;
        };
        let Some(country) = currency_to_country(&row.country) else {
            continue;
        };
        let Some(at_ms) = parse_iso8601(&row.date) else {
            continue;
        };
        let forecast = parse_figure(&row.forecast);
        let prior = parse_figure(&row.previous);
        if forecast.is_none() && prior.is_none() {
            continue;
        }
        entries.push(Entry {
            at_ms,
            country,
            title: row.title,
            forecast,
            prior,
        });
    }
    Ok(entries)
}

/// Parses formatted FairEconomy values such as `"188K"`, `"-0.2%"`, `"1.64M"`, `"-110B"`,
/// `"4.25%"`, `"1,234K"`, or `"51.2"`. Rejects non-numeric, split (`"0.5|0.4"`), inequality
/// (`"<0.1%"`), or unknown-unit strings.
pub fn parse_figure(text: &str) -> Option<Figure> {
    let mut s = text.trim();
    if s.is_empty() || matches!(s, "-" | "—" | "N/A" | "n/a") {
        return None;
    }
    let percent = if let Some(rest) = s.strip_suffix('%') {
        s = rest.trim_end();
        true
    } else {
        false
    };
    let scale = if !percent {
        match s.as_bytes().last().copied() {
            Some(b'K' | b'k') => {
                s = &s[..s.len() - 1];
                Some('K')
            }
            Some(b'M' | b'm') => {
                s = &s[..s.len() - 1];
                Some('M')
            }
            Some(b'B' | b'b') => {
                s = &s[..s.len() - 1];
                Some('B')
            }
            Some(b'T' | b't') => {
                s = &s[..s.len() - 1];
                Some('T')
            }
            _ => None,
        }
    } else {
        None
    };
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    // Only ASCII sign, digits, decimal point, and thousands commas are permitted.
    if !s
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b','))
    {
        return None;
    }
    let cleaned = if s.contains(',') {
        std::borrow::Cow::Owned(s.replace(',', ""))
    } else {
        std::borrow::Cow::Borrowed(s)
    };
    let value: f64 = cleaned.parse().ok()?;
    if !value.is_finite() {
        return None;
    }
    Some(Figure {
        value,
        unit: Unit { percent, scale },
    })
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Period {
    None,
    Mom,
    Qoq,
    Yoy,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Canonical {
    InitialJoblessClaims,
    ContinuingJoblessClaims,
    JoblessClaims4WeekAvg,
    Cpi { core: bool, period: Period },
    Ppi { core: bool, period: Period },
    Pce { core: bool, period: Period },
    RetailSales { core: bool, period: Period },
    DurableGoods { core: bool, period: Period },
    NonFarmPayrolls,
    AdpEmployment,
    UnemploymentRate,
    AverageHourlyEarnings(Period),
    JoltsJobOpenings,
    Gdp { period: Period },
    GdpPriceIndex { period: Period },
    IsmManufacturingPmi,
    IsmManufacturingPrices,
    IsmServicesPmi,
    CrudeOilInventories,
    NaturalGasStorage,
    PolicyRate,
    EmpireStateManufacturing,
    PhillyFedManufacturing,
    MichiganSentiment,
    CbConsumerConfidence,
    ExistingHomeSales,
    NewHomeSales,
    PendingHomeSales(Period),
    BuildingPermits,
    HousingStarts,
    TradeBalance,
    IndustrialProduction(Period),
    PersonalSpending(Period),
    PersonalIncome(Period),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Identity {
    Known(Canonical),
    ExactNormalized(String),
}

fn normalized_words(title: &str) -> Vec<String> {
    title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_lowercase())
        .collect()
}

fn pad(words: &[String]) -> String {
    let mut out = String::new();
    out.push(' ');
    for w in words {
        out.push_str(w);
        out.push(' ');
    }
    out
}

fn extract_period(padded: &str) -> Period {
    if padded.contains(" m m ") || padded.contains(" mom ") {
        Period::Mom
    } else if padded.contains(" q q ") || padded.contains(" qoq ") {
        Period::Qoq
    } else if padded.contains(" y y ") || padded.contains(" yoy ") {
        Period::Yoy
    } else {
        Period::None
    }
}

fn standardize_period(words: &[String]) -> String {
    let mut out = Vec::with_capacity(words.len());
    let mut i = 0;
    while i < words.len() {
        if i + 1 < words.len() {
            match (words[i].as_str(), words[i + 1].as_str()) {
                ("m", "m") => {
                    out.push("mom");
                    i += 2;
                    continue;
                }
                ("q", "q") => {
                    out.push("qoq");
                    i += 2;
                    continue;
                }
                ("y", "y") => {
                    out.push("yoy");
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(words[i].as_str());
        i += 1;
    }
    out.join(" ")
}

fn canonical_identity(title: &str) -> Identity {
    let words = normalized_words(title);
    let padded = pad(&words);
    let period = extract_period(&padded);
    let has = |needle: &str| padded.contains(needle);
    let any = |needles: &[&str]| needles.iter().any(|n| padded.contains(n));

    let known = if any(&[" continuing jobless claims ", " continuing claims "]) {
        Some(Canonical::ContinuingJoblessClaims)
    } else if has(" jobless claims ")
        && any(&[" 4 week ", " 4week ", " average ", " avg "])
    {
        Some(Canonical::JoblessClaims4WeekAvg)
    } else if any(&[" initial jobless claims ", " unemployment claims "])
        && !any(&[" continuing ", " 4 week ", " 4week ", " average ", " avg "])
    {
        Some(Canonical::InitialJoblessClaims)
    } else if any(&[" adp "]) && any(&[" employment ", " payrolls "]) {
        Some(Canonical::AdpEmployment)
    } else if any(&[
        " non farm payrolls ",
        " nonfarm payrolls ",
        " non farm employment change ",
        " nonfarm employment change ",
    ]) && !has(" adp ")
        && !has(" private ")
    {
        Some(Canonical::NonFarmPayrolls)
    } else if has(" unemployment rate ")
        && !any(&[" u 6 ", " u6 ", " youth ", " underemployment "])
    {
        Some(Canonical::UnemploymentRate)
    } else if has(" average hourly earnings ") {
        Some(Canonical::AverageHourlyEarnings(period))
    } else if has(" jolts ") && has(" job openings ") {
        Some(Canonical::JoltsJobOpenings)
    } else if any(&[
        " pce price index ",
        " personal consumption expenditures price ",
    ]) {
        Some(Canonical::Pce {
            core: has(" core "),
            period,
        })
    } else if any(&[
        " cpi ",
        " consumer price index ",
        " consumer prices index ",
        " inflation rate ",
    ]) && !any(&[" trimmed ", " median ", " flash ", " harmonized ", " hicp "])
    {
        Some(Canonical::Cpi {
            core: has(" core "),
            period,
        })
    } else if any(&[" ppi ", " producer price index ", " producer prices index "])
        && !any(&[" input ", " output "])
    {
        Some(Canonical::Ppi {
            core: has(" core "),
            period,
        })
    } else if has(" retail sales ") && !any(&[" control group ", " ex gas "]) {
        let core = has(" core ") || has(" ex autos ") || has(" excluding autos ");
        Some(Canonical::RetailSales { core, period })
    } else if has(" durable goods orders ") && !has(" ex defense ") {
        let core = has(" core ")
            || has(" ex transportation ")
            || has(" excluding transportation ");
        Some(Canonical::DurableGoods { core, period })
    } else if has(" gdp price index ") || has(" gdp deflator ") {
        Some(Canonical::GdpPriceIndex { period })
    } else if (has(" gdp ") || has(" gross domestic product "))
        && !any(&[
            " price ",
            " deflator ",
            " per capita ",
            " atlanta ",
            " sales ",
            " consumption ",
            " investment ",
            " demand ",
            " expenditure ",
            " chain ",
            " pce ",
            " core ",
            " capital ",
        ])
    {
        Some(Canonical::Gdp { period })
    } else if has(" ism manufacturing prices ") {
        Some(Canonical::IsmManufacturingPrices)
    } else if has(" ism manufacturing pmi ") {
        Some(Canonical::IsmManufacturingPmi)
    } else if any(&[" ism services pmi ", " ism non manufacturing pmi "]) {
        Some(Canonical::IsmServicesPmi)
    } else if any(&[
        " crude oil inventories ",
        " crude oil stocks change ",
        " eia crude oil stocks ",
    ]) && !has(" cushing ")
    {
        Some(Canonical::CrudeOilInventories)
    } else if any(&[" natural gas storage ", " natural gas stocks change "]) {
        Some(Canonical::NaturalGasStorage)
    } else if any(&[
        " federal funds rate ",
        " fed interest rate decision ",
        " interest rate decision ",
        " main refinancing rate ",
        " official bank rate ",
        " boj policy rate ",
        " snb policy rate ",
        " cash rate ",
        " overnight rate ",
    ]) && !any(&[
        " statement ",
        " statements ",
        " minutes ",
        " press conference ",
        " projection ",
        " projections ",
    ])
    {
        Some(Canonical::PolicyRate)
    } else if has(" empire state manufacturing ") {
        Some(Canonical::EmpireStateManufacturing)
    } else if any(&[" philly fed manufacturing ", " philadelphia fed manufacturing "]) {
        Some(Canonical::PhillyFedManufacturing)
    } else if any(&[" uom consumer sentiment ", " michigan consumer sentiment "])
        && !has(" expectations ")
        && !has(" inflation ")
    {
        Some(Canonical::MichiganSentiment)
    } else if has(" cb consumer confidence ") {
        Some(Canonical::CbConsumerConfidence)
    } else if has(" existing home sales ") && !has(" mom ") && !has(" m m ") {
        Some(Canonical::ExistingHomeSales)
    } else if has(" new home sales ") && !has(" mom ") && !has(" m m ") {
        Some(Canonical::NewHomeSales)
    } else if has(" pending home sales ") {
        Some(Canonical::PendingHomeSales(period))
    } else if has(" building permits ") && period == Period::None {
        Some(Canonical::BuildingPermits)
    } else if has(" housing starts ") && period == Period::None {
        Some(Canonical::HousingStarts)
    } else if has(" trade balance ") && !any(&[" goods ", " non eu "]) {
        Some(Canonical::TradeBalance)
    } else if has(" industrial production ") {
        Some(Canonical::IndustrialProduction(period))
    } else if has(" personal spending ") {
        Some(Canonical::PersonalSpending(period))
    } else if has(" personal income ") {
        Some(Canonical::PersonalIncome(period))
    } else {
        None
    };

    match known {
        Some(canonical) => Identity::Known(canonical),
        None => Identity::ExactNormalized(standardize_period(&words)),
    }
}

fn scale_factor(scale: Option<char>) -> f64 {
    match scale {
        None => 1.0,
        Some('K') => 1e3,
        Some('M') => 1e6,
        Some('B') => 1e9,
        Some('T') => 1e12,
        Some(_) => 1.0,
    }
}

/// Converts `fig` into the unit and scale of `target`, rejecting incompatible units so we never
/// produce a wrong 1000× number. May adopt `fig.unit` onto `target.unit` only when `target` has
/// no unit metadata and no existing numeric figures yet.
fn convert_for(fig: Figure, target: &mut EconomicEvent) -> Option<f64> {
    let existing = target.actual.or(target.forecast).or(target.prior);

    // 1. Percentage compatibility.
    if target.unit.percent != fig.unit.percent {
        if fig.unit.percent
            && !target.unit.percent
            && target.unit.scale.is_none()
            && existing.is_none()
        {
            target.unit.percent = true;
            return Some(fig.value);
        }
        return None;
    }
    if target.unit.percent {
        // Both are percent; reject if fallback somehow carried a scale letter.
        return fig.unit.scale.is_none().then_some(fig.value);
    }

    // 2. Non-percent scale compatibility.
    match (target.unit.scale, fig.unit.scale) {
        (None, None) => Some(fig.value),
        (Some(t), Some(f)) if t == f => Some(fig.value),
        (Some(t), Some(f)) => {
            let ratio = scale_factor(Some(f)) / scale_factor(Some(t));
            let value = fig.value * ratio;
            value.is_finite().then_some(value)
        }
        (None, Some(f)) => {
            if let Some(reference) = existing {
                // Target already has a figure with no scale letter: accept the unscaled value only
                // if its order of magnitude agrees with the existing figure (avoiding a 1000x bug
                // when the primary feed omitted its multiplier metadata).
                let scaled = fig.value * scale_factor(Some(f));
                if !scaled.is_finite() {
                    return None;
                }
                let a = reference.abs();
                let b = scaled.abs();
                if a > 0.0 && b > 0.0 {
                    let ratio = a / b;
                    if (0.1..=10.0).contains(&ratio) {
                        return Some(scaled);
                    }
                }
                None
            } else {
                // Target has no figures and no scale yet: adopt fallback's scale cleanly.
                target.unit.scale = Some(f);
                Some(fig.value)
            }
        }
        (Some(_), None) => {
            // A bare non-zero number against a scaled target (K/M/B/T) is ambiguous.
            (fig.value == 0.0).then_some(0.0)
        }
    }
}

/// Fills strictly missing (`None`) `forecast` and `prior` fields on `events` from matching
/// FairEconomy `entries`. Never overwrites any non-`None` biquote value. Returns the number of
/// events that received at least one filled field.
pub fn fill_missing(events: &mut [EconomicEvent], entries: &[Entry]) -> usize {
    if entries.is_empty() || events.is_empty() {
        return 0;
    }
    type Key<'a> = (&'a str, i64, Identity);
    let mut index: HashMap<Key<'_>, Option<&Entry>> = HashMap::with_capacity(entries.len());
    for entry in entries {
        let key = (
            country_key(entry.country),
            entry.at_ms,
            canonical_identity(&entry.title),
        );
        // If two fallback rows collapse to the same key, mark ambiguous (`None`) and never guess.
        index
            .entry(key)
            .and_modify(|slot| *slot = None)
            .or_insert(Some(entry));
    }

    // Enforce strict 1-to-1 matching on the biquote side too: if 2+ biquote events collapse to
    // the same `(country, at_ms, Identity)` key, skip all of them rather than risk cross-filling.
    let mut target_counts: HashMap<(String, i64, Identity), usize> =
        HashMap::with_capacity(events.len());
    for event in events.iter() {
        if !event.exact_time {
            continue;
        }
        let key = (
            country_key(&event.country).to_owned(),
            event.at_ms,
            canonical_identity(&event.name),
        );
        *target_counts.entry(key).or_insert(0) += 1;
    }

    let mut updated = 0usize;
    for event in events.iter_mut() {
        if !event.exact_time || (event.forecast.is_some() && event.prior.is_some()) {
            continue;
        }
        let identity = canonical_identity(&event.name);
        let country = country_key(&event.country);
        if target_counts
            .get(&(country.to_owned(), event.at_ms, identity.clone()))
            .copied()
            .unwrap_or(0)
            != 1
        {
            continue;
        }
        let Some((forecast, prior)) = ({
            let key = (country, event.at_ms, identity);
            index
                .get(&key)
                .and_then(|slot| *slot)
                .map(|entry| (entry.forecast, entry.prior))
        }) else {
            continue;
        };
        let mut changed = false;
        if event.forecast.is_none()
            && let Some(fig) = forecast
            && let Some(value) = convert_for(fig, event)
        {
            event.forecast = Some(value);
            changed = true;
        }
        if event.prior.is_none()
            && let Some(fig) = prior
            && let Some(value) = convert_for(fig, event)
        {
            event.prior = Some(value);
            changed = true;
        }
        if changed {
            updated += 1;
        }
    }
    updated
}
