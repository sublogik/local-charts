//! Phone projection of the drawing store. Always go through the same typed
//! drawing decoder as the desktop. It preserves unknown rows as Unreadable,
//! which must never become an opaque channel to the phone or a replacement.
use super::{Fault, Json, RecordName, Result, json, symbol_ok};
use crate::model::annotation::asset::StoredAsset;
use crate::model::drawings::{Drawing, market::MarketDrawings, synced::SyncedDrawing};
use crate::sync::record::policy::EntityKind;
use local_charts_market_core::DataSource;

fn market_ok(key: &str) -> bool {
    key.split_once(':').is_some_and(|(slug, symbol)| {
        DataSource::from_watchlist_slug(slug).is_some() && symbol_ok(symbol)
    })
}

fn supported(drawing: &Drawing, market: &str) -> Result<()> {
    if matches!(drawing, Drawing::Unreadable(_)) {
        return Err(Fault::Newer);
    }
    if drawing.is_ruler() || !market_ok(market) {
        return Err(Fault::Forbidden);
    }
    Ok(())
}

/// Drop extension fields from known models. A phone can display this
/// projection, but cannot replace a row it did not receive completely.
pub(super) fn project(name: &RecordName, raw: Json) -> Result<Json> {
    match name.kind {
        EntityKind::SyncedDrawing => {
            let shared: SyncedDrawing = serde_json::from_value(raw).map_err(|_| Fault::Invalid)?;
            supported(&shared.drawing, &shared.market)?;
            if !shared.is_sound() || shared.id.to_string() != name.id {
                return Err(Fault::Invalid);
            }
            serde_json::to_value(shared).map_err(|_| Fault::Invalid)
        }
        EntityKind::LayoutDrawing => {
            let (_, _, id) = name.layout_drawing_parts().ok_or(Fault::Invalid)?;
            let mut raw = raw;
            let list: MarketDrawings =
                serde_json::from_value(Json::Array(vec![raw["drawing"].take()]))
                    .map_err(|_| Fault::Invalid)?;
            let (market, rows) = list.sets().next().ok_or(Fault::Invalid)?;
            let drawing = rows.first().ok_or(Fault::Invalid)?;
            supported(drawing, market)?;
            if drawing.stored_id() != id {
                return Err(Fault::Invalid);
            }
            let mut canonical = serde_json::to_value(&list).map_err(|_| Fault::Invalid)?;
            Ok(json!({"drawing":canonical[0].take()}))
        }
        EntityKind::DrawingAsset => {
            let image: StoredAsset = serde_json::from_value(raw).map_err(|_| Fault::Invalid)?;
            if image.id != name.id {
                return Err(Fault::Invalid);
            }
            // policy::size verifies the image, dimensions and content hash on save.
            serde_json::to_value(image).map_err(|_| Fault::Invalid)
        }
        _ => Err(Fault::Forbidden),
    }
}
