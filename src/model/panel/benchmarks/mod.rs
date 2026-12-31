//! Pure domain model for Industry Benchmarks, Spot Prices, and Dedicated Commodities.
//!
//! Zero I/O, zero egui, zero networking. Organized around the 8 live-verified industries
//! (`Industry → Category → BenchmarkSeries`), multi-horizon evolution (`7D..10Y`, `All`),
//! per-item & per-category hide/show preferences, optional local BYO-key gating, and the
//! separate Commodities universe (never mixed with Stocks or Options).

pub mod catalog;
pub mod math;
pub mod prefs;

#[cfg(test)]
mod tests;

use crate::i18n::tr;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use catalog::{CATALOG, category_key, series_by_id};
pub use math::{DataPoint, Evolution, SeriesHistory};
pub use prefs::BenchmarkPrefs;

/// The 8 industry pillars of the Benchmarks panel.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Industry {
    Semiconductors,
    Energy,
    Metals,
    Shipping,
    Food,
    Agriculture,
    Macro,
    Crypto,
}

impl Industry {
    pub const ALL: [Self; 8] = [
        Self::Semiconductors,
        Self::Energy,
        Self::Metals,
        Self::Shipping,
        Self::Food,
        Self::Agriculture,
        Self::Macro,
        Self::Crypto,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Semiconductors => "semiconductors",
            Self::Energy => "energy",
            Self::Metals => "metals",
            Self::Shipping => "shipping",
            Self::Food => "food",
            Self::Agriculture => "agriculture",
            Self::Macro => "macro",
            Self::Crypto => "crypto",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Semiconductors => tr!("Semiconductors & AI"),
            Self::Energy => tr!("Energy & Power"),
            Self::Metals => tr!("Metals & Mining"),
            Self::Shipping => tr!("Shipping & Freight"),
            Self::Food => tr!("Food & Staples"),
            Self::Agriculture => tr!("Agriculture & Forestry"),
            Self::Macro => tr!("Macro & Rates"),
            Self::Crypto => tr!("Crypto & On-Chain"),
        }
    }

    pub fn short_title(self) -> &'static str {
        match self {
            Self::Semiconductors => tr!("Semis & AI"),
            Self::Energy => tr!("Energy"),
            Self::Metals => tr!("Metals"),
            Self::Shipping => tr!("Shipping"),
            Self::Food => tr!("Food"),
            Self::Agriculture => tr!("Agriculture"),
            Self::Macro => tr!("Macro"),
            Self::Crypto => tr!("Crypto"),
        }
    }
}

/// Commodity sub-groups for the dedicated Commodities view & Screener Commodities tab.
/// Kept strictly separate from Stocks and Options.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommodityGroup {
    Energy,
    Precious,
    Industrial,
    Grains,
    Softs,
    Livestock,
    Dairy,
    Forestry,
    Spreads,
}

impl CommodityGroup {
    pub const ALL: [Self; 9] = [
        Self::Energy,
        Self::Precious,
        Self::Industrial,
        Self::Grains,
        Self::Softs,
        Self::Livestock,
        Self::Dairy,
        Self::Forestry,
        Self::Spreads,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Energy => "energy",
            Self::Precious => "precious",
            Self::Industrial => "industrial",
            Self::Grains => "grains",
            Self::Softs => "softs",
            Self::Livestock => "livestock",
            Self::Dairy => "dairy",
            Self::Forestry => "forestry",
            Self::Spreads => "spreads",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Energy => tr!("Energy"),
            Self::Precious => tr!("Precious Metals"),
            Self::Industrial => tr!("Industrial Metals"),
            Self::Grains => tr!("Grains & Oilseeds"),
            Self::Softs => tr!("Softs"),
            Self::Livestock => tr!("Livestock"),
            Self::Dairy => tr!("Dairy"),
            Self::Forestry => tr!("Forestry"),
            Self::Spreads => tr!("Spreads & Ratios"),
        }
    }
}

/// Update cadence of a benchmark series. Governs cache TTL, cadence badge, and valid horizons.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cadence {
    Live,
    Daily,
    Weekly,
    Monthly,
}

impl Cadence {
    pub fn label(self) -> &'static str {
        match self {
            Self::Live => tr!("Live"),
            Self::Daily => tr!("Daily"),
            Self::Weekly => tr!("Weekly"),
            Self::Monthly => tr!("Monthly"),
        }
    }

    /// Cache freshness TTL in milliseconds.
    pub const fn cache_ttl_ms(self) -> i64 {
        match self {
            Self::Live => 10 * 60 * 1_000,            // 10 minutes
            Self::Daily => 30 * 60 * 1_000,           // 30 minutes
            Self::Weekly => 6 * 60 * 60 * 1_000,      // 6 hours
            Self::Monthly => 24 * 60 * 60 * 1_000,    // 24 hours
        }
    }

    /// Whether `horizon` is meaningful at this series cadence.
    /// Monthly series cannot compute a 7-day evolution and must render `—`.
    pub const fn supports_horizon(self, horizon: Horizon) -> bool {
        match (self, horizon) {
            (Self::Monthly, Horizon::D7) => false,
            _ => true,
        }
    }
}

/// Multi-horizon comparison windows (`7D` through `10Y` + `All`).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Horizon {
    D7,
    M1,
    M3,
    M6,
    #[default]
    Y1,
    Y3,
    Y5,
    Y7,
    Y10,
    All,
}

impl Horizon {
    /// All 10 table evolution horizons in display order.
    pub const ALL: [Self; 10] = [
        Self::D7,
        Self::M1,
        Self::M3,
        Self::M6,
        Self::Y1,
        Self::Y3,
        Self::Y5,
        Self::Y7,
        Self::Y10,
        Self::All,
    ];

    /// Graph range selector horizons (`1M` through `All`).
    #[cfg(test)]
    pub const GRAPH: [Self; 9] = [
        Self::M1,
        Self::M3,
        Self::M6,
        Self::Y1,
        Self::Y3,
        Self::Y5,
        Self::Y7,
        Self::Y10,
        Self::All,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::D7 => 0,
            Self::M1 => 1,
            Self::M3 => 2,
            Self::M6 => 3,
            Self::Y1 => 4,
            Self::Y3 => 5,
            Self::Y5 => 6,
            Self::Y7 => 7,
            Self::Y10 => 8,
            Self::All => 9,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::D7 => "7D",
            Self::M1 => "1M",
            Self::M3 => "3M",
            Self::M6 => "6M",
            Self::Y1 => "1Y",
            Self::Y3 => "3Y",
            Self::Y5 => "5Y",
            Self::Y7 => "7Y",
            Self::Y10 => "10Y",
            Self::All => "All",
        }
    }

    /// Lookback window in calendar days, or `None` for `All` (inception).
    pub const fn days(self) -> Option<i64> {
        match self {
            Self::D7 => Some(7),
            Self::M1 => Some(30),
            Self::M3 => Some(91),
            Self::M6 => Some(182),
            Self::Y1 => Some(365),
            Self::Y3 => Some(365 * 3 + 1),
            Self::Y5 => Some(365 * 5 + 1),
            Self::Y7 => Some(365 * 7 + 2),
            Self::Y10 => Some(365 * 10 + 2),
            Self::All => None,
        }
    }
}

/// 3-mode view switcher for the Benchmarks panel.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    Table,
    #[default]
    Split,
    Graph,
}

impl ViewMode {
    #[cfg(test)]
    pub const ALL: [Self; 3] = [Self::Table, Self::Split, Self::Graph];

    pub fn label(self) -> &'static str {
        match self {
            Self::Table => tr!("Table"),
            Self::Split => tr!("Split"),
            Self::Graph => tr!("Graph"),
        }
    }
}

/// Top-level section tab inside Benchmarks: full 8-industry Benchmarks vs dedicated Commodities.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionTab {
    #[default]
    Benchmarks,
    Commodities,
}

impl SectionTab {
    pub fn label(self) -> &'static str {
        match self {
            Self::Benchmarks => tr!("Benchmarks"),
            Self::Commodities => tr!("Commodities"),
        }
    }
}

/// Optional Tier B providers whose keys are stored strictly locally in OS Credential Manager
/// (never synced, never sent anywhere except their own API host).
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptionalProvider {
    MemoryIndex,
    Fred,
    Eia,
    Ornn,
}

impl OptionalProvider {
    pub const ALL: [Self; 4] = [Self::MemoryIndex, Self::Fred, Self::Eia, Self::Ornn];

    pub const fn key(self) -> &'static str {
        match self {
            Self::MemoryIndex => "memory_index",
            Self::Fred => "fred",
            Self::Eia => "eia",
            Self::Ornn => "ornn",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::MemoryIndex => "MemoryIndex.io",
            Self::Fred => "FRED API",
            Self::Eia => "EIA API v2",
            Self::Ornn => "Ornn OCPI",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::MemoryIndex => tr!("HBM3E, DDR5, NAND and enterprise SSD spot memory benchmarks."),
            Self::Fred => tr!("Official St. Louis Fed API for ICE BofA credit spreads, Case-Shiller and LME metals."),
            Self::Eia => tr!("Free U.S. Energy Information Administration key for weekly crude and gas storage."),
            Self::Ornn => tr!("Optional key for full historical transacted GPU compute pricing."),
        }
    }

    pub const fn host(self) -> &'static str {
        match self {
            Self::MemoryIndex => "memoryindex.io",
            Self::Fred => "api.stlouisfed.org",
            Self::Eia => "api.eia.gov",
            Self::Ornn => "api.ornnai.com",
        }
    }
}

/// Whether a series works out-of-the-box keyless or requires an optional local BYO key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessTier {
    Keyless,
    OptionalKey(OptionalProvider),
}

/// Supported DeFiLlama public keyless endpoints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DefiLlamaKind {
    StablecoinTotal,
    DefiTvl,
}

/// Supported formula spreads computed from live Yahoo commodity legs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormulaKind {
    /// `(2 * RB=F * 42 + HO=F * 42 - 3 * CL=F) / 3`
    Crack321,
    /// `CL=F - BZ=F`
    WtiBrent,
    /// `GC=F / SI=F`
    GoldSilver,
    /// `HG=F / GC=F * 1000` (lbs copper per oz gold ratio, scaled ×1000 for readability)
    CopperGold,
    /// `(ZM=F * 0.022 + ZL=F * 0.11) - (ZS=F / 100.0)`
    SoybeanCrush,
}

impl FormulaKind {
    pub const fn legs(self) -> &'static [&'static str] {
        match self {
            Self::Crack321 => &["RB=F", "HO=F", "CL=F"],
            Self::WtiBrent => &["CL=F", "BZ=F"],
            Self::GoldSilver => &["GC=F", "SI=F"],
            Self::CopperGold => &["HG=F", "GC=F"],
            Self::SoybeanCrush => &["ZM=F", "ZL=F", "ZS=F"],
        }
    }
}

/// Live data source specification for a benchmark series.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceSpec {
    Yahoo { symbol: &'static str },
    YahooFormula { formula: FormulaKind },
    Bls { series_id: &'static str },
    BankOfCanada { series_id: &'static str },
    UsdaLmr { report_id: u32, field: &'static str },
    FaoFood { column: &'static str },
    UsTreasury { field: &'static str },
    DefiLlama { kind: DefiLlamaKind },
    AlternativeMeFng,
    UnitedCompute { gpu: &'static str },
    MemoryIndex { contract: &'static str },
    FredApi { series_id: &'static str },
    EiaV2 { route: &'static str, series_id: &'static str },
    OrnnOcpi { gpu: &'static str },
}

impl SourceSpec {
    pub const fn access_tier(self) -> AccessTier {
        match self {
            Self::MemoryIndex { .. } => AccessTier::OptionalKey(OptionalProvider::MemoryIndex),
            Self::FredApi { .. } => AccessTier::OptionalKey(OptionalProvider::Fred),
            Self::EiaV2 { .. } => AccessTier::OptionalKey(OptionalProvider::Eia),
            Self::OrnnOcpi { .. } => AccessTier::OptionalKey(OptionalProvider::Ornn),
            _ => AccessTier::Keyless,
        }
    }

    pub const fn optional_provider(self) -> Option<OptionalProvider> {
        match self.access_tier() {
            AccessTier::Keyless => None,
            AccessTier::OptionalKey(provider) => Some(provider),
        }
    }

    pub const fn source_name(self) -> &'static str {
        match self {
            Self::Yahoo { .. } | Self::YahooFormula { .. } => "Yahoo Finance",
            Self::Bls { .. } => "U.S. BLS",
            Self::BankOfCanada { .. } => "Bank of Canada",
            Self::UsdaLmr { .. } => "USDA AMS",
            Self::FaoFood { .. } => "FAO",
            Self::UsTreasury { .. } => "U.S. Treasury",
            Self::DefiLlama { .. } => "DeFiLlama",
            Self::AlternativeMeFng => "Alternative.me",
            Self::UnitedCompute { .. } => "United Compute",
            Self::MemoryIndex { .. } => "MemoryIndex.io",
            Self::FredApi { .. } => "FRED",
            Self::EiaV2 { .. } => "U.S. EIA",
            Self::OrnnOcpi { .. } => "Ornn OCPI",
        }
    }
}

/// Static catalog descriptor for a single benchmark or commodity series.
#[derive(Clone, Copy, Debug)]
pub struct BenchmarkSeries {
    pub id: &'static str,
    pub name: &'static str,
    pub short_code: &'static str,
    pub industry: Industry,
    pub category: &'static str,
    pub commodity_group: Option<CommodityGroup>,
    pub unit: &'static str,
    pub decimals: usize,
    pub cadence: Cadence,
    pub source: SourceSpec,
    /// Optional Yahoo chart symbol or formula expression when opening directly in a chart.
    pub chart_symbol: Option<&'static str>,
    pub why_watched: &'static str,
}

impl BenchmarkSeries {
    pub const fn is_commodity(&self) -> bool {
        self.commodity_group.is_some()
    }

    /// Formats a finite numeric value cleanly with unit-aware precision (zero NaN/Inf).
    /// Places any negative sign before currency symbols (`-$3.83`, never `$-3.83`) and normalizes
    /// signed zero (`-0.00` → `0.00`).
    pub fn format_value(&self, value: f64) -> String {
        if !value.is_finite() {
            return "—".to_owned();
        }
        let d = self.decimals;
        let threshold = 0.5 * 10_f64.powi(-(d as i32));
        let clean = if value.abs() < threshold { 0.0 } else { value };
        let neg = clean.is_sign_negative() && clean != 0.0;
        let abs = clean.abs();
        let sign = if neg { "-" } else { "" };
        let num = if abs >= 1_000_000_000_000.0 {
            format!("{:.2}T", abs / 1_000_000_000_000.0)
        } else if abs >= 1_000_000_000.0 {
            format!("{:.2}B", abs / 1_000_000_000.0)
        } else if abs >= 1_000_000.0 {
            format!("{:.2}M", abs / 1_000_000.0)
        } else {
            format!("{abs:.d$}")
        };
        match self.unit {
            "$" | "$/bbl" | "$/MMBtu" | "$/oz" | "$/lb" | "$/ton" | "$/gal" | "$/bu" | "$/cwt"
            | "$/kWh" | "$/GPU-hr" | "$/unit" | "$/1k bf" | "$/doz" | "$/MT" => {
                format!("{sign}${num}")
            }
            "%" => format!("{sign}{num}%"),
            "bps" => format!("{sign}{num} bps"),
            "¢/bu" | "¢/lb" => format!("{sign}{num}¢"),
            _ => format!("{sign}{num}"),
        }
    }
}

/// Sortable column in the Benchmarks / Commodities table.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortColumn {
    #[default]
    Name,
    Last,
    Horizon(Horizon),
    Updated,
}

/// Live fetch state of one series.
#[derive(Clone, Debug, PartialEq)]
pub enum RowState {
    Idle,
    Loading,
    Ready,
    KeyRequired(OptionalProvider),
    Error(String),
}

/// Snapshot of one series ready for immediate-mode rendering.
#[derive(Clone, Debug)]
pub struct SeriesRow {
    pub series: &'static BenchmarkSeries,
    pub state: RowState,
    pub latest: Option<f64>,
    pub updated_day: Option<i64>,
    pub evolution: Evolution,
    pub sparkline: Vec<f64>,
    #[cfg(test)]
    pub from_cache: bool,
}

impl SeriesRow {
    pub fn empty(series: &'static BenchmarkSeries, state: RowState) -> Self {
        Self {
            series,
            state,
            latest: None,
            updated_day: None,
            evolution: Evolution::empty(),
            sparkline: Vec::new(),
            #[cfg(test)]
            from_cache: false,
        }
    }

    pub fn from_history(
        series: &'static BenchmarkSeries,
        history: &SeriesHistory,
        state: RowState,
        _from_cache: bool,
    ) -> Self {
        let latest = history.latest().map(|p| p.value);
        let updated_day = history.updated_day.or_else(|| history.latest().map(|p| p.day));
        let evolution = math::compute_evolution(history, series.cadence);
        let sparkline = math::sparkline_points(history, 42);
        Self {
            series,
            state,
            latest,
            updated_day,
            evolution,
            sparkline,
            #[cfg(test)]
            from_cache: _from_cache,
        }
    }
}

/// Configured state of each optional Tier B local API key.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeyStatus {
    pub memory_index: bool,
    pub fred: bool,
    pub eia: bool,
    pub ornn: bool,
}

impl KeyStatus {
    pub const fn is_configured(self, provider: OptionalProvider) -> bool {
        match provider {
            OptionalProvider::MemoryIndex => self.memory_index,
            OptionalProvider::Fred => self.fred,
            OptionalProvider::Eia => self.eia,
            OptionalProvider::Ornn => self.ornn,
        }
    }
}

/// Immutable frame snapshot handed from `BenchmarksHost` to `ui::panel::benchmarks`.
#[derive(Clone, Debug, Default)]
pub struct BenchmarksSnapshot {
    pub rows: Vec<SeriesRow>,
    pub histories: BTreeMap<&'static str, SeriesHistory>,
    pub prefs: BenchmarkPrefs,
    pub keys: KeyStatus,
    pub loading_count: usize,
}

impl BenchmarksSnapshot {
    pub fn row(&self, id: &str) -> Option<&SeriesRow> {
        self.rows.iter().find(|r| r.series.id == id)
    }

    pub fn history(&self, id: &str) -> Option<&SeriesHistory> {
        self.histories.get(id)
    }
}
