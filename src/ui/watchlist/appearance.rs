//! Device-local presentation. The watchlist document remains readable and writable by
//! builds which predate these columns. A preset is a starting point, never a second copy
//! of the current choices.
use super::company::Reported;
use super::identity::Identity;
use crate::i18n::{tr, tr_c};
use crate::model::watchlist::{
    EntryId, WatchlistColumn as Basic, WatchlistDisplaySettings, WatchlistSortKey,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub(crate) enum Density {
    Slim,
    #[default]
    Compact,
    Comfortable,
    Detailed,
}

impl Density {
    pub const ALL: [Self; 4] = [Self::Slim, Self::Compact, Self::Comfortable, Self::Detailed];

    pub fn name(self) -> &'static str {
        match self {
            Self::Slim => tr!("Slim"),
            Self::Compact => tr!("Compact"),
            Self::Comfortable => tr!("Comfortable"),
            Self::Detailed => tr!("Detailed"),
        }
    }

    pub fn width(self) -> u16 {
        // The rail, if present, takes another 42 points.
        match self {
            Self::Slim => 178,
            Self::Compact => 258,
            Self::Comfortable => 318,
            Self::Detailed => 438,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
pub(crate) enum Field {
    Trend,
    Basic(Basic),
    PeriodChange,
    Bid,
    Ask,
    Spread,
    Previous,
    AverageVolume,
    RelativeVolume,
    Open,
    High,
    Low,
    YearHigh,
    YearLow,
    Distance,
    MarketCap,
    Ev,
    EvToEbitda,
    EarningsYield,
    FcfYield,
    Reported(Reported),
    Pe,
    Pb,
    Ps,
    Pcf,
    Eps,
    Shares,
    Earnings,
    Dividend,
    ExDate,
    Yield,
    Position,
    Profit,
    Alerts,
    Note,
}

impl Field {
    pub const ALL: &'static [Self] = &[
        Self::Trend,
        Self::Basic(Basic::Last),
        Self::Basic(Basic::Change),
        Self::Basic(Basic::ChangePercent),
        Self::Basic(Basic::Volume),
        Self::Basic(Basic::ExtendedHours),
        Self::Basic(Basic::Exchange),
        Self::Basic(Basic::Status),
        Self::PeriodChange,
        Self::Bid,
        Self::Ask,
        Self::Spread,
        Self::Previous,
        Self::AverageVolume,
        Self::RelativeVolume,
        Self::Open,
        Self::High,
        Self::Low,
        Self::YearHigh,
        Self::YearLow,
        Self::Distance,
        Self::MarketCap,
        Self::Pe,
        Self::Pb,
        Self::Ps,
        Self::Pcf,
        Self::Eps,
        Self::Shares,
        Self::Earnings,
        Self::Dividend,
        Self::ExDate,
        Self::Yield,
        Self::Position,
        Self::Profit,
        Self::Alerts,
        Self::Note,
        Self::Ev,
        Self::EvToEbitda,
        Self::EarningsYield,
        Self::FcfYield,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Trend => tr!("Price history"),
            Self::Basic(key) => key.accessibility_title(),
            Self::PeriodChange => tr!("Change over period"),
            Self::Bid => tr!("Bid"),
            Self::Ask => tr!("Ask"),
            Self::Spread => tr!("Spread"),
            Self::Previous => tr!("Previous close"),
            Self::AverageVolume => tr!("Avg. volume (30D)"),
            Self::RelativeVolume => tr!("Relative volume"),
            Self::Open => tr!("Opening price"),
            Self::High => tr!("High"),
            Self::Low => tr!("Low"),
            Self::YearHigh => tr!("52-week high"),
            Self::YearLow => tr!("52-week low"),
            Self::Distance => tr!("MA distance"),
            Self::MarketCap => tr!("Market cap"),
            Self::Ev => tr!("Enterprise value"),
            Self::EvToEbitda => tr!("EV/EBITDA"),
            Self::EarningsYield => tr!("Earnings yield"),
            Self::FcfYield => tr!("Free cash flow yield"),
            Self::Reported(m) => m.label(),
            Self::Pe => tr!("Price to earnings"),
            Self::Pb => tr!("Price to book"),
            Self::Ps => tr!("Price to sales"),
            Self::Pcf => tr!("Price to cash flow"),
            Self::Eps => tr!("Basic EPS"),
            Self::Shares => tr!("Shares outstanding"),
            Self::Earnings => tr!("Next earnings (expected)"),
            Self::Dividend => tr!("Last dividend amount"),
            Self::ExDate => tr!("Next ex-dividend date"),
            Self::Yield => tr!("Dividend yield"),
            Self::Position => tr!("Position"),
            Self::Profit => tr!("Unrealized P&L"),
            Self::Alerts => tr!("Alerts"),
            Self::Note => tr!("Note"),
        }
    }

    pub fn sort_key(self) -> Option<WatchlistSortKey> {
        if let Self::Basic(c) = self {
            c.sort_key()
        } else {
            None
        }
    }

    pub fn uses_prices(self) -> bool {
        match self {
            Self::Basic(c) => c.sort_key().is_some_and(WatchlistSortKey::live),
            Self::Bid
            | Self::Ask
            | Self::Spread
            | Self::Previous
            | Self::PeriodChange
            | Self::MarketCap
            | Self::Pe
            | Self::Pb
            | Self::Ps
            | Self::Pcf
            | Self::Yield
            | Self::Profit
            | Self::Distance
            | Self::Ev
            | Self::EvToEbitda
            | Self::EarningsYield
            | Self::FcfYield => true,
            _ => false,
        }
    }

    pub fn needs_history(self) -> bool {
        matches!(
            self,
            Self::Trend
                | Self::PeriodChange
                | Self::AverageVolume
                | Self::RelativeVolume
                | Self::Open
                | Self::High
                | Self::Low
                | Self::YearHigh
                | Self::YearLow
                | Self::Distance
        )
    }

    pub fn numeric(self) -> bool {
        !matches!(
            self,
            Self::Basic(Basic::Status | Basic::Exchange)
                | Self::Trend
                | Self::Earnings
                | Self::ExDate
                | Self::Alerts
                | Self::Note
        )
    }

    pub fn unit_choice(self) -> bool {
        matches!(
            self,
            Self::PeriodChange
                | Self::Distance
                | Self::Spread
                | Self::Profit
                | Self::Basic(Basic::Change | Basic::ChangePercent | Basic::ExtendedHours)
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Column {
    pub field: Field,
    pub visible: bool,
    /// Zero adapts to the space in the pane.
    pub width: u16,
    pub left: bool,
    pub decimals: Option<u8>,
    pub percent: bool,
    pub color: bool,
    pub days: u16,
    /// Smaller numbers stay longer. Display order breaks ties.
    pub priority: u8,
}

impl Column {
    pub fn new(field: Field, visible: bool) -> Self {
        let priority = match field {
            Field::Basic(Basic::Last) => 1,
            Field::Basic(Basic::ChangePercent) => 2,
            Field::Trend => 3,
            Field::Basic(Basic::Change) => 4,
            Field::Basic(Basic::Volume) => 5,
            _ => 6,
        };
        Self {
            field,
            visible,
            width: 0,
            left: field == Field::Note,
            decimals: None,
            percent: matches!(
                field,
                Field::Basic(Basic::ChangePercent | Basic::ExtendedHours)
                    | Field::PeriodChange
                    | Field::Distance
            ),
            color: matches!(
                field,
                Field::Trend
                    | Field::PeriodChange
                    | Field::Distance
                    | Field::Profit
                    | Field::Basic(
                        Basic::Change | Basic::ChangePercent | Basic::ExtendedHours | Basic::Status
                    )
            ),
            days: if field == Field::Distance { 20 } else { 30 },
            priority,
        }
    }

    pub fn heading(self) -> String {
        match self.field {
            Field::Basic(Basic::ChangePercent | Basic::Change) => {
                if self.percent {
                    Basic::ChangePercent.title()
                } else {
                    Basic::Change.title()
                }
            }
            Field::Basic(c) => c.title(),
            Field::Trend if self.days == 30 => tr_c!("sparkline column", "1M"),
            Field::Trend => return format!("{}D", self.days),
            Field::PeriodChange => return format!("Δ {}D", self.days),
            Field::Distance => return format!("Δ SMA {}", self.days),
            Field::Pe => "P/E",
            Field::Pb => "P/B",
            Field::Ps => "P/S",
            Field::Pcf => "P/CF",
            Field::Eps => "EPS",
            _ => self.field.title(),
        }
        .to_owned()
    }

    pub fn valid(&self) -> bool {
        (self.width == 0 || (36..=480).contains(&self.width))
            && self.decimals.is_none_or(|n| n <= 10)
            && (1..=3650).contains(&self.days)
            && (1..=99).contains(&self.priority)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListStyle {
    pub density: Density,
    pub height: u16,
    pub identity: Identity,
    pub separators: bool,
    pub shade_change: bool,
    pub section_count: bool,
    pub day_bar: bool,
    pub columns: Vec<Column>,
    /// Minimum width reserved before removing lower-priority columns.
    pub symbol_width: u16,
}

impl ListStyle {
    pub fn preset(density: Density) -> Self {
        let columns = Field::ALL
            .iter()
            .copied()
            .chain(Reported::ALL.iter().copied().map(Field::Reported))
            .map(|field| {
                let visible = match field {
                    Field::Basic(Basic::Last) => true,
                    Field::Basic(Basic::ChangePercent) | Field::Trend => density != Density::Slim,
                    Field::Basic(Basic::Change | Basic::Volume | Basic::Status) => {
                        density == Density::Detailed
                    }
                    _ => false,
                };
                Column::new(field, visible)
            })
            .collect();
        Self {
            density,
            height: match density {
                Density::Slim => 28,
                Density::Compact => 32,
                Density::Comfortable => 44,
                Density::Detailed => 36,
            },
            identity: Identity::row(density),
            separators: true,
            shade_change: false,
            section_count: true,
            day_bar: density != Density::Slim,
            columns,
            symbol_width: 0,
        }
    }

    pub fn from_display(d: &WatchlistDisplaySettings) -> Self {
        let mut style = Self::preset(if d.shows_description {
            Density::Comfortable
        } else {
            Density::Compact
        });
        style.identity.lead = d.symbol_display;
        for col in &mut style.columns {
            col.visible = match col.field {
                Field::Basic(c) => d.columns.contains(&c),
                Field::Trend => d.shows_chart,
                _ => false,
            };
        }
        style
    }

    pub fn height(&self) -> f32 {
        f32::from(self.height.max(self.identity.min_height()))
    }

    pub fn column(&self, field: Field) -> Option<&Column> {
        self.columns.iter().find(|c| c.field == field)
    }

    pub fn valid(&self) -> bool {
        let fields: HashSet<_> = self.columns.iter().map(|c| c.field).collect();
        self.identity.valid()
            && (24..=72).contains(&self.height)
            && (self.symbol_width == 0 || (64..=480).contains(&self.symbol_width))
            && self.columns.iter().all(Column::valid)
            && fields.len() == self.columns.len()
            && fields.len() == Field::ALL.len() + Reported::ALL.len()
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
pub(crate) enum Block {
    History,
    Ranges,
    Upcoming,
    Stats,
    Earnings,
    Position,
    Reaction,
    Statements,
    Dividends,
    Alerts,
    News,
    About,
    Averages,
}

impl Block {
    pub const ALL: [Block; 13] = [
        Self::History,
        Self::Ranges,
        Self::Upcoming,
        Self::Stats,
        Self::Earnings,
        Self::Position,
        Self::Reaction,
        Self::Statements,
        Self::Dividends,
        Self::Alerts,
        Self::News,
        Self::About,
        Self::Averages,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::History => tr!("Price history"),
            Self::Ranges => tr!("Ranges and volume"),
            Self::Upcoming => tr!("Upcoming events"),
            Self::Stats => tr!("Key stats"),
            Self::Earnings => tr!("Earnings history"),
            Self::Position => tr!("My position"),
            Self::Reaction => tr!("Price reaction"),
            Self::Statements => tr!("Financial statements"),
            Self::Dividends => tr!("Dividends"),
            Self::Alerts => tr!("My alerts"),
            Self::News => tr!("News"),
            Self::About => tr!("About"),
            Self::Averages => tr!("MA distance"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Section {
    pub block: Block,
    pub visible: bool,
    pub folded: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompanyStyle {
    pub density: Density,
    pub identity: Identity,
    pub chart: bool,
    pub sticky: bool,
    pub sections: Vec<Section>,
}

impl CompanyStyle {
    pub fn preset(density: Density) -> Self {
        let sections = Block::ALL
            .map(|block| Section {
                block,
                visible: match density {
                    Density::Slim => block == Block::Ranges,
                    Density::Compact => {
                        !matches!(block, Block::History | Block::About | Block::Reaction)
                    }
                    Density::Comfortable => block != Block::About,
                    Density::Detailed => true,
                },
                folded: density == Density::Compact
                    && matches!(block, Block::Statements | Block::Earnings | Block::Averages),
            })
            .into();
        Self {
            density,
            identity: Identity::company(density),
            chart: false,
            sticky: true,
            sections,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Look {
    pub list: ListStyle,
    pub company: CompanyStyle,
}

impl Look {
    pub fn preset(density: Density) -> Self {
        Self {
            list: ListStyle::preset(density),
            company: CompanyStyle::preset(density),
        }
    }

    pub fn from_display(d: &WatchlistDisplaySettings) -> Self {
        Self {
            list: ListStyle::from_display(d),
            company: CompanyStyle::preset(Density::Comfortable),
        }
    }

    pub fn valid(&self) -> bool {
        let sections = &self.company.sections;
        self.list.valid()
            && self.company.identity.valid()
            && sections.len() == Block::ALL.len()
            && sections
                .iter()
                .map(|s| s.block)
                .collect::<HashSet<_>>()
                .len()
                == sections.len()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Preferences {
    pub lists: BTreeMap<EntryId, Look>,
    pub named: BTreeMap<String, Look>,
    /// The old shared width remains the fallback for unedited lists.
    pub width: Option<u16>,
    pub widths: BTreeMap<EntryId, u16>,
    pub split: Option<u16>,
    pub folded: bool,
    pub order: BTreeMap<EntryId, (Field, bool)>,
}

impl Preferences {
    pub fn panel_width(&self, list: Option<EntryId>) -> u16 {
        list.and_then(|id| self.widths.get(&id).copied())
            .or(self.width)
            .unwrap_or_else(|| Density::Comfortable.width())
    }

    pub fn set_width(&mut self, list: Option<EntryId>, width: u16) {
        if let Some(list) = list {
            self.widths.insert(list, width);
        } else {
            self.width = Some(width);
        }
    }

    /// Only a whole-sidebar choice resizes the panel. Independent edits leave its
    /// measured width alone, as well as the other lists and the current navigation.
    pub fn apply(&mut self, list: EntryId, look: Look) {
        self.set_width(Some(list), look.list.density.width());
        self.lists.insert(list, look);
    }

    pub fn valid(&self) -> bool {
        self.width
            .iter()
            .chain(self.widths.values())
            .all(|w| (158..=640).contains(w))
            && self.split.is_none_or(|s| (1..1000).contains(&s))
            && self
                .lists
                .values()
                .chain(self.named.values())
                .all(Look::valid)
            && self.named.keys().all(|name| {
                !name.trim().is_empty()
                    && name.chars().count() <= 80
                    && !name.chars().any(char::is_control)
            })
    }

    pub fn matching(&self, look: &Look) -> Option<&str> {
        // Appearance can list many watchlists. Only construct the reference
        // columns and block lists once. Their labels are translated at draw time.
        static PRESETS: std::sync::LazyLock<[Look; 4]> =
            std::sync::LazyLock::new(|| Density::ALL.map(Look::preset));
        if PRESETS.contains(look) {
            Some(look.list.density.name())
        } else {
            self.named
                .iter()
                .find(|(_, saved)| *saved == look)
                .map(|(name, _)| name.as_str())
        }
    }

    pub fn title(&self, look: &Look) -> &str {
        self.matching(look).unwrap_or(tr!("Custom"))
    }

    pub fn preset_labels(&self, include_custom: bool) -> Vec<String> {
        Density::ALL
            .into_iter()
            .map(|d| d.name().to_owned())
            .chain(include_custom.then(|| tr!("Custom").to_owned()))
            .chain(self.named.keys().cloned())
            .collect()
    }
}
