//! Little endian. Header (magic, version, rows, columns), 12 bytes per listing,
//! then (factor, day, f32 values) per column. The last word covers everything before it.
use super::*;

const MAGIC: &[u8; 4] = b"LCSN";
const VERSION: u32 = 1;

pub(super) fn checksum(bytes: &[u8]) -> u32 {
    // IEEE CRC-32 for accidental damage to the cache.
    const LOOKUP: [u32; 256] = {
        let mut lut = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = i as u32;
            let mut bit = 0;
            while bit < 8 {
                crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
                bit += 1;
            }
            lut[i] = crc;
            i += 1;
        }
        lut
    };
    let mut crc = !0u32;
    for &byte in bytes {
        crc = (crc >> 8) ^ LOOKUP[((crc as u8) ^ byte) as usize];
    }
    !crc
}

fn size(rows: usize, columns: usize) -> Result<usize, Error> {
    let stride = columns
        .checked_mul(4)
        .and_then(|n| n.checked_add(12))
        .ok_or(Error::Shape)?;
    rows.checked_mul(stride)
        .and_then(|n| n.checked_add(columns.checked_mul(8)?))
        .and_then(|n| n.checked_add(20))
        .ok_or(Error::Shape)
}

fn take<const N: usize>(data: &mut &[u8]) -> [u8; N] {
    let (word, rest) = data.split_first_chunk().unwrap();
    *data = rest;
    *word
}

fn values(bytes: &[u8]) -> Cow<'_, [f32]> {
    if cfg!(target_endian = "little") {
        // SAFETY: all bit patterns are valid f32. align_to returns only aligned,
        // in-bounds words and the immutable borrow cannot outlive the input.
        if let ([], words, []) = unsafe { bytes.align_to::<f32>() } {
            return Cow::Borrowed(words);
        }
    }
    Cow::Owned(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(f32::from_le_bytes)
            .collect(),
    )
}

impl<'a> Table<'a> {
    /// Write this image to a temporary file, then rename it as a whole in the host.
    pub fn encode(&self) -> Vec<u8> {
        let rows = self.listings.len();
        let columns = self.columns.len();
        let mut out = Vec::with_capacity(size(rows, columns).expect("table fits in memory"));
        out.extend(MAGIC);
        out.extend(VERSION.to_le_bytes());
        out.extend((rows as u32).to_le_bytes());
        out.extend((columns as u32).to_le_bytes());
        for listing in &self.listings {
            out.extend(listing.id.to_le_bytes());
            for code in [
                listing.sector,
                listing.industry,
                listing.exchange,
                listing.country,
            ] {
                out.extend(code.to_le_bytes());
            }
        }
        for (&factor, column) in &self.columns {
            out.extend(factor.id().to_le_bytes());
            out.extend(column.day.to_le_bytes());
            for value in column.values.iter() {
                out.extend(value.to_le_bytes());
            }
        }
        out.extend(checksum(&out).to_le_bytes());
        out
    }

    /// Borrow aligned columns in place. Check the entire shape before allocating.
    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        if bytes.len() < 20 {
            return Err(Error::Shape);
        }
        let (mut data, trailer) = bytes.split_at(bytes.len() - 4);
        if data.split_off(..4) != Some(MAGIC) {
            return Err(Error::Magic);
        }
        let mut word = || u32::from_le_bytes(take(&mut data));
        let version = word();
        if version != VERSION {
            return Err(Error::Version(version));
        }
        let rows = word() as usize;
        let columns = word() as usize;
        if size(rows, columns)? != bytes.len() || columns > Factor::ALL.len() {
            return Err(Error::Shape);
        }
        if checksum(&bytes[..bytes.len() - 4]).to_le_bytes() != trailer {
            return Err(Error::Checksum);
        }

        let mut listings = Vec::with_capacity(rows);
        for _ in 0..rows {
            let id = u32::from_le_bytes(take(&mut data));
            let mut code = || u16::from_le_bytes(take(&mut data));
            listings.push(Listing {
                id,
                sector: code(),
                industry: code(),
                exchange: code(),
                country: code(),
            });
        }
        let mut table = Self::new(listings)?;
        for _ in 0..columns {
            let id = u32::from_le_bytes(take(&mut data));
            let factor = Factor::from_id(id).ok_or(Error::UnknownFactor(id))?;
            let day = i32::from_le_bytes(take(&mut data));
            let column = values(data.split_off(..rows * 4).unwrap());
            if !column.iter().all(|&x| factor.valid(x)) {
                return Err(Error::InvalidValue(factor));
            }
            table.insert(factor, day, column)?;
        }
        Ok(table)
    }
}
