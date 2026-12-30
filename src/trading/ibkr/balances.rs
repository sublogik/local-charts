//! IBKR's account values, put in the order the Balances page shows them. Nothing is estimated: a
//! value IBKR did not send is `None`, and the only sum made here is total minus settled cash.

use super::snapshot::Figures;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Money {
    pub amount: f64,
    pub currency: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Entry {
    NetLiquidation,
    /// Only where IBKR sends it.
    NetLiquidationUncertainty,
    EquityWithLoan,
    GrossPositionValue,
    TotalCash,
    SettledCash,
    UnsettledCash,
    MonthInterest,
    AccruedDividends,
    /// Only where IBKR sends it.
    PendingCardCharges,
}

/// One requirement or allowance, as it stands and as it will.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outlook {
    pub now: Option<Money>,
    /// From [`Balances::next_change`] on.
    pub look_ahead: Option<Money>,
    /// The whole portfolio with no discounts or intraday credits. IBKR names no figure
    /// "overnight", so the app does not either.
    pub full: Option<Money>,
    /// 0 when nothing is about to expire; `None` when IBKR has not said.
    pub after_expiry: Option<Money>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CurrencyRow {
    pub currency: String,
    pub total_cash: Option<f64>,
    pub fx_cash: Option<f64>,
    pub interest: Option<f64>,
    pub stock: Option<f64>,
    pub options: Option<f64>,
    pub futures: Option<f64>,
    pub future_options: Option<f64>,
    pub net_liquidation: Option<f64>,
    pub unrealized: Option<f64>,
    pub realized: Option<f64>,
    pub exchange_rate: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Balances {
    pub equity: Vec<(Entry, Option<Money>)>,
    pub initial_margin: Outlook,
    pub maintenance_margin: Outlook,
    pub available_funds: Outlook,
    pub excess_liquidity: Outlook,
    pub buying_power: Option<Money>,
    /// How much of the account's worth is above what it must keep, 0 to 1.
    pub cushion: Option<f64>,
    /// When the look-ahead figures take effect, in milliseconds.
    pub next_change_ms: Option<i64>,
    /// The account's own currency.
    pub base_currency: Option<String>,
    /// `BASE` first: everything in the account's own currency.
    pub currencies: Vec<CurrencyRow>,
    /// IBKR's server is resetting; its figures may be wrong for the moment.
    pub resetting: bool,
}

/// The ledger row that adds all currencies up.
pub const BASE: &str = "BASE";

/// Money whose currency IBKR writes as `BASE` is in the account's own.
fn money(figures: &Figures, key: &str, base: Option<&str>) -> Option<Money> {
    let mut found = figures
        .account
        .range((key.to_owned(), String::new())..)
        .take_while(|((name, _), _)| name == key)
        .filter_map(|((_, currency), value)| {
            Some(Money {
                amount: number(value)?,
                currency: if currency.is_empty() || currency == BASE {
                    base.unwrap_or_default().to_owned()
                } else {
                    currency.clone()
                },
            })
        });
    let first = found.next()?;
    // Some values come once in the account's own currency and once in each other.
    if Some(first.currency.as_str()) == base {
        return Some(first);
    }
    Some(
        found
            .find(|money| Some(money.currency.as_str()) == base)
            .unwrap_or(first),
    )
}

fn number(value: &str) -> Option<f64> {
    value
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && n.abs() < f64::MAX)
}

fn plain<'a>(figures: &'a Figures, key: &str) -> Option<&'a str> {
    figures
        .account
        .range((key.to_owned(), String::new())..)
        .take_while(|((name, _), _)| name == key)
        .map(|(_, value)| value.as_str())
        .next()
}

impl Balances {
    pub fn of(figures: &Figures) -> Self {
        let base = base_currency(figures);
        let get = |key: &str| money(figures, key, base.as_deref());
        let total = get("TotalCashValue");
        let settled = get("SettledCash");
        let unsettled = match (&total, &settled) {
            (Some(total), Some(settled)) if total.currency == settled.currency => Some(Money {
                amount: total.amount - settled.amount,
                currency: total.currency.clone(),
            }),
            _ => None,
        };
        // "The current month's interest" is IBKR's wording for the two parts, not for their total.
        let interest = match (get("AccruedCash-S"), get("AccruedCash-C")) {
            (Some(a), Some(b)) => Some(Money {
                amount: a.amount + b.amount,
                currency: a.currency,
            }),
            (one, other) => one.or(other),
        };
        let mut equity = vec![(Entry::NetLiquidation, get("NetLiquidation"))];
        let optional = |entry, key| get(key).map(|value| (entry, Some(value)));
        equity.extend(optional(
            Entry::NetLiquidationUncertainty,
            "NetLiquidationUncertainty",
        ));
        equity.extend([
            (Entry::EquityWithLoan, get("EquityWithLoanValue")),
            (Entry::GrossPositionValue, get("GrossPositionValue")),
            (Entry::TotalCash, total),
            (Entry::SettledCash, settled),
            (Entry::UnsettledCash, unsettled),
            (Entry::MonthInterest, interest),
            (Entry::AccruedDividends, get("AccruedDividend")),
        ]);
        equity.extend(optional(
            Entry::PendingCardCharges,
            "TotalDebitCardPendingCharges",
        ));
        let outlook = |name: &str, after: Option<&str>| Outlook {
            now: get(name),
            look_ahead: get(&format!("LookAhead{name}")),
            full: get(&format!("Full{name}")),
            after_expiry: after.and_then(get),
        };
        Self {
            equity,
            initial_margin: outlook("InitMarginReq", None),
            maintenance_margin: outlook("MaintMarginReq", Some("PostExpirationMargin")),
            available_funds: outlook("AvailableFunds", None),
            excess_liquidity: outlook("ExcessLiquidity", Some("PostExpirationExcess")),
            buying_power: get("BuyingPower"),
            cushion: plain(figures, "Cushion").and_then(number),
            next_change_ms: plain(figures, "LookAheadNextChange")
                .and_then(number)
                .filter(|seconds| *seconds > 0.0)
                .map(|seconds| (seconds * 1_000.0) as i64),
            currencies: currency_rows(figures),
            resetting: plain(figures, "AccountReady") == Some("false"),
            base_currency: base,
        }
    }

    pub fn entry(&self, wanted: Entry) -> Option<&Money> {
        self.equity
            .iter()
            .find(|(entry, _)| *entry == wanted)
            .and_then(|(_, money)| money.as_ref())
    }
}

/// The account's own currency and what one unit of each other is worth in it, as IBKR last said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rates {
    pub base: Option<String>,
    rates: BTreeMap<String, f64>,
}

impl Rates {
    pub fn of(figures: &Figures) -> Self {
        Self {
            base: base_currency(figures),
            rates: figures
                .ledger
                .iter()
                .filter(|((key, currency), _)| key == "ExchangeRate" && currency != BASE)
                .filter_map(|((_, currency), value)| {
                    Some((currency.clone(), number(value).filter(|rate| *rate > 0.0)?))
                })
                .collect(),
        }
    }

    pub fn rate(&self, currency: &str) -> Option<f64> {
        if self.base.as_deref() == Some(currency) {
            return Some(1.0);
        }
        self.rates.get(currency).copied()
    }
}

/// The currency IBKR keeps the account in: the one its net worth is given in, else the ledger's
/// currency whose rate is 1.
fn base_currency(figures: &Figures) -> Option<String> {
    let named = |rows: &BTreeMap<(String, String), String>, key: &str| {
        rows.range((key.to_owned(), String::new())..)
            .take_while(|((name, _), _)| name == key)
            .map(|((_, currency), _)| currency)
            .find(|currency| !currency.is_empty() && *currency != BASE)
            .cloned()
    };
    named(&figures.account, "NetLiquidation").or_else(|| {
        figures
            .ledger
            .iter()
            .find(|((key, currency), value)| {
                key == "ExchangeRate" && currency != BASE && number(value) == Some(1.0)
            })
            .map(|((_, currency), _)| currency.clone())
    })
}

fn currency_rows(figures: &Figures) -> Vec<CurrencyRow> {
    let mut rows: BTreeMap<&str, CurrencyRow> = BTreeMap::new();
    for ((key, currency), value) in &figures.ledger {
        if currency.is_empty() {
            continue;
        }
        let row = rows.entry(currency).or_insert_with(|| CurrencyRow {
            currency: currency.clone(),
            ..CurrencyRow::default()
        });
        let place = match key.as_str() {
            "TotalCashBalance" => &mut row.total_cash,
            "FxCashBalance" => &mut row.fx_cash,
            "AccruedCash" => &mut row.interest,
            "StockMarketValue" => &mut row.stock,
            "OptionMarketValue" => &mut row.options,
            "FuturesPNL" => &mut row.futures,
            "FutureOptionValue" => &mut row.future_options,
            "NetLiquidationByCurrency" => &mut row.net_liquidation,
            "UnrealizedPnL" => &mut row.unrealized,
            "RealizedPnL" => &mut row.realized,
            "ExchangeRate" => &mut row.exchange_rate,
            // The same cash under an older name, for a program that sends no total.
            "CashBalance" if row.total_cash.is_none() => &mut row.total_cash,
            _ => continue,
        };
        *place = number(value);
    }
    let mut rows: Vec<CurrencyRow> = rows.into_values().collect();
    rows.sort_by_key(|row| (row.currency != BASE, row.currency.clone()));
    rows
}
