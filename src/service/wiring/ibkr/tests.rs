//! Which program is asked, over a stand-in of each on 127.0.0.1.

use super::*;
use crate::service::wiring::desktop::fake::FakeDesktop;
use crate::service::wiring::gateway::Connection;
use crate::service::wiring::gateway::fake_tws::FakeTws;
use local_charts_market::ports::gateway::{BarFeed, DesktopFault, Stamp};
use std::sync::atomic::{AtomicI64, Ordering};

/// Wednesday 2026-12-16 10:31:30 in New York.
const MIDSESSION: i64 = 1_797_435_090;
const LOOKS: Duration = Duration::from_millis(100);

struct Rig {
    now: Arc<AtomicI64>,
    desktop: FakeDesktop,
    tws_port: u16,
    gateway: IbkrGateway,
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

/// Nothing but IBKR Desktop runs. `token`: whether it is set up.
fn rig(token: bool) -> Rig {
    rig_with(token, FakeDesktop::gateway)
}

fn rig_with(token: bool, client: impl FnOnce(&FakeDesktop) -> DesktopGateway) -> Rig {
    let now = Arc::new(AtomicI64::new(MIDSESSION * 1_000));
    let desktop = FakeDesktop::start(Arc::clone(&now));
    let tws_port = free_port();
    let tws = TwsGateway::at(Connection {
        host: "127.0.0.1".to_owned(),
        port: Some(tws_port),
        reserved_lines: 0,
    });
    let gateway = IbkrGateway::new(
        Arc::new(tws),
        Arc::new(client(&desktop)),
        Box::new(move || token),
        Box::new(move || token),
        LOOKS,
    );
    Rig {
        now,
        desktop,
        tws_port,
        gateway,
    }
}

impl Rig {
    fn start_tws(&self) -> FakeTws {
        let fake = FakeTws::start(&format!("127.0.0.1:{}", self.tws_port)).expect("a free port");
        fake.set_now(MIDSESSION);
        fake
    }

    fn bars(&self) -> Result<Vec<Bar>, Error> {
        self.gateway.bars(&BarsRequest {
            feed: BarFeed::Regular,
            ticker: "AAPL",
            length: Timeframe::MINUTE_1,
            before_ms: None,
            count: 60,
        })
    }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn without_a_token_nothing_but_trader_workstation_is_ever_asked() {
    let rig = rig(false);
    assert!(matches!(rig.bars(), Err(Error::NotRunning(_))));
    assert!(rig.gateway.search("AAPL").is_err());
    let now = Instant::now();
    let (link, probe) = rig.gateway.chart_link(now);
    assert!(link.restored.is_none() && !probe);
    rig.gateway.focus("AAPL");
    let tws = rig.start_tws();
    wait_for("it is found", || rig.bars().is_ok());
    assert_eq!(tws.client_ids().len(), 1);
    assert_eq!(rig.gateway.road(), Road::Tws);
    assert!(rig.desktop.asked().is_empty());
    assert!(!rig.gateway.activity().desktop);
    assert_eq!(
        rig.gateway.generation(),
        rig.gateway.0.tws.generation(),
        "nothing is counted differently"
    );
}

#[test]
fn trader_workstation_comes_first_and_desktop_only_while_it_is_away() {
    let rig = rig(true);
    let tws = rig.start_tws();
    let from_tws = rig.bars().unwrap();
    assert!(rig.desktop.asked().is_empty(), "it is not even looked for");
    let generation = rig.gateway.generation();
    // Closed: IBKR Desktop takes over.
    tws.stop();
    drop(tws);
    wait_for("desktop answers", || {
        rig.bars().is_ok() && rig.gateway.road() == Road::Desktop
    });
    let from_desktop = rig.bars().unwrap();
    assert_ne!(from_tws, from_desktop, "no candle of the other is left");
    assert!(rig.gateway.generation() > generation);
    let (link, _) = rig.gateway.chart_link(Instant::now());
    assert!(!link.offline);
    let restored = link.restored.expect("the charts are told to read again");
    assert_eq!(rig.gateway.connected_road(), Some(Road::Desktop));
    // Open again: it takes over by itself, without a chart waiting for it.
    let tws = rig.start_tws();
    wait_for("back", || {
        let _ = rig.bars();
        rig.gateway.road() == Road::Tws
    });
    wait_for("its candles", || {
        rig.bars().is_ok_and(|bars| bars == from_tws)
    });
    let (link, _) = rig.gateway.chart_link(Instant::now());
    assert!(link.restored.unwrap() > restored);
    let asked = rig.desktop.asked_of("/history").len();
    rig.bars().unwrap();
    assert_eq!(rig.desktop.asked_of("/history").len(), asked);
    drop(tws);
}

#[test]
fn an_answer_begun_before_the_change_is_not_used() {
    let rig = rig(true);
    rig.bars().unwrap();
    assert_eq!(rig.gateway.road(), Road::Desktop);
    rig.desktop
        .set(|desktop| desktop.takes = Duration::from_millis(1_500));
    std::thread::scope(|scope| {
        let slow = scope.spawn(|| rig.gateway.prices(&["SPY"]));
        std::thread::sleep(Duration::from_millis(100));
        let _tws = rig.start_tws();
        wait_for("trader workstation takes over", || {
            Inner::look_for_tws(&rig.gateway.0);
            rig.gateway.road() == Road::Tws
        });
        assert_eq!(slow.join().unwrap(), Err(Error::ConnectionLost));
    });
}

#[test]
fn desktop_closed_and_opened_again_tells_the_charts_to_read_what_they_missed() {
    let rig = rig(true);
    rig.bars().unwrap();
    let (port, identity) = (rig.desktop.port(), Arc::clone(&rig.desktop.identity));
    rig.desktop.stop();
    wait_for("it is gone", || {
        rig.now.fetch_add(60_000, Ordering::AcqRel);
        rig.bars().is_err()
    });
    let (link, probe) = rig.gateway.chart_link(Instant::now());
    assert!(link.offline && probe, "a chart says so and looks for it");
    let _again = FakeDesktop::start_as(Arc::clone(&rig.now), port, identity);
    wait_for("it is found by the look alone", || {
        rig.gateway.probe_link();
        !rig.gateway.chart_link(Instant::now()).0.offline
    });
    assert!(rig.gateway.chart_link(Instant::now()).0.restored.is_some());
    let bars = rig.bars().unwrap();
    let forming = rig.now.load(Ordering::Acquire).div_euclid(60_000) * 60_000;
    assert_eq!(bars.last().unwrap().stamp, Stamp::Instant(forming));
    let opened: Vec<i64> = bars
        .iter()
        .rev()
        .take(50)
        .map(|bar| match bar.stamp {
            Stamp::Instant(at) => at,
            Stamp::Day(_) => panic!("minutes"),
        })
        .collect();
    assert!(opened.windows(2).all(|pair| pair[0] - pair[1] == 60_000));
}

#[test]
fn what_the_person_can_put_right_in_desktop_is_said_when_nothing_else_runs() {
    let rig = rig(true);
    rig.desktop.set(|desktop| desktop.token = "y".repeat(43));
    assert_eq!(rig.bars(), Err(Error::Desktop(DesktopFault::Token)));
    // It does not keep Trader Workstation from being found.
    let _tws = rig.start_tws();
    wait_for("trader workstation", || rig.bars().is_ok());
    assert_eq!(rig.gateway.road(), Road::Tws);
}

#[test]
fn what_is_missing_in_settings_is_not_said_of_a_program_that_is_not_running() {
    let rig = rig_with(true, FakeDesktop::gateway_without_certificate);
    let missing = Error::Desktop(DesktopFault::NoCertificate);
    assert_eq!(rig.bars(), Err(missing));
    assert!(rig.desktop.asked().is_empty());
    rig.desktop.stop();
    wait_for("nothing runs", || {
        matches!(rig.bars(), Err(Error::NotRunning(_)))
    });
}

#[test]
fn a_probe_that_came_too_late_does_not_keep_the_next_from_being_made() {
    let rig = rig(true);
    let tws = rig.start_tws();
    rig.bars().unwrap();
    tws.stop();
    drop(tws);
    let link = &rig.gateway.0.tws;
    wait_for("a probe is asked for", || link.chart_link(Instant::now()).1);
    // Before the worker comes to it a chart's own request finds IBKR Desktop.
    rig.gateway.0.turn(0, Road::Desktop, true);
    rig.gateway.probe_link();
    let later = Instant::now() + Duration::from_secs(10);
    assert!(link.chart_link(later).1, "the link is looked at again");
}

#[test]
fn charts_wait_for_a_silent_desktop_together_and_let_others_compute() {
    use crate::service::work_queue::WorkQueue;
    let wait = Duration::from_millis(1_500);
    let rig = Arc::new(rig_with(true, |fake| fake.gateway_waiting(wait)));
    rig.desktop
        .set(|desktop| desktop.takes = Duration::from_secs(4));
    let queue = WorkQueue::waiting_apart(1, 8);
    let begun = Instant::now();
    let charts: Vec<_> = (0..6)
        .map(|_| {
            let rig = Arc::clone(&rig);
            queue.start(None, move || rig.bars())
        })
        .collect();
    assert_eq!(queue.start(None, || 7).wait(), Some(7));
    assert!(begun.elapsed() < wait, "a script computes meanwhile");
    for chart in charts {
        assert_eq!(chart.wait(), Some(Err(Error::TimedOut)));
    }
    let took = begun.elapsed();
    assert!(took < 2 * wait, "one wait for all: {took:?}");
}

/// An offline chart asks whether it may look again as often as it is drawn.
#[test]
fn a_chart_looks_for_a_program_now_and_then() {
    let rig = rig(true);
    rig.bars().unwrap();
    rig.desktop.stop();
    rig.now.fetch_add(600_000, Ordering::AcqRel);
    wait_for("it is gone", || rig.bars().is_err());
    let now = Instant::now();
    assert!(rig.gateway.chart_link(now).1);
    rig.gateway.probe_link();
    assert!(!rig.gateway.chart_link(now).1);
    assert!(rig.gateway.chart_link(now + PROBE_EVERY).1);
}
