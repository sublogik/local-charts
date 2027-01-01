//! Synthetic documents for both the direct protocol tests and the opt-in
//! Android lab. No app profile, filesystem input or network data.
use crate::model::annotation::{asset::StoredAsset, image_content::ImageContent};
use crate::model::drawings::synced::{FIRST_ID, Scope, SyncedDrawing};
use crate::model::{Anchor, Drawing, Geometry, Placement, Tool};

pub(crate) fn drawings() -> (Vec<SyncedDrawing>, StoredAsset) {
    let image = image::RgbaImage::from_fn(36, 24, |x, y| {
        image::Rgba([84, (x * 7) as u8, (y * 10) as u8, 255])
    });
    let mut png = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut png),
        image.as_raw(),
        36,
        24,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    let picture = crate::service::annotation::ingest::ingest(&png)
        .unwrap()
        .stored();
    let anchors: Vec<_> = [222., 245., 212., 235., 226., 241., 230.]
        .into_iter()
        .enumerate()
        .map(|(i, price)| Anchor {
            time_ms: 1_700_000_000_123 + i as i64 * 300_000,
            price,
        })
        .collect();
    let rows = Tool::GROUPED
        .into_iter()
        .enumerate()
        .map(|(index, tool)| {
            let count = match tool.spec().placement {
                Placement::Points(n) => n as usize,
                Placement::Single => 1,
                _ => 3,
            };
            let id = FIRST_ID + 20 + index as u64;
            let mut drawing = Drawing::sample(tool, id, &anchors[..count], tool.default_style())
                .unwrap_or_else(|| panic!("{tool:?}"));
            if tool == Tool::Note {
                drawing.set_text("Local note\nTwo lines");
            }
            if let Some(Geometry::Image(image)) = drawing.geometry_mut() {
                image.swap_picture(&ImageContent::new(
                    picture.id.clone(),
                    "sample.png",
                    [36, 24],
                ));
            }
            SyncedDrawing {
                id,
                market: "YAHOO:MSFT".into(),
                z: index as i64,
                scope: Scope::Global,
                drawing,
            }
        })
        .collect();
    (rows, picture)
}

pub(crate) fn templates() -> Vec<(&'static str, serde_json::Value)> {
    use crate::model::{
        app_theme::CustomTheme, chart::template::ChartAppearanceTemplate,
        drawings::template::DrawingTemplate, editor_theme::EditorTheme,
    };
    use serde_json::json;
    let chart = ChartAppearanceTemplate {
        id: 9_007_199_254_741_999,
        name: "Daily".into(),
        description: Some("Price".into()),
        appearance: Default::default(),
        created_at: 1,
        updated_at: 2,
    };
    let drawing = DrawingTemplate {
        id: 4003,
        name: "Notes".into(),
        tool: Tool::Note,
        style: Tool::Note.default_style(),
        text: Some("Follow up".into()),
        created_at: 1,
        updated_at: 2,
    };
    let app: CustomTheme =
        serde_json::from_value(json!({"id":4004,"name":"Evening","base":"builtin.midnight"}))
            .unwrap();
    let editor: EditorTheme =
        serde_json::from_value(json!({"id":4005,"name":"Editing","base":"builtin.dark"})).unwrap();
    vec![
        ("chart_template", json!(chart)),
        ("drawing_template", json!(drawing)),
        ("app_theme", json!(app)),
        ("editor_theme", json!(editor)),
    ]
}

pub(crate) fn settings() -> Vec<(&'static str, serde_json::Value)> {
    use crate::model::{
        app_theme::AppThemeSlots, bottom_bar::Library, chart::alert_look::AlertLook,
        editor_theme::EditorPrefs,
    };
    use serde_json::json;
    vec![
        ("appTheme", json!("Light")),
        ("app.themeSlots", json!(AppThemeSlots::default())),
        (
            "drawing.defaults",
            json!({"Note": Tool::Note.default_style()}),
        ),
        (
            "drawing.prefs",
            json!(crate::store::drawing_template::DrawingPrefs::default()),
        ),
        ("drawing.favorites", json!(["Note", "cursor:Cross"])),
        ("indicatorPicker.favorites", json!(["bundled:rsi"])),
        ("timeframePicker.pinned", json!(["2h"])),
        ("timeframePicker.favorites", json!(["5m"])),
        ("timeframePicker.hidden", json!(["15m"])),
        ("editor.prefs", json!(EditorPrefs::default())),
        ("workspace.bottomBar.v1", json!(Library::default())),
        ("chart.defaultTemplate", json!(9_007_199_254_741_999_u64)),
        ("chart.alertLook", json!(AlertLook::DEFAULT)),
        (
            "snapshot.prefs",
            json!({"scale":"X1","host":"private","include_trading":true}),
        ),
        ("watchlist.flags", json!({"YAHOO:SPY":"Red"})),
        ("watchlist.symbolDisplay", json!({"favorites":"Ticker"})),
    ]
}

pub(crate) fn layout() -> serde_json::Value {
    use crate::model::{IndicatorConfig, SavedView};
    use serde_json::json;
    let mut indicators = IndicatorConfig::default();
    indicators.show_ema = true;
    indicators.ema_period = 41;
    let doc = json!({
        "id": 9_007_199_254_742_103_u64, "name":"Desk", "timeframe":"Hour", "created_at_ms":15,
        "charts":[
            {"id":57,"source":"yahoo","symbol":"SPY","y_zoom":1.0,"session":"Extended",
                "indicators":indicators,"extended_days":true,"title":"Desktop title"},
            {"id":58,"source":"yahoo","symbol":"NVDA","y_zoom":1.0,"timeframe":"5m",
                "indicators":IndicatorConfig::default()}
        ],
        "columns":[
            {"id":60,"width":2,"chart_ids":[57],"heights":[1]},
            {"id":61,"width":3,"chart_ids":[58],"heights":[1]}
        ]
    });
    serde_json::from_value::<SavedView>(doc.clone()).unwrap();
    doc
}
