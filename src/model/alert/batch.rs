//! The actions permitted on a selection of price and script alerts.
//! Enabling a paused rule never re-arms a spent one-time rule or skips review.

use super::pine::PineAlertState;
use super::{AlertState, PriceAlert};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionChange {
    Pause,
    Resume,
    Delete,
}

impl SelectionChange {
    pub fn price(self, state: AlertState) -> bool {
        match self {
            Self::Pause => state == AlertState::Active,
            Self::Resume => state == AlertState::Paused,
            Self::Delete => true,
        }
    }

    pub fn script(
        self,
        state: PineAlertState,
        revision: Option<u64>,
        expires: Option<i64>,
        now: i64,
    ) -> bool {
        match self {
            Self::Pause => revision.is_some() && state == PineAlertState::Active,
            Self::Resume => {
                revision.is_some()
                    && state == PineAlertState::Paused
                    && expires.is_none_or(|at| at > now)
            }
            Self::Delete => true,
        }
    }
}

/// Capture what was selected at the time of the action. In particular, a dialog
/// must never accept a newer revision just because it is still at the same row.
#[derive(Clone, Debug, PartialEq)]
pub enum SelectedRule {
    Price(Box<PriceAlert>),
    Script {
        id: u64,
        revision: Option<u64>,
        state: PineAlertState,
        name: String,
    },
}

impl SelectedRule {
    pub fn label(&self) -> &str {
        match self {
            Self::Price(alert) => &alert.asset.symbol,
            Self::Script { name, .. } => name,
        }
    }
}
