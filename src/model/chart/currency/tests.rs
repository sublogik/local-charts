use super::*;
use crate::model::ChartAppearance;
use crate::model::chart::template::ApplyScope;

#[test]
fn only_an_exact_supported_price_unit_can_request_rates() {
    let eur = DisplayCurrency(Some(Fiat::Eur));
    assert_eq!(
        eur.request(DataSource::Ibkr, "NVDA"),
        Some((Fiat::Usd, Fiat::Eur))
    );
    assert_eq!(
        eur.request(DataSource::Yahoo, "7203.T"),
        Some((Fiat::Jpy, Fiat::Eur))
    );
    assert_eq!(native(DataSource::Yahoo, "BTC-EUR"), Some(Fiat::Eur));
    assert_eq!(
        native(DataSource::Ibkr, "CLH7@NYMEX.USD.FUT.123"),
        Some(Fiat::Usd)
    );
    for (source, symbol) in [
        (DataSource::Yahoo, "VOD.L"),
        (DataSource::Yahoo, "000660.KS"),
        (DataSource::Yahoo, "UNKNOWN.XX"),
        (DataSource::Yahoo, "VUSA.AS"),
        (DataSource::Yahoo, "^UNKNOWN"),
        (DataSource::Yahoo, "UNKNOWN=X"),
        (DataSource::Yahoo, "ES=F"),
        (DataSource::Yahoo, "ZT=F"),
        (DataSource::Ibkr, "000660@KSE.KRW.123"),
        (DataSource::Ibkr, "MES@CME.USD.CONTFUT.123"),
        (DataSource::Ibkr, "ZCH7@CBOT.USD.FUT.123"),
        (DataSource::Ibkr, "CLH7@CME.USD.FUT.123"),
        (DataSource::Binance, "BTCUSDT"),
        (DataSource::Hyperliquid, "@175"),
        (DataSource::DxFeed, "/ES:XCME"),
        (DataSource::Formula, "AAPL/MSFT"),
    ] {
        assert!(eur.request(source, symbol).is_none(), "{source:?} {symbol}");
    }
    assert!(
        DisplayCurrency::default()
            .request(DataSource::Ibkr, "NVDA")
            .is_none()
    );
}

#[test]
fn rates_reject_stale_mismatched_and_invalid_fixings() {
    let today = 20_000 * DAY_MS;
    let rates = Rates::new(
        today,
        [
            (Fiat::Eur, 0.8, today),
            (Fiat::Gbp, 0.6, today - DAY_MS),
            (Fiat::Chf, 0.7, today - 6 * DAY_MS),
            (Fiat::Cad, f64::NAN, today),
            (Fiat::Jpy, 150., today + DAY_MS),
            (Fiat::Vnd, -1., today),
        ]
        .into_iter(),
    );
    assert_eq!(
        rates
            .conversion(Fiat::Eur, Fiat::Usd, today)
            .unwrap()
            .factor,
        1.25
    );
    assert!(rates.conversion(Fiat::Gbp, Fiat::Eur, today).is_none());
    assert!(rates.conversion(Fiat::Eur, Fiat::Usd, today - 1).is_none());
    assert!(
        rates
            .conversion(Fiat::Usd, Fiat::Eur, today + DAY_MS)
            .is_none()
    );
    for invalid in [Fiat::Chf, Fiat::Cad, Fiat::Jpy, Fiat::Vnd, Fiat::Btc] {
        assert!(rates.conversion(Fiat::Usd, invalid, today).is_none());
    }
}

#[test]
fn chart_currency_round_trips_and_templates_leave_it_alone() {
    let legacy = serde_json::from_str::<ChartAppearance>("{}").unwrap();
    assert!(legacy.display_currency.is_native());
    assert!(
        !serde_json::to_string(&legacy)
            .unwrap()
            .contains("display_currency")
    );
    let selected = ChartAppearance {
        display_currency: DisplayCurrency(Some(Fiat::Cad)),
        ..legacy
    };
    let decoded: ChartAppearance =
        serde_json::from_str(&serde_json::to_string(&selected).unwrap()).unwrap();
    assert_eq!(decoded.display_currency, selected.display_currency);
    for scope in [ApplyScope::ColorsAndCanvas, ApplyScope::AppearanceAndCanvas] {
        assert_eq!(
            scope.merge(&selected, &legacy).display_currency,
            selected.display_currency
        );
    }
}
