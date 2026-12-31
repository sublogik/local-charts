//! Pure Bureau of Labor Statistics (BLS) release breakdown model, event matching, JSON parsing,
//! change math (MoM, YoY, 12-month sparkline) and replay cutoff filtering.
//!
//! No network, clock, threads, drawing or localization live here: the caller executes the POST
//! against [`API_V1_URL`] and formats localized labels from [`BlsCategory`].

#[cfg(test)]
mod tests;

use crate::EconomicEvent;
use crate::week::Report;
use local_charts_market_core::calendar::days_from_civil;
use serde::Deserialize;
use std::collections::BTreeMap;

/// Official keyless U.S. Bureau of Labor Statistics Public Data API v1 endpoint.
pub const API_V1_URL: &str = "https://api.bls.gov/publicAPI/v1/timeseries/data/";

const DAY_MS: i64 = 86_400_000;
/// Maximum number of points kept for each row's 12-month sparkline.
const SPARKLINE_POINTS: usize = 12;

/// The four core market-moving U.S. BLS release families supported for breakdown drill-down.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum BlsReport {
    Cpi,
    Employment,
    Ppi,
    Jolts,
}

impl BlsReport {
    pub const ALL: [Self; 4] = [Self::Cpi, Self::Employment, Self::Ppi, Self::Jolts];

    /// Matches a calendar release to its BLS breakdown family. Strictly limited to U.S. releases
    /// (`country == "us"`) and excludes private / non-BLS releases (ADP, BEA PCE/GDP, DOL claims).
    pub fn for_event(event: &EconomicEvent) -> Option<Self> {
        if !event.country.eq_ignore_ascii_case("us") {
            return None;
        }
        if let Some(report) = Report::of(&event.name) {
            return match report {
                Report::Cpi => Some(Self::Cpi),
                Report::Payrolls | Report::Unemployment | Report::Earnings => {
                    Some(Self::Employment)
                }
                Report::Ppi => Some(Self::Ppi),
                Report::Openings => Some(Self::Jolts),
                Report::Fomc
                | Report::Claims
                | Report::Pce
                | Report::Gdp
                | Report::RetailSales
                | Report::Pmi
                | Report::Adp
                | Report::Confidence
                | Report::Housing
                | Report::Oil => None,
            };
        }
        let normalized = pad_words(&event.name);
        let has = |needles: &[&str]| needles.iter().any(|needle| normalized.contains(needle));
        if has(&[
            " labor force participation ",
            " participation rate ",
            " average weekly hours ",
            " u6 unemployment ",
            " u 6 unemployment ",
        ]) {
            Some(Self::Employment)
        } else if has(&[" jolts "]) {
            Some(Self::Jolts)
        } else {
            None
        }
    }

    /// The curated BLS time-series specifications fetched in one single POST for this report.
    pub const fn specs(self) -> &'static [SeriesSpec] {
        match self {
            Self::Cpi => CPI_SPECS,
            Self::Employment => EMPLOYMENT_SPECS,
            Self::Ppi => PPI_SPECS,
            Self::Jolts => JOLTS_SPECS,
        }
    }

    /// Builds the BLS v1 JSON POST body covering 3 calendar years ending at `end_year`
    /// (`end_year - 2` through `end_year`), which supplies at least 24+ months for YoY and
    /// 12-month sparklines while staying well within BLS v1's 10-year limit.
    pub fn request_body(self, end_year: i32) -> String {
        let start_year = end_year - 2;
        let ids: Vec<&str> = self.specs().iter().map(|spec| spec.series_id).collect();
        serde_json::json!({
            "seriesid": ids,
            "startyear": start_year.to_string(),
            "endyear": end_year.to_string(),
        })
        .to_string()
    }
}

/// Stable identifier for every curated BLS component row so the UI localizes each label via `tr!`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum BlsCategory {
    // CPI
    CpiAllItems,
    CpiCore,
    CpiShelter,
    CpiOer,
    CpiRent,
    CpiFood,
    CpiEnergy,
    CpiServicesExEnergy,
    CpiUsedVehicles,
    CpiNewVehicles,
    CpiMedicalCare,
    // Employment Situation
    EmpTotalNonfarm,
    EmpTotalPrivate,
    EmpManufacturing,
    EmpHealthCare,
    EmpLeisureHospitality,
    EmpGovernment,
    EmpUnemploymentU3,
    EmpUnderemploymentU6,
    EmpParticipationRate,
    EmpAverageHourlyEarnings,
    EmpAverageWeeklyHours,
    // PPI
    PpiFinalDemand,
    PpiCoreExFoodEnergy,
    PpiCoreExFoodEnergyTrade,
    PpiGoods,
    PpiServices,
    PpiTradeServices,
    PpiEnergy,
    // JOLTS
    JoltsOpenings,
    JoltsOpeningsRate,
    JoltsHires,
    JoltsQuitsRate,
    JoltsLayoffs,
}

/// How a BLS series' values, MoM/YoY deltas and 12-month sparkline are computed and formatted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeriesKind {
    /// Price index level (CPI, PPI): MoM and YoY are percent changes; sparkline is MoM %.
    Index,
    /// Payroll employment level in thousands (CES): headline is MoM delta in K, YoY is delta in K,
    /// sparkline is monthly MoM delta in K.
    PayrollsLevel,
    /// Percentage rate (U-3, U-6, LFPR, JOLTS rates): latest is %, MoM/YoY are percentage-point
    /// deltas (`pp`), sparkline is monthly rate levels.
    Rate,
    /// Hourly earnings in dollars (`CES0500000003`): MoM and YoY are percent changes; sparkline is
    /// MoM %.
    Wage,
    /// Weekly hours (`CES0500000002`): latest is hours, MoM/YoY are hour deltas, sparkline is
    /// monthly hours.
    Hours,
    /// Count reported in thousands (JOLTS Openings, Hires, Layoffs): latest is level (`7.74M` /
    /// `850K`), MoM/YoY are deltas in K/M, sparkline is monthly levels.
    CountThousands,
}

/// Static definition of one BLS time series inside a [`BlsReport`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SeriesSpec {
    pub series_id: &'static str,
    pub category: BlsCategory,
    pub kind: SeriesKind,
    pub headline: bool,
}

const CPI_SPECS: &[SeriesSpec] = &[
    SeriesSpec {
        series_id: "CUSR0000SA0",
        category: BlsCategory::CpiAllItems,
        kind: SeriesKind::Index,
        headline: true,
    },
    SeriesSpec {
        series_id: "CUSR0000SA0L1E",
        category: BlsCategory::CpiCore,
        kind: SeriesKind::Index,
        headline: true,
    },
    SeriesSpec {
        series_id: "CUSR0000SAH1",
        category: BlsCategory::CpiShelter,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "CUSR0000SEHC",
        category: BlsCategory::CpiOer,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "CUSR0000SEHA",
        category: BlsCategory::CpiRent,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "CUSR0000SAF1",
        category: BlsCategory::CpiFood,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "CUSR0000SA0E",
        category: BlsCategory::CpiEnergy,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "CUSR0000SASLE",
        category: BlsCategory::CpiServicesExEnergy,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "CUSR0000SETA02",
        category: BlsCategory::CpiUsedVehicles,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "CUSR0000SETA01",
        category: BlsCategory::CpiNewVehicles,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "CUSR0000SAM",
        category: BlsCategory::CpiMedicalCare,
        kind: SeriesKind::Index,
        headline: false,
    },
];

const EMPLOYMENT_SPECS: &[SeriesSpec] = &[
    SeriesSpec {
        series_id: "CES0000000001",
        category: BlsCategory::EmpTotalNonfarm,
        kind: SeriesKind::PayrollsLevel,
        headline: true,
    },
    SeriesSpec {
        series_id: "CES0500000001",
        category: BlsCategory::EmpTotalPrivate,
        kind: SeriesKind::PayrollsLevel,
        headline: false,
    },
    SeriesSpec {
        series_id: "CES3000000001",
        category: BlsCategory::EmpManufacturing,
        kind: SeriesKind::PayrollsLevel,
        headline: false,
    },
    SeriesSpec {
        series_id: "CES6562000001",
        category: BlsCategory::EmpHealthCare,
        kind: SeriesKind::PayrollsLevel,
        headline: false,
    },
    SeriesSpec {
        series_id: "CES7000000001",
        category: BlsCategory::EmpLeisureHospitality,
        kind: SeriesKind::PayrollsLevel,
        headline: false,
    },
    SeriesSpec {
        series_id: "CES9000000001",
        category: BlsCategory::EmpGovernment,
        kind: SeriesKind::PayrollsLevel,
        headline: false,
    },
    SeriesSpec {
        series_id: "LNS14000000",
        category: BlsCategory::EmpUnemploymentU3,
        kind: SeriesKind::Rate,
        headline: true,
    },
    SeriesSpec {
        series_id: "LNS13327709",
        category: BlsCategory::EmpUnderemploymentU6,
        kind: SeriesKind::Rate,
        headline: false,
    },
    SeriesSpec {
        series_id: "LNS11300000",
        category: BlsCategory::EmpParticipationRate,
        kind: SeriesKind::Rate,
        headline: false,
    },
    SeriesSpec {
        series_id: "CES0500000003",
        category: BlsCategory::EmpAverageHourlyEarnings,
        kind: SeriesKind::Wage,
        headline: true,
    },
    SeriesSpec {
        series_id: "CES0500000002",
        category: BlsCategory::EmpAverageWeeklyHours,
        kind: SeriesKind::Hours,
        headline: false,
    },
];

const PPI_SPECS: &[SeriesSpec] = &[
    SeriesSpec {
        series_id: "WPSFD4",
        category: BlsCategory::PpiFinalDemand,
        kind: SeriesKind::Index,
        headline: true,
    },
    SeriesSpec {
        series_id: "WPSFD49104",
        category: BlsCategory::PpiCoreExFoodEnergy,
        kind: SeriesKind::Index,
        headline: true,
    },
    SeriesSpec {
        series_id: "WPSFD49116",
        category: BlsCategory::PpiCoreExFoodEnergyTrade,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "WPSFD41",
        category: BlsCategory::PpiGoods,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "WPSFD42",
        category: BlsCategory::PpiServices,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "WPSFD423",
        category: BlsCategory::PpiTradeServices,
        kind: SeriesKind::Index,
        headline: false,
    },
    SeriesSpec {
        series_id: "WPSFD412",
        category: BlsCategory::PpiEnergy,
        kind: SeriesKind::Index,
        headline: false,
    },
];

const JOLTS_SPECS: &[SeriesSpec] = &[
    SeriesSpec {
        series_id: "JTS000000000000000JOL",
        category: BlsCategory::JoltsOpenings,
        kind: SeriesKind::CountThousands,
        headline: true,
    },
    SeriesSpec {
        series_id: "JTS000000000000000JOR",
        category: BlsCategory::JoltsOpeningsRate,
        kind: SeriesKind::Rate,
        headline: false,
    },
    SeriesSpec {
        series_id: "JTS000000000000000HIL",
        category: BlsCategory::JoltsHires,
        kind: SeriesKind::CountThousands,
        headline: false,
    },
    SeriesSpec {
        series_id: "JTS000000000000000QUR",
        category: BlsCategory::JoltsQuitsRate,
        kind: SeriesKind::Rate,
        headline: true,
    },
    SeriesSpec {
        series_id: "JTS000000000000000LDL",
        category: BlsCategory::JoltsLayoffs,
        kind: SeriesKind::CountThousands,
        headline: false,
    },
];

/// Errors returned while fetching or parsing a BLS breakdown.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum BlsError {
    /// BLS v1 daily IP request limit or HTTP 429 was hit.
    #[error("BLS API daily limit reached")]
    RateLimited,
    /// Network or HTTP failure; why, in the transport's words.
    #[error("{0}")]
    Fetch(String),
    /// The JSON payload could not be parsed or carried no usable monthly observations.
    #[error("BLS response could not be read")]
    Unreadable,
}

/// One monthly observation from a BLS time series.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonthPoint {
    pub year: i32,
    /// Calendar month `1..=12`.
    pub month: u8,
    pub value: f64,
}

/// One parsed BLS series with its chronological monthly observations.
#[derive(Clone, Debug, PartialEq)]
pub struct BlsSeries {
    pub spec: SeriesSpec,
    /// Sorted oldest first, unique by `(year, month)`, strictly `M01..=M12`.
    pub points: Vec<MonthPoint>,
}

/// Full cached BLS report breakdown holding every curated series in display order.
#[derive(Clone, Debug, PartialEq)]
pub struct BlsBreakdown {
    pub report: BlsReport,
    pub series: Vec<BlsSeries>,
}

/// Computed metrics for one series row, optionally clamped to a replay cutoff timestamp.
#[derive(Clone, Debug, PartialEq)]
pub struct RowMetrics {
    pub spec: SeriesSpec,
    pub latest: Option<MonthPoint>,
    /// Month-over-month change (`%` for Index/Wage, `K` for Payrolls/JOLTS counts, `pp` for Rate,
    /// hours delta for Hours).
    pub mom: Option<f64>,
    /// 12-month change (`%` for Index/Wage, `K` for Payrolls/JOLTS counts, `pp` for Rate, hours
    /// delta for Hours).
    pub yoy: Option<f64>,
    /// Up to 12 chronological points for the mini sparkline (MoM for Index/Wage/Payrolls, level
    /// for Rate/Hours/CountThousands).
    pub sparkline: Vec<f64>,
}

impl BlsBreakdown {
    /// Computes display metrics for every row. When `replay_cutoff_ms` is `Some(cutoff)`, any
    /// observation whose conservative publication date for [`Self::report`] is still after
    /// `cutoff` is hidden so chart replay never leaks unreleased BLS reports.
    pub fn rows(&self, replay_cutoff_ms: Option<i64>) -> Vec<RowMetrics> {
        self.series
            .iter()
            .map(|series| series.metrics(self.report, replay_cutoff_ms))
            .collect()
    }

    /// The newest `(year, month)` available across all rows at `replay_cutoff_ms`.
    pub fn latest_period(&self, replay_cutoff_ms: Option<i64>) -> Option<(i32, u8)> {
        self.series
            .iter()
            .filter_map(|series| {
                series
                    .visible_points(self.report, replay_cutoff_ms)
                    .last()
                    .map(|pt| (pt.year, pt.month))
            })
            .max()
    }
}

impl BlsSeries {
    /// Slice of observations visible at `replay_cutoff_ms` for `report`.
    pub fn visible_points(&self, report: BlsReport, replay_cutoff_ms: Option<i64>) -> &[MonthPoint] {
        let Some(cutoff_ms) = replay_cutoff_ms else {
            return &self.points;
        };
        let end = self
            .points
            .partition_point(|pt| earliest_safe_release_ms(report, pt.year, pt.month) <= cutoff_ms);
        &self.points[..end]
    }

    /// Computes latest value, MoM, YoY and 12-month sparkline for this series.
    pub fn metrics(&self, report: BlsReport, replay_cutoff_ms: Option<i64>) -> RowMetrics {
        let visible = self.visible_points(report, replay_cutoff_ms);
        let latest = visible.last().copied();
        let mom = latest.and_then(|cur| {
            let prev = visible
                .len()
                .checked_sub(2)
                .map(|idx| visible[idx])
                .filter(|prev| is_consecutive_month(*prev, cur))?;
            change(self.spec.kind, prev.value, cur.value)
        });
        let yoy = latest.and_then(|cur| {
            let target = (cur.year - 1, cur.month);
            let prior_year = visible
                .binary_search_by_key(&target, |pt| (pt.year, pt.month))
                .ok()
                .map(|idx| visible[idx])?;
            change(self.spec.kind, prior_year.value, cur.value)
        });
        let sparkline = sparkline_values(self.spec.kind, visible);
        RowMetrics {
            spec: self.spec,
            latest,
            mom,
            yoy,
            sparkline,
        }
    }
}

impl RowMetrics {
    /// Formats the primary figure shown in the first value column (`MoM` for CPI/PPI/Payrolls/Wage,
    /// `Latest` for Rate/Hours/CountThousands).
    pub fn primary_text(&self) -> String {
        match self.spec.kind {
            SeriesKind::Index | SeriesKind::Wage => format_signed_percent(self.mom),
            SeriesKind::PayrollsLevel => format_signed_thousands(self.mom),
            SeriesKind::Rate => self
                .latest
                .map_or_else(|| "—".to_owned(), |pt| format!("{:.1}%", pt.value)),
            SeriesKind::Hours => self
                .latest
                .map_or_else(|| "—".to_owned(), |pt| format!("{:.1}h", pt.value)),
            SeriesKind::CountThousands => self
                .latest
                .map_or_else(|| "—".to_owned(), |pt| format_level_thousands(pt.value)),
        }
    }

    /// Formats the YoY figure shown in the second value column.
    pub fn yoy_text(&self) -> String {
        match self.spec.kind {
            SeriesKind::Index | SeriesKind::Wage => format_signed_percent(self.yoy),
            SeriesKind::PayrollsLevel | SeriesKind::CountThousands => {
                format_signed_thousands(self.yoy)
            }
            SeriesKind::Rate => format_signed_pp(self.yoy),
            SeriesKind::Hours => format_signed_hours(self.yoy),
        }
    }

    /// Formats the latest raw observation for hover tooltips.
    pub fn latest_raw_text(&self) -> String {
        let Some(pt) = self.latest else {
            return "—".to_owned();
        };
        match self.spec.kind {
            SeriesKind::Index => format!("{:.1}", pt.value),
            SeriesKind::PayrollsLevel | SeriesKind::CountThousands => {
                format_level_thousands(pt.value)
            }
            SeriesKind::Rate => format!("{:.1}%", pt.value),
            SeriesKind::Wage => format!("${:.2}", pt.value),
            SeriesKind::Hours => format!("{:.1}h", pt.value),
        }
    }

    /// Formats the MoM change for hover tooltips.
    pub fn mom_text(&self) -> String {
        match self.spec.kind {
            SeriesKind::Index | SeriesKind::Wage => format_signed_percent(self.mom),
            SeriesKind::PayrollsLevel | SeriesKind::CountThousands => {
                format_signed_thousands(self.mom)
            }
            SeriesKind::Rate => format_signed_pp(self.mom),
            SeriesKind::Hours => format_signed_hours(self.mom),
        }
    }
}

/// Parses a BLS v1 JSON response into a [`BlsBreakdown`] ordered by `report.specs()`.
pub fn parse_response(report: BlsReport, body: &str) -> Result<BlsBreakdown, BlsError> {
    let envelope: Envelope = serde_json::from_str(body).map_err(|_| BlsError::Unreadable)?;
    let rate_limited_message = envelope
        .message
        .iter()
        .any(|msg| is_rate_limit_message(msg));
    if envelope.status != "REQUEST_SUCCEEDED" {
        if rate_limited_message {
            return Err(BlsError::RateLimited);
        }
        if !envelope.message.is_empty() {
            return Err(BlsError::Fetch(envelope.message.join("; ")));
        }
        return Err(BlsError::Unreadable);
    }

    let raw_series = envelope
        .results
        .map(|results| results.series)
        .unwrap_or_default();
    let mut by_id: BTreeMap<String, Vec<MonthPoint>> = BTreeMap::new();
    for item in raw_series {
        let mut by_month: BTreeMap<(i32, u8), f64> = BTreeMap::new();
        for datum in item.data {
            let Some(month) = parse_monthly_period(&datum.period) else {
                continue;
            };
            let Ok(year) = datum.year.trim().parse::<i32>() else {
                continue;
            };
            if !(1900..=2200).contains(&year) {
                continue;
            }
            let Ok(value) = datum.value.trim().parse::<f64>() else {
                continue;
            };
            if !value.is_finite() {
                continue;
            }
            by_month.entry((year, month)).or_insert(value);
        }
        let points = by_month
            .into_iter()
            .map(|((year, month), value)| MonthPoint { year, month, value })
            .collect();
        by_id.insert(item.series_id, points);
    }

    let series: Vec<BlsSeries> = report
        .specs()
        .iter()
        .copied()
        .map(|spec| BlsSeries {
            spec,
            points: by_id.remove(spec.series_id).unwrap_or_default(),
        })
        .collect();

    let has_any_data = series.iter().any(|s| !s.points.is_empty());
    if !has_any_data {
        if rate_limited_message {
            return Err(BlsError::RateLimited);
        }
        return Err(BlsError::Unreadable);
    }

    Ok(BlsBreakdown { report, series })
}

#[derive(Deserialize)]
struct Envelope {
    status: String,
    #[serde(default)]
    message: Vec<String>,
    #[serde(rename = "Results")]
    results: Option<ResultsPayload>,
}

#[derive(Deserialize)]
struct ResultsPayload {
    #[serde(default)]
    series: Vec<SeriesPayload>,
}

#[derive(Deserialize)]
struct SeriesPayload {
    #[serde(rename = "seriesID")]
    series_id: String,
    #[serde(default)]
    data: Vec<DatumPayload>,
}

#[derive(Deserialize)]
struct DatumPayload {
    year: String,
    period: String,
    value: String,
}

fn is_rate_limit_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("threshold")
        || lower.contains("daily limit")
        || lower.contains("rate limit")
        || lower.contains("too many requests")
        || lower.contains("quota")
}

/// Accepts strictly `M01`..=`M12`; rejects `M13` (annual average), quarterly (`Q01`), etc.
fn parse_monthly_period(period: &str) -> Option<u8> {
    let rest = period.trim().strip_prefix('M')?;
    if rest.len() != 2 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let month: u8 = rest.parse().ok()?;
    (1..=12).contains(&month).then_some(month)
}

fn month_index(year: i32, month: u8) -> i32 {
    year * 12 + i32::from(month) - 1
}

fn is_consecutive_month(prev: MonthPoint, cur: MonthPoint) -> bool {
    month_index(cur.year, cur.month) - month_index(prev.year, prev.month) == 1
}

/// Conservative UTC timestamp by which a BLS monthly observation for `(year, month)` is guaranteed
/// to have been published, preventing chart replay from leaking unreleased figures:
/// - Employment Situation: 1st Friday of M+1 (safe cutoff: M+1 day 8)
/// - CPI: mid-month M+1 (safe cutoff: M+1 day 16)
/// - PPI: mid-month M+1, typically a day after CPI (safe cutoff: M+1 day 17)
/// - JOLTS: 1st Tuesday of M+2 (safe cutoff: M+2 day 10)
fn earliest_safe_release_ms(report: BlsReport, year: i32, month: u8) -> i64 {
    let (lag_months, safe_day) = match report {
        BlsReport::Employment => (1_i32, 8_i64),
        BlsReport::Cpi => (1_i32, 16_i64),
        BlsReport::Ppi => (1_i32, 17_i64),
        BlsReport::Jolts => (2_i32, 10_i64),
    };
    let total = year * 12 + (i32::from(month) - 1) + lag_months;
    let rel_year = total.div_euclid(12);
    let rel_month = total.rem_euclid(12) + 1;
    days_from_civil(i64::from(rel_year), i64::from(rel_month), safe_day) * DAY_MS
}

fn change(kind: SeriesKind, earlier: f64, later: f64) -> Option<f64> {
    match kind {
        SeriesKind::Index | SeriesKind::Wage => {
            if earlier.abs() < f64::EPSILON {
                None
            } else {
                Some(((later - earlier) / earlier) * 100.0)
            }
        }
        SeriesKind::PayrollsLevel
        | SeriesKind::Rate
        | SeriesKind::Hours
        | SeriesKind::CountThousands => Some(later - earlier),
    }
}

fn sparkline_values(kind: SeriesKind, points: &[MonthPoint]) -> Vec<f64> {
    let mut values = match kind {
        SeriesKind::Index | SeriesKind::Wage | SeriesKind::PayrollsLevel => points
            .windows(2)
            .filter_map(|pair| {
                is_consecutive_month(pair[0], pair[1])
                    .then(|| change(kind, pair[0].value, pair[1].value))
                    .flatten()
            })
            .collect::<Vec<_>>(),
        SeriesKind::Rate | SeriesKind::Hours | SeriesKind::CountThousands => {
            points.iter().map(|pt| pt.value).collect::<Vec<_>>()
        }
    };
    if values.len() > SPARKLINE_POINTS {
        values.drain(..values.len() - SPARKLINE_POINTS);
    }
    values
}

fn normalize_zero(value: f64, decimals: usize) -> f64 {
    let scale = 10_f64.powi(decimals as i32);
    if (value * scale).round() == 0.0 {
        0.0
    } else {
        value
    }
}

fn format_signed_percent(value: Option<f64>) -> String {
    let Some(raw) = value else {
        return "—".to_owned();
    };
    let val = normalize_zero(raw, 1);
    if val > 0.0 {
        format!("+{val:.1}%")
    } else {
        format!("{val:.1}%")
    }
}

fn format_signed_pp(value: Option<f64>) -> String {
    let Some(raw) = value else {
        return "—".to_owned();
    };
    let val = normalize_zero(raw, 1);
    if val > 0.0 {
        format!("+{val:.1} pp")
    } else {
        format!("{val:.1} pp")
    }
}

fn format_signed_hours(value: Option<f64>) -> String {
    let Some(raw) = value else {
        return "—".to_owned();
    };
    let val = normalize_zero(raw, 1);
    if val > 0.0 {
        format!("+{val:.1}h")
    } else {
        format!("{val:.1}h")
    }
}

fn format_level_thousands(thousands: f64) -> String {
    if thousands.abs() >= 1_000.0 {
        format!("{:.2}M", thousands / 1_000.0)
    } else {
        format!("{:.0}K", thousands)
    }
}

fn format_signed_thousands(value: Option<f64>) -> String {
    let Some(raw) = value else {
        return "—".to_owned();
    };
    let rounded = raw.round();
    if rounded == 0.0 {
        return "0K".to_owned();
    }
    let sign = if rounded > 0.0 { "+" } else { "-" };
    let abs = rounded.abs();
    if abs >= 1_000.0 {
        format!("{sign}{:.2}M", abs / 1_000.0)
    } else {
        format!("{sign}{abs:.0}K")
    }
}

fn pad_words(name: &str) -> String {
    let mut padded = String::with_capacity(name.len() + 2);
    padded.push(' ');
    for word in name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        padded.push_str(word);
        padded.push(' ');
    }
    padded.make_ascii_lowercase();
    padded
}
