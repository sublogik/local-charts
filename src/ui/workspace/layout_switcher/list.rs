//! A virtual list. Selection follows the saved id, including across a reordering.
//! A check identifies the open layout independently of the highlighted preview.

use super::{Action, Input, State, controls, label, preview, summary};
use crate::i18n::tr;
use crate::model::LayoutPreview;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, REGULAR, SEMIBOLD, focus, size};
use crate::ui::{accessibility, shortcut, theme};
use eframe::egui::{self, Rect, Sense, StrokeKind, Ui, Vec2, pos2, vec2};

impl State {
    pub(super) fn list(&mut self, ui: &mut Ui, area: Rect, input: &Input<'_>) -> Option<Action> {
        let rows = input.layouts;
        let compact = area.width() < 244.;
        let inset = if compact { 12. } else { 22. };
        let head = Rect::from_min_size(
            area.min + vec2(inset, 0.),
            vec2(area.width() - 2. * inset, 42.),
        );
        let count = kit::galley(
            ui,
            &rows.len().to_string(),
            size::CALLOUT,
            REGULAR,
            theme::text_secondary(),
            head.width(),
        );
        let at = pos2(
            head.right() - count.size().x,
            head.center().y - count.size().y / 2.,
        );
        ui.painter().galley(at, count, theme::text_secondary());
        label(
            ui,
            Rect::from_min_max(head.min, pos2(at.x - 5., head.bottom())),
            if self.templates {
                tr!("Templates")
            } else {
                tr!("Saved layouts")
            },
            size::CALLOUT,
            REGULAR,
            theme::text_secondary(),
        );

        let area = Rect::from_min_max(
            pos2(area.left() + 8., head.bottom()),
            area.max - vec2(6., 42.),
        );
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(area));
        body.spacing_mut().item_spacing.y = 0.;
        kit::scroll::keep_bars_visible(&mut body);
        let height = if compact { 56. } else { 70. };
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("saved-layouts", self.templates))
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reveal)
            && let Some(index) = rows.iter().position(|row| self.selected == Some(row.id))
        {
            let top = height * index as f32;
            let offset = self
                .offset
                .min(top)
                .max(top + height - area.height())
                .max(0.);
            scroll = scroll.vertical_scroll_offset(offset);
        }
        let mut action = None;
        let shown = scroll.show_rows(&mut body, height, rows.len(), |ui, visible| {
            for row in &rows[visible] {
                let (_, slot) = ui.allocate_space(vec2(ui.available_width(), height));
                let rect = slot.shrink2(vec2(3., 3.));
                let selected = Some(row.id) == self.selected;
                let response = paint_row(ui, rect, row, selected, Some(row.id) == input.active);
                // A focused row owns Return, so the sheet's default button does
                // not see it. A pointer click or Space still only previews.
                if response.has_focus()
                    && selected
                    && self.copy.is_none()
                    && !focus::any_menu_open(ui.ctx())
                    && ui.input_mut(|i| shortcut::OPEN_ROW.consume_once(i))
                {
                    action = Some(Action::Open(row.id));
                } else if response.clicked() || (self.copy.is_none() && response.gained_focus()) {
                    // Tabbing past the list while naming a copy must keep the
                    // draft and its source. Choosing a row leaves the editor.
                    self.select(row.id);
                }
            }
        });
        self.offset = shown.state.clamped_offset().y;
        kit::scroll::fade_page(&body, &shown, theme::chrome());
        action
    }

    pub(super) fn manage(&self, ui: &mut Ui, area: Rect, row: &LayoutPreview) -> Option<Action> {
        let rename = tr!("Rename");
        let delete = tr!("Delete");
        let w = controls::tool_width(ui, rename);
        let d = controls::tool_width(ui, delete);
        let compact = w + d + 32. > area.width();
        let mut next = area.left() + 10.;
        let mut slot = |width| {
            let width = if compact { 34. } else { width };
            let rect = Rect::from_min_size(pos2(next, area.bottom() - 39.), vec2(width, 36.));
            next += width + 16.;
            rect
        };
        if !self.templates
            && controls::tool(ui, slot(w), "rename", Icon::Pencil, rename, true).clicked()
        {
            return Some(Action::Rename(row.id, row.name.clone()));
        }
        if controls::tool(ui, slot(d), "delete", Icon::Trash, delete, true)
            .on_hover_text(if self.templates {
                delete
            } else {
                tr!("Delete this layout")
            })
            .clicked()
        {
            return Some(Action::Delete(row.id));
        }
        None
    }
}

fn paint_row(
    ui: &mut Ui,
    rect: Rect,
    row: &LayoutPreview,
    selected: bool,
    current: bool,
) -> egui::Response {
    let mut timeframes = Vec::new();
    for pane in row.panes.iter().filter_map(|pane| pane.market()) {
        if !timeframes.contains(&pane.timeframe) {
            timeframes.push(pane.timeframe);
        }
    }
    let intervals = timeframes
        .into_iter()
        .map(|tf| tf.label())
        .collect::<Vec<_>>()
        .join(", ");
    let subtitle = summary(row, &intervals);
    let name = tr!(
        "{layout}, {subtitle}",
        layout = row.name,
        subtitle = subtitle
    );
    let response = ui.interact(rect, ui.scope_id().with(("layout", row.id)), Sense::click());
    let response =
        accessibility::selected_as(response, egui::Role::RadioButton, name.clone(), selected)
            .on_hover_text(name);
    if selected {
        ui.painter().rect(
            rect,
            7.,
            theme::selected_tint(response.hovered()),
            theme::selected_stroke(),
            StrokeKind::Inside,
        );
    } else if response.hovered() {
        ui.painter().rect_filled(rect, 7., theme::ink(14));
    }
    if response.has_focus() {
        focus::paint_ring(ui.painter(), rect, 7.);
    }
    let small = rect.width() < 205.;
    let center = rect.center().y;
    let thumb = if small {
        vec2(28., 21.)
    } else {
        vec2(40., 28.)
    };
    let thumb = Rect::from_min_size(
        pos2(
            rect.left() + if small { 7. } else { 13. },
            center - thumb.y / 2.,
        ),
        thumb,
    );
    preview::outline(ui, thumb, row);
    let left = thumb.right() + if small { 8. } else { 14. };
    let right = rect.right() - if current { 30. } else { 8. };
    let line = |y| Rect::from_min_size(pos2(left, center + y - 10.), vec2(right - left, 20.));
    label(
        ui,
        line(-10.),
        &row.name,
        size::BODY,
        SEMIBOLD,
        theme::text_primary(),
    );
    label(
        ui,
        line(10.),
        &subtitle,
        size::SUBHEADLINE + 0.5,
        REGULAR,
        theme::text_secondary(),
    );
    if current {
        let tick = Rect::from_center_size(pos2(rect.right() - 20., center), Vec2::splat(16.));
        icons::paint(ui.painter(), tick, Icon::Check, theme::text_primary());
    }
    response
}
