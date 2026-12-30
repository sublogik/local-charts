//! The numbers are part of the file format. Never recycle one for another factor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unit {
    Money,
    PerShare,
    Shares,
    Percent,
    Times,
    Count,
    Days,
    Index,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Higher,
    Lower,
}

/// The figures a factor can truly have. Feeds send -1 or 0 for a value they do
/// not have yet, and such a figure must never be ranked as the cheapest one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Domain {
    /// Prices, sizes of a company and multiples: zero means no figure.
    Positive,
    /// Amounts, counts and ranges: zero is a real reading.
    NonNegative,
    /// 0 to 100.
    Oscillator,
    /// Percent from one price to another: a price cannot lose more than all of itself.
    PriceMove,
    /// A loss or a decline is a real reading.
    Signed,
}

impl Domain {
    pub fn contains(self, x: f32) -> bool {
        x.is_finite()
            && match self {
                Self::Positive => x > 0.0,
                Self::NonNegative => x >= 0.0,
                Self::Oscillator => (0.0..=100.0).contains(&x),
                Self::PriceMove => x >= -100.0,
                Self::Signed => true,
            }
    }
}

macro_rules! factors {
    ($($id:literal $name:ident $unit:ident $direction:ident $domain:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
        #[repr(u32)]
        pub enum Factor { $($name = $id),+ }

        impl Factor {
            pub const ALL: &[Self] = &[$(Self::$name),+];

            pub const fn id(self) -> u32 { self as u32 }

            pub const fn from_id(id: u32) -> Option<Self> {
                match id { $($id => Some(Self::$name),)+ _ => None }
            }

            pub const fn unit(self) -> Unit {
                match self { $(Self::$name => Unit::$unit),+ }
            }

            pub const fn direction(self) -> Direction {
                match self { $(Self::$name => Direction::$direction),+ }
            }

            pub const fn domain(self) -> Domain {
                match self { $(Self::$name => Domain::$domain),+ }
            }
        }
    };
}

// Money is in whole currency units. Percent is in percentage points.
factors! {
    1 Last PerShare Higher Positive,
    2 Open PerShare Higher Positive,
    3 High PerShare Higher Positive,
    4 Low PerShare Higher Positive,
    5 PreviousClose PerShare Higher Positive,
    6 Bid PerShare Higher Positive,
    7 Ask PerShare Lower Positive,
    8 Change Percent Higher PriceMove,
    9 Gap Percent Higher PriceMove,
    10 Range Percent Higher NonNegative,
    11 Volume Shares Higher NonNegative,
    12 AverageVolume Shares Higher NonNegative,
    13 DollarVolume Money Higher NonNegative,
    14 RelativeVolume Times Higher NonNegative,
    15 PreChange Percent Higher PriceMove,
    16 PostChange Percent Higher PriceMove,
    17 PreVolume Shares Higher NonNegative,
    18 PostVolume Shares Higher NonNegative,
    19 Trades Count Higher NonNegative,
    20 TradesPerMinute Count Higher NonNegative,
    21 VolumePerMinute Shares Higher NonNegative,
    22 High52Week PerShare Higher Positive,
    23 Low52Week PerShare Higher Positive,
    24 BelowHigh Percent Lower NonNegative,
    25 Return1Week Percent Higher PriceMove,
    26 Return1Month Percent Higher PriceMove,
    27 Return3Month Percent Higher PriceMove,
    28 Return6Month Percent Higher PriceMove,
    29 Return1Year Percent Higher PriceMove,
    30 Return3Year Percent Higher PriceMove,
    31 Return5Year Percent Higher PriceMove,
    32 YearToDate Percent Higher PriceMove,
    33 Adr Percent Higher NonNegative,
    34 Atr PerShare Higher NonNegative,
    35 Rsi Index Higher Oscillator,
    36 Sma20 PerShare Higher Positive,
    37 Sma50 PerShare Higher Positive,
    38 Sma200 PerShare Higher Positive,
    39 VsSma20 Percent Higher PriceMove,
    40 VsSma50 Percent Higher PriceMove,
    41 VsSma200 Percent Higher PriceMove,
    42 RelativeVolumeAtTime Times Higher NonNegative,
    43 AverageDollarVolume Money Higher NonNegative,
    44 DaysToEarnings Days Lower NonNegative,
    45 DaysSinceIpo Days Lower NonNegative,
    46 ShortableShares Shares Higher NonNegative,
    47 BorrowFee Percent Lower NonNegative,
    48 DaysToCover Days Higher NonNegative,
    49 OptionVolume Count Higher NonNegative,
    50 ImpliedVolatility Percent Higher Positive,
    51 PutCallRatio Times Lower NonNegative,
    52 OpenInterest Count Higher NonNegative,

    100 MarketCap Money Higher Positive,
    101 PriceToEarnings Times Lower Positive,
    102 PriceToBook Times Lower Positive,
    103 PriceToSales Times Lower Positive,
    104 PriceToCashFlow Times Lower Positive,
    105 DividendYield Percent Higher NonNegative,
    106 PayoutRatio Percent Higher NonNegative,
    107 RevenueGrowth Percent Higher Signed,
    108 EarningsGrowth Percent Higher Signed,
    109 EpsGrowth Percent Higher Signed,
    110 GrossMargin Percent Higher Signed,
    111 OperatingMargin Percent Higher Signed,
    112 NetMargin Percent Higher Signed,
    113 EbitdaMargin Percent Higher Signed,
    114 FreeCashFlowMargin Percent Higher Signed,
    115 ReturnOnEquity Percent Higher Signed,
    116 ReturnOnAssets Percent Higher Signed,
    117 Revenue Money Higher Signed,
    118 GrossProfit Money Higher Signed,
    119 OperatingIncome Money Higher Signed,
    120 NetIncome Money Higher Signed,
    121 EpsDiluted PerShare Higher Signed,
    122 SharesOutstanding Shares Higher Positive,
    123 Equity Money Higher Signed,
    124 TotalAssets Money Higher NonNegative,
    125 OperatingCashFlow Money Higher Signed,
    126 FreeCashFlow Money Higher Signed,
    127 Ebitda Money Higher Signed,
    128 DividendsPaid Money Higher NonNegative,
    129 DividendsPerShare PerShare Higher NonNegative,
    130 EarningsYield Percent Higher Signed,
    131 FreeCashFlowYield Percent Higher Signed,
}

impl Factor {
    /// Missing, or a figure this factor can have. The one rule for figures that
    /// are calculated, supplied by a feed or read from a file.
    pub(crate) fn valid(self, x: f32) -> bool {
        x.is_nan() || self.domain().contains(x)
    }
}
