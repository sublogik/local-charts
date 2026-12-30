use super::flex::{FlexProblem, FlexSettings, Imported, fetch_all, is_due, stretches, take_in};
use super::*;
use crate::service::flex::FlexError;
use crate::service::notify::counting::counter;
use crate::store::Store;
use crate::store::trade::{Period, TradeQuery};
use crate::trading::ibkr::contract::{AssetKind, Contract, ContractId};
use crate::trading::ibkr::event::{ExecutionNews, PositionNews};
use crate::trading::ibkr::flex::Refusal;
use crate::trading::ibkr::snapshot::Position;
use crate::trading::ibkr::trade::{Fill, Side};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const ACCOUNT: &str = "DU0000001";

#[derive(Clone, Default)]
struct FakeReader {
    snapshot: Arc<Mutex<Arc<Snapshot>>>,
    on: Arc<AtomicBool>,
    interest: Arc<Mutex<Interest>>,
}

impl AccountReader for FakeReader {
    fn set_on(&self, on: bool) {
        self.on.store(on, Ordering::Release);
    }
    fn snapshot(&self) -> Arc<Snapshot> {
        lock(&self.snapshot).clone()
    }
    fn set_interest(&self, interest: Interest) {
        *lock(&self.interest) = interest;
    }
    fn look_again(&self) {}
    fn follow(&self) {}
}

impl FakeReader {
    fn change(&self, change: impl FnOnce(&mut Snapshot)) {
        let mut held = lock(&self.snapshot);
        let mut next = (**held).clone();
        next.revision += 1;
        change(&mut next);
        *held = Arc::new(next);
    }
}

fn contract() -> Contract {
    Contract {
        id: ContractId {
            conid: 1,
            currency: "USD".into(),
            ..ContractId::default()
        },
        kind: AssetKind::Stock,
        symbol: "AAPL".into(),
        ..Contract::default()
    }
}

fn holding(quantity: f64) -> Arc<Vec<Position>> {
    Arc::new(vec![Position {
        news: PositionNews {
            account: AccountId::new(ACCOUNT),
            contract: contract(),
            quantity,
            average_cost: 100.0,
        },
        results: None,
        results_ms: None,
        results_ended: false,
        closed_ms: None,
    }])
}

fn fill(exec_id: &str, quantity: f64) -> Fill {
    Fill {
        news: ExecutionNews {
            account: AccountId::new(ACCOUNT),
            exec_id: exec_id.into(),
            contract: contract(),
            side: Some(Side::Buy),
            quantity,
            price: 100.0,
            time_ms: now_ms(),
            ..ExecutionNews::default()
        },
        ..Fill::default()
    }
}

#[test]
fn account_pages_and_portfolio_share_the_privacy_switch() {
    let (host, _, store) = setup();
    let mut portfolio = crate::host::portfolio::PortfolioHost::load(store.clone());
    portfolio.set_privacy_mode(true);
    assert!(host.view().choices.hides_amounts);
    assert!(host.inputs(&lock(&store)).hides_amounts);
    host.set_hidden(false);
    assert!(!portfolio.privacy_mode());
    lock(&store)
        .set_setting(KEY, &serde_json::json!({"hidesAmounts": true}))
        .unwrap();
    let restored = AccountHost::new(store.clone(), Box::new(FakeReader::default()), counter().0);
    assert!(restored.view().choices.hides_amounts && portfolio.privacy_mode());
    portfolio.set_privacy_mode(false);
    assert!(!restored.view().choices.hides_amounts);
    lock(&store)
        .set_setting(PRIVACY_KEY, &"unreadable")
        .unwrap();
    assert!(restored.view().choices.hides_amounts && portfolio.privacy_mode());
}

fn setup() -> (AccountHost, FakeReader, SharedStore) {
    let store: SharedStore = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let reader = FakeReader::default();
    let host = AccountHost::new(Arc::clone(&store), Box::new(reader.clone()), counter().0);
    (host, reader, store)
}

/// Ticks until what the reader said has been written down and compared.
fn settle_down(host: &AccountHost) {
    host.tick();
    let wait_until = std::time::Instant::now() + Duration::from_secs(20);
    while lock(&host.0.held).writing.is_some() {
        assert!(std::time::Instant::now() < wait_until, "the worker hangs");
        std::thread::sleep(Duration::from_millis(5));
        host.tick();
    }
}

fn ready(reader: &FakeReader, at: i64) {
    reader.change(|snapshot| {
        snapshot.generation = 1;
        snapshot.presence = Presence::Found;
        snapshot.state = State::Ready;
        snapshot.accounts = vec![AccountId::new(ACCOUNT)];
        snapshot.confirmed_ms = Some(at);
    });
}

fn all() -> TradeQuery {
    TradeQuery {
        standing: Some(Standing::Paper),
        accounts: vec![AccountId::new(ACCOUNT)],
        period: Period {
            from_ms: 0,
            to_ms: i64::MAX,
        },
        ..TradeQuery::default()
    }
}

#[test]
fn an_account_nobody_has_named_is_read_only_and_its_trades_are_written_nowhere() {
    let (host, reader, store) = setup();
    ready(&reader, 1);
    reader.change(|snapshot| {
        snapshot.fills = Arc::new(vec![fill("a.b.01", 5.0)]);
        snapshot.fills_revision = 1;
    });
    settle_down(&host);
    assert_eq!(
        host.view().state,
        State::ReadOnly(ReadOnlyReason::UnconfirmedAccount)
    );
    assert_eq!(host.view().unconfirmed().count(), 1);
    assert_eq!(lock(&store).last_trade().unwrap(), 0);
    host.confirm(&AccountId::new(ACCOUNT), Standing::Paper);
    settle_down(&host);
    assert_eq!(host.view().state, State::Ready);
    let index = lock(&store).trade_index(&all(), |_| 0).unwrap();
    assert_eq!(index.totals.trades, 1);
}

#[test]
fn a_change_nobody_can_explain_is_marked_until_it_is_settled() {
    let (host, reader, store) = setup();
    let account = AccountId::new(ACCOUNT);
    host.confirm(&account, Standing::Paper);
    ready(&reader, 1);
    reader.change(|snapshot| snapshot.positions = holding(10.0));
    settle_down(&host);
    assert_eq!(host.view().state, State::Ready);
    assert_eq!(
        lock(&store).last_look(&account).unwrap().unwrap().positions[0].2,
        10.0
    );
    // The program was away and holds more now, with no trade for it. Once is not enough: a trade
    // can come a moment after its position.
    reader.change(|snapshot| {
        snapshot.positions = holding(15.0);
        snapshot.confirmed_ms = Some(2);
    });
    settle_down(&host);
    assert_eq!(host.view().state, State::Ready);
    reader.change(|snapshot| snapshot.confirmed_ms = Some(3));
    settle_down(&host);
    assert_eq!(host.view().state, State::ReadOnly(ReadOnlyReason::Gap));
    assert_eq!(host.view().gaps[&account].len(), 1);
    host.settle(&account);
    reader.change(|snapshot| snapshot.confirmed_ms = Some(4));
    settle_down(&host);
    assert_eq!(host.view().state, State::Ready);
    // With its trade a change explains itself.
    reader.change(|snapshot| {
        snapshot.positions = holding(17.5);
        snapshot.fills = Arc::new(vec![fill("a.b.01", 2.5)]);
        snapshot.fills_revision = 1;
        snapshot.confirmed_ms = Some(5);
    });
    settle_down(&host);
    reader.change(|snapshot| snapshot.confirmed_ms = Some(6));
    settle_down(&host);
    assert_eq!(host.view().state, State::Ready);
}

#[test]
fn a_night_nobody_watched_is_remembered_until_a_report_covers_it() {
    let (host, reader, store) = setup();
    let account = AccountId::new(ACCOUNT);
    host.confirm(&account, Standing::Paper);
    ready(&reader, 1);
    settle_down(&host);
    let long_ago = now_ms() - 10 * 86_400_000;
    let mut look = lock(&store).last_look(&account).unwrap().unwrap();
    look.at_ms = long_ago;
    lock(&store).set_last_look(&account, &look).unwrap();
    reader.change(|snapshot| snapshot.confirmed_ms = Some(2));
    settle_down(&host);
    let (from, to) = host.view().unwatched[&account][0];
    assert_eq!(from, long_ago);
    let standings = lock(&store).account_standings().unwrap();
    let covered = crate::trading::ibkr::flex::Covered {
        account: account.clone(),
        from_ms: from - 1,
        to_ms: to,
    };
    lock(&store).record_covered(&[covered], &standings).unwrap();
    reader.change(|snapshot| snapshot.confirmed_ms = Some(3));
    settle_down(&host);
    assert!(host.view().unwatched[&account].is_empty());
}

#[test]
fn switched_off_nothing_runs_and_the_choice_stays() {
    let (host, reader, store) = setup();
    assert!(reader.on.load(Ordering::Acquire));
    ready(&reader, 1);
    assert!(host.is_offered());
    host.set_choices(Choices {
        is_on: false,
        ..Choices::default()
    });
    assert!(!reader.on.load(Ordering::Acquire));
    assert!(!host.is_offered());
    let again = FakeReader::default();
    let host = AccountHost::new(store.clone(), Box::new(again.clone()), counter().0);
    assert!(!host.choices().is_on);
    assert!(!again.on.load(Ordering::Acquire));
    assert!(
        host.inputs(&lock(&store)).is_found,
        "the switch stays to be turned on again"
    );
}

#[test]
fn the_pages_are_offered_only_where_a_program_is() {
    let (host, reader, _) = setup();
    assert!(!host.is_offered());
    reader.change(|snapshot| snapshot.presence = Presence::Absent);
    assert!(!host.is_offered());
    ready(&reader, 1);
    // A lost program is not a missing one: the pages stay and say so.
    reader.change(|snapshot| {
        snapshot.state = State::Lost(crate::trading::ibkr::snapshot::LostReason::NotRunning);
    });
    assert!(host.is_offered());
}

fn ms(text: &str) -> i64 {
    text.parse::<jiff::Timestamp>().unwrap().as_millisecond()
}

#[test]
fn a_report_is_fetched_once_each_morning_and_an_hour_after_a_failure() {
    let hour = 3_600_000;
    let morning = ms("2026-12-29T11:00:00Z");
    assert!(is_due(None, None, morning));
    assert!(!is_due(None, Some(morning - hour / 2), morning));
    assert!(is_due(None, Some(morning - hour), morning));
    assert!(
        is_due(Some(morning - hour), None, morning),
        "six has struck"
    );
    assert!(!is_due(Some(morning - hour), None, morning - 1));
    assert!(!is_due(Some(morning + 1), None, morning + 10 * hour));
}

#[test]
fn the_first_report_is_everything_ibkr_has_and_later_ones_the_last_days() {
    let now = ms("2026-12-29T17:00:00Z");
    let days = |fetched: Option<&str>| -> Vec<(String, String)> {
        stretches(fetched, now)
            .into_iter()
            .map(|(from, to)| (from.to_string(), to.to_string()))
            .collect()
    };
    let first = days(None);
    assert_eq!(first[0], ("2025-12-29".into(), "2026-12-28".into()));
    assert_eq!(first.last().unwrap().0, "2022-01-01");
    assert_eq!(first.len(), 5);
    assert_eq!(
        days(Some("20261227")),
        [("2026-12-20".to_owned(), "2026-12-28".to_owned())]
    );
}

const REPORT: &str = r#"<FlexQueryResponse><FlexStatements>
<FlexStatement accountId="DU0000001" fromDate="20260101" toDate="20260131"><Trades>
<Trade accountId="DU0000001" currency="USD" assetCategory="STK" symbol="AAPL" conid="1"
 dateTime="20260115;093005" quantity="1" tradePrice="1" buySell="BUY" ibExecID="a.b.01"
 levelOfDetail="EXECUTION"/></Trades></FlexStatement>
</FlexStatements></FlexQueryResponse>"#;

#[test]
fn a_report_is_taken_in_once_however_often_it_is_read() {
    let (host, _, store) = setup();
    assert_eq!(take_in(&store, REPORT).unwrap().unknown_accounts, 1);
    host.confirm(&AccountId::new(ACCOUNT), Standing::Paper);
    assert_eq!(take_in(&store, REPORT).unwrap().new, 1);
    assert_eq!(take_in(&store, REPORT).unwrap(), Imported::default());
    assert_eq!(
        take_in(&store, &REPORT.replace("\"EXECUTION\"", "\"ORDER\"")),
        Err(FlexProblem::NoExecutions)
    );
}

#[test]
fn years_before_the_account_are_no_failure_and_a_bad_token_is() {
    let (host, _, store) = setup();
    host.confirm(&AccountId::new(ACCOUNT), Standing::Paper);
    let settings = FlexSettings {
        query_id: "77".into(),
        has_token: true,
        ..FlexSettings::default()
    };
    let now = ms("2026-12-29T17:00:00Z");
    let run = |fetch: &dyn Fn(&str, &str) -> Result<String, FlexError>| {
        lock(&store)
            .set_setting(super::flex::KEY, &settings)
            .unwrap();
        fetch_all(&store, &settings, now, fetch)
    };
    let young = run(&|_, to| {
        if to.starts_with("2026") {
            Ok(REPORT.to_owned())
        } else {
            Err(FlexError::Refused(Refusal::Other(1003)))
        }
    });
    assert_eq!((young.problem, young.imported.unwrap().new), (None, 1));
    let saved: FlexSettings = lock(&store).setting(super::flex::KEY).unwrap();
    assert_eq!(saved.fetched_to.as_deref(), Some("20261228"));
    // An unrecognised refusal of an older stretch is not evidence that the account
    // had no trades then. The next fetch must still ask for those years.
    let unknown = Refusal::Other(9999);
    let failed = run(&|_, to| {
        if to.starts_with("2026") {
            Ok(REPORT.to_owned())
        } else {
            Err(FlexError::Refused(unknown))
        }
    });
    let saved: FlexSettings = lock(&store).setting(super::flex::KEY).unwrap();
    assert_eq!(
        (failed.problem, failed.fetched, saved.fetched_to),
        (Some(FlexProblem::Refused(unknown)), None, None)
    );

    let bad = run(&|_, _| Err(FlexError::Refused(Refusal::TokenExpired)));
    assert_eq!(
        bad.problem,
        Some(FlexProblem::Refused(Refusal::TokenExpired))
    );
    assert_eq!(bad.fetched, None);
}

#[test]
fn a_year_is_summed_up_from_its_days() {
    let day = |high: f64, low: f64, volume: f64| local_charts_market_core::Kline {
        high,
        low,
        volume,
        open_time: 0,
        close_time: 0,
        open: low,
        close: high,
    };
    let figures = super::yearly::figures(&[
        day(12.0, 9.0, 100.0),
        day(15.0, 10.0, 300.0),
        day(11.0, 8.0, 7.0),
    ]);
    assert_eq!((figures.high, figures.low), (Some(15.0), Some(8.0)));
    assert_eq!(figures.volume, Some(200.0), "today's volume is not whole");
}

#[test]
fn a_cut_off_flex_report_cannot_close_an_unwatched_gap_or_skip_its_year() {
    let (host, _, store) = setup();
    let account = AccountId::new(ACCOUNT);
    host.confirm(&account, Standing::Paper);
    let settings = FlexSettings {
        query_id: "77".into(),
        has_token: true,
        ..FlexSettings::default()
    };
    lock(&store)
        .set_setting(super::flex::KEY, &settings)
        .unwrap();
    let now = ms("2026-12-29T17:00:00Z");
    // The first execution is whole. The next one ends before its closing quote.
    let prefix = REPORT.split_once("</Trades>").unwrap().0;
    let cut = format!(r#"{prefix}<Trade accountId="{ACCOUNT}" dateTime="20260120;"#);
    let _ = fetch_all(&store, &settings, now, &|from, to| {
        if to == "20261228" {
            Ok(cut.clone())
        } else {
            Ok(format!(
                r#"<FlexQueryResponse><FlexStatements><FlexStatement accountId="{ACCOUNT}" fromDate="{from}" toDate="{to}"><Trades/></FlexStatement></FlexStatements></FlexQueryResponse>"#
            ))
        }
    });
    let store = lock(&store);
    let saved: FlexSettings = store.setting(super::flex::KEY).unwrap();
    let covered = store
        .is_covered(
            &account,
            Standing::Paper,
            ms("2026-01-20T14:00:00Z"),
            ms("2026-01-20T15:00:00Z"),
        )
        .unwrap();
    assert_eq!((covered, saved.fetched_to), (false, None));
}

#[test]
fn a_report_with_trades_left_out_is_no_reason_to_skip_those_years() {
    let (host, _, store) = setup();
    let settings = FlexSettings {
        query_id: "77".into(),
        has_token: true,
        ..FlexSettings::default()
    };
    let now = ms("2026-12-29T17:00:00Z");
    lock(&store)
        .set_setting(super::flex::KEY, &settings)
        .unwrap();
    // Nobody has said whether the account is live or paper.
    let first = fetch_all(&store, &settings, now, &|_, _| Ok(REPORT.to_owned()));
    assert_eq!(first.imported.unwrap().unknown_accounts, 1);
    assert_eq!(first.fetched.unwrap().to, None);
    // Then the query's dates are in a form that is not read.
    host.confirm(&AccountId::new(ACCOUNT), Standing::Paper);
    let odd = REPORT.replace("20260115;093005", "01/15/2026;093005");
    let second = fetch_all(&store, &settings, now, &|_, _| Ok(odd.clone()));
    assert!(second.imported.unwrap().unreadable > 0);
    assert_eq!(second.fetched.unwrap().to, None);
    let saved: FlexSettings = lock(&store).setting(super::flex::KEY).unwrap();
    assert_eq!(saved.fetched_to, None);
}

/// Ticks until the running report has ended.
fn report_done(host: &AccountHost) {
    let wait_until = std::time::Instant::now() + Duration::from_secs(20);
    loop {
        host.tick();
        if !host.view().flex.is_running {
            return;
        }
        assert!(std::time::Instant::now() < wait_until, "the worker hangs");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A host whose reports are made by `make`, and the first days they were asked for.
fn reporting(
    make: impl Fn(&str) -> String + Send + Sync + 'static,
) -> (AccountHost, FakeReader, Arc<Mutex<Vec<String>>>) {
    let (host, reader, store) = setup();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let settings = FlexSettings {
        query_id: "77".into(),
        has_token: true,
        // So that no morning starts one by itself.
        fetched_ms: Some(i64::MAX),
        ..FlexSettings::default()
    };
    lock(&store)
        .set_setting(super::flex::KEY, &settings)
        .unwrap();
    let mut state = super::flex::FlexState::load(&lock(&store));
    let log = Arc::clone(&asked);
    state.fetch = Arc::new(move |_, from, _| {
        lock(&log).push(from.to_owned());
        Ok(make(from))
    });
    lock(&host.0.held).flex = state;
    (host, reader, asked)
}

#[test]
fn fetching_again_after_naming_the_account_brings_every_year() {
    let (host, _, asked) = reporting(|_| REPORT.to_owned());
    host.fetch_flex();
    report_done(&host);
    assert_eq!(host.view().flex.imported.unwrap().unknown_accounts, 1);
    let whole = std::mem::take(&mut *lock(&asked));
    assert_eq!(whole.len(), 5);
    // What the app tells the person to do.
    host.confirm(&AccountId::new(ACCOUNT), Standing::Paper);
    host.fetch_flex();
    report_done(&host);
    assert_eq!(std::mem::take(&mut *lock(&asked)), whole);
    // Now all of it is there, and the last days are enough.
    host.fetch_flex();
    report_done(&host);
    assert_eq!(lock(&asked).len(), 1);
}

#[test]
fn a_report_for_the_query_before_says_nothing_of_the_new_one() {
    let gate = Arc::new(Mutex::new(()));
    let shut = lock(&gate);
    let door = Arc::clone(&gate);
    let (host, _, _) = reporting(move |_| {
        drop(lock(&door));
        REPORT.to_owned()
    });
    host.confirm(&AccountId::new(ACCOUNT), Standing::Paper);
    host.fetch_flex();
    host.set_flex("88", "");
    drop(shut);
    report_done(&host);
    let settings = host.view().flex.settings;
    assert_eq!(settings.query_id, "88");
    assert_eq!((settings.fetched_to, settings.fetched_ms), (None, None));
}

#[test]
fn pages_in_two_windows_are_both_heard() {
    let (host, reader, _) = setup();
    let key = |conid| (AccountId::new(ACCOUNT), conid);
    let positions = |conids: &[i32]| Interest {
        showing: true,
        orders: false,
        positions: Some(conids.iter().map(|conid| key(*conid)).collect()),
    };
    host.show(1, positions(&[1, 2]));
    let orders = Interest {
        showing: true,
        orders: true,
        positions: None,
    };
    host.show(2, orders.clone());
    host.show(3, positions(&[2, 3]));
    let together = lock(&reader.interest).clone();
    assert!(together.orders);
    assert_eq!(together.positions, Some(vec![key(1), key(2), key(3)]));
    // A page that says something new says it for itself only.
    host.show(1, orders);
    let together = lock(&reader.interest).clone();
    assert_eq!(together.positions, Some(vec![key(2), key(3)]));
}
