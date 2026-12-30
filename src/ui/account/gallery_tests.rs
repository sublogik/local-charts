//! The four pages drawn with made-up accounts: that the eye covers everything, that no word is cut
//! in a longer language, and, with `DEGENVIEW_GALLERY_DIR` set, pictures to look at.

use super::text::COVER;
use super::*;
use crate::host::account::{AccountInputs, Choices, FlexProblem, FlexSettings, FlexView};
use crate::model::watchlist::quote::WatchlistQuote;
use crate::service::notify::counting::counter;
use crate::service::watchlist_quotes::{
    Config, QuoteProvider, Supply, WatchlistQuoteBook, WatchlistQuoteCoordinator,
};
use crate::store::{SharedStore, Store};
use crate::trading::ibkr::contract::{AssetKind, Contract, ContractId};
use crate::trading::ibkr::event::{ExecutionNews, OrderNews, PositionNews, Results};
use crate::trading::ibkr::flex::Refusal;
use crate::trading::ibkr::port::AccountReader;
use crate::trading::ibkr::snapshot::{
    Figures, LostReason, Order, Position, Snapshot, State, Status,
};
use crate::trading::ibkr::trade::{Fill, Origin, Side, Trade};
use crate::ui::render_tests::{Clicker, Screen, gallery_dir};
use crate::ui::theme::{AppTheme, RestoreDefaultTheme, apply};
use local_charts_market::error::ProviderError;
use local_charts_market::venue::quotes::{Outcome, QuoteRequest};
use local_charts_market_core::lock::lock;
use local_charts_market_core::{DataSource, Listing};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

const ONE: &str = "DU0000001";
const TWO: &str = "DU0000002";

struct NoNetwork;

impl QuoteProvider for NoNetwork {
    fn supply(&self, _: Listing) -> Supply {
        Supply::Polled
    }

    fn quotes(&self, _: Listing, _: &[QuoteRequest]) -> Result<Outcome, ProviderError> {
        Ok(Outcome::default())
    }

    fn batch_size(&self, _: Listing) -> usize {
        usize::MAX
    }

    fn resolve_chain(&self, _: DataSource, _: &str) -> Option<String> {
        None
    }
}

struct Still(Arc<Snapshot>);

impl AccountReader for Still {
    fn set_on(&self, _: bool) {}
    fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.0)
    }
    fn set_interest(&self, _: Interest) {}
    fn look_again(&self) {}
    fn follow(&self) {}
}

fn contract(conid: i32, kind: AssetKind, symbol: &str, currency: &str, venue: &str) -> Contract {
    Contract {
        id: ContractId {
            conid,
            currency: currency.into(),
            ..ContractId::default()
        },
        kind,
        symbol: symbol.into(),
        listing_exchange: venue.into(),
        ..Contract::default()
    }
}

fn option() -> Contract {
    let mut option = contract(9, AssetKind::Option, "AAPL", "USD", "");
    option.id.expiry = "20270115".into();
    option.id.multiplier = 100.0;
    option.strike = 240.0;
    option.right = Some('C');
    option.local_symbol = "AAPL  270115C00240000".into();
    option
}

fn held(account: &str, contract: Contract, quantity: f64, cost: f64, rate: f64) -> Position {
    let paid = cost * quantity;
    Position {
        news: PositionNews {
            account: AccountId::new(account),
            contract,
            quantity,
            average_cost: cost,
        },
        results: Some(Results {
            daily: Some(311.27 * rate),
            unrealized: Some(paid * 0.12 * rate),
            realized: None,
            value: Some(paid * 1.12 * rate),
            quantity: Some(quantity),
        }),
        results_ms: Some(i64::MAX),
        results_ended: false,
        closed_ms: None,
    }
}

fn order(perm_id: i64, status: Status, side: Side, kind: &str, origin: Origin) -> Order {
    Order {
        news: OrderNews {
            account: AccountId::new(ONE),
            perm_id,
            contract: contract(1, AssetKind::Stock, "AAPL", "USD", "NASDAQ"),
            side: Some(side),
            quantity: 100.0,
            kind: kind.into(),
            limit: (kind == "LMT").then_some(231.5),
            stop: (kind == "STP").then_some(214.0),
            tif: "GTC".into(),
            outside_hours: true,
            submitter: "someone".into(),
            status,
            ..OrderNews::default()
        },
        filled: if status == Status::Working { 40.0 } else { 0.0 },
        in_doubt: false,
        heard_ms: now_ms(),
        origin,
    }
}

fn figures() -> Figures {
    let rows = |rows: &[(&str, &str, &str)]| {
        rows.iter()
            .map(|(key, currency, value)| {
                (((*key).into(), (*currency).into()), (*value).to_owned())
            })
            .collect()
    };
    Figures {
        account: rows(&[
            ("NetLiquidation", "CAD", "142810.55"),
            ("EquityWithLoanValue", "CAD", "142400.10"),
            ("GrossPositionValue", "CAD", "118900.00"),
            ("TotalCashValue", "CAD", "23910.42"),
            ("SettledCash", "CAD", "21100.00"),
            ("AccruedCash-S", "CAD", "-14.20"),
            ("AccruedDividend", "CAD", "33.10"),
            ("InitMarginReq", "CAD", "28400.00"),
            ("LookAheadInitMarginReq", "CAD", "31200.00"),
            ("FullInitMarginReq", "CAD", "31200.00"),
            ("MaintMarginReq", "CAD", "21300.00"),
            ("LookAheadMaintMarginReq", "CAD", "23400.00"),
            ("FullMaintMarginReq", "CAD", "23400.00"),
            ("AvailableFunds", "CAD", "114000.00"),
            ("LookAheadAvailableFunds", "CAD", "111200.00"),
            ("ExcessLiquidity", "CAD", "121510.00"),
            ("LookAheadExcessLiquidity", "CAD", "119410.00"),
            ("BuyingPower", "CAD", "456000.00"),
            ("Cushion", "", "0.85"),
        ]),
        ledger: rows(&[
            ("TotalCashBalance", "BASE", "23910.42"),
            ("NetLiquidationByCurrency", "BASE", "142810.55"),
            ("TotalCashBalance", "CAD", "8410.00"),
            ("NetLiquidationByCurrency", "CAD", "40510.00"),
            ("ExchangeRate", "CAD", "1.00"),
            ("TotalCashBalance", "USD", "11197.80"),
            ("StockMarketValue", "USD", "59312.00"),
            ("OptionMarketValue", "USD", "3395.00"),
            ("NetLiquidationByCurrency", "USD", "73905.00"),
            ("UnrealizedPnL", "USD", "5266.00"),
            ("RealizedPnL", "USD", "120.00"),
            ("ExchangeRate", "USD", "1.3842"),
        ]),
        heard_ms: Some(now_ms()),
        results: Some(Results {
            daily: Some(1_240.55),
            unrealized: Some(8_410.0),
            realized: Some(-120.4),
            value: None,
            quantity: None,
        }),
        results_ms: Some(i64::MAX),
        results_ended: false,
    }
}

fn snapshot(state: State) -> Snapshot {
    let shop = contract(2, AssetKind::Stock, "SHOP", "CAD", "TSE");
    let apple = contract(1, AssetKind::Stock, "AAPL", "USD", "NASDAQ");
    let tesla = contract(3, AssetKind::Stock, "TSLA", "USD", "NASDAQ");
    let mut other = order(4, Status::Working, Side::Buy, "LMT", Origin::Ibkr);
    other.news.account = AccountId::new(TWO);
    other.in_doubt = true;
    Snapshot {
        revision: 1,
        generation: 1,
        state,
        presence: Presence::Found,
        accounts: vec![AccountId::new(ONE), AccountId::new(TWO)],
        positions: Arc::new(vec![
            held(ONE, apple, 100.3, 207.41, 1.3842),
            held(ONE, option(), -1.0, 1_180.0, 1.3842),
            held(ONE, shop, 50.0, 131.2, 1.0),
            held(TWO, tesla, -20.0, 310.0, 1.0),
        ]),
        orders: Arc::new(vec![
            order(1, Status::Working, Side::Buy, "LMT", Origin::Ibkr),
            order(2, Status::Held, Side::Sell, "STP", Origin::Program(7)),
            order(3, Status::Filled, Side::Sell, "MKT", Origin::LocalCharts),
            other,
        ]),
        figures: Arc::new(BTreeMap::from([
            (AccountId::new(ONE), figures()),
            (AccountId::new(TWO), figures()),
        ])),
        confirmed_ms: Some(now_ms()),
        ..Snapshot::default()
    }
}

fn trades() -> Vec<Trade> {
    let fill = |n: i64, side, contract: Contract, perm_id, days: i64| {
        Trade::of(
            &Fill {
                news: ExecutionNews {
                    account: AccountId::new(ONE),
                    exec_id: format!("a.b.{n}.01"),
                    perm_id,
                    contract,
                    side: Some(side),
                    quantity: 10.5,
                    price: 230.25,
                    time_ms: now_ms() - days * 86_400_000 - n * 1_000,
                    venue: "ARCA".into(),
                    ..ExecutionNews::default()
                },
                cost: None,
                order_kind: "LMT".into(),
            },
            Standing::Paper,
        )
    };
    let apple = || contract(1, AssetKind::Stock, "AAPL", "USD", "NASDAQ");
    let mut trades = vec![
        fill(1, Side::Buy, apple(), 11, 0),
        fill(2, Side::Sell, apple(), 12, 0),
        fill(3, Side::Buy, apple(), 13, 1),
        fill(4, Side::Sell, option(), 13, 1),
        fill(5, Side::Sell, apple(), 14, 3),
    ];
    for trade in &mut trades[1..] {
        trade.commission = Some(1.04);
        if trade.side == Side::Sell {
            trade.realized = Some(420.5);
        }
    }
    trades[1].account = AccountId::new(TWO);
    trades[4].realized = Some(-77.25);
    trades
}

struct Stage {
    host: AccountHost,
    quotes: QuoteAccess,
    tabs: Vec<AccountTab>,
}

fn stage(state: State, confirmed: bool) -> Stage {
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    if confirmed {
        for account in [ONE, TWO] {
            lock(&store)
                .set_account_standing(&AccountId::new(account), Standing::Paper)
                .unwrap();
        }
        lock(&store).record_trades(&trades()).unwrap();
    }
    let book = WatchlistQuoteBook::default();
    use crate::model::watchlist::quote::Freshness;
    use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};
    let now = now_ms();
    let quote = |last, percent, delayed| WatchlistQuote {
        freshness: if delayed {
            Freshness::Delayed
        } else {
            Freshness::Live
        },
        last: Some(last),
        change_percent: Some(percent),
        timestamp_ms: Some(if delayed { now - 900_000 } else { now }),
        delayed,
        delivery: Some(QuoteDelivery {
            kind: if delayed {
                MarketDataKind::Delayed
            } else {
                MarketDataKind::Realtime
            },
            received_at_ms: now,
        }),
        ..WatchlistQuote::default()
    };
    let key = |contract: Contract| contract.instrument().unwrap().key();
    book.apply(HashMap::from([
        (
            key(contract(1, AssetKind::Stock, "AAPL", "USD", "NASDAQ")),
            quote(232.4, 1.42, false),
        ),
        (
            key(contract(3, AssetKind::Stock, "TSLA", "USD", "NASDAQ")),
            quote(347.21, -2.3, true),
        ),
    ]));
    let coordinator = WatchlistQuoteCoordinator::with_provider(
        book.clone(),
        Arc::new(|| {}),
        Arc::new(NoNetwork),
        Config::default(),
    );
    Stage {
        host: AccountHost::new(
            store,
            Box::new(Still(Arc::new(snapshot(state)))),
            counter().0,
        ),
        quotes: QuoteAccess { book, coordinator },
        tabs: Page::ALL
            .into_iter()
            .enumerate()
            .map(|(id, page)| {
                let mut tab = AccountTab::new(id as u64, page);
                tab.trades.show_everything();
                tab.orders.part = orders::Part::All;
                tab
            })
            .collect(),
    }
}

/// Runs a page until its trades have been read, and gives its last frame.
fn settle(screen: &mut Screen, stage: &mut Stage, at: usize) -> egui::FullOutput {
    let mut last = None;
    for _ in 0..12 {
        last = Some(screen.run(Vec::new(), |ui| {
            stage.tabs[at].ui(ui, &stage.host, &stage.quotes);
        }));
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    last.unwrap()
}

#[test]
fn sorting_paged_positions_only_streams_the_rows_in_view() {
    let mut stage = stage(State::Ready, true);
    stage.quotes.coordinator = WatchlistQuoteCoordinator::offline(stage.quotes.book.clone());
    stage.host.set_choices(Choices {
        per_page: Some(1),
        ..Default::default()
    });
    let mut screen = Screen::new(egui::vec2(1200., 720.));
    for column in ["last", "change"] {
        stage.tabs[0].positions.list.sort = Some((column, true));
        screen.run(vec![], |ui| {
            stage.tabs[0].ui(ui, &stage.host, &stage.quotes);
        });
        let seen = &stage.tabs[0].positions.in_view;
        assert_eq!(seen.len(), 1);
        for position in stage.host.view().snapshot.positions.iter() {
            let contract = &position.news.contract;
            if let Some(id) = contract.instrument() {
                assert_eq!(
                    stage.quotes.coordinator.subscriber_count(&id),
                    usize::from(seen[0].1 == contract.id.conid),
                    "{column} on {}",
                    contract.symbol
                );
            }
        }
    }
}

#[test]
fn narrow_lists_identify_each_account_until_the_eye_covers_it() {
    let mut stage = stage(State::Ready, true);
    for (at, page) in Page::ALL.into_iter().enumerate() {
        if page == Page::Balances {
            continue;
        }
        let mut screen = Screen::new(egui::vec2(340., 760.));
        for hidden in [false, true] {
            stage.host.set_hidden(hidden);
            let words = Screen::words(&settle(&mut screen, &mut stage, at));
            assert!(
                words.iter().any(|word| word == tr!("All accounts")),
                "{page:?}"
            );
            for account in [ONE, TWO] {
                assert_eq!(
                    words.iter().any(|word| word.contains(account)),
                    !hidden,
                    "{page:?}, {account}, hidden={hidden}"
                );
            }
        }
    }
}

#[test]
fn the_eye_covers_every_amount_and_every_account_number() {
    for confirmed in [true, false] {
        let mut stage = stage(State::Ready, confirmed);
        for hidden in [false, true] {
            stage.host.set_hidden(hidden);
            stage.host.set_choices(Choices {
                flipped: super::summary::figures()
                    .into_iter()
                    .filter(|(_, _, default)| !default)
                    .map(|(slug, _, _)| format!("positions.{slug}"))
                    .collect(),
                ..Choices::default()
            });
            for at in 0..Page::ALL.len() {
                let mut screen = Screen::new(egui::vec2(1_900.0, 900.0));
                let output = settle(&mut screen, &mut stage, at);
                let words = Screen::words(&output);
                let telling: Vec<&String> = words
                    .iter()
                    .filter(|word| {
                        // Every made-up amount, quantity and number, as any page writes it.
                        [
                            "DU00", "USD", "CAD", "142,", "118,9", "100.3", "10.5", "1,240",
                            "420.5", "-77", "456,", "-20", "40 /", "1.04", "8,410", "someone",
                        ]
                        .iter()
                        .any(|secret| word.contains(secret))
                    })
                    // A market price and a currency are no secret.
                    .filter(|word| {
                        let price = [
                            "232.40 USD",
                            "232.2992 USD",
                            "347.21 USD",
                            "347.20 USD",
                            "13.216 USD",
                            "146.944 CAD",
                        ];
                        !price.contains(&word.as_str())
                            && !matches!(word.as_str(), "USD" | "CAD")
                            && **word != tr!("All, in {currency}", currency = "CAD")
                    })
                    .collect();
                if hidden {
                    assert!(telling.is_empty(), "page {at}: {telling:?}");
                    let covers = words.iter().any(|word| word.contains(COVER));
                    assert!(covers || !confirmed, "page {at}");
                } else if confirmed {
                    assert!(!telling.is_empty(), "page {at} shows nothing to cover");
                }
            }
        }
    }
}

#[test]
fn no_word_is_cut_in_a_longer_language() {
    crate::i18n::with_locale(crate::i18n::Locale::PSEUDO, || {
        let mut stage = stage(State::Lost(LostReason::NotRunning), false);
        for at in 0..Page::ALL.len() {
            for width in [1_900.0, 700.0] {
                let mut screen = Screen::new(egui::vec2(width, 1_000.0));
                let output = settle(&mut screen, &mut stage, at);
                assert_eq!(
                    Screen::truncated_text(&output),
                    Vec::<String>::new(),
                    "page {at} at {width}"
                );
            }
        }
    });
}

#[test]
fn an_empty_order_list_is_not_called_empty_during_an_outage() {
    let words = |state: State| {
        let mut stage = stage(state, true);
        let mut bare = snapshot(state);
        bare.orders = Arc::default();
        let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
        stage.host = AccountHost::new(store, Box::new(Still(Arc::new(bare))), counter().0);
        let mut screen = Screen::new(egui::vec2(1_000.0, 700.0));
        Screen::words(&settle(&mut screen, &mut stage, 1))
    };
    let none = tr!("No orders today").to_owned();
    assert!(words(State::Ready).contains(&none));
    assert!(!words(State::Lost(LostReason::LinkDown)).contains(&none));
}

#[test]
fn an_account_is_asked_about_and_the_answer_is_kept() {
    let mut stage = stage(State::Ready, false);
    let mut clicker = Clicker::new(egui::vec2(1_300.0, 800.0));
    let host = stage.host.clone();
    let mut frame = |ui: &mut Ui| {
        stage.tabs[0].ui(ui, &stage.host, &stage.quotes);
    };
    for _ in 0..3 {
        clicker.frame(vec![], &mut frame);
    }
    clicker.click_text(tr!("Live Account"), &mut frame);
    let view = host.view();
    assert_eq!(
        view.standings.of(&AccountId::new(ONE)),
        Some(Standing::Live)
    );
    assert_eq!(view.standings.of(&AccountId::new(TWO)), None);
}

#[test]
fn live_and_paper_accounts_never_stand_on_one_page() {
    let mut view = AccountView {
        snapshot: Arc::new(snapshot(State::Ready)),
        ..AccountView::default()
    };
    let (one, two) = (AccountId::new(ONE), AccountId::new(TWO));
    view.standings.set(one.clone(), Standing::Live);
    view.standings.set(two.clone(), Standing::Paper);
    let live = (vec![one.clone()], Some(Standing::Live));
    assert_eq!(accounts_of(&view, None), live);
    assert_eq!(accounts_of(&view, Some(&one)), live);
    assert_eq!(
        accounts_of(&view, Some(&two)),
        (vec![two], Some(Standing::Paper))
    );
}

/// The account part of Settings, as someone with one of two accounts called sees it.
fn settings_part(ui: &mut Ui) {
    let inputs = AccountInputs {
        is_found: true,
        is_on: true,
        hides_amounts: false,
        accounts: vec![
            (AccountId::new(ONE), Some(Standing::Paper)),
            (AccountId::new(TWO), None),
        ],
        flex: FlexView {
            problem: Some(FlexProblem::NoExecutions),
            ..FlexView::default()
        },
    };
    ui.painter()
        .rect_filled(ui.max_rect(), 0.0, theme::background());
    egui::Frame::new().inner_margin(24.0).show(ui, |ui| {
        settings::body(ui, &mut Default::default(), &inputs);
    });
}

#[test]
fn the_settings_are_whole_in_a_longer_language_and_away_without_a_program() {
    crate::i18n::with_locale(crate::i18n::Locale::PSEUDO, || {
        let mut screen = Screen::new(egui::vec2(620.0, 1_400.0));
        screen.run(Vec::new(), settings_part);
        let output = screen.run(Vec::new(), settings_part);
        assert_eq!(Screen::truncated_text(&output), Vec::<String>::new());
    });
    let mut screen = Screen::new(egui::vec2(620.0, 600.0));
    let output = screen.run(Vec::new(), |ui| {
        settings::body(ui, &mut Default::default(), &AccountInputs::default());
    });
    assert_eq!(Screen::words(&output), Vec::<String>::new());
}

/// The pictures; run by hand with `DEGENVIEW_GALLERY_DIR` set.
#[test]
#[ignore = "writes pictures"]
fn pictures() {
    if gallery_dir().is_none() {
        return;
    }
    let _theme = RestoreDefaultTheme;
    // The bar's pull-downs, opened where their buttons are.
    for (name, wide, x) in [
        ("page", 1_560.0, 60.0),
        ("account", 1_560.0, 170.0),
        ("view", 1_560.0, 1_416.0),
        ("more", 340.0, 268.0),
    ] {
        let mut stage = stage(State::Ready, true);
        let mut clicker = Clicker::new(egui::vec2(wide, 900.0));
        let mut frame = |ui: &mut Ui| {
            stage.tabs[0].ui(ui, &stage.host, &stage.quotes);
        };
        for _ in 0..3 {
            clicker.frame(vec![], &mut frame);
        }
        clicker.click_at(egui::pos2(x, 22.0), &mut frame);
        assert!(clicker.popup_open(), "{name}");
        clicker.save(&format!("account-menu-{name}"), &mut frame);
    }
    for (theme, app_theme) in [("dark", AppTheme::Dark), ("light", AppTheme::Light)] {
        let mut screen = Screen::new(egui::vec2(620.0, 1_050.0));
        apply(&screen.ctx, app_theme);
        screen.run(Vec::new(), settings_part);
        let output = screen.run(Vec::new(), settings_part);
        screen.save(&format!("account-settings-{theme}"), output);
        for (name, state, confirmed, hidden) in [
            ("ready", State::Ready, true, false),
            ("hidden", State::Ready, true, true),
            ("lost", State::Lost(LostReason::LinkDown), true, false),
            ("asked", State::Ready, false, false),
        ] {
            let mut stage = stage(state, confirmed);
            stage.host.set_hidden(hidden);
            stage.host.set_choices(Choices {
                grouped: name == "ready",
                per_page: (name == "lost").then_some(10),
                ..Choices::default()
            });
            for (width, size) in [("wide", 1_560.0), ("middle", 640.0), ("narrow", 340.0)] {
                if width != "wide" && name != "ready" {
                    continue;
                }
                for at in 0..Page::ALL.len() {
                    let mut screen = Screen::new(egui::vec2(size, 760.0));
                    apply(&screen.ctx, app_theme);
                    let output = settle(&mut screen, &mut stage, at);
                    let page = Page::ALL[at].slug();
                    screen.save(&format!("account-{page}-{name}-{width}-{theme}"), output);
                }
            }
        }
    }
}

fn stage_with_snapshot(change: impl FnOnce(&mut Snapshot)) -> Stage {
    let mut stage = stage(State::Ready, true);
    let mut changed = snapshot(State::Ready);
    change(&mut changed);
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    for account in [ONE, TWO] {
        lock(&store)
            .set_account_standing(&AccountId::new(account), Standing::Paper)
            .unwrap();
    }
    stage.host = AccountHost::new(store, Box::new(Still(Arc::new(changed))), counter().0);
    stage
}

/// The words of the page `at` for a changed snapshot.
fn words_of(at: usize, change: impl FnOnce(&mut Snapshot)) -> Vec<String> {
    let mut stage = stage_with_snapshot(change);
    let mut screen = Screen::new(egui::vec2(1_900.0, 900.0));
    Screen::words(&settle(&mut screen, &mut stage, at))
}

#[test]
fn one_accounts_figures_are_never_called_the_sum_of_all() {
    let both = "285,621.10 CAD".to_owned();
    let one = "142,810.55 CAD".to_owned();
    assert!(words_of(0, |_| {}).contains(&both));
    let words = words_of(0, |snapshot| {
        snapshot.figures = Arc::new(BTreeMap::from([(AccountId::new(ONE), figures())]));
    });
    assert!(!words.contains(&both) && !words.contains(&one), "{words:?}");
    assert!(
        !words.contains(&"121,510.00 CAD".to_owned()),
        "excess liquidity is one account's"
    );
}

#[test]
fn nothing_is_said_of_expiry_before_ibkr_has() {
    let said = |after: Option<&str>| {
        let mut one = figures();
        if let Some(after) = after {
            one.account.insert(
                ("PostExpirationMargin".into(), "CAD".into()),
                after.to_owned(),
            );
        }
        let words = words_of(3, |snapshot| {
            snapshot.accounts.truncate(1);
            snapshot.figures = Arc::new(BTreeMap::from([(AccountId::new(ONE), one)]));
        });
        words.contains(&tr!("Nothing is about to expire.").to_owned())
    };
    assert!(said(Some("0.00")));
    assert!(!said(Some("12.50")));
    assert!(!said(None));
}

#[test]
fn a_flex_problem_offers_only_what_can_be_done_about_it() {
    let ready = FlexSettings {
        query_id: "77".into(),
        has_token: true,
        ..FlexSettings::default()
    };
    let offered = |settings: FlexSettings, problem, from_file| {
        let mut stage = stage(State::Ready, true);
        stage.host.pretend_flex(FlexView {
            settings,
            problem: Some(problem),
            from_file,
            ..FlexView::default()
        });
        let mut screen = Screen::new(egui::vec2(1_300.0, 800.0));
        let words = Screen::words(&settle(&mut screen, &mut stage, 2));
        [
            tr!("Try Again"),
            tr!("Open a Report File…"),
            tr!("Set Up Flex Reports…"),
            tr!("Dismiss"),
        ]
        .map(|label| words.iter().any(|word| word == label))
    };
    let nothing = FlexSettings::default();
    let file = [false, true, false, true];
    let setup = [false, false, true, true];
    let again = [true, false, false, false];
    let unreadable = FlexProblem::Refused(Refusal::Unreadable);
    assert_eq!(offered(nothing.clone(), unreadable, true), file);
    assert_eq!(offered(ready.clone(), unreadable, true), file);
    assert_eq!(offered(nothing, FlexProblem::TokenNotKept, false), setup);
    assert_eq!(offered(ready.clone(), FlexProblem::NoToken, false), setup);
    assert_eq!(offered(ready, FlexProblem::Network, false), again);

    // And it goes when it is told to.
    let stage_ = stage(State::Ready, true);
    stage_.host.pretend_flex(FlexView {
        problem: Some(FlexProblem::File),
        from_file: true,
        ..FlexView::default()
    });
    let mut stage = stage_;
    let host = stage.host.clone();
    let mut clicker = Clicker::new(egui::vec2(1_300.0, 800.0));
    let mut frame = |ui: &mut Ui| {
        stage.tabs[2].ui(ui, &stage.host, &stage.quotes);
    };
    for _ in 0..3 {
        clicker.frame(vec![], &mut frame);
    }
    clicker.click_text(tr!("Dismiss"), &mut frame);
    assert_eq!(host.view().flex.problem, None);
}

#[test]
fn account_pages_show_read_only_even_when_the_gateway_is_ready() {
    let confirmed = 1_700_000_000_000;
    for (state, stale) in [
        (State::Ready, false),
        (State::ReadOnly(ReadOnlyReason::ReadOnlyApi), false),
        (State::ReadOnly(ReadOnlyReason::Gap), true),
    ] {
        let words = words_of(0, |snapshot| {
            snapshot.state = state;
            snapshot.confirmed_ms = Some(confirmed);
            if stale {
                Arc::make_mut(&mut snapshot.positions)[0].results_ms = Some(1);
            }
        });
        let freshness = if stale {
            tr!("Snapshot · {time}", time = clock(1))
        } else {
            tr!("Confirmed {time}", time = clock(confirmed))
        };
        assert!(words.contains(&freshness), "{state:?}");
        assert!(words.iter().any(|word| word == tr!("PAPER")), "{state:?}");
        assert!(
            words.iter().any(|word| word == tr!("Read only")),
            "{state:?}"
        );
    }
}

#[test]
fn returning_to_positions_on_a_tab_that_kept_drawing_needs_new_results() {
    let start = 1_797_435_000_000;
    let time = crate::clock::stopped::Stopped::new(start);
    let heard = start + 1_000;
    let mut stage = stage_with_snapshot(|snapshot| {
        Arc::make_mut(&mut snapshot.positions)[0].results_ms = Some(heard);
        snapshot.confirmed_ms = Some(start + 35_000);
    });
    stage.quotes.coordinator = WatchlistQuoteCoordinator::offline(stage.quotes.book.clone());
    let mut screen = Screen::new(egui::vec2(1_900., 900.));
    let mut draw = |page, second: i64| {
        time.set(start + second * 1_000);
        stage.tabs[0].page = page;
        screen.run(vec![], |ui| {
            stage.tabs[0].ui(ui, &stage.host, &stage.quotes);
        })
    };
    let label = tr!("Snapshot · {time}", time = clock(heard));
    draw(Page::Positions, 0);
    assert!(!Screen::words(&draw(Page::Positions, 1)).contains(&label));
    for second in 2..35 {
        draw(Page::Balances, second);
    }
    let words = Screen::words(&draw(Page::Positions, 35));
    assert!(words.contains(&label), "{words:?}");
}

#[test]
fn an_ended_results_stream_leaves_a_snapshot_until_a_real_update() {
    use crate::trading::ibkr::{book::Book, event::Event};
    let stage = stage(State::Ready, true);
    let account = AccountId::new(ONE);
    let mut tab = AccountTab::new(0, Page::Positions);
    tab.shown_since_ms = 1_000;
    let mut book = Book::default();
    let row = snapshot(State::Ready).positions[0].clone();
    let conid = row.news.contract.id.conid;
    book.hear(Event::Position(Box::new(row.news)), 1_000);
    let whole = || Event::AccountResults(account.clone(), figures().results.unwrap());
    let single = || Event::PositionResults(account.clone(), conid, row.results.unwrap());
    book.hear(whole(), 2_000);
    book.hear(single(), 3_000);
    let asleep = |book: &Book, page| {
        let view = AccountView {
            snapshot: Arc::new(Snapshot {
                accounts: vec![account.clone()],
                figures: book.figures(),
                positions: book.positions(),
                confirmed_ms: Some(35_000),
                ..Default::default()
            }),
            ..Default::default()
        };
        let look = Look {
            view: &view,
            page,
            mask: Mask(false),
            room: Room::Large,
            accounts: &view.snapshot.accounts,
            standing: Some(Standing::Paper),
            quotes: &stage.quotes,
            quote_owner: 1,
        };
        tab.asleep_since(&look, summary::visible(&look).shows_result)
    };
    assert_eq!(asleep(&book, Page::Positions), None);
    book.take_changed();
    book.results_ended(&account, None);
    assert_eq!(asleep(&book, Page::Positions), Some(2_000));
    assert_eq!(asleep(&book, Page::Balances), Some(2_000));
    assert!(book.take_changed().figures);
    book.results_ended(&account, None);
    assert!(!book.take_changed().any());
    book.hear(
        Event::AccountResults(account.clone(), Results::default()),
        36_000,
    );
    assert_eq!(asleep(&book, Page::Positions), Some(2_000));
    book.hear(whole(), 37_000);
    assert_eq!(asleep(&book, Page::Positions), None);

    book.results_ended(&account, Some(conid));
    assert_eq!(asleep(&book, Page::Positions), Some(3_000));
    assert_eq!(asleep(&book, Page::Balances), None);
    assert!(book.take_changed().positions);
    book.hear(single(), 38_000);
    assert_eq!(asleep(&book, Page::Positions), None);
}

#[test]
fn a_page_with_one_old_figure_in_sight_is_still_a_snapshot() {
    let marked = |old: Option<usize>| {
        let words = words_of(0, |snapshot| {
            let mut positions = (*snapshot.positions).clone();
            if let Some(at) = old {
                positions[at].results_ms = Some(1);
            }
            snapshot.positions = Arc::new(positions);
        });
        let confirmed = tr!("Confirmed {time}", time = "");
        !words.iter().any(|word| word.starts_with(confirmed.trim()))
    };
    assert!(!marked(None));
    assert!(marked(Some(1)));

    // Rows can all be current before the result above them is. A missing account, though,
    // leaves a dash in place of the total, so there is no old result in sight.
    let old_summary = |both: bool| {
        words_of(0, |snapshot| {
            let figures = Arc::make_mut(&mut snapshot.figures);
            figures.get_mut(&AccountId::new(ONE)).unwrap().results_ms = Some(1);
            if !both {
                figures.remove(&AccountId::new(TWO));
            }
        })
    };
    let label = tr!("Snapshot · {time}", time = clock(1));
    assert!(!old_summary(false).contains(&label));
    let words = old_summary(true);
    assert!(words.contains(&label), "{words:?}");
}

#[test]
fn a_position_closed_today_shows_what_it_brought_and_nothing_held() {
    let words = words_of(0, |snapshot| {
        let mut shop = snapshot.positions[2].clone();
        shop.news.quantity = 0.0;
        shop.news.average_cost = 0.0;
        shop.closed_ms = Some(now_ms());
        shop.results = Some(Results {
            daily: Some(12.25),
            realized: Some(345.75),
            value: Some(0.0),
            quantity: Some(0.0),
            unrealized: None,
        });
        snapshot.positions = Arc::new(vec![shop]);
    });
    assert!(
        words.contains(&crate::i18n::tr_c!("position", "Closed").to_owned()),
        "{words:?}"
    );
    assert!(words.contains(&"+345.75 CAD".to_owned()), "{words:?}");
    assert!(!words.contains(&"131.20".to_owned()));
    assert!(!words.iter().any(|word| word == "0.00" || word == "-0.00"));
}

#[test]
fn a_narrow_bar_keeps_every_button_in_one_menu() {
    let mut stage = stage(State::Ready, true);
    let mut clicker = Clicker::new(egui::vec2(340.0, 700.0));
    let mut wish = None;
    let mut frame = |ui: &mut Ui| {
        wish = stage.tabs[0]
            .ui(ui, &stage.host, &stage.quotes)
            .or(wish.take());
    };
    for _ in 0..3 {
        clicker.frame(vec![], &mut frame);
    }
    // Left of the eye and its hairline.
    clicker.click_at(egui::pos2(268.0, 22.0), &mut frame);
    assert!(clicker.popup_open());
    clicker.click_text(tr!("Account settings"), &mut frame);
    assert_eq!(wish, Some(Wish::Settings));
}
