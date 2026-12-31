//! What is drawn around and in place of a panel: the bar of a slot, its link menu, the table of a
//! sleeping panel, and the question about saved layouts. Pure views: `workspace::panel` owns the
//! state and acts on what they report.

pub mod bar;
pub mod benchmarks;
pub mod kept;
pub mod link;
pub mod options;
pub mod order_chains;
pub mod question;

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
        PanelKind::Positions
        | PanelKind::Orders
        | PanelKind::Trades
        | PanelKind::Balances
        | PanelKind::OrderTicket
        | PanelKind::BookTrader
        | PanelKind::Depth
        | PanelKind::TimeAndSales
        | PanelKind::Futures
        | PanelKind::Unknown(_) => Icon::CircleDashed,
    }
}
