//! Compact flat building blocks for the New tab launcher: flat cards, responsive grids,
//! saved-layout cards, tool tiles, recent-market chips, and quiet footer actions.

use super::{LauncherTool, LayoutSummary};
use crate::i18n::{tr, tr_n};
use crate::model::panel::desk::DeskPreset;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, MEDIUM, REGULAR, SEMIBOLD, size};
use crate::ui::theme;
use eframe::egui::{self, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use local_charts_market_core::DataSource;

/// Space between cards and tiles.
pub const GAP: f32 = 8.0;
/// Maximum symbols listed as plain text on a saved-layout card.
const PREVIEW_LIMIT: usize = 3;

/// Flat card surface following the app's neutral surface rules: faint fill and 1px hairline,
/// with a subtle selection tint when a docked tool is currently open on this tab.
pub fn surface(ui: &Ui, rect: Rect, radius: f32, hovered: bool, active: bool) {
    let painter = ui.painter();
    let fill = if active {
        theme::selected_tint(hovered)
    } else {
        theme::card_fill(hovered)
    };
    painter.rect_filled(rect, radius, fill);
    painter.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, theme::card_border(hovered || active)),
        StrokeKind::Inside,
    );
}

/// Lays `count` items into as many columns of at least `min_width` as fit (capped to
/// `max_columns`).
pub fn grid(
    ui: &mut Ui,
    count: usize,
    min_width: f32,
    max_columns: usize,
    height: f32,
    mut item: impl FnMut(&mut Ui, usize, Rect),
) {
    if count == 0 {
        return;
    }
    let width = ui.available_width().max(1.0);
    let min_width = min_width.min(width);
    let columns = (((width + GAP) / (min_width + GAP)).floor() as usize).clamp(1, max_columns);
    let tile_width = (width - GAP * (columns - 1) as f32) / columns as f32;
    let rows = count.div_ceil(columns);
    let (area, _) = ui.allocate_exact_size(
        vec2(
            width,
            rows as f32 * height + rows.saturating_sub(1) as f32 * GAP,
        ),
        Sense::hover(),
    );
    for index in 0..count {
        let (row, column) = (index / columns, index % columns);
        let rect = Rect::from_min_size(
            pos2(
                area.left() + column as f32 * (tile_width + GAP),
                area.top() + row as f32 * (height + GAP),
            ),
            vec2(tile_width, height),
        );
        item(ui, index, rect);
    }
}

/// Section heading with an optional right-aligned quiet text link (such as "Clear").
/// Returns whether the trailing link was clicked.
pub fn section_heading(ui: &mut Ui, title: &str, trailing: Option<&str>) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(kit::text(
            title,
            size::HEADLINE,
            SEMIBOLD,
            theme::text_primary(),
        ));
        if let Some(action) = trailing {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let response = ui
                    .add(
                        egui::Label::new(
                            kit::text(action, size::CAPTION + 1.0, REGULAR, theme::text_secondary())
                                .underline(),
                        )
                        .sense(Sense::click()),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                let response = crate::ui::accessibility::label(response, action);
                clicked = response.clicked();
            });
        }
    });
    clicked
}

/// Measures the widest desk-layout card so neither English nor longer locales (including the
/// pseudo-locale) ever truncate titles or subtitles.
pub fn desk_min_width(ui: &Ui) -> f32 {
    let widest = DeskPreset::ALL
        .into_iter()
        .map(|preset| {
            let title_w = kit::galley(
                ui,
                preset.title(),
                size::BODY,
                SEMIBOLD,
                theme::text_primary(),
                f32::INFINITY,
            )
            .size()
            .x;
            let sub_w = kit::galley(
                ui,
                preset.subtitle(),
                size::CAPTION + 0.5,
                REGULAR,
                theme::text_secondary(),
                f32::INFINITY,
            )
            .size()
            .x;
            title_w.max(sub_w)
        })
        .fold(0.0_f32, f32::max);
    // Left inset (38) + text + gap (10) + chevron area (20).
    (widest + 70.0).max(236.0)
}

/// One curated Trading Desk starting layout card: bare icon, title, composition summary, chevron.
pub fn desk_card(ui: &mut Ui, rect: Rect, preset: DeskPreset) -> Response {
    let title = preset.title();
    let subtitle = preset.subtitle();
    let response = ui
        .interact(
            rect,
            Id::unique(("empty-desk", preset.id_salt())),
            Sense::click(),
        )
        .on_hover_text(subtitle)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::label(
        response,
        tr!("{layout}, {subtitle}", layout = title, subtitle = subtitle),
    );
    let hovered = response.hovered() || response.has_focus();
    surface(ui, rect, 8.0, hovered, false);

    let icon = match preset {
        DeskPreset::OptionsDesk => Icon::ChainLinked,
        DeskPreset::ActiveTrading => Icon::Screener,
        DeskPreset::FuturesMacro => Icon::Calendar,
        DeskPreset::MultiChartFocus => Icon::ChartGrid,
    };
    let icon_center = pos2(rect.left() + 20.0, rect.center().y);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(icon_center, Vec2::splat(15.0)),
        icon,
        if hovered {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    let chevron = Rect::from_center_size(
        pos2(rect.right() - 15.0, rect.center().y),
        Vec2::splat(10.0),
    );
    icons::paint(
        ui.painter(),
        chevron,
        Icon::ChevronRight,
        theme::text_tertiary(),
    );

    let left = rect.left() + 38.0;
    let max_width = (chevron.left() - left - 10.0).max(20.0);
    let name = kit::galley(
        ui,
        title,
        size::BODY,
        SEMIBOLD,
        theme::text_primary(),
        max_width,
    );
    let detail = kit::galley(
        ui,
        subtitle,
        size::CAPTION + 0.5,
        REGULAR,
        theme::text_secondary(),
        max_width,
    );
    let total_height = name.size().y + 2.0 + detail.size().y;
    let top = rect.center().y - total_height / 2.0;
    let name_height = name.size().y;
    ui.painter()
        .galley(pos2(left, top), name, theme::text_primary());
    ui.painter().galley(
        pos2(left, top + name_height + 2.0),
        detail,
        theme::text_secondary(),
    );
    response
}

/// One saved layout card: bare native grid icon, name, chart count / timeframe / preview tickers,
/// and a right chevron. No decorative thumbnails.
pub fn layout_card(ui: &mut Ui, rect: Rect, layout: &LayoutSummary) -> Response {
    let response = ui
        .interact(rect, Id::unique(("empty-layout", layout.id)), Sense::click())
        .on_hover_text(tr!("Open {layout}", layout = layout.name))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut subtitle = tr_n!(
        layout.chart_count,
        "{count} chart · {timeframe}",
        "{count} charts · {timeframe}",
        timeframe = &layout.timeframe
    );
    if !layout.previews.is_empty() {
        let symbols: Vec<String> = layout
            .previews
            .iter()
            .take(PREVIEW_LIMIT)
            .map(|(source, symbol)| source.display_symbol(symbol))
            .collect();
        subtitle.push_str(" · ");
        subtitle.push_str(&symbols.join(", "));
    }
    let response = crate::ui::accessibility::label(
        response,
        tr!(
            "{layout}, {subtitle}",
            layout = layout.name,
            subtitle = subtitle
        ),
    );
    let hovered = response.hovered() || response.has_focus();
    surface(ui, rect, 8.0, hovered, false);

    let icon_center = pos2(rect.left() + 20.0, rect.center().y);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(icon_center, Vec2::splat(15.0)),
        Icon::ChartGrid,
        if hovered {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
    );
    let chevron = Rect::from_center_size(
        pos2(rect.right() - 15.0, rect.center().y),
        Vec2::splat(10.0),
    );
    icons::paint(
        ui.painter(),
        chevron,
        Icon::ChevronRight,
        theme::text_tertiary(),
    );

    let left = rect.left() + 38.0;
    let max_width = (chevron.left() - left - 10.0).max(20.0);
    let name = kit::galley(
        ui,
        &layout.name,
        size::BODY,
        SEMIBOLD,
        theme::text_primary(),
        max_width,
    );
    let detail = kit::galley(
        ui,
        &subtitle,
        size::CAPTION + 0.5,
        REGULAR,
        theme::text_secondary(),
        max_width,
    );
    let total_height = name.size().y + 2.0 + detail.size().y;
    let top = rect.center().y - total_height / 2.0;
    let name_height = name.size().y;
    ui.painter()
        .galley(pos2(left, top), name, theme::text_primary());
    ui.painter().galley(
        pos2(left, top + name_height + 2.0),
        detail,
        theme::text_secondary(),
    );
    response
}

/// Compact empty note for the Saved layouts section when none have been saved yet.
pub fn empty_layouts_note(ui: &mut Ui, text: &str) {
    let width = ui.available_width().max(80.0);
    let text_width = (width - 52.0).max(40.0);
    let galley = kit::paragraph(
        ui,
        text,
        size::BODY,
        REGULAR,
        theme::text_secondary(),
        text_width,
    );
    let height = (galley.size().y + 20.0).max(40.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    surface(ui, rect, 8.0, false, false);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(15.0)),
        Icon::ChartGrid,
        theme::text_tertiary(),
    );
    ui.painter().galley(
        pos2(rect.left() + 38.0, rect.center().y - galley.size().y / 2.0),
        galley,
        theme::text_secondary(),
    );
}

/// Measures the widest tool tile so the tool grid adapts cleanly to every interface language
/// without truncating labels.
pub fn tool_min_width(ui: &Ui) -> f32 {
    let widest = LauncherTool::ALL
        .into_iter()
        .map(|tool| {
            kit::galley(
                ui,
                tool.title(),
                size::BODY,
                MEDIUM,
                theme::text_primary(),
                f32::INFINITY,
            )
            .size()
            .x
        })
        .fold(0.0_f32, f32::max);
    // Left inset (12) + icon (15) + gap (10) + label + right inset (14).
    (widest + 52.0).max(168.0)
}

/// One available tool button: small bare native icon + plain label, flat neutral surface.
pub fn tool_tile(ui: &mut Ui, rect: Rect, tool: LauncherTool, open: bool) -> Response {
    let title = tool.title();
    let response = ui
        .interact(
            rect,
            Id::unique(("empty-tool", tool.id_salt())),
            Sense::click(),
        )
        .on_hover_text(title)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::button(response, title, true);
    let hovered = response.hovered() || response.has_focus();
    surface(ui, rect, 8.0, hovered, open);

    let icon_color = if hovered || open {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), Vec2::splat(15.0)),
        tool.icon(),
        icon_color,
    );
    let left = rect.left() + 37.0;
    let label = kit::galley(
        ui,
        title,
        size::BODY,
        MEDIUM,
        theme::text_primary(),
        (rect.right() - left - 10.0).max(20.0),
    );
    ui.painter().galley(
        pos2(left, rect.center().y - label.size().y / 2.0),
        label,
        theme::text_primary(),
    );
    response
}

/// Compact recent-market chip: plain symbol and muted source label, no artwork or network fetch.
pub fn recent_chip(
    ui: &mut Ui,
    rect: Rect,
    index: usize,
    symbol: &str,
    full_symbol: &str,
    source: DataSource,
) -> Response {
    let source_name = source.name_beside(full_symbol);
    let response = ui
        .interact(rect, Id::unique(("empty-recent", index)), Sense::click())
        .on_hover_text(tr!("Add {market} to this tab", market = symbol))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::label(
        response,
        tr!("{market}, {subtitle}", market = symbol, subtitle = source_name),
    );
    let hovered = response.hovered() || response.has_focus();
    surface(ui, rect, 7.0, hovered, false);

    let left = rect.left() + 11.0;
    let right = rect.right() - 10.0;
    let available = (right - left).max(20.0);
    let source_galley = kit::galley(
        ui,
        source_name,
        size::CAPTION,
        REGULAR,
        theme::text_tertiary(),
        (available * 0.48).max(20.0),
    );
    let sym_max = (available - source_galley.size().x - 8.0).max(24.0);
    let sym_galley = kit::galley(
        ui,
        symbol,
        size::BODY,
        SEMIBOLD,
        theme::text_primary(),
        sym_max,
    );
    ui.painter().galley(
        pos2(left, rect.center().y - sym_galley.size().y / 2.0),
        sym_galley,
        theme::text_primary(),
    );
    let source_x = right - source_galley.size().x;
    ui.painter().galley(
        pos2(source_x, rect.center().y - source_galley.size().y / 2.0),
        source_galley,
        theme::text_tertiary(),
    );
    response
}

/// Quiet secondary footer button with a bare 13px native icon and plain label.
pub fn footer_action(ui: &mut Ui, id_salt: &str, icon: Icon, label: &str) -> Response {
    let galley = kit::galley(
        ui,
        label,
        size::CAPTION + 1.0,
        REGULAR,
        theme::text_secondary(),
        f32::INFINITY,
    );
    let width = 10.0 + 13.0 + 6.0 + galley.size().x + 10.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let response = ui
        .interact(rect, Id::unique(("empty-footer", id_salt)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::button(response, label, true);
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        ui.painter().rect_filled(rect, 6.0, theme::ink(10));
    }
    let color = if hovered {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 16.5, rect.center().y), Vec2::splat(13.0)),
        icon,
        color,
    );
    ui.painter().galley_with_override_text_color(
        pos2(rect.left() + 29.0, rect.center().y - galley.size().y / 2.0),
        galley,
        color,
    );
    response
}

/// Hairline divider across the launcher column.
pub fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, kit::hairline()),
    );
}
