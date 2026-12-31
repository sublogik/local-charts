use super::*;
use crate::model::PriceFormat;
use local_charts_market_core::calendar::civil_from_days;

pub(super) fn column(c: Column) -> &'static str {
    match c {
        Column::Bid => tr_c!("option chain column", "Bid"),
        Column::Ask => tr_c!("option chain column", "Ask"),
        Column::Mid => tr_c!("option chain column", "Mid"),
        Column::Last => tr_c!("option chain column", "Last"),
        Column::Spread => tr_c!("option chain column", "Spread"),
        Column::Delta => tr_c!("option chain column", "Delta"),
        Column::Iv => tr_c!("option chain column", "IV"),
        Column::Volume => tr_c!("option chain column", "Volume"),
        Column::Gamma => tr!("Gamma"),
        Column::TimeValue => tr!("Time value"),
        Column::OpenInterest => tr!("Open interest"),
        Column::VolOi => "Vol/OI",
        Column::Theta => tr!("Theta"),
        Column::Vega => tr!("Vega"),
        Column::Intrinsic => tr!("Intrinsic"),
        Column::Pop => "PoP",
        Column::Change => tr!("Change %"),
        Column::BreakEven => tr_c!("option chain column", "Breakeven"),
        Column::Time => tr!("Time"),
        Column::Close => tr_c!("price", "Close"),
    }
}

pub(super) fn preset(preset: ColumnPreset) -> &'static str {
    match preset {
        ColumnPreset::Standard => tr!("Standard"),
        ColumnPreset::Greeks => tr!("Greeks"),
        ColumnPreset::Income => tr!("Income / Theta"),
        ColumnPreset::Liquidity => tr!("Liquidity"),
    }
}

pub(super) fn strategy(kind: Strategy) -> &'static str {
    match kind {
        Strategy::Vertical => tr!("Vertical spread"),
        Strategy::Straddle => tr!("Straddle"),
        Strategy::Strangle => tr!("Strangle"),
        Strategy::IronCondor => tr!("Iron condor"),
        Strategy::Butterfly => tr!("Butterfly"),
        Strategy::Calendar => tr!("Calendar spread"),
        Strategy::RiskReversal => tr!("Risk reversal"),
        Strategy::Custom => tr!("Custom"),
    }
}

pub(super) fn strategy_short(kind: Strategy) -> &'static str {
    match kind {
        Strategy::Vertical => tr!("Vertical"),
        Strategy::Straddle => tr!("Straddle"),
        Strategy::Strangle => tr!("Strangle"),
        Strategy::IronCondor => tr!("Iron condor"),
        Strategy::Butterfly => tr!("Butterfly"),
        Strategy::Calendar => tr!("Calendar"),
        Strategy::RiskReversal => tr!("Risk rev."),
        Strategy::Custom => tr!("Custom"),
    }
}

pub(super) fn reason(s: &Snapshot, block: Block) -> &str {
    match block {
        Block::Inactive => match &s.state {
            State::ReadOnly(reason) | State::Lost(reason) => reason,
            _ => tr!("View only"),
        },
        Block::Canadian => tr!("IBKR Canada blocks orders on Canadian exchanges."),
        Block::UnknownListing => tr!("Listing exchange unconfirmed"),
        Block::Feed => tr!("Live quotes required"),
        Block::Missing => tr!("Waiting for a valid bid and ask"),
        Block::Stale => tr!("The quote is stale."),
        Block::Expired => tr!("Contract no longer listed"),
        Block::Incomplete => tr!("Select at least two legs."),
    }
}

pub(super) fn feed(feed: Feed) -> &'static str {
    match feed {
        Feed::Live => tr!("Live"),
        Feed::Frozen => tr_c!("watchlist status", "Frozen"),
        Feed::Delayed => tr_c!("watchlist status", "Delayed"),
        Feed::DelayedFrozen => tr!("Delayed · Frozen"),
        Feed::Unknown => tr_c!("watchlist status", "Unverified"),
    }
}

pub(super) fn side(right: Right) -> &'static str {
    match right {
        Right::Call => tr!("Calls"),
        Right::Put => tr!("Puts"),
    }
}

pub(super) fn date(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    crate::i18n::datetime::month_day(y, m, d)
}

pub(super) fn date_and_days(s: &Snapshot, e: &Expiry) -> String {
    tr!(
        "{date} · {days}d",
        date = date(e.day),
        days = e.day.saturating_sub(s.today)
    )
}

pub(super) fn expiry(s: &Snapshot, e: &Expiry) -> String {
    let mut label = date_and_days(s, e);
    if let Some(iv) = s.atm_iv(e) {
        use std::fmt::Write;
        let _ = write!(label, " · ≈{:.0}%", iv.value * 100.);
    }
    label
}

/// Never turn an off-cent option into an apparently different price.
pub(super) fn price(value: f64) -> String {
    let mut places = 2;
    while places < 9
        && (value * 10f64.powi(places)).fract().abs() > 1e-7
        && (value * 10f64.powi(places)).fract().abs() < 1. - 1e-7
    {
        places += 1;
    }
    PriceFormat {
        decimals: Some(places as u8),
        ..PriceFormat::AUTO
    }
    .format(value)
}

pub(super) fn number(col: Column, value: f64) -> String {
    match col {
        Column::Volume | Column::OpenInterest => {
            if let Some(&(scale, suffix)) = crate::format::COUNT_UNITS
                .iter()
                .find(|(scale, _)| value >= *scale)
            {
                format!("{:.1}{suffix}", value / scale)
            } else {
                format!("{value:.0}")
            }
        }
        Column::Time => clock(Some(value as i64)),
        Column::Delta => format!("{:.2}", if value.abs() < 0.005 { 0. } else { value }),
        Column::Gamma | Column::Theta | Column::Vega => {
            format!("{:.3}", if value.abs() < 0.0005 { 0. } else { value })
        }
        Column::Iv => format!("{:.1}%", value * 100.),
        Column::Pop => format!("{:.0}%", value * 100.),
        Column::VolOi => format!("{value:.2}×"),
        Column::Change => format!("{value:+.1}%"),
        _ => price(value),
    }
}
