//! Pure parsers for every Tier A keyless and Tier B optional-key benchmark data source.
//! All dates are normalized to UTC Gregorian day numbers (`calendar::days_from_civil`), and all
//! non-finite or missing values (e.g. `"."`, `"null"`, `NaN`) are cleanly discarded.

use super::FetchError;
use crate::model::panel::benchmarks::{DataPoint, SeriesHistory};
use local_charts_market_core::calendar::days_from_civil;
use serde_json::Value;

const DAY_SECS: i64 = 86_400;

/// Parses `YYYY-MM-DD` (or `YYYY-MM-DDTHH:MM:SS...`) into a UTC day number.
pub fn parse_iso_day(text: &str) -> Option<i64> {
    let date_part = text.trim().split(['T', ' ']).next()?;
    let mut parts = date_part.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    if !(1900..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year.into(), month.into(), day.into()))
}

/// Parses `MM/DD/YYYY` (USDA AMS LMR format) into a UTC day number.
pub fn parse_us_day(text: &str) -> Option<i64> {
    let mut parts = text.trim().split('/');
    let month: u32 = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    let year: i32 = parts.next()?.parse().ok()?;
    if !(1900..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    Some(days_from_civil(year.into(), month.into(), day.into()))
}

/// Parses `YYYY-MM` (FAO monthly CSV format) as the 1st of that month.
pub fn parse_year_month(text: &str) -> Option<i64> {
    let trimmed = text.trim();
    if trimmed.len() >= 10
        && let Some(day) = parse_iso_day(trimmed)
    {
        return Some(day);
    }
    let mut parts = trimmed.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    if !(1900..=2100).contains(&year) || !(1..=12).contains(&month) {
        return None;
    }
    Some(days_from_civil(year.into(), month.into(), 1))
}

fn parse_finite(raw: &Value) -> Option<f64> {
    match raw {
        Value::Number(n) => n.as_f64().filter(|v| v.is_finite()),
        Value::String(s) => {
            let clean = s.trim().replace([',', '$', '%'], "");
            if clean.is_empty() || clean == "." || clean.eq_ignore_ascii_case("nan") {
                return None;
            }
            clean.parse::<f64>().ok().filter(|v| v.is_finite())
        }
        _ => None,
    }
}

/// Parses Yahoo Finance v8 `/v8/finance/chart/{symbol}?range=max&interval=1d` JSON.
pub fn parse_yahoo_chart(body: &str, fetched_at_ms: i64) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let result = root
        .get("chart")
        .and_then(|c| c.get("result"))
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| FetchError::Parse("missing chart.result".into()))?;
    let timestamps = result
        .get("timestamp")
        .and_then(|t| t.as_array())
        .ok_or_else(|| FetchError::Parse("missing timestamp array".into()))?;
    let closes = result
        .get("indicators")
        .and_then(|i| i.get("quote"))
        .and_then(|q| q.as_array())
        .and_then(|arr| arr.first())
        .and_then(|q| q.get("close"))
        .and_then(|c| c.as_array())
        .ok_or_else(|| FetchError::Parse("missing close array".into()))?;

    let mut pts = Vec::with_capacity(timestamps.len().min(closes.len()));
    for (ts, cl) in timestamps.iter().zip(closes.iter()) {
        if let (Some(sec), Some(val)) = (ts.as_i64(), parse_finite(cl)) {
            pts.push(DataPoint {
                day: sec.div_euclid(DAY_SECS),
                value: val,
            });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty Yahoo bar series".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses U.S. BLS Public Data API v1 JSON response for a given `series_id`.
pub fn parse_bls_v1(
    body: &str,
    series_id: &str,
    fetched_at_ms: i64,
) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    if root.get("status").and_then(|s| s.as_str()) == Some("REQUEST_NOT_PROCESSED") {
        return Err(FetchError::RateLimited);
    }
    let series_arr = root
        .get("Results")
        .and_then(|r| r.get("series"))
        .and_then(|s| s.as_array())
        .ok_or_else(|| FetchError::Parse("missing Results.series".into()))?;
    let target = series_arr
        .iter()
        .find(|s| s.get("seriesID").and_then(|id| id.as_str()) == Some(series_id))
        .or_else(|| series_arr.first())
        .ok_or_else(|| FetchError::Parse("BLS series not found".into()))?;
    let data = target
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| FetchError::Parse("missing BLS data array".into()))?;

    let mut pts = Vec::with_capacity(data.len());
    for obs in data {
        let Some(year) = obs
            .get("year")
            .and_then(|y| y.as_str())
            .and_then(|y| y.parse::<i32>().ok())
        else {
            continue;
        };
        let Some(period) = obs.get("period").and_then(|p| p.as_str()) else {
            continue;
        };
        let Some(month_str) = period.strip_prefix('M') else {
            continue;
        };
        let Ok(month) = month_str.parse::<u32>() else {
            continue;
        };
        if !(1..=12).contains(&month) {
            continue;
        }
        let Some(val) = obs.get("value").and_then(parse_finite) else {
            continue;
        };
        pts.push(DataPoint {
            day: days_from_civil(year.into(), month.into(), 1),
            value: val,
        });
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty BLS observations".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses Bank of Canada Valet JSON (`/valet/observations/group/BCPI_WEEKLY/json` or single series).
pub fn parse_boc_valet(
    body: &str,
    series_id: &str,
    fetched_at_ms: i64,
) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let observations = root
        .get("observations")
        .and_then(|o| o.as_array())
        .ok_or_else(|| FetchError::Parse("missing Valet observations".into()))?;
    let mut pts = Vec::with_capacity(observations.len());
    for row in observations {
        let Some(day) = row.get("d").and_then(|d| d.as_str()).and_then(parse_iso_day) else {
            continue;
        };
        let val = row
            .get(series_id)
            .and_then(|entry| entry.get("v").or(Some(entry)))
            .and_then(parse_finite);
        if let Some(value) = val {
            pts.push(DataPoint { day, value });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse(format!(
            "no Valet points for {series_id}"
        )));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses USDA AMS LMR Datamart JSON (`services/v1.1/reports/{2453,2498,2993}`).
pub fn parse_usda_lmr(
    body: &str,
    field: &str,
    fetched_at_ms: i64,
) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let rows = root
        .get("results")
        .and_then(|r| r.as_array())
        .or_else(|| root.as_array())
        .ok_or_else(|| FetchError::Parse("missing USDA results".into()))?;
    let mut pts = Vec::with_capacity(rows.len());
    for row in rows {
        let date_str = row
            .get("report_date")
            .or_else(|| row.get("published_date"))
            .and_then(|d| d.as_str());
        let Some(day) = date_str.and_then(|d| parse_us_day(d).or_else(|| parse_iso_day(d))) else {
            continue;
        };
        // Boxed Beef Choice cutout rows have `grade` or `cutout_type`; prefer Choice when present.
        if let Some(grade) = row.get("grade").and_then(|g| g.as_str())
            && !grade.eq_ignore_ascii_case("Choice")
        {
            continue;
        }
        let val = row
            .get(field)
            .or_else(|| row.get("choice_600_900"))
            .or_else(|| row.get("carcass_value"))
            .and_then(parse_finite);
        if let Some(value) = val {
            pts.push(DataPoint { day, value });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty USDA LMR series".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses FAO Food Price Index CSV (`food_price_indices_data.csv`).
pub fn parse_fao_csv(
    body: &str,
    column: &str,
    fetched_at_ms: i64,
) -> Result<SeriesHistory, FetchError> {
    let mut header_idx: Option<usize> = None;
    let mut pts = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if header_idx.is_none() {
            if cols.first().is_some_and(|c| c.eq_ignore_ascii_case("Date"))
                && let Some(pos) = cols
                    .iter()
                    .position(|c| c.eq_ignore_ascii_case(column) || c.contains(column))
            {
                header_idx = Some(pos);
            }
            continue;
        }
        let idx = header_idx.unwrap();
        let Some(day) = cols.first().and_then(|d| parse_year_month(d)) else {
            continue;
        };
        if let Some(raw_val) = cols.get(idx)
            && let Ok(value) = raw_val.parse::<f64>()
            && value.is_finite()
        {
            pts.push(DataPoint { day, value });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse(format!("FAO column '{column}' not found")));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses U.S. Treasury Daily Par Yield Curve XML feed for a named `<d:BC_*>` tag or derived
/// `SPREAD_2S10S` (10Y minus 2Y in basis points).
pub fn parse_treasury_xml(
    body: &str,
    field: &str,
    fetched_at_ms: i64,
) -> Result<SeriesHistory, FetchError> {
    let mut pts = Vec::new();
    for block in body.split("<m:properties>").skip(1) {
        let Some(end) = block.find("</m:properties>") else {
            continue;
        };
        let props = &block[..end];
        let Some(date_raw) = extract_xml_tag(props, "d:NEW_DATE") else {
            continue;
        };
        let Some(day) = parse_iso_day(date_raw) else {
            continue;
        };
        let value = if field == "SPREAD_2S10S" {
            let y10 = extract_xml_tag(props, "d:BC_10YEAR")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            let y2 = extract_xml_tag(props, "d:BC_2YEAR")
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite());
            match (y10, y2) {
                (Some(a), Some(b)) => Some((a - b) * 100.0),
                _ => None,
            }
        } else {
            let tag = format!("d:{field}");
            extract_xml_tag(props, &tag)
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|v| v.is_finite())
        };
        if let Some(value) = value {
            pts.push(DataPoint { day, value });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse(format!(
            "no Treasury XML observations for {field}"
        )));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

fn extract_xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open_prefix = format!("<{tag}");
    let start = xml.find(&open_prefix)?;
    let after_open = &xml[start + open_prefix.len()..];
    let gt = after_open.find('>')?;
    let content = &after_open[gt + 1..];
    let close = format!("</{tag}>");
    let end = content.find(&close)?;
    let text = content[..end].trim();
    (!text.is_empty()).then_some(text)
}

/// Parses DeFiLlama stablecoins total chart JSON (`stablecoins.llama.fi/stablecoincharts/all`).
pub fn parse_defillama_stablecoins(
    body: &str,
    fetched_at_ms: i64,
) -> Result<SeriesHistory, FetchError> {
    let arr: Vec<Value> =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let mut pts = Vec::with_capacity(arr.len());
    for item in &arr {
        let sec = item
            .get("date")
            .and_then(|d| d.as_i64().or_else(|| d.as_str()?.parse().ok()));
        let usd = item
            .get("totalCirculatingUSD")
            .and_then(|c| c.get("peggedUSD"))
            .and_then(parse_finite)
            .or_else(|| {
                item.get("totalCirculating")
                    .and_then(|c| c.get("peggedUSD"))
                    .and_then(parse_finite)
            });
        if let (Some(sec), Some(value)) = (sec, usd) {
            pts.push(DataPoint {
                day: sec.div_euclid(DAY_SECS),
                value,
            });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty DeFiLlama stablecoin data".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses DeFiLlama historical chain TVL JSON (`api.llama.fi/v2/historicalChainTvl`).
pub fn parse_defillama_tvl(body: &str, fetched_at_ms: i64) -> Result<SeriesHistory, FetchError> {
    let arr: Vec<Value> =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let mut pts = Vec::with_capacity(arr.len());
    for item in &arr {
        let sec = item.get("date").and_then(|d| d.as_i64());
        let tvl = item.get("tvl").and_then(parse_finite);
        if let (Some(sec), Some(value)) = (sec, tvl) {
            pts.push(DataPoint {
                day: sec.div_euclid(DAY_SECS),
                value,
            });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty DeFiLlama TVL data".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses Alternative.me Fear & Greed JSON (`api.alternative.me/fng/?limit=0`).
pub fn parse_alternative_fng(body: &str, fetched_at_ms: i64) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let data = root
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| FetchError::Parse("missing F&G data".into()))?;
    let mut pts = Vec::with_capacity(data.len());
    for item in data {
        let sec = item
            .get("timestamp")
            .and_then(|t| t.as_i64().or_else(|| t.as_str()?.parse().ok()));
        let val = item.get("value").and_then(parse_finite);
        if let (Some(sec), Some(value)) = (sec, val) {
            pts.push(DataPoint {
                day: sec.div_euclid(DAY_SECS),
                value,
            });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty F&G data".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses United Compute GPU Price Index JSON (`unitedcompute.ai/api/v1/index?history=daily`).
pub fn parse_united_compute(
    body: &str,
    gpu: &str,
    fetched_at_ms: i64,
) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let mut pts = Vec::new();
    let history = root
        .get("history")
        .and_then(|h| h.as_array())
        .or_else(|| root.get("data").and_then(|d| d.as_array()))
        .or_else(|| root.as_array());
    if let Some(arr) = history {
        for item in arr {
            let day = item
                .get("date")
                .or_else(|| item.get("timestamp"))
                .and_then(|d| {
                    d.as_str()
                        .and_then(parse_iso_day)
                        .or_else(|| d.as_i64().map(|s| s.div_euclid(DAY_SECS)))
                });
            let val = item
                .get(gpu)
                .or_else(|| item.get("prices").and_then(|p| p.get(gpu)))
                .or_else(|| item.get("price"))
                .and_then(parse_finite);
            if let (Some(day), Some(value)) = (day, val) {
                pts.push(DataPoint { day, value });
            }
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse(format!(
            "no United Compute observations for {gpu}"
        )));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses MemoryIndex.io JSON (`memoryindex.io/api/public/v1/prices` or `/history/{contract}`).
pub fn parse_memory_index(
    body: &str,
    contract: &str,
    fetched_at_ms: i64,
) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let mut pts = Vec::new();

    // Historical array response (`{"history": [{"date": "2026-12-01", "price": 5.42}, ...]}`).
    if let Some(arr) = root.get("history").and_then(|h| h.as_array()) {
        for item in arr {
            let day = item
                .get("date")
                .and_then(|d| d.as_str())
                .and_then(parse_iso_day);
            let val = item
                .get("price")
                .or_else(|| item.get("spot"))
                .or_else(|| item.get("value"))
                .and_then(parse_finite);
            if let (Some(day), Some(value)) = (day, val) {
                pts.push(DataPoint { day, value });
            }
        }
    }

    // Snapshot prices list (`{"prices": [{"id": "ddr5-16g", "price": 5.42, "updated": "2026-12-30"}]}`).
    if pts.is_empty()
        && let Some(items) = root
            .get("prices")
            .or_else(|| root.get("contracts"))
            .and_then(|p| p.as_array())
    {
        for item in items {
            let id = item
                .get("id")
                .or_else(|| item.get("contract"))
                .and_then(|v| v.as_str());
            if id != Some(contract) {
                continue;
            }
            let day = item
                .get("updated")
                .or_else(|| item.get("date"))
                .and_then(|d| d.as_str())
                .and_then(parse_iso_day)
                .unwrap_or_else(|| fetched_at_ms.div_euclid(86_400_000));
            if let Some(value) = item
                .get("price")
                .or_else(|| item.get("spot"))
                .and_then(parse_finite)
            {
                pts.push(DataPoint { day, value });
            }
        }
    }

    if pts.is_empty() {
        return Err(FetchError::Parse(format!(
            "MemoryIndex contract '{contract}' not found"
        )));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses official FRED API v2 JSON (`api.stlouisfed.org/fred/series/observations?...&file_type=json`).
/// NEVER parses or scrapes `fredgraph.csv`.
pub fn parse_fred_json(body: &str, fetched_at_ms: i64) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let obs = root
        .get("observations")
        .and_then(|o| o.as_array())
        .ok_or_else(|| FetchError::Parse("missing FRED observations".into()))?;
    let mut pts = Vec::with_capacity(obs.len());
    for row in obs {
        let Some(day) = row
            .get("date")
            .and_then(|d| d.as_str())
            .and_then(parse_iso_day)
        else {
            continue;
        };
        if let Some(value) = row.get("value").and_then(parse_finite) {
            pts.push(DataPoint { day, value });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty FRED observations".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses U.S. EIA API v2 JSON (`api.eia.gov/v2/...`).
pub fn parse_eia_v2(body: &str, fetched_at_ms: i64) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let data = root
        .get("response")
        .and_then(|r| r.get("data"))
        .and_then(|d| d.as_array())
        .ok_or_else(|| FetchError::Parse("missing EIA response.data".into()))?;
    let mut pts = Vec::with_capacity(data.len());
    for row in data {
        let Some(day) = row
            .get("period")
            .and_then(|d| d.as_str())
            .and_then(|p| parse_iso_day(p).or_else(|| parse_year_month(p)))
        else {
            continue;
        };
        if let Some(value) = row.get("value").and_then(parse_finite) {
            pts.push(DataPoint { day, value });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty EIA v2 observations".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}

/// Parses Ornn OCPI GPU transacted index JSON (`api.ornnai.com/api/gpu/...`).
pub fn parse_ornn_ocpi(body: &str, fetched_at_ms: i64) -> Result<SeriesHistory, FetchError> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| FetchError::Parse(e.to_string()))?;
    let rows = root
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| root.as_array())
        .ok_or_else(|| FetchError::Parse("missing Ornn data array".into()))?;
    let mut pts = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(day) = row
            .get("date")
            .or_else(|| row.get("timestamp"))
            .and_then(|d| d.as_str())
            .and_then(parse_iso_day)
        else {
            continue;
        };
        let val = row
            .get("price")
            .or_else(|| row.get("ocpi"))
            .or_else(|| row.get("value"))
            .and_then(parse_finite);
        if let Some(value) = val {
            pts.push(DataPoint { day, value });
        }
    }
    if pts.is_empty() {
        return Err(FetchError::Parse("empty Ornn OCPI observations".into()));
    }
    Ok(SeriesHistory::from_unsorted(pts, fetched_at_ms))
}
