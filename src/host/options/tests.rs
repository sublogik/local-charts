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
            close: None,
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
            close: None,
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
                close: None,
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
                close: None,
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
            close: None,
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

#[test]
fn adjacent_expiry_prefetch_loads_neighbors_including_tail_and_respects_pause() {
    const BASE_DAY: i64 = 20_800;
    const EXPIRIES: [i64; 5] = [
        BASE_DAY + 7,
        BASE_DAY + 14,
        BASE_DAY + 21,
        BASE_DAY + 28,
        BASE_DAY + 35,
    ];
    let now_ms = BASE_DAY * 86_400_000 + 54_000_000;
    fn fetch_5(
        _source: DataSource,
        underlying: &str,
        expiry: Option<i64>,
    ) -> Result<VenueChain, ProviderError> {
        let day = expiry.unwrap_or(EXPIRIES[0]);
        Ok(VenueChain {
            underlying: underlying.into(),
            underlying_price: Some(200.0),
            expiries: EXPIRIES.to_vec(),
            expiry: Some(day),
            calls: vec![OptionQuote {
                symbol: format!("{underlying}261218C00200000"),
                strike: 200.0,
                last: None,
                close: Some(4.20),
                bid: None,
                ask: None,
                volume: Some(100),
                open_interest: Some(500),
                implied_volatility: None,
                in_the_money: false,
            }],
            puts: vec![],
        })
    }

    let ctx = egui::Context::default();
    let mut host = OptionChainHost::with_fetch(fetch_5);
    host.set_prefetch_enabled(true);
    host.set_underlying_input("NVDA");

    // Front expiry loads, then adjacent neighbors [1] and [2] prefetch automatically.
    work_queue::wait_until("front + 2 adjacent prefetches load", || {
        host.poll(&ctx, None, None, now_ms);
        host.snapshot().chains.len() >= 3
    });
    let loaded: Vec<i64> = host.snapshot().chains.iter().map(|c| c.expiry.day).collect();
    assert_eq!(loaded, vec![EXPIRIES[0], EXPIRIES[1], EXPIRIES[2]]);

    // Close-only quote mapped to Column::Close triggers closed-market fallback cleanly.
    let exp0 = host.snapshot().expiries[0].clone();
    assert!(host.snapshot().analytics(&exp0).closed_market_last_only);
    let c0 = host.snapshot().chains[0].rows[0].call.as_ref().unwrap();
    assert_eq!(
        c0.id,
        adapter::stable_contract_id("NVDA", EXPIRIES[0], 200_000, Right::Call)
    );
    assert_eq!(
        host.snapshot().quote(c0).unwrap().data[Column::Close].map(|f| f.value),
        Some(4.20)
    );

    // Selecting near-tail expiry `EXPIRIES[3]` (len - 2) prefetches tail `EXPIRIES[4]` AND
    // backwards neighbor `EXPIRIES[2]` (already cached), then selecting `EXPIRIES[4]` stays cached.
    host.request_expiry(EXPIRIES[3]);
    work_queue::wait_until("tail neighbor prefetch loads", || {
        host.poll(&ctx, None, None, now_ms);
        host.snapshot().chains.iter().any(|c| c.expiry.day == EXPIRIES[3])
            && host.snapshot().chains.iter().any(|c| c.expiry.day == EXPIRIES[4])
    });

    // Pausing stops any further background fetches and marks quotes inactive.
    host.set_paused(true);
    host.request_expiry(BASE_DAY + 42);
    host.poll(&ctx, None, None, now_ms);
    assert!(host.snapshot().quotes.values().all(|q| !q.active));
    assert!(!host.snapshot().chains.iter().any(|c| c.expiry.day == BASE_DAY + 42));
}

#[test]
fn lru_eviction_never_evicts_active_expiry_and_refresh_bumps_revision() {
    const BASE_DAY: i64 = 20_800;
    const MANY: [i64; 14] = [
        BASE_DAY + 7,
        BASE_DAY + 14,
        BASE_DAY + 21,
        BASE_DAY + 28,
        BASE_DAY + 35,
        BASE_DAY + 42,
        BASE_DAY + 49,
        BASE_DAY + 56,
        BASE_DAY + 63,
        BASE_DAY + 70,
        BASE_DAY + 77,
        BASE_DAY + 84,
        BASE_DAY + 91,
        BASE_DAY + 98,
    ];
    let now_ms = BASE_DAY * 86_400_000 + 54_000_000;
    fn fetch_many(
        _source: DataSource,
        underlying: &str,
        expiry: Option<i64>,
    ) -> Result<VenueChain, ProviderError> {
        let day = expiry.unwrap_or(MANY[0]);
        Ok(VenueChain {
            underlying: underlying.into(),
            underlying_price: Some(200.0),
            expiries: MANY.to_vec(),
            expiry: Some(day),
            calls: vec![OptionQuote {
                symbol: format!("{underlying}261218C00200000"),
                strike: 200.0,
                last: Some(3.50),
                close: None,
                bid: Some(3.45),
                ask: Some(3.55),
                volume: Some(10),
                open_interest: Some(100),
                implied_volatility: Some(0.30),
                in_the_money: false,
            }],
            puts: vec![],
        })
    }

    let ctx = egui::Context::default();
    let mut host = OptionChainHost::with_fetch(fetch_many);
    host.set_underlying_input("NVDA");
    // Fill all 12 LRU slots (skipping MANY[1] so clicking MANY[0] later triggers prefetch of MANY[1]).
    let initial = [
        MANY[0], MANY[2], MANY[3], MANY[4], MANY[5], MANY[6], MANY[7], MANY[8], MANY[9], MANY[10],
        MANY[11], MANY[12],
    ];
    for &day in &initial {
        host.request_expiry(day);
        work_queue::wait_until("expiry loads", || {
            host.poll(&ctx, None, None, now_ms);
            host.snapshot().chains.iter().any(|c| c.expiry.day == day)
        });
    }
    assert_eq!(host.snapshot().chains.len(), 12);

    // Enable prefetch and click the oldest cached expiry MANY[0]: it must be touched to MRU and
    // never evicted when adjacent MANY[1] prefetches into the full 12-entry cache.
    host.set_prefetch_enabled(true);
    host.request_expiry(MANY[0]);
    work_queue::wait_until("adjacent MANY[1] prefetches without evicting active MANY[0]", || {
        host.poll(&ctx, None, None, now_ms);
        host.snapshot().chains.iter().any(|c| c.expiry.day == MANY[1])
    });
    assert!(
        host.snapshot().chains.iter().any(|c| c.expiry.day == MANY[0]),
        "active expiry MANY[0] must never be evicted by prefetch"
    );

    // refresh() must bump snapshot revision immediately so UI header metrics invalidate.
    let rev_before = host.snapshot().revision;
    host.set_prefetch_enabled(false);
    host.refresh();
    host.poll(&ctx, None, None, now_ms);
    assert!(host.snapshot().revision > rev_before);
}
