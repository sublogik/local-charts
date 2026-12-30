use super::*;
use crate::model::panel::options::tests::{NOW, sample};
use ibapi::contracts::{
    ContractDetails, OptionChain, OptionComputation, OptionRight, tick_types::TickType,
};
use ibapi::market_data::{
    MarketDataType,
    realtime::{TickPrice, TickPriceSize, TickSize},
};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

mod scheduling;
mod stream;

fn recorded(u: &Underlying) -> OptionChain {
    OptionChain {
        underlying_contract_id: u.id,
        exchange: "SMART".into(),
        trading_class: "TEST".into(),
        multiplier: "100".into(),
        expirations: ["20260102", "20270115", "20270115", "202702"]
            .map(|t| t.parse().unwrap())
            .into(),
        strikes: vec![20., 100., 110.],
    }
}

fn details(e: &Expiry, id: i32, strike: f64, right: OptionRight) -> ContractDetails {
    let mut c = contracts::details_request(e).unwrap();
    c.contract_id = id;
    c.local_symbol = format!("TEST-{id}");
    c.strike = Some(strike);
    c.right = Some(right);
    ContractDetails {
        contract: c,
        underlying_contract_id: e.series.underlying.id,
        price_magnifier: 1,
        ..Default::default()
    }
}

#[derive(Default)]
struct Recorded {
    active: Arc<AtomicUsize>,
    peak: AtomicUsize,
    opened: AtomicUsize,
    refused: bool,
    denied: Option<i32>,
    unavailable: Option<i32>,
    limit: Option<usize>,
    shrink: Option<(usize, usize)>,
    denied_venue: Option<&'static str>,
    gap: bool,
    connection: AtomicUsize,
    reset_on: Option<i32>,
    retire_first_on: Option<i32>,
    pace_refused_on: Option<i32>,
    competing_on: Option<i32>,
    quiet: bool,
    retired: std::cell::Cell<bool>,
    model_spot: Option<f64>,
}

struct Lease(Arc<AtomicUsize>, i32);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Relaxed);
    }
}

impl Source for Recorded {
    type Stream = Lease;
    fn connection(&self) -> u64 {
        self.connection.load(Relaxed) as u64
    }
    fn current(&self, lease: &Lease) -> bool {
        !(lease.1 == 1 && self.retired.get())
    }
    fn catalog(&self, u: &Arc<Underlying>, today: i64) -> Result<Catalog, Error> {
        let chain = recorded(u);
        let mut other = chain.clone();
        other.underlying_contract_id += 1;
        let mut directed = chain.clone();
        directed.exchange = "CBOE".into();
        other.exchange = "OTHER".into();
        Ok(contracts::catalog(u, today, vec![directed, other, chain]))
    }
    fn contracts(&self, e: &Expiry) -> Result<Chain, Error> {
        let a = details(e, 2, 100., OptionRight::Put);
        let b = details(e, 1, 100., OptionRight::Call);
        let c = details(e, 3, 110., OptionRight::Call);
        contracts::chain(e, vec![c, b.clone(), a, b], NOW)
    }
    fn limit(&self, _: usize) -> usize {
        if let Some((after, limit)) = self.shrink
            && self.opened.load(Relaxed) >= after
        {
            return limit;
        }
        self.limit.unwrap_or(2)
    }
    fn open(&self, contract: &Arc<Contract>) -> Result<Lease, Error> {
        if self.unavailable == Some(contract.id) {
            return Err(Error::Refused {
                code: 200,
                message: "not listed".into(),
            });
        }
        if self.refused {
            return Err(Error::Refused {
                code: 101,
                message: "limit".into(),
            });
        }
        self.opened.fetch_add(1, Relaxed);
        self.peak
            .fetch_max(self.active.fetch_add(1, Relaxed) + 1, Relaxed);
        Ok(Lease(self.active.clone(), contract.id))
    }
    fn read(&self, _: &mut Lease, q: &mut Quote, at: i64) -> Result<(), Error> {
        if self.denied == Some(q.contract.id)
            || self.denied_venue == Some(q.contract.expiry.series.exchange.as_ref())
        {
            return Err(Error::Refused {
                code: 10089,
                message: "not subscribed".into(),
            });
        }
        if Some(q.contract.id) == self.reset_on {
            self.connection.fetch_add(1, Relaxed);
        }
        if Some(q.contract.id) == self.retire_first_on {
            self.retired.set(true);
        }
        if self.competing_on == Some(q.contract.id) {
            return Err(Error::Refused {
                code: 10197,
                message: "competing login".into(),
            });
        }
        if self.quiet {
            return Ok(());
        }
        if self.pace_refused_on == Some(q.contract.id) {
            return Err(Error::Refused {
                code: 100,
                message: "message rate".into(),
            });
        }
        if self.gap {
            return Err(Error::ConnectionLost);
        }
        ticks::take(q, TickTypes::MarketDataType(MarketDataType::Realtime), at)?;
        if let Some(value) = self.model_spot {
            ticks::take(
                q,
                TickTypes::OptionComputation(OptionComputation {
                    tick_type: TickType::ModelOption,
                    underlying_price: Some(value),
                    ..Default::default()
                }),
                at,
            )?;
        }
        let ask = if q.contract.expiry.series.exchange.as_ref() == "CBOE" {
            2.25
        } else {
            2.
        };
        ticks::take(q, price(TickType::Bid, ask - 0.125), at)?;
        ticks::take(q, price(TickType::Ask, ask), at)
    }
}

#[test]
fn only_real_contracts_of_one_future_month_and_series_are_joined() {
    let source = Recorded::default();
    let s = sample(1);
    let u = Arc::new(Underlying {
        asset: Asset::Future {
            exchange: "CME".into(),
        },
        ..(*s.underlying).clone()
    });
    let dates = source.catalog(&u, s.today).unwrap();
    assert_eq!(dates.len(), 2);
    let e = &dates[0];
    assert_eq!(&*e.series.exchange, "SMART");
    let wire = contracts::details_request(e).unwrap();
    assert_eq!(
        wire.last_trade_date_or_contract_month.unwrap().to_string(),
        "20270115"
    );
    assert_eq!(wire.security_type, Some(SecurityType::FuturesOption));
    let chain = source.contracts(e).unwrap();
    assert_eq!(chain.rows.len(), 2);
    assert_eq!(chain.rows[0].put.as_ref().unwrap().id, 2);
    assert_eq!(chain.rows[0].call.as_ref().unwrap().id, 1);
    assert!(chain.rows[1].put.is_none());
    let mut good = details(e, 3, 4.5, OptionRight::Call);
    good.price_magnifier = 100;
    let mut bad = vec![good.clone(); 10];
    bad[0].underlying_contract_id += 1;
    bad[1].contract.multiplier = Some(10.);
    bad[2].contract.trading_class = "ADJ".into();
    bad[3].contract.last_trade_date_or_contract_month = None;
    bad[4].contract.exchange = "OTHER".into();
    bad[5].contract.strike = Some(f64::NAN);
    bad[6].contract.currency = "CAD".into();
    bad[7].contract.security_type = Some(SecurityType::Option);
    bad[8].contract.contract_id = 0;
    bad[9].contract.symbol = "OTHER".into();
    assert!(contracts::chain(e, bad, NOW).unwrap().rows.is_empty());
    let chain = contracts::chain(e, vec![good], NOW).unwrap();
    let leg = chain.rows[0].call.as_ref().unwrap();
    let request = contracts::quote_request(leg).unwrap();
    assert_eq!(request.strike, Some(450.));
    let mut quote = Quote::new(leg.clone(), 1);
    ticks::take(&mut quote, price(TickType::Bid, 15.), NOW).unwrap();
    assert_eq!(quote.data[Column::Bid].unwrap().value, 0.15);
}

#[test]
fn ambiguous_identity_or_missing_date_is_never_a_whole_chain_query() {
    let s = sample(1);
    let e = &s.expiries[0];
    let c = details(e, 7, 100., OptionRight::Call);
    for other in [
        details(e, 7, 110., OptionRight::Call),
        details(e, 8, 100., OptionRight::Call),
    ] {
        assert!(contracts::chain(e, vec![c.clone(), other], NOW).is_err());
    }
    let mut e = e.clone();
    e.day = i64::MAX;
    assert!(contracts::details_request(&e).is_err());
    let mut u = (*s.underlying).clone();
    u.id = 0;
    assert!(contracts::validate(&u).is_err());
}

fn price(kind: TickType, value: f64) -> TickTypes {
    TickTypes::Price(TickPrice {
        tick_type: kind,
        price: value,
        ..Default::default()
    })
}

fn size(kind: TickType, value: f64) -> TickTypes {
    TickTypes::Size(TickSize {
        tick_type: kind,
        size: value,
    })
}

#[test]
fn quote_stream_preserves_tick_times_and_resets_on_permission_changes() {
    use TickType::*;
    let mut q = sample(1).quotes.remove(&1).unwrap();
    ticks::take(&mut q, price(DelayedBid, 1.), NOW).unwrap();
    assert_eq!(q.feed, Feed::Delayed);
    assert!(q.data[Column::Ask].is_none());
    ticks::take(
        &mut q,
        TickTypes::MarketDataType(MarketDataType::Realtime),
        NOW,
    )
    .unwrap();
    assert!(q.data[Column::Bid].is_none());
    ticks::take(
        &mut q,
        TickTypes::PriceSize(TickPriceSize {
            price_tick_type: Bid,
            price: 2.,
            ..Default::default()
        }),
        NOW,
    )
    .unwrap();
    ticks::take(&mut q, price(Ask, 2.5), NOW + 20).unwrap();
    ticks::take(&mut q, size(Volume, 12.), NOW + 50).unwrap();
    assert_eq!(q.mid(), Figure::received(2.25, NOW));
    assert_eq!(q.data[Column::Volume], Figure::received(12., NOW + 50));
    for bad in [-1., -2., 0., f64::MAX, f64::INFINITY, f64::NAN] {
        ticks::take(&mut q, price(Ask, 2.5), NOW).unwrap();
        ticks::take(&mut q, price(Ask, bad), NOW + 100).unwrap();
        assert!(q.data[Column::Ask].is_none());
    }
}

#[test]
fn open_interest_is_for_one_right_and_volume_is_the_contracts_own() {
    use TickType::*;
    let s = sample(1);
    for (id, own, other) in [
        (1, OptionCallOpenInterest, OptionPutOpenInterest),
        (2, OptionPutOpenInterest, OptionCallOpenInterest),
    ] {
        let mut q = s.quotes[&id].clone();
        for (kind, n) in [
            (Volume, 0.),
            (OptionCallVolume, 5.),
            (OptionPutVolume, 9.),
            (own, 99.),
            (other, 0.),
        ] {
            ticks::take(&mut q, size(kind, n), NOW).unwrap();
        }
        assert_eq!(q.data[Column::OpenInterest], Figure::received(99., NOW));
        assert_eq!(q.data[Column::Volume], Figure::received(0., NOW));
        for invalid in [-1., 0.3, f64::NAN] {
            ticks::take(&mut q, size(own, invalid), NOW).unwrap();
            assert_eq!(q.data[Column::OpenInterest], None);
        }
    }
}

#[test]
fn model_and_delayed_greeks_drop_sentinels_without_losing_real_signed_values() {
    use TickType::*;
    let mut q = sample(1).quotes.remove(&2).unwrap();
    let mut t = OptionComputation {
        tick_type: DelayedModelOption,
        delta: Some(-1.),
        gamma: Some(0.),
        theta: Some(-1.),
        vega: Some(0.01),
        implied_volatility: Some(0.32),
        ..Default::default()
    };
    ticks::take(&mut q, TickTypes::OptionComputation(t.clone()), NOW).unwrap();
    assert_eq!(q.feed, Feed::Delayed);
    assert_eq!(q.data[Column::Delta], Figure::received(-1., NOW));
    assert_eq!(q.data[Column::Theta], Figure::received(-1., NOW));
    assert_eq!(q.data[Column::Iv], Figure::received(0.32, NOW));
    t.tick_type = BidOption;
    t.delta = Some(-0.1);
    ticks::take(&mut q, TickTypes::OptionComputation(t), NOW + 10).unwrap();
    assert_eq!(q.data[Column::Delta], Figure::received(-1., NOW));
    let invalid = OptionComputation {
        tick_type: ModelOption,
        delta: Some(-2.),
        gamma: Some(-2.),
        theta: Some(-2.),
        vega: Some(-2.),
        implied_volatility: Some(-1.),
        ..Default::default()
    };
    ticks::take(&mut q, TickTypes::OptionComputation(invalid), NOW + 20).unwrap();
    // Even a complete book is not permission to replace a withdrawn model field.
    q.data[Column::Bid] = Figure::received(2.5, NOW);
    q.data[Column::Ask] = Figure::received(2.6, NOW);
    for col in [
        Column::Delta,
        Column::Gamma,
        Column::Theta,
        Column::Vega,
        Column::Iv,
    ] {
        assert_eq!(q.data[col], None);
        assert_eq!(q.figures(Figure::received(100.0, NOW))[col], None);
    }
    ticks::take(
        &mut q,
        TickTypes::MarketDataType(MarketDataType::Realtime),
        NOW + 30,
    )
    .unwrap();
    assert_eq!(q.model_ms, None);
}
