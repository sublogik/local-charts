use super::super::door::{Failure, Heard, Link};
use super::super::session::{Now, Session};
use super::fake::{ACCOUNT, Fake, execution_data, order_data, share};
use crate::trading::ibkr::port::Interest;
use crate::trading::ibkr::snapshot::{
    LostReason, Presence, ReadOnlyReason, Snapshot, State, Status,
};
use crate::trading::ibkr::standing::AccountId;
use ibapi::accounts::{PnLSingle, Position, PositionUpdate};
use ibapi::notices::{DroppedFrame, NoticeEvent};
use ibapi::orders::{Executions, OrderStatusKind, OrderUpdate, Orders};
use std::time::{Duration, Instant};

struct Run {
    fake: Fake,
    session: Session,
    start: Instant,
    ms: u64,
    published: Vec<Snapshot>,
}

impl Run {
    fn new() -> Self {
        let fake = Fake::new();
        Self {
            session: Session::new(Box::new(fake.clone()), 0, 0),
            fake,
            start: Instant::now(),
            ms: 0,
            published: Vec::new(),
        }
    }

    /// A run whose lists were all read and empty.
    fn confirmed() -> Self {
        let mut run = Self::new();
        run.fake.answer_empty();
        run.pass(1_500);
        assert_eq!(run.state(), State::Ready);
        run
    }

    fn now(&self) -> Now {
        Now {
            at: self.start + Duration::from_millis(self.ms),
            ms: self.ms as i64,
        }
    }

    fn step(&mut self) {
        let now = self.now();
        self.fake.wire().ms = self.ms;
        let published = &mut self.published;
        self.session
            .step(now, &mut |snapshot| published.push(snapshot.clone()));
    }

    /// Goes through `ms` milliseconds, a tenth of a second at a time.
    fn pass(&mut self, ms: u64) {
        for _ in 0..=ms / 100 {
            self.step();
            self.ms += 100;
        }
    }

    fn state(&self) -> State {
        self.session.snapshot().state
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.fake.wire().asked)
    }
}

fn position(quantity: f64) -> Heard<PositionUpdate> {
    position_of(265_598, quantity)
}

fn position_of(conid: i32, quantity: f64) -> Heard<PositionUpdate> {
    let mut position = Position::default();
    position.account = ACCOUNT.into();
    position.contract = share("AAPL", conid);
    position.position = quantity;
    Heard::Row(PositionUpdate::Position(position))
}

#[test]
fn everything_is_read_in_order_before_it_is_ready() {
    let mut run = Run::new();
    run.step();
    run.step();
    assert_eq!(run.state(), State::Confirming);
    // Events first, so that nothing between the lists is missed.
    assert_eq!(run.asked(), ["events", "settings", "open"]);
    run.fake.wire().open.push_back(Heard::End);
    run.step();
    assert_eq!(run.asked(), ["completed"]);
    run.fake.wire().completed.push_back(Heard::End);
    run.step();
    assert_eq!(run.asked(), ["positions"]);
    {
        let mut wire = run.fake.wire();
        wire.positions.push_back(position(100.3));
        wire.positions.push_back(Heard::Row(PositionUpdate::End));
        wire.executions.push_back(Heard::End);
    }
    run.pass(100);
    assert_eq!(run.asked(), ["executions Some(7)"]);
    assert_eq!(run.state(), State::Confirming);
    run.pass(600);
    assert_eq!(
        run.asked(),
        Vec::<String>::new(),
        "a second is left between"
    );
    run.pass(400);
    assert_eq!(run.asked(), ["completed"]);
    assert_eq!(run.state(), State::Confirming);
    run.fake.wire().completed.push_back(Heard::End);
    run.step();
    assert_eq!(run.state(), State::Ready);
    let snapshot = run.session.snapshot();
    assert_eq!(snapshot.positions[0].news.quantity, 100.3);
    assert!(snapshot.confirmed_ms.is_some());
    assert_eq!(snapshot.presence, Presence::Found);
}

#[test]
fn an_event_while_the_lists_are_read_is_kept_against_an_older_answer() {
    let mut run = Run::new();
    run.step();
    run.step();
    {
        let mut wire = run.fake.wire();
        wire.events
            .push_back(Heard::Row(OrderUpdate::OpenOrder(order_data(
                7,
                OrderStatusKind::Cancelled,
            ))));
    }
    run.step();
    {
        let mut wire = run.fake.wire();
        wire.open.push_back(Heard::Row(Orders::OpenOrder(order_data(
            7,
            OrderStatusKind::Submitted,
        ))));
    }
    run.fake.answer_empty();
    run.pass(1_500);
    assert_eq!(run.state(), State::Ready);
    assert_eq!(
        run.session.snapshot().orders[0].news.status,
        Status::Cancelled
    );
}

#[test]
fn a_lost_link_ends_the_connection_and_a_new_one_starts_from_nothing() {
    let mut run = Run::confirmed();
    run.fake.wire().positions.push_back(position(5.0));
    run.step();
    let before = run.session.snapshot().clone();
    assert_eq!(before.positions.len(), 1);
    run.fake.wire().link = Link {
        down: true,
        epoch: 1,
    };
    run.step();
    assert_eq!(run.state(), State::Lost(LostReason::LinkDown));
    assert_eq!(
        run.session.snapshot().positions.len(),
        1,
        "still shown, as old"
    );
    run.pass(10_000);
    assert_eq!(run.fake.wire().opened.len(), 1, "it waits for word");
    run.fake.wire().link = Link {
        down: false,
        epoch: 2,
    };
    run.pass(200);
    let after = run.session.snapshot();
    assert_eq!(after.state, State::Confirming);
    assert_eq!(after.generation, before.generation + 1);
    assert!(after.positions.is_empty());
    assert_eq!(run.fake.wire().opened.len(), 2);
    assert_eq!(run.fake.wire().alive, 1, "the old connection is gone");
}

#[test]
fn a_link_that_was_down_between_two_looks_counts_as_lost() {
    let mut run = Run::confirmed();
    run.fake.wire().link.epoch = 2;
    run.step();
    assert_eq!(run.state(), State::Lost(LostReason::LinkDown));
}

#[test]
fn a_stream_that_fails_or_skips_is_a_loss() {
    let mut run = Run::confirmed();
    run.fake
        .wire()
        .events
        .push_back(Heard::Failed(Failure::Broken));
    run.step();
    assert_eq!(run.state(), State::Lost(LostReason::Broken));

    let mut run = Run::confirmed();
    run.fake
        .wire()
        .notices
        .push_back(NoticeEvent::DroppedFrame(DroppedFrame::DecodeFailed {
            kind: ibapi::IncomingMessages::OpenOrder,
            error: String::new(),
        }));
    run.step();
    assert_eq!(run.state(), State::Lost(LostReason::Broken));
}

#[test]
fn a_program_that_stops_answering_is_doubted_and_then_lost() {
    let mut run = Run::new();
    run.pass(6_000);
    let snapshot = run.session.snapshot();
    assert!(snapshot.in_doubt(run.ms as i64), "the open list never came");
    run.pass(30_000);
    assert_eq!(
        run.fake.wire().opened.len(),
        2,
        "a new connection was tried"
    );
    assert!(
        run.published
            .iter()
            .any(|s| s.state == State::Lost(LostReason::Silent))
    );

    let mut run = Run::confirmed();
    run.published.clear();
    run.fake.wire().answers = Err(Failure::Silent);
    // The lists are read again once, then nothing is heard.
    run.fake.answer_empty();
    run.pass(21_000);
    let doubted = run
        .published
        .iter()
        .position(|s| s.asking_since_ms.is_some())
        .expect("the wait is shown before it starts");
    assert_eq!(
        run.published[doubted + 1].state,
        State::Lost(LostReason::Silent)
    );
}

#[test]
fn a_program_that_only_lets_itself_be_read_says_so_and_still_shows_positions() {
    let mut run = Run::new();
    {
        let mut wire = run.fake.wire();
        wire.settings = Ok(super::super::door::ApiSettings {
            read_only: Some(true),
            resends_orders: Some(false),
        });
        wire.open.push_back(Heard::Failed(Failure::Refused(321)));
        wire.positions.push_back(position(3.0));
        wire.positions.push_back(Heard::Row(PositionUpdate::End));
        wire.executions.push_back(Heard::End);
    }
    run.pass(500);
    assert_eq!(run.state(), State::ReadOnly(ReadOnlyReason::ReadOnlyApi));
    let snapshot = run.session.snapshot();
    assert!(snapshot.orders_refused);
    assert_eq!(snapshot.positions.len(), 1);
}

#[test]
fn settings_that_are_on_or_unknown_are_read_only() {
    let with = |settings| {
        let mut run = Run::new();
        run.fake.wire().settings = settings;
        run.fake.answer_empty();
        run.pass(1_500);
        run.state()
    };
    let known = |read_only, resends_orders| {
        Ok(super::super::door::ApiSettings {
            read_only,
            resends_orders,
        })
    };
    assert_eq!(
        with(known(Some(false), Some(true))),
        State::ReadOnly(ReadOnlyReason::ResendsOrders)
    );
    for unknown in [
        known(Some(false), None),
        known(None, Some(false)),
        Err(Failure::Unsupported),
        Err(Failure::Silent),
    ] {
        assert_eq!(
            with(unknown),
            State::ReadOnly(ReadOnlyReason::SettingsUnknown)
        );
    }
}

#[test]
fn the_program_at_another_address_is_followed_only_when_asked() {
    let mut run = Run::confirmed();
    {
        let mut wire = run.fake.wire();
        wire.connected = false;
        wire.refuses = Some(Failure::NotRunning);
        wire.known = Some("127.0.0.1:2".into());
        wire.endpoint = Some("127.0.0.1:2".into());
    }
    run.step();
    assert_eq!(run.state(), State::Lost(LostReason::Moved));
    run.fake.wire().opened.clear();
    for _ in 0..3 {
        run.fake.wire().refuses = Some(Failure::NotRunning);
        run.pass(40_000);
    }
    assert!(
        run.fake.wire().opened.iter().all(|at| at == "127.0.0.1:1"),
        "it tries only the address it had"
    );
    run.fake.wire().refuses = Some(Failure::NotRunning);
    run.pass(40_000);
    run.fake.wire().opened.clear();
    // Back to a loss first: the last tries got through again.
    run.fake.wire().connected = false;
    run.step();
    run.session.follow(run.now());
    run.step();
    assert_eq!(run.fake.wire().opened, ["127.0.0.1:2"]);
}

#[test]
fn a_program_that_is_not_there_is_no_connection() {
    let mut run = Run::new();
    run.fake.wire().endpoint = None;
    run.pass(20_000);
    let snapshot = run.session.snapshot();
    assert_eq!(snapshot.presence, Presence::Absent);
    assert_eq!(snapshot.state, State::Lost(LostReason::NotRunning));
    assert!(run.fake.wire().opened.is_empty());
    run.fake.wire().endpoint = Some("127.0.0.1:1".into());
    run.fake.answer_empty();
    run.pass(12_000);
    assert_eq!(run.state(), State::Ready);
}

#[test]
fn a_second_copy_does_not_read_and_says_why() {
    let mut run = Run::new();
    run.fake.wire().refuses = Some(Failure::IdTaken);
    run.step();
    assert_eq!(run.state(), State::Lost(LostReason::IdTaken));
}

#[test]
fn what_belongs_to_an_unlisted_account_is_not_shown() {
    let mut run = Run::confirmed();
    let mut stranger = execution_data("a.b.01.01", 9, 1.0);
    stranger.execution.account = "DU0000009".into();
    {
        let mut wire = run.fake.wire();
        wire.events
            .push_back(Heard::Row(OrderUpdate::ExecutionData(stranger)));
        wire.events
            .push_back(Heard::Row(OrderUpdate::ExecutionData(execution_data(
                "a.c.01.01",
                9,
                1.0,
            ))));
    }
    run.step();
    let fills = &run.session.snapshot().fills;
    assert_eq!(fills.len(), 1);
    assert_eq!(fills[0].news.exec_id, "a.c.01.01");
}

#[test]
fn a_changed_position_reads_the_orders_and_trades_again_soon() {
    let mut run = Run::confirmed();
    run.asked();
    run.fake.wire().positions.push_back(position(1.0));
    run.fake
        .wire()
        .executions
        .push_back(Heard::Row(Executions::ExecutionData(execution_data(
            "a.b.01.01",
            9,
            1.0,
        ))));
    run.fake.answer_empty();
    run.pass(1_000);
    let asked = run.asked();
    assert!(asked.contains(&"open".to_owned()));
    assert!(
        asked
            .iter()
            .any(|question| question.starts_with("executions"))
    );
    assert_eq!(run.session.snapshot().fills.len(), 1);
    assert_eq!(run.state(), State::Ready, "it stays ready meanwhile");
}

#[test]
fn a_week_of_trades_that_is_refused_becomes_the_programs_own_day() {
    let mut run = Run::new();
    {
        let mut wire = run.fake.wire();
        wire.executions
            .push_back(Heard::Failed(Failure::Refused(321)));
    }
    run.fake.answer_empty();
    run.pass(1_500);
    assert_eq!(run.state(), State::Ready);
    let asked = run.asked();
    assert!(asked.contains(&"executions Some(7)".to_owned()));
    assert!(asked.contains(&"executions None".to_owned()));
}

#[test]
fn results_are_followed_only_while_someone_looks() {
    let mut run = Run::confirmed();
    run.fake.wire().positions.push_back(position(1.0));
    run.pass(200);
    assert!(!run.asked().iter().any(|q| q.contains("results")));
    // The page of orders shows the account's results and no position's.
    let orders = Interest {
        showing: true,
        orders: true,
        positions: None,
    };
    run.session.set_interest(orders, run.now().at);
    run.pass(1_000);
    let asked = run.asked();
    assert!(asked.contains(&"account results".to_owned()));
    assert!(!asked.iter().any(|q| q.starts_with("results")));
    let interest = Interest {
        showing: true,
        orders: false,
        positions: Some(vec![(AccountId::new(ACCOUNT), 265_598)]),
    };
    run.session.set_interest(interest, run.now().at);
    run.pass(200);
    assert!(run.asked().contains(&"results 265598".to_owned()));
    // The page stopped drawing. When it draws again the streams are opened again.
    run.pass(6_000);
    run.asked();
    run.session.set_interest(
        Interest {
            showing: true,
            ..Interest::default()
        },
        run.now().at,
    );
    run.pass(100);
    assert!(run.asked().contains(&"account results".to_owned()));
}

/// The most messages in any one second, cancels included.
fn busiest_second(sent: &[(u64, String)]) -> usize {
    sent.iter()
        .map(|(from, _)| {
            sent.iter()
                .filter(|(at, _)| (*from..from + 1_000).contains(at))
                .count()
        })
        .max()
        .unwrap_or(0)
}

#[test]
fn a_long_list_never_sends_the_program_more_than_its_share() {
    let mut run = Run::confirmed();
    for conid in 1..=130 {
        run.fake.wire().positions.push_back(position_of(conid, 1.0));
    }
    let on_screen: Vec<(AccountId, i32)> = (1..=10).map(|n| (AccountId::new(ACCOUNT), n)).collect();
    run.fake.wire().sent.clear();
    for _ in 0..120 {
        run.session.set_interest(
            Interest {
                showing: true,
                orders: false,
                positions: Some(on_screen.clone()),
            },
            run.now().at,
        );
        run.fake.answer_empty();
        run.pass(900);
    }
    let sent = std::mem::take(&mut run.fake.wire().sent);
    assert!(busiest_second(&sent) <= 12, "{}", busiest_second(&sent));
    let count = |what: String| sent.iter().filter(|(_, sent)| *sent == what).count();
    for conid in 1..=130 {
        assert!(
            count(format!("results {conid}")) > 0,
            "{conid} never had a turn"
        );
    }
    for conid in 1..=10 {
        assert_eq!(count(format!("results {conid}")), 1);
        assert_eq!(
            count(format!("close results {conid}")),
            0,
            "it is on screen"
        );
    }
    // One message at a time: `ibapi` puts the thread to sleep for a second one.
    let figures: Vec<u64> = sent
        .iter()
        .filter(|(_, what)| what.contains("results"))
        .map(|(at, _)| *at)
        .collect();
    assert!(figures.windows(2).all(|two| two[0] < two[1]));
    // The page goes: the streams end one by one, and all of them do.
    for _ in 0..4 {
        run.fake.answer_empty();
        run.pass(5_900);
    }
    let sent = std::mem::take(&mut run.fake.wire().sent);
    assert!(busiest_second(&sent) <= 12, "{}", busiest_second(&sent));
    let count = |what: &str| {
        sent.iter()
            .filter(|(_, sent)| sent.starts_with(what))
            .count()
    };
    // The page counts as open for some seconds more, so a few still took turns.
    assert_eq!(count("close results") - count("results"), 40);
    assert!(
        sent.iter()
            .all(|(at, what)| !what.contains("results") || at + 5_000 < run.ms)
    );
}

#[test]
fn a_connection_that_ends_sends_no_burst_of_cancels() {
    for link_down in [true, false] {
        let mut run = Run::confirmed();
        for conid in 1..=40 {
            run.fake.wire().positions.push_back(position_of(conid, 1.0));
        }
        for _ in 0..8 {
            run.session.set_interest(
                Interest {
                    showing: true,
                    orders: false,
                    positions: Some((1..=40).map(|n| (AccountId::new(ACCOUNT), n)).collect()),
                },
                run.now().at,
            );
            run.fake.answer_empty();
            run.pass(900);
        }
        run.fake.wire().sent.clear();
        if link_down {
            run.fake.wire().link = Link {
                down: true,
                epoch: 1,
            };
        } else {
            run.fake
                .wire()
                .events
                .push_back(Heard::Failed(Failure::Broken));
        }
        run.pass(9_000);
        let sent = std::mem::take(&mut run.fake.wire().sent);
        assert!(busiest_second(&sent) <= 12, "{}", busiest_second(&sent));
    }
}

#[test]
fn simultaneous_position_stream_failures_end_at_the_usual_pace() {
    let mut run = Run::confirmed();
    let visible: Vec<_> = (1..=40).map(|n| (AccountId::new(ACCOUNT), n)).collect();
    for (_, conid) in &visible {
        run.fake
            .wire()
            .positions
            .push_back(position_of(*conid, 1.0));
    }
    let look = |run: &mut Run| {
        run.session.set_interest(
            Interest {
                showing: true,
                orders: false,
                positions: Some(visible.clone()),
            },
            run.now().at,
        );
        run.fake.answer_empty();
        run.pass(900);
    };
    for _ in 0..8 {
        look(&mut run);
    }
    assert_eq!(
        run.asked()
            .iter()
            .filter(|q| q.starts_with("results "))
            .count(),
        40
    );
    {
        let mut wire = run.fake.wire();
        wire.sent.clear();
        // One failure per active stream while the socket itself stays up.
        wire.results
            .extend((0..40).map(|_| Heard::Failed(Failure::Broken)));
    }
    for _ in 0..8 {
        look(&mut run);
    }
    let sent = std::mem::take(&mut run.fake.wire().sent);
    let peak = busiest_second(&sent);
    assert!(peak <= 12, "{peak} messages in one second");
    assert_eq!(
        sent.iter()
            .filter(|(_, what)| what.starts_with("close results "))
            .count(),
        40
    );
    assert_eq!(run.state(), State::Ready);
}

#[test]
fn a_program_whose_own_link_is_down_is_asked_nothing() {
    let mut run = Run::new();
    run.fake.wire().link = Link {
        down: true,
        epoch: 1,
    };
    run.pass(200);
    assert_eq!(run.state(), State::Lost(LostReason::LinkDown));
    assert_eq!(run.asked(), Vec::<String>::new());
}

#[test]
fn zeros_from_a_stream_that_failed_right_after_are_not_believed() {
    let mut run = Run::confirmed();
    run.fake.wire().positions.push_back(position(1.0));
    let look = |run: &mut Run| {
        let interest = Interest {
            showing: true,
            orders: false,
            positions: Some(vec![(AccountId::new(ACCOUNT), 265_598)]),
        };
        run.session.set_interest(interest, run.now().at);
        run.fake.answer_empty();
        run.pass(900);
    };
    look(&mut run);
    let results = |daily: f64| {
        Heard::Row(PnLSingle {
            position: 1.0,
            daily_pnl: Some(daily),
            ..PnLSingle::default()
        })
    };
    run.fake.wire().results.push_back(results(7.5));
    look(&mut run);
    {
        let mut wire = run.fake.wire();
        wire.results.push_back(results(0.0));
        wire.results
            .push_back(Heard::Failed(Failure::Refused(2150)));
    }
    for _ in 0..8 {
        look(&mut run);
    }
    let position = &run.session.snapshot().positions[0];
    assert_eq!(position.results.and_then(|r| r.daily), Some(7.5));
}
