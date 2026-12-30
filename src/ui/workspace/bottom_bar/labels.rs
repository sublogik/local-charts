use crate::i18n::tr;
use crate::model::bottom_bar::{Kind, range::Range};
use crate::ui::icons::Icon;
use local_charts_market_core::DataSource;

pub(super) fn name(kind: Kind) -> &'static str {
    use Kind::*;
    match kind {
        Ranges => tr!("Date ranges"),
        Date => tr!("Go to date"),
        Scale => tr!("Price scale"),
        Quotes => tr!("Pinned quotes"),
        Calendar => tr!("Economic events"),
        Company => tr!("Company events"),
        Alerts => tr!("Alerts"),
        Profit => tr!("Day P&L"),
        Feeds => tr!("Data sources"),
        Session => tr!("Trading session"),
        Clock => tr!("Clock"),
        Replay => tr!("Bar Replay"),
        Layout => tr!("Layout status"),
        Version => tr!("Version & updates"),
        Portfolio => tr!("Portfolio value"),
        Holdings => tr!("Portfolio movers"),
        Watchlist => tr!("Watchlist movers"),
        Breadth => tr!("Advances and declines"),
        Sectors => tr!("Sector funds"),
        Positions => tr!("Positions and orders"),
        Dividend => tr!("Next dividend"),
        Countdown => tr!("Bar countdown"),
        World => tr!("World clocks"),
        Sessions => tr!("Market sessions"),
        Note => tr!("Symbol note"),
        Headlines => tr!("News"),
    }
}

pub(super) fn icon(kind: Kind) -> Icon {
    use Kind::*;
    match kind {
        Ranges | Calendar | Dividend => Icon::Calendar,
        Date => Icon::ScrollToBar,
        Scale => Icon::Percent,
        Quotes => Icon::Waveform,
        Company => Icon::BuildingColumns,
        Alerts => Icon::Bell,
        Profit | Portfolio => Icon::Briefcase,
        Feeds | Breadth => Icon::BarChart,
        Session | Sessions => Icon::CloudSun,
        Clock | World => Icon::Clock,
        Replay => Icon::PlayCircle,
        Layout => Icon::Layers,
        Version => Icon::Download,
        Holdings => Icon::ChartUptrend,
        Watchlist => Icon::Watchlist,
        Sectors => Icon::PieChart,
        Positions => Icon::Exchange,
        Countdown => Icon::ClockArrow,
        Note => Icon::Pencil,
        Headlines => Icon::News,
    }
}

pub(super) fn range(r: Range) -> &'static str {
    match r {
        Range::Day => "1D",
        Range::FiveDays => "5D",
        Range::Month => "1M",
        Range::Quarter => "3M",
        Range::HalfYear => "6M",
        Range::Ytd => tr!("YTD"),
        Range::Year => "1Y",
        Range::FiveYears => "5Y",
        Range::All => tr!("All"),
    }
}

pub(super) fn source(s: DataSource) -> &'static str {
    match s {
        DataSource::Ibkr => "IBKR",
        DataSource::Yahoo => "Yahoo",
        _ => s.display_name(),
    }
}

pub(super) fn duration(ms: i64) -> String {
    let secs = ms.max(0) / 1_000;
    match secs {
        0..60 => tr!("{seconds} s", seconds = secs),
        60..3600 => tr!("{minutes}m", minutes = secs / 60),
        3600..86400 => tr!(
            "{hours}h {minutes}m",
            hours = secs / 3600,
            minutes = format!("{:02}", secs / 60 % 60)
        ),
        _ => tr!("{days}d", days = secs / 86400),
    }
}

/// Localize and sort the IANA list only when its inputs change. Prioritize
/// selected cities so a previous choice is always easy to remove.
#[derive(Default)]
pub(super) struct Zones {
    stamp: Option<(
        crate::i18n::Locale,
        local_charts_market_core::market::bucket::Grid,
        i64,
    )>,
    query: String,
    selected: Vec<super::ChartTimezone>,
    rows: Vec<(super::ChartTimezone, String, String)>,
}

impl Zones {
    pub(super) fn choices(
        &mut self,
        grid: local_charts_market_core::market::bucket::Grid,
        now: i64,
        search: &str,
        selected: &[super::ChartTimezone],
    ) -> &[(super::ChartTimezone, String, String)] {
        use super::ChartTimezone::*;
        let stamp = (crate::i18n::current(), grid, now.div_euclid(60_000));
        if self.stamp != Some(stamp) || self.query != search || self.selected != selected {
            self.stamp = Some(stamp);
            self.query = search.to_owned();
            self.selected = selected.to_vec();
            self.rows = crate::ui::settings::clock::matching(grid, now, search);
            let common = [
                System, Exchange, LosAngeles, Chicago, NewYork, Utc, London, Frankfurt, Tokyo,
            ];
            self.rows.sort_by_key(|(z, _, _)| {
                if *z == System || *z == Exchange {
                    return (0, 0);
                }
                if let Some(at) = selected.iter().position(|zone| zone == z) {
                    return (1, at);
                }
                (
                    2,
                    common
                        .iter()
                        .position(|zone| zone == z)
                        .unwrap_or(usize::MAX),
                )
            });
        }
        &self.rows
    }
}
