//! Numeric filters use the same values in the editor, in the table and on
//! the worker. A missing measurement never passes an enabled condition.
use super::{
    ALL_MAS, Cap, Extended, Filters, MaProximity, Metrics, MovingAverages, PERIODS, Preset,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum Metric {
    Adr,
    Atr,
    AverageVolume,
    BelowHigh,
    Breakout,
    Change,
    Gap,
    MarketCap,
    PostVolume,
    PreChange,
    PreVolume,
    Price,
    Turnover,
    Pullback,
    Range,
    Relative,
    RelativeAtTime,
    Return,
    Rsi,
    Volume,
    MaSelected,
    MaDistance,
    Open,
    High,
    Low,
    Previous,
    ChangeUsd,
    VolumeChange,
    HighN,
    LowN,
    FromLow,
    Ytd,
    Roc,
    TrueRange,
    AtrPercent,
    Sma,
    VsSma,
    Ema,
    VsEma,
    Wma,
    VsWma,
    Vwma,
    VsVwma,
    Rma,
    VsRma,
    Hma,
    VsHma,
    Dema,
    VsDema,
    Tema,
    VsTema,
    CrossSma,
    CrossEma,
    Macd,
    MacdSignal,
    MacdHist,
    BbTop,
    BbBottom,
    BbPercent,
    BbWidth,
    KcTop,
    KcBottom,
    Donchian,
    StandardDeviation,
    Volatility,
    Momentum,
    Cci,
    Mfi,
    Cmf,
    StochK,
    StochD,
    StochRsi,
    Williams,
    AroonUp,
    AroonDown,
    Ao,
    Uo,
    Adx,
    DiPlus,
    DiMinus,
    Bop,
    Candle,
    BullRun,
    BearRun,
    DistanceHigh52,
    DistanceLow52,
    /// Stable positions in the desktop edition's public-company registry.
    Report(u8),
    Growth(u8),
    Valuation(u8),
}
use Metric::*;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum Comparison {
    AtLeast,
    Above,
    AtMost,
    Below,
    Between,
}
use Comparison::*;
#[derive(
    Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize,
)]
pub enum Interval {
    #[default]
    Day,
    Week,
    Month,
}
impl Interval {
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Day => "D",
            Self::Week => "W",
            Self::Month => "M",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// Legacy saved filters always used the daily series.
    #[serde(default)]
    pub interval: Interval,
    pub comparison: Comparison,
    pub value: f64,
    pub upper: f64,
    /// Trading days, calendar months, or the zero-based MA index.
    pub period: u16,
}
/// A field's identity survives threshold changes and sorting.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Field {
    pub metric: Metric,
    pub interval: Interval,
    pub period: u16,
}
impl Field {
    pub fn rule(self, preset: Preset) -> Rule {
        Rule {
            interval: self.interval,
            period: self.period,
            ..self.metric.suggested(preset)
        }
    }
}
impl Rule {
    pub fn field(self, metric: Metric) -> Field {
        Field {
            metric,
            period: self.period,
            interval: self.interval,
        }
    }
    /// Legacy return and high rules store calendar months as a period on the daily series.
    pub fn horizon(self) -> String {
        if self.interval == Interval::Week {
            format!("{}W", self.period)
        } else if self.period.is_multiple_of(12) {
            format!("{}Y", self.period / 12)
        } else {
            format!("{}M", self.period)
        }
    }
    fn verdict(self, measurement: Option<f64>) -> Option<bool> {
        let v = measurement.filter(|n| n.is_finite())?;
        Some(match self.comparison {
            AtLeast => v >= self.value,
            Above => v > self.value,
            AtMost => v <= self.value,
            Below => v < self.value,
            Between => (self.value..=self.upper).contains(&v),
        })
    }
    pub fn accepts(self, measurement: Option<f64>) -> bool {
        self.verdict(measurement) == Some(true)
    }
    pub fn floor(self) -> Option<f64> {
        matches!(self.comparison, AtLeast | Above | Between).then_some(self.value)
    }
}
impl Metric {
    pub fn repeatable(self) -> bool {
        self.days() || self.months() || self.intervals() || self.statement() || self == MaDistance
    }
    pub fn intervals(self) -> bool {
        (self.days() && self != Adr)
            || matches!(
                self,
                Macd | MacdSignal
                    | MacdHist
                    | TrueRange
                    | Ao
                    | Uo
                    | Bop
                    | Candle
                    | BullRun
                    | BearRun
            )
    }
    pub fn financial(self) -> bool {
        matches!(self, Report(_) | Growth(_) | Valuation(_))
    }
    pub fn statement(self) -> bool {
        matches!(self, Report(_) | Growth(_))
    }
    pub const ALL: [Self; 86] = [
        Adr,
        Atr,
        AverageVolume,
        BelowHigh,
        Breakout,
        Change,
        Gap,
        MarketCap,
        PostVolume,
        PreChange,
        PreVolume,
        Price,
        Turnover,
        Pullback,
        Range,
        Relative,
        RelativeAtTime,
        Return,
        Rsi,
        Volume,
        MaSelected,
        MaDistance,
        Open,
        High,
        Low,
        Previous,
        ChangeUsd,
        VolumeChange,
        HighN,
        LowN,
        FromLow,
        Ytd,
        Roc,
        TrueRange,
        AtrPercent,
        Sma,
        VsSma,
        Ema,
        VsEma,
        Wma,
        VsWma,
        Vwma,
        VsVwma,
        Rma,
        VsRma,
        Hma,
        VsHma,
        Dema,
        VsDema,
        Tema,
        VsTema,
        CrossSma,
        CrossEma,
        Macd,
        MacdSignal,
        MacdHist,
        BbTop,
        BbBottom,
        BbPercent,
        BbWidth,
        KcTop,
        KcBottom,
        Donchian,
        StandardDeviation,
        Volatility,
        Momentum,
        Cci,
        Mfi,
        Cmf,
        StochK,
        StochD,
        StochRsi,
        Williams,
        AroonUp,
        AroonDown,
        Ao,
        Uo,
        Adx,
        DiPlus,
        DiMinus,
        Bop,
        Candle,
        BullRun,
        BearRun,
        DistanceHigh52,
        DistanceLow52,
    ];
    pub fn extended(self) -> bool {
        matches!(self, PostVolume | PreChange | PreVolume | RelativeAtTime)
    }
    pub fn months(self) -> bool {
        matches!(self, BelowHigh | Return)
    }
    pub fn days(self) -> bool {
        matches!(
            self,
            Adr | Atr
                | AverageVolume
                | Breakout
                | Range
                | Relative
                | Rsi
                | HighN
                | LowN
                | FromLow
                | Roc
                | AtrPercent
                | Sma
                | VsSma
                | Ema
                | VsEma
                | Wma
                | VsWma
                | Vwma
                | VsVwma
                | Rma
                | VsRma
                | Hma
                | VsHma
                | Dema
                | VsDema
                | Tema
                | VsTema
                | CrossSma
                | CrossEma
                | BbTop
                | BbBottom
                | BbPercent
                | BbWidth
                | KcTop
                | KcBottom
                | Donchian
                | StandardDeviation
                | Volatility
                | Momentum
                | Cci
                | Mfi
                | Cmf
                | StochK
                | StochD
                | StochRsi
                | Williams
                | AroonUp
                | AroonDown
                | Adx
                | DiPlus
                | DiMinus
        )
    }
    pub fn currency(self) -> bool {
        matches!(
            self,
            Price
                | Atr
                | Open
                | High
                | Low
                | Previous
                | ChangeUsd
                | HighN
                | LowN
                | TrueRange
                | Sma
                | Ema
                | Wma
                | Vwma
                | Rma
                | Hma
                | Dema
                | Tema
                | Macd
                | MacdSignal
                | MacdHist
                | BbTop
                | BbBottom
                | KcTop
                | KcBottom
                | StandardDeviation
                | Momentum
                | Ao
        )
    }
    pub fn number(self) -> bool {
        matches!(
            self,
            Rsi | CrossSma
                | CrossEma
                | BbPercent
                | Cci
                | Mfi
                | Cmf
                | StochK
                | StochD
                | StochRsi
                | Williams
                | AroonUp
                | AroonDown
                | Uo
                | Adx
                | DiPlus
                | DiMinus
                | Bop
                | Candle
                | BullRun
                | BearRun
        )
    }
    pub fn extra(self) -> bool {
        self > MaDistance
    }
    pub fn millions(self) -> bool {
        matches!(self, MarketCap | Turnover)
    }
    pub fn shares(self) -> bool {
        matches!(self, AverageVolume | Volume | PreVolume | PostVolume)
    }
    pub fn signed(self) -> bool {
        if self.financial() {
            return true;
        }
        matches!(
            self,
            Change
                | Gap
                | PreChange
                | Return
                | Breakout
                | ChangeUsd
                | VolumeChange
                | Ytd
                | Roc
                | Sma
                | VsSma
                | Ema
                | VsEma
                | Wma
                | VsWma
                | Vwma
                | VsVwma
                | Rma
                | VsRma
                | Hma
                | VsHma
                | Dema
                | VsDema
                | Tema
                | VsTema
                | CrossSma
                | CrossEma
                | Macd
                | MacdSignal
                | MacdHist
                | BbBottom
                | BbPercent
                | KcBottom
                | Momentum
                | Cci
                | Cmf
                | Williams
                | Ao
                | Bop
        )
    }
    pub fn suggested(self, preset: Preset) -> Rule {
        let months = preset.months() as u16;
        let (comparison, value, period) = match self {
            Adr => (AtLeast, 5., 20),
            Atr => (AtLeast, 1., 14),
            AverageVolume => (AtLeast, 1_000_000., 30),
            BelowHigh => (AtMost, 30., months),
            Breakout => (Above, 0., 20),
            Change | Gap | PreChange => (AtLeast, 3., 0),
            MarketCap => (AtLeast, 300., 0),
            PostVolume | PreVolume => (AtLeast, 10_000., 0),
            Price => (AtLeast, 2., 0),
            Turnover => (Above, 2., 0),
            Pullback => (AtMost, 2., 0),
            Range => (AtMost, 8., 5),
            Relative => (AtLeast, 1.5, 10),
            RelativeAtTime => (AtLeast, 1.5, 0),
            Return => (Above, 10., months),
            Rsi => (Below, 30., 14),
            Volume => (AtLeast, 1_000_000., 0),
            MaSelected => (AtMost, 0.25, 0),
            MaDistance => (AtMost, 1., 3),
            Open => (AtLeast, 5f64, 0),
            High => (AtLeast, 5f64, 0),
            Low => (AtLeast, 5f64, 0),
            Previous => (AtLeast, 5f64, 0),
            ChangeUsd => (Above, 0f64, 0),
            VolumeChange => (AtLeast, 50f64, 0),
            HighN => (AtLeast, 5f64, 20),
            LowN => (AtLeast, 5f64, 20),
            FromLow => (AtMost, 10f64, 20),
            Ytd => (Above, 0f64, 0),
            Roc => (Above, 0f64, 10),
            TrueRange => (AtLeast, 1f64, 0),
            AtrPercent => (AtLeast, 3f64, 14),
            Sma => (AtLeast, 5f64, 20),
            VsSma => (Above, 0f64, 20),
            Ema => (AtLeast, 5f64, 20),
            VsEma => (Above, 0f64, 20),
            Wma => (AtLeast, 5f64, 20),
            VsWma => (Above, 0f64, 20),
            Vwma => (AtLeast, 5f64, 20),
            VsVwma => (Above, 0f64, 20),
            Rma => (AtLeast, 5f64, 20),
            VsRma => (Above, 0f64, 20),
            Hma => (AtLeast, 5f64, 20),
            VsHma => (Above, 0f64, 20),
            Dema => (AtLeast, 5f64, 20),
            VsDema => (Above, 0f64, 20),
            Tema => (AtLeast, 5f64, 20),
            VsTema => (Above, 0f64, 20),
            CrossSma => (Above, 0f64, 20),
            CrossEma => (Above, 0f64, 21),
            Macd => (Above, 0f64, 0),
            MacdSignal => (Above, 0f64, 0),
            MacdHist => (Above, 0f64, 0),
            BbTop => (AtLeast, 5f64, 20),
            BbBottom => (AtLeast, 5f64, 20),
            BbPercent => (Above, 1f64, 20),
            BbWidth => (AtMost, 10f64, 20),
            KcTop => (AtLeast, 5f64, 20),
            KcBottom => (AtLeast, 5f64, 20),
            Donchian => (AtLeast, 90f64, 20),
            StandardDeviation => (AtLeast, 1f64, 20),
            Volatility => (AtLeast, 30f64, 20),
            Momentum => (Above, 0f64, 10),
            Cci => (Above, 100f64, 20),
            Mfi => (Below, 20f64, 14),
            Cmf => (Above, 0f64, 20),
            StochK => (Below, 20f64, 14),
            StochD => (Below, 20f64, 14),
            StochRsi => (Below, 20f64, 14),
            Williams => (Below, -80f64, 14),
            AroonUp => (AtLeast, 70f64, 25),
            AroonDown => (AtMost, 30f64, 25),
            Ao => (Above, 0f64, 0),
            Uo => (Above, 50f64, 0),
            Adx => (AtLeast, 25f64, 14),
            DiPlus => (Above, 25f64, 14),
            DiMinus => (Below, 25f64, 14),
            Bop => (Above, 0f64, 0),
            Candle => (AtLeast, 1f64, 0),
            BullRun => (AtLeast, 3f64, 0),
            BearRun => (AtLeast, 3f64, 0),
            DistanceHigh52 => (AtMost, 5f64, 0),
            DistanceLow52 => (AtMost, 5f64, 0),
            Report(_) | Valuation(_) => (AtLeast, 0., 0),
            Growth(_) => (AtLeast, 10., 1),
        };
        Rule {
            interval: Interval::Day,
            comparison,
            value,
            upper: (value * 2.0_f64).max(1.0),
            period,
        }
    }
    pub fn valid(self, rule: Rule) -> bool {
        let valid_number = |v: f64| v.is_finite() && v.abs() <= 1e16 && (self.signed() || v >= 0.);
        valid_number(rule.value)
            && (rule.interval == Interval::Day
                || self.intervals()
                || (self.months() && rule.interval == Interval::Week))
            && valid_number(rule.upper)
            && (rule.comparison != Between || rule.value <= rule.upper)
            && if self.days() {
                (1..=250).contains(&rule.period)
            } else if self.months() {
                (1..=if rule.interval == Interval::Week {
                    260
                } else {
                    60
                })
                    .contains(&rule.period)
            } else if let Report(key) = self {
                key < 62 && rule.period <= 4
            } else if let Growth(key) = self {
                // Period 0 ("latest") is only valid for Report; Growth requires FY/FQ/FH/TTM.
                key < 62 && (1..=4).contains(&rule.period)
            } else if let Valuation(key) = self {
                key < 9 && rule.period == 0
            } else if self == Candle {
                usize::from(rule.period) < super::PATTERNS.len()
            } else if self == MaSelected {
                rule.period == 0 && rule.comparison == AtMost
            } else if self == MaDistance {
                rule.period < 12
            } else {
                rule.period == 0
            }
    }
    /// Number of completed bars needed to compute this metric at `period`.
    pub fn required_bars(self, period: u16) -> usize {
        let n = usize::from(period);
        match self {
            Rsi | Atr | AtrPercent | Ema | VsEma | CrossEma | Rma | VsRma | Adx | DiPlus
            | DiMinus | KcTop | KcBottom | Dema | VsDema | Tema | VsTema | StochRsi => n * 6 + 1,
            Macd | MacdSignal | MacdHist => 150,
            Ao => 34,
            Uo => 29,
            Candle => 6,
            Hma | VsHma => n + (n as f64).sqrt().ceil() as usize,
            _ => n + 3,
        }
    }
    pub fn reading(self, m: &Metrics, cap: Cap, rule: Rule) -> Option<f64> {
        if let Some(result) = m.instances.get(&rule.field(self)) {
            return *result;
        }
        match self {
            Adr => m.adr,
            Atr => m.atr,
            AverageVolume => m.average,
            BelowHigh => m.below_high,
            Breakout => m
                .prior_high_20
                .filter(|v| *v > 0.)
                .map(|v| (m.price - v) * 100. / v),
            Change => m.change,
            Gap => m.gap,
            MarketCap => cap.value(),
            Price => Some(m.price),
            Turnover => Some(m.price * m.volume / 1_000_000.),
            Pullback => match (m.ma20, m.ma20_past, m.ma50) {
                (Some(short), Some(past), Some(long))
                    if short > past && short > long && m.price > long =>
                {
                    Some((m.price / short - 1.).abs() * 100.)
                }
                _ => None,
            },
            Range => m.range5,
            Relative => m.relative,
            Return => m.gain,
            Rsi => m.rsi,
            Volume => Some(m.volume),
            MaDistance => m
                .averages
                .distance(usize::from(rule.period))
                .map(|v| v.percent.abs()),
            _ => m.additional.get(&self).copied(),
        }
    }
}
/// A group counts distinct qualifying levels. Each separate MA distance rule remains mandatory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaRequirement {
    #[default]
    Any,
    AtLeast(u8),
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaSelection {
    pub mask: u16,
    pub requirement: MaRequirement,
    pub proximity: MaProximity,
}

impl Default for MaSelection {
    fn default() -> Self {
        Self {
            mask: ALL_MAS,
            requirement: MaRequirement::Any,
            proximity: MaProximity::default(),
        }
    }
}

impl MaSelection {
    pub fn required(self) -> u32 {
        match self.requirement {
            MaRequirement::Any => 1,
            MaRequirement::AtLeast(count) => u32::from(count),
            MaRequirement::All => self.mask.count_ones(),
        }
    }

    pub fn valid(self) -> bool {
        self.mask & !ALL_MAS == 0 && (1..=self.mask.count_ones()).contains(&self.required())
    }

    /// Return a mask in the same order as MovingAverages::levels for the result table.
    pub fn hits(self, averages: &MovingAverages, limit: f64) -> u16 {
        (0..averages.levels.len()).fold(0, |hits, i| {
            let bit = 1 << i;
            if self.mask & bit != 0 && averages.within(i, limit, self.proximity) {
                hits | bit
            } else {
                hits
            }
        })
    }
}

/// Unknown inputs are not failures. A definite failure still wins regardless of rule order.
fn all_conditions(results: impl Iterator<Item = Option<bool>>) -> Option<bool> {
    let mut matched = Some(true);
    for result in results {
        match result {
            Some(false) => return Some(false),
            None => matched = None,
            Some(true) => {}
        }
    }
    matched
}

impl Filters {
    fn base(&self, preset: Preset, id: Metric) -> Option<Rule> {
        let mut rule = id.suggested(preset);
        rule.value = match id {
            Price if self.price > 0. => self.price,
            MarketCap if self.cap_m > 0. => self.cap_m,
            Turnover if self.turnover_m > 0. => self.turnover_m,
            Adr if self.adr > 0. => self.adr,
            Return => self.gain?,
            BelowHigh => self.below_high?,
            Relative if self.relative > 0. => self.relative,
            Gap if self.gap > 0. => self.gap,
            Breakout if preset == Preset::Breakout => 0.,
            Pullback if preset == Preset::Pullback => 2.,
            Range if preset == Preset::Tight => 8.,
            Rsi if preset == Preset::Oversold => 30.,
            _ => return None,
        };
        rule.upper = rule.upper.max(rule.value * 2.);
        Some(rule)
    }
    pub fn rule(&self, preset: Preset, id: Metric) -> Option<Rule> {
        self.edits
            .get(&id)
            .copied()
            .unwrap_or_else(|| self.base(preset, id))
    }
    pub fn period(&self, preset: Preset, id: Metric) -> usize {
        usize::from(
            self.rule(preset, id)
                .filter(|v| id.valid(*v))
                .unwrap_or_else(|| id.suggested(preset))
                .period,
        )
    }
    pub fn set(&mut self, preset: Preset, id: Metric, value: Option<Rule>) -> bool {
        if value.is_some_and(|r| {
            !id.valid(r)
                || self
                    .repeats
                    .iter()
                    .any(|&(other, o)| o.field(other) == r.field(id))
        }) {
            return false;
        }
        if id == MaSelected {
            self.ma_selection = value.map(|_| self.ma_selection.unwrap_or_default());
        }
        let removed_ma = if id == MaDistance {
            self.rule(preset, MaDistance).map(|r| r.period)
        } else {
            None
        };
        let mut value = value;
        if value.is_none()
            && let Some(i) = self.repeats.iter().position(|v| v.0 == id)
        {
            value = Some(self.repeats.remove(i).1);
        }
        if value == self.base(preset, id) {
            self.edits.remove(&id);
        } else {
            self.edits.insert(id, value);
        }
        if let Some(period) = removed_ma
            && value.is_none_or(|rule| rule.period != period)
        {
            self.ma_proximity.remove(&period);
        }
        true
    }
    pub fn ma_selection(&self) -> Option<MaSelection> {
        self.ma_selection
    }
    pub fn set_ma_selection(&mut self, selection: MaSelection) -> bool {
        if self.ma_selection.is_none() || !selection.valid() {
            return false;
        }
        self.ma_selection = Some(selection);
        true
    }
    pub fn ma_proximity(&self, period: u16) -> MaProximity {
        self.ma_proximity.get(&period).copied().unwrap_or_default()
    }
    pub fn set_ma_proximity(&mut self, period: u16, mode: MaProximity) -> bool {
        if period >= 12 {
            return false;
        }
        if mode.is_default() {
            self.ma_proximity.remove(&period);
        } else {
            self.ma_proximity.insert(period, mode);
        }
        true
    }
    pub fn contains(&self, preset: Preset, key: Field) -> bool {
        self.active(preset).any(|(id, r)| r.field(id) == key)
    }
    /// Insert, edit or remove exactly one instance. A collision must never overwrite a sibling.
    pub fn edit(
        &mut self,
        preset: Preset,
        id: Metric,
        old: Option<Field>,
        next: Option<Rule>,
    ) -> bool {
        if old.is_some_and(|key| key.metric != id || !self.contains(preset, key))
            || next.is_some_and(|r| {
                !id.valid(r) || (Some(r.field(id)) != old && self.contains(preset, r.field(id)))
            })
        {
            return false;
        }
        if old.is_none() && self.rule(preset, id).is_some() {
            let Some(rule) = next else {
                return false;
            };
            if !id.repeatable() || self.repeats.len() >= 128 {
                return false;
            }
            self.repeats.push((id, rule));
        } else if let Some(key) = old
            && let Some(i) = self
                .repeats
                .iter()
                .position(|&(other, r)| r.field(other) == key)
        {
            if let Some(rule) = next {
                self.repeats[i].1 = rule;
            } else {
                self.repeats.remove(i);
            }
            if id == MaDistance && next.is_none_or(|r| r.period != key.period) {
                self.ma_proximity.remove(&key.period);
            }
        } else {
            return self.set(preset, id, next);
        }
        true
    }
    pub fn valid(&self, preset: Preset) -> bool {
        if self.repeats.len() > 128 {
            return false;
        }
        let mut seen = std::collections::BTreeSet::new();
        self.ma_selection.is_some() == self.rule(preset, MaSelected).is_some()
            && self.ma_selection.is_none_or(MaSelection::valid)
            && self.ma_proximity.keys().all(|&period| period < 12)
            && self.repeats.iter().all(|&(id, r)| {
                id.repeatable()
                    && self.rule(preset, id).is_some()
                    && self
                        .rule(preset, id)
                        .is_none_or(|base| base.field(id) != r.field(id))
                    && seen.insert(r.field(id))
            })
            && self.active(preset).all(|(id, rule)| id.valid(rule))
    }
    pub fn active(&self, preset: Preset) -> impl Iterator<Item = (Metric, Rule)> + '_ {
        self.primary(preset).chain(self.repeats.iter().copied())
    }
    pub(super) fn primary(&self, preset: Preset) -> impl Iterator<Item = (Metric, Rule)> + '_ {
        Metric::ALL
            .into_iter()
            .take_while(|id| !id.extra())
            .chain(self.edits.keys().copied().filter(|id| id.extra()))
            .filter_map(move |id| self.rule(preset, id).map(|r| (id, r)))
    }
    /// Avoid downloading older series for candidates already disqualified
    /// by an independent daily filter.
    pub fn matches_short_history(&self, preset: Preset, m: &Metrics, cap: Cap) -> bool {
        self.price_verdict(preset, m, cap, true) == Some(true)
    }
    pub fn matches_daily(&self, preset: Preset, m: &Metrics, cap: Cap) -> bool {
        self.price_verdict(preset, m, cap, false) == Some(true)
    }
    /// Only a conclusive match or failure can change a scan's saved membership.
    pub fn price_verdict(
        &self,
        preset: Preset,
        m: &Metrics,
        cap: Cap,
        only_daily: bool,
    ) -> Option<bool> {
        all_conditions(
            self.active(preset)
                .filter(|(id, r)| {
                    !only_daily
                        || (r.interval == Interval::Day
                            && (!id.months() || r.period <= 12)
                            && (id.financial()
                                || id.months()
                                || id.required_bars(r.period) <= Metrics::SHORT_DAILY_BARS))
                })
                .filter(|(id, _)| {
                    !id.extended() && !matches!(*id, MaDistance | MaSelected) && !id.financial()
                })
                .map(|(id, rule)| {
                    if let (MarketCap, Cap::AtLeast(floor)) = (id, cap) {
                        // Keep the provider's existing minimum-cap semantics. A floor alone
                        // cannot establish the exact cap on an unproven range.
                        return match rule.comparison {
                            AtLeast | Above if floor >= rule.value => Some(true),
                            Below if floor >= rule.value => Some(false),
                            AtMost if floor > rule.value => Some(false),
                            Between if floor > rule.upper => Some(false),
                            _ => None,
                        };
                    }
                    let value = id.reading(m, cap, rule);
                    if id == Pullback
                        && value.is_none()
                        && [m.ma20, m.ma20_past, m.ma50]
                            .into_iter()
                            .all(|v| v.is_some_and(f64::is_finite))
                    {
                        // The averages exist but do not form the required uptrend.
                        return Some(false);
                    }
                    rule.verdict(value)
                }),
        )
    }

    pub fn has_average_filter(&self, preset: Preset) -> bool {
        self.rule(preset, MaDistance).is_some() || self.rule(preset, MaSelected).is_some()
    }

    pub fn needs_long_averages(&self, preset: Preset) -> bool {
        self.ma_selection
            .is_some_and(|group| group.mask >> PERIODS.len() != 0)
            || self
                .active(preset)
                .any(|(id, rule)| id == MaDistance && usize::from(rule.period) >= PERIODS.len())
    }

    /// None means missing history could change this outcome. A known failure of an
    /// independent rule still disqualifies the row even if some other input is missing.
    pub fn average_verdict(&self, preset: Preset, m: &Metrics) -> Option<bool> {
        let averages = &m.averages;
        all_conditions(self.active(preset).map(|(id, rule)| match id {
            MaDistance => {
                let i = usize::from(rule.period);
                let limits = [rule.value, rule.upper];
                let n = if rule.comparison == Between { 2 } else { 1 };
                let value = averages.proximity_at(i, self.ma_proximity(rule.period), &limits[..n]);
                if value.is_none() {
                    // None also represents an existing level on the wrong side.
                    averages.distance(i)?;
                }
                Some(rule.accepts(value))
            }
            MaSelected => {
                let group = self.ma_selection.filter(|g| g.valid())?;
                let hits = group.hits(averages, rule.value).count_ones();
                if hits >= group.required() {
                    return Some(true);
                }
                let unknown = (0..averages.levels.len())
                    .filter(|&i| group.mask & (1 << i) != 0 && averages.distance(i).is_none())
                    .count() as u32;
                (hits + unknown < group.required()).then_some(false)
            }
            _ => Some(true),
        }))
    }

    pub fn matches_average(&self, preset: Preset, m: &Metrics) -> bool {
        self.average_verdict(preset, m) == Some(true)
    }

    pub fn matches(&self, preset: Preset, m: &Metrics, cap: Cap) -> bool {
        self.matches_daily(preset, m, cap)
            && self.matches_average(preset, m)
            && self.matches_financials(preset, m)
    }
    pub fn matches_financials(&self, preset: Preset, m: &Metrics) -> bool {
        self.financial_verdict(preset, m) == Some(true)
    }

    pub fn financial_verdict(&self, preset: Preset, m: &Metrics) -> Option<bool> {
        all_conditions(
            self.active(preset)
                .filter(|(id, _)| id.financial())
                .map(|(id, r)| r.verdict(id.reading(m, Cap::Unknown, r))),
        )
    }

    pub fn matches_extended(&self, preset: Preset, e: &Extended) -> bool {
        self.extended_verdict(preset, e) == Some(true)
    }

    pub fn extended_verdict(&self, preset: Preset, e: &Extended) -> Option<bool> {
        all_conditions(
            self.active(preset)
                .filter(|(id, _)| id.extended())
                .map(|(id, r)| {
                    r.verdict(match id {
                        PreVolume => e.pre_volume,
                        PostVolume => e.post_volume,
                        PreChange => e.pre_change,
                        RelativeAtTime => e.relative_at_time,
                        _ => None,
                    })
                }),
        )
    }
}
