//! The code that pairs a phone: what it says, how long it lasts, and that it works once.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};
use std::net::IpAddr;
use std::time::{Duration, Instant};
use subtle::{Choice, ConstantTimeEq};
use zeroize::Zeroizing;

/// The first part of a code. Another is a newer app's.
const PREFIX: &str = "LCP1";
/// How long a code can be used.
pub(super) const LIFETIME: Duration = Duration::from_secs(5 * 60);
/// Addresses a code carries at most.
const MAX_ADDRESSES: usize = 8;
/// The longest code there is.
const MAX_LENGTH: usize = 512;
/// The most bytes a phone's name may have.
const MAX_NAME: usize = 64;

/// 32 bytes the phone sent, written as base64url without padding.
pub(super) type Secret = Zeroizing<[u8; 32]>;

pub(super) fn secret(text: &str) -> Option<Secret> {
    let mut bytes = Zeroizing::new([0; 32]);
    if text.len() != 43 {
        return None;
    }
    // The decoder wants room for the length it estimates, which can be a byte more.
    let mut room = Zeroizing::new([0; 33]);
    let read = URL_SAFE_NO_PAD.decode_slice(text, room.as_mut()).ok()?;
    if read != bytes.len() {
        return None;
    }
    bytes.copy_from_slice(&room[..read]);
    Some(bytes)
}

/// What a phone calls itself.
pub(super) fn name(text: &str) -> Option<String> {
    if text.len() > MAX_NAME.div_ceil(3) * 4 {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
    let name = String::from_utf8(bytes).ok()?;
    let name: String = name.chars().filter(|letter| !is_unseen(*letter)).collect();
    let name = name.trim();
    (!name.is_empty() && name.len() <= MAX_NAME && !name.contains(char::is_control))
        .then(|| name.to_owned())
}

/// Whether `letter` draws nothing by itself, or turns the direction of the words around it: a name
/// with one can look like another's.
fn is_unseen(letter: char) -> bool {
    matches!(
        letter,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

/// The number a phone and this computer both show while it pairs. It follows from the phone's key, of
/// which `key` is the SHA-256, and from the certificate, so another phone shows another.
pub(super) fn check(key: &[u8; 32], fingerprint: &[u8; 32]) -> String {
    let mut hash = Sha256::new();
    hash.update(PREFIX);
    hash.update(key);
    hash.update(fingerprint);
    let hash = hash.finalize();
    let number = u32::from_be_bytes([hash[0], hash[1], hash[2], hash[3]]) % 1_000_000;
    format!("{:03} {:03}", number / 1_000, number % 1_000)
}

/// A code that can be used now.
pub(super) struct LiveCode {
    secret: Secret,
    ends: Instant,
}

impl LiveCode {
    pub(super) fn new(now: Instant, lifetime: Duration) -> Result<Self, String> {
        let mut secret = Zeroizing::new([0; 32]);
        getrandom::fill(secret.as_mut()).map_err(|error| error.to_string())?;
        Ok(Self {
            secret,
            ends: now + lifetime,
        })
    }

    pub(super) fn left(&self, now: Instant) -> Duration {
        self.ends.saturating_duration_since(now)
    }

    /// Makes it last for `least` from `now` on.
    pub(super) fn extend(&mut self, now: Instant, least: Duration) {
        self.ends = self.ends.max(now + least);
    }

    /// Whether `given` is this code, in time that does not depend on where they differ.
    pub(super) fn is(&self, given: &[u8; 32], now: Instant) -> Choice {
        self.secret.ct_eq(given) & Choice::from(u8::from(now < self.ends))
    }

    /// The code as the QR code and the clipboard have it. `None` where nothing is served, or the text would be
    /// longer than a phone reads.
    pub(super) fn text(
        &self,
        fingerprint: &[u8; 32],
        port: u16,
        addresses: &[IpAddr],
    ) -> Option<Zeroizing<String>> {
        if addresses.is_empty() {
            return None;
        }
        let addresses: Vec<String> = addresses
            .iter()
            .take(MAX_ADDRESSES)
            .map(ToString::to_string)
            .collect();
        let secret = Zeroizing::new(URL_SAFE_NO_PAD.encode(self.secret.as_slice()));
        let text = Zeroizing::new(format!(
            "{PREFIX}.{}.{}.{port}.{}",
            secret.as_str(),
            URL_SAFE_NO_PAD.encode(fingerprint),
            addresses.join(",")
        ));
        (text.len() <= MAX_LENGTH).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_reads_back_by_splitting_on_its_first_four_dots() {
        let code = LiveCode::new(Instant::now(), LIFETIME).unwrap();
        let addresses: Vec<IpAddr> = (1..=12)
            .map(|last| format!("fd7a:115c:a1e0:ab12:4843:cd96:624f:{last:x}"))
            .chain(["192.168.1.20".to_owned()])
            .map(|text| text.parse().unwrap())
            .collect();
        let text = code
            .text(
                &[7; 32],
                31_877,
                &[&addresses[12..], &addresses[..12]].concat(),
            )
            .unwrap();
        assert!(text.len() <= MAX_LENGTH && text.is_ascii());
        let parts: Vec<&str> = text.splitn(5, '.').collect();
        assert_eq!((parts[0], parts[3]), ("LCP1", "31877"));
        assert!(bool::from(
            code.is(&secret(parts[1]).unwrap(), Instant::now())
        ));
        assert_eq!(*secret(parts[2]).unwrap(), [7; 32]);
        let listed: Vec<&str> = parts[4].split(',').collect();
        assert_eq!((listed.len(), listed[0]), (MAX_ADDRESSES, "192.168.1.20"));
        assert!(code.text(&[7; 32], 31_877, &[]).is_none());
    }

    #[test]
    fn a_code_ends() {
        let now = Instant::now();
        let code = LiveCode::new(now, LIFETIME).unwrap();
        let given = code.secret.clone();
        assert!(bool::from(code.is(&given, now + LIFETIME / 2)));
        assert!(!bool::from(code.is(&given, now + LIFETIME)));
        assert!(!bool::from(code.is(&[0; 32], now)));
    }

    /// Written out: a phone works out the same.
    #[test]
    fn the_number_to_compare_is_as_the_protocol_says() {
        assert_eq!(check(&[1; 32], &[2; 32]), "479 496");
        assert_ne!(check(&[3; 32], &[2; 32]), check(&[1; 32], &[2; 32]));
        assert_ne!(check(&[1; 32], &[3; 32]), check(&[1; 32], &[2; 32]));
    }

    #[test]
    fn only_whole_secrets_and_plain_names_are_read() {
        let whole = URL_SAFE_NO_PAD.encode([9; 32]);
        assert_eq!(*secret(&whole).unwrap(), [9; 32]);
        for bad in [
            "",
            &whole[1..],
            &format!("{whole}A"),
            &format!("{}!", &whole[1..]),
        ] {
            assert!(secret(bad).is_none(), "{bad}");
        }
        let named = |text: &str| name(&URL_SAFE_NO_PAD.encode(text));
        assert_eq!(named(" Pixel 9 ").as_deref(), Some("Pixel 9"));
        assert_eq!(named(&"é".repeat(32)).map(|name| name.len()), Some(64));
        // Nothing that is not seen, or turns the words around it, may be in a name on the page.
        assert_eq!(
            named("Pi\u{200b}xel\u{202e} 9\u{2066}\u{feff}").as_deref(),
            Some("Pixel 9")
        );
        for bad in ["", "  ", "a\nb", "\u{200b}\u{202e}", &"x".repeat(65)] {
            assert!(named(bad).is_none(), "{bad:?}");
        }
        assert!(name("not base64!").is_none());
        assert!(name(&URL_SAFE_NO_PAD.encode([0xff, 0xfe])).is_none());
    }
}
