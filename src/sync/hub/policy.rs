//! The direct workspace has a closed set of names. A new category in the
//! engine must not silently become readable or writable over a link.

use super::{Device, Fault, RECORD_BYTES, Result, Value};
use crate::sync::record::policy::EntityKind;
use crate::sync::record::validate::{MAX_DEVICE_ID_CHARS, Verdict, validate};
use crate::sync::record::{FAVORITES_ID, RecordName, SyncRecord, project};

pub(super) fn name(text: &str) -> Result<RecordName> {
    use EntityKind::*;
    let name = RecordName::parse(text).ok_or(Fault::Forbidden)?;
    let allowed = match name.kind {
        Watchlist if name.id == FAVORITES_ID => true,
        ChartTemplate | EditorTheme | AppTheme => name.id.parse::<u64>().is_ok_and(|id| {
            id.to_string() == name.id && id >= crate::model::chart::template::FIRST_USER_ID
        }),
        Layout | Watchlist | SyncedDrawing | DrawingTemplate => name
            .id
            .parse::<u64>()
            .is_ok_and(|id| id.to_string() == name.id),
        LayoutDrawing => name
            .layout_drawing_parts()
            .is_some_and(|(l, c, d)| RecordName::layout_drawing(l, c, d) == name),
        DrawingAsset => {
            name.id.len() == 64
                && name
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        }
        Setting => {
            super::phone::setting::KEYS.contains(&name.id.as_str())
                && crate::sync::record::policy::setting_is_portable(&name.id)
        }
        _ => false,
    };
    allowed.then_some(name).ok_or(Fault::Forbidden)
}

pub(super) fn writable(
    device: Device,
    format: Option<super::PhoneFormat>,
    name: &RecordName,
    value: Option<&Value>,
) -> Result<()> {
    if device == Device::Phone {
        let permitted = match name.kind {
            EntityKind::Watchlist => name.id == FAVORITES_ID || format.is_some(),
            kind => format.is_some() && super::phone::document::handles(kind),
        };
        // All mobile writes are explicit edits, including a deletion. An
        // unqualified null can never remove a desktop document.
        if !permitted || value.is_none() {
            return Err(Fault::Forbidden);
        }
    }
    if value.is_none()
        && (name.kind == EntityKind::DrawingAsset
            || name.kind == EntityKind::Watchlist && name.id == FAVORITES_ID)
    {
        return Err(Fault::Forbidden);
    }
    Ok(())
}

impl Value {
    /// Local writers can use the existing record encoding before storing or
    /// transmitting large documents. Received and newer records stay byte-exact.
    pub(in crate::sync) fn compact(mut self) -> Self {
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write;
        if self.schema == crate::sync::record::SCHEMA_VERSION
            && (1024..=RECORD_BYTES).contains(&self.payload.len())
            && !self.payload.starts_with(b"DVZ1")
        {
            let mut encoder = ZlibEncoder::new(b"DVZ1".to_vec(), Compression::fast());
            if encoder.write_all(&self.payload).is_ok()
                && let Ok(packed) = encoder.finish()
                && packed.len() < self.payload.len()
            {
                self.payload = packed;
            }
        }
        self
    }
}

/// Bound both what goes over the wire and what a recipient needs to open it.
pub(super) fn unpack(value: &Value) -> Result<std::borrow::Cow<'_, [u8]>> {
    if value.payload.len() > RECORD_BYTES {
        return Err(Fault::RecordTooLarge);
    }
    // The engine's DVZ1 reader permits up to 24 MB for other categories
    // and stops after the first stream. A direct record has a smaller limit
    // and must use all its bytes for exactly one document.
    let Some(body) = value.payload.strip_prefix(b"DVZ1") else {
        return Ok(std::borrow::Cow::Borrowed(&value.payload));
    };
    use flate2::{Decompress, FlushDecompress, Status};
    let mut decoder = Decompress::new(true);
    // Most compressed drawings occupy a few KiB. Grow on demand while
    // retaining one byte past the limit to detect an oversized expansion.
    let max = RECORD_BYTES + 1;
    let mut payload = Vec::with_capacity((body.len() * 3).clamp(1024, max));
    loop {
        let used = decoder.total_in() as usize;
        let written = payload.len();
        if written == payload.capacity() {
            payload.reserve_exact(written.min(max - written));
        }
        let status = decoder
            .decompress_vec(&body[used..], &mut payload, FlushDecompress::None)
            .map_err(|_| Fault::Invalid)?;
        if payload.len() > RECORD_BYTES {
            return Err(Fault::RecordTooLarge);
        }
        if status == Status::StreamEnd {
            if decoder.total_in() != body.len() as u64 {
                return Err(Fault::Invalid);
            }
            return Ok(std::borrow::Cow::Owned(payload));
        }
        if decoder.total_in() as usize == used && payload.len() == written {
            return Err(Fault::Invalid);
        }
    }
}

/// Space charged to the hub, including room for names, tags and metadata. A
/// compressed document consumes at least its expanded size in the receiver.
pub(super) fn size(name: &RecordName, value: Option<&Value>) -> Result<usize> {
    let header = 64 + name.render().len();
    let Some(value) = value else {
        return Ok(header);
    };
    if value.origin.is_empty()
        || value.origin.len() > MAX_DEVICE_ID_CHARS
        || value.origin.chars().any(char::is_control)
        || !(1..i64::MAX as u64).contains(&value.revision)
        || value.schema == 0
    {
        return Err(Fault::Invalid);
    }
    let payload = unpack(value)?;
    let size = header + value.origin.len() + payload.len().max(value.payload.len());
    let record = SyncRecord {
        name: name.clone(),
        schema_version: value.schema,
        revision: value.revision,
        origin_device: value.origin.clone(),
        modified_ms: value.modified,
        server_modified_ms: None,
        payload: payload.into_owned(),
    };
    match validate(&record) {
        Verdict::Accept(body) => match name.kind {
            EntityKind::LayoutDrawing
                if project::drawing_id(&body["drawing"])
                    != name.layout_drawing_parts().map(|(_, _, id)| id) =>
            {
                return Err(Fault::Invalid);
            }
            EntityKind::Watchlist => {
                let favorites = name.id == FAVORITES_ID;
                if body["is_favorites"].as_bool().unwrap_or(false) != favorites
                    || favorites && body["id"].as_u64() != Some(0)
                {
                    return Err(Fault::Invalid);
                }
            }
            _ => {}
        },
        Verdict::NewerSchema => {}
        Verdict::Reject(_) => return Err(Fault::Invalid),
    }
    Ok(size)
}
