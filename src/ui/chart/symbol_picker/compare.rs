//! The compare card shares the row snapshots and plots on one clock. Each row uses
//! the reference of its own displayed change. Hidden overlays don't request prices.

use super::cells::{Figures, band, heading, label, market, paint, right, slice};
use super::{Env, InstrumentId, Item, Rows, SymbolPicker, graph, list, offer};
use crate::i18n::tr;
use crate::model::watchlist::quote::{ChangeBasis, Freshness};
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{
    self, Align, Color32, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

struct Series {
    title: String,
    role: Role,
    color: Color32,
    figures: Figures,
}

#[derive(PartialEq)]
enum Role {
    Main,
    Existing,
    Preview,
}

pub(super) fn removal(env: &Env, hit: &super::SearchResult) -> Option<InstrumentId> {
    let id = market(hit);
    env.overlaid
        .iter()
        .skip(1)
        .find(|o| o.is_same_market(&id))
        .cloned()
}

impl SymbolPicker {
    pub(crate) fn set_overlay_styles(&mut self, lines: &[crate::model::overlay::ChartOverlay]) {
        if self.mode == super::PickMode::Compare && self.overlay_styles != lines {
            self.overlay_styles = lines.to_vec();
        }
    }

    pub(super) fn compare_header(&mut self, ui: &mut Ui, width: f32, rows: &Rows, env: &Env) {
        let Some(main) = env.overlaid.first() else {
            return;
        };
        let (area, _) = ui.allocate_exact_size(vec2(width, 183.), Sense::hover());
        let r = band(area, 7., 176.);
        ui.painter().rect(
            r,
            10.,
            theme::background(),
            Stroke::new(1., theme::ink(36)),
            StrokeKind::Inside,
        );
        let split = (r.width() * 0.40).max(316.);
        let title = env
            .replacing
            .map(str::to_owned)
            .unwrap_or_else(|| main.source.display_symbol(&main.symbol));
        paint(
            ui,
            band(slice(r, 20., split - 20.), 10., 39.),
            &tr!("Compare with {market}", market = title.as_str()),
            17.,
            kit::SEMIBOLD,
            theme::text_primary(),
            Align::Min,
        );
        let preview = rows
            .get(self.highlight)
            .and_then(Item::market)
            .filter(|hit| !offer::overlaid(env, hit));
        let mut series = vec![Series {
            title,
            role: Role::Main,
            color: theme::text_primary(),
            figures: self.figures(ui, main.clone(), true),
        }];
        // Keep the primary and the newest additions in the four legend slots, as well
        // as the cursor. Only those shown belong in this preview's demand.
        let room = 3 - usize::from(preview.is_some());
        let overlays = env
            .overlaid
            .iter()
            .skip(1)
            .filter_map(|id| {
                let detail = self.overlay_styles.iter().find(|o| o.instrument == *id);
                (!detail.is_some_and(|d| !d.visible)).then(|| (id, detail.cloned()))
            })
            .rev()
            .take(room)
            .collect::<Vec<_>>();
        for (id, detail) in overlays.into_iter().rev() {
            let title = detail.as_ref().map_or_else(
                || id.source.display_symbol(&id.symbol),
                |overlay| overlay.name(),
            );
            let color = detail.map_or_else(theme::text_secondary, |overlay| {
                let c = overlay.color;
                Color32::from_rgb(c.r, c.g, c.b)
            });
            series.push(Series {
                title,
                role: Role::Existing,
                color,
                figures: self.figures(ui, id.clone(), true),
            });
        }
        if let Some(hit) = preview {
            let figures = self.figures(ui, market(hit), true);
            series.push(Series {
                title: list::name(hit).to_owned(),
                role: Role::Preview,
                color: figures.color,
                figures,
            });
        }
        for (i, s) in series.iter().enumerate() {
            let y = 43. + i as f32 * 29.;
            let row = band(slice(r, 20., split - 20.), y, y + 28.);
            if s.legend(ui, row) {
                self.remove_overlay = Some(s.figures.id.clone());
            }
        }
        let chart = slice(r, split + 8., r.width() - 20.);
        let mut basis = None;
        let mut mixed = false;
        let lines = series
            .iter()
            .filter_map(|s| {
                let (kind, reference) = graph::reference(&s.figures)?;
                mixed |= basis.is_some_and(|old| old != kind);
                basis = Some(kind);
                Some(graph::Line {
                    bars: s.figures.bars.as_deref()?,
                    previous: Some(reference),
                    color: s.color,
                    dashed: s.role == Role::Preview,
                })
            })
            .collect::<Vec<_>>();
        let description = if mixed {
            tr!("Change %")
        } else {
            basis.map_or(tr!("Change %"), ChangeBasis::label)
        };
        right(ui, band(chart, 11., 35.), description);
        if !lines.is_empty() {
            graph::plot(ui, band(chart, 40., 161.), &lines, None);
        } else if series.iter().all(|s| s.figures.bars.is_some()) {
            label(ui, band(chart, 40., 161.), tr!("No chart for this market"));
        }
    }
}

impl Series {
    fn legend(&self, ui: &mut Ui, r: Rect) -> bool {
        let line = [r.left_center(), r.left_center() + vec2(22., 0.)];
        let stroke = Stroke::new(2., self.color);
        if self.role == Role::Preview {
            ui.painter()
                .extend(Shape::dashed_line(&line, stroke, 4., 2.5));
        } else {
            ui.painter().line_segment(line, stroke);
        }
        let f = &self.figures;
        let w = r.width();
        let role = match self.role {
            Role::Main => tr!("Main"),
            Role::Existing => tr!("On chart"),
            Role::Preview => tr!("Preview"),
        };
        heading(ui, slice(r, 36., w * 0.36 - 3.), &self.title);
        label(
            ui,
            slice(r, w * 0.36, w * 0.66),
            if f.status == Freshness::Live {
                role
            } else {
                f.note()
            },
        );
        f.percent(ui, slice(r, w * 0.66, w - 37.), 13.);
        let info = format!(
            "{} · {} · {}\n{}",
            role,
            f.id.source.name_beside(&f.id.symbol),
            f.status.label(),
            f.quote
                .as_ref()
                .and_then(|q| q.change_basis)
                .map_or("", ChangeBasis::label)
        );
        ui.interact(
            slice(r, 0., w - 34.),
            ui.scope_id().with(("preview", &f.id.key())),
            Sense::hover(),
        )
        .on_hover_text(info);
        if self.role != Role::Existing {
            return false;
        }
        let button = Rect::from_center_size(pos2(r.right() - 13., r.center().y), Vec2::splat(26.));
        let response = ui.interact(
            button,
            egui::Id::unique("symbol_picker_remove_overlay").with(f.id.key()),
            Sense::click(),
        );
        let response = crate::ui::accessibility::label(response, tr!("Remove from chart"))
            .on_hover_text(tr!("Remove from chart"));
        icons::paint(
            ui.painter(),
            button.shrink(6.),
            Icon::Xmark,
            if response.hovered() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        );
        response.clicked()
    }
}
