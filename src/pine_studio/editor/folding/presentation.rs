//! Zero-height rows keep egui's source cursor and selection positions intact.
//! In particular, a selection crossing a fold still copies the entire block.
use super::Folds;
use eframe::egui::{Galley, Rect, Vec2};
use std::sync::{Arc, Weak};

pub(super) struct Projection {
    original: Weak<Galley>,
    displayed: Arc<Galley>,
}

impl Folds {
    pub(in crate::pine_studio::editor) fn project(
        &mut self,
        source: &str,
        hash: u64,
        original: Arc<Galley>,
    ) -> Arc<Galley> {
        if self.closed.is_empty() {
            return original;
        }
        self.sync(source, hash);
        if self.closed.is_empty() || self.outline.starts.len() != original.rows.len() {
            return original;
        }
        if let Some(previous) = &self.display
            && previous.original.as_ptr() == Arc::as_ptr(&original)
        {
            return Arc::clone(&previous.displayed);
        }
        let mut result = (*original).clone();
        let mut hide_until = 0;
        let mut removed = 0.0_f32;
        let mut width = 0.0_f32;
        result.mesh_bounds = Rect::NOTHING;
        result.num_indices = 0;
        result.num_vertices = 0;
        for (line, row) in result.rows.iter_mut().enumerate() {
            row.pos.y -= removed;
            if line < hide_until {
                removed += row.row.size.y;
                let row = Arc::make_mut(&mut row.row);
                row.size = Vec2::ZERO;
                row.visuals.mesh = Default::default();
                row.visuals.mesh_bounds = Rect::NOTHING;
                row.visuals.glyph_index_start = 0;
                row.visuals.glyph_vertex_range = 0..0;
                // The selection painter uses these offsets even for empty meshes.
                for glyph in &mut row.glyphs {
                    glyph.first_vertex = 0;
                }
                continue;
            }
            if self.closed.contains(&line) {
                hide_until = self.outline.ends[line];
            }
            result.mesh_bounds = result
                .mesh_bounds
                .union(row.row.visuals.mesh_bounds.translate(row.pos.to_vec2()));
            result.num_vertices += row.row.visuals.mesh.vertices.len();
            result.num_indices += row.row.visuals.mesh.indices.len();
            width = width.max(row.pos.x + row.row.size.x);
        }
        result.rect.max.y -= removed;
        result.rect.max.x = result.rect.min.x + width;
        let displayed = Arc::new(result);
        self.display = Some(Projection {
            original: Arc::downgrade(&original),
            displayed: Arc::clone(&displayed),
        });
        displayed
    }
}
