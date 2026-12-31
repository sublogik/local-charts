use super::*;
use crate::model::panel::options::{Column, PanelMode, Right};
use crate::service::work_queue;
use local_charts_market::error::{ErrorKind, ProviderError};
use local_charts_market::venue::options::{OptionChain as VenueChain, OptionQuote};
use std::sync::atomic::{AtomicUsize, Ordering};

static FETCH_CALLS: AtomicUsize = AtomicUsize::new(0);

fn sample_venue_chain(
    _source: DataSource,
    underlying: &str,
    expiry: Option<i64>,
) -> Result<VenueChain, ProviderError> {
    FETCH_CALLS.fetch_add(1, Ordering::SeqCst);
    let base_day = 20_800;
    let expiries = vec![base_day + 16, base_day + 23, base_day + 51];
    let day = expiry.unwrap_or(expiries[0]);
    let spot = 212.36;
    let mut calls = Vec::new();
    let mut puts = Vec::new();
    for step in -5i32..=5 {
        let strike = 210.0 + step as f64 * 2.5;
        let moneyness = (spot - strike).max(0.0);
        let put_moneyness = (strike - spot).max(0.0);
        let call_mid = moneyness + 3.2 - (step.abs() as f64 * 0.25).min(2.5);
        let put_mid = put_moneyness + 3.0 - (step.abs() as f64 * 0.25).min(2.3);
        let sym_c = format!(
            "{underlying}261218C{:08}",
            (strike * 1000.0).round() as u64
        );
        let sym_p = format!(
            "{underlying}261218P{:08}",
            (strike * 1000.0).round() as u64
        );
        calls.push(OptionQuote {
            symbol: sym_c,
            strike,
            last: Some(call_mid + 0.02),
            bid: Some((call_mid - 0.05).max(0.05)),
            ask: Some(call_mid + 0.05),
            volume: Some((1200 + (5 - step.abs()) * 400) as u64),
            open_interest: Some((4500 + (5 - step.abs()) * 1500) as u64),
            implied_volatility: Some(0.284 + step.abs() as f64 * 0.006),
            in_the_money: strike < spot,
        });
        puts.push(OptionQuote {
            symbol: sym_p,
            strike,
            last: Some(put_mid + 0.02),
            bid: Some((put_mid - 0.05).max(0.05)),
            ask: Some(put_mid + 0.05),
            volume: Some((950 + (5 - step.abs()) * 350) as u64),
            open_interest: Some((5200 + (5 - step.abs()) * 1200) as u64),
            implied_volatility: Some(0.292 + step.abs() as f64 * 0.008),
            in_the_money: strike > spot,
        });
    }
    Ok(VenueChain {
        underlying: underlying.to_uppercase(),
        underlying_price: Some(spot),
        expiries,
        expiry: Some(day),
        calls,
        puts,
    })
}

fn failing_fetch(
    source: DataSource,
    _underlying: &str,
    _expiry: Option<i64>,
) -> Result<VenueChain, ProviderError> {
    Err(ProviderError::new(source, ErrorKind::UnknownSymbol))
}

#[test]
fn target_resolution_classifies_optionable_stocks_and_non_optionable_crypto() {
    // US stocks on Yahoo, Alpaca, IBKR, and Tiingo resolve to optionable chains.
    let nvda_yahoo = InstrumentId::new(DataSource::Yahoo, "NVDA");
    assert_eq!(
        resolve_option_target(&nvda_yahoo, None),
        TargetResolution::Optionable {
            source: DataSource::Yahoo,
            underlying: "NVDA".into(),
            preferred_expiry: None,
        }
    );
    let aapl_tiingo = InstrumentId::new(DataSource::Tiingo, "AAPL");
    assert_eq!(
        resolve_option_target(&aapl_tiingo, None),
        TargetResolution::Optionable {
            source: DataSource::Yahoo,
            underlying: "AAPL".into(),
            preferred_expiry: None,
        }
    );
    // OCC option symbol unwraps its root & expiry day.
    let occ = InstrumentId::new(DataSource::Yahoo, "AAPL261218C00200000");
    match resolve_option_target(&occ, None) {
        TargetResolution::Optionable {
            underlying,
            preferred_expiry,
            ..
        } => {
            assert_eq!(underlying, "AAPL");
            assert!(preferred_expiry.is_some());
        }
        other => panic!("expected optionable OCC unwrap, got {other:?}"),
    }
    // Spot crypto is honestly classified as unsupported.
    let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    assert!(matches!(
        resolve_option_target(&btc, None),
        TargetResolution::Unsupported { .. }
    ));
}

#[test]
fn host_fetches_asynchronously_caches_expiries_and_respects_pause_and_sleep() {
    let ctx = egui::Context::default();
    let now_ms = 20_800 * 86_400_000 + 36_000_000;
    let before_calls = FETCH_CALLS.load(Ordering::SeqCst);
    let mut host = OptionChainHost::with_fetch(sample_venue_chain);
    host.set_underlying_input("NVDA");
    host.poll(&ctx, None, None, now_ms);
    assert!(host.is_in_flight());

    work_queue::wait_until("first option chain", || {
        host.poll(&ctx, None, None, now_ms);
        !host.snapshot().chains.is_empty()
    });
    let snap = host.snapshot();
    assert_eq!(snap.mode, PanelMode::Analysis);
    assert_eq!(snap.underlying.symbol.as_ref(), "NVDA");
    assert_eq!(snap.expiries.len(), 3);
    assert_eq!(snap.chains.len(), 1);
    assert_eq!(snap.chains[0].rows.len(), 11);
    assert!(snap.spot_price().is_some());
    assert!(snap.atm_iv(&snap.expiries[0]).is_some());
    assert!(snap.expected_move(&snap.expiries[0]).is_some());
    assert!(snap.max_pain(&snap.expiries[0]).is_some());

    // Pause immediately blocks new fetches even when requesting an uncached expiry.
    let calls_after_first = FETCH_CALLS.load(Ordering::SeqCst);
    assert!(calls_after_first > before_calls);
    let second_expiry = snap.expiries[1].day;
    host.set_paused(true);
    host.request_expiry(second_expiry);
    host.poll(&ctx, None, None, now_ms);
    assert!(!host.is_in_flight());
    assert_eq!(host.snapshot().lines.open, 0);

    // Resuming fetches the second expiry and keeps both cached.
    host.set_paused(false);
    host.poll(&ctx, None, None, now_ms);
    assert!(host.is_in_flight());
    work_queue::wait_until("second expiry chain", || {
        host.poll(&ctx, None, None, now_ms);
        host.snapshot().chains.len() == 2
    });
    assert_eq!(host.snapshot().chains.len(), 2);

    // Calendar back-month fetches even when the requested front expiry is already cached.
    let third_expiry = host.snapshot().expiries[2].day;
    host.poll(&ctx, None, Some(third_expiry), now_ms);
    assert!(
        host.is_in_flight(),
        "calendar back-month must start fetching when front expiry is cached"
    );
    work_queue::wait_until("calendar back-month chain", || {
        host.poll(&ctx, None, Some(third_expiry), now_ms);
        host.snapshot().chains.len() == 3
    });
    assert_eq!(host.snapshot().chains.len(), 3);

    // Sleeping cancels demand and refuses to start fetches for hidden tabs.
    host.sleep();
    host.request_expiry(third_expiry + 7);
    host.poll(&ctx, None, None, now_ms);
    assert!(!host.is_in_flight());
}

#[test]
fn host_follows_linked_market_and_handles_non_optionable_honestly() {
    let ctx = egui::Context::default();
    let now_ms = 20_800 * 86_400_000 + 36_000_000;
    let mut host = OptionChainHost::with_fetch(failing_fetch);

    // Linking to spot crypto yields honest unsupported message and zero fetches.
    let btc = InstrumentId::new(DataSource::Binance, "BTCUSDT");
    host.sync_linked(Some(&btc));
    host.poll(&ctx, None, None, now_ms);
    assert!(!host.is_in_flight());
    assert!(host.snapshot().unsupported_reason.is_some());

    // Switching linked chart to AAPL clears unsupported and starts fetch.
    let aapl = InstrumentId::new(DataSource::Yahoo, "AAPL");
    host.sync_linked(Some(&aapl));
    assert!(host.snapshot().unsupported_reason.is_none());
    assert_eq!(host.underlying(), "AAPL");
}

#[test]
fn adapter_sanitizes_ibkr_sentinels_and_computes_bs_greeks_and_time_value() {
    let day = 20_800 + 30;
    let now_ms = 20_800 * 86_400_000 + 36_000_000;
    let vc = VenueChain {
        underlying: "AAPL".into(),
        underlying_price: Some(200.0),
        expiries: vec![day],
        expiry: Some(day),
        calls: vec![
            OptionQuote {
                symbol: "AAPL261218C00200000".into(),
                strike: 200.0,
                last: Some(6.5),
                bid: Some(6.4),
                ask: Some(6.6),
                volume: Some(1000),
                open_interest: Some(5000),
                implied_volatility: Some(0.28),
                in_the_money: false,
            },
            // Sentinel negative values must become None, never raw -1 / -2.
            OptionQuote {
                symbol: "AAPL261218C00210000".into(),
                strike: 210.0,
                last: Some(-1.0),
                bid: Some(-1.0),
                ask: Some(-2.0),
                volume: None,
                open_interest: None,
                implied_volatility: Some(-1.0),
                in_the_money: false,
            },
        ],
        puts: vec![OptionQuote {
            symbol: "AAPL261218P00200000".into(),
            strike: 200.0,
            last: Some(5.8),
            bid: Some(5.7),
            ask: Some(5.9),
            volume: Some(800),
            open_interest: Some(4000),
            implied_volatility: Some(0.29),
            in_the_money: false,
        }],
    };
    let mut cached = HashMap::new();
    cached.insert(day, (now_ms, vc));
    let snap = adapter::build_snapshot(adapter::SnapshotInput {
        source: DataSource::Ibkr,
        underlying: "AAPL",
        today: 20_800,
        now_ms,
        revision: 1,
        generation: 1,
        spot_override: None,
        change_pct_override: None,
        expiries: &[day],
        cached_chains: &cached,
        loading: false,
        paused: false,
        error: None,
        unsupported_reason: None,
    });
    let chain = &snap.chains[0];
    assert_eq!(chain.rows.len(), 2);
    let atm_call = chain.rows[0].contract(Right::Call).unwrap();
    let figs = snap.quote(atm_call).unwrap().figures(snap.spot_price());
    assert!(figs[Column::Delta].unwrap().value > 0.4 && figs[Column::Delta].unwrap().value < 0.7);
    assert!(figs[Column::Gamma].unwrap().value > 0.0);
    assert!(figs[Column::Theta].unwrap().value < 0.0);
    assert!(figs[Column::TimeValue].unwrap().value > 6.0);
    assert!((figs[Column::Spread].unwrap().value - 0.2).abs() < 1e-6);
    assert!((figs[Column::VolOi].unwrap().value - 0.2).abs() < 1e-6);
    assert!(figs[Column::Pop].unwrap().value > 0.3 && figs[Column::Pop].unwrap().value < 0.6);

    let sentinel_call = chain.rows[1].contract(Right::Call).unwrap();
    let sfigs = snap.quote(sentinel_call).unwrap().figures(snap.spot_price());
    assert_eq!(sfigs[Column::Bid], None);
    assert_eq!(sfigs[Column::Ask], None);
    assert_eq!(sfigs[Column::Last], None);
    assert_eq!(sfigs[Column::Iv], None);
}
