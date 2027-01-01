//! Pure adapter turning venue [`OptionChain`](local_charts_market::venue::options::OptionChain)
//! responses (Yahoo, Alpaca, IBKR) into the panel's [`Snapshot`] model.

use crate::model::panel::options::{
    Asset, Chain, Column, Contract, Expiry, Feed, Figure, Quote, Right, Row, Series, Underlying,
};
#[cfg(test)]
use crate::model::panel::options::{Lines, Listing, PanelMode, Snapshot, State};
use crate::model::watchlist::WatchlistInstrument;
use local_charts_market::venue::options::{OptionChain as VenueChain, OptionQuote as VenueQuote};
use local_charts_market_core::market::{ibkr_listing, option};
use local_charts_market_core::{DataSource, InstrumentId};
#[cfg(test)]
use std::collections::HashMap;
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
#[cfg(test)]
pub fn stable_contract_id(
    underlying: &str,
    expiry_day: i64,
    strike_thousandths: i64,
    right: Right,
) -> i32 {
    finish_contract_id(fnv_prefix(underlying, expiry_day), strike_thousandths, right)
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
#[cfg(test)]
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
#[inline]
fn valid_positive(v: Option<f64>) -> Option<f64> {
    v.filter(|x| x.is_finite() && *x > 0.0)
}

/// Prebuilt per-expiry domain structures so [`super::OptionChainHost`] shares immutable
/// [`Arc<Chain>`] and [`Quote`] records across spot ticks, pause toggles, and cached expiry
/// switches without re-hashing or re-allocating contracts.
pub(crate) struct BuiltExpiry {
    pub at_ms: i64,
    pub underlying_price: Option<f64>,
    pub chain: Arc<Chain>,
    pub quotes: Vec<(i32, Quote)>,
    pub quoted_count: usize,
}

/// Builds the canonical [`Underlying`] and [`Series`] shared by all expiries of one target.
pub(crate) fn build_series(source: DataSource, underlying_sym: &str) -> (Arc<Underlying>, Arc<Series>) {
    let underlying = Arc::new(Underlying {
        id: stable_underlying_id(source, underlying_sym),
        symbol: Arc::from(underlying_sym),
        currency: Arc::from("USD"),
        asset: Asset::Stock,
    });
    let series = Arc::new(Series {
        underlying: underlying.clone(),
        exchange: Arc::from(match source {
            DataSource::Ibkr => "SMART",
            DataSource::Alpaca => "ALPACA",
            DataSource::Yahoo => "OPRA",
            other => other.display_name(),
        }),
        class: Arc::from(underlying_sym),
        multiplier: option::MULTIPLIER,
    });
    (underlying, series)
}

#[inline]
fn strike_key(strike: f64) -> i64 {
    (strike * 1000.0).round() as i64
}

fn is_valid_quote(q: &VenueQuote) -> bool {
    q.strike.is_finite() && q.strike > 0.0
}

#[inline]
fn fnv_prefix(underlying: &str, expiry_day: i64) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in underlying.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &b in &expiry_day.to_le_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[inline]
fn finish_contract_id(mut hash: u64, strike_thousandths: i64, right: Right) -> i32 {
    for &b in &strike_thousandths.to_le_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= u64::from(match right {
        Right::Call => b'C',
        Right::Put => b'P',
    });
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    ((hash as u32) & 0x7fff_fffe) as i32 + 1
}

/// Converts a single venue expiry chain into a [`BuiltExpiry`] using an `O(N)` two-pointer merge
/// over sorted calls and puts (falling back to index sort only if an input slice is unsorted).
pub(crate) fn build_expiry(
    underlying: &str,
    series: &Arc<Series>,
    day: i64,
    at_ms: i64,
    vc: &VenueChain,
    generation: u64,
    feed: Feed,
    active: bool,
) -> BuiltExpiry {
    let mut quotes = Vec::with_capacity(vc.calls.len() + vc.puts.len());
    let (chain, quoted_count) = build_expiry_with(
        underlying,
        series,
        day,
        at_ms,
        vc,
        generation,
        feed,
        active,
        |id, quote| quotes.push((id, quote)),
    );
    BuiltExpiry {
        at_ms: at_ms.max(1),
        underlying_price: valid_positive(vc.underlying_price),
        chain,
        quotes,
        quoted_count,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_expiry_with(
    underlying: &str,
    series: &Arc<Series>,
    day: i64,
    at_ms: i64,
    vc: &VenueChain,
    generation: u64,
    feed: Feed,
    active: bool,
    mut emit_quote: impl FnMut(i32, Quote),
) -> (Arc<Chain>, usize) {
    let at_ms = at_ms.max(1);
    let expiry = Expiry {
        series: series.clone(),
        day,
    };
    let id_prefix = fnv_prefix(underlying, day);

    // Fast path: Yahoo, Alpaca, and IBKR already sort calls & puts ascending by strike.
    let calls_sorted = vc
        .calls
        .windows(2)
        .all(|w| w[0].strike.total_cmp(&w[1].strike) != std::cmp::Ordering::Greater);
    let puts_sorted = vc
        .puts
        .windows(2)
        .all(|w| w[0].strike.total_cmp(&w[1].strike) != std::cmp::Ordering::Greater);

    let sorted_call_idx: Vec<usize> = if calls_sorted {
        Vec::new()
    } else {
        let mut idx: Vec<usize> = (0..vc.calls.len()).collect();
        idx.sort_unstable_by(|&a, &b| vc.calls[a].strike.total_cmp(&vc.calls[b].strike));
        idx
    };
    let sorted_put_idx: Vec<usize> = if puts_sorted {
        Vec::new()
    } else {
        let mut idx: Vec<usize> = (0..vc.puts.len()).collect();
        idx.sort_unstable_by(|&a, &b| vc.puts[a].strike.total_cmp(&vc.puts[b].strike));
        idx
    };

    let call_at = |i: usize| -> &VenueQuote {
        if calls_sorted {
            &vc.calls[i]
        } else {
            &vc.calls[sorted_call_idx[i]]
        }
    };
    let put_at = |i: usize| -> &VenueQuote {
        if puts_sorted {
            &vc.puts[i]
        } else {
            &vc.puts[sorted_put_idx[i]]
        }
    };

    let n_calls = vc.calls.len();
    let n_puts = vc.puts.len();
    let mut rows = Vec::with_capacity(n_calls.max(n_puts));
    let mut quoted_count = 0usize;

    let mut build_side = |right: Right,
                          skey: i64,
                          strike: f64,
                          vq: Option<&VenueQuote>|
     -> Option<Arc<Contract>> {
        let vq = vq?;
        let id = finish_contract_id(id_prefix, skey, right);
        let contract = Arc::new(Contract {
            id,
            expiry: expiry.clone(),
            right,
            strike,
            local_symbol: Arc::from(vq.symbol.as_str()),
            listing: series.exchange.clone(),
            magnifier: 1.0,
        });
        let mut quote = Quote::new(contract.clone(), generation);
        quote.feed = feed;
        quote.active = active;
        quote.data[Column::Bid] = valid_positive(vq.bid).and_then(|v| Figure::price(v, at_ms));
        quote.data[Column::Ask] = valid_positive(vq.ask).and_then(|v| Figure::price(v, at_ms));
        quote.data[Column::Last] = valid_positive(vq.last).and_then(|v| Figure::price(v, at_ms));
        quote.data[Column::Close] = valid_positive(vq.close).and_then(|v| Figure::price(v, at_ms));
        quote.data[Column::Volume] = vq.volume.and_then(|v| Figure::received(v as f64, at_ms));
        quote.data[Column::OpenInterest] = vq
            .open_interest
            .and_then(|v| Figure::received(v as f64, at_ms));
        quote.data[Column::Iv] =
            valid_positive(vq.implied_volatility).and_then(|v| Figure::received(v, at_ms));
        if quote.data[Column::Bid].is_some() || quote.data[Column::Ask].is_some() {
            quoted_count += 1;
        }
        emit_quote(id, quote);
        Some(contract)
    };

    let (mut ci, mut pi) = (0usize, 0usize);
    while ci < n_calls || pi < n_puts {
        while ci < n_calls && !is_valid_quote(call_at(ci)) {
            ci += 1;
        }
        while pi < n_puts && !is_valid_quote(put_at(pi)) {
            pi += 1;
        }
        if ci >= n_calls && pi >= n_puts {
            break;
        }
        let c_key = (ci < n_calls).then(|| strike_key(call_at(ci).strike));
        let p_key = (pi < n_puts).then(|| strike_key(put_at(pi).strike));

        let (skey, strike, call_q, put_q) = match (c_key, p_key) {
            (Some(ck), Some(pk)) if ck == pk => {
                // Keep the last duplicate at the same strike key (matches prior BTreeMap overwrite).
                let mut c_last = call_at(ci);
                ci += 1;
                while ci < n_calls && is_valid_quote(call_at(ci)) && strike_key(call_at(ci).strike) == ck {
                    c_last = call_at(ci);
                    ci += 1;
                }
                let mut p_last = put_at(pi);
                pi += 1;
                while pi < n_puts && is_valid_quote(put_at(pi)) && strike_key(put_at(pi).strike) == pk {
                    p_last = put_at(pi);
                    pi += 1;
                }
                (ck, c_last.strike, Some(c_last), Some(p_last))
            }
            (Some(ck), Some(pk)) if ck < pk => {
                let mut c_last = call_at(ci);
                ci += 1;
                while ci < n_calls && is_valid_quote(call_at(ci)) && strike_key(call_at(ci).strike) == ck {
                    c_last = call_at(ci);
                    ci += 1;
                }
                (ck, c_last.strike, Some(c_last), None)
            }
            (Some(ck), None) => {
                let mut c_last = call_at(ci);
                ci += 1;
                while ci < n_calls && is_valid_quote(call_at(ci)) && strike_key(call_at(ci).strike) == ck {
                    c_last = call_at(ci);
                    ci += 1;
                }
                (ck, c_last.strike, Some(c_last), None)
            }
            (_, Some(pk)) => {
                let mut p_last = put_at(pi);
                pi += 1;
                while pi < n_puts && is_valid_quote(put_at(pi)) && strike_key(put_at(pi).strike) == pk {
                    p_last = put_at(pi);
                    pi += 1;
                }
                (pk, p_last.strike, None, Some(p_last))
            }
            (None, None) => break,
        };

        rows.push(Row {
            strike,
            call: build_side(Right::Call, skey, strike, call_q),
            put: build_side(Right::Put, skey, strike, put_q),
        });
    }

    (
        Arc::new(Chain {
            expiry,
            at_ms,
            rows,
        }),
        quoted_count,
    )
}

/// Converts cached venue option chains into a complete [`Snapshot`] in [`PanelMode::Analysis`].
#[cfg(test)]
pub fn build_snapshot(input: SnapshotInput<'_>) -> Snapshot {
    let (underlying, series) = build_series(input.source, input.underlying);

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
    let mut total_contracts = 0usize;
    for &(at_ms, ref vc) in input.cached_chains.values() {
        latest_at_ms = Some(latest_at_ms.map_or(at_ms, |prev| prev.max(at_ms)));
        if spot.is_none() {
            spot = valid_positive(vc.underlying_price);
        }
        total_contracts += vc.calls.len() + vc.puts.len();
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

    snap.chains.reserve(sorted_days.len());
    snap.quotes.reserve(total_contracts);
    snap.permission.reserve(total_contracts);

    let mut quoted = 0usize;
    for day in sorted_days {
        let Some((at_ms, vc)) = input.cached_chains.get(&day) else {
            continue;
        };
        let (chain, q_count) = build_expiry_with(
            input.underlying,
            &series,
            day,
            *at_ms,
            vc,
            input.generation,
            feed,
            !input.paused,
            |id, quote| {
                snap.quotes.insert(id, quote);
                snap.permission.insert(id, Listing::Cleared);
            },
        );
        quoted += q_count;
        snap.chains.push(chain);
    }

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

#[cfg(test)]
fn valid_positive_opt(v: f64) -> Option<f64> {
    (v.is_finite() && v > 0.0).then_some(v)
}
