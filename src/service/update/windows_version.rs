//! Canonical Local Charts version for both Windows resources and the updater.
//! Windows numeric fields hold 16 bits. The product text keeps the candidate
//! suffix so a stable release of the same version can replace a local candidate.
use std::num::NonZeroU16;

pub fn parse(text: &str) -> Option<([u16; 3], Option<NonZeroU16>)> {
    fn component(part: &str) -> Option<u16> {
        if (part.len() > 1 && part.starts_with('0')) || !part.as_bytes().first()?.is_ascii_digit() {
            return None;
        }
        part.parse().ok()
    }
    let (core, candidate) = match text.split_once("-rc.") {
        Some((core, serial)) => (core, Some(NonZeroU16::new(component(serial)?)?)),
        None => (text, None),
    };
    let mut fields = core.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        *n = component(fields.next()?)?;
    }
    fields.next().is_none().then_some((numbers, candidate))
}
