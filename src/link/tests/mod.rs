//! The link as a phone finds it: a real server on this computer's loopback address, a market that is
//! only in memory, and a client that pins the certificate. Loopback is only ever served here; what is
//! served for real is decided in `listen`, tested in [`places`].

pub(super) mod direct;
mod gate;
mod lab;
mod phone;
mod places;

use super::desk::tests::{COIN, FakeMarket, MINUTE, NOW, minutes};
use super::listen::{Place, Prefix};
use super::*;
use crate::model::link::{AddressState, CodeState, GatewayStatus, Route};
use crate::service::tls_identity::{LINK, LINK_SUBJECT};
use local_charts_market_core::lock::lock;
use phone::{Code, Link, Phone as TestPhone};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::atomic::Ordering;
use std::time::Instant;
use tokio_rustls::rustls;
use wire::pc::{FeedState, ToPhone};

const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// The store, and whether it works.
#[derive(Default)]
struct Memory {
    phones: Mutex<Vec<Phone>>,
    port: Mutex<Option<u16>>,
    broken: Mutex<bool>,
    during_save: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Keep for Memory {
    fn save_phones(&self, phones: &[Phone]) -> Result<(), String> {
        let during = lock(&self.during_save).take();
        if let Some(during) = during {
            during();
        }
        if *lock(&self.broken) {
            return Err("the disk is full".to_owned());
        }
        *lock(&self.phones) = phones.to_vec();
        Ok(())
    }

    fn save_port(&self, port: u16) -> Result<(), String> {
        *lock(&self.port) = Some(port);
        Ok(())
    }
}

/// A running link and what it stands on.
struct Rig {
    server: LinkServer,
    keep: Arc<Memory>,
    market: Arc<FakeMarket>,
    places: Arc<Mutex<Vec<Place>>>,
}

fn here(address: IpAddr) -> Place {
    Place {
        address,
        route: Route::Lan,
        from: vec![Prefix {
            address: HERE,
            length: 8,
        }],
    }
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn rig_with(market: Arc<FakeMarket>, times: Times, port: Option<u16>) -> Rig {
    let keep = Arc::new(Memory::default());
    let places = Arc::new(Mutex::new(vec![here(HERE)]));
    let scanned = Arc::clone(&places);
    let server = LinkServer::start_at(
        Setup {
            phones: Vec::new(),
            networks: Vec::new(),
            port,
            keep: keep.clone(),
            identity: Box::new(|| TlsIdentity::generate(&LINK, LINK_SUBJECT)),
            scan: Arc::new(move |_| Ok(lock(&scanned).clone())),
            source: market.clone(),
            redraw: Notify::new(|| {}),
        },
        Pace {
            look: Duration::from_millis(50),
            times,
        },
    )
    .unwrap();
    // An address is shown before it can be reached where the port is taken, which a test with a port of its
    // own may want. One that has it picked wants a server.
    until("it listens", || {
        let view = server.view();
        view.is_listening() || (port.is_some() && !view.addresses.is_empty())
    });
    Rig {
        server,
        keep,
        market,
        places,
    }
}

fn rig() -> Rig {
    rig_with(FakeMarket::new(minutes(600)), Times::default(), None)
}

impl Rig {
    /// A new code. It names the addresses that listen, and on a busy computer a look at the networks can take
    /// so long that for a moment none does.
    fn code(&self) -> Code {
        self.server.start_code().unwrap();
        let mut text = None;
        until("the code has an address", || {
            text = self.server.code();
            text.is_some()
        });
        Code::read(&text.unwrap())
    }

    fn pair(&self, name: &str) -> (TestPhone, Link) {
        let phone = TestPhone::new(name, self.code());
        let link = self.let_in(&phone);
        (phone, link)
    }

    /// Connects `phone` with its code; the user compares the numbers and allows it.
    fn let_in(&self, phone: &TestPhone) -> Link {
        std::thread::scope(|scope| {
            let link = scope.spawn(|| phone.connect(true));
            self.server.allow(&self.asking(phone));
            link.join().unwrap()
        })
    }

    /// Waits until the user is asked about `phone`, and returns the number it shows too.
    fn asking(&self, phone: &TestPhone) -> String {
        let mut shown = None;
        until("the user is asked", || {
            if let CodeState::Asking { name, check, .. } = self.server.view().code {
                assert_eq!(name, phone.name);
                shown = Some(check);
            }
            shown.is_some()
        });
        let check = shown.unwrap();
        assert_eq!(check, phone.check());
        check
    }

    /// A new minute opens and the last price of it is `close`.
    fn trade(&self, close: f64, new_minute: bool) {
        self.market.set(|market| {
            let mut last = market.candles.last().unwrap().clone();
            if new_minute {
                last.open_time += MINUTE;
                last.close_time += MINUTE;
            }
            last.close = close;
            last.high = last.high.max(close);
            if !new_minute {
                market.candles.pop();
            }
            market.candles.push(last);
            market.restored = Some(Instant::now());
        });
    }

    fn truth(&self) -> Vec<(i64, f64)> {
        let candles = lock(&self.market.market).candles.clone();
        candles
            .iter()
            .map(|candle| (candle.open_time, candle.close))
            .collect()
    }
}

/// Pairs a phone without a connection.
fn admit(rig: &Rig, key: roster::Presented) -> String {
    let roster = &rig.server.hub.roster;
    let admitted = |key: &roster::Presented| match roster.admit(key, &[7; 32], Instant::now(), NOW)
    {
        roster::Admission::In(id) => Some(id),
        _ => None,
    };
    assert!(admitted(&key).is_none(), "the user is asked first");
    let CodeState::Asking { check, .. } = roster.code_state() else {
        panic!("nobody waits");
    };
    roster.allow("000 00x", Instant::now(), NOW);
    assert!(admitted(&key).is_none(), "another number allows nobody");
    roster.allow(&check, Instant::now(), NOW);
    admitted(&key).unwrap()
}

/// An answer without its date, the one line that is the clock's.
fn undated(answer: &[u8]) -> String {
    String::from_utf8_lossy(answer)
        .split_inclusive("\r\n")
        .filter(|line| !line.to_ascii_lowercase().starts_with("date:"))
        .collect()
}

#[test]
fn a_phone_pairs_once_and_comes_back_with_its_key() {
    let rig = rig();
    let (phone, link) = rig.pair("Pixel 9");
    assert_eq!(
        rig.server.view().code,
        CodeState::Used("Pixel 9".to_owned())
    );
    let saved = lock(&rig.keep.phones).clone();
    assert_eq!((saved.len(), saved[0].name.as_str()), (1, "Pixel 9"));
    let kept = serde_json::to_string(&saved).unwrap();
    assert!(!kept.contains(&phone.key), "only a hash of the key is kept");
    assert!(rig.server.code().is_none());
    until("it is shown as connected", || {
        rig.server.view().phones[0].connected
    });
    drop(link);
    until("it is gone", || !rig.server.view().phones[0].connected);
    drop(phone.connect(false));

    // The answer to a pairing can be lost: the same request works again, though its code is used.
    drop(phone.connect(true));
    assert_eq!(lock(&rig.keep.phones).len(), 1);
    // Scanning another code keeps the phone and uses that code up.
    let again = TestPhone {
        code: rig.code(),
        ..phone
    };
    drop(again.connect(true));
    assert!(rig.server.code().is_none());
    assert_eq!(lock(&rig.keep.phones).len(), 1);
}

/// Whoever saw the code can send it. Nobody is let in before the user has seen their number, and a code that
/// two phones have lets in neither.
#[test]
fn a_code_that_somebody_else_has_too_lets_nobody_in() {
    let rig = rig();
    let code = rig.code();
    let owner = TestPhone::new("Pixel 9", code.clone());
    let thief = TestPhone::new("Pixel 9", code);
    assert_ne!(owner.check(), thief.check());
    std::thread::scope(|scope| {
        let first = scope.spawn(|| thief.dial(true).is_ok());
        let shown = rig.asking(&thief);
        assert!(owner.dial(true).is_err());
        assert!(!first.join().unwrap());
        rig.server.allow(&shown);
    });
    assert_eq!(rig.server.view().code, CodeState::Contested);
    assert!(rig.server.code().is_none());
    assert!(lock(&rig.keep.phones).is_empty());
    assert!(thief.dial(true).is_err());
}

/// Run the other action at the point where the store might be waiting for SQLite.
#[tokio::test]
async fn a_claim_that_ends_during_the_save_cannot_be_allowed() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Change {
        Contest,
        Deny,
        Stop,
        Replace,
        SaveFails,
        UndoFails,
        UndoThenAllow,
    }
    use Change::*;
    for change in [
        Contest,
        Deny,
        Stop,
        Replace,
        SaveFails,
        UndoFails,
        UndoThenAllow,
    ] {
        let keep = Arc::new(Memory::default());
        let roster = Arc::new(Roster::new(vec![], keep.clone()));
        let claim = |roster: &Roster| {
            roster.start_code(pairing::LIFETIME).unwrap();
            let code = Code::read(&roster.code_text(&[7; 32], 31877, &[HERE]).unwrap());
            let phone = roster::Presented {
                key: Zeroizing::new([1; 32]),
                code: pairing::secret(&code.secret),
                name: Some("Phone".to_owned()),
            };
            let roster::Admission::Asked(asked) =
                roster.admit(&phone, &[7; 32], Instant::now(), NOW)
            else {
                panic!("expected a decision")
            };
            (phone, asked)
        };
        let (mut phone, asked) = claim(&roster);
        let asking = roster.code_state();
        let CodeState::Asking { check, .. } = &asking else {
            panic!()
        };
        let other = Arc::clone(&roster);
        let store = Arc::clone(&keep);
        *lock(&keep.broken) = change == SaveFails;
        *lock(&keep.during_save) = Some(Box::new(move || {
            assert!(other.paired().is_empty());
            match change {
                Contest | UndoFails | UndoThenAllow => {
                    if change != Contest {
                        let disk = Arc::clone(&store);
                        *lock(&store.during_save) =
                            Some(Box::new(move || *lock(&disk.broken) = true));
                    }
                    phone.key = Zeroizing::new([2; 32]);
                    assert!(matches!(
                        other.admit(&phone, &[7; 32], Instant::now(), NOW),
                        roster::Admission::Refused
                    ));
                }
                Deny => other.deny(),
                Stop => other.close_all(Close::Leaving, true),
                // A new code, but the very same phone and check number.
                Replace | SaveFails => {
                    claim(&other);
                }
            }
        }));
        roster.allow(check, Instant::now(), NOW);
        assert!(asked.answer().await.is_none());
        let expected = match change {
            Contest | UndoFails | UndoThenAllow => CodeState::Contested,
            Deny => CodeState::Denied,
            Stop => CodeState::None,
            Replace | SaveFails => asking.clone(),
        };
        assert_eq!(roster.code_state(), expected, "{change:?}");
        assert!(roster.paired().is_empty(), "{change:?}");
        if change == UndoThenAllow {
            // The next real approval also rewrites the whole roster. It must end the warning.
            let (_, waiting) = claim(&roster);
            roster.allow("wrong", Instant::now(), NOW);
            assert_eq!(roster.code_state(), asking);
            roster.allow(check, Instant::now(), NOW);
            assert!(matches!(
                roster.code_state(),
                CodeState::Asking { error: Some(_), .. }
            ));
            assert!(roster.paired().is_empty());
            *lock(&keep.broken) = false;
            roster.allow(check, Instant::now(), NOW);
            assert_eq!(roster.paired().len(), 1);
            assert_eq!(
                waiting.answer().await.as_deref(),
                Some(roster.paired()[0].id.as_str())
            );
            assert_eq!(roster.paired()[0].id, lock(&keep.phones)[0].id);
            assert!(roster.take_repair().is_none());
            continue;
        }
        if change == UndoFails {
            assert_eq!(lock(&keep.phones).len(), 1);
            assert!(roster.take_repair().is_some());
            roster.repair();
            assert!(roster.take_repair().is_some());
            *lock(&keep.broken) = false;
            roster.repair();
        }
        assert!(roster.take_repair().is_none());
        assert!(lock(&keep.phones).is_empty(), "{change:?}");
    }
}

#[test]
fn a_phone_the_user_does_not_know_is_refused() {
    let rig = rig();
    let phone = TestPhone::new("stranger", rig.code());
    std::thread::scope(|scope| {
        let dial = scope.spawn(|| phone.dial(true).err().unwrap());
        rig.asking(&phone);
        rig.server.deny();
        let answer = String::from_utf8(dial.join().unwrap()).unwrap();
        assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
    });
    assert_eq!(rig.server.view().code, CodeState::Denied);
    assert!(phone.dial(true).is_err());
    assert!(lock(&rig.keep.phones).is_empty());
}

/// The phone may hang up while the user looks for it, and ask again.
#[test]
fn a_phone_that_asks_again_is_still_the_one_that_waits() {
    let rig = rig();
    let phone = TestPhone::new("Pixel", rig.code());
    let mut stream = phone.code.tls(&[&rustls::version::TLS13]).unwrap();
    std::io::Write::write_all(&mut stream, phone.request(true, "").as_bytes()).unwrap();
    let shown = rig.asking(&phone);
    drop(stream);
    rig.server.allow(&shown);
    assert_eq!(lock(&rig.keep.phones).len(), 1);
    phone.connect(true);
}

#[test]
fn a_phone_that_cannot_be_saved_goes_on_waiting() {
    let rig = rig();
    let phone = TestPhone::new("Pixel", rig.code());
    std::thread::scope(|scope| {
        let link = scope.spawn(|| phone.connect(true));
        let shown = rig.asking(&phone);
        *lock(&rig.keep.broken) = true;
        rig.server.allow(&shown);
        assert!(matches!(
            rig.server.view().code,
            CodeState::Asking { error: Some(error), .. } if error.contains("full")
        ));
        assert!(rig.server.view().phones.is_empty());
        *lock(&rig.keep.broken) = false;
        rig.server.allow(&shown);
        link.join().unwrap();
    });
}

/// Everything that is not a paired phone or the live code gets the same bytes.
#[test]
fn whoever_is_not_let_in_learns_nothing() {
    let rig = rig();
    let (removed, mut open) = rig.pair("removed");
    let used = removed.code.clone();
    let id = rig.server.view().phones[0].id.clone();
    rig.server.remove(&id).unwrap();
    // It is told, at once, and by nothing else than the end of its connection.
    assert_eq!(open.closed(), Some(4002));

    let live = rig.code();
    let stranger = TestPhone::new("stranger", live.clone());
    let wrong = TestPhone {
        code: Code {
            secret: "A".repeat(43),
            ..live.clone()
        },
        ..stranger.clone()
    };
    let plain = stranger.request(true, "");
    let requests = [
        ("unpaired", stranger.request(false, "")),
        ("removed", removed.request(false, "")),
        ("used code", TestPhone::new("late", used).request(true, "")),
        ("wrong code", wrong.request(true, "")),
        ("another path", plain.replace("/link", "/")),
        ("another method", plain.replace("GET", "POST")),
        (
            "an origin",
            stranger.request(true, "Origin: https://example.com\r\n"),
        ),
        ("no upgrade", "GET / HTTP/1.1\r\nHost: x\r\n\r\n".to_owned()),
        (
            "a code twice",
            stranger.request(true, &format!("Link-Code: {}\r\n", live.secret)),
        ),
    ];
    let mut answers = requests
        .iter()
        .map(|(what, request)| (what, undated(&live.raw(request))));
    let (_, first) = answers.next().unwrap();
    assert_eq!(
        first,
        "HTTP/1.1 404 Not Found\r\nconnection: close\r\ncontent-length: 0\r\n\r\n"
    );
    for (what, answer) in answers {
        assert_eq!(answer, first, "{what}");
    }
    // None of it used the code up.
    drop(rig.let_in(&stranger));
    assert_eq!(rig.server.view().phones.len(), 1);
}

#[test]
fn refusals_stop_being_answered_and_a_paired_phone_still_gets_in() {
    let rig = rig();
    let (phone, link) = rig.pair("Pixel");
    drop(link);
    let stranger = TestPhone::new("stranger", phone.code.clone());
    let answers: Vec<_> = (0..13)
        .map(|_| phone.code.raw(&stranger.request(false, "")).len())
        .collect();
    let answered = answers.iter().filter(|length| **length > 0).count();
    assert!((10..=11).contains(&answered), "{answers:?}");
    assert_eq!(*answers.last().unwrap(), 0);
    phone.connect(false);
}

#[test]
fn a_full_list_and_an_ended_code_are_refused() {
    let rig = rig();
    let code = rig.code();
    rig.server.end_code();
    assert!(TestPhone::new("late", code).dial(true).is_err());
    rig.server.hub.roster.start_code(Duration::ZERO).unwrap();
    assert_eq!(rig.server.view().code, CodeState::Expired);
    assert!(rig.server.code().is_none());

    let mut last = rig.code();
    for number in 0..8 {
        last = rig.code();
        let presented = roster::Presented {
            key: Zeroizing::new([number; 32]),
            code: pairing::secret(&last.secret),
            name: Some(format!("phone {number}")),
        };
        admit(&rig, presented);
    }
    assert!(rig.server.start_code().is_err());
    assert!(TestPhone::new("ninth", last).dial(true).is_err());
    assert_eq!(rig.server.view().phones.len(), 8);
}

#[test]
fn another_certificate_never_gets_the_key() {
    let rig = rig();
    let mut code = rig.code();
    code.pin[0] ^= 1;
    let phone = TestPhone::new("Pixel", code);
    let error = phone.dial(true).err().unwrap();
    assert!(String::from_utf8_lossy(&error).contains("another certificate"));
    assert!(lock(&rig.keep.phones).is_empty());
}

#[test]
fn both_tls_versions_of_a_phone_are_spoken_and_plain_http_is_not_answered() {
    let rig = rig();
    let code = rig.code();
    for version in [&rustls::version::TLS12, &rustls::version::TLS13] {
        let tls = code.tls(&[version]).unwrap();
        assert_eq!(tls.conn.protocol_version(), Some(version.version));
    }
    use std::io::{Read, Write};
    let mut plain = TcpStream::connect(code.address).unwrap();
    plain
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    plain
        .write_all(
            TestPhone::new("x", code.clone())
                .request(true, "")
                .as_bytes(),
        )
        .unwrap();
    let mut answer = Vec::new();
    let _ = plain.read_to_end(&mut answer);
    // At most TLS's own alert, seven bytes that say nothing.
    assert!(
        answer.is_empty() || (answer[0] == 21 && answer.len() == 7),
        "{answer:?}"
    );
}

#[test]
fn what_is_not_the_protocol_ends_the_connection() {
    use tokio_tungstenite::tungstenite::Message;
    let times = Times {
        hello: Duration::from_millis(300),
        ..Times::default()
    };
    let rig = rig_with(FakeMarket::new(minutes(5)), times, None);
    let (phone, _) = rig.pair("Pixel");
    let dial = || phone.dial(false).unwrap_or_else(|_| panic!("refused"));
    // Nothing said in time.
    assert_eq!(dial().closed(), Some(4004));
    for (first, code) in [
        (r#"{"type":"ping","id":1}"#, 4004),
        (r#"{"type":"hello","v":[2,3],"app":"9"}"#, 4005),
        ("hello", 4004),
    ] {
        let mut link = dial();
        link.say(first);
        assert_eq!(link.closed(), Some(code), "{first}");
    }
    let mut link = phone.connect(false);
    link.socket.send(Message::binary(vec![1, 2, 3])).unwrap();
    assert_eq!(link.closed(), Some(4004));
    let mut link = phone.connect(false);
    link.say(&format!(
        r#"{{"type":"ping","id":1,"x":"{}"}}"#,
        "x".repeat(5_000)
    ));
    assert_eq!(link.closed(), Some(4004));
    let mut link = phone.connect(false);
    for id in 1..60 {
        if link
            .socket
            .send(Message::text(format!(r#"{{"type":"ping","id":{id}}}"#)))
            .is_err()
        {
            break;
        }
    }
    assert_eq!(link.closed(), Some(4004));

    // A bad message is answered and the connection goes on.
    let mut link = phone.connect(false);
    link.say(r#"{"type":"history","id":5,"sub":9,"before":1}"#);
    assert_eq!(
        link.next(),
        ToPhone::error(5, wire::pc::Code::BadRequest, None)
    );
    link.say(r#"{"type":"place_order","id":6}"#);
    assert_eq!(
        link.next(),
        ToPhone::error(6, wire::pc::Code::UnknownType, None)
    );
    link.say(r#"{"type":"ping","id":7}"#);
    assert_eq!(link.next(), ToPhone::Pong { id: 7, now: NOW });
}

#[test]
fn a_chart_is_followed_and_after_a_drop_nothing_is_lost_or_doubled() {
    let rig = rig();
    let (phone, mut link) = rig.pair("Pixel");
    link.subscribe(1, COIN);
    link.until("the candles", |link, _| link.copy.have.is_some());
    // First how it is, then what there is.
    assert!(matches!(
        link.seen[2],
        ToPhone::Feed {
            state: FeedState::Loading,
            ..
        }
    ));
    match link
        .seen
        .iter()
        .find(|message| matches!(message, ToPhone::Snapshot { .. }))
    {
        Some(ToPhone::Snapshot {
            symbol,
            interval,
            session,
            zone,
            older: true,
            candles,
            ..
        }) => {
            assert_eq!(
                (
                    symbol.as_str(),
                    interval.as_str(),
                    session.as_str(),
                    zone.as_str()
                ),
                (COIN, "1m", "regular", "UTC")
            );
            assert_eq!(candles.len(), 500);
        }
        other => panic!("{other:?}"),
    }
    rig.market.price(777.0);
    link.until("the live price", |link, _| {
        link.copy.closes().last().unwrap().1 == 777.0
    });
    assert!(link.seen.iter().any(|message| matches!(
        message,
        ToPhone::Feed {
            state: FeedState::Live,
            last: Some(NOW),
            ..
        }
    )));
    rig.market.set(|market| market.heard.feed.price = None);

    let mut copy = std::mem::take(&mut link.copy);
    drop(link);
    for round in 0..4 {
        // Trades go on while the phone is away.
        for index in 0..3 {
            rig.trade(1_000.0 + f64::from(round * 10 + index), index > 0);
        }
        let mut link = phone.connect(false);
        link.copy = copy;
        link.subscribe(1, COIN);
        let newest = rig.truth().last().copied().unwrap();
        link.until("the newest candle", |link, _| {
            link.copy.closes().last() == Some(&newest)
        });
        // It caught up on what it had: no second full set.
        assert!(
            !link
                .seen
                .iter()
                .any(|message| matches!(message, ToPhone::Snapshot { .. }))
        );
        copy = std::mem::take(&mut link.copy);
    }
    let truth = rig.truth();
    let held = copy.closes();
    assert_eq!(held, truth[truth.len() - held.len()..]);
}

#[test]
fn older_candles_come_in_pages_to_the_beginning() {
    let market = FakeMarket::new(minutes(2_300));
    let rig = rig_with(market, Times::default(), None);
    let (_, mut link) = rig.pair("Pixel");
    link.subscribe(1, COIN);
    link.until("the candles", |link, _| link.copy.have.is_some());
    let mut held = link.copy.closes();
    for (id, expected) in [(1, 1_000), (2, 800), (3, 0)] {
        let before = held[0].0;
        link.say(&format!(
            r#"{{"type":"history","id":{id},"sub":1,"before":{before}}}"#
        ));
        let mut page = None;
        link.until("a page", |_, message| {
            if let ToPhone::Page { candles, end, .. } = message {
                page = Some((candles.clone(), *end));
            }
            page.is_some()
        });
        let (candles, end) = page.unwrap();
        assert_eq!((candles.len(), end), (expected, expected == 0));
        let mut whole: Vec<_> = candles.iter().map(|candle| (candle.0, candle.4)).collect();
        whole.append(&mut held);
        held = whole;
    }
    assert_eq!(held, rig.truth());
}

#[test]
fn gateway_and_a_competing_session_are_said_apart_from_the_connection() {
    let rig = rig();
    let (_, mut link) = rig.pair("Pixel");
    rig.market.price(700.0);
    link.subscribe(1, COIN);
    let mut expect = |state: FeedState| {
        link.until(
            "the state",
            |_, message| matches!(message, ToPhone::Feed { state: said, .. } if *said == state),
        );
    };
    expect(FeedState::Live);
    rig.market.set(|market| {
        market.heard.feed.price = None;
        market.heard.feed.taken = true;
    });
    expect(FeedState::Taken);
    rig.market.price(701.0);
    expect(FeedState::Live);
    rig.market.set(|market| market.heard.feed.delayed = true);
    expect(FeedState::Delayed);
    rig.market.set(|market| {
        market.state = Some(GatewayStatus::Closed);
        market.fails = Some(local_charts_market::error::ErrorKind::NotListening);
    });
    expect(FeedState::Gateway);
    assert!(link.seen.iter().any(|message| matches!(
        message,
        ToPhone::Status {
            gateway: GatewayStatus::Closed,
            since: Some(NOW),
            ..
        }
    )));
    assert!(!link.copy.candles.is_empty(), "the candles stay");
    assert_eq!(rig.server.view().gateway, GatewayStatus::Closed);
}

/// A phone that takes nothing costs no memory: it is not sent more than it has confirmed, and then the
/// newest state once.
#[test]
fn a_phone_that_does_not_read_is_waited_for_and_then_gets_the_newest() {
    let times = Times {
        update: Duration::from_millis(10),
        ..Times::default()
    };
    let rig = rig_with(FakeMarket::new(minutes(600)), times, None);
    let (_, mut link) = rig.pair("Pixel");
    link.subscribe(1, COIN);
    for price in 0..150 {
        rig.market.price(f64::from(2_000 + price));
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(200));
    let last = 2_149.0;
    link.until("the newest price", |link, _| {
        link.copy
            .closes()
            .last()
            .is_some_and(|candle| candle.1 == last)
    });
    let batches = link
        .seen
        .iter()
        .filter(|message| matches!(message, ToPhone::Snapshot { .. } | ToPhone::Update { .. }))
        .count();
    assert!((2..=6).contains(&batches), "{batches} batches");
}

/// A phone that takes nothing at all, not even into its own system's buffers.
#[test]
fn a_connection_that_is_stuck_ends_and_lets_its_charts_go() {
    let times = Times {
        write: Duration::from_millis(200),
        goodbye: Duration::from_millis(50),
        ..Times::default()
    };
    let rig = rig_with(FakeMarket::new(minutes(600)), times, None);
    let phone = TestPhone::new("Pixel", rig.code());
    let id = admit(
        &rig,
        roster::Presented {
            key: pairing::secret(&phone.key).unwrap(),
            code: pairing::secret(&phone.code.secret),
            name: Some("Pixel".to_owned()),
        },
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        use futures_util::SinkExt as _;
        use tokio_tungstenite::WebSocketStream;
        use tokio_tungstenite::tungstenite::{Message, protocol::Role};
        // Room for the welcome and the first words, not for 500 candles.
        let (ours, theirs) = tokio::io::duplex(2_048);
        let hub = Arc::clone(&rig.server.hub);
        let serving = tokio::spawn(connection::serve(hub, ours, id, CancellationToken::new()));
        let mut client = WebSocketStream::from_raw_socket(theirs, Role::Client, None).await;
        for text in [
            r#"{"type":"hello","v":[1],"app":"x"}"#.to_owned(),
            format!(
                r#"{{"type":"subscribe","sub":1,"feed":"IBKR","symbol":"{COIN}","interval":"1m","session":"regular"}}"#
            ),
        ] {
            client.send(Message::text(text)).await.unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), serving)
            .await
            .expect("it ends by itself")
            .unwrap();
    });
    // The desk looks once a second: a chart that is still followed is heard of three times meanwhile.
    std::thread::sleep(Duration::from_millis(1_500));
    let hears = rig.market.hears.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(3_500));
    assert_eq!(rig.market.hears.load(Ordering::SeqCst), hears);
    assert!(!rig.server.view().phones[0].connected);
}

#[test]
fn the_fifth_phone_waits_and_a_phone_has_one_connection() {
    let rig = rig();
    let mut links = Vec::new();
    for number in 0..4 {
        links.push(rig.pair(&format!("phone {number}")));
    }
    let fifth = TestPhone::new("fifth", rig.code());
    let mut link = std::thread::scope(|scope| {
        let dial = scope.spawn(|| fifth.dial(true));
        rig.server.allow(&rig.asking(&fifth));
        dial.join().unwrap().unwrap_or_else(|_| panic!("refused"))
    });
    assert_eq!(link.closed(), Some(4006));
    // The first comes again, as after a change of network it has not noticed.
    let (first, mut older) = links.remove(0);
    let newer = first.connect(false);
    assert_eq!(older.closed(), Some(4003));
    drop(newer);
}

#[test]
fn an_address_that_goes_takes_its_connections_along_and_comes_back() {
    let rig = rig();
    let (phone, mut link) = rig.pair("Pixel");
    lock(&rig.places).clear();
    assert_eq!(link.closed(), Some(4008));
    until("nothing listens", || {
        TcpStream::connect_timeout(&phone.code.address, Duration::from_millis(200)).is_err()
    });
    lock(&rig.places).push(here(HERE));
    until("it listens again", || rig.server.view().is_listening());
    // On the port the phone knows, with the certificate it knows.
    let mut link = phone.connect(false);
    lock(&rig.places).push(here(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2))));
    link.until(
        "the new address",
        |_, message| matches!(message, ToPhone::Routes { routes, .. } if routes.len() == 2),
    );
}

#[test]
fn a_peer_from_another_network_is_closed_before_the_handshake() {
    let rig = rig();
    let code = rig.code();
    lock(&rig.places)[0].from[0].length = 32;
    lock(&rig.places)[0].from[0].address = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));
    until("it is refused", || {
        code.tls(&[&rustls::version::TLS13]).is_err() && rig.server.view().is_listening()
    });
}

#[test]
fn a_taken_port_is_said_and_never_changed_by_itself() {
    let taken = std::net::TcpListener::bind((HERE, 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let rig = rig_with(FakeMarket::new(minutes(5)), Times::default(), Some(port));
    let state = || rig.server.view().addresses[0].state.clone();
    assert_eq!(state(), AddressState::PortInUse);
    assert!(lock(&rig.keep.port).is_none());
    drop(taken);
    until("it listens once the port is free", || {
        state() == AddressState::Listening
    });
    assert_eq!(rig.server.view().port, Some(port));
    rig.server.use_another_port();
    until("another port", || {
        rig.server.view().port.is_some_and(|other| other != port)
            && rig.server.view().is_listening()
    });
    assert_eq!(*lock(&rig.keep.port), rig.server.view().port);
    assert!((20_000..45_000).contains(&rig.server.view().port.unwrap()));
}

/// Windows says "not permitted" of a port that a program holds for itself on every address, or that it keeps
/// back. That is as much a matter of the port as "in use" is: another is picked, and offered.
#[test]
fn a_port_that_windows_does_not_give_is_a_taken_port() {
    use std::io::{Error, ErrorKind};
    #[cfg(windows)]
    assert_eq!(
        listen::unserved(&Error::from_raw_os_error(10_013)),
        AddressState::PortInUse
    );
    for refusal in [ErrorKind::PermissionDenied, ErrorKind::AddrInUse] {
        assert_eq!(
            listen::unserved(&Error::from(refusal)),
            AddressState::PortInUse
        );
        let refused = Mutex::new(Vec::new());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (port, listeners) = runtime
            .block_on(listen::pick_port(
                &[here(HERE)],
                async |at: (IpAddr, u16)| {
                    {
                        let mut refused = lock(&refused);
                        if refused.len() < 3 {
                            refused.push(at.1);
                            return Err(Error::from(refusal));
                        }
                    }
                    tokio::net::TcpListener::bind(at).await
                },
            ))
            .unwrap();
        assert_eq!(listeners.len(), 1, "{refusal:?}: it listens on {port}");
        assert_eq!(lock(&refused).len(), 3);
    }
    // Another port does not bring back an address that is gone.
    assert!(matches!(
        listen::unserved(&Error::from(ErrorKind::AddrNotAvailable)),
        AddressState::Failed(_)
    ));
}

#[test]
fn a_certificate_that_cannot_be_read_keeps_the_link_shut() {
    let server = LinkServer::start(Setup {
        phones: Vec::new(),
        networks: Vec::new(),
        port: None,
        keep: Arc::new(Memory::default()),
        identity: Box::new(|| Err("damaged".to_owned())),
        scan: Arc::new(|_| Ok(vec![here(HERE)])),
        source: FakeMarket::new(minutes(5)),
        redraw: Notify::new(|| {}),
    })
    .unwrap();
    until("it says so", || {
        server.view().state == ServerState::Failed("damaged".to_owned())
    });
    assert!(server.view().addresses.is_empty());
}

/// The app does not wait for a request that is stuck, nor for a phone that does not listen.
#[test]
fn the_exit_tells_the_phones_and_waits_for_nothing_else() {
    let rig = rig();
    let (phone, mut link) = rig.pair("Pixel");
    let (_, _silent) = rig.pair("silent");
    let stuck = rig.market.gate.write().unwrap();
    link.subscribe(1, COIN);
    until("a read is under way", || {
        rig.market.reads.load(Ordering::SeqCst) > 0
    });
    let begun = Instant::now();
    rig.server.stop();
    assert!(
        begun.elapsed() < Duration::from_secs(1),
        "{:?}",
        begun.elapsed()
    );
    assert_eq!(link.closed(), Some(4001));
    assert!(TcpStream::connect_timeout(&phone.code.address, Duration::from_millis(500)).is_err());
    drop(stuck);
}

/// `404` means that this phone has to pair again. An ending link says that to nobody: a phone that comes
/// then, and one that waits to be allowed, find the connection closed and try again.
#[test]
fn a_link_that_ends_refuses_nobody() {
    let rig = rig();
    let (paired, mut link) = rig.pair("Pixel");
    let stranger = TestPhone::new("stranger", rig.code());
    std::thread::scope(|scope| {
        let waits = scope.spawn(|| stranger.dial(true).err());
        rig.asking(&stranger);
        // As it is between the last word to the phones and the end of the listeners.
        rig.server.hub.roster.close_all(Close::Leaving, true);
        assert_eq!(waits.join().unwrap(), Some(Vec::new()));
    });
    assert_eq!(link.closed(), Some(4001));
    assert_eq!(paired.dial(false).err(), Some(Vec::new()));
    assert_eq!(stranger.dial(false).err(), Some(Vec::new()));
}

/// A phone that lets a refused chart go and asks for it again in one breath.
#[test]
fn a_refused_chart_that_is_asked_for_again_is_read_again() {
    let rig = rig();
    let (_, mut link) = rig.pair("Pixel");
    rig.market
        .set(|market| market.fails = Some(local_charts_market::error::ErrorKind::NotInPlan));
    let failed = |message: &ToPhone, wanted: u32| matches!(message, ToPhone::Feed { sub, state: FeedState::Error, .. } if *sub == wanted);
    link.subscribe(1, COIN);
    link.until("the refusal", |_, message| failed(message, 1));
    rig.market.set(|market| market.fails = None);
    link.say(r#"{"type":"unsubscribe","sub":1}"#);
    link.subscribe(2, COIN);
    link.until("the candles", |link, _| link.copy.have.is_some());
    assert!(!link.seen.iter().any(|message| failed(message, 2)));
}

/// Removing a stolen phone works even when the disk does not.
#[test]
fn a_phone_is_shut_out_even_when_its_removal_cannot_be_saved() {
    let rig = rig();
    let (phone, mut link) = rig.pair("stolen");
    let id = rig.server.view().phones[0].id.clone();
    *lock(&rig.keep.broken) = true;
    assert!(rig.server.remove(&id).is_err());
    assert_eq!(link.closed(), Some(4002));
    assert!(phone.dial(false).is_err());
}

/// The page asks for its view once a frame. A phone that is being saved must not hold that up.
#[test]
fn the_page_does_not_wait_for_a_phone_to_be_saved() {
    let rig = rig();
    let (phone, link) = rig.pair("Pixel");
    drop(link);
    let slow = lock(&rig.keep.phones);
    std::thread::scope(|scope| {
        let dial = scope.spawn(|| phone.dial(false).is_ok());
        std::thread::sleep(Duration::from_millis(500));
        let (shown, seen) = mpsc::channel();
        let hub = Arc::clone(&rig.server.hub);
        let view = std::thread::spawn(move || shown.send(hub.roster.phones().len()));
        let answer = seen.recv_timeout(Duration::from_secs(2));
        drop(slow);
        view.join().unwrap().unwrap();
        assert!(dial.join().unwrap());
        assert_eq!(answer, Ok(1));
    });
}

/// A network that Windows says nothing about any more is not served meanwhile.
#[test]
fn a_look_at_the_networks_that_hangs_closes_the_listeners() {
    let stuck = Arc::new(Mutex::new(()));
    let waits = Arc::clone(&stuck);
    let server = LinkServer::start_at(
        Setup {
            phones: Vec::new(),
            networks: Vec::new(),
            port: None,
            keep: Arc::new(Memory::default()),
            identity: Box::new(|| TlsIdentity::generate(&LINK, LINK_SUBJECT)),
            scan: Arc::new(move |_| {
                drop(lock(&waits));
                Ok(vec![here(HERE)])
            }),
            source: FakeMarket::new(minutes(5)),
            redraw: Notify::new(|| {}),
        },
        Pace {
            look: Duration::from_millis(50),
            times: Times::default(),
        },
    )
    .unwrap();
    until("it listens", || server.view().is_listening());
    let address = (HERE, server.view().port.unwrap()).into();
    let open = || TcpStream::connect_timeout(&address, Duration::from_millis(500)).is_ok();
    let hangs = lock(&stuck);
    until("it is closed", || !open());
    let begun = Instant::now();
    server.stop();
    assert!(server.has_ended() || begun.elapsed() < Duration::from_secs(1));
    drop(hangs);
}

#[test]
fn a_search_that_is_replaced_while_it_runs_is_answered() {
    let rig = rig();
    let (_, mut link) = rig.pair("Pixel");
    let running = rig.market.gate.write().unwrap();
    link.say(r#"{"type":"search","id":1,"feed":"IBKR","query":"a"}"#);
    std::thread::sleep(Duration::from_millis(300));
    link.say(r#"{"type":"search","id":2,"feed":"IBKR","query":"ab"}"#);
    link.until("the first is given up", |_, message| {
        *message == ToPhone::error(1, wire::pc::Code::Superseded, None)
    });
    drop(running);
    link.until("the second is answered", |_, message| {
        matches!(message, ToPhone::Results { id: 2, .. })
    });
}

/// What is on its way for a chart says only its number, so the number cannot become another chart's.
#[test]
fn a_number_is_one_charts_for_as_long_as_the_connection() {
    let rig = rig();
    let (_, mut link) = rig.pair("Pixel");
    let refused = |sub| ToPhone::refused(sub, wire::pc::Code::BadRequest);
    link.subscribe(1, COIN);
    link.until("the candles", |link, _| link.copy.have.is_some());
    // The same chart again, to start over.
    link.copy = Default::default();
    link.subscribe(1, COIN);
    link.until("the candles again", |link, _| link.copy.have.is_some());
    link.copy = Default::default();
    link.subscribe(1, "ETH@PAXOS.USD.CRYPTO.2");
    link.until("a refusal", |_, message| *message == refused(1));
    link.subscribe(1, COIN);
    link.until("another", |_, message| *message == refused(1));
    link.subscribe(2, COIN);
    link.until("the candles", |link, _| link.copy.have.is_some());
}

#[test]
fn pongs_nobody_asked_for_end_the_connection() {
    use tokio_tungstenite::tungstenite::Message;
    let rig = rig();
    let (_, mut link) = rig.pair("Pixel");
    for _ in 0..200 {
        if link.socket.send(Message::Pong(Vec::new().into())).is_err() {
            break;
        }
    }
    assert_eq!(link.closed(), Some(4004));
}

/// A list with more rows than one phone may have at once shows them by turns: a place that is given back can be
/// taken in the same moment, and a row that was shown a moment ago costs nothing to show again.
#[test]
fn rows_that_take_turns_stay_within_what_one_phone_may_have() {
    let rig = rig();
    let (_, mut link) = rig.pair("Pixel");
    let row = |number: u32| format!("C{number}@PAXOS.USD.CRYPTO.{number}");
    let shown = |link: &mut Link, subs: std::ops::RangeInclusive<u32>| {
        link.until("every row has its candles", |link, message| {
            if let ToPhone::Feed {
                code: Some(code), ..
            } = message
            {
                panic!("{code:?}");
            }
            subs.clone().all(|sub| {
                link.seen
                    .iter()
                    .any(|seen| matches!(seen, ToPhone::Snapshot { sub: of, .. } if *of == sub))
            })
        });
    };
    for sub in 1..=8 {
        link.subscribe(sub, &row(sub));
    }
    shown(&mut link, 1..=8);
    // Four more rows, four that come back, and four new ones: sixteen new charts, as many as there are.
    for (sub, number) in (9..=12).chain(1..=4).chain(13..=16).enumerate() {
        let sub = sub as u32 + 9;
        link.say(&format!(r#"{{"type":"unsubscribe","sub":{}}}"#, sub - 8));
        link.subscribe(sub, &row(number));
        shown(&mut link, sub..=sub);
    }
}

/// Each chart that is new costs a request of the desktop's allowance.
#[test]
fn new_charts_are_rationed_and_a_new_connection_changes_nothing() {
    let rig = rig();
    let (phone, mut link) = rig.pair("Pixel");
    let mut sub = 0;
    let mut open = |link: &mut Link| {
        sub += 1;
        link.subscribe(sub, &format!("C{sub}@PAXOS.USD.CRYPTO.{sub}"));
        std::thread::sleep(Duration::from_millis(250));
        link.say(&format!(r#"{{"type":"unsubscribe","sub":{sub}}}"#));
    };
    for _ in 0..12 {
        open(&mut link);
    }
    drop(link);
    let mut link = phone.connect(false);
    for _ in 0..12 {
        open(&mut link);
    }
    let reads = rig.market.reads.load(Ordering::SeqCst);
    assert!((16..=19).contains(&reads), "{reads} reads");
    // It is said, with when it goes on, and goes on by itself.
    link.subscribe(100, COIN);
    link.until("it is said", |_, message| {
        matches!(
            message,
            ToPhone::Feed {
                sub: 100,
                code: Some(wire::pc::Code::RateLimited),
                retry_ms: Some(5_000),
                ..
            }
        )
    });
    link.say(r#"{"type":"history","id":9,"sub":100,"before":1}"#);
    link.until("no page either", |_, message| {
        matches!(
            message,
            ToPhone::Error {
                id: Some(9),
                code: wire::pc::Code::RateLimited,
                retry_ms: Some(_),
                ..
            }
        )
    });
    link.copy = Default::default();
    link.until("the candles", |link, _| link.copy.have.is_some());
}

/// One device with a handful of addresses opens connections and says nothing.
#[test]
fn a_silent_crowd_does_not_keep_a_paired_phone_out() {
    let rig = rig();
    let (phone, link) = rig.pair("Pixel");
    drop(link);
    let from = |last: u8| std::net::SocketAddr::from(([127, 0, 0, last], 0));
    let crowd: Vec<_> = (0..24u8)
        .map(|index| {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket.bind(from(10 + index / 4)).unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let stream = runtime
                .block_on(socket.connect(phone.code.address))
                .unwrap();
            (runtime, stream)
        })
        .collect();
    drop(phone.connect(false));
    drop(crowd);
}
