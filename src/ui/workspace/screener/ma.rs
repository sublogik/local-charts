//! One legend, one precision policy and one distance convention in both the
//! scanner and the stock details pane.
use crate::ui::{kit, theme};
use eframe::egui::{Color32, Rect, Ui, pos2};
use local_charts_market_core::screener::{Distance, PERIODS};

pub(crate) fn name(i: usize) -> String {
    format!("{}{}", PERIODS[i % 4], ["D", "W", "M"][i / 4])
}
pub(crate) fn color(i: usize) -> Color32 {
    let dark = theme::text_primary().r() > 140;
    let [r, g, b] = if dark {
        [
            [174, 128, 255],
            [246, 218, 78],
            [239, 242, 245],
            [42, 198, 116],
        ]
    } else {
        [[123, 65, 214], [147, 101, 0], [52, 56, 66], [0, 127, 72]]
    }[i % 4];
    Color32::from_rgb(r, g, b)
}
pub(crate) fn signed(value: f64) -> String {
    let v = value.abs();
    if v == 0.0 {
        "0.00".into()
    } else if v < 0.0001 {
        format!("{value:+.1e}")
    } else if v < 0.01 {
        format!("{value:+.4}").trim_end_matches('0').to_owned()
    } else {
        format!("{value:+.2}")
    }
}
pub(crate) fn money(value: f64) -> String {
    if value.abs() < 1.0 {
        format!("{value:.4}")
    } else {
        format!("{value:.2}")
    }
}
pub(crate) fn ink(v: f64) -> Color32 {
    if v > 0.0 {
        theme::up()
    } else if v < 0.0 {
        theme::down()
    } else {
        theme::text_secondary()
    }
}
pub(crate) fn gap(d: Distance, dollars: bool) -> String {
    if dollars {
        signed(d.dollars)
    } else {
        format!("{}%", signed(d.percent))
    }
}
pub(crate) fn label(
    ui: &Ui,
    rect: Rect,
    text: &str,
    right: bool,
    color: Color32,
    size: f32,
    weight: f32,
) {
    let label = kit::galley(ui, text, size, weight, color, f32::INFINITY);
    let x = if right {
        rect.right() - label.size().x
    } else {
        rect.left()
    };
    let pos = pos2(x, rect.center().y - label.size().y * 0.5);
    ui.painter().with_clip_rect(rect).galley(pos, label, color);
}
