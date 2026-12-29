//! One run of a US scanner, with the codes and filters Trader Workstation is asked with.

use super::endpoint::Endpoint;
use super::{DesktopGateway, lookup};
use crate::service::wiring::gateway::{scan_code, scan_spec};
use local_charts_market::ports::gateway::Error;
use local_charts_market_core::screener::{Candidate, Cap, Filters, Metric, Preset};
use serde_json::json;
use std::collections::HashSet;

/// The most rows IBKR sends.
const MOST: usize = 50;

pub(super) fn scan(
    gateway: &DesktopGateway,
    preset: Preset,
    filters: Filters,
) -> Result<Vec<Candidate>, Error> {
    let found = run(gateway, preset, &filters, scan_code(preset))?;
    // As on Trader Workstation: outside the opening these can be empty.
    if found.is_empty() && matches!(preset, Preset::Gap | Preset::Breakout | Preset::Volume) {
        return run(gateway, preset, &filters, "TOP_PERC_GAIN");
    }
    Ok(found)
}

fn body(preset: Preset, filters: &Filters, code: &str) -> String {
    let spec = scan_spec(preset, filters.clone(), code);
    let mut wanted = Vec::new();
    if let Some(price) = spec.above_price {
        wanted.push(json!({"code": "priceAbove", "value": price}));
    }
    for filter in spec.filter_options {
        let value: serde_json::Value = filter
            .value
            .parse::<f64>()
            .map_or_else(|_| json!(filter.value), |value| json!(value));
        wanted.push(json!({"code": filter.tag, "value": value}));
    }
    json!({
        "instrument": "STK",
        "location": "STK.US.MAJOR",
        "type": code,
        "filter": wanted,
    })
    .to_string()
}

fn run(
    gateway: &DesktopGateway,
    preset: Preset,
    filters: &Filters,
    code: &str,
) -> Result<Vec<Candidate>, Error> {
    let ask = Endpoint::Scan {
        body: body(preset, filters, code),
    };
    let answer = match gateway.queue.ask(ask, "") {
        Err(Error::Refused { code: 162, .. }) => return Ok(Vec::new()),
        answer => answer?,
    };
    let rows = answer["contracts"]
        .as_array()
        .ok_or_else(|| Error::Malformed("contracts".to_owned()))?;
    let found: Vec<(i64, &str, &str)> = rows
        .iter()
        .filter(|row| row["sec_type"] == "STK")
        .filter_map(|row| {
            let conid = lookup::whole(&row["con_id"])?;
            let name = row["company_name"].as_str().unwrap_or_default();
            Some((conid, row["symbol"].as_str()?, name))
        })
        .take(MOST)
        .collect();
    if found.is_empty() {
        return Ok(Vec::new());
    }
    // Trader Workstation leaves funds out itself. Here their type says what they are.
    let conids: Vec<i64> = found.iter().map(|(conid, ..)| *conid).collect();
    let about = gateway.definitions(&conids, "")?;
    let floor = filters
        .rule(preset, Metric::MarketCap)
        .and_then(|rule| rule.floor())
        .filter(|floor| floor.is_finite() && *floor > 0.0);
    let cap = floor.map_or(Cap::Unknown, Cap::AtLeast);
    let mut seen = HashSet::new();
    Ok(found
        .into_iter()
        .filter(|(conid, ..)| about.get(conid).is_none_or(|about| !about.fund))
        .filter_map(|(_, symbol, name)| {
            let ticker = lookup::display(symbol);
            gateway.contracts.remember_name(symbol, name);
            (!ticker.is_empty() && seen.insert(ticker.clone())).then(|| Candidate {
                ticker,
                cap,
                name: String::new(),
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scan_names_the_same_filters_as_trader_workstations() {
        let preset = Preset::ThreeMonths;
        let body = body(preset, &preset.defaults(), scan_code(preset));
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            body,
            json!({
                "instrument": "STK",
                "location": "STK.US.MAJOR",
                "type": "SCAN_histPerfRatio3m_DESC",
                "filter": [
                    {"code": "priceAbove", "value": 2.0},
                    {"code": "marketCapAbove1e6", "value": 300.0},
                    {"code": "histPerfRatio3mAbove", "value": 50.0},
                ],
            })
        );
    }
}
