//! Write an exact typed projection in a single database transaction.
//! A record and its layout, when applicable, must both be the versions
//! the phone saw. Only an explicit null record requests deletion.
use super::{Fault, Json, RecordName, Result, Row, Value, artwork, decode, template};
use crate::sync::hub::Tag;
use crate::sync::record::policy::EntityKind;
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;

pub(in crate::sync::hub) fn handles(kind: EntityKind) -> bool {
    use EntityKind::*;
    matches!(
        kind,
        SyncedDrawing
            | LayoutDrawing
            | DrawingAsset
            | ChartTemplate
            | DrawingTemplate
            | AppTheme
            | EditorTheme
            | Setting
            | Layout
    )
}

pub(super) fn project(name: &RecordName, raw: Json) -> Result<Json> {
    use EntityKind::*;
    match name.kind {
        SyncedDrawing | LayoutDrawing | DrawingAsset => artwork::project(name, raw),
        ChartTemplate | DrawingTemplate | AppTheme | EditorTheme => template::project(name, raw),
        Setting => super::setting::project(&name.id, raw),
        Layout => super::layout::project(name, &raw),
        _ => Err(Fault::Forbidden),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    /// Required for a layout or chart drawing, including on deletion.
    parent: Option<Tag>,
    /// A missing field is never an instruction to delete a document.
    #[serde(deserialize_with = "Option::deserialize")]
    record: Option<Json>,
}

fn parent(name: &RecordName, doc: &Json) -> Option<(u64, Option<u64>)> {
    match name.kind {
        EntityKind::LayoutDrawing => name.layout_drawing_parts().map(|(l, c, _)| (l, Some(c))),
        EntityKind::SyncedDrawing => doc["scope"]["layout"].as_u64().map(|l| (l, None)),
        _ => None,
    }
}

/// Check the parent against this transaction, not a prior listing. In
/// particular, a chart-only drawing cannot attach to a removed or hidden chart.
fn verify_parent(
    db: &Connection,
    owner: Option<(u64, Option<u64>)>,
    tag: Option<Tag>,
) -> Result<()> {
    let Some((layout, chart)) = owner else {
        return if tag.is_none() {
            Ok(())
        } else {
            Err(Fault::Invalid)
        };
    };
    let row = db
        .prepare_cached(&format!(
            "SELECT {} FROM hub_record WHERE name=?1",
            Row::COLUMNS
        ))?
        .query_row([format!("layout.{layout}")], Row::read)
        .optional()?
        .ok_or(Fault::OutOfOrder)?;
    if tag != Some(row.tag) {
        return Err(Fault::OutOfOrder);
    }
    let layout = decode(row.value.as_ref().ok_or(Fault::OutOfOrder)?)?;
    let charts = layout["charts"].as_array().ok_or(Fault::Invalid)?;
    if !charts
        .iter()
        .filter_map(super::chart)
        .any(|c| chart.is_none_or(|id| c["id"] == id))
    {
        return Err(Fault::Forbidden);
    }
    Ok(())
}

pub(in crate::sync::hub) fn edit(
    db: &Connection,
    name: &RecordName,
    value: &Value,
    prior: Option<&Row>,
) -> Result<Option<Value>> {
    let edit: Edit = serde_json::from_value(decode(value)?).map_err(|_| Fault::Invalid)?;
    let old = prior.and_then(|row| row.value.as_ref());
    if prior.is_some()
        && ((old.is_none() && name.kind != EntityKind::Setting)
            || name.kind == EntityKind::DrawingAsset)
    {
        return Err(Fault::Forbidden);
    }
    let previous = old.map(decode).transpose()?;
    let saved = |doc: &Json| -> Result<Value> {
        Ok(Value {
            revision: old.map_or(1, |old| old.revision.saturating_add(1)),
            payload: serde_json::to_vec(doc).map_err(|_| Fault::Invalid)?,
            ..value.clone()
        }
        .compact())
    };
    if matches!(name.kind, EntityKind::Setting | EntityKind::Layout) {
        if edit.parent.is_some() {
            return Err(Fault::Invalid);
        }
        let doc = if name.kind == EntityKind::Setting {
            super::setting::edit(&name.id, previous, edit.record)?
        } else {
            super::layout::edit(db, name, previous, edit.record, value.modified)?
        };
        return doc.as_ref().map(saved).transpose();
    }
    if let Some(body) = &previous {
        if project(name, body.clone())? != *body {
            // This version could drop data the author stored. Preserve it on
            // the PC and require a newer peer before replacing or removing it.
            return Err(Fault::Newer);
        }
        verify_parent(db, parent(name, body), edit.parent)?;
    }
    let Some(record) = edit.record else {
        if previous.is_none() || name.kind == EntityKind::DrawingAsset {
            return Err(Fault::Forbidden);
        }
        return Ok(None);
    };
    let projected = project(name, record.clone())?;
    if record != projected {
        return Err(Fault::Invalid);
    }
    if let Some(body) = &previous {
        if parent(name, body) != parent(name, &projected) {
            return Err(Fault::Forbidden);
        }
    } else {
        verify_parent(db, parent(name, &projected), edit.parent)?;
    }
    saved(&projected).map(Some)
}
