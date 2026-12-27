//! Stable, append-only field numbers in saved screens. The source of each
//! measurement is the same filing or valuation that appears in Stock Details.
use degenview_fundamentals::{MetricId, MetricUnit, PeriodKind, ValuationId};
use local_charts_market_core::screener::Metric;
pub const FIELDS: &[MetricId] = &[
    MetricId::Revenue,
    MetricId::CostOfRevenue,
    MetricId::GrossProfit,
    MetricId::ResearchAndDevelopment,
    MetricId::SellingGeneralAdmin,
    MetricId::OperatingExpenses,
    MetricId::OperatingIncome,
    MetricId::DepreciationAmortization,
    MetricId::Ebitda,
    MetricId::PretaxIncome,
    MetricId::IncomeTax,
    MetricId::NetIncome,
    MetricId::EpsBasic,
    MetricId::EpsDiluted,
    MetricId::DilutedShares,
    MetricId::NetInterestIncome,
    MetricId::NoninterestIncome,
    MetricId::CreditLossProvision,
    MetricId::NoninterestExpense,
    MetricId::PremiumsEarned,
    MetricId::NetInvestmentIncome,
    MetricId::ClaimsAndBenefits,
    MetricId::TotalAssets,
    MetricId::Cash,
    MetricId::Receivables,
    MetricId::Inventory,
    MetricId::CurrentAssets,
    MetricId::NonCurrentAssets,
    MetricId::Loans,
    MetricId::Deposits,
    MetricId::TotalLiabilities,
    MetricId::CurrentLiabilities,
    MetricId::ShortTermDebt,
    MetricId::LongTermDebt,
    MetricId::TotalDebt,
    MetricId::Equity,
    MetricId::RetainedEarnings,
    MetricId::SharesOutstanding,
    MetricId::OperatingCashFlow,
    MetricId::InvestingCashFlow,
    MetricId::FinancingCashFlow,
    MetricId::CapitalExpenditure,
    MetricId::FreeCashFlow,
    MetricId::DividendsPaid,
    MetricId::ShareRepurchases,
    MetricId::NetChangeInCash,
    MetricId::DividendsPerShare,
    MetricId::BookValuePerShare,
    MetricId::EbitdaMargin,
    MetricId::GrossMargin,
    MetricId::OperatingMargin,
    MetricId::NetMargin,
    MetricId::FreeCashFlowMargin,
    MetricId::ReturnOnEquity,
    MetricId::ReturnOnAssets,
    MetricId::CurrentRatio,
    MetricId::QuickRatio,
    MetricId::DebtToEquity,
    MetricId::DebtToAssets,
    MetricId::LiabilitiesToAssets,
    MetricId::AssetTurnover,
    MetricId::PayoutRatio,
];
pub fn all() -> impl Iterator<Item = Metric> {
    (0..FIELDS.len() as u8)
        .flat_map(|i| [Metric::Report(i), Metric::Growth(i)])
        .chain((0..ValuationId::ALL.len() as u8).map(Metric::Valuation))
}
pub fn field(id: u8) -> Option<MetricId> {
    FIELDS.get(id as usize).copied()
}
pub fn valuation(id: u8) -> Option<ValuationId> {
    ValuationId::ALL.get(id as usize).copied()
}
pub fn period(index: u16) -> Option<PeriodKind> {
    match index {
        1 => Some(PeriodKind::Year),
        2 => Some(PeriodKind::Quarter),
        3 => Some(PeriodKind::HalfYear),
        4 => Some(PeriodKind::TrailingTwelveMonths),
        _ => None,
    }
}
pub fn unit(id: Metric) -> Option<MetricUnit> {
    Some(match id {
        Metric::Report(i) => field(i)?.unit(),
        Metric::Growth(_) => MetricUnit::Percent,
        Metric::Valuation(i) => match valuation(i)? {
            ValuationId::MarketCap | ValuationId::EnterpriseValue => MetricUnit::Money,
            ValuationId::DividendYield
            | ValuationId::EarningsYield
            | ValuationId::FreeCashFlowYield => MetricUnit::Percent,
            _ => MetricUnit::Times,
        },
        _ => return None,
    })
}
pub fn alias(id: Metric) -> &'static str {
    match id {
        Metric::Report(i) | Metric::Growth(i) => match field(i) {
            Some(MetricId::EpsDiluted) => "eps diluted earnings per share",
            Some(MetricId::EpsBasic) => "eps basic earnings per share",
            Some(MetricId::FreeCashFlow) => "fcf free cash flow",
            Some(MetricId::ReturnOnEquity) => "roe",
            Some(MetricId::ReturnOnAssets) => "roa",
            Some(MetricId::ResearchAndDevelopment) => "r&d",
            _ => "",
        },
        Metric::Valuation(i) => match valuation(i) {
            Some(ValuationId::PriceToEarnings) => "pe p/e",
            Some(ValuationId::PriceToBook) => "pb p/b",
            Some(ValuationId::PriceToSales) => "ps p/s",
            Some(ValuationId::EvToEbitda) => "ev/ebitda",
            Some(ValuationId::FreeCashFlowYield) => "fcf yield",
            _ => "",
        },
        _ => "",
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reporting_fields_are_supported_and_stable() {
        let all = FIELDS.iter().collect::<std::collections::HashSet<_>>();
        assert_eq!(FIELDS.len(), all.len());
        assert!(MetricId::ALL.iter().all(|k| all.contains(k)));
        for id in super::all() {
            let p = local_charts_market_core::screener::Preset::Liquid;
            assert!(id.valid(id.suggested(p)));
            assert!(unit(id).is_some());
        }
    }
}
