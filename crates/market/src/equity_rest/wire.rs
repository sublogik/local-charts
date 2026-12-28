//! The two HTTPS feeds have different envelopes and field spellings, but use
//! Unix milliseconds and the same open/high/low/close/volume semantics.
use crate::candles::normalize;
use crate::error::{ErrorKind, ProviderError};
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::market::session;
#[cfg(test)]
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Kline, Timeframe};
use serde::Deserialize;

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    empty: bool,
    #[serde(default, rename = "resultsCount")]
    count: Option<u64>,
    #[serde(default, alias = "results")]
    candles: Option<Vec<Bar>>,
}

#[derive(Deserialize)]
struct Bar {
    #[serde(alias = "t")]
    datetime: i64,
    #[serde(alias = "o")]
    open: f64,
    #[serde(alias = "h")]
    high: f64,
    #[serde(alias = "l")]
    low: f64,
    #[serde(alias = "c")]
    close: f64,
    #[serde(default, alias = "v")]
    volume: Option<f64>,
}

pub(super) fn check_status(source: DataSource, status: &str) -> Result<(), ProviderError> {
    let kind = match status {
        "OK" | "DELAYED" => return Ok(()),
        "NOT_AUTHORIZED" => ErrorKind::NotInPlan,
        "UNAUTHORIZED" => ErrorKind::Unauthorized,
        "RATE_LIMITED" => ErrorKind::RateLimited,
        _ => ErrorKind::Refused(None),
    };
    Err(ProviderError::new(source, kind))
}

#[cfg(test)]
pub(super) fn decode(
    source: DataSource,
    body: &str,
    base: Timeframe,
    hours: SessionMode,
    start: i64,
    end: i64,
) -> Result<Vec<Kline>, ProviderError> {
    decode_on_grid(source, body, base, hours.grid(), start, end)
}

pub(super) fn decode_on_grid(
    source: DataSource,
    body: &str,
    base: Timeframe,
    grid: Grid,
    start: i64,
    end: i64,
) -> Result<Vec<Kline>, ProviderError> {
    // API errors occasionally echo the input. Never include the body or its fields
    // when reporting a rejected or malformed response.
    let malformed = || ProviderError::malformed(source, "OHLCV");
    let data: Envelope = serde_json::from_str(body).map_err(|_| malformed())?;
    if let Some(ref status) = data.status {
        check_status(source, status)?;
    }
    let Some(bars) = data.candles else {
        return if data.empty || data.count == Some(0) {
            Ok(Vec::new())
        } else {
            Err(malformed())
        };
    };
    let mut rows = Vec::with_capacity(bars.len());
    for bar in bars {
        let open_time = if base.is_intraday() {
            bar.datetime
        } else {
            // Both services stamp the date inside its UTC day. US equity folds
            // expect midnight UTC, including when local daylight saving changes.
            session::bar_day(bar.datetime)
                .checked_mul(86_400_000)
                .ok_or_else(malformed)?
        };
        if !(start..end).contains(&open_time)
            || (base.is_intraday() && !grid.is_market_open(open_time))
        {
            continue;
        }
        let volume = match bar.volume {
            Some(v) if v.is_finite() && v >= 0.0 => v,
            Some(_) => return Err(malformed()),
            None => f64::NAN,
        };
        if ![bar.open, bar.high, bar.low, bar.close]
            .iter()
            .all(|v| v.is_finite())
            || bar.low <= 0.0
            || !(bar.low..=bar.high).contains(&bar.open)
            || !(bar.low..=bar.high).contains(&bar.close)
        {
            return Err(malformed());
        }
        rows.push(Kline {
            open_time,
            close_time: open_time
                .checked_add(base.nominal_ms() - 1)
                .ok_or_else(malformed)?,
            open: bar.open,
            high: bar.high,
            low: bar.low,
            close: bar.close,
            volume,
        });
    }
    Ok(normalize(rows))
}
