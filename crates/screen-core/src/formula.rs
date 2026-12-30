use crate::Factor::{self, *};

/// Trailing twelve months, with balances at the end of the period.
#[derive(Clone, Copy, Default, Debug)]
pub struct Statement {
    pub shares: Option<f64>,
    pub diluted_eps: Option<f64>,
    pub revenue: Option<f64>,
    pub equity: Option<f64>,
    pub assets: Option<f64>,
    pub gross_profit: Option<f64>,
    pub operating_income: Option<f64>,
    pub net_income: Option<f64>,
    pub ebitda: Option<f64>,
    pub operating_cash_flow: Option<f64>,
    pub free_cash_flow: Option<f64>,
    /// Total distributions, a positive expense.
    pub dividends_paid: Option<f64>,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Quote {
    pub last: Option<f64>,
    pub previous_close: Option<f64>,
    pub open: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub volume: Option<f64>,
    /// Mean over prior full sessions, excluding the current one.
    pub average_volume: Option<f64>,
    pub pre_market: Option<f64>,
    pub after_hours: Option<f64>,
    /// Regular dividends per share over the past twelve months.
    pub dividends_per_share: Option<f64>,
    /// Prior closes at 1W, 1M, 3M, 6M, 1Y, 3Y and 5Y, as in Performance::anchors.
    pub anchors: [Option<f64>; 7],
    pub previous_year_close: Option<f64>,
}

/// Use one listing, currency and split basis. Resolve fiscal periods, corporate
/// actions and share classes first. Leave a field absent if it cannot be put
/// on that basis (including an unknown ADR conversion).
#[derive(Clone, Copy, Default, Debug)]
pub struct Inputs {
    pub quote: Quote,
    pub current: Statement,
    /// Same fiscal period one year earlier. Never substitute an adjacent quarter.
    pub year_ago: Statement,
}

fn positive(x: Option<f64>) -> Option<f64> {
    x.filter(|v| v.is_finite() && *v > 0.)
}

fn nonnegative(x: Option<f64>) -> Option<f64> {
    x.filter(|v| v.is_finite() && *v >= 0.)
}

fn percent(value: Option<f64>, base: Option<f64>) -> Option<f64> {
    Some(value? / positive(base)? * 100.)
}

/// A zero or negative base cannot establish a growth rate.
pub fn growth(recent: f64, previous: f64) -> Option<f64> {
    let base = positive(Some(previous))?;
    let value = (recent - base) * 100. / base;
    value.is_finite().then_some(value)
}

impl Inputs {
    /// Calculate in f64, round once on entry to a column. Other factors (e.g.
    /// live bid/ask or studies) are supplied directly through Table::add.
    pub fn value(&self, factor: Factor) -> f32 {
        let x = self.calculate(factor).unwrap_or(f64::NAN) as f32;
        if factor.valid(x) { x } else { f32::NAN }
    }

    fn calculate(&self, factor: Factor) -> Option<f64> {
        let q = &self.quote;
        let s = &self.current;
        let prior = &self.year_ago;
        let price = positive(q.last);
        let cap = || positive(Some(price? * positive(s.shares)?));
        let change = |end, start| growth(positive(end)?, positive(start)?);
        let performance = |index: usize| change(price, q.anchors[index]);
        match factor {
            Last => price,
            Open => positive(q.open),
            High => positive(q.high),
            Low => positive(q.low),
            PreviousClose => positive(q.previous_close),
            Volume => nonnegative(q.volume),
            AverageVolume => nonnegative(q.average_volume),
            Change => change(price, q.previous_close),
            Gap => change(q.open, q.previous_close),
            PreChange => change(q.pre_market, q.previous_close),
            PostChange => change(q.after_hours, price),
            Range if q.high? >= q.low? => change(q.high, q.low),
            DollarVolume => Some(price? * nonnegative(q.volume)?),
            RelativeVolume => Some(nonnegative(q.volume)? / positive(q.average_volume)?),
            Return1Week => performance(0),
            Return1Month => performance(1),
            Return3Month => performance(2),
            Return6Month => performance(3),
            Return1Year => performance(4),
            Return3Year => performance(5),
            Return5Year => performance(6),
            YearToDate => change(price, q.previous_year_close),

            MarketCap => cap(),
            PriceToEarnings => Some(price? / positive(s.diluted_eps)?),
            PriceToBook => Some(cap()? / positive(s.equity)?),
            PriceToSales => Some(cap()? / positive(s.revenue)?),
            PriceToCashFlow => Some(cap()? / positive(s.operating_cash_flow)?),
            DividendYield => percent(nonnegative(q.dividends_per_share), price),
            PayoutRatio => percent(nonnegative(s.dividends_paid), s.net_income),
            RevenueGrowth => growth(s.revenue?, prior.revenue?),
            EarningsGrowth => growth(s.net_income?, prior.net_income?),
            EpsGrowth => growth(s.diluted_eps?, prior.diluted_eps?),
            GrossMargin => percent(s.gross_profit, s.revenue),
            OperatingMargin => percent(s.operating_income, s.revenue),
            NetMargin => percent(s.net_income, s.revenue),
            EbitdaMargin => percent(s.ebitda, s.revenue),
            FreeCashFlowMargin => percent(s.free_cash_flow, s.revenue),
            ReturnOnEquity => percent(s.net_income, Some((s.equity? + prior.equity?) / 2.)),
            ReturnOnAssets => percent(s.net_income, Some((s.assets? + prior.assets?) / 2.)),
            EarningsYield => percent(s.diluted_eps, price),
            FreeCashFlowYield => percent(s.free_cash_flow, cap()),
            Revenue => s.revenue,
            GrossProfit => s.gross_profit,
            OperatingIncome => s.operating_income,
            NetIncome => s.net_income,
            EpsDiluted => s.diluted_eps,
            SharesOutstanding => positive(s.shares),
            Equity => s.equity,
            TotalAssets => s.assets,
            OperatingCashFlow => s.operating_cash_flow,
            FreeCashFlow => s.free_cash_flow,
            Ebitda => s.ebitda,
            DividendsPaid => nonnegative(s.dividends_paid),
            DividendsPerShare => nonnegative(q.dividends_per_share),
            _ => None,
        }
    }
}
