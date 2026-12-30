use super::data::*;
use super::rows::{Leg, Qualifier, Role, Row};
use crate::format::{COUNT_UNITS, group_thousands, in_currency};
use crate::i18n::{datetime, tr, tr_c};
use crate::model::futures::{Category, Contract, Feed, Session, valid_price};
use crate::ui::kit::time_text;
use jiff::{Timestamp, civil::Date, tz::TimeZone};

pub(super) const DASH: &str = "—";
pub(super) const MASK: &str = "••••";

pub(super) fn category(c: Category) -> &'static str {
    match c {
        Category::Indices => tr!("America Index"),
        Category::Energy => tr!("Energy"),
        Category::Metals => tr!("Metals"),
        Category::Rates => tr!("Interest rates"),
        Category::Currencies => tr!("Currencies"),
        Category::Crypto => tr!("Crypto"),
        Category::Grains => tr!("Grains"),
    }
}

pub(super) fn reason(r: Reason) -> &'static str {
    match r {
        Reason::ApiReadOnly => tr!("Gateway has the read-only API enabled."),
        Reason::AutoResubmit => tr!("Gateway has automatic resubmission enabled."),
        Reason::ConfirmAccount => tr!("Confirm the live or paper account first."),
        Reason::OtherSender => tr!("Another computer is sending orders."),
        Reason::CanadianListing => tr!("IBKR Canada blocks orders on Canadian exchanges."),
        Reason::UnknownListing => tr!("Trading is locked until IBKR confirms the listing."),
        Reason::TradingOff => tr!("Trading is off."),
        Reason::Restricted => tr!("Trading is unavailable for this contract."),
    }
}

pub(super) fn lost(r: Recovery, time: &str) -> (String, &'static str) {
    match r {
        Recovery::Reconnect => (
            tr!("Connection lost. Last confirmed {time}.", time = time),
            tr!("Reconnect"),
        ),
        Recovery::TakeBack => (
            tr!(
                "Another session has market data. Last confirmed {time}.",
                time = time
            ),
            tr!("Take back session"),
        ),
        Recovery::SignIn => (
            tr!("IBKR signed out. Last confirmed {time}.", time = time),
            tr!("Sign in to IBKR"),
        ),
    }
}

pub(super) fn warning(w: Warning) -> &'static str {
    match w {
        Warning::NoStop => tr!("No stop"),
        Warning::TooFew => tr!("Partly protected"),
        Warning::TooMany => tr!("Exits exceed position"),
        Warning::PendingCancel => tr!("Cancel pending"),
        Warning::Triggered => tr!("Stop triggered but not filled"),
        Warning::OutsideHours => tr!("Stop inactive outside regular hours"),
        Warning::Unconfirmed => tr!("Unconfirmed order"),
    }
}

pub(super) fn protection(p: Position) -> Option<Warning> {
    p.warning.or_else(|| match p.protected {
        0 => Some(Warning::NoStop),
        n if n > p.held.unsigned_abs() => Some(Warning::TooMany),
        n if n < p.held.unsigned_abs() => Some(Warning::TooFew),
        _ => None,
    })
}

pub(super) fn position(p: Position, private: bool) -> String {
    let label = protection(p);
    if private {
        return label.map(warning).unwrap_or(MASK).to_owned();
    }
    if let Some(w) = label {
        return tr!(
            "{size} · {warning}",
            size = format!("{:+}", p.held),
            warning = warning(w)
        );
    }
    format!("{:+} · {}/{}", p.held, p.protected, p.held.unsigned_abs())
}

pub(super) fn feed(f: Feed) -> &'static str {
    match f {
        Feed::Live => tr!("Real-time"),
        Feed::Delayed => tr_c!("watchlist status", "Delayed"),
        Feed::Frozen => tr!("Frozen"),
        Feed::DelayedFrozen => tr!("Delayed and frozen"),
        Feed::Unknown => tr!("Feed unconfirmed"),
    }
}

pub(super) fn date(d: Option<Date>, compact: bool) -> String {
    let Some(d) = d else { return DASH.into() };
    let ymd = (d.year().into(), d.month().into(), d.day().into());
    if compact {
        datetime::month_day(ymd.0, ymd.1, ymd.2)
    } else {
        datetime::date(ymd.0, ymd.1, ymd.2)
    }
}

pub(super) fn month(month: &Contract, compact: bool) -> String {
    let d = month.delivery;
    if compact {
        return format!(
            "{}{:02}",
            datetime::month_short(d.month().into()),
            d.year().rem_euclid(100)
        );
    }
    datetime::month_year_short(d.year().into(), d.month().into())
}

pub(super) fn name(m: &Contract, compact: bool) -> String {
    format!("{} {}", m.root.symbol(), month(m, compact))
}

fn delivery(a: &Leg, compact: bool) -> String {
    let date = month(&a.month, compact);
    if a.shared_delivery {
        format!("{date} #{}", a.month.con_id)
    } else {
        date
    }
}

pub(super) fn title(row: &Row, compact: bool) -> String {
    let root = &row.root;
    let symbol = root.symbol();
    let label = match row.qualifier {
        Qualifier::None => symbol.to_owned(),
        Qualifier::Venue => format!("{symbol} {}", root.exchange()),
        Qualifier::Currency => format!("{symbol} {}", root.currency()),
        Qualifier::Both => format!("{symbol} {} {}", root.exchange(), root.currency()),
    };
    let Some(a) = &row.near else { return label };
    let near = delivery(a, compact);
    if let Some(b) = &row.far {
        format!("{label} {near} − {}", delivery(b, compact))
    } else if row.role == Role::Continuous {
        format!("{label}1! → {near}")
    } else {
        format!("{label} {near}")
    }
}

/// Keep the date readable at caption size. The full root is in the
/// header in month and spread mode, and the hover always has both.
pub(super) fn narrow_title(row: &Row, overview: bool) -> String {
    let symbol = row.root.symbol();
    let Some(a) = &row.near else {
        return symbol.into();
    };
    let near = delivery(a, true);
    if let Some(b) = &row.far {
        format!("{near} − {}", delivery(b, true))
    } else if row.role == Role::Continuous {
        format!("1! → {near}")
    } else if overview {
        if row.qualifier != Qualifier::None || a.shared_delivery {
            format!("{} #{}", month(&a.month, true), a.month.con_id)
        } else {
            // Root symbols are ASCII.
            format!("{}… {near}", &symbol[..symbol.len().min(4)])
        }
    } else {
        near
    }
}

pub(super) fn clock(ms: i64, zone: &TimeZone, date: bool) -> String {
    let Some(ts) = Timestamp::from_millisecond(ms).ok().filter(|_| ms > 0) else {
        return DASH.into();
    };
    let offset = i64::from(zone.to_offset(ts).seconds());
    if date {
        format!(
            "{} {}",
            time_text::date_text(ms + offset * 1000),
            time_text::time_text(ms + offset * 1000)
        )
    } else {
        time_text::time_text(ms + offset * 1000)
    }
}

pub(super) fn observation_time(ms: i64, now: i64, zone: &TimeZone) -> String {
    let date = |t| {
        Timestamp::from_millisecond(t)
            .ok()
            .map(|t| zone.to_datetime(t).date())
    };
    clock(ms, zone, date(ms) != date(now))
}

pub(super) fn session(span: Session, zone: &TimeZone, full: bool) -> String {
    let local = |ms| {
        if full {
            return clock(ms, zone, true);
        }
        let Ok(ts) = Timestamp::from_millisecond(ms) else {
            return DASH.into();
        };
        time_text::clock_time(ms, zone.to_offset(ts).seconds().into())
    };
    format!("{}–{}", local(span.start_ms), local(span.end_ms))
}

pub(super) fn age(now: i64, then: i64) -> String {
    let seconds = now.saturating_sub(then) / 1000;
    match seconds {
        ..0 => DASH.into(),
        0..60 => tr!("{n}s", n = seconds),
        60..3600 => tr!("{minutes}m", minutes = seconds / 60),
        3600..86400 => tr!("{hours}h", hours = seconds / 3600),
        _ => tr!("{days}d", days = seconds / 86400),
    }
}

pub(super) fn number(v: f64) -> String {
    if !valid_price(v) {
        return DASH.into();
    }
    if v == 0.0 {
        return "0".into();
    }
    if v.abs() >= 1e12 || v.abs() < 1e-9 {
        return format!("{v:.4e}");
    }
    format!("{v:.10}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

pub(super) fn price(value: Option<f64>, private: bool) -> String {
    if private {
        return MASK.into();
    }
    value.map(number).unwrap_or_else(|| DASH.into())
}

pub(super) fn cash(value: Option<f64>, currency: &str, private: bool, compact: bool) -> String {
    if private {
        return MASK.into();
    }
    let Some(amount) = value.filter(|v| valid_price(*v)) else {
        return DASH.into();
    };
    let text = if compact {
        short(amount)
    } else {
        let exact = number(amount);
        if exact.contains('e') {
            exact
        } else if exact
            .split_once('.')
            .is_some_and(|(_, digits)| digits.len() == 1)
        {
            group_thousands(&format!("{exact}0"))
        } else {
            group_thousands(&exact)
        }
    };
    in_currency(&text, Some(currency))
}

pub(super) fn short(v: f64) -> String {
    for (divisor, suffix) in COUNT_UNITS {
        if v.abs() >= divisor {
            let x = v / divisor;
            let precision = if x.abs() >= 100.0 {
                0
            } else if x.abs() >= 10.0 {
                1
            } else {
                2
            };
            return format!("{x:.precision$}{suffix}");
        }
    }
    number(v)
}
