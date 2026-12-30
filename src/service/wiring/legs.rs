//! A formula's legs are read as a chart reads them: through the series cache, each on the schedule
//! of its own venue. A leg is never a formula, so this does not come back round.

use local_charts_market::error::ProviderError;
use local_charts_market::ports::legs::Legs;
use local_charts_market::venue::candles::CandleRequest;
use local_charts_market_core::market::quote::SourceQuote;
use local_charts_market_core::{Kline, VenueSymbol};

pub struct AppLegs;

impl Legs for AppLegs {
    fn candles(&self, request: &CandleRequest<'_>) -> Result<Vec<Kline>, ProviderError> {
        crate::service::fetch_candles(request)
    }

    fn own_quote(&self, symbol: &VenueSymbol) -> Result<Option<SourceQuote>, ProviderError> {
        super::venues().custom.quote(symbol.as_str())
    }

    fn inherit(&self) -> Box<dyn Fn() + Send + Sync> {
        let budget = crate::service::work_queue::pass_on_budget_leave();
        let served = crate::service::served::pass_on();
        Box::new(move || {
            budget();
            served();
        })
    }
}
