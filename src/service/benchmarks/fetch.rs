//! Live HTTP fetchers for Tier A keyless and Tier B optional-key benchmark sources.
//!
//! Every request flows through `service::net::http` so user proxy & DNS settings apply.
//! Optional BYO keys are read ONLY for their own provider and fail closed (`FetchError::KeyRequired`)
//! with zero network traffic when unconfigured.

use super::parsers;
use super::{FetchError, key_store};
use crate::model::panel::benchmarks::{
    BenchmarkSeries, DefiLlamaKind, OptionalProvider, SeriesHistory, SourceSpec, math,
};
use crate::service::net::http::{self, Retry};
use local_charts_market_core::calendar::civil_from_days;
use std::collections::BTreeMap;

const MAX_BODY_BYTES: u64 = 10 * 1024 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) LocalCharts/2.2";

fn map_http_err(err: http::Error) -> FetchError {
    match err {
        http::Error::Status(429) => FetchError::RateLimited,
        http::Error::Status(code) => FetchError::Status(code),
        http::Error::BodyTooLarge(n) => FetchError::Network(format!("body exceeds {n} bytes")),
        http::Error::Network(msg) => FetchError::Network(msg),
    }
}

/// Redacts raw secrets, percent-encoded secrets, and any `api_key=...` query parameter from
/// error strings before they can ever be stored or displayed in the UI.
pub(crate) fn redact_secret_text(text: &str, secret: &str) -> String {
    let mut out = text.to_owned();
    if !secret.is_empty() {
        out = out.replace(secret, "<redacted>");
        let encoded = percent_encode(secret);
        if encoded != secret {
            out = out.replace(&encoded, "<redacted>");
        }
    }
    redact_api_key_param(&out)
}

fn redact_api_key_param(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find("api_key=") {
        out.push_str(&rest[..idx]);
        out.push_str("api_key=<redacted>");
        let after = &rest[idx + "api_key=".len()..];
        let val_end = after
            .find(|c: char| c == '&' || c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']'))
            .unwrap_or(after.len());
        rest = &after[val_end..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn redact_error(err: FetchError, secret: &str) -> FetchError {
    match err {
        FetchError::Network(msg) => FetchError::Network(redact_secret_text(&msg, secret)),
        FetchError::Parse(msg) => FetchError::Parse(redact_secret_text(&msg, secret)),
        other => other,
    }
}

fn require_key(provider: OptionalProvider) -> Result<String, FetchError> {
    key_store(provider)
        .api_key()
        .filter(|k| !k.trim().is_empty())
        .ok_or(FetchError::KeyRequired(provider))
}

fn fetch_yahoo_symbol(symbol: &str, now_ms: i64) -> Result<SeriesHistory, FetchError> {
    let encoded = percent_encode(symbol);
    let url = format!(
        "https://query1.finance.yahoo.com/v8/finance/chart/{encoded}?range=max&interval=1d"
    );
    let body = http::get_text(&url, &[("User-Agent", USER_AGENT)], Retry::Transient)
        .map_err(map_http_err)?;
    parsers::parse_yahoo_chart(&body, now_ms)
}

pub fn fetch_series(series: &BenchmarkSeries, now_ms: i64) -> Result<SeriesHistory, FetchError> {
    match series.source {
        SourceSpec::Yahoo { symbol } => fetch_yahoo_symbol(symbol, now_ms),
        SourceSpec::YahooFormula { formula } => {
            let mut legs = BTreeMap::new();
            for &leg_sym in formula.legs() {
                let hist = fetch_yahoo_symbol(leg_sym, now_ms)?;
                legs.insert(leg_sym, hist);
            }
            math::evaluate_formula(formula, &legs, now_ms)
                .ok_or_else(|| FetchError::Parse("no overlapping dates for formula legs".into()))
        }
        SourceSpec::Bls { series_id } => {
            let (end_year, _, _) = civil_from_days(now_ms.div_euclid(86_400_000));
            // BLS v1 allows up to 10 years per keyless POST request.
            let start_year = end_year - 9;
            let payload = format!(
                r#"{{"seriesid":["{series_id}"],"startyear":"{start_year}","endyear":"{end_year}"}}"#
            );
            let raw = http::post_json_raw(
                "https://api.bls.gov/publicAPI/v1/timeseries/data/",
                &[("User-Agent", USER_AGENT)],
                &payload,
                MAX_BODY_BYTES,
            )
            .map_err(map_http_err)?;
            if raw.status == 429 {
                return Err(FetchError::RateLimited);
            }
            if raw.status >= 400 {
                return Err(FetchError::Status(raw.status));
            }
            parsers::parse_bls_v1(&raw.body, series_id, now_ms)
        }
        SourceSpec::BankOfCanada { series_id } => {
            let encoded = percent_encode(series_id);
            let url = format!(
                "https://www.bankofcanada.ca/valet/observations/{encoded}/json"
            );
            let body = http::get_text(&url, &[("User-Agent", USER_AGENT)], Retry::Transient)
                .map_err(map_http_err)?;
            parsers::parse_boc_valet(&body, series_id, now_ms)
        }
        SourceSpec::UsdaLmr { report_id, field } => {
            let url = format!(
                "https://mpr.datamart.ams.usda.gov/services/v1.1/reports/{report_id}?lastReports=250"
            );
            let body = http::get_text(&url, &[("User-Agent", USER_AGENT)], Retry::Transient)
                .map_err(map_http_err)?;
            parsers::parse_usda_lmr(&body, field, now_ms)
        }
        SourceSpec::FaoFood { column } => {
            let url = "https://www.fao.org/media/docs/worldfoodsituationlibraries/wfs-library/food_price_indices_data.csv";
            let body = http::get_text(url, &[("User-Agent", USER_AGENT)], Retry::Transient)
                .map_err(map_http_err)?;
            parsers::parse_fao_csv(&body, column, now_ms)
        }
        SourceSpec::UsTreasury { field } => {
            let (year, _, _) = civil_from_days(now_ms.div_euclid(86_400_000));
            let mut all_pts = Vec::new();
            // Fetch recent years (last 11 years for full 10Y depth) or current year fallback.
            for y in (year - 10)..=year {
                let url = format!(
                    "https://home.treasury.gov/resource-center/data-chart-center/interest-rates/pages/xml?data=daily_treasury_yield_curve&field_tdr_date_value={y}"
                );
                if let Ok(body) =
                    http::get_text(&url, &[("User-Agent", USER_AGENT)], Retry::Never)
                    && let Ok(parsed) = parsers::parse_treasury_xml(&body, field, now_ms)
                {
                    all_pts.extend(parsed.points);
                }
            }
            if all_pts.is_empty() {
                return Err(FetchError::Network(
                    "could not retrieve U.S. Treasury yield XML".into(),
                ));
            }
            Ok(SeriesHistory::from_unsorted(all_pts, now_ms))
        }
        SourceSpec::DefiLlama { kind } => match kind {
            DefiLlamaKind::StablecoinTotal => {
                let body = http::get_text(
                    "https://stablecoins.llama.fi/stablecoincharts/all",
                    &[("User-Agent", USER_AGENT)],
                    Retry::Transient,
                )
                .map_err(map_http_err)?;
                parsers::parse_defillama_stablecoins(&body, now_ms)
            }
            DefiLlamaKind::DefiTvl => {
                let body = http::get_text(
                    "https://api.llama.fi/v2/historicalChainTvl",
                    &[("User-Agent", USER_AGENT)],
                    Retry::Transient,
                )
                .map_err(map_http_err)?;
                parsers::parse_defillama_tvl(&body, now_ms)
            }
        },
        SourceSpec::AlternativeMeFng => {
            let body = http::get_text(
                "https://api.alternative.me/fng/?limit=0",
                &[("User-Agent", USER_AGENT)],
                Retry::Transient,
            )
            .map_err(map_http_err)?;
            parsers::parse_alternative_fng(&body, now_ms)
        }
        SourceSpec::UnitedCompute { gpu } => {
            let body = http::get_text(
                "https://unitedcompute.ai/api/v1/index?history=daily",
                &[("User-Agent", USER_AGENT)],
                Retry::Transient,
            )
            .map_err(map_http_err)?;
            parsers::parse_united_compute(&body, gpu, now_ms)
        }
        // --- Tier B: strictly fail-closed until local BYO key is configured ---
        SourceSpec::MemoryIndex { contract } => {
            let key = require_key(OptionalProvider::MemoryIndex)?;
            let auth = format!("Bearer {key}");
            let encoded = percent_encode(contract);
            let url = format!("https://memoryindex.io/api/v1/history/{encoded}");
            let body = http::get_text(
                &url,
                &[("User-Agent", USER_AGENT), ("Authorization", auth.as_str())],
                Retry::Never,
            )
            .map_err(|e| redact_error(map_http_err(e), &key))?;
            parsers::parse_memory_index(&body, contract, now_ms)
                .map_err(|e| redact_error(e, &key))
        }
        SourceSpec::FredApi { series_id } => {
            let key = require_key(OptionalProvider::Fred)?;
            // Official FRED API v2 JSON endpoint — NEVER scrapes fredgraph.csv.
            let url = format!(
                "https://api.stlouisfed.org/fred/series/observations?series_id={}&api_key={}&file_type=json",
                percent_encode(series_id),
                percent_encode(&key)
            );
            let body = http::get_text(&url, &[("User-Agent", USER_AGENT)], Retry::Never)
                .map_err(|e| redact_error(map_http_err(e), &key))?;
            parsers::parse_fred_json(&body, now_ms).map_err(|e| redact_error(e, &key))
        }
        SourceSpec::EiaV2 { route, series_id } => {
            let key = require_key(OptionalProvider::Eia)?;
            let url = format!(
                "https://api.eia.gov/v2/{route}/data/?api_key={}&frequency=weekly&data[0]=value&facets[series][]={}&sort[0][column]=period&sort[0][direction]=asc&length=1000",
                percent_encode(&key),
                percent_encode(series_id)
            );
            let body = http::get_text(&url, &[("User-Agent", USER_AGENT)], Retry::Never)
                .map_err(|e| redact_error(map_http_err(e), &key))?;
            parsers::parse_eia_v2(&body, now_ms).map_err(|e| redact_error(e, &key))
        }
        SourceSpec::OrnnOcpi { gpu } => {
            let key = require_key(OptionalProvider::Ornn)?;
            let auth = format!("Bearer {key}");
            let url = format!("https://api.ornnai.com/api/gpu/{}", percent_encode(gpu));
            let body = http::get_text(
                &url,
                &[("User-Agent", USER_AGENT), ("Authorization", auth.as_str())],
                Retry::Never,
            )
            .map_err(|e| redact_error(map_http_err(e), &key))?;
            parsers::parse_ornn_ocpi(&body, now_ms).map_err(|e| redact_error(e, &key))
        }
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}
