//! Whether an account is real money or IBKR's paper account. IBKR marks neither, so the person says
//! it once per account, checked against the program they signed in to. A guess is only ever a hint.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// An IBKR account number. It never prints itself: `Debug` is what logs and panics use.
#[derive(Clone, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct AccountId(String);

impl AccountId {
    pub fn new(number: &str) -> Self {
        Self(number.trim().to_owned())
    }

    /// The number itself. For keys, requests and the one place that writes it for the person
    /// (`ui::account::text`).
    pub fn number(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// IBKR's paper accounts have been seen to start with `DU`. Shown as a hint, never used as an
    /// answer.
    pub fn looks_like_paper(&self) -> bool {
        self.0.to_ascii_uppercase().starts_with("DU")
    }
}

impl fmt::Debug for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountId(hidden)")
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Standing {
    Live,
    Paper,
}

impl Standing {
    /// How the trades table writes it.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Paper => "paper",
        }
    }
}

/// What the person has said of each account. One that is not here has not been asked about yet.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Standings(BTreeMap<AccountId, Standing>);

impl Standings {
    pub fn of(&self, account: &AccountId) -> Option<Standing> {
        self.0.get(account).copied()
    }

    pub fn set(&mut self, account: AccountId, standing: Standing) {
        self.0.insert(account, standing);
    }

    pub fn known(&self) -> impl Iterator<Item = (&AccountId, Standing)> {
        self.0
            .iter()
            .map(|(account, standing)| (account, *standing))
    }

    pub fn all_known(&self, accounts: &[AccountId]) -> bool {
        accounts.iter().all(|account| self.0.contains_key(account))
    }
}
