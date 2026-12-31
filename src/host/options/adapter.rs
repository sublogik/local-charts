//! Pure adapter turning venue [`OptionChain`](local_charts_market::venue::options::OptionChain)
//! responses (Yahoo, Alpaca, IBKR) into the panel's [`Snapshot`] model.

use crate::model::panel::options::{
    Asset, Chain, Column, Contract, Expiry, Feed, Figure, Lines, Listing, PanelMode, Quote, Right,
    Row, Series, Snapshot, State, Underlying,
};
use crate::model::watchlist::WatchlistInstrument;
use local_charts_market::venue::options::{OptionChain as VenueChain, OptionQuote as VenueQuote};
use local_charts_market_core::market::{ibkr_listing, option};
use local_charts_market_core::{DataSource, InstrumentId};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Available venues that implement `OptionChains`.
pub const OPTION_SOURCES: [DataSource; 3] = [
    DataSource::Yahoo,
    DataSource::Alpaca,
    DataSource::Ibkr,
];

/// Default keyless source used when opening Option Chain without a specific option venue.
pub const DEFAULT_SOURCE: DataSource = DataSource::Yahoo;

/// Result of classifying a workspace market for option chain lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetResolution {
    Optionable {
        source: DataSource,
        underlying: String,
        preferred_expiry: Option<i64>,
    },
    Unsupported {
        symbol: String,
        source: DataSource,
    },
}

/// Returns whether `source` natively implements `OptionChains`.
pub fn supports_option_chains(source: DataSource) -> bool {
    OPTION_SOURCES.contains(&source)
}

/// Classifies `instrument` as either an optionable underlying (choosing the best venue) or an
/// unsupported market (such as spot crypto, forex, futures, or prediction markets).
pub fn resolve_option_target(
    instrument: &InstrumentId,
    preferred_source: Option<DataSource>,
) -> TargetResolution {
    let raw = instrument.symbol.trim();
    if let Some(occ) = option::parse(raw) {
        let source = preferred_source
            .filter(|s| supports_option_chains(*s))
            .or_else(|| supports_option_chains(instrument.source).then_some(instrument.source))
            .unwrap_or(DEFAULT_SOURCE);
        return TargetResolution::Optionable {
            source,
            underlying: occ.root,
            preferred_expiry: Some(occ.expiry_day),
        };
    }

    if instrument.source == DataSource::Ibkr {
        if let Some(parsed) = ibkr_listing::parse(raw) {
            return match parsed.kind {
                ibkr_listing::Kind::Stock => TargetResolution::Optionable {
                    source: preferred_source
                        .filter(|s| supports_option_chains(*s))
                        .unwrap_or(DataSource::Ibkr),
                    underlying: parsed.ticker.to_ascii_uppercase(),
                    preferred_expiry: None,
                },
                _ => TargetResolution::Unsupported {
                    symbol: instrument.source.display_symbol(raw),
                    source: instrument.source,
                },
            };
        }
        if is_plain_equity_ticker(raw) {
            return TargetResolution::Optionable {
                source: preferred_source
                    .filter(|s| supports_option_chains(*s))
                    .unwrap_or(DataSource::Ibkr),
                underlying: raw.to_ascii_uppercase(),
                preferred_expiry: None,
            };
        }
        return TargetResolution::Unsupported {
            symbol: instrument.source.display_symbol(raw),
            source: instrument.source,
        };
    }

    if matches!(instrument.source, DataSource::Yahoo | DataSource::Alpaca) {
        if is_plain_equity_ticker(raw) && !raw.contains('-') && !raw.contains('=') && !raw.starts_with('^') {
            return TargetResolution::Optionable {
                source: preferred_source
                    .filter(|s| supports_option_chains(*s))
                    .unwrap_or(instrument.source),
                underlying: raw.to_ascii_uppercase(),
                preferred_expiry: None,
            };
        }
        return TargetResolution::Unsupported {
            symbol: instrument.source.display_symbol(raw),
            source: instrument.source,
        };
    }

    let other_stock_source = matches!(
        instrument.source,
        DataSource::Tiingo
            | DataSource::Massive
            | DataSource::TwelveData
            | DataSource::Schwab
            | DataSource::DxFeed
    ) || instrument.source.is_us_stock(raw);
    if other_stock_source && is_plain_equity_ticker(raw) {
        return TargetResolution::Optionable {
            source: preferred_source
                .filter(|s| supports_option_chains(*s))
                .unwrap_or(DEFAULT_SOURCE),
            underlying: raw.to_ascii_uppercase(),
            preferred_expiry: None,
        };
    }

    TargetResolution::Unsupported {
        symbol: instrument.source.display_symbol(raw),
        source: instrument.source,
    }
}

/// Plain US equity/ETF ticker (letters, digits, optional `.` for share class like `BRK.B`).
pub fn is_plain_equity_ticker(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.len() > 10 {
        return false;
    }
    let Some(first) = s.chars().next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    // Reject obvious foreign exchange suffixes like `.L`, `.TO`, `.DE`, `.HK`, `.PA`.
    if let Some((head, tail)) = s.split_once('.') {
        if head.is_empty() || tail.is_empty() || tail.len() > 1 || tail.contains('.') {
            return false;
        }
        return head.chars().all(|c| c.is_ascii_alphanumeric())
            && tail.chars().all(|c| c.is_ascii_alphabetic());
    }
    s.chars().all(|c| c.is_ascii_alphanumeric())
}

/// Stable deterministic positive `i32` contract id for a venue option contract so selection,
/// Strategy Builder legs, and caches remain stable across refreshes.
pub fn stable_contract_id(
    underlying: &str,
    expiry_day: i64,
    strike_thousandths: i64,
    right: Right,
) -> i32 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(underlying.as_bytes());
    mix(&expiry_day.to_le_bytes());
    mix(&strike_thousandths.to_le_bytes());
    mix(&[match right {
        Right::Call => b'C',
        Right::Put => b'P',
    }]);
    ((hash as u32) & 0x7fff_fffe) as i32 + 1
}

/// Stable deterministic positive `i32` id for an underlying symbol.
pub fn stable_underlying_id(source: DataSource, underlying: &str) -> i32 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in source
        .display_name()
        .as_bytes()
        .iter()
        .chain(underlying.as_bytes())
    {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    ((hash as u32) & 0x7fff_fffe) as i32 + 1
}

/// Builds a chartable [`WatchlistInstrument`] for an option contract in the panel.
pub fn contract_instrument(source: DataSource, contract: &Contract) -> WatchlistInstrument {
    let symbol = contract.local_symbol.to_string();
    let instrument = InstrumentId::new(source, &symbol);
    let label = option::parse(&symbol)
        .map(|occ| occ.name())
        .unwrap_or_else(|| {
            let side = match contract.right {
                Right::Call => "Call",
                Right::Put => "Put",
            };
            format!(
                "{} {} {side}",
                contract.expiry.series.underlying.symbol,
                option::strike_text(contract.strike)
            )
        });
    WatchlistInstrument::new(instrument, symbol, label)
}

/// Input bundle for [`build_snapshot`].
pub struct SnapshotInput<'a> {
    pub source: DataSource,
    pub underlying: &'a str,
    pub today: i64,
    pub now_ms: i64,
    pub revision: u64,
    pub generation: u64,
    pub spot_override: Option<f64>,
    pub change_pct_override: Option<f64>,
    pub expiries: &'a [i64],
    pub cached_chains: &'a HashMap<i64, (i64, VenueChain)>,
    pub loading: bool,
    pub paused: bool,
    pub error: Option<&'a str>,
    pub unsupported_reason: Option<&'a str>,
}

/// Sanitizes venue numeric values against IBKR negative sentinels (`-1`, `-2`) and non-finite inputs.
fn valid_positive(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && *x > 0.0)
}

/// Converts cached venue option chains into a complete [`Snapshot`] in [`PanelMode::Analysis`].
pub fn build_snapshot(input: SnapshotInput<'_>) -> Snapshot {
    let underlying = Arc::new(Underlying {
        id: stable_underlying_id(input.source, input.underlying),
        symbol: Arc::from(input.underlying),
        currency: Arc::from("USD"),
        asset: Asset::Stock,
    });
    let series = Arc::new(Series {
        underlying: underlying.clone(),
        exchange: Arc::from(match input.source {
            DataSource::Ibkr => "SMART",
            DataSource::Alpaca => "ALPACA",
            DataSource::Yahoo => "OPRA",
            other => other.display_name(),
        }),
        class: Arc::from(input.underlying),
        multiplier: option::MULTIPLIER,
    });

    let mut snap = Snapshot::loading(underlying, input.today, input.now_ms, input.generation);
    snap.revision = input.revision;
    snap.mode = PanelMode::Analysis;
    snap.source = Some(input.source);
    snap.unsupported_reason = input.unsupported_reason.map(Arc::from);

    if input.unsupported_reason.is_some() {
        snap.state = State::Ready;
        return snap;
    }

    let feed = match input.source {
        DataSource::Ibkr => Feed::Live,
        _ => Feed::Delayed,
    };

    let mut spot = input.spot_override.and_then(valid_positive_opt);
    let mut latest_at_ms: Option<i64> = None;
    for &(at_ms, ref vc) in input.cached_chains.values() {
        latest_at_ms = Some(latest_at_ms.map_or(at_ms, |prev| prev.max(at_ms)));
        if spot.is_none() {
            spot = valid_positive(vc.underlying_price);
        }
    }

    let stamp = latest_at_ms.unwrap_or(input.now_ms).max(1);
    snap.confirmed_ms = latest_at_ms;
    snap.catalog_ms = (!input.expiries.is_empty()).then_some(stamp);
    snap.spot = spot.and_then(|p| Figure::price(p, stamp));
    snap.spot_feed = if snap.spot.is_some() { feed } else { Feed::Unknown };
    snap.change_pct = input
        .change_pct_override
        .filter(|v| v.is_finite())
        .and_then(|v| Figure::received(v, stamp));

    let expiries: Vec<Expiry> = input
        .expiries
        .iter()
        .copied()
        .map(|day| Expiry {
            series: series.clone(),
            day,
        })
        .collect();
    snap.expiries = expiries.into();

    let mut sorted_days: Vec<i64> = input.cached_chains.keys().copied().collect();
    sorted_days.sort_unstable();

    for day in sorted_days {
        let Some((at_ms, vc)) = input.cached_chains.get(&day) else {
            continue;
        };
        let at_ms = (*at_ms).max(1);
        let expiry = Expiry {
            series: series.clone(),
            day,
        };
        let mut by_strike: BTreeMap<i64, (f64, Option<&VenueQuote>, Option<&VenueQuote>)> =
            BTreeMap::new();
        for call in &vc.calls {
            if !call.strike.is_finite() || call.strike <= 0.0 {
                continue;
            }
            let key = (call.strike * 1000.0).round() as i64;
            let entry = by_strike.entry(key).or_insert((call.strike, None, None));
            entry.1 = Some(call);
        }
        for put in &vc.puts {
            if !put.strike.is_finite() || put.strike <= 0.0 {
                continue;
            }
            let key = (put.strike * 1000.0).round() as i64;
            let entry = by_strike.entry(key).or_insert((put.strike, None, None));
            entry.2 = Some(put);
        }

        let mut rows = Vec::with_capacity(by_strike.len());
        for (strike_key, (strike, call_q, put_q)) in by_strike {
            let mut build_side = |right: Right, vq: Option<&VenueQuote>| -> Option<Arc<Contract>> {
                let vq = vq?;
                let id = stable_contract_id(input.underlying, day, strike_key, right);
                let contract = Arc::new(Contract {
                    id,
                    expiry: expiry.clone(),
                    right,
                    strike,
                    local_symbol: Arc::from(vq.symbol.as_str()),
                    listing: series.exchange.clone(),
                    magnifier: 1.0,
                });
                let mut quote = Quote::new(contract.clone(), input.generation);
                quote.feed = feed;
                quote.active = !input.paused;
                quote.data[Column::Bid] =
                    valid_positive(vq.bid).and_then(|v| Figure::price(v, at_ms));
                quote.data[Column::Ask] =
                    valid_positive(vq.ask).and_then(|v| Figure::price(v, at_ms));
                quote.data[Column::Last] =
                    valid_positive(vq.last).and_then(|v| Figure::price(v, at_ms));
                quote.data[Column::Volume] =
                    vq.volume.and_then(|v| Figure::received(v as f64, at_ms));
                quote.data[Column::OpenInterest] = vq
                    .open_interest
                    .and_then(|v| Figure::received(v as f64, at_ms));
                quote.data[Column::Iv] =
                    valid_positive(vq.implied_volatility).and_then(|v| Figure::received(v, at_ms));
                snap.quotes.insert(id, quote);
                snap.permission.insert(id, Listing::Cleared);
                Some(contract)
            };
            rows.push(Row {
                strike,
                call: build_side(Right::Call, call_q),
                put: build_side(Right::Put, put_q),
            });
        }
        snap.chains.push(Arc::new(Chain {
            expiry,
            at_ms,
            rows,
        }));
    }

    let quoted = snap
        .quotes
        .values()
        .filter(|q| q.data[Column::Bid].is_some() || q.data[Column::Ask].is_some())
        .count();
    snap.lines = if input.paused {
        Lines::default()
    } else if input.source == DataSource::Ibkr {
        Lines {
            open: quoted.min(40),
            granted: 40,
            rotating_since_ms: None,
        }
    } else {
        Lines {
            open: quoted,
            granted: quoted,
            rotating_since_ms: None,
        }
    };

    snap.state = if let Some(err) = input.error {
        if snap.chains.is_empty() {
            State::Lost(Arc::from(err))
        } else {
            State::Ready
        }
    } else if input.loading && snap.chains.is_empty() {
        State::Loading
    } else {
        State::Ready
    };

    snap
}

fn valid_positive_opt(v: f64) -> Option<f64> {
    (v.is_finite() && v > 0.0).then_some(v)
}
