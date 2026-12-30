use crate::trading::ibkr::balances::{Balances, Entry};
use crate::trading::ibkr::snapshot::Figures;

fn figures(account: &[(&str, &str, &str)], ledger: &[(&str, &str, &str)]) -> Figures {
    let rows = |rows: &[(&str, &str, &str)]| {
        rows.iter()
            .map(|(key, currency, value)| {
                (((*key).into(), (*currency).into()), (*value).to_owned())
            })
            .collect()
    };
    Figures {
        account: rows(account),
        ledger: rows(ledger),
        ..Figures::default()
    }
}

#[test]
fn the_page_shows_what_ibkr_sent_and_nothing_else() {
    let balances = Balances::of(&figures(
        &[
            ("NetLiquidation", "CAD", "1000.50"),
            ("TotalCashValue", "CAD", "300"),
            ("SettledCash", "CAD", "250"),
            ("AccruedCash-S", "CAD", "-3"),
            ("AccruedCash-C", "CAD", "1"),
            ("InitMarginReq", "CAD", "40"),
            ("LookAheadInitMarginReq", "CAD", "45"),
            ("FullInitMarginReq", "CAD", "50"),
            ("MaintMarginReq", "CAD", "30"),
            ("PostExpirationMargin", "CAD", "0.00"),
            ("LookAheadNextChange", "", "1767100000"),
            ("Cushion", "", "0.93"),
            ("AccountReady", "", "false"),
        ],
        &[
            ("TotalCashBalance", "BASE", "300"),
            ("TotalCashBalance", "USD", "200"),
            ("AccruedCash", "USD", "0.5"),
            ("ExchangeRate", "USD", "1.38"),
        ],
    ));
    let amount = |entry| balances.entry(entry).map(|money| money.amount);
    assert_eq!(balances.base_currency.as_deref(), Some("CAD"));
    assert_eq!(amount(Entry::UnsettledCash), Some(50.0));
    assert_eq!(amount(Entry::MonthInterest), Some(-2.0));
    assert_eq!(amount(Entry::EquityWithLoan), None, "not sent is not zero");
    assert!(
        !balances.equity.iter().any(|(entry, _)| matches!(
            entry,
            Entry::PendingCardCharges | Entry::NetLiquidationUncertainty
        )),
        "rows IBKR may not know are left out until it sends them"
    );
    assert_eq!(
        balances.initial_margin.look_ahead.as_ref().unwrap().amount,
        45.0
    );
    assert_eq!(
        balances
            .maintenance_margin
            .after_expiry
            .as_ref()
            .map(|m| m.amount),
        Some(0.0)
    );
    assert_eq!(balances.next_change_ms, Some(1_767_100_000_000));
    assert!(balances.resetting);
    let rows: Vec<&str> = balances
        .currencies
        .iter()
        .map(|r| r.currency.as_str())
        .collect();
    assert_eq!(rows, ["BASE", "USD"]);
    assert_eq!(balances.currencies[1].exchange_rate, Some(1.38));
    assert_eq!(balances.currencies[1].realized, None);
}
