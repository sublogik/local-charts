//! What is drawn around and in place of a panel: the bar of a slot, its link menu, the table of a
//! sleeping panel, and the question about saved layouts. Pure views: `workspace::panel` owns the
//! state and acts on what they report.

pub mod bar;
pub mod kept;
pub mod link;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "Mounted by the independent trading panel host")
)]
pub mod options;
pub mod question;

use crate::model::panel::PanelKind;
use crate::ui::icons::Icon;

pub fn icon(kind: &PanelKind) -> Icon {
    match kind {
        PanelKind::Watchlist => Icon::List,
        PanelKind::Screener => Icon::Filter,
        PanelKind::Performance => Icon::ChartUptrend,
        PanelKind::Positions
        | PanelKind::Orders
        | PanelKind::Trades
        | PanelKind::Balances
        | PanelKind::OrderTicket
        | PanelKind::OptionChain
        | PanelKind::BookTrader
        | PanelKind::Depth
        | PanelKind::TimeAndSales
        | PanelKind::News
        | PanelKind::Futures
        | PanelKind::Unknown(_) => Icon::CircleDashed,
    }
}
