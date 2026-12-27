//! Editor-only keys. A change goes through the same Undoer as the menus, and
//! no command consumes input meant for a search, rename or other text field.
use super::{
    EditorState, apply_undoable, carets,
    edit_ops::{self, Context, lines},
    multi_cursor::{self, Cell, Sel, Selections},
    text_hash,
};
use eframe::egui::{self, Event, Key};
use std::{collections::VecDeque, ops::Range};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::pine_studio) enum Command {
    Folding(super::folding::Operation),
    AddComment,
    RemoveComment,
    Trim,
    NextInstead,
    DeleteLine,
    DeleteEnd,
    InsertAbove,
    Indent,
    Outdent,
    Bracket,
    CopyLine,
    CutLine,
    SelectLine,
    SelectWord,
    LineEnds,
    Expand,
    Shrink,
    UndoCursor,
    Column(Key),
    Scroll(Key),
    ShowParameters,
}

#[derive(Default)]
pub(super) struct Keyboard {
    pub(super) pending: Option<Command>,
    pub(super) scroll: Option<f32>,
    selection_hash: u64,
    history: VecDeque<Selections>,
    expansion: Vec<(Range<usize>, Range<usize>)>,
    column: Option<(Cell, Cell, Selections)>,
}

/// Preserve a selection while the palette's search field owns the keyboard.
/// A refreshed file invalidates the menu and its selection together.
pub(in crate::pine_studio) struct Bookmark {
    id: egui::Id,
    hash: u64,
    selections: Selections,
}

impl Bookmark {
    pub(in crate::pine_studio) fn capture(ctx: &egui::Context, state: &EditorState) -> Self {
        let primary = carets::primary_sel(ctx, state.id).unwrap_or(Sel::caret(0));
        Self {
            id: state.id,
            hash: text_hash(&state.source),
            selections: Selections::with_extras(primary, &state.carets.extra),
        }
    }

    pub(in crate::pine_studio) fn restore(
        self,
        ctx: &egui::Context,
        state: &mut EditorState,
    ) -> bool {
        if self.id != state.id || self.hash != text_hash(&state.source) {
            return false;
        }
        carets::write(ctx, state, &self.selections);
        ctx.memory_mut(|m| m.request_focus(self.id));
        true
    }
}

impl EditorState {
    pub(in crate::pine_studio) fn key_command(&mut self, command: Command) {
        self.keys.pending = Some(command);
    }
}

/// Record complete, settled cursor moves only. The text edit's own undo history
/// remains the only place text changes can be undone.
pub(super) fn record(ctx: &egui::Context, state: &mut EditorState) {
    if !ctx.memory(|m| m.has_focus(state.id)) || ctx.input(|i| i.pointer.any_down()) {
        return;
    }
    let Some(primary) = carets::primary_sel(ctx, state.id) else {
        return;
    };
    // The diff snapshot was refreshed immediately before this call. Do not
    // rescan the script or allocate selections for idle cursor blink frames.
    let Some(((hash, _), _)) = state.diff.as_ref() else {
        return;
    };
    let hash = *hash;
    let keys = &mut state.keys;
    if keys.selection_hash == hash
        && state.carets.extra.is_empty()
        && keys
            .history
            .back()
            .is_some_and(|last| last.sels.len() == 1 && last.primary_sel() == primary)
    {
        return;
    }
    let current = Selections::with_extras(primary, &state.carets.extra);
    if keys.selection_hash != hash || current.sels.len() > 512 {
        keys.history.clear();
        keys.expansion.clear();
        keys.column = None;
        keys.selection_hash = hash;
    }
    if keys.history.back() != Some(&current) && current.sels.len() <= 512 {
        if keys.history.len() == 32 {
            keys.history.pop_front();
        }
        keys.history.push_back(current);
    }
}

fn decode(event: &Event, single_empty: bool) -> Option<Command> {
    use Command::*;
    let Event::Key {
        key,
        physical_key,
        pressed: true,
        modifiers: m,
        ..
    } = event
    else {
        return match event {
            Event::Copy if single_empty => Some(CopyLine),
            Event::Cut if single_empty => Some(CutLine),
            _ => None,
        };
    };
    let key = match physical_key {
        Some(k @ (Key::Backslash | Key::OpenBracket | Key::CloseBracket)) if m.command => *k,
        _ => *key,
    };
    Some(match (m.command, m.alt, m.shift, key) {
        (true, false, true, Key::OpenBracket | Key::OpenCurlyBracket) => {
            Folding(super::folding::Operation::Fold)
        }
        (true, false, true, Key::CloseBracket | Key::CloseCurlyBracket) => {
            Folding(super::folding::Operation::Unfold)
        }
        (true, false, true, Key::K) => DeleteLine,
        (false, true, false, Key::Delete) => DeleteEnd,
        (true, false, true, Key::Enter) => InsertAbove,
        (true, false, false, Key::OpenBracket) => Outdent,
        (true, false, false, Key::CloseBracket) => Indent,
        (true, false, true, Key::Backslash | Key::Pipe) => Bracket,
        (true, false, false, Key::L) if !crate::ui::shortcut::is_mac() => SelectLine,
        (true, false, true, Key::Space) => ShowParameters,
        (true, false, false, Key::F2) => SelectWord,
        (false, true, true, Key::I) => LineEnds,
        (false, true, true, Key::ArrowRight) => Expand,
        (false, true, true, Key::ArrowLeft) => Shrink,
        (true, false, false, Key::U) => UndoCursor,
        (
            true,
            true,
            true,
            Key::ArrowLeft
            | Key::ArrowRight
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::PageUp
            | Key::PageDown,
        ) => Column(key),
        (true, false, false, Key::ArrowUp | Key::ArrowDown) if !crate::ui::shortcut::is_mac() => {
            Scroll(key)
        }
        (false, true, false, Key::PageUp | Key::PageDown) => Scroll(key),
        _ => return None,
    })
}

pub(super) fn apply(
    ctx: &egui::Context,
    state: &mut EditorState,
    height: f32,
    font: &super::EditorFont,
) -> bool {
    let mut commands = Vec::new();
    if let Some(command) = state.keys.pending.take() {
        commands.push(command);
        ctx.memory_mut(|m| m.request_focus(state.id));
    }
    if !ctx.memory(|m| m.has_focus(state.id)) {
        return false;
    }
    let primary = carets::primary_sel(ctx, state.id).unwrap_or(Sel::caret(0));
    let single_empty = primary.is_empty() && state.carets.extra.is_empty();
    ctx.input_mut(|i| {
        i.events.retain(|event| {
            if let Some(command) = decode(event, single_empty) {
                commands.push(command);
                return false;
            }
            true
        })
    });
    if commands.is_empty() {
        return false;
    }
    let line_height = font.line_height_points().unwrap_or_else(|| {
        let code = font.code(ctx);
        ctx.fonts_mut(|fonts| fonts.row_height(&code))
    });
    let mut changed = false;
    for command in commands {
        changed |= run(ctx, state, command, height, line_height);
    }
    changed
}

fn run(
    ctx: &egui::Context,
    state: &mut EditorState,
    op: Command,
    height: f32,
    line_height: f32,
) -> bool {
    use Command::*;
    let primary = carets::primary_sel(ctx, state.id).unwrap_or(Sel::caret(0));
    let selections = Selections::with_extras(primary, &state.carets.extra);
    let text = &state.source;
    let range = primary.range();
    let context = || Context::new(text, range.clone());
    let page_lines = ((height / line_height).floor() as usize)
        .saturating_sub(1)
        .max(1);
    let mut select = None;
    let mut edit = None;
    if !matches!(op, Column(_)) {
        state.keys.column = None;
    }
    match op {
        Folding(op) => super::folding::run(ctx, state, primary.head, op),
        CopyLine | CutLine => {
            let context = context();
            ctx.copy_text(lines::copy_line(&context));
            if op == CutLine {
                edit = Some(lines::delete_line(&context));
            }
        }
        DeleteLine => edit = Some(lines::delete_line(&context())),
        DeleteEnd => edit = lines::delete_end(&context()),
        InsertAbove => edit = Some(lines::insert_above(&context())),
        Indent => edit = lines::indent_lines(&context()),
        Outdent => edit = edit_ops::outdent(&context()),
        AddComment | RemoveComment => {
            edit = edit_ops::set_comment(&context(), Some(op == AddComment))
        }
        Trim => edit = lines::trim(&context()),
        Bracket => {
            select = lines::matching_bracket(&context())
                .map(|index| Selections::single(Sel::caret(index)))
        }
        SelectLine => {
            let line = lines::line(&context());
            select = Some(Selections::single(Sel::new(line.start, line.end)));
        }
        SelectWord => {
            select =
                multi_cursor::select_all_matches(text, &Selections::single(Sel::caret(range.start)))
        }
        NextInstead => select = multi_cursor::move_next_match(text, &selections),
        LineEnds => select = Some(multi_cursor::at_line_ends(text, &selections)),
        Expand => {
            if let Some(bigger) = lines::expand(&context()) {
                if state
                    .keys
                    .expansion
                    .last()
                    .is_some_and(|(_, last)| *last != range)
                {
                    state.keys.expansion.clear();
                }
                state.keys.expansion.push((range, bigger.clone()));
                select = Some(Selections::single(Sel::new(bigger.start, bigger.end)));
            }
        }
        Shrink => {
            if let Some((before, after)) = state.keys.expansion.pop()
                && after == range
            {
                select = Some(Selections::single(Sel::new(before.start, before.end)));
            }
        }
        UndoCursor => {
            if state.keys.selection_hash == text_hash(text) {
                let history = &mut state.keys.history;
                if history.len() > 1 && history.back() == Some(&selections) {
                    history.pop_back();
                }
                select = history.back().cloned();
            }
        }
        Column(key) => {
            let prior = state
                .keys
                .column
                .take()
                .filter(|(_, _, last)| last == &selections);
            let (anchor, mut head) = prior.map(|(a, h, _)| (a, h)).unwrap_or_else(|| {
                (
                    multi_cursor::cell_of(text, primary.anchor),
                    multi_cursor::cell_of(text, primary.head),
                )
            });
            let last = text.bytes().filter(|byte| *byte == b'\n').count();
            match key {
                Key::ArrowUp => head.line = head.line.saturating_sub(1),
                Key::ArrowDown => head.line = (head.line + 1).min(last),
                Key::ArrowLeft => head.column = head.column.saturating_sub(1),
                Key::ArrowRight => head.column += 1,
                Key::PageUp => head.line = head.line.saturating_sub(page_lines),
                Key::PageDown => head.line = (head.line + page_lines).min(last),
                _ => {}
            }
            let selected = multi_cursor::column_select(text, anchor, head);
            state.keys.column = Some((anchor, head, selected.clone()));
            select = Some(selected);
        }
        Scroll(key) => {
            let lines = match key {
                Key::PageUp => -(page_lines as f32),
                Key::PageDown => page_lines as f32,
                Key::ArrowUp => -1.0,
                _ => 1.0,
            };
            let current = state.keys.scroll.unwrap_or(state.scroll_y);
            state.keys.scroll = Some((current + lines * line_height).max(0.0));
            ctx.request_repaint();
        }
        ShowParameters => {
            state.completion = None;
            state.completion_wanted = false;
            state.completion_explicit = false;
            state.caret_seen = None;
            ctx.request_repaint();
        }
    }
    if let Some(edit) = edit {
        state.carets.clear();
        apply_undoable(ctx, state, &edit);
        return true;
    }
    if let Some(selections) = select {
        state.select_to = None;
        carets::write(ctx, state, &selections);
    }
    false
}
