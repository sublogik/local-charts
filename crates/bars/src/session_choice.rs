//! How a chart's choice of trading session is written: the names its menus give it, and the Pine
//! ticker id that carries it. TradingView's `syminfo.tickerid` on a chart of the extended hours is
//! not the plain symbol, which is how `request.security(syminfo.tickerid, …)` reads the chart's own
//! hours. Here the session is appended (`ALPACA:AAPL@extended`), in front of any chart construction
//! ([`crate::synthetic::ticker`]); a plain ticker is the regular one.

use local_charts_market_core::market::session::SessionMode;

/// The hours a choice shows, New York time.
pub fn hours(session: SessionMode) -> &'static str {
    match session {
        SessionMode::Regular => "09:30–16:00",
        SessionMode::Extended => "04:00–20:00",
        SessionMode::Hours24 => "20:00–20:00",
        SessionMode::Hours23 | SessionMode::ExtendedDays => "21:00–20:00",
    }
}

/// TradingView's id of a session, as `syminfo.session` reads it.
pub fn id(session: SessionMode) -> &'static str {
    match session {
        SessionMode::Regular => "regular",
        SessionMode::Extended | SessionMode::ExtendedDays => "extended",
        SessionMode::Hours24 => "24h",
        SessionMode::Hours23 => "23h",
    }
}

/// Days that hold the extended hours are the choice of one chart and have no ticker of their own: an
/// alert, or a script on any other chart, that names the market reads its regular days.
fn suffix(session: SessionMode) -> &'static str {
    match session {
        SessionMode::Regular | SessionMode::ExtendedDays => "",
        SessionMode::Extended => "@extended",
        SessionMode::Hours24 => "@24h",
        SessionMode::Hours23 => "@23h",
    }
}

/// What [`series_name`] adds for the days that [`encode`] does not name.
const EXTENDED_DAYS: &str = "@extended-days";

/// The symbol without a session, and the session it named.
pub fn split(ticker: &str) -> (&str, SessionMode) {
    if let Some(plain) = ticker.strip_suffix(EXTENDED_DAYS) {
        return (plain, SessionMode::ExtendedDays);
    }
    [
        SessionMode::Extended,
        SessionMode::Hours24,
        SessionMode::Hours23,
    ]
    .into_iter()
    .find_map(|session| Some((ticker.strip_suffix(suffix(session))?, session)))
    .unwrap_or((ticker, SessionMode::Regular))
}

/// The name a provider is asked for `ticker`'s candles over `session` by. It says which days, where
/// [`encode`], which scripts read and alerts are saved by, does not.
pub fn series_name(ticker: &str, session: SessionMode) -> String {
    match session {
        SessionMode::ExtendedDays => format!("{}{EXTENDED_DAYS}", split(ticker).0),
        _ => encode(ticker, session),
    }
}

/// `ticker` showing `session`, in place of whichever it named.
pub fn encode(ticker: &str, session: SessionMode) -> String {
    format!("{}{}", split(ticker).0, suffix(session))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_round_trips_and_a_plain_ticker_is_the_regular_one() {
        for session in [
            SessionMode::Regular,
            SessionMode::Extended,
            SessionMode::Hours24,
            SessionMode::Hours23,
        ] {
            let ticker = encode("ALPACA:AAPL", session);
            assert_eq!(split(&ticker), ("ALPACA:AAPL", session), "{ticker}");
        }
        let days = series_name("IBKR:AAPL@extended", SessionMode::ExtendedDays);
        assert_eq!(split(&days), ("IBKR:AAPL", SessionMode::ExtendedDays));
        assert_eq!(encode(&days, SessionMode::ExtendedDays), "IBKR:AAPL");
        assert_eq!(
            encode("ALPACA:AAPL@extended", SessionMode::Regular),
            "ALPACA:AAPL"
        );
    }
}
