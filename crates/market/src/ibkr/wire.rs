//! What the program says in codes, and how it names a share.

use crate::error::{ErrorKind, ProviderError};
use crate::ports::gateway::{Error, is_history_pacing};
use local_charts_market_core::DataSource;

/// The program's error code for a security it has no definition of.
const NO_SECURITY_DEFINITION: i32 = 200;
/// The program's errors about market data that the account is not subscribed to: no subscription
/// (354), one that is needed in addition (10089, 10090), and delayed data not asked for (10167,
/// 10168).
const NOT_SUBSCRIBED: [i32; 5] = [354, 10089, 10090, 10167, 10168];
/// A request of historical data that the market data farm refused or had nothing for (162), whose
/// reason is in the words of the message.
const HISTORICAL_DATA: i32 = 162;

/// The program has no market data because another session of the same user has it (10197). A history
/// request says so in the words of a 162.
const COMPETING_SESSION: i32 = 10197;

/// Whether `error` says that another session has the account's market data. The program says the same
/// in a long internet outage, so this is a reason to look, not a certainty.
pub fn names_another_session(error: &ProviderError) -> bool {
    let ErrorKind::Refused(Some(message)) = &error.kind else {
        return false;
    };
    let lower = message.to_lowercase();
    ["competing", "different ip address", "another session"]
        .iter()
        .any(|words| lower.contains(words))
}

pub(super) use crate::ports::gateway::ticker;

/// What a person typed in a search, as the app spells a class share: `BRK-B` and `BRK/B`, the
/// spellings of other sites, are `BRK.B`. A leading `/` (futures prefix such as `/MES`) is kept
/// so the gateway knows to prioritize futures.
pub(super) fn typed(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix('/') {
        return format!("/{}", rest.trim());
    }
    if trimmed.ends_with('!') || trimmed.contains(':') {
        return trimmed.to_owned();
    }
    trimmed.replace(['-', '/'], ".")
}

/// The id of a share TWS writes as `ticker`: the app's one spelling of the market.
pub(super) fn id(ticker: &str) -> String {
    DataSource::Ibkr.display_symbol(ticker)
}

/// What the failure `error` of the program is, to the app.
pub fn provider_error(error: Error) -> ProviderError {
    let kind = match error {
        Error::NotRunning(_) => ErrorKind::NotListening,
        Error::Disconnected => ErrorKind::SignedOut,
        Error::TimedOut | Error::ConnectionLost => ErrorKind::Interrupted,
        Error::Malformed(detail) => ErrorKind::Malformed(detail),
        Error::Refused { code, message } => refusal(code, message),
        Error::Desktop(fault) => ErrorKind::IbkrDesktop(fault),
    };
    ProviderError::new(DataSource::Ibkr, kind)
}

fn refusal(code: i32, message: String) -> ErrorKind {
    let lower = message.to_lowercase();
    if code == COMPETING_SESSION {
        // Whatever the program's words, [`names_another_session`] knows these.
        ErrorKind::Refused(Some(format!("competing session: {message}")))
    } else if code == NO_SECURITY_DEFINITION {
        ErrorKind::UnknownSymbol
    } else if NOT_SUBSCRIBED.contains(&code) {
        ErrorKind::NotInPlan
    } else if matches!(code, 100 | 101) || is_history_pacing(code, &message) {
        ErrorKind::RateLimited
    } else if code == HISTORICAL_DATA && lower.contains("permission") {
        ErrorKind::NotInPlan
    } else if code == HISTORICAL_DATA && lower.contains("no data") {
        ErrorKind::NoData
    } else {
        ErrorKind::Refused(Some(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_session_is_told_apart_from_the_other_refusals() {
        let refused = |code, message: &str| {
            provider_error(Error::Refused {
                code,
                message: message.to_owned(),
            })
        };
        for (code, message) in [
            (10197, "No market data during competing live session"),
            (10197, "words that changed"),
            (
                162,
                "Historical Market Data Service error message:Trading TWS session is connected from a different IP address",
            ),
        ] {
            assert!(names_another_session(&refused(code, message)), "{message}");
        }
        for (code, message) in [
            (162, "Historical data request pacing violation"),
            (162, "HMDS query returned no data"),
            (200, "No security definition has been found"),
            (354, "Requested market data is not subscribed"),
            (321, "Error validating request"),
        ] {
            assert!(!names_another_session(&refused(code, message)), "{message}");
        }
    }
}
