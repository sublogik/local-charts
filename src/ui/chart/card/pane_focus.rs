//! Temporary pane focus. Full-size and collapsed price views leave the user's
//! individual script heights intact, including in a saved layout.
use super::*;
use crate::model::chart::canvas::{COLLAPSED_PANE_HEIGHT, PaneHeights, split_panes};

#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
pub(super) enum PaneFocus {
    #[default]
    Normal,
    Script(u64),
    Price,
    Indicators,
}

impl PaneFocus {
    pub(super) fn script(self) -> Option<u64> {
        if let Self::Script(id) = self {
            Some(id)
        } else {
            None
        }
    }

    pub(super) fn heights(self, total: f32, panes: &mut [PaneSpec], kept: f32) -> PaneHeights {
        if self == Self::Price {
            for pane in panes.iter_mut() {
                pane.collapsed = true;
            }
        }
        let mut split = split_panes(total, panes, self.script(), kept);
        if self != Self::Indicators || !panes.iter().any(|pane| !pane.collapsed) {
            return split;
        }
        // Reuse the normal split's proportions for the extra room. Leave a title
        // strip above the time axis so the user can restore the main pane there.
        let extra = split.main - kept - COLLAPSED_PANE_HEIGHT;
        let weight: f32 = panes
            .iter()
            .zip(&split.panes)
            .filter(|(p, _)| !p.collapsed)
            .map(|(_, h)| *h)
            .sum();
        if extra <= 0.0 || weight <= 0.0 {
            return split;
        }
        let mut cumulative = 0.0;
        let mut used = 0.0;
        for (spec, height) in panes.iter().zip(&mut split.panes) {
            if !spec.collapsed {
                cumulative += *height;
                let edge = (extra * cumulative / weight).round();
                *height += edge - used;
                used = edge;
            }
        }
        split.main -= used;
        split.main_collapsed = true;
        split
    }
}

/// What a double click asks of the panes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Focusing {
    Pane(u64, PaneAction),
    Restore,
    To(PaneFocus),
}

impl ChartCard {
    /// What this frame's double click means for the panes, if it is on one. It is only carried
    /// out ([`Self::focus_pane`]) once the frame is painted and no indicator was under it.
    pub(super) fn pane_double_click(
        &self,
        ui: &egui::Ui,
        response: &Response,
        layout: &frame::FrameLayout<'_>,
    ) -> Option<Focusing> {
        if layout.pane_specs.is_empty() || !response.double_clicked() {
            return None;
        }
        let at = response.interact_pointer_pos()?;
        let modifiers = ui.input(|input| input.modifiers);
        if modifiers.alt || modifiers.shift || !layout.plot.x_range().contains(at.x) {
            return None;
        }
        let collapse = modifiers.command;
        if let Some(index) = layout.pane_rects.iter().position(|rect| rect.contains(at)) {
            let pane = layout.pane_specs[index];
            let action = if collapse {
                PaneAction::ToggleCollapse
            } else {
                PaneAction::ToggleMaximize
            };
            Some(Focusing::Pane(pane.id, action))
        } else if layout.heights.main_collapsed && at.y <= layout.plot.bottom() {
            Some(Focusing::Restore)
        } else if layout.plot.contains(at) {
            Some(Focusing::To(match (self.pane_focus, collapse) {
                (PaneFocus::Price, false) => PaneFocus::Normal,
                (_, false) => PaneFocus::Price,
                (_, true) if layout.pane_specs.iter().any(|p| !p.collapsed) => {
                    PaneFocus::Indicators
                }
                _ => PaneFocus::Normal,
            }))
        } else {
            None
        }
    }

    pub(super) fn focus_pane(&mut self, focusing: Focusing) {
        match focusing {
            Focusing::Pane(id, action) => self.apply_pane_action(id, action),
            Focusing::Restore => self.restore_panes(),
            Focusing::To(focus) => self.pane_focus = focus,
        }
    }
}
