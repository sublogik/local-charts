//! Folding is editor view state only. Keep the original source, every row and
//! every character position intact for undo, clipboard, diagnostics and Pine.
mod outline;
mod presentation;

use super::{
    EditorState, carets,
    multi_cursor::{Sel, Selections},
    text_hash,
};
use eframe::egui::{self, Key, Modifiers};
use outline::Outline;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::pine_studio) enum Operation {
    Fold,
    Unfold,
    FoldRecursive,
    UnfoldRecursive,
    FoldAll,
    UnfoldAll,
}

#[derive(Default)]
pub(super) struct Folds {
    outline: Outline,
    hash: Option<u64>,
    closed: BTreeSet<usize>,
    display: Option<presentation::Projection>,
}

impl Folds {
    fn sync(&mut self, source: &str, hash: u64) {
        if self.hash == Some(hash) {
            return;
        }
        let next = Outline::parse(source);
        if !self.closed.is_empty() {
            let remap = self.outline.remap(&next);
            self.closed = self
                .closed
                .iter()
                .filter_map(|&row| {
                    let header = remap(row)?;
                    // A changed scope is no longer the same block.
                    let range = next.block(header)?;
                    (range.len() == self.outline.ends[row] - row).then_some(header)
                })
                .collect();
        }
        self.outline = next;
        self.hash = Some(hash);
        self.display = None;
    }

    fn apply(&mut self, line: usize, op: Operation) {
        use Operation::*;
        let all = matches!(op, FoldAll | UnfoldAll);
        let recursive = all || matches!(op, FoldRecursive | UnfoldRecursive);
        let close = matches!(op, Fold | FoldAll | FoldRecursive);
        if op == UnfoldAll {
            *self = Self::default();
            return;
        }
        let range = if all {
            0..self.outline.starts.len()
        } else {
            let block = (0..=line)
                .rev()
                .filter_map(|h| self.outline.block(h))
                .find(|r| {
                    r.contains(&line) && (recursive || self.closed.contains(&r.start) != close)
                });
            let Some(block) = block else {
                return;
            };
            if recursive {
                block
            } else {
                block.start..block.start + 1
            }
        };
        for header in range {
            if close && self.outline.block(header).is_some() {
                self.closed.insert(header);
            } else if !close {
                self.closed.remove(&header);
            }
        }
        self.display = None;
    }

    fn cover(&self, line: usize) -> Option<usize> {
        self.closed
            .range(..line)
            .copied()
            .find(|&h| self.outline.ends[h] > line)
    }

    fn reveal(&mut self, line: usize) {
        let count = self.closed.len();
        self.closed
            .retain(|&h| h >= line || self.outline.ends[h] <= line);
        if count != self.closed.len() {
            self.display = None;
        }
    }

    pub(super) fn prepare(&mut self, ctx: &egui::Context, state: &mut EditorState, hash: u64) {
        if self.closed.is_empty() {
            return;
        }
        self.sync(&state.source, hash);
        for line in [state.scroll_to_line, state.reveal_stop]
            .into_iter()
            .flatten()
        {
            self.reveal(line);
        }
        let Some(selection) = carets::primary_sel(ctx, state.id) else {
            return;
        };
        let line = self.outline.line(selection.head);
        self.reveal(line);
        if !selection.is_empty() {
            self.reveal(self.outline.line(selection.anchor));
        }
        // F3, Go to Line and pointer navigation can move the cursor into a fold.
        // Normal Up/Down skip it, preserving the column where possible.
        if !selection.is_empty()
            || !state.carets.extra.is_empty()
            || !ctx.memory(|m| m.has_focus(state.id))
        {
            return;
        }
        let below = self
            .closed
            .contains(&line)
            .then(|| self.outline.ends[line])
            .filter(|&i| i < self.outline.starts.len());
        let above = line.checked_sub(1).and_then(|prev| self.cover(prev));
        let jump = ctx.input_mut(|i| {
            if let Some(next) = below
                && i.consume_key(Modifiers::NONE, Key::ArrowDown)
            {
                return Some(next);
            }
            if let Some(previous) = above
                && i.consume_key(Modifiers::NONE, Key::ArrowUp)
            {
                return Some(previous);
            }
            None
        });
        if let Some(row) = jump {
            let start = self.outline.starts[row];
            let end = self
                .outline
                .starts
                .get(row + 1)
                .map_or_else(|| state.source.chars().count(), |n| n.saturating_sub(1));
            let at = (start + selection.head.saturating_sub(self.outline.starts[line])).min(end);
            carets::write(ctx, state, &Selections::single(Sel::caret(at)));
        }
    }

    pub(super) fn finish(&mut self, ctx: &egui::Context, state: &EditorState) {
        // An ordinary edit inside a formerly hidden row must be visible at once.
        if !self.closed.is_empty()
            && let Some(sel) = carets::primary_sel(ctx, state.id)
        {
            let line = self.outline.line(sel.head);
            if self.cover(line).is_some() {
                self.reveal(line);
                ctx.request_repaint();
            }
        }
    }
}

pub(super) fn run(ctx: &egui::Context, state: &mut EditorState, at: usize, op: Operation) {
    let folds = &mut state.folds;
    if op == Operation::UnfoldAll {
        *folds = Folds::default();
    } else {
        folds.sync(&state.source, text_hash(&state.source));
        let line = folds.outline.line(at);
        folds.apply(line, op);
        let header = folds.cover(line).unwrap_or(line);
        if header != line
            || !state.carets.extra.is_empty()
            || carets::primary_sel(ctx, state.id).is_some_and(|s| !s.is_empty())
        {
            let at = if header == line {
                at
            } else {
                folds.outline.starts[header]
            };
            carets::write(ctx, state, &Selections::single(Sel::caret(at)));
        }
    }
    state.completion = None;
    state.select_to = None;
    ctx.request_repaint();
}

/// Fold handles occupy their own strip so a fold never toggles a breakpoint.
/// A script that never uses folding does no extra parsing on ordinary frames.
pub(super) fn gutter(
    ui: &mut egui::Ui,
    gutter: egui::Rect,
    rows: &super::GutterRows,
    state: &mut EditorState,
    look: &crate::ui::editor_appearance::Appearance,
    width: f32,
) {
    use crate::{
        i18n::tr,
        model::editor_theme::SurfaceColor,
        ui::{
            accessibility,
            icons::{self, Icon},
        },
    };
    let hover = ui.rect_contains_pointer(gutter);
    if !hover && state.folds.closed.is_empty() {
        return;
    }
    let folds = &mut state.folds;
    if hover {
        folds.sync(&state.source, text_hash(&state.source));
    }
    let first = rows.rows.partition_point(|(y, h)| y + h <= gutter.top());
    let mut click = None;
    for (index, &(y, h)) in rows.rows.iter().enumerate().skip(first) {
        if y >= gutter.bottom() {
            break;
        }
        if h <= 0.0 {
            continue;
        }
        let closed = folds.closed.contains(&index);
        if !closed && (!hover || folds.outline.block(index).is_none()) {
            continue;
        }
        let center = egui::pos2(gutter.right() - width / 2.0 - 1.0, y + h / 2.0);
        let hit = egui::Rect::from_center_size(center, egui::vec2(width, h)).intersect(gutter);
        let response = ui.interact(hit, state.id.with(("fold", index)), egui::Sense::click());
        let tip = if closed {
            tr!("Unfold block")
        } else {
            tr!("Fold block")
        };
        let response = accessibility::label(response, tip).on_hover_text(tip);
        let role = if closed || response.hovered() {
            SurfaceColor::LineNumberActive
        } else {
            SurfaceColor::LineNumber
        };
        icons::paint(
            &ui.painter().with_clip_rect(gutter),
            egui::Rect::from_center_size(center, egui::Vec2::splat(10.)),
            if closed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            },
            look.surface(role),
        );
        if response.clicked() {
            click = Some((index, closed));
        }
    }
    if let Some((line, closed)) = click {
        let cursor = carets::primary_sel(ui.ctx(), state.id);
        folds.apply(
            line,
            if closed {
                Operation::Unfold
            } else {
                Operation::Fold
            },
        );
        if cursor.is_some_and(|c| {
            folds.cover(folds.outline.line(c.head)).is_some()
                || folds.cover(folds.outline.line(c.anchor)).is_some()
        }) {
            let at = folds.outline.starts[line];
            carets::write(ui.ctx(), state, &Selections::single(Sel::caret(at)));
        }
        ui.memory_mut(|m| m.request_focus(state.id));
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::super::navigation_tests::{Harness, cmd, key};
    use super::*;

    const CODE: &str = "f(x) =>\n    if x\n        plot(close)\n    x\nplot(open)\n";
    #[test]
    fn folding_moves_the_caret_and_vertical_navigation_skips_closed_bodies() {
        let mut h = Harness::new(CODE);
        let child = h.index(2, 9);
        h.place(child, child);
        h.frame(vec![key(Key::OpenBracket, cmd() | Modifiers::SHIFT)]);
        assert_eq!(h.primary(), (h.index(1, 0), h.index(1, 0)));
        assert!(h.state.folds.closed.contains(&1));
        h.frame(vec![key(Key::ArrowDown, Modifiers::NONE)]);
        assert_eq!(h.primary(), (h.index(3, 0), h.index(3, 0)));
        h.frame(vec![key(Key::ArrowUp, Modifiers::NONE)]);
        assert_eq!(h.primary(), (h.index(1, 0), h.index(1, 0)));
        h.frame(vec![key(Key::CloseBracket, cmd() | Modifiers::SHIFT)]);
        assert!(h.state.folds.closed.is_empty());
        assert_eq!(h.state.source, CODE);
        assert!(!h.state.is_dirty());
        assert!(!h.state.has_pending_draft());
    }

    #[test]
    fn selecting_across_folds_keeps_original_text_and_revealing_a_hit_opens_every_parent() {
        let mut h = Harness::new(CODE);
        run(&h.ctx, &mut h.state, 0, Operation::FoldAll);
        h.frame(Vec::new());
        assert_eq!(h.state.folds.closed.len(), 2);
        h.place(0, CODE.chars().count());
        assert_eq!(h.primary(), (0, CODE.chars().count()));
        assert_eq!(h.state.folds.closed.len(), 2);
        let child = h.index(2, 13);
        h.state.select_to = Some(child..child + 5);
        h.frame(Vec::new());
        assert!(h.state.folds.closed.is_empty());
        assert_eq!(h.primary(), (child, child + 5));
        assert_eq!(h.state.source, CODE);
    }

    #[test]
    fn recursive_fold_and_edits_keep_only_unchanged_blocks_closed() {
        let mut folds = Folds::default();
        folds.sync(CODE, text_hash(CODE));
        folds.apply(0, Operation::FoldRecursive);
        assert_eq!(folds.closed.len(), 2);
        folds.apply(0, Operation::Unfold);
        assert_eq!(folds.closed, BTreeSet::from([1]));
        let next = format!("// 😀\n{CODE}");
        folds.sync(&next, text_hash(&next));
        assert_eq!(folds.closed, BTreeSet::from([2]));
        let next = next.replace("close", "high");
        folds.sync(&next, text_hash(&next));
        assert!(folds.closed.is_empty());
        folds.apply(1, Operation::FoldAll);
        folds.apply(1, Operation::UnfoldRecursive);
        assert!(folds.closed.is_empty());
    }
}
