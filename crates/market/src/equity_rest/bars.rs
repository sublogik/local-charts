use super::{Equities, encode_schwab_symbol, valid_ticker_for, wire};
use crate::candles::market_plan;
use crate::error::{ErrorKind, ProviderError};
use crate::kline_endpoint::{self, KlineEndpoint};
use crate::paging::{HistoryStart, Paging};
use crate::venue::candles::{CandleRequest, CandleSource};
use local_charts_market_core::market::bucket::{FoldPlan, Grid};
use local_charts_market_core::market::session::SessionMode;
use local_charts_market_core::{DataSource, Kline, Timeframe, VenueSymbol};
use std::time::Duration;

const DAY: i64 = 86_400_000;

struct History<'a, const MASSIVE: bool> {
    venue: &'a Equities<MASSIVE>,
    session: SessionMode,
}

impl<const MASSIVE: bool> KlineEndpoint for History<'_, MASSIVE> {
    const SOURCE: DataSource = Equities::<MASSIVE>::ID;
    const PAGING: Paging = Paging {
        page: 2_000,
        max_candles: 50_000,
        pause: Duration::ZERO,
        // Time windows are capped, and can be thin on either side of a holiday.
        history_start: HistoryStart::RollingWindow,
    };

    fn fold_plan(
        &self,
        symbol: &VenueSymbol,
        timeframe: Timeframe,
    ) -> Result<FoldPlan, ProviderError> {
        market_plan(symbol, timeframe)
    }

    fn page(
        &self,
        id: &str,
        base: Timeframe,
        limit: usize,
        before: Option<i64>,
    ) -> Result<Vec<Kline>, ProviderError> {
        if !valid_ticker_for(MASSIVE, id) {
            return Err(Equities::<MASSIVE>::error(ErrorKind::UnknownSymbol));
        }
        let end = before.unwrap_or_else(|| self.venue.clock.now_ms() + 1);
        if end <= 0 || limit == 0 {
            return Ok(Vec::new());
        }
        let is_stock = Self::SOURCE.is_stock(id);
        let grid = if is_stock {
            self.session.grid()
        } else {
            Self::SOURCE.market_grid(id)
        };
        let minutes = base.nominal_ms() / 60_000;
        let minutes_per_day = match grid {
            Grid::Globex => 1_380,
            Grid::Forex | Grid::Utc => 1_440,
            _ if self.session.is_regular() => 390,
            _ => 960,
        };
        let needed = if base.is_intraday() {
            (minutes * limit as i64 + minutes_per_day - 1) / minutes_per_day
        } else {
            limit as i64
        };
        let cap = if base.is_intraday() {
            if MASSIVE {
                // At most 34 full 24h days per 50,000 base bars in Massive's window, scaled by
                // bar width so 30m-based 1h-12h charts are not truncated at 34 days.
                (34 * minutes).min(365 * 10)
            } else if minutes == 1 {
                30
            } else {
                // Schwab accepts wider windows for coarser minute bars while keeping each page
                // wider than PAGING.page * base so RollingWindow does not stop early.
                (30 * minutes).min(270)
            }
        } else {
            365 * 10
        };
        let days = (needed * 7 / 5 + 5).min(cap);
        let start = end.saturating_sub(days * DAY).max(0);
        let url = if MASSIVE {
            let interval = if base.is_intraday() {
                format!("{minutes}/minute")
            } else {
                "1/day".to_owned()
            };
            format!(
                "https://api.massive.com/v2/aggs/ticker/{id}/range/{interval}/{start}/{}?adjusted=true&sort=desc&limit=50000",
                end - 1
            )
        } else {
            let (period, unit, freq) = if base.is_intraday() {
                ("day", "minute", minutes)
            } else {
                ("year", "daily", 1)
            };
            let extended = !is_stock || !self.session.is_regular();
            let encoded = encode_schwab_symbol(id);
            format!(
                "https://api.schwabapi.com/marketdata/v1/pricehistory?symbol={encoded}&periodType={period}&frequencyType={unit}&frequency={freq}&startDate={start}&endDate={}&needExtendedHoursData={extended}&needPreviousClose=false",
                end - 1
            )
        };
        let answer = self.venue.get(&url)?;
        wire::decode_on_grid(Self::SOURCE, &answer, base, grid, start, end)
    }
}

impl<const MASSIVE: bool> CandleSource for Equities<MASSIVE> {
    fn fetch_candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        let symbol = request.symbol.clone().for_timeframe(request.timeframe);
        let endpoint = History {
            venue: self,
            session: symbol.session(),
        };
        kline_endpoint::candles(
            &endpoint,
            self.clock.now_ms(),
            &CandleRequest {
                symbol: &symbol,
                ..*request
            },
        )
    }
}
