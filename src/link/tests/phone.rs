//! A phone for the tests: it pins the certificate, sends the one request and speaks the protocol, over
//! a real socket on this computer.

use crate::link::desk::series::tests::PhoneCopy;
use crate::link::wire::pc::ToPhone;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, ClientConfig, ClientConnection, StreamOwned};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Error, Message, WebSocket};

/// Accepts one certificate and no other, whatever it names.
#[derive(Debug)]
pub(super) struct Pin(pub [u8; 32], pub rustls::crypto::CryptoProvider);

impl rustls::client::danger::ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        (Sha256::digest(leaf).as_slice() == self.0)
            .then(rustls::client::danger::ServerCertVerified::assertion)
            .ok_or_else(|| rustls::Error::General("another certificate".to_owned()))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            signature,
            &self.1.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signature,
            &self.1.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.1.signature_verification_algorithms.supported_schemes()
    }
}

pub(super) type Tls = StreamOwned<ClientConnection, TcpStream>;

/// What a pairing code says.
#[derive(Clone)]
pub(super) struct Code {
    pub secret: String,
    pub pin: [u8; 32],
    pub address: SocketAddr,
}

impl Code {
    pub(super) fn read(text: &str) -> Self {
        let parts: Vec<&str> = text.splitn(5, '.').collect();
        assert_eq!(parts[0], "LCP1");
        let pin = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
        let first: IpAddr = parts[4].split(',').next().unwrap().parse().unwrap();
        Self {
            secret: parts[1].to_owned(),
            pin: pin.try_into().unwrap(),
            address: (first, parts[3].parse().unwrap()).into(),
        }
    }

    pub(super) fn tls(
        &self,
        versions: &[&'static rustls::SupportedProtocolVersion],
    ) -> std::io::Result<Tls> {
        let provider = rustls::crypto::ring::default_provider();
        let mut config = ClientConfig::builder_with_provider(Arc::new(provider.clone()))
            .with_protocol_versions(versions)
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pin(self.pin, provider)))
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let name = ServerName::try_from("link.invalid").unwrap();
        let mut connection = ClientConnection::new(Arc::new(config), name).unwrap();
        let mut socket = TcpStream::connect(self.address)?;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        connection.complete_io(&mut socket)?;
        Ok(StreamOwned::new(connection, socket))
    }

    /// Sends `request` as it is and reads until the other side closes.
    pub(super) fn raw(&self, request: &str) -> Vec<u8> {
        let mut stream = self.tls(&[&rustls::version::TLS13]).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = Vec::new();
        // A connection cut without TLS's own goodbye is an error after what was read.
        let _ = stream.read_to_end(&mut answer);
        answer
    }
}

/// A phone with the key it made.
#[derive(Clone)]
pub(super) struct Phone {
    pub key: String,
    pub name: String,
    pub code: Code,
}

impl Phone {
    pub(super) fn new(name: &str, code: Code) -> Self {
        let mut key = [0; 32];
        getrandom::fill(&mut key).unwrap();
        Self {
            key: URL_SAFE_NO_PAD.encode(key),
            name: name.to_owned(),
            code,
        }
    }

    /// The number it shows for the user to compare, worked out from what the protocol says.
    pub(super) fn check(&self) -> String {
        let key = URL_SAFE_NO_PAD.decode(&self.key).unwrap();
        let mut text = b"LCP1".to_vec();
        text.extend(Sha256::digest(key));
        text.extend(self.code.pin);
        let hash = Sha256::digest(text);
        let number = u32::from_be_bytes(hash[..4].try_into().unwrap()) % 1_000_000;
        format!("{:03} {:03}", number / 1_000, number % 1_000)
    }

    /// The headers of its request, `extra` last.
    pub(super) fn request(&self, pairing: bool, extra: &str) -> String {
        let pairing = if pairing {
            format!(
                "Link-Code: {}\r\nLink-Name: {}\r\n",
                self.code.secret,
                URL_SAFE_NO_PAD.encode(&self.name)
            )
        } else {
            String::new()
        };
        format!(
            "GET /link HTTP/1.1\r\nHost: {}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Authorization: Bearer {}\r\n{pairing}{extra}\r\n",
            self.code.address, self.key
        )
    }

    /// Connects; the error is what was answered instead of an upgrade.
    pub(super) fn dial(&self, pairing: bool) -> Result<Link, Vec<u8>> {
        let mut stream = self
            .code
            .tls(&[&rustls::version::TLS13])
            .map_err(|error| error.to_string().into_bytes())?;
        stream
            .write_all(self.request(pairing, "").as_bytes())
            .unwrap();
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte) {
                Ok(1) => head.push(byte[0]),
                _ => return Err(head),
            }
        }
        if !head.starts_with(b"HTTP/1.1 101 ") {
            return Err(head);
        }
        assert!(
            String::from_utf8_lossy(&head).contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
            "the key of RFC 6455 has the answer of RFC 6455"
        );
        let socket = WebSocket::from_raw_socket(
            stream,
            tokio_tungstenite::tungstenite::protocol::Role::Client,
            None,
        );
        Ok(Link {
            socket,
            copy: PhoneCopy::default(),
            seen: Vec::new(),
        })
    }

    /// Connects and says hello.
    pub(super) fn connect(&self, pairing: bool) -> Link {
        let mut link = self
            .dial(pairing)
            .unwrap_or_else(|head| panic!("refused: {}", String::from_utf8_lossy(&head)));
        link.say(r#"{"type":"hello","v":[1],"app":"test"}"#);
        assert!(matches!(link.next(), ToPhone::Welcome { .. }));
        assert!(matches!(link.next(), ToPhone::Status { .. }));
        link
    }
}

/// An open connection of a phone that shows one chart.
pub(super) struct Link {
    pub socket: WebSocket<Tls>,
    /// What it has of that chart.
    pub copy: PhoneCopy,
    /// Every message read so far.
    pub seen: Vec<ToPhone>,
}

impl Link {
    pub(super) fn say(&mut self, text: &str) {
        self.socket.send(Message::text(text)).unwrap();
    }

    pub(super) fn subscribe(&mut self, sub: u32, symbol: &str) {
        let have = self.copy.have.as_ref().map_or(String::new(), |have| {
            format!(r#","have":{{"epoch":"{}","rev":{}}}"#, have.epoch, have.rev)
        });
        self.say(&format!(
            r#"{{"type":"subscribe","sub":{sub},"feed":"IBKR","symbol":"{symbol}","interval":"1m","session":"regular"{have}}}"#
        ));
    }

    /// The next message, or the code the other side closed with (`None` for a lost connection).
    pub(super) fn read(&mut self) -> Result<ToPhone, Option<u16>> {
        loop {
            match self.socket.read() {
                Ok(Message::Text(text)) => {
                    let message: ToPhone = serde_json::from_str(&text).unwrap();
                    assert!(self.copy.apply(&message), "it fits: {text}");
                    self.seen.push(message.clone());
                    return Ok(message);
                }
                Ok(Message::Close(frame)) => {
                    let _ = self.socket.flush();
                    return Err(frame.map(|frame| {
                        assert!(frame.reason.is_empty());
                        CloseCode::into(frame.code)
                    }));
                }
                Ok(_) => {}
                Err(Error::Io(error))
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    panic!("nothing came; seen: {:?}", self.seen.last())
                }
                Err(_) => return Err(None),
            }
        }
    }

    pub(super) fn next(&mut self) -> ToPhone {
        self.read()
            .unwrap_or_else(|code| panic!("closed with {code:?}"))
    }

    /// Reads on until `wanted` is there.
    pub(super) fn until(&mut self, what: &str, mut wanted: impl FnMut(&Self, &ToPhone) -> bool) {
        let begun = Instant::now();
        loop {
            let message = self.next();
            if wanted(self, &message) {
                return;
            }
            assert!(begun.elapsed() < Duration::from_secs(10), "{what}");
        }
    }

    pub(super) fn closed(&mut self) -> Option<u16> {
        loop {
            if let Err(code) = self.read() {
                return code;
            }
        }
    }
}
