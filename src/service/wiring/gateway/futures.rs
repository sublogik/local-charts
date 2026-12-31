//! Find all active futures in one contract-details request per family, plus
//! IBKR's separate continuous series. These are lookups, never quote streams.
use super::{
    TwsGateway,
    lookup::{keep_rows, now_ms},
};
use crate::service::cache::memory;
use ibapi::contracts::{Contract, ContractDetails, SecurityType};
use local_charts_market::ports::gateway::{Error, Share};
use local_charts_market_core::cache::{Budget, Resident};
use local_charts_market_core::calendar::civil_from_days;
use local_charts_market_core::market::{
    ibkr_listing::{self, FutureExpiry, FutureQuery, Kind},
    session,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

const FRESH: Duration = Duration::from_secs(15 * 60);
const MAX_FAMILIES: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Family {
    root: String,
    exchange: String,
    currency: String,
}

impl From<FutureQuery<'_>> for Family {
    fn from(query: FutureQuery<'_>) -> Self {
        Self::new(query.root, query.exchange, query.currency)
    }
}

impl Family {
    /// Only the broker can confirm a family outside our shortcut list.
    /// A stock with a FUT derivative is not itself a futures listing.
    pub(super) fn from_listing(contract: &Contract, root: &str) -> Option<Self> {
        if !matches!(
            contract.security_type,
            Some(SecurityType::Future | SecurityType::ContinuousFuture)
        ) || !contract.symbol.to_string().eq_ignore_ascii_case(root)
        {
            return None;
        }
        let exchange = if contract.exchange.is_empty() {
            contract.primary_exchange.to_string()
        } else {
            contract.exchange.to_string()
        };
        let currency = contract.currency.to_string();
        if exchange.is_empty() || currency.is_empty() {
            return None;
        }
        Some(Self::new(root, &exchange, &currency))
    }

    pub(super) fn parse<'a>(&'a self, raw: &str) -> Option<FutureQuery<'a>> {
        ibkr_listing::future_query_for(raw, &self.root, &self.exchange, &self.currency)
    }
    pub(super) fn new(root: &str, exchange: &str, currency: &str) -> Self {
        Self {
            root: root.to_ascii_uppercase(),
            exchange: exchange.to_ascii_uppercase(),
            currency: currency.to_ascii_uppercase(),
        }
    }

    pub(super) fn unqualified(&self) -> bool {
        self.exchange.is_empty()
    }

    fn request(&self, continuous: bool, include_expired: bool) -> Contract {
        if continuous {
            Contract::continuous_futures(self.root.as_str())
                .on_exchange(self.exchange.as_str())
                .in_currency(self.currency.as_str())
                .build()
        } else {
            let mut contract = Contract::futures(self.root.as_str())
                .on_exchange(self.exchange.as_str())
                .in_currency(self.currency.as_str())
                .any_month()
                .build();
            contract.include_expired = include_expired;
            contract
        }
    }

    fn listing(
        &self,
        details: ContractDetails,
        continuous: bool,
        today: u32,
        include_expired: bool,
    ) -> Option<Share> {
        let c = details.contract;
        let kind = match (continuous, c.security_type.as_ref()?) {
            (true, SecurityType::ContinuousFuture) => Kind::ContinuousFuture,
            (false, SecurityType::Future) => Kind::Future,
            _ => return None,
        };
        if c.contract_id <= 0 || !c.symbol.to_string().eq_ignore_ascii_case(&self.root) {
            return None;
        }
        let exchange = if c.exchange.is_empty() {
            self.exchange.clone()
        } else {
            c.exchange.to_string()
        };
        let currency = if c.currency.0.is_empty() {
            self.currency.clone()
        } else {
            c.currency.to_string()
        };
        if exchange.is_empty()
            || currency.is_empty()
            || (!self.exchange.is_empty() && !exchange.eq_ignore_ascii_case(&self.exchange))
            || (!self.currency.is_empty() && !currency.eq_ignore_ascii_case(&self.currency))
        {
            return None;
        }
        let last = c.last_trade_date_or_contract_month.as_ref();
        let month = details
            .contract_month
            .as_ref()
            .and_then(|e| e.month())
            .or_else(|| last.and_then(|e| e.month()))
            .map(|m| u32::from(m.year()) * 100 + u32::from(m.month()));
        let last_trading_day = last
            .and_then(|e| e.date())
            .map(|d| u32::from(d.year()) * 10000 + u32::from(d.month()) * 100 + u32::from(d.day()))
            .or_else(|| {
                c.last_trade_date
                    .map(|d| d.year() as u32 * 10000 + d.month() as u32 * 100 + u32::from(d.day()))
            });
        let expiry = details
            .real_expiration_date
            .as_ref()
            .and_then(|e| e.date())
            .map(|d| u32::from(d.year()) * 10000 + u32::from(d.month()) * 100 + u32::from(d.day()))
            .or(last_trading_day);
        // include_expired is false for active picker lookups. Also exclude stale rows
        // the broker might still return after the last trading day or from an old front month.
        if !continuous
            && !include_expired
            && (last_trading_day.is_some_and(|d| d < today)
                || expiry.is_some_and(|d| d < today)
                || (expiry.is_none() && month.is_some_and(|m| m < today / 100)))
        {
            return None;
        }
        // Continuous and dated rows can share a conId. The type tag, root and
        // venue keep a continuous chart on the family across subsequent rolls.
        let ticker = if continuous {
            self.root.clone()
        } else if !c.local_symbol.is_empty() {
            c.local_symbol
        } else if let Some(month) = month {
            let letter = b"FGHJKMNQUVXZ"[(month % 100 - 1) as usize] as char;
            format!("{}{letter}{}", self.root, month / 100)
        } else {
            self.root.clone()
        };
        Some(Share {
            kind,
            ticker,
            exchange,
            currency,
            con_id: c.contract_id,
            name: if details.long_name.is_empty() {
                self.root.clone()
            } else {
                details.long_name
            },
            fund: false,
            future: Some(FutureExpiry {
                root: self.root.clone(),
                month,
                expiry,
                continuous,
            }),
        })
    }
}

struct Entry {
    at: Instant,
    day: u32,
    rows: Resident<Vec<Share>>,
}

/// The search lane serializes lookups on this connection. Keep the two
/// products separate so a failed continuous request never hides dated months,
/// and keep expired-inclusive chains separate from active-only picker searches.
pub(super) struct Cache {
    pool: Budget,
    entries: HashMap<(Family, bool), Entry>,
    expired: HashMap<Family, Entry>,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            pool: memory().clone(),
            entries: HashMap::new(),
            expired: HashMap::new(),
        }
    }
}

impl Cache {
    pub(super) fn known_families(&self, root: &str) -> Vec<Family> {
        let mut found = Vec::new();
        for ((family, _), entry) in &self.entries {
            if family.root.eq_ignore_ascii_case(root)
                && entry.at.elapsed() < FRESH
                && entry.rows.is_resident()
                && !found.contains(family)
            {
                found.push(family.clone());
            }
        }
        found.sort_by(|a, b| (&a.exchange, &a.currency).cmp(&(&b.exchange, &b.currency)));
        found
    }

    pub(super) fn dated_with_expired(
        &mut self,
        gateway: &TwsGateway,
        family: &Family,
    ) -> Result<Vec<Share>, Error> {
        let now_ms = (gateway.patience.now_ms)();
        let (y, m, d) = civil_from_days(session::local_day(now_ms));
        let day = (y * 10000 + m * 100 + d) as u32;
        let now = Instant::now();
        if let Some(held) = self
            .expired
            .get(family)
            .filter(|held| held.day == day && now.saturating_duration_since(held.at) < FRESH)
            .and_then(|held| held.rows.get())
        {
            return Ok((*held).clone());
        }
        let details = gateway.call(|client| {
            client
                .contract_details(&family.request(false, true))
                .fetch()
        })?;
        let mut ids = HashSet::new();
        let mut rows: Vec<_> = details
            .into_iter()
            .filter_map(|detail| family.listing(detail, false, day, true))
            .filter(|share| ids.insert(share.con_id))
            .collect();
        rows.sort_by_key(|share| {
            let expiry = share
                .future
                .as_ref()
                .and_then(|f| f.expiry.or_else(|| f.month.map(|m| m * 100 + 31)));
            (expiry.unwrap_or(u32::MAX), share.con_id)
        });
        if !rows.is_empty() {
            if self.expired.len() >= MAX_FAMILIES
                && !self.expired.contains_key(family)
                && let Some(old) = self
                    .expired
                    .iter()
                    .filter(|(_, e)| !e.rows.is_pinned())
                    .min_by_key(|(_, e)| (e.rows.is_resident(), e.at))
                    .map(|(k, _)| k.clone())
            {
                self.expired.remove(&old);
            }
            let arc = Arc::new(rows.clone());
            let bytes = size_of::<(Family, Entry)>()
                + family.root.capacity()
                + family.exchange.capacity()
                + family.currency.capacity();
            let held = keep_rows(&self.pool, bytes, arc);
            self.expired.insert(
                family.clone(),
                Entry {
                    at: now,
                    day,
                    rows: held,
                },
            );
        }
        Ok(rows)
    }

    pub(super) fn family(
        &mut self,
        gateway: &TwsGateway,
        family: &Family,
        requested: Option<FutureQuery<'_>>,
    ) -> Result<Vec<Share>, Error> {
        let (y, m, d) = civil_from_days(session::local_day(now_ms()));
        self.search(
            family,
            requested,
            Instant::now(),
            (y * 10000 + m * 100 + d) as u32,
            |request| gateway.call(|client| client.contract_details(request).fetch()),
        )
    }

    fn search(
        &mut self,
        family: &Family,
        requested: Option<FutureQuery<'_>>,
        now: Instant,
        day: u32,
        mut fetch: impl FnMut(&Contract) -> Result<Vec<ContractDetails>, Error>,
    ) -> Result<Vec<Share>, Error> {
        let dated = requested.filter(|q| q.month.is_some());
        let mut results = Vec::new();
        let mut failure = None;
        for continuous in [true, false] {
            if continuous && dated.is_some() {
                continue;
            }
            let key = (family.clone(), continuous);
            let held = self
                .entries
                .get(&key)
                .filter(|held| held.day == day && now.saturating_duration_since(held.at) < FRESH)
                .and_then(|held| held.rows.get());
            let rows = if let Some(held) = held {
                held
            } else {
                let mut ids = HashSet::new();
                let mut rows: Vec<_> = match fetch(&family.request(continuous, false)) {
                    Ok(details) => details
                        .into_iter()
                        .filter_map(|d| family.listing(d, continuous, day, false))
                        .filter(|s| ids.insert(s.con_id))
                        .collect(),
                    Err(error) => {
                        // An unavailable CONTFUT is not a reason to fabricate
                        // one or skip the separately listed dated contracts.
                        let product_specific = matches!(
                            error,
                            Error::Refused {
                                code: 200 | 321 | 354,
                                ..
                            }
                        );
                        failure = Some(error);
                        if product_specific {
                            continue;
                        }
                        break;
                    }
                };
                rows.sort_by_key(|s| {
                    let expiry = s
                        .future
                        .as_ref()
                        .and_then(|f| f.expiry.or_else(|| f.month.map(|m| m * 100 + 31)));
                    (expiry.unwrap_or(u32::MAX), s.con_id)
                });
                if rows.is_empty() {
                    continue;
                }
                if self.entries.len() >= 2 * MAX_FAMILIES
                    && !self.entries.contains_key(&key)
                    && let Some(old) = self
                        .entries
                        .iter()
                        .filter(|(_, e)| !e.rows.is_pinned())
                        .min_by_key(|(_, e)| (e.rows.is_resident(), e.at))
                        .map(|(k, _)| k.clone())
                {
                    self.entries.remove(&old);
                }
                let rows = Arc::new(rows);
                let bytes = size_of::<(Family, bool, Entry)>()
                    + key.0.root.capacity()
                    + key.0.exchange.capacity()
                    + key.0.currency.capacity();
                let held = keep_rows(&self.pool, bytes, rows.clone());
                self.entries.insert(
                    key,
                    Entry {
                        at: now,
                        day,
                        rows: held,
                    },
                );
                rows
            };
            results.extend(
                rows.iter()
                    .filter(|s| {
                        dated.is_none_or(|q| {
                            s.future
                                .as_ref()
                                .is_some_and(|f| q.matches_listing(&s.ticker, f))
                        })
                    })
                    .cloned(),
            );
        }
        if results.is_empty()
            && let Some(error) = failure
        {
            return Err(error);
        }
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ibkr_listing::future_query;

    fn row(
        root: &str,
        ticker: &str,
        id: i32,
        month: &str,
        expiry: &str,
        continuous: bool,
    ) -> ContractDetails {
        let family = Family::from(future_query(root).unwrap());
        let mut contract = family.request(continuous, false);
        contract.contract_id = id;
        contract.local_symbol = ticker.to_owned();
        contract.last_trade_date_or_contract_month = expiry.parse().ok();
        ContractDetails {
            contract,
            contract_month: month.parse().ok(),
            real_expiration_date: expiry.parse().ok(),
            long_name: "A futures contract".to_owned(),
            ..ContractDetails::default()
        }
    }

    #[test]
    fn unlisted_shortcuts_require_a_broker_venue_and_preserve_the_dated_query() {
        let text = "FDXSH2027";
        assert!(future_query(text).is_none());
        let root = ibkr_listing::dated_root(text).unwrap();
        assert_eq!(root, "FDXS");
        let family = Family::new(root, "EUREX", "EUR");
        let mut broker = family.request(false, false);
        assert_eq!(Family::from_listing(&broker, root), Some(family.clone()));
        assert_eq!(Family::from_listing(&broker, "DAX"), None);
        broker.security_type = Some(SecurityType::Stock);
        assert_eq!(Family::from_listing(&broker, root), None);
        let mut cache = Cache::default();
        let found = cache
            .search(
                &family,
                family.parse(text),
                Instant::now(),
                20261228,
                |request| {
                    assert_eq!(request.exchange.to_string(), "EUREX");
                    assert_eq!(request.currency.to_string(), "EUR");
                    let dated = |ticker: &str, id, month: &str| {
                        let mut contract = request.clone();
                        contract.local_symbol = ticker.to_owned();
                        contract.contract_id = id;
                        ContractDetails {
                            contract,
                            contract_month: month.parse().ok(),
                            ..ContractDetails::default()
                        }
                    };
                    Ok(vec![
                        dated("FDXSH7", 201, "202703"),
                        dated("FDXSM7", 202, "202706"),
                    ])
                },
            )
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].ticker, "FDXSH7");
        assert_eq!(cache.known_families("fdxs"), [family]);
    }

    #[test]
    fn one_pair_of_metadata_requests_supplies_the_continuous_series_and_all_live_months() {
        let mut cache = Cache::default();
        let family = Family::from(future_query("MES").unwrap());
        let now = Instant::now();
        let mut requests = 0;
        let found = cache
            .search(&family, None, now, 20261228, |request| {
                requests += 1;
                assert_eq!(request.symbol.to_string(), "MES");
                assert_eq!(request.exchange.to_string(), "CME");
                assert!(!request.include_expired);
                assert!(request.last_trade_date_or_contract_month.is_none());
                if request.security_type == Some(SecurityType::ContinuousFuture) {
                    return Ok(vec![row("MES", "MESH7", 101, "202703", "20270319", true)]);
                }
                assert_eq!(request.security_type, Some(SecurityType::Future));
                Ok(vec![
                    row("MES", "MESM7", 102, "202706", "20270617", false),
                    row("MES", "MESZ6", 100, "202612", "20261218", false),
                    row("MES", "MESH7", 101, "202703", "20270319", false),
                    row("MES", "MESH7", 101, "202703", "20270319", false),
                    row("ES", "ESH7", 800, "202703", "20270319", false),
                ])
            })
            .unwrap();
        assert_eq!(requests, 2);
        assert_eq!(
            found.iter().map(|s| s.ticker.as_str()).collect::<Vec<_>>(),
            ["MES", "MESH7", "MESM7"]
        );
        assert_eq!(found[0].kind, Kind::ContinuousFuture);
        assert_eq!(found[1].kind, Kind::Future);
        assert_eq!(found[0].con_id, found[1].con_id);
        assert_eq!(found[2].future.as_ref().unwrap().expiry, Some(20270617));
        for text in ["MESH7", "/MESH27", "MESH2027", "MESZ2028"] {
            let rows = cache
                .search(&family, future_query(text), now, 20261228, |_| {
                    panic!("chain fetched twice")
                })
                .unwrap();
            if text == "MESZ2028" {
                assert!(rows.is_empty());
            } else {
                assert_eq!(rows, [found[1].clone()]);
            }
        }
    }

    #[test]
    fn exact_contract_only_fetches_dated_listings_and_matches_delivery_even_if_expiry_is_earlier() {
        let mut cache = Cache::default();
        let query = future_query("CLF2027").unwrap();
        let now = Instant::now();
        let mut requests = 0;
        let fetch = |request: &Contract| {
            assert_eq!(request.security_type, Some(SecurityType::Future));
            Ok(vec![row("CL", "CLF7", 71, "202701", "20261221", false)])
        };
        for (time, day, length) in [
            (now, 20261210, 1),
            (now, 20261210, 1),
            (now + FRESH, 20261210, 1),
            (now + FRESH, 20261222, 0),
        ] {
            let results = cache
                .search(&query.into(), Some(query), time, day, |request| {
                    requests += 1;
                    fetch(request)
                })
                .unwrap();
            assert_eq!(results.len(), length);
        }
        assert_eq!(requests, 3);
    }

    #[test]
    fn a_refused_continuous_product_neither_hides_months_nor_fabricates_an_alias() {
        let mut cache = Cache::default();
        let root = Family::from(future_query("ES").unwrap());
        let now = Instant::now();
        let first = cache
            .search(&root, None, now, 20261228, |request| {
                if request.security_type == Some(SecurityType::ContinuousFuture) {
                    Err(Error::Refused {
                        code: 200,
                        message: String::new(),
                    })
                } else {
                    Ok(vec![row("ES", "ESH7", 100, "202703", "20270319", false)])
                }
            })
            .unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].kind, Kind::Future);
        let second = cache
            .search(&root, None, now, 20261228, |request| {
                assert_eq!(request.security_type, Some(SecurityType::ContinuousFuture));
                Ok(vec![row("ES", "ESH7", 100, "202703", "20270319", true)])
            })
            .unwrap();
        assert_eq!(second.len(), 2);
        assert_eq!(second[0].kind, Kind::ContinuousFuture);
    }

    #[test]
    fn a_family_is_reloaded_on_eviction_and_after_the_trading_day_changes() {
        let pool = Budget::new(8192);
        let mut cache = Cache {
            pool: pool.clone(),
            ..Default::default()
        };
        let family = Family::from(future_query("MES").unwrap());
        let now = Instant::now();
        let search = |cache: &mut Cache, day, id| {
            cache
                .search(&family, future_query("MESH7"), now, day, |_| {
                    Ok(vec![row("MES", "MESH7", id, "202703", "20270319", false)])
                })
                .unwrap()[0]
                .con_id
        };
        assert_eq!(search(&mut cache, 20261228, 1), 1);
        assert_eq!(search(&mut cache, 20261228, 2), 1);
        assert_eq!(search(&mut cache, 20261229, 3), 3);
        let _pressure = pool.keep(
            local_charts_market_core::cache::Class::Parsed,
            8192,
            Arc::new("pressure"),
        );
        assert!(cache.known_families("MES").is_empty());
        assert_eq!(search(&mut cache, 20261229, 4), 4);
    }
}
