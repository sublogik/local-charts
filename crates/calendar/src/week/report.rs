//! Report families use the provider's unlocalized release name. Match full words so, for
//! example, a mention of "Fed" alone does not turn a regional survey into an FOMC meeting.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Report {
    Cpi,
    Ppi,
    Fomc,
    Claims,
    Payrolls,
    Pce,
    Gdp,
    Unemployment,
    RetailSales,
    Pmi,
    Openings,
    Earnings,
    Adp,
    Confidence,
    Housing,
    Oil,
}

impl Report {
    pub const ALL: [Self; 16] = [
        Self::Cpi,
        Self::Ppi,
        Self::Fomc,
        Self::Claims,
        Self::Payrolls,
        Self::Pce,
        Self::Gdp,
        Self::Unemployment,
        Self::RetailSales,
        Self::Pmi,
        Self::Openings,
        Self::Earnings,
        Self::Adp,
        Self::Confidence,
        Self::Housing,
        Self::Oil,
    ];

    pub fn of(name: &str) -> Option<Self> {
        let mut label = String::with_capacity(name.len() + 2);
        label.push(' ');
        for word in name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
        {
            label.push_str(word);
            label.push(' ');
        }
        label.make_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|s| label.contains(s));
        Some(
            if has(&[" cpi ", " consumer price index ", " consumer prices index "]) {
                Self::Cpi
            } else if has(&[" ppi ", " producer price index ", " producer prices index "]) {
                Self::Ppi
            } else if has(&[
                " fomc ",
                " fed interest rate decision ",
                " federal funds rate ",
                " fed rate decision ",
                " federal open market committee ",
            ]) {
                Self::Fomc
            } else if has(&[
                " jobless claims ",
                " unemployment claims ",
                " claims for unemployment ",
            ]) {
                Self::Claims
            } else if has(&[" adp "]) {
                Self::Adp
            } else if has(&[
                " nfp ",
                " nonfarm payrolls ",
                " non farm payrolls ",
                " nonfarm employment change ",
                " non farm employment change ",
            ]) {
                Self::Payrolls
            } else if has(&[" pce ", " personal consumption expenditures price "]) {
                Self::Pce
            } else if has(&[" gdp ", " gross domestic product "]) {
                Self::Gdp
            } else if has(&[" unemployment rate "]) {
                Self::Unemployment
            } else if has(&[" retail sales "]) {
                Self::RetailSales
            } else if has(&[" pmi ", " purchasing managers index "]) {
                Self::Pmi
            } else if has(&[" job openings "]) {
                Self::Openings
            } else if has(&[" hourly earnings "]) {
                Self::Earnings
            } else if has(&[" consumer confidence ", " consumer sentiment "]) {
                Self::Confidence
            } else if has(&[" housing starts ", " building permits ", " home sales "]) {
                Self::Housing
            } else if has(&[" crude oil stocks ", " crude oil inventories "]) {
                Self::Oil
            } else {
                return None;
            },
        )
    }
}
