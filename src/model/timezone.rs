//! The time zone used on chart time axes, crosshair tags, bar markers, and bar tables.
//!
//! Kept in `model` so every layer (`model`, `ui`, `host`, `app`) can read the active choice
//! without importing `service`. The system offset provider is registered once at startup from
//! `lib.rs`, matching the pattern used by `model::pine::bundled`.

use local_charts_market_core::market::bucket::Grid;
use local_charts_pine::time::timezone::{Zone, resolve};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, OnceLock};

/// Time zone shown on chart scales, tooltips, and bar tables.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartTimezone {
    #[default]
    System,
    Utc,
    LosAngeles,
    Chicago,
    NewYork,
    SaoPaulo,
    London,
    Frankfurt,
    Athens,
    Moscow,
    Dubai,
    Mumbai,
    Bangkok,
    Singapore,
    Tokyo,
    Sydney,
    Exchange,
    City(City),
}

/// The position is private to this build. Settings and exported preferences hold the
/// full IANA identifier, so a database update cannot silently shift a saved choice.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct City(u16);

static CITIES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut names: Vec<_> = jiff::tz::TimeZoneDatabase::bundled()
        .available()
        .filter(|name| {
            name.as_str().split_once('/').is_some_and(|(region, _)| {
                matches!(
                    region,
                    "Africa"
                        | "America"
                        | "Antarctica"
                        | "Arctic"
                        | "Asia"
                        | "Atlantic"
                        | "Australia"
                        | "Europe"
                        | "Indian"
                        | "Pacific"
                )
            })
        })
        .map(|name| name.to_string())
        .collect();
    names.sort_unstable();
    names
});

impl TryFrom<String> for City {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        CITIES
            .binary_search(&name)
            .map(|index| Self(index as u16))
            .map_err(|_| "unknown IANA city")
    }
}

impl From<City> for String {
    fn from(city: City) -> Self {
        CITIES[usize::from(city.0)].clone()
    }
}

impl ChartTimezone {
    /// Stable in-memory indices for the original presets and exchange mode.
    const PRESETS: [Self; 17] = [
        Self::System,
        Self::Utc,
        Self::LosAngeles,
        Self::Chicago,
        Self::NewYork,
        Self::SaoPaulo,
        Self::London,
        Self::Frankfurt,
        Self::Athens,
        Self::Moscow,
        Self::Dubai,
        Self::Mumbai,
        Self::Bangkok,
        Self::Singapore,
        Self::Tokyo,
        Self::Sydney,
        Self::Exchange,
    ];

    /// A legacy city remains the same choice when selected in the larger list.
    pub fn cities() -> impl Iterator<Item = Self> {
        CITIES.iter().enumerate().map(|(index, name)| {
            Self::PRESETS
                .into_iter()
                .find(|zone| zone.iana_name() == Some(name.as_str()))
                .unwrap_or(Self::City(City(index as u16)))
        })
    }

    /// The IANA time zone identifier for city choices, or `"UTC"` for UTC.
    pub fn iana_name(self) -> Option<&'static str> {
        match self {
            Self::System | Self::Exchange => None,
            Self::City(city) => Some(CITIES[usize::from(city.0)].as_str()),
            Self::Utc => Some("UTC"),
            Self::LosAngeles => Some("America/Los_Angeles"),
            Self::Chicago => Some("America/Chicago"),
            Self::NewYork => Some("America/New_York"),
            Self::SaoPaulo => Some("America/Sao_Paulo"),
            Self::London => Some("Europe/London"),
            Self::Frankfurt => Some("Europe/Berlin"),
            Self::Athens => Some("Europe/Athens"),
            Self::Moscow => Some("Europe/Moscow"),
            Self::Dubai => Some("Asia/Dubai"),
            Self::Mumbai => Some("Asia/Kolkata"),
            Self::Bangkok => Some("Asia/Bangkok"),
            Self::Singapore => Some("Asia/Singapore"),
            Self::Tokyo => Some("Asia/Tokyo"),
            Self::Sydney => Some("Australia/Sydney"),
        }
    }

    /// Resolves the zone using IANA rules from [`local_charts_pine::time::timezone`].
    pub fn zone(self) -> Option<Zone> {
        self.iana_name().and_then(resolve)
    }

    /// Resolve once per axis. Exchange follows each chart's trading grid. Unknown UTC
    /// grids stay in UTC and custom grids keep the provider's own offset history.
    pub fn chart_zone(self, grid: Grid) -> Option<Zone> {
        if self != Self::Exchange {
            return self.zone();
        }
        match grid {
            Grid::Utc | Grid::WeekdayUtc => Some(Zone::Fixed(0)),
            Grid::Zoned(rules) => Some(Zone::Broker(rules)),
            Grid::Globex | Grid::Grains => Self::Chicago.zone(),
            Grid::Toronto => resolve("America/Toronto"),
            Grid::UsEquities
            | Grid::UsExtended
            | Grid::Us23h
            | Grid::Us24h
            | Grid::UsExtendedDays
            | Grid::CboeFull
            | Grid::Forex => Self::NewYork.zone(),
        }
    }

    pub fn chart_offset_secs(self, grid: Grid, epoch_ms: i64) -> i64 {
        self.chart_zone(grid).map_or_else(
            || system_offset_secs(epoch_ms),
            |zone| zone.offset_at(epoch_ms),
        )
    }

    /// Seconds east of UTC, or `None` when the system or a chart grid supplies the offset.
    pub fn offset_at(self, epoch_ms: i64) -> Option<i64> {
        self.zone().map(|z| z.offset_at(epoch_ms))
    }

    const fn index(self) -> u16 {
        match self {
            Self::System => 0,
            Self::Utc => 1,
            Self::LosAngeles => 2,
            Self::Chicago => 3,
            Self::NewYork => 4,
            Self::SaoPaulo => 5,
            Self::London => 6,
            Self::Frankfurt => 7,
            Self::Athens => 8,
            Self::Moscow => 9,
            Self::Dubai => 10,
            Self::Mumbai => 11,
            Self::Bangkok => 12,
            Self::Singapore => 13,
            Self::Tokyo => 14,
            Self::Sydney => 15,
            Self::Exchange => 16,
            Self::City(city) => Self::PRESETS.len() as u16 + city.0,
        }
    }

    fn from_index(index: u16) -> Self {
        if let Some(choice) = Self::PRESETS.get(usize::from(index)) {
            *choice
        } else {
            let id = index - Self::PRESETS.len() as u16;
            if usize::from(id) < CITIES.len() {
                Self::City(City(id))
            } else {
                Self::System
            }
        }
    }
}

/// Active chart time zone and its change revision packed into one atomic word:
/// bits 0-15 hold the `ChartTimezone` index, bits 16-63 hold the revision counter.
struct Active(AtomicU64);

const TZ_MASK: u64 = 0xffff;
const REVISION_SHIFT: u32 = 16;

impl Active {
    const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    fn timezone(&self) -> ChartTimezone {
        ChartTimezone::from_index((self.0.load(Ordering::Acquire) & TZ_MASK) as u16)
    }

    fn revision(&self) -> u64 {
        self.0.load(Ordering::Acquire) >> REVISION_SHIFT
    }

    fn set(&self, tz: ChartTimezone) {
        let state = u64::from(tz.index());
        // A repeat of what is already set is not a change, and repaints nothing.
        let _ = self
            .0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                let unchanged = old & TZ_MASK;
                (unchanged != state)
                    .then(|| state | ((old >> REVISION_SHIFT) + 1) << REVISION_SHIFT)
            });
    }
}

static ACTIVE: Active = Active::new();
static SYSTEM_OFFSET_PROVIDER: OnceLock<fn(i64) -> i64> = OnceLock::new();

#[cfg(test)]
thread_local! {
    /// A time zone one test thread asks for, so tests do not change what other threads see.
    static OVERRIDE: std::cell::Cell<Option<ChartTimezone>> = const { std::cell::Cell::new(None) };
}

/// Registers the function that resolves the system UTC offset at a given epoch millisecond.
/// Called once at startup from `lib.rs`.
pub fn set_system_offset_provider(provider: fn(i64) -> i64) {
    let _ = SYSTEM_OFFSET_PROVIDER.set(provider);
}

/// The chart time zone currently in use.
pub fn active_timezone() -> ChartTimezone {
    #[cfg(test)]
    if let Some(tz) = OVERRIDE.get() {
        return tz;
    }
    ACTIVE.timezone()
}

/// Switches the active chart time zone, bumping [`revision`] when it actually changed.
pub fn set_active_timezone(tz: ChartTimezone) {
    ACTIVE.set(tz);
}

/// Runs `body` with `tz` active on this thread only, restoring the previous choice afterwards.
#[cfg(test)]
pub fn with_timezone<R>(tz: ChartTimezone, body: impl FnOnce() -> R) -> R {
    struct Reset(Option<ChartTimezone>);
    impl Drop for Reset {
        fn drop(&mut self) {
            OVERRIDE.set(self.0);
        }
    }
    let _reset = Reset(OVERRIDE.get());
    OVERRIDE.set(Some(tz));
    body()
}

/// Changes whenever the active chart time zone changes, so open windows know to repaint.
pub fn revision() -> u64 {
    ACTIVE.revision()
}

/// The computer's offset. Tests without a registered provider use UTC.
pub fn system_offset_secs(epoch_ms: i64) -> i64 {
    SYSTEM_OFFSET_PROVIDER
        .get()
        .map_or(0, |provider| provider(epoch_ms))
}

/// Screens with no exchange, such as the economic calendar, use the computer's clock
/// for both local and exchange mode. Chart consumers pass their actual grid.
pub fn effective_offset_secs(epoch_ms: i64) -> i64 {
    active_timezone()
        .offset_at(epoch_ms)
        .unwrap_or_else(|| system_offset_secs(epoch_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_city_names_a_zone() {
        for tz in ChartTimezone::cities() {
            assert!(tz.zone().is_some(), "{:?}", tz.iana_name());
        }
        assert!(ChartTimezone::cities().any(|tz| tz == ChartTimezone::NewYork));
        let kathmandu = ChartTimezone::cities()
            .find(|tz| tz.iana_name() == Some("Asia/Kathmandu"))
            .unwrap();
        assert_eq!(
            kathmandu.offset_at(1_782_912_600_000),
            Some(5 * 3600 + 45 * 60)
        );
        assert!(
            serde_json::to_string(&kathmandu)
                .unwrap()
                .contains("Asia/Kathmandu")
        );
        assert!(serde_json::from_str::<ChartTimezone>(r#"{"city":"Mars/Olympus"}"#).is_err());
    }

    #[test]
    fn all_timezones_round_trip_index_and_serde() {
        let active = Active::new();
        for tz in ChartTimezone::PRESETS
            .into_iter()
            .chain(ChartTimezone::cities())
        {
            active.set(tz);
            assert_eq!(active.timezone(), tz);
            let json = serde_json::to_string(&tz).expect("serialize");
            let decoded: ChartTimezone = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(decoded, tz);
        }
        assert_eq!(ChartTimezone::from_index(u16::MAX), ChartTimezone::System);
        assert_eq!(
            serde_json::from_str::<ChartTimezone>(r#""new_york""#).unwrap(),
            ChartTimezone::NewYork
        );
    }

    #[test]
    fn exchange_uses_each_grid_and_its_offset_at_the_bar() {
        let zone = ChartTimezone::Exchange;
        let before = 1_772_953_140_000;
        let after = 1_772_953_200_000;
        for grid in [
            Grid::UsEquities,
            Grid::UsExtended,
            Grid::Us23h,
            Grid::Us24h,
            Grid::Toronto,
            Grid::Forex,
        ] {
            assert_eq!(zone.chart_offset_secs(grid, before), -5 * 3600);
            assert_eq!(zone.chart_offset_secs(grid, after), -4 * 3600);
        }
        assert_eq!(zone.chart_offset_secs(Grid::Utc, after), 0);
        assert_eq!(zone.chart_offset_secs(Grid::Globex, after), -6 * 3600);
        assert_eq!(
            zone.chart_offset_secs(Grid::Grains, after + 3_600_000),
            -5 * 3600
        );
        static RULES: local_charts_market_core::market::bucket::ZoneRules =
            local_charts_market_core::market::bucket::ZoneRules {
                name: "Custom/Exchange",
                first_offset_ms: 19_800_000,
                changes: &[(1_772_953_200_000, 20_700_000)],
                week_starts_sunday: false,
            };
        assert_eq!(zone.chart_offset_secs(Grid::Zoned(&RULES), before), 19_800);
        assert_eq!(zone.chart_offset_secs(Grid::Zoned(&RULES), after), 20_700);
    }

    #[test]
    fn active_bumps_revision_only_on_change() {
        let active = Active::new();
        assert_eq!(active.timezone(), ChartTimezone::System);
        assert_eq!(active.revision(), 0);

        active.set(ChartTimezone::Tokyo);
        assert_eq!(active.timezone(), ChartTimezone::Tokyo);
        assert_eq!(active.revision(), 1);

        active.set(ChartTimezone::Tokyo);
        assert_eq!(active.revision(), 1);

        active.set(ChartTimezone::Mumbai);
        assert_eq!(active.timezone(), ChartTimezone::Mumbai);
        assert_eq!(active.revision(), 2);
    }

    #[test]
    fn city_zones_follow_daylight_saving_transitions() {
        // 2026-01-15 12:00 UTC (winter) and 2026-07-01 13:30 UTC (summer).
        let winter_ms = 1_768_478_400_000;
        let summer_ms = 1_782_912_600_000;

        assert_eq!(ChartTimezone::System.offset_at(winter_ms), None);
        assert_eq!(ChartTimezone::Utc.offset_at(winter_ms), Some(0));

        // New York: EST (UTC-5) in winter, EDT (UTC-4) in summer.
        assert_eq!(
            ChartTimezone::NewYork.offset_at(winter_ms),
            Some(-5 * 3_600)
        );
        assert_eq!(
            ChartTimezone::NewYork.offset_at(summer_ms),
            Some(-4 * 3_600)
        );

        // Chicago: CST (UTC-6) in winter, CDT (UTC-5) in summer.
        assert_eq!(
            ChartTimezone::Chicago.offset_at(winter_ms),
            Some(-6 * 3_600)
        );
        assert_eq!(
            ChartTimezone::Chicago.offset_at(summer_ms),
            Some(-5 * 3_600)
        );

        // Los Angeles: PST (UTC-8) in winter, PDT (UTC-7) in summer.
        assert_eq!(
            ChartTimezone::LosAngeles.offset_at(winter_ms),
            Some(-8 * 3_600)
        );
        assert_eq!(
            ChartTimezone::LosAngeles.offset_at(summer_ms),
            Some(-7 * 3_600)
        );

        // London: GMT (UTC+0) in winter, BST (UTC+1) in summer.
        assert_eq!(ChartTimezone::London.offset_at(winter_ms), Some(0));
        assert_eq!(ChartTimezone::London.offset_at(summer_ms), Some(3_600));

        // Frankfurt (Berlin rule): CET (UTC+1) in winter, CEST (UTC+2) in summer.
        assert_eq!(ChartTimezone::Frankfurt.offset_at(winter_ms), Some(3_600));
        assert_eq!(
            ChartTimezone::Frankfurt.offset_at(summer_ms),
            Some(2 * 3_600)
        );

        // Athens: EET (UTC+2) in winter, EEST (UTC+3) in summer.
        assert_eq!(ChartTimezone::Athens.offset_at(winter_ms), Some(2 * 3_600));
        assert_eq!(ChartTimezone::Athens.offset_at(summer_ms), Some(3 * 3_600));

        // Sydney (southern hemisphere): AEDT (UTC+11) in January, AEST (UTC+10) in July.
        assert_eq!(ChartTimezone::Sydney.offset_at(winter_ms), Some(11 * 3_600));
        assert_eq!(ChartTimezone::Sydney.offset_at(summer_ms), Some(10 * 3_600));

        // Year-round fixed zones.
        assert_eq!(ChartTimezone::Moscow.offset_at(winter_ms), Some(3 * 3_600));
        assert_eq!(ChartTimezone::Moscow.offset_at(summer_ms), Some(3 * 3_600));
        assert_eq!(ChartTimezone::Dubai.offset_at(summer_ms), Some(4 * 3_600));
        assert_eq!(
            ChartTimezone::Mumbai.offset_at(summer_ms),
            Some(5 * 3_600 + 1_800)
        );
        assert_eq!(ChartTimezone::Tokyo.offset_at(summer_ms), Some(9 * 3_600));
    }

    #[test]
    fn sao_paulo_historical_daylight_saving() {
        // In 2018, Brazil observed DST in summer: 14:00 UTC on January 10, 2018 was 12:00 local (UTC-2).
        // 1_515_592_800_000 is 2018-01-10T14:00:00Z.
        let jan_10_2018_14_00_utc_ms = 1_515_592_800_000;
        assert_eq!(
            ChartTimezone::SaoPaulo.offset_at(jan_10_2018_14_00_utc_ms),
            Some(-2 * 3_600)
        );

        // After DST abolition in 2019, São Paulo is permanently UTC-3 year-round.
        // 1_768_053_600_000 is 2026-01-10T14:00:00Z.
        let jan_10_2026_14_00_utc_ms = 1_768_053_600_000;
        assert_eq!(
            ChartTimezone::SaoPaulo.offset_at(jan_10_2026_14_00_utc_ms),
            Some(-3 * 3_600)
        );
    }
}
