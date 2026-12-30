use super::*;
use crate::i18n::tr_c;
use crate::i18n::{datetime, tr};
use crate::model::broker::ticket::display;

pub(super) fn issue(why: Issue) -> &'static str {
    match why {
        Issue::State => tr!("Trading is unavailable."),
        Issue::Privacy => tr!("Show amounts to trade."),
        Issue::Synthetic => tr!("Chart orders are unavailable on synthetic prices."),
        Issue::Replay => tr!("Trading is disabled in replay."),
        Issue::Account => tr!("Confirm the IBKR account and whether it is live or paper."),
        Issue::Canadian => {
            tr!("IBKR Canada blocks API orders on Canadian exchanges. Use an IBKR app.")
        }
        Issue::UnknownListing => tr!("Waiting for the listing exchange."),
        Issue::Contract => tr!("Select a tradable contract with a real expiry."),
        Issue::Live => tr!("Live trading needs successful paper tests and approval."),
        Issue::Position => tr!("Waiting for confirmed positions and open orders."),
        Issue::Unconfirmed => tr!("Unconfirmed order. New entries are blocked."),
        Issue::Conflict => tr!("An option exercise is unresolved."),
        Issue::Journal => tr!("The order journal is unavailable. Only cancellations are allowed."),
        Issue::Capacity => {
            tr!("IBKR allows 15 working orders per side, including existing orders.")
        }
        Issue::Weekend => tr!("24/7 trading awaits weekend verification."),
        Issue::Session => tr!("This session is unavailable."),
        Issue::Type => tr!("This order type, duration or session is unavailable."),
        Issue::ExtendedStop => {
            tr!("Plain stops only work in regular hours. Use a stop limit outside them.")
        }
        Issue::Rules => tr!("Waiting for price increments."),
        Issue::Price => tr!("Enter a valid price."),
        Issue::Tick => tr!("Use the price increment for this route."),
        Issue::Trail => {
            tr!("Check the trail. A trailing limit needs either a limit price or an offset.")
        }
        Issue::Size => tr!("Enter a positive whole quantity."),
        Issue::Dollars => tr!("USD sizing requires a USD stock and a price."),
        Issue::Quote => tr!("A fresh live bid and ask are required."),
        Issue::Moved => tr!("Quote or quantity changed. Nothing was sent."),
        Issue::ExitSize => tr!("Enter whole units or a percentage with up to two decimal places."),
        Issue::Reversal => tr!("Close this position before opening one in the opposite direction."),
        Issue::Excess => tr!("Exits exceed the available quantity."),
        Issue::ZeroStep => tr!("An exit rounds to zero. Increase its size."),
        Issue::ExitSide => tr!("Check the target and stop prices against the entry or market."),
        Issue::Method => tr!("Choose how to place the exits."),
        Issue::NoExit => tr!("Add a target or stop."),
        Issue::Pairs => tr!("Linked exits need paper verification. Use one stop and price alerts."),
        Issue::SingleStop => tr!("A verified stop for the full quantity is required."),
        Issue::Gap => tr!("The gap exceeds your limit. Use one stop and price alerts."),
        Issue::Bracket => tr!("This bracket needs full stop coverage and paper verification."),
        Issue::Stale | Issue::Expired => tr!("This review expired. Nothing was sent."),
        Issue::Incomplete => tr!("The IBKR preview is incomplete."),
        Issue::Refused => tr!("IBKR refused the order."),
        Issue::Changed => tr!("Order details changed. Request a new preview."),
        Issue::Foreign => tr!("View only. Manage this order in IBKR."),
        Issue::Fraction => tr!("Trade the remaining fraction in an IBKR app."),
        Issue::Margin => tr!("Insufficient margin"),
        Issue::Route => tr!("Select a valid route."),
        Issue::Trigger => tr!("Choose a supported trigger."),
        Issue::Preset => tr!("This preset does not apply to this product."),
        Issue::Stage => tr!("Staging is unavailable."),
        Issue::Duplicate => tr!("This review has already been used."),
    }
}

pub(super) fn masked(code: &str) -> String {
    let start = code.char_indices().rev().nth(3).map_or(0, |(byte, _)| byte);
    format!("••{}", &code[start..])
}

pub(super) fn account(a: &Account) -> String {
    let suffix = masked(&a.code);
    if a.name.is_empty() || a.name == a.code {
        suffix
    } else {
        format!("{} · {suffix}", a.name)
    }
}

pub(super) fn environment(s: &Snapshot) -> &'static str {
    match s.book.identity.account.environment {
        Some(Environment::Live) => tr!("LIVE"),
        Some(Environment::Paper) => tr!("PAPER"),
        None => tr!("Unconfirmed"),
    }
}

pub(super) fn side(v: Side) -> &'static str {
    match v {
        Side::Buy => tr_c!("side", "Buy"),
        Side::Sell => tr_c!("side", "Sell"),
    }
}

pub(super) fn kind(k: Kind) -> &'static str {
    match k {
        Kind::Limit => tr_c!("order type", "Limit"),
        Kind::Market => tr_c!("order type", "Market"),
        Kind::Stop => tr_c!("order type", "Stop"),
        Kind::StopLimit => tr_c!("order type", "Stop limit"),
        Kind::Trail => tr!("Trailing stop"),
        Kind::TrailLimit => tr!("Trailing stop limit"),
        Kind::MarketTouched => tr_c!("order type", "Market if touched"),
        Kind::LimitTouched => tr_c!("order type", "Limit if touched"),
        Kind::MarketClose => tr_c!("order type", "Market on close"),
        Kind::LimitClose => tr_c!("order type", "Limit on close"),
        Kind::MidPrice => "MidPrice",
        Kind::Relative => tr_c!("order type", "Relative"),
        Kind::Adaptive => "Adaptive",
    }
}

pub(super) fn terms(t: Terms) -> String {
    use std::fmt::Write;
    let mut label = kind(t.kind).to_owned();
    if matches!(t.kind, Kind::Limit | Kind::Stop)
        && t.trigger_method == Trigger::Default
        && let Some(price) = t.price()
    {
        let _ = write!(label, " {price}");
        return label;
    }
    for (name, price) in [
        ("STP", t.trigger),
        ("LMT", t.limit),
        ("TRAIL", t.trail),
        ("Δ", t.offset),
    ] {
        if let Some(p) = price {
            let _ = write!(label, " · {name} {p}");
            if name == "TRAIL" && t.percent {
                label.push('%');
            }
        }
    }
    if t.trigger_method != Trigger::Default {
        let _ = write!(label, " · {}", trigger(t.trigger_method));
    }
    label
}

pub(super) fn trigger(t: Trigger) -> &'static str {
    match t {
        Trigger::Default => tr!("Default"),
        Trigger::Last => tr_c!("option chain column", "Last"),
        Trigger::DoubleBidAsk => tr!("Double bid / ask"),
        Trigger::BidAsk => tr!("Bid / ask"),
    }
}

pub(super) fn tif(t: Tif) -> &'static str {
    match t {
        Tif::Day => tr_c!("order duration", "Day"),
        Tif::Gtc => "GTC",
        Tif::Gtd(_) => "GTD",
        Tif::Ioc => "IOC",
        Tif::Fok => "FOK",
        Tif::Open => tr_c!("order duration", "At the open"),
    }
}

/// Good-till-date orders can expire in a different year and the two
/// occurrences of a local time during the autumn clock change are distinct.
pub(super) fn duration(s: &Snapshot, t: Tif) -> String {
    if let Tif::Gtd(at) = t
        && let Ok(ts) = jiff::Timestamp::from_millisecond(at)
    {
        let z = ts.to_zoned_datetime(s.zone.clone());
        let day = datetime::date(z.year().into(), z.month().into(), z.day().into());
        format!("GTD · {day} {} {}", clock(s, at), z.offset())
    } else {
        tif(t).into()
    }
}

pub(super) fn session(s: Session) -> &'static str {
    match s {
        Session::Regular => tr_c!("trading session", "Regular"),
        Session::Extended => tr!("Extended hours"),
        Session::EarlyAndDay => tr!("Early + day"),
        Session::AllWeek => "24/7",
    }
}

pub(super) fn method(m: Method) -> &'static str {
    match m {
        Method::Naked => tr!("No attached stop"),
        Method::Master => tr!("Master stop"),
        Method::Bracket => tr!("Bracket"),
        Method::Existing => tr!("Position exits"),
        Method::AfterFill => tr!("After the fill"),
        Method::Alerts => tr!("One stop + alerts"),
    }
}

pub(super) fn role(r: Role) -> String {
    match r {
        Role::Entry => tr!("Entry").into(),
        Role::Sale => tr!("Close position").into(),
        Role::Target(i) => format!("TP{i}"),
        Role::Stop(i) => format!("SL{i}"),
        Role::Master => "MSL".into(),
        Role::Unknown => tr!("Order").into(),
    }
}

pub(super) fn status(v: Status) -> &'static str {
    match v {
        Status::Working => tr!("Working"),
        Status::Unconfirmed => tr!("Unconfirmed"),
        Status::PendingCancel => tr!("Cancel pending · unprotected"),
        Status::PendingChange => tr!("Change pending"),
        Status::Held => tr!("Waiting for entry"),
        Status::Inactive => tr!("Inactive"),
        Status::OutsideSession => tr!("Outside session · unprotected"),
        Status::TriggeredUnfilled => tr!("Stop triggered, not filled"),
        Status::IgnoredHours => tr!("IBKR ignored extended hours"),
    }
}

pub(super) fn clock(s: &Snapshot, at: Time) -> String {
    if at <= 0 {
        return "—".into();
    }
    let Ok(ts) = jiff::Timestamp::from_millisecond(at) else {
        return "—".into();
    };
    let z = ts.to_zoned_datetime(s.zone.clone());
    format!("{:02}:{:02}:{:02}", z.hour(), z.minute(), z.second())
}

pub(super) fn local(s: &Snapshot, at: Time) -> Option<String> {
    let z = jiff::Timestamp::from_millisecond(at)
        .ok()?
        .to_zoned_datetime(s.zone.clone());
    let when = datetime::month_day_time(
        (z.year().into(), z.month().into(), z.day().into()),
        (z.hour().into(), z.minute().into(), z.second().into()),
        false,
    );
    Some(format!("{when} {}", z.offset()))
}

pub(super) fn hours(s: &Snapshot, window: Window) -> String {
    match (local(s, window.start), local(s, window.end)) {
        (Some(start), Some(end)) => format!("{start} – {end}"),
        _ => issue(Issue::Session).into(),
    }
}

pub(super) fn number(n: Option<Number>) -> String {
    n.map(display).unwrap_or_else(|| "—".into())
}

pub(super) fn money(value: Option<&Money>) -> String {
    value
        .map(|m| format!("{} {}", display(m.amount), m.currency))
        .unwrap_or_else(|| tr!("Not provided by IBKR").into())
}
