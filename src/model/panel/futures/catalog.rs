//! Institutional futures root catalog, contract specifications, exchange delivery cycles,
//! deterministic expiry-calendar dates, and symbol resolution.
//!
//! Pure data and calendar rules with zero network, async, or UI dependencies.

use crate::i18n::tr;
use jiff::civil::Date;
use local_charts_market_core::market::futures::CloseBasis;
use serde::{Deserialize, Serialize};

/// CME/ICE standard single-letter delivery month codes (`F` = Jan .. `Z` = Dec).
const MONTH_CODES: [char; 12] = [
    'F', 'G', 'H', 'J', 'K', 'M', 'N', 'Q', 'U', 'V', 'X', 'Z',
];

/// Asset class grouping for the Futures panel category menu.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FuturesCategory {
    #[default]
    Indices,
    Energy,
    Metals,
    Rates,
    Currencies,
    Agriculture,
}

impl FuturesCategory {
    pub const ALL: [Self; 6] = [
        Self::Indices,
        Self::Energy,
        Self::Metals,
        Self::Rates,
        Self::Currencies,
        Self::Agriculture,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Indices => tr!("Equity indices"),
            Self::Energy => tr!("Energy"),
            Self::Metals => tr!("Metals"),
            Self::Rates => tr!("Interest rates"),
            Self::Currencies => tr!("Currencies"),
            Self::Agriculture => tr!("Agriculture & livestock"),
        }
    }

    pub fn roots(self) -> impl Iterator<Item = &'static FuturesRootSpec> {
        CATALOG.iter().filter(move |spec| spec.category == self)
    }
}

/// How the contract settles at expiration.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SettlementStyle {
    CashSettled,
    PhysicalDelivery,
}

impl SettlementStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::CashSettled => tr!("Cash settled"),
            Self::PhysicalDelivery => tr!("Physical delivery"),
        }
    }
}

/// Calendar rule for estimating each contract's last trading day from its delivery `(year, month)`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExpiryRule {
    /// 3rd Friday of the delivery month (CME/CBOT equity indices).
    ThirdFriday,
    /// Monday before the 3rd Wednesday of the delivery month (CME FX).
    FxThirdWednesdayMinus2,
    /// ~20th of the *preceding* calendar month (NYMEX WTI Crude Oil CL).
    PriorMonthTwentieth,
    /// Last business day of the *preceding* calendar month (ICE/NYMEX Brent BZ, RB, HO).
    PriorMonthEnd,
    /// 3rd-to-last business day of the *preceding* calendar month (NYMEX Henry Hub NG).
    PriorMonthMinus3Biz,
    /// 3rd-to-last business day of the delivery month (COMEX Metals GC, SI, HG).
    DeliveryMonthMinus3Biz,
    /// 7th business day before the last business day of the delivery month (CBOT Treasury ZB, ZN).
    TreasuryDelivery,
    /// Business day before the 15th of the delivery month (CBOT Grains ZC, ZS, ZW).
    FourteenthBiz,
    /// Last business day of the delivery month (CME Live Cattle LE).
    DeliveryMonthEnd,
    /// 10th business day of the delivery month (CME Lean Hogs HE).
    TenthBiz,
}

/// Static contract specifications for one institutional futures root.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FuturesRootSpec {
    pub root: &'static str,
    pub name: &'static str,
    pub category: FuturesCategory,
    pub exchange: &'static str,
    pub yahoo_continuous: &'static str,
    pub yahoo_suffix: &'static str,
    pub currency: &'static str,
    pub tick_size: f64,
    pub point_value: f64,
    pub decimals: u8,
    pub delivery_months: &'static [u8],
    pub expiry_rule: ExpiryRule,
    pub roll_lead_days: u16,
    pub settlement: SettlementStyle,
    pub default_basis: CloseBasis,
}

impl FuturesRootSpec {
    /// Dollar (or quote-currency) value of a single minimum tick.
    pub fn tick_value(&self) -> f64 {
        self.tick_size * self.point_value
    }

    /// Formats a dated contract local code such as `ESH27` or `CLG27`.
    pub fn local_symbol(&self, year: i32, month: u8) -> String {
        let code = month_code(month);
        format!("{}{}{:02}", self.root, code, year.rem_euclid(100))
    }

    /// Yahoo Finance dated contract ticker such as `ESH27.CME` or `CLG27.NYM`.
    pub fn yahoo_dated_symbol(&self, year: i32, month: u8) -> String {
        format!("{}.{}", self.local_symbol(year, month), self.yahoo_suffix)
    }

    /// Formats a price at this contract's native display precision.
    pub fn format_price(&self, price: f64) -> String {
        if !price.is_finite() {
            return "—".to_owned();
        }
        format!("{price:.*}", usize::from(self.decimals))
    }
}

const QUARTERLY: &[u8] = &[3, 6, 9, 12];
const MONTHLY: &[u8] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
const GOLD_CYCLE: &[u8] = &[2, 4, 6, 8, 10, 12];
const SILVER_CYCLE: &[u8] = &[3, 5, 7, 9, 12];
const SOY_CYCLE: &[u8] = &[1, 3, 5, 7, 8, 9, 11];
const HOG_CYCLE: &[u8] = &[2, 4, 5, 6, 7, 8, 10, 12];

/// Curated institutional futures roots across Equity Indices, Energy, Metals, Rates, FX,
/// Grains, and Livestock.
pub const CATALOG: &[FuturesRootSpec] = &[
    // Equity Indices
    FuturesRootSpec {
        root: "ES",
        name: "E-mini S&P 500",
        category: FuturesCategory::Indices,
        exchange: "CME",
        yahoo_continuous: "ES=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.25,
        point_value: 50.0,
        decimals: 2,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::ThirdFriday,
        roll_lead_days: 8,
        settlement: SettlementStyle::CashSettled,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "NQ",
        name: "E-mini Nasdaq-100",
        category: FuturesCategory::Indices,
        exchange: "CME",
        yahoo_continuous: "NQ=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.25,
        point_value: 20.0,
        decimals: 2,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::ThirdFriday,
        roll_lead_days: 8,
        settlement: SettlementStyle::CashSettled,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "YM",
        name: "Mini-sized Dow",
        category: FuturesCategory::Indices,
        exchange: "CBOT",
        yahoo_continuous: "YM=F",
        yahoo_suffix: "CBT",
        currency: "USD",
        tick_size: 1.0,
        point_value: 5.0,
        decimals: 0,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::ThirdFriday,
        roll_lead_days: 8,
        settlement: SettlementStyle::CashSettled,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "RTY",
        name: "E-mini Russell 2000",
        category: FuturesCategory::Indices,
        exchange: "CME",
        yahoo_continuous: "RTY=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.10,
        point_value: 50.0,
        decimals: 1,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::ThirdFriday,
        roll_lead_days: 8,
        settlement: SettlementStyle::CashSettled,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "MES",
        name: "Micro E-mini S&P 500",
        category: FuturesCategory::Indices,
        exchange: "CME",
        yahoo_continuous: "MES=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.25,
        point_value: 5.0,
        decimals: 2,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::ThirdFriday,
        roll_lead_days: 8,
        settlement: SettlementStyle::CashSettled,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "MNQ",
        name: "Micro E-mini Nasdaq-100",
        category: FuturesCategory::Indices,
        exchange: "CME",
        yahoo_continuous: "MNQ=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.25,
        point_value: 2.0,
        decimals: 2,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::ThirdFriday,
        roll_lead_days: 8,
        settlement: SettlementStyle::CashSettled,
        default_basis: CloseBasis::LastTrade,
    },
    // Energy
    FuturesRootSpec {
        root: "CL",
        name: "WTI Crude Oil",
        category: FuturesCategory::Energy,
        exchange: "NYMEX",
        yahoo_continuous: "CL=F",
        yahoo_suffix: "NYM",
        currency: "USD",
        tick_size: 0.01,
        point_value: 1_000.0,
        decimals: 2,
        delivery_months: MONTHLY,
        expiry_rule: ExpiryRule::PriorMonthTwentieth,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "BZ",
        name: "Brent Crude Oil",
        category: FuturesCategory::Energy,
        exchange: "NYMEX",
        yahoo_continuous: "BZ=F",
        yahoo_suffix: "NYM",
        currency: "USD",
        tick_size: 0.01,
        point_value: 1_000.0,
        decimals: 2,
        delivery_months: MONTHLY,
        expiry_rule: ExpiryRule::PriorMonthEnd,
        roll_lead_days: 5,
        settlement: SettlementStyle::CashSettled,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "NG",
        name: "Henry Hub Natural Gas",
        category: FuturesCategory::Energy,
        exchange: "NYMEX",
        yahoo_continuous: "NG=F",
        yahoo_suffix: "NYM",
        currency: "USD",
        tick_size: 0.001,
        point_value: 10_000.0,
        decimals: 3,
        delivery_months: MONTHLY,
        expiry_rule: ExpiryRule::PriorMonthMinus3Biz,
        roll_lead_days: 4,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "RB",
        name: "RBOB Gasoline",
        category: FuturesCategory::Energy,
        exchange: "NYMEX",
        yahoo_continuous: "RB=F",
        yahoo_suffix: "NYM",
        currency: "USD",
        tick_size: 0.0001,
        point_value: 42_000.0,
        decimals: 4,
        delivery_months: MONTHLY,
        expiry_rule: ExpiryRule::PriorMonthEnd,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "HO",
        name: "ULSD Heating Oil",
        category: FuturesCategory::Energy,
        exchange: "NYMEX",
        yahoo_continuous: "HO=F",
        yahoo_suffix: "NYM",
        currency: "USD",
        tick_size: 0.0001,
        point_value: 42_000.0,
        decimals: 4,
        delivery_months: MONTHLY,
        expiry_rule: ExpiryRule::PriorMonthEnd,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    // Metals
    FuturesRootSpec {
        root: "GC",
        name: "Gold",
        category: FuturesCategory::Metals,
        exchange: "COMEX",
        yahoo_continuous: "GC=F",
        yahoo_suffix: "CMX",
        currency: "USD",
        tick_size: 0.10,
        point_value: 100.0,
        decimals: 2,
        delivery_months: GOLD_CYCLE,
        expiry_rule: ExpiryRule::DeliveryMonthMinus3Biz,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "SI",
        name: "Silver",
        category: FuturesCategory::Metals,
        exchange: "COMEX",
        yahoo_continuous: "SI=F",
        yahoo_suffix: "CMX",
        currency: "USD",
        tick_size: 0.005,
        point_value: 5_000.0,
        decimals: 3,
        delivery_months: SILVER_CYCLE,
        expiry_rule: ExpiryRule::DeliveryMonthMinus3Biz,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "HG",
        name: "High Grade Copper",
        category: FuturesCategory::Metals,
        exchange: "COMEX",
        yahoo_continuous: "HG=F",
        yahoo_suffix: "CMX",
        currency: "USD",
        tick_size: 0.0005,
        point_value: 25_000.0,
        decimals: 4,
        delivery_months: SILVER_CYCLE,
        expiry_rule: ExpiryRule::DeliveryMonthMinus3Biz,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "MGC",
        name: "Micro Gold",
        category: FuturesCategory::Metals,
        exchange: "COMEX",
        yahoo_continuous: "MGC=F",
        yahoo_suffix: "CMX",
        currency: "USD",
        tick_size: 0.10,
        point_value: 10.0,
        decimals: 2,
        delivery_months: GOLD_CYCLE,
        expiry_rule: ExpiryRule::DeliveryMonthMinus3Biz,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    // Interest Rates
    FuturesRootSpec {
        root: "ZB",
        name: "30-Year U.S. Treasury Bond",
        category: FuturesCategory::Rates,
        exchange: "CBOT",
        yahoo_continuous: "ZB=F",
        yahoo_suffix: "CBT",
        currency: "USD",
        tick_size: 0.03125,
        point_value: 1_000.0,
        decimals: 3,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::TreasuryDelivery,
        roll_lead_days: 14,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "ZN",
        name: "10-Year U.S. Treasury Note",
        category: FuturesCategory::Rates,
        exchange: "CBOT",
        yahoo_continuous: "ZN=F",
        yahoo_suffix: "CBT",
        currency: "USD",
        tick_size: 0.015625,
        point_value: 1_000.0,
        decimals: 3,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::TreasuryDelivery,
        roll_lead_days: 14,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "ZF",
        name: "5-Year U.S. Treasury Note",
        category: FuturesCategory::Rates,
        exchange: "CBOT",
        yahoo_continuous: "ZF=F",
        yahoo_suffix: "CBT",
        currency: "USD",
        tick_size: 0.0078125,
        point_value: 1_000.0,
        decimals: 4,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::TreasuryDelivery,
        roll_lead_days: 14,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "ZT",
        name: "2-Year U.S. Treasury Note",
        category: FuturesCategory::Rates,
        exchange: "CBOT",
        yahoo_continuous: "ZT=F",
        yahoo_suffix: "CBT",
        currency: "USD",
        tick_size: 0.00390625,
        point_value: 2_000.0,
        decimals: 4,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::TreasuryDelivery,
        roll_lead_days: 14,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    // Currencies
    FuturesRootSpec {
        root: "6E",
        name: "Euro FX",
        category: FuturesCategory::Currencies,
        exchange: "CME",
        yahoo_continuous: "6E=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.00005,
        point_value: 125_000.0,
        decimals: 5,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::FxThirdWednesdayMinus2,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "6J",
        name: "Japanese Yen",
        category: FuturesCategory::Currencies,
        exchange: "CME",
        yahoo_continuous: "6J=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.0000005,
        point_value: 12_500_000.0,
        decimals: 6,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::FxThirdWednesdayMinus2,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "6B",
        name: "British Pound",
        category: FuturesCategory::Currencies,
        exchange: "CME",
        yahoo_continuous: "6B=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.0001,
        point_value: 62_500.0,
        decimals: 4,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::FxThirdWednesdayMinus2,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "6C",
        name: "Canadian Dollar",
        category: FuturesCategory::Currencies,
        exchange: "CME",
        yahoo_continuous: "6C=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.00005,
        point_value: 100_000.0,
        decimals: 5,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::FxThirdWednesdayMinus2,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::LastTrade,
    },
    FuturesRootSpec {
        root: "6A",
        name: "Australian Dollar",
        category: FuturesCategory::Currencies,
        exchange: "CME",
        yahoo_continuous: "6A=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.0001,
        point_value: 100_000.0,
        decimals: 4,
        delivery_months: QUARTERLY,
        expiry_rule: ExpiryRule::FxThirdWednesdayMinus2,
        roll_lead_days: 5,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::LastTrade,
    },
    // Agriculture & Livestock
    FuturesRootSpec {
        root: "ZC",
        name: "Corn",
        category: FuturesCategory::Agriculture,
        exchange: "CBOT",
        yahoo_continuous: "ZC=F",
        yahoo_suffix: "CBT",
        currency: "USD",
        tick_size: 0.25,
        point_value: 50.0,
        decimals: 2,
        delivery_months: SILVER_CYCLE,
        expiry_rule: ExpiryRule::FourteenthBiz,
        roll_lead_days: 10,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "ZS",
        name: "Soybeans",
        category: FuturesCategory::Agriculture,
        exchange: "CBOT",
        yahoo_continuous: "ZS=F",
        yahoo_suffix: "CBT",
        currency: "USD",
        tick_size: 0.25,
        point_value: 50.0,
        decimals: 2,
        delivery_months: SOY_CYCLE,
        expiry_rule: ExpiryRule::FourteenthBiz,
        roll_lead_days: 10,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "ZW",
        name: "Chicago SRW Wheat",
        category: FuturesCategory::Agriculture,
        exchange: "CBOT",
        yahoo_continuous: "ZW=F",
        yahoo_suffix: "CBT",
        currency: "USD",
        tick_size: 0.25,
        point_value: 50.0,
        decimals: 2,
        delivery_months: SILVER_CYCLE,
        expiry_rule: ExpiryRule::FourteenthBiz,
        roll_lead_days: 10,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "LE",
        name: "Live Cattle",
        category: FuturesCategory::Agriculture,
        exchange: "CME",
        yahoo_continuous: "LE=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.025,
        point_value: 400.0,
        decimals: 3,
        delivery_months: GOLD_CYCLE,
        expiry_rule: ExpiryRule::DeliveryMonthEnd,
        roll_lead_days: 10,
        settlement: SettlementStyle::PhysicalDelivery,
        default_basis: CloseBasis::Settlement,
    },
    FuturesRootSpec {
        root: "HE",
        name: "Lean Hogs",
        category: FuturesCategory::Agriculture,
        exchange: "CME",
        yahoo_continuous: "HE=F",
        yahoo_suffix: "CME",
        currency: "USD",
        tick_size: 0.025,
        point_value: 400.0,
        decimals: 3,
        delivery_months: HOG_CYCLE,
        expiry_rule: ExpiryRule::TenthBiz,
        roll_lead_days: 7,
        settlement: SettlementStyle::CashSettled,
        default_basis: CloseBasis::Settlement,
    },
];

pub fn month_code(month: u8) -> char {
    MONTH_CODES
        .get(usize::from(month.saturating_sub(1)))
        .copied()
        .unwrap_or('H')
}

pub fn month_short_label(month: u8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "—",
    }
}

/// Finds a root specification by exact case-insensitive root code (`"ES"`, `"CL"`, `"6E"`).
pub fn root_by_code(code: &str) -> Option<&'static FuturesRootSpec> {
    let trimmed = code.trim();
    CATALOG
        .iter()
        .find(|spec| spec.root.eq_ignore_ascii_case(trimmed))
}

/// Resolves a linked chart symbol (`ES=F`, `/ES`, `ES1!`, `ESH27.CME`, `CLG27`, `GC=F`, etc.)
/// to its matching [`FuturesRootSpec`], preferring longer roots first (`MES` before `ES`).
pub fn resolve_root_from_symbol(symbol: &str) -> Option<&'static FuturesRootSpec> {
    let trimmed = symbol.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = trimmed
        .strip_prefix('/')
        .unwrap_or(trimmed)
        .split('.')
        .next()
        .unwrap_or(trimmed);
    let clean = clean
        .strip_suffix("=F")
        .or_else(|| clean.strip_suffix("1!"))
        .or_else(|| clean.strip_suffix("2!"))
        .unwrap_or(clean)
        .to_ascii_uppercase();

    if let Some(exact) = root_by_code(&clean) {
        return Some(exact);
    }

    // Match dated local symbols (`ESH27`, `CLG2027`, `6EH27`), checking longest roots first so
    // `MES` and `MNQ` never falsely match `ES`/`NQ` or `MGC` -> `GC`.
    let mut best: Option<&'static FuturesRootSpec> = None;
    for spec in CATALOG {
        if let Some(rest) = clean.strip_prefix(spec.root)
            && is_contract_month_suffix(rest)
            && best.is_none_or(|prev| spec.root.len() > prev.root.len())
        {
            best = Some(spec);
        }
    }
    best
}

fn is_contract_month_suffix(suffix: &str) -> bool {
    let mut chars = suffix.chars();
    let Some(code) = chars.next() else {
        return false;
    };
    if !MONTH_CODES.contains(&code) {
        return false;
    }
    let digits: &str = chars.as_str();
    (digits.len() == 1 || digits.len() == 2 || digits.len() == 4)
        && digits.bytes().all(|b| b.is_ascii_digit())
}

/// One scheduled delivery expiry along a root's forward curve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledContract {
    /// Zero-based index along the curve (`0` = M1 front month, `1` = M2, ...).
    pub index: usize,
    pub delivery_year: i32,
    pub delivery_month: u8,
    pub expiry: Date,
    pub local_symbol: String,
    pub yahoo_symbol: String,
}

/// Computes the next `count` unexpired delivery contracts for `spec` starting from `today`.
pub fn generate_expiries(
    spec: &FuturesRootSpec,
    today: Date,
    count: usize,
) -> Vec<ScheduledContract> {
    let mut out = Vec::with_capacity(count);
    let year = i32::from(today.year());
    let start_month = today.month() as u8;
    // Begin from the current month (or prior month for contracts that expire in the delivery month)
    // and walk forward up to 6 years.
    for year_offset in 0..7 {
        let y = year + year_offset;
        for &m in spec.delivery_months {
            if year_offset == 0 && m < start_month {
                continue;
            }
            let expiry = expiry_date(spec.expiry_rule, y, m);
            if expiry < today {
                continue;
            }
            let index = out.len();
            out.push(ScheduledContract {
                index,
                delivery_year: y,
                delivery_month: m,
                expiry,
                local_symbol: spec.local_symbol(y, m),
                yahoo_symbol: spec.yahoo_dated_symbol(y, m),
            });
            if out.len() >= count {
                return out;
            }
        }
    }
    out
}

/// Deterministic civil [`Date`] of last trading day under `rule` for delivery `(year, month)`.
pub fn expiry_date(rule: ExpiryRule, year: i32, month: u8) -> Date {
    let y = year as i16;
    let m = month as i8;
    match rule {
        ExpiryRule::ThirdFriday => nth_weekday(y, m, jiff::civil::Weekday::Friday, 3),
        ExpiryRule::FxThirdWednesdayMinus2 => {
            let wed = nth_weekday(y, m, jiff::civil::Weekday::Wednesday, 3);
            wed.yesterday().and_then(Date::yesterday).unwrap_or(wed)
        }
        ExpiryRule::PriorMonthTwentieth => {
            let (py, pm) = prev_month(y, m);
            prev_business_day(Date::constant(2000, 1, 1).with().year(py).month(pm).day(20).build().unwrap_or_else(|_| month_end(py, pm)))
        }
        ExpiryRule::PriorMonthEnd => {
            let (py, pm) = prev_month(y, m);
            prev_business_day(month_end(py, pm))
        }
        ExpiryRule::PriorMonthMinus3Biz => {
            let (py, pm) = prev_month(y, m);
            sub_business_days(prev_business_day(month_end(py, pm)), 2)
        }
        ExpiryRule::DeliveryMonthMinus3Biz => {
            sub_business_days(prev_business_day(month_end(y, m)), 2)
        }
        ExpiryRule::TreasuryDelivery => {
            sub_business_days(prev_business_day(month_end(y, m)), 7)
        }
        ExpiryRule::FourteenthBiz => {
            let d = Date::new(y, m, 14).unwrap_or_else(|_| month_end(y, m));
            prev_business_day(d)
        }
        ExpiryRule::DeliveryMonthEnd => prev_business_day(month_end(y, m)),
        ExpiryRule::TenthBiz => nth_business_day(y, m, 10),
    }
}

fn prev_month(year: i16, month: i8) -> (i16, i8) {
    if month <= 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

fn month_end(year: i16, month: i8) -> Date {
    let first = Date::new(year, month, 1).unwrap_or_else(|_| Date::constant(2026, 1, 1));
    let days = first.days_in_month();
    Date::new(year, month, days).unwrap_or(first)
}

fn is_weekday(d: Date) -> bool {
    !matches!(
        d.weekday(),
        jiff::civil::Weekday::Saturday | jiff::civil::Weekday::Sunday
    )
}

fn prev_business_day(mut d: Date) -> Date {
    while !is_weekday(d) {
        let Ok(prev) = d.yesterday() else { break };
        d = prev;
    }
    d
}

fn sub_business_days(mut d: Date, mut n: usize) -> Date {
    while n > 0 {
        let Ok(prev) = d.yesterday() else { break };
        d = prev;
        if is_weekday(d) {
            n -= 1;
        }
    }
    d
}

fn nth_business_day(year: i16, month: i8, n: usize) -> Date {
    let mut d = Date::new(year, month, 1).unwrap_or_else(|_| Date::constant(2026, 1, 1));
    let mut count = usize::from(is_weekday(d));
    while count < n {
        let Ok(next) = d.tomorrow() else { break };
        d = next;
        if is_weekday(d) {
            count += 1;
        }
    }
    d
}

fn nth_weekday(year: i16, month: i8, target: jiff::civil::Weekday, n: usize) -> Date {
    let mut d = Date::new(year, month, 1).unwrap_or_else(|_| Date::constant(2026, 1, 1));
    let mut hits = 0usize;
    for _ in 0..31 {
        if d.weekday() == target {
            hits += 1;
            if hits == n {
                return d;
            }
        }
        let Ok(next) = d.tomorrow() else { break };
        d = next;
    }
    d
}
