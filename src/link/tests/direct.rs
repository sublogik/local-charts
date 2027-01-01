//! A TLS WebSocket over two in-memory pipes. No listener or network here.

use super::*;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::json;
use std::io::{self, Write};
use tokio::io::DuplexStream;
use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::{Message, protocol::Role};

#[derive(Default)]
struct Echo {
    calls: Mutex<Vec<String>>,
    paired: Mutex<Vec<String>>,
}

impl Workspace for Echo {
    fn exchange(&self, phone: &str, request: &[u8], reply: &mut dyn Write) -> io::Result<()> {
        lock(&self.calls).push(phone.to_owned());
        reply.write_all(request)?;
        if request.starts_with(b"fail") {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }

    fn retain_phones(&self, paired: &[String]) -> io::Result<()> {
        *lock(&self.paired) = paired.to_owned();
        Ok(())
    }
}

fn server() -> LinkServer {
    let keep = Arc::new(Memory::default());
    let phones = vec![Phone {
        id: "paired".into(),
        name: "fixture".into(),
        key: "unused".into(),
        added_ms: NOW,
        last_connected_ms: None,
    }];
    let hub = Hub {
        roster: Arc::new(Roster::new(phones, keep.clone())),
        desk: Desk::start(FakeMarket::new(minutes(5))).unwrap(),
        gates: door::Gates::default(),
        allowances: connection::Allowances::default(),
        keep,
        routes: watch::Sender::new((0, vec![])),
        shown: Mutex::new(LinkView::default()),
        fingerprint: OnceLock::new(),
        workspace: OnceLock::new(),
        redraw: Notify::new(|| {}),
        times: Times::default(),
    };
    LinkServer {
        hub: Arc::new(hub),
        wanted: watch::Sender::new(Wanted {
            networks: vec![],
            port: None,
            another_port: 0,
        }),
        stop: CancellationToken::new(),
        look: Arc::new(tokio::sync::Notify::new()),
        ended: mpsc::channel().1,
    }
}

type Socket = WebSocketStream<TlsStream<DuplexStream>>;

async fn open(server: &LinkServer, id: &str) -> Socket {
    let identity = TlsIdentity::generate(&LINK, LINK_SUBJECT).unwrap();
    let accept = TlsAcceptor::from(identity.server_config().unwrap());
    let provider = rustls::crypto::ring::default_provider();
    let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(provider.clone()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(phone::Pin(identity.digest(), provider)))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let (server_side, client_side) = tokio::io::duplex(16384);
    let hub = server.hub.clone();
    let id = id.to_owned();
    tokio::spawn(async move {
        let stream = accept.accept(server_side).await.unwrap();
        connection::serve(hub, stream, id, CancellationToken::new()).await;
    });
    let name = rustls::pki_types::ServerName::try_from("link.invalid").unwrap();
    let stream = TlsConnector::from(Arc::new(config))
        .connect(name, client_side)
        .await
        .unwrap();
    WebSocketStream::from_raw_socket(stream, Role::Client, None).await
}

async fn read(socket: &mut Socket) -> Message {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        match &message {
            Message::Text(text) if text.contains(r#""type":"status""#) => {}
            Message::Ping(_) => socket.flush().await.unwrap(),
            _ => return message,
        }
    }
}

async fn hello(socket: &mut Socket, versions: &[u32]) {
    socket
        .send(Message::text(
            json!({"type":"hello","v":versions,"app":"test"}).to_string(),
        ))
        .await
        .unwrap();
}

async fn welcome(socket: &mut Socket, version: u32) {
    let message = read(socket).await;
    let text = message.to_text().unwrap();
    assert!(
        matches!(serde_json::from_str::<ToPhone>(text).unwrap(),ToPhone::Welcome{v,..} if v==version)
    );
}

async fn closed(socket: &mut Socket, expected: Close) {
    let message = read(socket).await;
    assert!(
        matches!(&message,Message::Close(Some(frame)) if u16::from(frame.code)==expected as u16),
        "{message:?}"
    );
}

fn piece(offset: u32, last: bool, data: &[u8]) -> Message {
    let mut bytes = offset.to_be_bytes().to_vec();
    bytes.push(u8::from(last));
    bytes.extend_from_slice(data);
    Message::binary(bytes)
}

const N: usize = wire::MAX_MESSAGE - 5;

#[tokio::test(flavor = "current_thread")]
async fn the_paired_socket_keeps_its_chart_protocol_and_streams_complete_answers_only() {
    let server = server();
    let echo = Arc::new(Echo::default());
    let mut socket = open(&server, "paired").await;
    hello(&mut socket, &[2]).await;
    closed(&mut socket, Close::Version).await;
    let mut compatible = open(&server, "paired").await;
    hello(&mut compatible, &[2, 1]).await;
    welcome(&mut compatible, 1).await;
    compatible.send(piece(0, true, b"no")).await.unwrap();
    closed(&mut compatible, Close::Foreign).await;
    server.install_workspace(echo.clone()).unwrap();
    assert_eq!(*lock(&echo.paired), ["paired"]);
    let mut unknown = open(&server, "unknown").await;
    closed(&mut unknown, Close::Removed).await;
    let mut old = open(&server, "paired").await;
    hello(&mut old, &[1, 2]).await;
    welcome(&mut old, 1).await;
    old.send(piece(0, true, b"no")).await.unwrap();
    closed(&mut old, Close::Foreign).await;
    let mut socket = open(&server, "paired").await;
    hello(&mut socket, &[2, 1]).await;
    welcome(&mut socket, 2).await;
    let first = piece(0, false, &[5; N]);
    socket.send(first.clone()).await.unwrap();
    socket
        .send(Message::text(r#"{"type":"ping","id":7}"#))
        .await
        .unwrap();
    let reply = read(&mut socket).await;
    assert!(matches!(
        serde_json::from_str::<ToPhone>(reply.to_text().unwrap()).unwrap(),
        ToPhone::Pong { id: 7, .. }
    ));
    assert!(lock(&echo.calls).is_empty());
    let last = piece(N as u32, true, b"end");
    socket.send(last.clone()).await.unwrap();
    assert_eq!(read(&mut socket).await, first);
    assert_eq!(read(&mut socket).await, last);
    // Filling a whole piece still needs the final flag.
    let full = piece(0, true, &[6; N]);
    socket.send(full.clone()).await.unwrap();
    assert_eq!(read(&mut socket).await, full);
    assert_eq!(*lock(&echo.calls), ["paired", "paired"]);
    server.remove("paired").unwrap();
    closed(&mut socket, Close::Removed).await;
    assert!(lock(&echo.paired).is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_disconnect_bad_offset_or_short_piece_never_executes_a_prefix() {
    let server = server();
    let echo = Arc::new(Echo::default());
    server.install_workspace(echo.clone()).unwrap();
    for bad in [
        None,
        Some(piece(0, true, b"again")),
        Some(piece(N as u32 + 1, true, b"gap")),
        Some(piece(N as u32, false, b"short")),
        Some(piece(N as u32, true, b"")),
        Some(Message::binary(vec![0; 4])),
    ] {
        let mut socket = open(&server, "paired").await;
        hello(&mut socket, &[2]).await;
        welcome(&mut socket, 2).await;
        socket.send(piece(0, false, &[5; N])).await.unwrap();
        if let Some(bad) = bad {
            socket.send(bad).await.unwrap();
            closed(&mut socket, Close::Foreign).await;
        }
    }
    let mut socket = open(&server, "paired").await;
    hello(&mut socket, &[2]).await;
    welcome(&mut socket, 2).await;
    assert!(lock(&echo.calls).is_empty());
    let mut data = [0; N];
    data[..4].copy_from_slice(b"fail");
    let first = piece(0, false, &data);
    socket.send(first.clone()).await.unwrap();
    socket.send(piece(N as u32, true, b"end")).await.unwrap();
    assert_eq!(read(&mut socket).await, first);
    closed(&mut socket, Close::Leaving).await;
    assert_eq!(*lock(&echo.calls), ["paired"]);
}

#[tokio::test(flavor = "current_thread")]
async fn a_request_has_a_byte_limit_and_cannot_overtake_an_unread_reply() {
    const LIMIT: usize = 2 * 1024 * 1024;
    let echo = Arc::new(Echo::default());
    let now = tokio::time::Instant::now();
    let mut channel = workspace::Channel::new(echo.clone(), "paired".into());
    let frame = |offset: usize, flag: u8, size: usize| {
        let mut bytes = (offset as u32).to_be_bytes().to_vec();
        bytes.push(flag);
        bytes.resize(5 + size, 5);
        bytes
    };
    for bad in [
        frame(0, 2, 1),
        frame(0, 0, N - 1),
        frame(0, 1, 0),
        frame(0, 1, N + 1),
    ] {
        assert_eq!(channel.receive(&bad, now), Err(Close::Foreign));
    }
    let mut at = 0;
    while at + N < LIMIT {
        channel.receive(&frame(at, 0, N), now).unwrap();
        at += N;
    }
    assert_eq!(
        channel.receive(&frame(at, 1, LIMIT - at + 1), now),
        Err(Close::Foreign)
    );
    assert!(lock(&echo.calls).is_empty());
    channel.receive(&frame(at, 1, LIMIT - at), now).unwrap();
    assert_eq!(channel.receive(&frame(0, 1, 1), now), Err(Close::Foreign));
    let mut channel = Some(channel);
    let mut at = 0;
    loop {
        let bytes = workspace::next(&mut channel).await.unwrap();
        let last = at + N >= LIMIT;
        let expected = frame(at, u8::from(last), (LIMIT - at).min(N));
        assert_eq!(bytes.as_ref(), expected.as_slice());
        if last {
            break;
        }
        at += N;
    }
    assert_eq!(*lock(&echo.calls), ["paired"]);
    channel
        .as_mut()
        .unwrap()
        .receive(&frame(0, 1, 1), now)
        .unwrap();
    assert_eq!(
        workspace::next(&mut channel).await.unwrap().as_ref(),
        frame(0, 1, 1)
    );
    assert_eq!(*lock(&echo.calls), ["paired", "paired"]);
}

#[tokio::test(flavor = "current_thread")]
async fn failed_enrollment_stays_off_and_removal_is_retried_when_saving() {
    #[derive(Default)]
    struct Flaky {
        broken: Mutex<bool>,
        echo: Echo,
    }
    impl Workspace for Flaky {
        fn exchange(&self, phone: &str, request: &[u8], reply: &mut dyn Write) -> io::Result<()> {
            self.echo.exchange(phone, request, reply)
        }
        fn retain_phones(&self, paired: &[String]) -> io::Result<()> {
            if *lock(&self.broken) {
                Err(io::ErrorKind::WriteZero.into())
            } else {
                self.echo.retain_phones(paired)
            }
        }
    }
    let server = server();
    let service = Arc::new(Flaky::default());
    *lock(&service.broken) = true;
    assert!(server.install_workspace(service.clone()).is_err());
    let mut socket = open(&server, "paired").await;
    hello(&mut socket, &[2]).await;
    closed(&mut socket, Close::Version).await;
    *lock(&service.broken) = false;
    server.install_workspace(service.clone()).unwrap();
    assert!(server.install_workspace(Arc::new(Echo::default())).is_err());
    let mut socket = open(&server, "paired").await;
    hello(&mut socket, &[2]).await;
    welcome(&mut socket, 2).await;
    *lock(&service.broken) = true;
    assert!(server.remove("paired").is_err());
    assert_eq!(*lock(&service.echo.paired), ["paired"]);
    closed(&mut socket, Close::Removed).await;
    *lock(&service.broken) = false;
    server.save().unwrap();
    assert!(lock(&service.echo.paired).is_empty());
    closed(&mut open(&server, "paired").await, Close::Removed).await;
}

/// A pinned mobile connection for checking the host's workspace adapter with
/// real requests. All bytes still travel through in-memory streams.
pub(crate) struct TestConnection {
    server: LinkServer,
    socket: Socket,
}

impl TestConnection {
    pub(crate) async fn start(service: Arc<dyn Workspace>) -> Self {
        let server = server();
        server.install_workspace(service).unwrap();
        let mut socket = open(&server, "paired").await;
        hello(&mut socket, &[2]).await;
        welcome(&mut socket, 2).await;
        Self { server, socket }
    }

    pub(crate) async fn request(&mut self, message: serde_json::Value) -> serde_json::Value {
        let body = serde_json::to_vec(&message).unwrap();
        for (i, chunk) in body.chunks(N).enumerate() {
            let offset = i * N;
            let last = offset + chunk.len() == body.len();
            self.socket
                .send(piece(offset as u32, last, chunk))
                .await
                .unwrap();
        }
        let mut reply = vec![];
        loop {
            let Message::Binary(bytes) = read(&mut self.socket).await else {
                panic!("expected the rest of the workspace reply")
            };
            let offset = u32::from_be_bytes(bytes[..4].try_into().unwrap());
            assert_eq!(offset as usize, reply.len());
            reply.extend_from_slice(&bytes[5..]);
            if bytes[4] == 1 {
                return serde_json::from_slice(&reply).unwrap();
            }
            assert_eq!(bytes[4], 0);
            assert_eq!(bytes.len(), wire::MAX_MESSAGE);
        }
    }

    pub(crate) async fn remove(mut self) {
        self.server.remove("paired").unwrap();
        closed(&mut self.socket, Close::Removed).await;
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_late_last_piece_cannot_commit_and_a_reconnect_keeps_the_request_limit() {
    let echo = Arc::new(Echo::default());
    let mut channel = workspace::Channel::new(echo.clone(), "paired".into());
    let now = tokio::time::Instant::now();
    let first = piece(0, false, &[5; N]).into_data();
    let second = piece(N as u32, false, &[6; N]).into_data();
    let end = piece((2 * N) as u32, true, b"end").into_data();
    channel.receive(&first, now).unwrap();
    channel
        .receive(&second, now + Duration::from_secs(29))
        .unwrap();
    assert_eq!(
        channel.receive(&end, now + Duration::from_secs(30)),
        Err(Close::Slow)
    );
    let server = server();
    server.install_workspace(echo.clone()).unwrap();
    server
        .hub
        .allowances
        .exhaust_workspace("paired", Instant::now() + Duration::from_secs(60));
    let mut socket = open(&server, "paired").await;
    hello(&mut socket, &[2]).await;
    welcome(&mut socket, 2).await;
    socket.send(piece(0, true, b"another")).await.unwrap();
    closed(&mut socket, Close::Foreign).await;
    assert!(lock(&echo.calls).is_empty());
}
