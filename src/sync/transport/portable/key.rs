//! The pairing code is 32 random bytes, not a user password. The checksum detects
//! transcription mistakes before a new, empty folder could be mistaken for a paired one.
//! File names identify sealed bytes only. Nothing from a chart appears in a path.

use super::{Fault, MAX_PACKET, Result};
use crate::model::encoding::sha256_hex;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use zeroize::Zeroizing;

const HEADER: &[u8; 4] = b"LCJ1";
const PREFIX: &str = "LC1-";
const NONCE_BYTES: usize = 12;
const START: usize = HEADER.len() + NONCE_BYTES;
const TAG: usize = 16;

pub(crate) struct Key(Zeroizing<[u8; 32]>);

impl Key {
    pub(crate) fn generate() -> Result<Self> {
        let mut raw = Zeroizing::new([0; 32]);
        getrandom::fill(raw.as_mut()).map_err(|_| Fault::Random)?;
        Ok(Self(raw))
    }

    pub(crate) fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if text.len() != 56 || !text.starts_with(PREFIX) || !text.is_ascii() {
            return Err(Fault::Code);
        }
        let (code, check) = text[PREFIX.len()..].split_once('.').ok_or(Fault::Code)?;
        let mut raw = Zeroizing::new([0; 32]);
        let n = URL_SAFE_NO_PAD
            .decode_slice(code, raw.as_mut())
            .map_err(|_| Fault::Code)?;
        let key = Self(raw);
        if n != 32 || check != &key.id()[..8] {
            return Err(Fault::Code);
        }
        Ok(key)
    }

    pub(crate) fn code(&self) -> Zeroizing<String> {
        let mut text = Zeroizing::new(String::with_capacity(56));
        text.push_str(PREFIX);
        URL_SAFE_NO_PAD.encode_string(self.0.as_ref(), &mut text);
        text.push('.');
        text.push_str(&self.id()[..8]);
        text
    }

    /// Public namespace. This is never used as an authentication credential.
    pub(super) fn id(&self) -> String {
        sha256_hex(self.0.as_ref())[..32].to_owned()
    }

    fn cipher(&self) -> Result<LessSafeKey> {
        UnboundKey::new(&AES_256_GCM, self.0.as_ref())
            .map(LessSafeKey::new)
            .map_err(|_| Fault::Code)
    }

    pub(super) fn seal(&self, plaintext: &[u8]) -> Result<Vec<u8>> {
        if plaintext.len() > MAX_PACKET - START - TAG {
            return Err(Fault::Full);
        }
        let mut nonce = [0; NONCE_BYTES];
        getrandom::fill(&mut nonce).map_err(|_| Fault::Random)?;
        let mut bytes = Vec::with_capacity(START + plaintext.len() + TAG);
        bytes.extend_from_slice(HEADER);
        bytes.extend_from_slice(&nonce);
        bytes.extend_from_slice(plaintext);
        let tag = self
            .cipher()?
            .seal_in_place_separate_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(HEADER),
                &mut bytes[START..],
            )
            .map_err(|_| Fault::Invalid)?;
        bytes.extend_from_slice(tag.as_ref());
        Ok(bytes)
    }

    pub(super) fn open<'a>(&self, bytes: &'a mut [u8]) -> Result<&'a [u8]> {
        if !(START + TAG..=MAX_PACKET).contains(&bytes.len()) || !bytes.starts_with(HEADER) {
            return Err(Fault::Invalid);
        }
        let nonce = Nonce::try_assume_unique_for_key(&bytes[HEADER.len()..START])
            .map_err(|_| Fault::Invalid)?;
        self.cipher()?
            .open_in_place(nonce, Aad::from(HEADER), &mut bytes[START..])
            .map(|plain| &*plain)
            .map_err(|_| Fault::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_round_trips_and_checks_the_entire_code() {
        let key = Key::generate().unwrap();
        let text = key.code();
        assert_eq!(Key::parse(&text).unwrap().id(), key.id());
        let mut changed = text.as_bytes().to_vec();
        changed[8] = if changed[8] == b'A' { b'B' } else { b'A' };
        assert!(Key::parse(std::str::from_utf8(&changed).unwrap()).is_err());
        assert!(Key::parse(&text[4..]).is_err());
    }

    #[test]
    fn changed_or_mismatched_data_never_becomes_a_remote_edit() {
        let key = Key::generate().unwrap();
        let input = br#"{"changes":["private chart name"]}"#;
        let bytes = key.seal(input).unwrap();
        assert_ne!(bytes, key.seal(input).unwrap());
        assert!(!bytes.windows(7).any(|s| s == b"private"));
        assert_eq!(key.open(&mut bytes.clone()).unwrap(), input);
        assert!(Key::generate().unwrap().open(&mut bytes.clone()).is_err());
        let mut damaged = bytes;
        damaged[START] ^= 1;
        assert_eq!(key.open(&mut damaged), Err(Fault::Invalid));
        assert_eq!(key.open(&mut damaged[..START - 1]), Err(Fault::Invalid));
    }
}
