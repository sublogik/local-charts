//! Single junction with company events and filings. Only the host may resolve a listing.
//! Quotes, expected dates and reported figures are separate inputs.
use super::appearance::Field;
use degenview_fundamentals::{
    Day, MetricId, Payment, Snapshot, ValuationId, ValuationInput, valuation,
};

// Persist names rather than offsets in the provider's metric registry. The two
// common fields EPS and Shares already have short names in the first group.
macro_rules! reported {
    ($($name:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Deserialize, serde::Serialize)]
        pub(crate) enum Reported { $($name),+ }
        impl Reported {
            pub const ALL: &'static [Self] = &[$(Self::$name),+];
            pub fn metric(self) -> MetricId {
                match self { $(Self::$name => MetricId::$name),+ }
            }
        }
    }
}

reported! {
    Revenue, CostOfRevenue, GrossProfit, ResearchAndDevelopment, SellingGeneralAdmin,
    OperatingExpenses, OperatingIncome, DepreciationAmortization, Ebitda, PretaxIncome,
    IncomeTax, NetIncome, EpsDiluted, DilutedShares, NetInterestIncome, NoninterestIncome,
    CreditLossProvision, NoninterestExpense, PremiumsEarned, NetInvestmentIncome, ClaimsAndBenefits,
    TotalAssets, Cash, Receivables, Inventory, CurrentAssets, NonCurrentAssets, Loans, Deposits,
    TotalLiabilities, CurrentLiabilities, ShortTermDebt, LongTermDebt, TotalDebt, Equity, RetainedEarnings,
    OperatingCashFlow, InvestingCashFlow, FinancingCashFlow, CapitalExpenditure, FreeCashFlow,
    DividendsPaid, ShareRepurchases, NetChangeInCash, DividendsPerShare, BookValuePerShare,
    EbitdaMargin, GrossMargin, OperatingMargin, NetMargin, FreeCashFlowMargin, ReturnOnEquity,
    ReturnOnAssets, CurrentRatio, QuickRatio, DebtToEquity, DebtToAssets, LiabilitiesToAssets,
    AssetTurnover, PayoutRatio,
}

impl Reported {
    pub fn label(self) -> &'static str {
        crate::ui::fundamentals::labels::metric(self.metric())
    }

    pub fn percent(self) -> bool {
        self.metric().unit() == degenview_fundamentals::MetricUnit::Percent
    }

    pub fn text(self, value: f64) -> String {
        crate::ui::fundamentals::figures::metric(self.metric(), value)
    }
}

pub(crate) fn uses_company(field: Field) -> bool {
    matches!(
        field,
        Field::MarketCap
            | Field::Pe
            | Field::Pb
            | Field::Ps
            | Field::Pcf
            | Field::Eps
            | Field::Shares
            | Field::Earnings
            | Field::Dividend
            | Field::ExDate
            | Field::Yield
            | Field::Reported(_)
            | Field::Ev
            | Field::EvToEbitda
            | Field::EarningsYield
            | Field::FcfYield
    )
}

pub(crate) struct Company<'a> {
    pub snapshot: &'a Snapshot,
    pub today: Day,
    pub price: Option<(f64, &'a str)>,
    /// Calendar dates only. A filing's publication date is never a forecast.
    pub expected: Option<Day>,
}

impl<'a> Company<'a> {
    pub fn filings(&self) -> Option<&'a degenview_fundamentals::CompanyFilings> {
        self.snapshot
            .filings
            .data
            .as_ref()
            .map(|d| d.value.as_ref())
    }
    pub fn facts(&self) -> Option<&'a degenview_fundamentals::CompanyFacts> {
        self.snapshot.facts.data.as_ref().map(|d| d.value.as_ref())
    }
    pub fn name(&self) -> Option<&'a str> {
        Some(&self.filings()?.name)
    }
    pub fn industry(&self) -> Option<&'a str> {
        Some(&self.filings()?.industry.as_ref()?.1)
    }
    pub fn has_facts(&self) -> bool {
        self.facts().is_some()
    }
    pub fn has_report(&self) -> bool {
        self.filings().is_some_and(|f| {
            f.latest_report().is_some()
                || f.filings
                    .iter()
                    .any(|f| f.form == "8-K" && f.items.iter().any(|i| i == "2.02"))
        })
    }
    pub fn has_upcoming(&self) -> bool {
        self.forecast().is_some() || self.dividends().is_some_and(|d| d.next.is_some())
    }
    pub fn forecast(&self) -> Option<Day> {
        self.expected.filter(|day| *day >= self.today)
    }
    pub fn dividends(&self) -> Option<degenview_fundamentals::DividendSummary> {
        let actions = &self.snapshot.actions.data.as_ref()?.value;
        (!actions.dividends.is_empty()).then(|| actions.dividend_summary(self.today))
    }
    /// Marks on many rows need only the known date. Building a dividend
    /// summary for every one would also price and group all its past payments.
    pub fn next_ex_date(&self) -> Option<Day> {
        self.snapshot
            .actions
            .data
            .as_ref()?
            .value
            .dividends
            .iter()
            .map(|d| d.ex_date)
            .filter(|day| *day > self.today)
            .min()
    }

    /// Only match announcements to reports when there was a filing today.
    /// An old 8-K paired with a new 10-Q is still the old announcement.
    pub fn reported_today(&self) -> bool {
        use crate::model::chart::events::new_york;
        let Some(filings) = self.filings() else {
            return false;
        };
        if filings
            .filings
            .iter()
            .map(|f| f.accepted_ms)
            .max()
            .is_none_or(|latest| new_york(latest).0 < self.today)
        {
            return false;
        }
        self.reports()
            .first()
            .is_some_and(|report| new_york(report.public_ms()).0 == self.today)
    }

    pub fn has_dividends(&self) -> bool {
        self.snapshot
            .actions
            .data
            .as_ref()
            .is_some_and(|d| !d.value.dividends.is_empty())
    }
    pub fn reports(&self) -> Vec<degenview_fundamentals::ResultsRelease> {
        self.filings().map_or_else(Vec::new, |f| f.results())
    }

    pub fn notices(&self) -> impl Iterator<Item = &'a degenview_fundamentals::Filing> {
        self.filings()
            .into_iter()
            .flat_map(|c| &c.filings)
            .filter(|f| f.filed <= self.today)
            .take(3)
    }

    pub fn valuations(&self) -> degenview_fundamentals::Valuation {
        let Some((facts, filings)) = self.facts().zip(self.filings()) else {
            return Vec::new();
        };
        valuation(&ValuationInput {
            facts,
            filings,
            actions: self
                .snapshot
                .actions
                .data
                .as_ref()
                .map(|d| d.value.as_ref()),
            price: self.price,
            today: self.today,
        })
    }

    pub fn figure(&self, field: Field) -> Option<f64> {
        let actions = self.snapshot.actions.data.as_ref().map(|d| &*d.value);
        match field {
            Field::Earnings => {
                return self
                    .expected
                    .filter(|d| *d >= self.today)
                    .map(|d| f64::from(d.epoch_days()));
            }
            Field::ExDate => {
                return Some(f64::from(
                    actions?
                        .dividend_summary(self.today)
                        .next?
                        .ex_date
                        .epoch_days(),
                ));
            }
            Field::Dividend => {
                let last = actions?.dividend_summary(self.today).last?;
                return match &last.payment {
                    Payment::Cash { amount, .. } => Some(*amount),
                    Payment::Stock { .. } => None,
                };
            }
            _ => {}
        }
        let facts = &self.snapshot.facts.data.as_ref()?.value;
        let latest = |id| facts.latest(id).map(|v| v.value());
        let wanted = match field {
            Field::Reported(metric) => return latest(metric.metric()),
            Field::Ev => ValuationId::EnterpriseValue,
            Field::EvToEbitda => ValuationId::EvToEbitda,
            Field::EarningsYield => ValuationId::EarningsYield,
            Field::FcfYield => ValuationId::FreeCashFlowYield,
            Field::Eps => return latest(MetricId::EpsBasic),
            Field::Shares => return latest(MetricId::SharesOutstanding),
            Field::Pe => ValuationId::PriceToEarnings,
            Field::Ps => ValuationId::PriceToSales,
            Field::Pb => ValuationId::PriceToBook,
            Field::Yield => ValuationId::DividendYield,
            Field::MarketCap | Field::Pcf => ValuationId::MarketCap,
            _ => return None,
        };
        let values = self.valuations();
        let value = values.into_iter().find(|(id, _)| *id == wanted)?.1.ok()?;
        if field == Field::Pcf {
            let cash = latest(MetricId::OperatingCashFlow)?;
            return (cash > 0.0).then_some(value / cash);
        }
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_reported_figure_is_available_once() {
        let mut metrics: Vec<_> = Reported::ALL.iter().map(|field| field.metric()).collect();
        metrics.extend([MetricId::EpsBasic, MetricId::SharesOutstanding]);
        assert_eq!(metrics.len(), MetricId::ALL.len());
        for metric in MetricId::ALL {
            assert!(metrics.contains(metric), "{metric:?}");
        }
    }
}
