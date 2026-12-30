//! The certificate a server of the app that is reachable from other machines presents: the MCP
//! server on a named network interface ([`MCP`]) and the phone link ([`LINK`]).
//!
//! Loopback needs none. Everything else is served over TLS only, with a self-signed certificate made
//! here. Nothing vouches for a self-signed certificate, so the client pins it: MCP's user compares
//! [`TlsIdentity::fingerprint`] the first time, and the phone link's pairing code carries it.
//!
//! What differs between the servers is their [`Place`]: MCP's certificate names the one address it
//! listens on, so a new address is a new certificate. The phone link serves several addresses that
//! come and go, so its certificate names none of them and stays the same.
//!
//! The certificate and its private key live in one PEM file in the app's data directory, written
//! owner-only on Unix and put back to owner-only if a restore or a copy loosened it. On Windows,
//! which has no such mode, the file is encrypted with DPAPI for the signed-in user instead
//! (`tls_protect`). The key is not
//! part of the MCP credential seal. A process that can only replace the file can present another
//! certificate, which a client that pinned the fingerprint refuses. A process that can *read* the key
//! is worse off: it can pose as the server to such a client and take the key it sends, so
//! the file is never left readable by others. A loaded file is trusted for nothing it says about
//! itself: the subject it is kept for must be one the certificate names. The provider is
//! `ring`, chosen explicitly so no process-wide default has to be installed.

pub mod tls_protect;

use crate::i18n::{tr, tr_n};
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, date_time_ymd,
};
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use tokio_rustls::rustls::{self, ServerConfig};

use tls_protect::AtRest;

/// Where one server keeps its identity and what it is made as. Every value is fixed for good: a
/// changed one leaves a saved file unreadable, or gives clients that pinned a fingerprint another.
#[derive(Debug)]
pub struct Place {
    /// The file inside the data directory.
    pub file_name: &'static str,
    /// Held, exclusively, for the whole of reading, making and saving the identity, so two
    /// processes starting together adopt the same certificate instead of each making one.
    pub lock_file_name: &'static str,
    /// The first line of the file up to its subject, ahead of the PEM blocks (a PEM reader skips text
    /// outside them). It records what the certificate was made for, so a change is noticed without
    /// parsing the certificate.
    first_line: &'static str,
    /// Begins every file protected on Windows, so one that is not is told apart from a damaged blob.
    magic: &'static [u8],
    /// Ties the protected file to this use. Not a secret.
    entropy: &'static [u8],
    /// What Windows records about the protected file.
    description: &'static str,
    /// Unused for [`Subject::Any`], which makes one up.
    common_name: &'static str,
    versions: &'static [&'static rustls::SupportedProtocolVersion],
}

/// The MCP server's.
pub static MCP: Place = Place {
    file_name: "mcp-tls.pem",
    lock_file_name: "mcp-tls.lock",
    first_line: "# degenview-mcp-tls address=",
    magic: b"DVTLS-DPAPI1\n",
    entropy: b"degenview.mcp.tls.v1",
    description: "Local Charts MCP TLS identity",
    common_name: "Local Charts MCP",
    versions: &[&rustls::version::TLS13],
};

/// The phone link's. Anyone on the network can read a certificate, so it names no product and shares
/// nothing with another computer's ([`Subject::Any`]). TLS 1.2 is for
/// Android 8 and 9, which have nothing newer.
pub static LINK: Place = Place {
    file_name: "link-tls.pem",
    lock_file_name: "link-tls.lock",
    first_line: "# local-charts-link-tls subject=",
    magic: b"LCLINK-DPAPI1\n",
    entropy: b"localcharts.phonelink.tls.v1",
    description: "Local Charts phone link TLS identity",
    common_name: "",
    versions: &[&rustls::version::TLS13, &rustls::version::TLS12],
};

/// Clients hold the phone link's certificate to its fingerprint and never to a name.
pub const LINK_SUBJECT: Subject = Subject::Any;

/// What a certificate names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Subject {
    /// The one address it is served on.
    Address(IpAddr),
    /// Whatever address it is served on. The certificate names something made up, and so do its dates: what
    /// all of them had in common would tell which app made them.
    Any,
}

impl From<IpAddr> for Subject {
    fn from(address: IpAddr) -> Self {
        Self::Address(address)
    }
}

impl std::fmt::Display for Subject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Address(address) => address.fmt(f),
            Self::Any => f.write_str("any"),
        }
    }
}

impl Subject {
    /// The subject a file of the same kind of server records.
    fn read(self, text: &str) -> Option<Self> {
        match self {
            Self::Address(_) => text.parse().ok().map(Self::Address),
            Self::Any => (text == "any").then_some(self),
        }
    }
}

type Years = [time::OffsetDateTime; 2];

/// A name for a certificate, twice as it is written in one, and the dates it is good for: from some day of
/// the years before 2026 for some decades.
fn made_up() -> Result<(String, String, Years), String> {
    let mut random = [0u8; 20];
    getrandom::fill(&mut random)
        .map_err(|error| tr!("Could not make a certificate: {error}", error = error))?;
    let (letters, dates) = random.split_at(14);
    let length = 8 + usize::from(dates[0] % 7);
    let host: String = letters[..length]
        .iter()
        .map(|byte| char::from(b'a' + byte % 26))
        .collect();
    let day =
        |year: i32, random: &[u8]| date_time_ymd(year, 1 + random[0] % 12, 1 + random[1] % 28);
    let from = 2016 + i32::from(dates[1] % 10);
    let until = from + 30 + i32::from(dates[2] % 40);
    let years = [day(from, &dates[2..]), day(until, &dates[4..])];
    Ok((host.clone(), host, years))
}

/// How long [`load_or_create`] waits for another process that is making the certificate. Making
/// one takes milliseconds, so a longer wait means that process is stuck, and the caller is told.
const LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// A certificate and the key that signs for it.
#[derive(Clone)]
pub struct TlsIdentity {
    place: &'static Place,
    subject: Subject,
    cert_pem: String,
    key_pem: String,
    cert_der: Vec<u8>,
}

impl std::fmt::Debug for TlsIdentity {
    // The key is never printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsIdentity")
            .field("subject", &self.subject)
            .field("fingerprint", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

impl TlsIdentity {
    /// A new self-signed certificate valid for `subject`, which is its only name.
    pub fn generate(place: &'static Place, subject: impl Into<Subject>) -> Result<Self, String> {
        let subject = subject.into();
        let key = KeyPair::generate()
            .map_err(|error| tr!("Could not make a key: {error}", error = error))?;
        let (alternative, common, years) = match subject {
            Subject::Address(address) => {
                let name = place.common_name.to_owned();
                // The start is a fixed date in the past rather than the clock, so a machine with a wrong
                // time still validates it.
                let years = [date_time_ymd(2025, 1, 1), date_time_ymd(2075, 1, 1)];
                (address.to_string(), name, years)
            }
            Subject::Any => made_up()?,
        };
        let mut params = CertificateParams::new(vec![alternative])
            .map_err(|error| tr!("Could not make a certificate: {error}", error = error))?;
        let mut name = DistinguishedName::new();
        name.push(DnType::CommonName, common);
        params.distinguished_name = name;
        params.is_ca = IsCa::ExplicitNoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        // The client pins this certificate, so there is nothing to renew on a schedule.
        [params.not_before, params.not_after] = years;
        let cert = params
            .self_signed(&key)
            .map_err(|error| tr!("Could not sign the certificate: {error}", error = error))?;
        let identity = Self {
            place,
            subject,
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
            cert_der: cert.der().to_vec(),
        };
        names_subject(&identity.cert_der, subject)?;
        Ok(identity)
    }

    /// The one address the certificate is for; `None` where it is for any.
    pub fn address(&self) -> Option<IpAddr> {
        match self.subject {
            Subject::Address(address) => Some(address),
            Subject::Any => None,
        }
    }

    /// What the certificate is for.
    pub fn subject(&self) -> Subject {
        self.subject
    }

    /// SHA-256 of the whole certificate.
    pub fn digest(&self) -> [u8; 32] {
        Sha256::digest(&self.cert_der).into()
    }

    /// SHA-256 of the certificate as `AB:CD:…`, the form `openssl x509 -fingerprint -sha256` and
    /// browsers print.
    pub fn fingerprint(&self) -> String {
        let digest = self.digest();
        let mut text = String::with_capacity(digest.len() * 3);
        for (index, byte) in digest.iter().enumerate() {
            if index > 0 {
                text.push(':');
            }
            text.push_str(&format!("{byte:02X}"));
        }
        text
    }

    /// The certificate as a client's trust store takes it.
    #[cfg(test)]
    pub fn certificate_der(&self) -> CertificateDer<'static> {
        CertificateDer::from(self.cert_der.clone())
    }

    /// The rustls configuration for a listener: the TLS versions of its place, HTTP/1.1, no
    /// client certificates (the bearer token authenticates the client).
    pub fn server_config(&self) -> Result<Arc<ServerConfig>, String> {
        let cert = CertificateDer::from(self.cert_der.clone());
        let key = PrivateKeyDer::from_pem_slice(self.key_pem.as_bytes())
            .map_err(|error| tr!("The TLS key is unreadable: {error}", error = error))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(self.place.versions)
            .map_err(|error| tr!("Could not configure TLS: {error}", error = error))?
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .map_err(|error| {
                tr!(
                    "The TLS certificate does not fit its key: {error}",
                    error = error
                )
            })?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }

    fn to_file_text(&self) -> String {
        format!(
            "{}{}\n{}{}",
            self.place.first_line, self.subject, self.cert_pem, self.key_pem
        )
    }

    /// `like` says which kind of subject the file records; the one it holds may be another address.
    fn from_file_text(place: &'static Place, like: Subject, text: &str) -> Result<Self, String> {
        let first = text.lines().next().unwrap_or_default();
        let subject = first
            .strip_prefix(place.first_line)
            .and_then(|rest| like.read(rest.trim()))
            .ok_or_else(|| tr!("The TLS file has no address line"))?;
        let cert = CertificateDer::from_pem_slice(text.as_bytes())
            .map_err(|error| tr!("The TLS certificate is unreadable: {error}", error = error))?;
        let identity = Self {
            place,
            subject,
            cert_pem: pem_block(text, "CERTIFICATE")
                .ok_or_else(|| tr!("The TLS file has no certificate"))?,
            key_pem: pem_block(text, "PRIVATE KEY")
                .ok_or_else(|| tr!("The TLS file has no key"))?,
            cert_der: cert.to_vec(),
        };
        // Reject a certificate and key that were pulled apart before they are ever served, and a
        // file whose address line says one thing while the certificate names another.
        identity.server_config()?;
        names_subject(&identity.cert_der, subject)?;
        Ok(identity)
    }
}

/// Whether the certificate is one, and names `subject` where that is an address (its subject alternative name), checked as a client checks
/// it. The subject a file records about itself is only a note: this is what it is held to.
fn names_subject(cert_der: &[u8], subject: Subject) -> Result<(), String> {
    let der = CertificateDer::from(cert_der);
    let cert = webpki::EndEntityCert::try_from(&der)
        .map_err(|error| tr!("The TLS certificate is not usable: {error}", error = error))?;
    let Subject::Address(address) = subject else {
        return Ok(());
    };
    let name = ServerName::IpAddress(address.into());
    cert.verify_is_valid_for_subject_name(&name).map_err(|_| {
        tr!(
            "The TLS certificate does not name {address}",
            address = address
        )
    })
}

/// The PEM block labelled `label`, including its BEGIN and END lines and a final newline.
fn pem_block(text: &str, label: &str) -> Option<String> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let from = text.find(&begin)?;
    let to = text[from..].find(&end)? + from + end.len();
    Some(format!("{}\n", &text[from..to]))
}

/// Where the identity is kept inside `dir`.
pub fn path_in(place: &Place, dir: &Path) -> PathBuf {
    dir.join(place.file_name)
}

/// The identity saved in `dir` if it was made for `subject`; otherwise a new one, saved before it
/// is returned. A new address means a new certificate and so a new fingerprint to pin.
///
/// A file that exists but cannot be read is an error, not a reason to replace it: the user would
/// otherwise see their pinned fingerprint change for no stated reason.
///
/// The whole operation runs under a lock on [`Place::lock_file_name`], shared with every other process
/// using the directory. Without it, two instances that find no file both make a certificate: each
/// replaces the other's temporary file, one fails, and the other can end up presenting a
/// certificate that is not the one saved. An advisory lock is released when its holder exits or
/// crashes, so it cannot be left behind.
pub fn load_or_create(
    place: &'static Place,
    dir: &Path,
    subject: impl Into<Subject>,
) -> Result<TlsIdentity, String> {
    load_or_create_within(place, dir, subject.into(), LOCK_TIMEOUT)
}

/// A new identity in place of whatever is saved in `dir`, damaged or not, for when the user asks for
/// one. Every client that pinned the old one has to be set up again.
pub fn replace(
    place: &'static Place,
    dir: &Path,
    subject: impl Into<Subject>,
) -> Result<TlsIdentity, String> {
    make_dir(dir)?;
    let _held = lock_dir(place, dir, LOCK_TIMEOUT)?;
    let fresh = TlsIdentity::generate(place, subject)?;
    save(
        &path_in(place, dir),
        &fresh,
        tls_protect::platform(place).as_ref(),
    )?;
    Ok(fresh)
}

fn load_or_create_within(
    place: &'static Place,
    dir: &Path,
    subject: Subject,
    wait: std::time::Duration,
) -> Result<TlsIdentity, String> {
    let at_rest = tls_protect::platform(place);
    load_or_create_with(place, dir, subject, wait, at_rest.as_ref())
}

/// [`load_or_create`] with the form the file takes on disk given, for the tests.
fn load_or_create_with(
    place: &'static Place,
    dir: &Path,
    subject: Subject,
    wait: std::time::Duration,
    at_rest: &dyn AtRest,
) -> Result<TlsIdentity, String> {
    make_dir(dir)?;
    let _held = lock_dir(place, dir, wait)?;
    load_or_create_locked(place, dir, subject, at_rest)
}

fn make_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|error| {
        tr!(
            "Could not create {path}: {error}",
            path = dir.display(),
            error = error
        )
    })
}

/// An exclusive lock on the directory's lock file, held until it is dropped.
fn lock_dir(place: &Place, dir: &Path, wait: std::time::Duration) -> Result<std::fs::File, String> {
    let path = dir.join(place.lock_file_name);
    let mut options = std::fs::OpenOptions::new();
    // Read and write, for the systems whose locks need one of them.
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path).map_err(|error| {
        tr!(
            "Could not open {path}: {error}",
            path = path.display(),
            error = error
        )
    })?;
    let started = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < wait => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(tr_n!(
                    wait.as_secs().max(1),
                    "Another Local Charts has held {path} for {count} second; try again in a moment",
                    "Another Local Charts has held {path} for {count} seconds; try again in a moment",
                    path = path.display()
                ));
            }
            Err(std::fs::TryLockError::Error(error)) => {
                return Err(tr!(
                    "Could not lock {path}: {error}",
                    path = path.display(),
                    error = error
                ));
            }
        }
    }
}

fn load_or_create_locked(
    place: &'static Place,
    dir: &Path,
    subject: Subject,
    at_rest: &dyn AtRest,
) -> Result<TlsIdentity, String> {
    let path = path_in(place, dir);
    ensure_private(&path)?;
    match std::fs::read(&path) {
        Ok(bytes) => {
            let text = at_rest
                .unwrap(&bytes)
                .map_err(|error| tr!("{error} ({path})", error = error, path = path.display()))?;
            let saved = TlsIdentity::from_file_text(place, subject, &text)
                .map_err(|error| tr!("{error} ({path})", error = error, path = path.display()))?;
            if saved.subject == subject {
                return Ok(saved);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(tr!(
                "Could not read {path}: {error}",
                path = path.display(),
                error = error
            ));
        }
    }
    let fresh = TlsIdentity::generate(place, subject)?;
    save(&path, &fresh, at_rest)?;
    Ok(fresh)
}

/// Makes sure an existing key file is a plain file only its owner can read. A restore or a copy
/// often leaves it readable by others (a `cp` without `-p`), so a loose mode is put back to
/// owner-only rather than used as it is; a link or anything that is not a regular file is refused,
/// since reading through it would read something else. Nothing to do when there is no file, and on
/// systems without Unix modes (on Windows the file is encrypted instead, see `tls_protect`).
fn ensure_private(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = match std::fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(tr!(
                    "Could not read {path}: {error}",
                    path = path.display(),
                    error = error
                ));
            }
        };
        if !meta.file_type().is_file() {
            return Err(tr!(
                "{path} is not a regular file, so it was not used",
                path = path.display()
            ));
        }
        if meta.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(
                |error| {
                    tr!(
                        "{path} can be read by others and could not be made private: {error}",
                        path = path.display(),
                        error = error
                    )
                },
            )?;
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Writes the identity owner-only, through a new temporary file renamed over the target, so the
/// key is never readable by others and a crash never leaves half a file. The temporary file is
/// always created fresh: one left behind (or planted, as a link) is removed, never reused, because
/// the mode asked for only applies to a file that is being created.
fn save(path: &Path, identity: &TlsIdentity, at_rest: &dyn AtRest) -> Result<(), String> {
    use std::io::Write;
    // Wrapped before any file is touched, so a protector that fails leaves nothing behind.
    let bytes = at_rest.wrap(&identity.to_file_text())?;
    let dir = path
        .parent()
        .ok_or_else(|| tr!("The TLS file has no directory"))?;
    make_dir(dir)?;
    let temp = path.with_extension("pem.tmp");
    match std::fs::remove_file(&temp) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(tr!(
                "Could not clear {path}: {error}",
                path = temp.display(),
                error = error
            ));
        }
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write = || -> std::io::Result<()> {
        let mut file = options.open(&temp)?;
        // Not left to the umask, and before the key is written.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temp, path)
    };
    write().map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        tr!(
            "Could not save {path}: {error}",
            path = path.display(),
            error = error
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn address() -> IpAddr {
        "192.168.1.20".parse().unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "degenview-mcp-tls-{name}-{}",
            crate::model::watchlist::new_id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_bad_tls_file_is_reported_in_the_language_in_use() {
        use crate::i18n::{Locale, with_locale};
        let english = TlsIdentity::from_file_text(&MCP, address().into(), "garbage").unwrap_err();
        assert_eq!(english, "The TLS file has no address line");
        let pseudo = with_locale(Locale::PSEUDO, || {
            TlsIdentity::from_file_text(&MCP, address().into(), "garbage").unwrap_err()
        });
        assert_ne!(pseudo, english, "worded outside tr!");
        // A certificate for another address is refused with a message that names both.
        let identity = TlsIdentity::generate(&MCP, address()).unwrap();
        let other: IpAddr = "10.0.0.9".parse().unwrap();
        let text = identity.to_file_text();
        let moved = text.replacen(&address().to_string(), &other.to_string(), 1);
        let english = TlsIdentity::from_file_text(&MCP, address().into(), &moved).unwrap_err();
        let pseudo = with_locale(Locale::PSEUDO, || {
            TlsIdentity::from_file_text(&MCP, address().into(), &moved).unwrap_err()
        });
        assert_ne!(pseudo, english, "worded outside tr!");
        assert!(english.contains("10.0.0.9"), "{english}");
    }

    /// Everything a saved MCP identity depends on. A change here makes every user of remote MCP pin
    /// another certificate, so the values are written out rather than read from the constant.
    #[test]
    fn the_mcp_servers_identity_is_kept_and_made_as_it_always_was() {
        assert_eq!(MCP.file_name, "mcp-tls.pem");
        assert_eq!(MCP.lock_file_name, "mcp-tls.lock");
        assert_eq!(MCP.first_line, "# degenview-mcp-tls address=");
        assert_eq!(MCP.magic, b"DVTLS-DPAPI1\n");
        assert_eq!(MCP.entropy, b"degenview.mcp.tls.v1");
        assert_eq!(MCP.common_name, "Local Charts MCP");
        assert_eq!(MCP.versions, [&rustls::version::TLS13]);
        let text = TlsIdentity::generate(&MCP, address())
            .unwrap()
            .to_file_text();
        assert!(text.starts_with("# degenview-mcp-tls address=192.168.1.20\n-----BEGIN CERT"));
    }

    #[test]
    fn the_links_certificate_stays_the_same_and_names_no_product() {
        let dir = scratch("link-identity");
        let first = load_or_create(&LINK, &dir, LINK_SUBJECT).unwrap();
        let again = load_or_create(&LINK, &dir, LINK_SUBJECT).unwrap();
        assert_eq!(first.digest(), again.digest());
        assert_eq!(first.address(), None);
        let shown = String::from_utf8_lossy(&first.cert_der).to_lowercase();
        for product in ["local", "chart", "degen", "mcp"] {
            assert!(!shown.contains(product), "the certificate says {product}");
        }
        // Nothing two computers' certificates share tells which app made them.
        let other = TlsIdentity::generate(&LINK, LINK_SUBJECT).unwrap();
        for text in ["link", "invalid", "20250101", "20750101", "750101000000z"] {
            assert!(!shown.contains(text), "the certificate says {text}");
        }
        let names = |der: &[u8]| {
            let text: String = der.iter().map(|byte| *byte as char).collect();
            text.split(|letter: char| !letter.is_ascii_lowercase())
                .filter(|word| word.len() > 5)
                .map(str::to_owned)
                .collect::<std::collections::HashSet<_>>()
        };
        assert!(!names(&first.cert_der).is_empty());
        assert!(names(&first.cert_der).is_disjoint(&names(&other.cert_der)));
        // Apart from MCP's, in the same directory.
        let mcp = load_or_create(&MCP, &dir, address()).unwrap();
        assert_ne!(mcp.digest(), first.digest());
        // Damaged, it is an error until the user asks for a new one.
        std::fs::write(path_in(&LINK, &dir), "damaged").unwrap();
        assert!(load_or_create(&LINK, &dir, LINK_SUBJECT).is_err());
        let fresh = replace(&LINK, &dir, LINK_SUBJECT).unwrap();
        assert_ne!(fresh.digest(), first.digest());
        let kept = load_or_create(&LINK, &dir, LINK_SUBJECT).unwrap();
        assert_eq!(kept.digest(), fresh.digest());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_generated_identity_builds_a_server_config() {
        let identity = TlsIdentity::generate(&MCP, address()).unwrap();
        let config = identity.server_config().unwrap();
        assert_eq!(config.alpn_protocols, vec![b"http/1.1".to_vec()]);
        // 32 bytes as `AB:CD:…`.
        let fingerprint = identity.fingerprint();
        assert_eq!(fingerprint.len(), 32 * 3 - 1);
        assert!(
            fingerprint
                .chars()
                .all(|c| c == ':' || c.is_ascii_digit() || ('A'..='F').contains(&c))
        );
    }

    #[test]
    fn two_identities_are_different_and_debug_hides_the_key() {
        let a = TlsIdentity::generate(&MCP, address()).unwrap();
        let b = TlsIdentity::generate(&MCP, address()).unwrap();
        assert_ne!(a.fingerprint(), b.fingerprint());
        let shown = format!("{a:?}");
        assert!(!shown.contains("PRIVATE"), "{shown}");
        assert!(!shown.contains(&a.key_pem));
    }

    #[test]
    fn the_same_address_loads_the_same_identity() {
        let dir = scratch("same");
        let first = load_or_create(&MCP, &dir, address()).unwrap();
        let second = load_or_create(&MCP, &dir, address()).unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());
        assert_eq!(first.cert_der, second.cert_der);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_address_gets_a_new_certificate() {
        let dir = scratch("moved");
        let first = load_or_create(&MCP, &dir, address()).unwrap();
        let moved = load_or_create(&MCP, &dir, "10.0.0.7".parse::<IpAddr>().unwrap()).unwrap();
        assert_ne!(first.fingerprint(), moved.fingerprint());
        assert_eq!(moved.address(), "10.0.0.7".parse().ok());
        // And the new one is what is saved now.
        let again = load_or_create(&MCP, &dir, "10.0.0.7".parse::<IpAddr>().unwrap()).unwrap();
        assert_eq!(moved.fingerprint(), again.fingerprint());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_file_is_reported_and_left_alone() {
        let dir = scratch("damaged");
        let path = path_in(&MCP, &dir);
        std::fs::write(&path, "not a certificate").unwrap();
        let error = load_or_create(&MCP, &dir, address()).unwrap_err();
        assert!(error.contains("mcp-tls.pem"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a certificate");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_certificate_paired_with_another_key_is_refused() {
        let a = TlsIdentity::generate(&MCP, address()).unwrap();
        let b = TlsIdentity::generate(&MCP, address()).unwrap();
        let mixed = format!(
            "{}{}\n{}{}",
            MCP.first_line,
            address(),
            a.cert_pem,
            b.key_pem
        );
        assert!(TlsIdentity::from_file_text(&MCP, address().into(), &mixed).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_key_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        load_or_create(&MCP, &dir, address()).unwrap();
        let mode = std::fs::metadata(path_in(&MCP, &dir))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A certificate that names `names` (DNS or IP), with the key for it, as a file text whose
    /// address line says `recorded`.
    fn file_text_for(recorded: &str, names: &[&str]) -> String {
        let key = KeyPair::generate().unwrap();
        let params =
            CertificateParams::new(names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>())
                .unwrap();
        let cert = params.self_signed(&key).unwrap();
        format!(
            "{}{recorded}\n{}{}",
            MCP.first_line,
            cert.pem(),
            key.serialize_pem()
        )
    }

    #[test]
    fn an_address_line_the_certificate_does_not_name_is_refused() {
        // What the file says about itself is only a note: the certificate has to name the address.
        for (recorded, names) in [
            ("192.168.1.20", &["10.0.0.7"][..]),
            ("fd00::21", &["fd00::20"][..]),
            ("192.168.1.20", &["example.test"][..]),
            ("192.168.1.20", &["10.0.0.7", "10.0.0.8"][..]),
        ] {
            let error = TlsIdentity::from_file_text(
                &MCP,
                address().into(),
                &file_text_for(recorded, names),
            )
            .unwrap_err();
            assert!(
                error.contains("does not name"),
                "{recorded} / {names:?}: {error}"
            );
        }
        // And the honest cases load: one address, or several that include it.
        for (recorded, names) in [
            ("192.168.1.20", &["192.168.1.20"][..]),
            ("fd00::20", &["fd00::20"][..]),
            ("192.168.1.20", &["10.0.0.7", "192.168.1.20"][..]),
        ] {
            let identity = TlsIdentity::from_file_text(
                &MCP,
                address().into(),
                &file_text_for(recorded, names),
            )
            .unwrap();
            assert_eq!(identity.address(), recorded.parse().ok());
        }
    }

    #[test]
    fn a_mismatched_file_is_reported_by_load_or_create_and_left_alone() {
        let dir = scratch("san");
        let path = path_in(&MCP, &dir);
        let text = file_text_for("192.168.1.20", &["10.0.0.7"]);
        std::fs::write(&path, &text).unwrap();
        let error =
            load_or_create(&MCP, &dir, "192.168.1.20".parse::<IpAddr>().unwrap()).unwrap_err();
        assert!(
            error.contains("does not name") && error.contains("mcp-tls.pem"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_key_file_a_restore_made_readable_by_others_is_made_private_and_kept() {
        let dir = scratch("loose");
        let first = load_or_create(&MCP, &dir, address()).unwrap();
        for loose in [0o644, 0o664, 0o640, 0o666, 0o604] {
            set_mode(&path_in(&MCP, &dir), loose);
            let again = load_or_create(&MCP, &dir, address()).unwrap();
            assert_eq!(mode_of(&path_in(&MCP, &dir)), 0o600, "from {loose:o}");
            assert_eq!(
                again.fingerprint(),
                first.fingerprint(),
                "the certificate is kept"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_temporary_file_left_loose_is_never_reused_for_the_key() {
        let dir = scratch("tmp");
        let temp = path_in(&MCP, &dir).with_extension("pem.tmp");
        std::fs::write(&temp, "left behind").unwrap();
        set_mode(&temp, 0o666);
        load_or_create(&MCP, &dir, address()).unwrap();
        assert_eq!(mode_of(&path_in(&MCP, &dir)), 0o600);
        assert!(!temp.exists(), "the temporary file is renamed away");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_planted_where_the_key_is_written_is_not_written_through() {
        let dir = scratch("link");
        let victim = dir.join("victim");
        std::fs::write(&victim, "keep me").unwrap();
        let temp = path_in(&MCP, &dir).with_extension("pem.tmp");
        std::os::unix::fs::symlink(&victim, &temp).unwrap();
        load_or_create(&MCP, &dir, address()).unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        let meta = std::fs::symlink_metadata(path_in(&MCP, &dir)).unwrap();
        assert!(meta.file_type().is_file(), "the key is a plain file");
        assert_eq!(mode_of(&path_in(&MCP, &dir)), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_key_file_that_is_a_link_is_refused() {
        let dir = scratch("keylink");
        load_or_create(&MCP, &dir, address()).unwrap();
        let real = dir.join("elsewhere.pem");
        std::fs::rename(path_in(&MCP, &dir), &real).unwrap();
        std::os::unix::fs::symlink(&real, path_in(&MCP, &dir)).unwrap();
        let error = load_or_create(&MCP, &dir, address()).unwrap_err();
        assert!(error.contains("not a regular file"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn callers_starting_together_all_adopt_the_one_certificate_that_is_saved() {
        use std::sync::{Arc, Barrier};
        // As several DegenView processes finding no file at once would: every caller must succeed
        // and hold exactly the certificate that ended up on disk. (Before the lock, two callers
        // never got through a round: one failed, and others held a certificate that was not saved.)
        for callers in [2, 3, 4] {
            for round in 0..60 {
                let dir = scratch(&format!("race{callers}-{round}"));
                let barrier = Arc::new(Barrier::new(callers));
                let handles: Vec<_> = (0..callers)
                    .map(|_| {
                        let (dir, barrier) = (dir.clone(), barrier.clone());
                        std::thread::spawn(move || {
                            barrier.wait();
                            load_or_create(&MCP, &dir, address())
                                .map(|identity| identity.fingerprint())
                        })
                    })
                    .collect();
                let held: Vec<String> = handles
                    .into_iter()
                    .map(|handle| handle.join().unwrap().expect("every caller succeeds"))
                    .collect();
                let saved = load_or_create(&MCP, &dir, address()).unwrap().fingerprint();
                assert!(
                    held.iter().all(|fingerprint| *fingerprint == saved),
                    "{callers} callers, round {round}: {held:?} vs saved {saved}"
                );
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    #[test]
    fn a_lock_another_process_holds_is_reported_after_a_wait_not_waited_on_forever() {
        let dir = scratch("held");
        std::fs::create_dir_all(&dir).unwrap();
        // Another holder: its own handle on the lock file, as another process would have.
        let holder = lock_dir(&MCP, &dir, std::time::Duration::from_millis(100)).unwrap();
        let started = std::time::Instant::now();
        let error = load_or_create_within(
            &MCP,
            &dir,
            address().into(),
            std::time::Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(
            error.contains("Another Local Charts") && error.contains(MCP.lock_file_name),
            "{error}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "it must not hang"
        );
        assert!(
            !path_in(&MCP, &dir).exists(),
            "nothing is made while someone else holds the lock"
        );

        // Released, the same call goes through.
        drop(holder);
        assert!(load_or_create(&MCP, &dir, address()).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_lock_is_let_go_after_every_call_and_the_lock_file_is_private() {
        let dir = scratch("release");
        load_or_create(&MCP, &dir, address()).unwrap();
        // Not held now: a try_lock from here succeeds at once, and again after an error path.
        let probe = lock_dir(&MCP, &dir, std::time::Duration::from_millis(100));
        assert!(probe.is_ok(), "the lock was left held");
        drop(probe);
        std::fs::write(path_in(&MCP, &dir), "damaged").unwrap();
        assert!(load_or_create(&MCP, &dir, address()).is_err());
        assert!(
            lock_dir(&MCP, &dir, std::time::Duration::from_millis(100)).is_ok(),
            "an error left the lock held"
        );
        #[cfg(unix)]
        assert_eq!(mode_of(&dir.join(MCP.lock_file_name)), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // MARK: At rest

    use tls_protect::Fake;

    fn load_fake(dir: &Path, address: IpAddr) -> Result<TlsIdentity, String> {
        load_or_create_with(&MCP, dir, address.into(), LOCK_TIMEOUT, &Fake)
    }

    #[test]
    fn a_protected_file_holds_no_pem_text_and_loads_back_the_same_identity() {
        let dir = scratch("wrapped");
        let first = load_fake(&dir, address()).unwrap();
        let bytes = std::fs::read(path_in(&MCP, &dir)).unwrap();
        let shown = String::from_utf8_lossy(&bytes);
        assert!(bytes.starts_with(b"FAKE:"));
        assert!(!shown.contains("BEGIN"), "the PEM text is on disk");
        assert!(!shown.contains(MCP.first_line));
        let second = load_fake(&dir, address()).unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());
        assert_eq!(first.cert_der, second.cert_der);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_address_replaces_a_protected_file_with_a_protected_file() {
        let dir = scratch("wrapped-moved");
        let first = load_fake(&dir, address()).unwrap();
        let moved = load_fake(&dir, "10.0.0.7".parse::<IpAddr>().unwrap()).unwrap();
        assert_ne!(first.fingerprint(), moved.fingerprint());
        let bytes = std::fs::read(path_in(&MCP, &dir)).unwrap();
        assert!(bytes.starts_with(b"FAKE:"));
        assert!(!String::from_utf8_lossy(&bytes).contains("BEGIN"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_the_protector_refuses_is_reported_and_left_alone() {
        // Plain PEM text where a protected file is expected (a file from another machine, or one
        // that was never protected): it is not read as it is and not replaced.
        let dir = scratch("unprotected");
        let path = path_in(&MCP, &dir);
        let text = file_text_for("192.168.1.20", &["192.168.1.20"]);
        std::fs::write(&path, &text).unwrap();
        let error = load_fake(&dir, address()).unwrap_err();
        assert!(
            error.contains("not protected") && error.contains("mcp-tls.pem"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_plain_temporary_file_is_cleared_when_the_key_is_saved() {
        let dir = scratch("stale-tmp");
        let temp = path_in(&MCP, &dir).with_extension("pem.tmp");
        std::fs::write(&temp, "-----BEGIN PRIVATE KEY-----").unwrap();
        load_fake(&dir, address()).unwrap();
        assert!(!temp.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A protector that fails writes nothing, and `load_or_create` says why.
    #[test]
    fn a_protector_that_fails_leaves_no_file() {
        struct Failing;
        impl AtRest for Failing {
            fn wrap(&self, _: &str) -> Result<Vec<u8>, String> {
                Err("Windows could not protect the TLS key".to_owned())
            }
            fn unwrap(&self, _: &[u8]) -> Result<String, String> {
                Err("unreachable".to_owned())
            }
        }
        let dir = scratch("failing");
        let error =
            load_or_create_with(&MCP, &dir, address().into(), LOCK_TIMEOUT, &Failing).unwrap_err();
        assert!(error.contains("could not protect"), "{error}");
        assert!(!path_in(&MCP, &dir).exists());
        assert!(!path_in(&MCP, &dir).with_extension("pem.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // The name contains `tls_protect` because the `test-windows` job selects tests by that substring.
    #[cfg(windows)]
    #[test]
    fn tls_protect_dpapi_keeps_the_identity_across_loads() {
        let dir = scratch("dpapi");
        let dpapi = &tls_protect::Dpapi(&MCP);
        let first = load_or_create_with(&MCP, &dir, address().into(), LOCK_TIMEOUT, dpapi).unwrap();
        let bytes = std::fs::read(path_in(&MCP, &dir)).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("BEGIN"));
        let second =
            load_or_create_with(&MCP, &dir, address().into(), LOCK_TIMEOUT, dpapi).unwrap();
        assert_eq!(first.fingerprint(), second.fingerprint());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
