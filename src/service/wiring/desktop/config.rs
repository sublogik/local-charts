//! Where IBKR Desktop's API server listens and how it proves who it is: the port and the one
//! certificate it presents (`ibkr.desktop`, this computer only). Neither is a secret. The access
//! token is, and is kept with the other providers' keys.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use local_charts_market::ports::gateway::DesktopFault;
use local_charts_market_core::lock::lock;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use tokio_rustls::rustls::pki_types::CertificateDer;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use ureq::tls::Certificate;

/// The `setting` key. Local only: it names a program on this computer.
pub const KEY: &str = "ibkr.desktop";

/// The port IBKR Desktop offers.
pub const DEFAULT_PORT: u16 = 8811;

/// The most a certificate file may hold: IBKR Desktop's has about one kilobyte.
const LARGEST_FILE: u64 = 16 * 1024;

/// Characters of IBKR Desktop's token: 32 bytes in base64url without padding.
const TOKEN_LENGTH: usize = 43;

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// `None` for the usual one.
    pub port: Option<u16>,
    /// The program's certificate as PEM; empty until one is chosen.
    pub certificate: String,
}

impl Settings {
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(DEFAULT_PORT)
    }

    fn der(&self) -> Option<CertificateDer<'static>> {
        one_certificate(self.certificate.as_bytes())
    }

    /// The beginning of the certificate's SHA-256, for the person to compare.
    pub fn fingerprint(&self) -> Option<String> {
        let digest = Sha256::digest(self.der()?);
        Some(
            digest[..8]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }
}

/// Why a file is not taken as the certificate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CertificateProblem {
    Unreadable,
    /// It holds none, several, or is too large to be one.
    NotOne,
}

fn one_certificate(pem: &[u8]) -> Option<CertificateDer<'static>> {
    let mut found = CertificateDer::pem_slice_iter(pem);
    let first = found.next()?.ok()?;
    found.next().is_none().then_some(first)
}

/// The one certificate in the file at `path`, as PEM and without anything else the file holds.
/// Reads the disk: call it on a worker.
pub fn read_certificate(path: &str) -> Result<String, CertificateProblem> {
    use std::io::Read;
    // Windows' "Copy as path" puts quotes around it.
    let path = path.trim().trim_matches('"');
    let mut held = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(LARGEST_FILE + 1).read_to_end(&mut held))
        .map_err(|_| CertificateProblem::Unreadable)?;
    if held.len() as u64 > LARGEST_FILE {
        return Err(CertificateProblem::NotOne);
    }
    let der = one_certificate(&held).ok_or(CertificateProblem::NotOne)?;
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for line in STANDARD.encode(der).as_bytes().chunks(64) {
        pem.extend(line.iter().map(|byte| char::from(*byte)));
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    Ok(pem)
}

/// IBKR Desktop's access token. It shows itself to nobody.
#[derive(Clone)]
pub(super) struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("…")
    }
}

/// Whether `text` has the shape of IBKR Desktop's tokens.
pub fn looks_like_token(text: &str) -> bool {
    let text = text.trim();
    text.len() == TOKEN_LENGTH
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

impl Token {
    pub(super) fn new(text: &str) -> Option<Self> {
        looks_like_token(text).then(|| Self(text.trim().to_owned()))
    }

    pub(super) fn header(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

/// All it takes to ask the program.
#[derive(Clone, Debug)]
pub(super) struct Access {
    pub(super) port: u16,
    /// Or what of it is missing in Settings, which matters only once the program is found running.
    pub(super) proof: Result<Proof, DesktopFault>,
}

/// How the program and this app know each other.
#[derive(Clone, Debug)]
pub(super) struct Proof {
    pub(super) certificate: Certificate<'static>,
    pub(super) token: Token,
}

impl Access {
    pub(super) fn new(settings: &Settings, token: Option<String>) -> Self {
        let proof = || {
            let token = token.as_deref().and_then(Token::new);
            let token = token.ok_or(DesktopFault::Token)?;
            let der = settings.der().ok_or(DesktopFault::NoCertificate)?;
            Ok(Proof {
                certificate: Certificate::from_der(&der).to_owned(),
                token,
            })
        };
        Self {
            port: settings.port(),
            proof: proof(),
        }
    }
}

/// The settings as the app last read or saved them.
static IN_FORCE: Mutex<Option<Settings>> = Mutex::new(None);

pub fn current() -> Settings {
    lock(&IN_FORCE).clone().unwrap_or_default()
}

/// Makes `settings` the ones in force; returns whether they changed.
pub fn set(settings: Settings) -> bool {
    let mut held = lock(&IN_FORCE);
    let changed = held.as_ref().unwrap_or(&Settings::default()) != &settings;
    *held = Some(settings);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::wiring::desktop::fake::Identity;

    #[test]
    fn a_file_is_taken_only_when_it_holds_exactly_one_certificate_and_nothing_else_is_kept() {
        let name = format!("local-charts-desktop-certificate-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let read = |text: &str| {
            std::fs::write(&path, text).unwrap();
            read_certificate(&format!("\"{}\"", path.display()))
        };
        let (one, two) = (Identity::new(), Identity::new());
        let kept = read(&format!("{}{}", one.key_pem(), one.pem())).unwrap();
        assert!(!kept.contains("PRIVATE"));
        let settings = Settings {
            port: None,
            certificate: kept,
        };
        assert_eq!(settings.fingerprint().unwrap().len(), 16);
        assert_eq!(settings.der(), one_certificate(one.pem().as_bytes()));
        for bad in [
            String::new(),
            "no certificate".to_owned(),
            format!("{}{}", one.pem(), two.pem()),
            format!("{}{}", one.pem(), " ".repeat(17_000)),
        ] {
            assert_eq!(read(&bad), Err(CertificateProblem::NotOne));
        }
        assert_eq!(
            read_certificate("does/not/exist.cer"),
            Err(CertificateProblem::Unreadable)
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_token_has_the_programs_shape_and_shows_itself_nowhere() {
        let text = "aB3-_".repeat(9)[..43].to_owned();
        assert!(looks_like_token(&format!(" {text}\n")));
        for bad in [
            "",
            "short",
            &text[1..],
            &format!("{text}x"),
            &text.replace('-', "+"),
        ] {
            assert!(!looks_like_token(bad), "{bad}");
        }
        let settings = Settings {
            port: None,
            certificate: Identity::new().pem().to_owned(),
        };
        let access = Access::new(&settings, Some(text.clone()));
        assert!(access.proof.is_ok() && !format!("{access:?}").contains(&text));
        let missing = |settings, token| Access::new(settings, token).proof.unwrap_err();
        assert_eq!(missing(&settings, None), DesktopFault::Token);
        assert_eq!(
            missing(&Settings::default(), Some(text)),
            DesktopFault::NoCertificate
        );
    }
}
