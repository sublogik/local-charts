//! What is drawn around and in place of a panel: the bar of a slot, its link menu, the table of a
//! sleeping panel, and the question about saved layouts. Pure views: `workspace::panel` owns the
//! state and acts on what they report.

pub mod bar;
pub mod benchmarks;
pub mod depth;
pub mod futures;
pub mod kept;
pub mod link;
pub mod options;
pub mod order_chains;
pub mod question;
pub mod tape;
pub mod trading;

use crate::model::panel::PanelKind;
use crate::ui::icons::Icon;

pub fn icon(kind: &PanelKind) -> Icon {
    match kind {
        PanelKind::Watchlist => Icon::List,
        PanelKind::Screener => Icon::Filter,
        PanelKind::Performance => Icon::ChartUptrend,
        PanelKind::News => Icon::News,
        PanelKind::OptionChain => Icon::ChainLinked,
        PanelKind::OrderChains => Icon::Repeat,
        PanelKind::Benchmarks => Icon::BarChart,
        PanelKind::Positions => Icon::Briefcase,
        PanelKind::Orders => Icon::Layers,
        PanelKind::Trades => Icon::ClockArrow,
        PanelKind::Balances => Icon::Banknote,
        PanelKind::Depth => Icon::Books,
        PanelKind::TimeAndSales => Icon::Waveform,
        PanelKind::Futures => Icon::LineWithMarkers,
        PanelKind::OrderTicket | PanelKind::BookTrader | PanelKind::Unknown(_) => {
            Icon::CircleDashed
        }
    }
}
