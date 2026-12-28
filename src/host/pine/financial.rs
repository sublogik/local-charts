//! Adapter from an already verified, in-memory company snapshot to Pine. A
//! script cannot choose a remote symbol, issue a request or see credentials.

use degenview_fundamentals::{
    CompanyFacts, MetricId, MetricUnit, Observation, PeriodKind, Snapshot,
};
use local_charts_pine::runtime::financial::{Company, Financials, Period, Publication, Series};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Reuse immutable datasets across frames. Fetch completion, a corrected
/// filing or loss of reliable split history invalidates financial readers.
fn same_slot<T>(a: &degenview_fundamentals::Slot<T>, b: &degenview_fundamentals::Slot<T>) -> bool {
    a.error.is_some() == b.error.is_some()
        && match (&a.data, &b.data) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.fetched_at_ms == b.fetched_at_ms && std::sync::Arc::ptr_eq(&a.value, &b.value)
            }
            _ => false,
        }
}

pub(super) fn same(a: &Snapshot, b: &Snapshot) -> bool {
    same_slot(&a.facts, &b.facts)
        && same_slot(&a.filings, &b.filings)
        && same_slot(&a.actions, &b.actions)
}

pub(crate) fn needed(source: &str) -> bool {
    [
        "request.financial",
        "syminfo.shares_outstanding_total",
        "syminfo.industry",
    ]
    .iter()
    .any(|name| source.contains(name))
}

#[derive(Debug)]
struct Metric {
    id: MetricId,
    series: [OnceLock<Series>; 4],
}

#[derive(Debug)]
struct Statements {
    data: Snapshot,
    metrics: HashMap<&'static str, Metric>,
    /// Only compare a quoted share with ordinary shares, never a receipt.
    domestic: bool,
}

/// Shared handles to the snapshots, no provider calls. Index only the metrics
/// actually used by a script, once per fiscal period across the snapshot.
pub(crate) fn from_snapshot(snapshot: &Snapshot) -> Financials {
    if snapshot.facts.data.is_none() && snapshot.filings.data.is_none() {
        return Financials::default();
    }
    Financials::new(Statements::from(snapshot))
}

impl From<&Snapshot> for Statements {
    fn from(snapshot: &Snapshot) -> Self {
        let domestic = snapshot
            .filings
            .data
            .as_ref()
            .and_then(|data| data.value.latest_report())
            .is_some_and(|filing| {
                matches!(filing.form.as_str(), "10-Q" | "10-K" | "10-Q/A" | "10-K/A")
            });
        let metrics = MetricId::ALL
            .iter()
            .filter_map(|&id| {
                Some((
                    id.pine_id()?,
                    Metric {
                        id,
                        series: Default::default(),
                    },
                ))
            })
            .collect();
        Statements {
            data: snapshot.clone(),
            metrics,
            domestic,
        }
    }
}

fn kind(period: Period) -> PeriodKind {
    match period {
        Period::Quarter => PeriodKind::Quarter,
        Period::HalfYear => PeriodKind::HalfYear,
        Period::Year => PeriodKind::Year,
        Period::Trailing => PeriodKind::TrailingTwelveMonths,
    }
}

/// SEC monetary quantities are denominated in the reported currency. A
/// missing currency or an unavailable conversion must not silently label
/// another currency's values as the chart's. Share counts remain usable.
fn compatible(id: MetricId, facts: &CompanyFacts, currency: &str) -> bool {
    match id.unit() {
        MetricUnit::Money | MetricUnit::MoneyPerShare => {
            facts.currency.as_deref().is_some_and(|unit| {
                unit.len() == 3
                    && unit.bytes().all(|c| c.is_ascii_alphabetic())
                    && unit.eq_ignore_ascii_case(currency)
            })
        }
        MetricUnit::Shares | MetricUnit::Percent | MetricUnit::Times => true,
    }
}

fn publications(observations: Vec<Observation>) -> Series {
    let mut values = Vec::with_capacity(observations.len());
    for row in observations {
        let first = Publication {
            start_ms: row.start.midnight_utc_ms(),
            end_ms: row.end.midnight_utc_ms(),
            public_ms: row.first.public_ms,
            value: row.first.value,
        };
        values.push(first);
        // Repeated comparative columns are not fresh observations. Never use
        // latest.value at first.public_ms, including for derived TTM values.
        if row.latest.public_ms > first.public_ms && row.latest.value != first.value {
            values.push(Publication {
                value: row.latest.value,
                public_ms: row.latest.public_ms,
                ..first
            });
        }
    }
    Series::new(values)
}

impl Company for Statements {
    fn series(&self, id: &str, period: Period, currency: &str) -> Option<&Series> {
        let id = if id == "TOTAL_EQUITY" {
            "SHRHLDRS_EQUITY"
        } else {
            id
        };
        let metric = self.metrics.get(id)?;
        let facts = &self.data.facts.data.as_ref()?.value;
        if !compatible(metric.id, facts, currency) {
            return None;
        }
        Some(
            metric.series[period as usize]
                .get_or_init(|| publications(facts.series(metric.id, kind(period)))),
        )
    }

    fn industry(&self, as_of_ms: i64) -> Option<&str> {
        // An issuer's present SIC description has no dated history. It is
        // known from this snapshot only. Do not fill earlier bars with it.
        let filings = self.data.filings.data.as_ref()?;
        if filings.fetched_at_ms > as_of_ms || filings.fetched_at_ms <= 0 {
            return None;
        }
        let label = filings.value.industry.as_ref()?.1.trim();
        (!label.is_empty()).then_some(label)
    }

    fn comparable(&self, from_ms: i64, through_ms: i64) -> bool {
        let Some(actions) = &self.data.actions.data else {
            return false;
        };
        let Some(filings) = &self.data.filings.data else {
            return false;
        };
        // Historical prices can be split-adjusted to a later basis. Only
        // publish multiples on a basis we have already observed. Do not use
        // future splits, future issuer classifications or guessed ADR ratios.
        self.domestic
            && filings.fetched_at_ms > 0
            && filings.fetched_at_ms <= through_ms
            && actions.fetched_at_ms > 0
            && actions.fetched_at_ms <= through_ms
            && self.data.actions.error.is_none()
            && self.data.filings.error.is_none()
            && !actions
                .value
                .splits
                .iter()
                .any(|s| (from_ms..=through_ms).contains(&s.ex_date.midnight_utc_ms()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use degenview_fundamentals::{Cik, CompanyFilings, Dataset, Day, Reported, Slot, testing};
    use std::sync::Arc;

    fn slot<T>(value: T, at: i64) -> Slot<T> {
        Slot {
            data: Some(Dataset {
                value: Arc::new(value),
                fetched_at_ms: at,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn provider_ids_periods_and_units_use_the_snapshot_once() {
        let facts = testing::annual_facts(&[
            ("Revenues", &[(2022, 80.), (2023, 100.)]),
            ("NetIncomeLoss", &[(2022, 6.), (2023, 10.)]),
        ]);
        let year = facts.series(MetricId::Revenue, PeriodKind::Year);
        let first = year[0].first.public_ms;
        let next = year[1].first.public_ms;
        let data = Statements::from(&Snapshot {
            facts: slot(facts.clone(), next + 1),
            ..Default::default()
        });
        let revenue = data.series("TOTAL_REVENUE", Period::Year, "USD").unwrap();
        assert!(revenue.as_of(first - 1).is_none());
        assert_eq!(revenue.as_of(next - 1).unwrap().value, 80.);
        assert_eq!(revenue.as_of(next).unwrap().value, 100.);
        assert!(std::ptr::eq(
            revenue,
            data.series("TOTAL_REVENUE", Period::Year, "USD").unwrap()
        ));
        assert!(data.series("TOTAL_REVENUE", Period::Year, "EUR").is_none());
        assert!(
            data.series("FLOAT_SHARES_OUTSTANDING", Period::Quarter, "USD")
                .is_none()
        );
        assert!(data.series("FCFF", Period::Year, "USD").is_none());
        assert!(
            data.series("TOTAL_REVENUE", Period::Quarter, "USD")
                .unwrap()
                .as_of(next)
                .is_none()
        );
        let ids = [
            "TOTAL_SHARES_OUTSTANDING",
            "FREE_CASH_FLOW",
            "TOTAL_REVENUE",
            "EARNINGS_PER_SHARE_DILUTED",
            "BOOK_VALUE_PER_SHARE",
            "TOTAL_DEBT",
            "TOTAL_EQUITY",
            "TOTAL_CURRENT_ASSETS",
            "TOTAL_CURRENT_LIABILITIES",
            "NET_INCOME",
            "FREE_CASH_FLOW_MARGIN",
        ];
        for id in ids {
            assert!(data.series(id, Period::Year, "USD").is_some(), "{id}");
        }
        let mut missing = facts;
        missing.currency = None;
        assert!(!compatible(MetricId::Revenue, &missing, "USD"));
        assert!(compatible(MetricId::SharesOutstanding, &missing, "USD"));
    }

    #[test]
    fn no_filing_before_its_own_acceptance_and_no_backfilled_sic() {
        let end: Day = "2024-03-31".parse().unwrap();
        let report = |at: Day, value| Reported {
            public_ms: at.midnight_utc_ms() + 123,
            filed: at,
            value,
            form: "10-Q".into(),
            accession: "demo".into(),
        };
        let first = report(end.plus(30), 7.);
        let latest = report(end.plus(85), 9.);
        let published = first.public_ms;
        let revised = latest.public_ms;
        let reader = publications(vec![Observation {
            start: end.plus(-90),
            end,
            first,
            latest,
            fiscal_year: 2024,
            fiscal_part: Some(1),
            derived: false,
            approximate: false,
            concept: None,
        }]);
        assert_eq!(reader.as_of(published - 1), None);
        assert_eq!(reader.as_of(published).unwrap().value, 7.);
        assert_eq!(reader.as_of(revised - 1).unwrap().value, 7.);
        assert_eq!(reader.as_of(revised).unwrap().value, 9.);
        let view = Statements::from(&Snapshot {
            filings: slot(
                CompanyFilings {
                    cik: Cik::new(17),
                    name: "Synthetic".into(),
                    industry: Some(("1111".into(), "Machinery".into())),
                    filings: vec![],
                },
                revised,
            ),
            ..Default::default()
        });
        assert!(view.industry(revised - 1).is_none());
        assert_eq!(view.industry(revised), Some("Machinery"));
        assert!(!view.comparable(published, revised));
    }
}
