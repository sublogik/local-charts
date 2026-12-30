//! The pages of the person's Interactive Brokers account: Positions, Orders, Trades and Balances.
//! Each is a tab, and each can only look. They draw what `host::account` holds.

pub mod balances;
pub mod bands;
pub mod bar;
pub mod flex_form;
#[cfg(test)]
mod gallery_tests;
pub(crate) mod holdings;
pub mod list;
pub mod orders;
pub mod positions;
pub mod settings;
pub(crate) mod summary;
pub mod text;
pub mod trades;

use crate::clock::now_ms;
use crate::host::account::{AccountHost, AccountView};
use crate::i18n::{datetime, tr};
use crate::model::timezone::effective_offset_secs;
use crate::model::watchlist::WatchlistInstrument;
use crate::service::watchlist_quotes::QuoteAccess;
use crate::trading::ibkr::port::Interest;
use crate::trading::ibkr::snapshot::{Presence, ReadOnlyReason, State};
use crate::trading::ibkr::standing::{AccountId, Standing};
use crate::ui::icons::Icon;
use crate::ui::kit::{self, REGULAR, Tone, size};
use crate::ui::theme;
use eframe::egui::{self, Ui};
use local_charts_market_core::InstrumentId;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use text::Mask;

#[cfg(test)]
pub(crate) fn example_holdings() -> AccountView {
    use crate::trading::ibkr::{
        contract::{AssetKind, Contract, ContractId},
        event::PositionNews,
        snapshot::{Position, Snapshot},
    };
    use std::sync::Arc;

    let paper = AccountId::new("example-paper");
    let live = AccountId::new("example-live");
    let holding = |account: &AccountId, quantity| {
        Position::new(PositionNews {
            account: account.clone(),
            quantity,
            average_cost: 100.,
            contract: Contract {
                id: ContractId {
                    currency: "USD".into(),
                    conid: 100,
                    ..Default::default()
                },
                kind: AssetKind::Stock,
                symbol: "OMBR".into(),
                listing_exchange: "NASDAQ".into(),
                ..Default::default()
            },
        })
    };
    let mut view = AccountView {
        snapshot: Arc::new(Snapshot {
            accounts: vec![paper.clone(), live.clone()],
            positions: Arc::new(vec![holding(&paper, 12.5), holding(&live, 77.)]),
            presence: Presence::Found,
            state: State::Ready,
            confirmed_ms: Some(now_ms()),
            ..Default::default()
        }),
        state: State::Ready,
        ..Default::default()
    };
    view.standings.set(paper, Standing::Paper);
    view.standings.set(live, Standing::Live);
    view
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    #[default]
    Positions,
    Orders,
    Trades,
    Balances,
}

impl Page {
    pub const ALL: [Self; 4] = [Self::Positions, Self::Orders, Self::Trades, Self::Balances];

    pub fn title(self) -> &'static str {
        match self {
            Self::Positions => tr!("Positions"),
            Self::Orders => tr!("Orders"),
            Self::Trades => tr!("Trades"),
            Self::Balances => tr!("Balances"),
        }
    }

    pub const fn icon(self) -> Icon {
        match self {
            Self::Positions => Icon::PieChart,
            Self::Orders => Icon::List,
            Self::Trades => Icon::Clock,
            Self::Balances => Icon::Banknote,
        }
    }

    const fn slug(self) -> &'static str {
        match self {
            Self::Positions => "positions",
            Self::Orders => "orders",
            Self::Trades => "trades",
            Self::Balances => "balances",
        }
    }
}

/// How much room a page has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Room {
    Small,
    Middle,
    Large,
}

impl Room {
    fn of(width: f32) -> Self {
        if width < 420.0 {
            Self::Small
        } else if width < 760.0 {
            Self::Middle
        } else {
            Self::Large
        }
    }
}

/// What a page draws with.
pub struct Look<'a> {
    pub view: &'a AccountView,
    pub page: Page,
    pub mask: Mask,
    pub room: Room,
    /// The accounts chosen, all of one standing.
    pub accounts: &'a [AccountId],
    pub standing: Option<Standing>,
    pub quotes: &'a QuoteAccess,
    pub quote_owner: u64,
}

impl Look<'_> {
    /// Whether the column or figure `slug` shows: its default, unless the person turned it over.
    fn shows(&self, slug: &str, default: bool) -> bool {
        let name = format!("{}.{slug}", self.page.slug());
        default != self.view.choices.flipped.contains(&name)
    }
}

/// `14:03:07` today, `Oct 9, 14:03` before.
pub(crate) fn clock(ms: i64) -> String {
    let day = |ms: i64| (ms + effective_offset_secs(ms) * 1_000).div_euclid(86_400_000);
    if day(ms) == day(now_ms()) {
        return clock_only(ms);
    }
    let seconds = (ms.div_euclid(1_000) + effective_offset_secs(ms)).rem_euclid(86_400);
    let time = (seconds / 3_600, seconds % 3_600 / 60, 0);
    datetime::month_day_time(civil(ms), time, false)
}

fn clock_only(ms: i64) -> String {
    let seconds = (ms.div_euclid(1_000) + effective_offset_secs(ms)).rem_euclid(86_400);
    let (hours, minutes) = (seconds / 3_600, seconds % 3_600 / 60);
    format!("{hours:02}:{minutes:02}:{:02}", seconds % 60)
}

/// The day `ms` falls on for the person.
fn civil(ms: i64) -> (i64, i64, i64) {
    let days = (ms.div_euclid(1_000) + effective_offset_secs(ms)).div_euclid(86_400);
    local_charts_market_core::calendar::civil_from_days(days)
}

fn set_hidden(host: &AccountHost, hides_amounts: bool) {
    host.set_hidden(hides_amounts);
}

/// Where the first of the page's own quote owners is; a tab adds its number.
const QUOTE_OWNERS: u64 = 1 << 58;
/// A page not drawn for this long starts over as one that was asleep.
const AWAY_MS: i64 = 1_500;
/// After this long out of sight a tab gives up what it read.
const REST_MS: i64 = 30_000;

/// What the tab asks of the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Wish {
    Chart(Box<WatchlistInstrument>),
    /// Settings ▸ Market Data ▸ Interactive Brokers.
    Settings,
}

pub struct AccountTab {
    id: u64,
    page: Page,
    /// One account, or all of them.
    chosen: Option<AccountId>,
    positions: positions::PositionsState,
    orders: orders::OrdersState,
    trades: trades::TradesState,
    balances: balances::BalancesState,
    drawn_ms: i64,
    drawn_page: Option<Page>,
    /// Since when the page has been in sight without a break.
    shown_since_ms: i64,
    rested: bool,
}

impl AccountTab {
    pub fn new(id: u64, page: Page) -> Self {
        Self {
            id,
            page,
            chosen: None,
            positions: Default::default(),
            orders: Default::default(),
            trades: Default::default(),
            balances: Default::default(),
            drawn_ms: 0,
            drawn_page: None,
            shown_since_ms: 0,
            rested: true,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn page(&self) -> Page {
        self.page
    }

    pub fn title(&self) -> &'static str {
        self.page.title()
    }

    /// Gives up what was read once the tab has been out of sight for a while. The app calls it on
    /// its own clock, because a hidden tab is not drawn.
    pub fn rest(&mut self, now_ms: i64) {
        if !self.rested && now_ms - self.drawn_ms > REST_MS {
            self.rested = true;
            self.positions.sleep();
            self.trades.sleep();
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, host: &AccountHost, quotes: &QuoteAccess) -> Option<Wish> {
        let now = now_ms();
        if self.drawn_page != Some(self.page) || now - self.drawn_ms > AWAY_MS {
            self.shown_since_ms = now;
        }
        self.drawn_page = Some(self.page);
        self.drawn_ms = now;
        self.rested = false;
        let view = host.view();
        let (accounts, standing) = accounts_of(&view, self.chosen.as_ref());
        let look = Look {
            view: &view,
            page: self.page,
            mask: Mask(view.choices.hides_amounts),
            room: Room::of(ui.available_width()),
            accounts: &accounts,
            standing,
            quotes,
            quote_owner: QUOTE_OWNERS + self.id,
        };
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        ui.painter()
            .rect_filled(ui.max_rect(), 0.0, theme::background());
        let mut wish = None;
        egui::Panel::top(egui::Id::unique(("account-bar", self.id)))
            .exact_size(kit::bar::HEIGHT)
            .frame(egui::Frame::new())
            .show_separator_line(true)
            .show(ui, |ui| {
                wish = bar::show(ui, host, &look, &mut self.page, &mut self.chosen);
            });
        if let Some(more) = self.body(ui, host, &look, now) {
            wish = Some(more);
        }
        let showing = view.choices.is_on;
        let interest = Interest {
            showing,
            orders: showing && self.page == Page::Orders,
            positions: (showing && self.page == Page::Positions)
                .then(|| self.positions.in_view.clone()),
        };
        host.show(self.id, interest);
        // Often enough that the reader keeps on reading for a page that nothing else moves.
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        wish
    }

    fn body(&mut self, ui: &mut Ui, host: &AccountHost, look: &Look, now: i64) -> Option<Wish> {
        let view = look.view;
        if !view.choices.is_on {
            let rect = ui.available_rect_before_wrap();
            let clicked = message(
                ui,
                rect,
                tr!("The account pages are off"),
                tr!("Nothing is connected to your account."),
                Some(tr!("Turn On")),
            );
            if clicked {
                host.set_choices(crate::host::account::Choices {
                    is_on: true,
                    ..host.choices()
                });
            }
            return None;
        }
        let kept_trades = look.page == Page::Trades && !look.accounts.is_empty();
        if view.snapshot.accounts.is_empty() && !kept_trades {
            let rect = ui.available_rect_before_wrap();
            match view.state {
                State::Lost(reason) => {
                    let (title, detail) = if view.snapshot.presence == Presence::Absent {
                        (
                            tr!("No Trader Workstation or IB Gateway found"),
                            tr!("Start one of them on this computer and sign in."),
                        )
                    } else {
                        (tr!("Not connected"), bands::lost(reason))
                    };
                    let label = match reason {
                        crate::trading::ibkr::snapshot::LostReason::Moved => tr!("Follow It"),
                        _ => tr!("Try Again"),
                    };
                    if message(ui, rect, title, detail, Some(label)) {
                        if matches!(reason, crate::trading::ibkr::snapshot::LostReason::Moved) {
                            host.follow();
                        } else {
                            host.look_again();
                        }
                    }
                }
                _ => kit::loading::message(
                    ui,
                    rect,
                    tr!("Connecting to Trader Workstation or IB Gateway…"),
                ),
            }
            return None;
        }
        bands::show(ui, host, look, now);
        let summary = summary::visible(look);
        let asleep = self.asleep_since(look, summary.shows_result);
        self.strip(ui, look, asleep);
        summary::show(ui, summary);
        // Old figures stay, and look old.
        let is_lost = matches!(view.state, State::Lost(_));
        let opacity = match look.page {
            Page::Trades => 1.0,
            _ if is_lost => 0.65,
            _ if asleep.is_some() => 0.72,
            _ => 1.0,
        };
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(ui.available_rect_before_wrap())
                .id_salt(look.page.slug()),
        );
        child.multiply_opacity(opacity);
        let chart = match look.page {
            Page::Positions => positions::show(&mut child, &mut self.positions, look),
            Page::Orders => orders::show(&mut child, &mut self.orders, look),
            Page::Trades => match trades::show(&mut child, &mut self.trades, host, look)? {
                trades::Asked::Chart(instrument) => Some(instrument),
                trades::Asked::SetUpFlex => return Some(Wish::Settings),
            },
            Page::Balances => {
                balances::show(&mut child, &mut self.balances, look);
                None
            }
        };
        chart.map(chart_wish)
    }

    /// The oldest visible result left over from a previous visit or a stream that ended.
    fn asleep_since(&self, look: &Look, shows_result: bool) -> Option<i64> {
        let snapshot = &look.view.snapshot;
        let asleep =
            |at: Option<i64>, ended: bool| at.filter(|&at| ended || at < self.shown_since_ms);
        let accounts = look.accounts.iter().filter_map(|account| {
            let figures = snapshot.figures.get(account)?;
            asleep(figures.results_ms, figures.results_ended)
        });
        match look.page {
            Page::Positions => {
                let in_view = &self.positions.in_view;
                snapshot
                    .positions
                    .iter()
                    .filter(|position| {
                        let news = &position.news;
                        look.accounts.contains(&news.account)
                            && (in_view.is_empty()
                                || in_view
                                    .contains(&(news.account.clone(), news.contract.id.conid)))
                    })
                    .filter_map(|position| asleep(position.results_ms, position.results_ended))
                    .chain(shows_result.then(|| accounts.min()).flatten())
                    .min()
            }
            Page::Balances => accounts.min(),
            Page::Orders | Page::Trades => None,
        }
    }

    /// The line under the bands: live or paper, what the page is narrowed to, and how fresh it is.
    fn strip(&mut self, ui: &mut Ui, look: &Look, asleep: Option<i64>) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(12, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(10.0, 7.0);
                    ui.set_row_height(kit::search_box::COMPACT_HEIGHT);
                    match look.standing {
                        Some(Standing::Live) => {
                            kit::status_badge(ui, tr!("LIVE"), Tone::Warning);
                        }
                        Some(Standing::Paper) => {
                            kit::status_badge(ui, tr!("PAPER"), Tone::Neutral);
                        }
                        None => {}
                    }
                    match look.page {
                        Page::Orders => orders::controls(ui, &mut self.orders, look),
                        Page::Trades => trades::controls(ui, &mut self.trades),
                        Page::Positions | Page::Balances => {}
                    }
                    let search = match look.page {
                        Page::Positions => Some(&mut self.positions.search),
                        Page::Orders => Some(&mut self.orders.search),
                        Page::Trades => Some(&mut self.trades.search),
                        Page::Balances => None,
                    };
                    if let Some(search) = search {
                        let id = egui::Id::unique(("account-search", self.id, look.page));
                        let size = egui::vec2(180.0, kit::search_box::COMPACT_HEIGHT);
                        ui.allocate_ui(size, |ui| {
                            kit::search_box::compact_search_box(
                                ui,
                                Icon::Magnifier,
                                search,
                                false,
                                tr!("Search"),
                                id,
                                false,
                            );
                        });
                    }
                    Self::freshness(ui, look, asleep);
                });
            });
        kit::panel_divider(ui);
    }

    fn freshness(ui: &mut Ui, look: &Look, asleep: Option<i64>) {
        let snapshot = &look.view.snapshot;
        let word = |ui: &mut Ui, text: &str| {
            ui.label(kit::text(
                text,
                size::SUBHEADLINE,
                REGULAR,
                theme::text_secondary(),
            ))
        };
        match look.view.state {
            State::Connecting | State::Confirming => {
                ui.add(kit::loading::LoadingIndicator::new().size(12.0));
                word(ui, tr!("Reading your account…"));
            }
            State::Ready | State::ReadOnly(_) => {
                if let Some(heard) = asleep {
                    ui.add(kit::loading::LoadingIndicator::new().size(12.0));
                    word(ui, &tr!("Snapshot · {time}", time = clock(heard)));
                } else if let Some(at) = snapshot.confirmed_ms {
                    word(ui, &tr!("Confirmed {time}", time = clock(at)));
                }
                // Ready confirms the account data. These pages can only read it,
                // regardless of how the other program's API is configured.
                let access = word(ui, tr!("Read only"));
                if let State::ReadOnly(reason) = look.view.state
                    && let Some(why) = read_only(reason)
                {
                    access.on_hover_text(why);
                }
            }
            State::Off | State::Lost(_) => {}
        }
    }
}

/// Why nothing could be changed even by an app that can; the bands ask the rest.
fn read_only(reason: ReadOnlyReason) -> Option<&'static str> {
    match reason {
        ReadOnlyReason::ReadOnlyApi => Some(tr!("Read-Only API is on in the program's settings.")),
        ReadOnlyReason::ResendsOrders => Some(tr!(
            "The program is set to keep and resend orders after an outage."
        )),
        ReadOnlyReason::SettingsUnknown => {
            Some(tr!("The program does not say how its API is set."))
        }
        ReadOnlyReason::OrdersRefused => Some(tr!("The program does not hand over its orders.")),
        ReadOnlyReason::UnconfirmedAccount | ReadOnlyReason::Gap => None,
    }
}

/// The accounts a page is of. Live and paper ones never stand together: with none chosen, the ones
/// of the first account's standing. With no connection, the ones known from before.
fn accounts_of(
    view: &AccountView,
    chosen: Option<&AccountId>,
) -> (Vec<AccountId>, Option<Standing>) {
    let mut all = view.snapshot.accounts.clone();
    if all.is_empty() {
        all = view
            .standings
            .known()
            .map(|(account, _)| account.clone())
            .collect();
    }
    let first = chosen
        .filter(|account| all.contains(account))
        .or(all.first());
    let Some(first) = first.cloned() else {
        return (Vec::new(), None);
    };
    let standing = view.standings.of(&first);
    if chosen == Some(&first) {
        return (vec![first], standing);
    }
    all.retain(|account| view.standings.of(account) == standing);
    (all, standing)
}

/// A compact view cannot show all the warning bands of an account page.
/// Use its default standing only once the current lists and identity are confirmed.
pub(crate) fn confirmed_accounts(
    view: &AccountView,
    now: i64,
) -> Option<(Vec<AccountId>, Standing)> {
    let snapshot = &view.snapshot;
    if !view.choices.is_on
        || !view.state.is_confirmed()
        || snapshot.confirmed_ms.is_none()
        || snapshot.in_doubt(now)
        || snapshot.accounts.is_empty()
        || !view.standings.all_known(&snapshot.accounts)
        || matches!(
            view.state,
            State::ReadOnly(ReadOnlyReason::Gap | ReadOnlyReason::UnconfirmedAccount)
        )
    {
        return None;
    }
    let (accounts, standing) = accounts_of(view, None);
    Some((accounts, standing?))
}

fn chart_wish(instrument: InstrumentId) -> Wish {
    let label = instrument.source.display_symbol(&instrument.symbol);
    Wish::Chart(Box::new(WatchlistInstrument::new(
        instrument,
        label.clone(),
        label,
    )))
}

/// What a page says when it has nothing else to show, and the one thing to do about it.
fn message(ui: &mut Ui, rect: egui::Rect, title: &str, detail: &str, button: Option<&str>) -> bool {
    kit::empty_state(ui, rect, Icon::Briefcase, title, detail);
    let Some(label) = button else { return false };
    let width = kit::push_button_width(ui, None, label);
    let place = egui::Rect::from_center_size(
        rect.center() + egui::vec2(0.0, 92.0),
        egui::vec2(width, 24.0),
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place));
    kit::push_button(&mut child, None, label, true).clicked()
}
