//! A phone may see and edit a saved appearance, but it cannot relay opaque
//! desktop fields. Unknown decorations stay on the desktop. The versioned
//! document writer refuses to overwrite any row that did not project intact.
use super::{Fault, Json, RecordName, Result};
use crate::model::app_theme::{AppBuiltIn, AppColor, CustomTheme};
use crate::model::chart::template::{ChartAppearanceTemplate, clean_description, clean_name};
use crate::model::drawings::template::DrawingTemplate;
use crate::model::editor_theme::{BuiltInTheme, ColorKey, EditorTheme, Rgba};
use crate::sync::record::policy::EntityKind;
use serde::de::DeserializeOwned;

fn read<T: DeserializeOwned>(raw: Json) -> Result<T> {
    serde_json::from_value(raw).map_err(|_| Fault::Invalid)
}

pub(super) fn project(name: &RecordName, raw: Json) -> Result<Json> {
    if raw["id"]
        .as_u64()
        .is_none_or(|id| id.to_string() != name.id)
    {
        return Err(Fault::Invalid);
    }
    let label = raw["name"].as_str().ok_or(Fault::Invalid)?;
    if clean_name(label).as_deref() != Ok(label) {
        return Err(Fault::Invalid);
    }
    match name.kind {
        EntityKind::ChartTemplate => {
            let doc: ChartAppearanceTemplate = read(raw)?;
            if let Some(text) = &doc.description
                && clean_description(text).is_err()
            {
                return Err(Fault::Invalid);
            }
            serde_json::to_value(doc)
        }
        EntityKind::DrawingTemplate => {
            let doc: DrawingTemplate = read(raw)?;
            if doc
                .text
                .as_ref()
                .is_some_and(|s| s.chars().count() > doc.tool.max_text())
            {
                return Err(Fault::Invalid);
            }
            serde_json::to_value(doc)
        }
        EntityKind::AppTheme => {
            let mut doc: CustomTheme = read(raw)?;
            if doc.version != 1 || AppBuiltIn::from_id(&doc.base).is_none() {
                return Err(Fault::Newer);
            }
            doc.extra.clear();
            doc.overrides
                .retain(|k, v| AppColor::from_key(k).is_some() && Rgba::parse(v).is_some());
            serde_json::to_value(doc)
        }
        EntityKind::EditorTheme => {
            let mut doc: EditorTheme = read(raw)?;
            if doc.version != 1 || BuiltInTheme::from_id(&doc.base).is_none() {
                return Err(Fault::Newer);
            }
            doc.extra.clear();
            doc.overrides
                .retain(|k, v| ColorKey::from_key(k).is_some() && Rgba::parse(v).is_some());
            serde_json::to_value(doc)
        }
        _ => return Err(Fault::Forbidden),
    }
    .map_err(|_| Fault::Invalid)
}
