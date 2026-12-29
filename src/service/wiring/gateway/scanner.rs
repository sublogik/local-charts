//! One snapshot of a US scanner. IB sends contracts, not quote fields. Release the
//! subscription before asking for any historical data or company names.
use super::{TwsGateway, bars, lookup, wire_error};
use ibapi::contracts::{SecurityType, TagValue};
use ibapi::scanner::ScannerSubscription;
use ibapi::subscriptions::SubscriptionItem;
use local_charts_market::ports::gateway::Error;
use local_charts_market_core::DataSource;
use local_charts_market_core::screener::{Candidate, Cap, Filters, Interval, Metric, Preset};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

pub(in crate::service::wiring) fn code(preset: Preset) -> &'static str {
    match preset {
        Preset::OneMonth => "SCAN_histPerfRatio1m_DESC",
        Preset::ThreeMonths | Preset::Tight => "SCAN_histPerfRatio3m_DESC",
        Preset::SixMonths | Preset::Pullback => "SCAN_histPerfRatio6m_DESC",
        Preset::Leaders => "HIGH_VS_52W_HL",
        Preset::Gap => "HIGH_OPEN_GAP",
        Preset::Oversold => "TOP_PERC_LOSE",
        Preset::Volume | Preset::Breakout => "HOT_BY_VOLUME",
        Preset::Liquid => "MOST_ACTIVE_AVG_USD",
    }
}

pub(in crate::service::wiring) fn spec(
    preset: Preset,
    filters: Filters,
    scan: &str,
) -> ScannerSubscription {
    let mut sub = ScannerSubscription {
        number_of_rows: Some(50),
        location_code: Some("STK.US.MAJOR".into()),
        above_price: filters
            .rule(preset, Metric::Price)
            .and_then(|r| r.floor())
            .filter(|n| *n > 0.),
        stock_type_filter: Some("CORP".into()),
        ..ScannerSubscription::new("STK", scan)
    };
    let mut add = |tag: &str, n: f64| {
        sub.filter_options.push(TagValue {
            tag: tag.to_owned(),
            value: n.to_string(),
        })
    };
    if let Some(floor) = filters
        .rule(preset, Metric::MarketCap)
        .and_then(|r| r.floor())
        .filter(|n| n.is_finite() && *n > 0.)
    {
        add("marketCapAbove1e6", floor);
    }
    let mut monthly_returns = BTreeMap::<u16, f64>::new();
    for (id, rule) in filters.active(preset) {
        if id == Metric::Return
            && rule.interval != Interval::Week
            && matches!(rule.period, 1 | 3 | 6)
            && let Some(gain) = rule.floor().filter(|n| n.is_finite())
        {
            monthly_returns
                .entry(rule.period)
                .and_modify(|current| *current = current.max(gain))
                .or_insert(gain);
        }
    }
    for (period, gain) in monthly_returns {
        add(&format!("histPerfRatio{period}mAbove"), gain);
    }
    sub
}

impl TwsGateway {
    pub(in crate::service) fn stock_scan(
        &self,
        preset: Preset,
        filters: Filters,
    ) -> Result<Vec<Candidate>, Error> {
        let found = self.snapshot(preset, filters.clone(), code(preset))?;
        // Outside the opening session HIGH_OPEN_GAP can be empty. Daily opens
        // and previous closes are always checked again on the same basis locally.
        if found.is_empty() && matches!(preset, Preset::Gap | Preset::Breakout | Preset::Volume) {
            return self.snapshot(preset, filters, "TOP_PERC_GAIN");
        }
        Ok(found)
    }

    pub(in crate::service) fn stock_name(&self, symbol: &str) -> Option<String> {
        let ticker = symbol.replace('.', " ");
        lookup::details(self, &ticker, &bars::contract(&ticker)).map(|d| d.name)
    }

    fn snapshot(
        &self,
        preset: Preset,
        filters: Filters,
        scan: &str,
    ) -> Result<Vec<Candidate>, Error> {
        let cap_floor = filters
            .rule(preset, Metric::MarketCap)
            .and_then(|r| r.floor())
            .filter(|n| n.is_finite() && *n > 0.);
        let spec = spec(preset, filters, scan);
        let (subscription, _count) = self.dispatch(super::Kind::Scan, |client| {
            client.scanner_subscription(&spec)
        })?;
        let stop = Instant::now() + Duration::from_secs(12);
        let cap = cap_floor.map_or(Cap::Unknown, Cap::AtLeast);
        while let Some(left) = stop.checked_duration_since(Instant::now()) {
            match subscription.next_timeout(left) {
                Some(Ok(SubscriptionItem::Data(rows))) => {
                    let mut seen = std::collections::HashSet::new();
                    return Ok(rows
                        .into_iter()
                        .filter_map(|row| {
                            let c = row.contract;
                            if c.security_type != Some(SecurityType::Stock) || c.currency != "USD" {
                                return None;
                            }
                            let ticker = DataSource::Ibkr.display_symbol(&c.symbol.to_string());
                            if ticker.is_empty() || !seen.insert(ticker.clone()) {
                                return None;
                            }
                            Some(Candidate {
                                ticker,
                                cap,
                                name: String::new(),
                            })
                        })
                        .take(50)
                        .collect());
                }
                Some(Ok(SubscriptionItem::Notice(note))) => {
                    if note.code == 165 && note.message.to_lowercase().contains("no items") {
                        return Ok(Vec::new());
                    }
                    if note.code != 165 && note.is_error() {
                        return Err(self.meter.refused(note.code, note.message));
                    }
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Err(self.meter.record(wire_error(e, || self.address()))),
                None => break,
            }
        }
        Err(Error::TimedOut)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broker_filters_use_market_cap_in_millions_and_match_the_period() {
        let preset = Preset::ThreeMonths;
        let sub = spec(preset, preset.defaults(), code(preset));
        let filters = &sub.filter_options;
        assert_eq!(sub.number_of_rows, Some(50));
        assert_eq!(sub.above_price, Some(2.0));
        assert_eq!(filters.len(), 2);
        assert_eq!(filters[0].tag, "marketCapAbove1e6");
        assert_eq!(filters[0].value, "300");
        assert_eq!(filters[1].tag, "histPerfRatio3mAbove");
        assert_eq!(filters[1].value, "50");
    }

    #[test]
    fn weekly_return_filters_never_send_monthly_scanner_tags() {
        use local_charts_market_core::screener::{Comparison, Rule};

        for period in [1, 3, 6, 12] {
            let preset = Preset::Liquid;
            let mut filters = preset.defaults();
            let weekly = Rule {
                interval: Interval::Week,
                comparison: Comparison::AtLeast,
                value: 10.0,
                upper: 50.0,
                period,
            };
            assert!(filters.set(preset, Metric::Return, Some(weekly)));
            let sub = spec(preset, filters, code(preset));
            assert!(
                !sub.filter_options
                    .iter()
                    .any(|tv| tv.tag.starts_with("histPerfRatio")),
                "{period}W should not emit monthly IBKR tag: {:?}",
                sub.filter_options
            );
        }
    }

    #[test]
    fn monthly_return_tags_are_order_independent_and_ignore_weekly_siblings() {
        use local_charts_market_core::screener::{Comparison, Rule};

        let preset = Preset::Liquid;
        let weekly = Rule {
            interval: Interval::Week,
            comparison: Comparison::AtLeast,
            value: 10.0,
            upper: 50.0,
            period: 1,
        };
        let three_months = Rule {
            interval: Interval::Day,
            comparison: Comparison::AtLeast,
            value: 20.0,
            upper: 80.0,
            period: 3,
        };
        let one_month = Rule {
            interval: Interval::Day,
            comparison: Comparison::Between,
            value: 5.0,
            upper: 30.0,
            period: 1,
        };
        let six_months = Rule {
            interval: Interval::Day,
            comparison: Comparison::Above,
            value: 40.0,
            upper: 100.0,
            period: 6,
        };
        let twelve_months = Rule {
            interval: Interval::Day,
            comparison: Comparison::AtLeast,
            value: 15.0,
            upper: 100.0,
            period: 12,
        };
        let capped_month = Rule {
            interval: Interval::Day,
            comparison: Comparison::AtMost,
            value: 12.0,
            upper: 50.0,
            period: 1,
        };

        let tags = |filters: Filters| -> Vec<(String, String)> {
            spec(preset, filters, code(preset))
                .filter_options
                .into_iter()
                .map(|tv| (tv.tag, tv.value))
                .collect()
        };

        // Weekly primary + monthly repeat sends only the monthly IBKR tag.
        let mut weekly_first = preset.defaults();
        assert!(weekly_first.edit(preset, Metric::Return, None, Some(weekly)));
        assert!(weekly_first.edit(preset, Metric::Return, None, Some(three_months)));

        // Swapping order (monthly primary + weekly repeat) produces identical tags.
        let mut monthly_first = preset.defaults();
        assert!(monthly_first.edit(preset, Metric::Return, None, Some(three_months)));
        assert!(monthly_first.edit(preset, Metric::Return, None, Some(weekly)));

        // Removing the primary weekly rule keeps identical outbound tags.
        let mut after_delete = weekly_first.clone();
        assert!(after_delete.edit(
            preset,
            Metric::Return,
            Some(weekly.field(Metric::Return)),
            None
        ));

        let expected = vec![
            ("marketCapAbove1e6".to_owned(), "300".to_owned()),
            ("histPerfRatio3mAbove".to_owned(), "20".to_owned()),
        ];
        assert_eq!(tags(weekly_first), expected);
        assert_eq!(tags(monthly_first), expected);
        assert_eq!(tags(after_delete), expected);

        // Multiple monthly rules in reverse order emit deterministically sorted 1m, 3m, 6m tags;
        // unsupported periods (12M) and ceiling-only rules (AtMost) emit none.
        let mut multi = preset.defaults();
        assert!(multi.edit(preset, Metric::Return, None, Some(six_months)));
        assert!(multi.edit(preset, Metric::Return, None, Some(twelve_months)));
        assert!(multi.edit(preset, Metric::Return, None, Some(three_months)));
        assert!(multi.edit(preset, Metric::Return, None, Some(one_month)));
        assert!(multi.edit(preset, Metric::Return, None, Some(weekly)));
        assert_eq!(
            tags(multi),
            vec![
                ("marketCapAbove1e6".to_owned(), "300".to_owned()),
                ("histPerfRatio1mAbove".to_owned(), "5".to_owned()),
                ("histPerfRatio3mAbove".to_owned(), "20".to_owned()),
                ("histPerfRatio6mAbove".to_owned(), "40".to_owned()),
            ]
        );

        let mut ceiling = preset.defaults();
        assert!(ceiling.set(preset, Metric::Return, Some(capped_month)));
        assert_eq!(
            tags(ceiling),
            vec![("marketCapAbove1e6".to_owned(), "300".to_owned())]
        );
    }

    #[test]
    fn market_cap_tag_only_emits_for_floor_comparisons() {
        use local_charts_market_core::screener::{Comparison, Rule};

        let preset = Preset::Liquid;
        for (comparison, expects_tag) in [
            (Comparison::AtLeast, true),
            (Comparison::Above, true),
            (Comparison::Between, true),
            (Comparison::AtMost, false),
            (Comparison::Below, false),
        ] {
            let mut filters = preset.defaults();
            let rule = Rule {
                comparison,
                value: 300.0,
                upper: 900.0,
                ..Metric::MarketCap.suggested(preset)
            };
            assert!(filters.set(preset, Metric::MarketCap, Some(rule)));
            let sub = spec(preset, filters, code(preset));
            let has_cap = sub
                .filter_options
                .iter()
                .any(|tv| tv.tag == "marketCapAbove1e6");
            assert_eq!(has_cap, expects_tag, "{comparison:?}");
        }
    }
}
