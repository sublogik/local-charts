//! The editor's find bar: Find (⌘F / Ctrl+F) opens it above the code, Find Next / Previous step
//! through the matches, Esc closes it. Ctrl+H expands Replace, Ctrl+G goes to a line.
mod search;
use crate::model::pine::logs_view::SearchOptions;
use crate::ui::{accessibility, kit};
use eframe::egui::{self, Align2, FontId, Sense};
#[cfg(test)]
use search::matches;

use crate::i18n::tr;
use crate::ui::icons::{self, Icon};
use crate::ui::shortcut;
use crate::ui::theme;
use eframe::egui::{Align, Id, Key, Layout, Margin, Rect, RichText, Stroke, Ui, UiBuilder, Vec2};
use std::ops::Range;

pub const BAR_HEIGHT: f32 = 34.0;

#[derive(Default)]
pub struct FindState {
    pub open: bool,
    pub query: String,
    /// Index into the current matches.
    pub current: usize,
    pub needs_focus: bool,
    pub replace_open: bool,
    pub replacement: String,
    pub options: SearchOptions,
    pub line: Option<String>,
    pub oversized: bool,
    results: search::Results,
}

#[derive(Debug, Eq, PartialEq)]
pub enum FindEvent {
    None,
    /// The query text changed: select the first match.
    QueryChanged,
    Replace(bool),
    SelectAll,
    Goto(usize),
    Next,
    Previous,
    Close,
}

impl FindState {
    pub fn height(&self) -> f32 {
        if self.line.is_some() {
            return BAR_HEIGHT;
        }
        let rows = if self.replace_open { 2.0 } else { 1.0 };
        BAR_HEIGHT * rows + if self.problem().is_some() { 22.0 } else { 0.0 }
    }

    fn problem(&self) -> Option<&'static str> {
        if self.invalid() {
            Some(tr!("Not a regular expression this search can read."))
        } else if self.truncated() {
            Some(tr!(
                "Too many matches. Narrow the search to replace or select all."
            ))
        } else if self.oversized {
            Some(tr!("The replacement is too large."))
        } else {
            None
        }
    }
}

pub(super) fn owns_focus(editor: Id, focus: Id) -> bool {
    [
        "script-find-field",
        "script-replacement-field",
        "studio-goto-line",
    ]
    .iter()
    .any(|key| editor.with(*key) == focus)
}

/// The next (or previous) match index with wraparound; `None` when there are no matches.
pub fn step(current: usize, count: usize, forward: bool) -> Option<usize> {
    if count == 0 {
        None
    } else if forward {
        Some((current + 1) % count)
    } else {
        Some((current + count - 1) % count)
    }
}

/// The first match at or after `caret`, wrapping to the first.
pub fn nearest(matches: &[Range<usize>], caret: usize) -> usize {
    matches.iter().position(|m| m.start >= caret).unwrap_or(0)
}

fn row(ui: &mut Ui, rect: Rect) -> Ui {
    let mut inner = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(Vec2::new(8.0, 4.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    inner.spacing_mut().item_spacing.x = 4.0;
    inner
}

fn toggle(ui: &mut Ui, glyph: &str, flag: &mut bool, hint: &str) -> bool {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
    let response = accessibility::label(response, hint).on_hover_text(hint);
    if *flag || response.hovered() {
        ui.painter()
            .rect_filled(rect, 4.0, theme::ink(if *flag { 28 } else { 15 }));
    }
    let tone = if *flag {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    if glyph == "ab" {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(rect.center(), Vec2::splat(16.0)),
            Icon::WholeWord,
            tone,
        );
    } else {
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            glyph,
            FontId::proportional(12.0),
            tone,
        );
    }
    if response.clicked() {
        *flag = !*flag;
    }
    response.clicked()
}

fn close(ui: &mut Ui) -> bool {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        icons::button(ui, Icon::Xmark, 24.0, theme::text_secondary(), tr!("Close")).clicked()
    })
    .inner
}

/// A single row for find or go-to-line, with a second row only for replacements.
pub fn show(
    ui: &mut Ui,
    rect: Rect,
    editor: Id,
    state: &mut FindState,
    count: usize,
    lines: usize,
) -> FindEvent {
    ui.painter().rect_filled(rect, 0.0, theme::chrome());
    ui.painter().line_segment(
        [rect.left_bottom(), rect.right_bottom()],
        Stroke::new(1.0, theme::separator()),
    );
    let mut inner = row(
        ui,
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), BAR_HEIGHT)),
    );
    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
        return FindEvent::Close;
    }
    if let Some(line) = &mut state.line {
        inner.label(tr!("Go to line"));
        let field = inner.add(
            kit::TextEdit::singleline(line)
                .id(editor.with("studio-goto-line"))
                .desired_width(92.0),
        );
        let number = line
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=lines).contains(n));
        let enter = field.lost_focus() && inner.input(|i| i.key_pressed(Key::Enter));
        if state.needs_focus || enter {
            field.request_focus();
            state.needs_focus = false;
        }
        let jump = icons::button(
            &mut inner,
            Icon::Return,
            24.0,
            theme::text_primary(),
            tr!("Go to line"),
        )
        .clicked();
        let hint = tr!("1 to {count}", count = lines);
        inner.label(
            RichText::new(hint)
                .size(11.0)
                .color(if line.is_empty() || number.is_some() {
                    theme::text_secondary()
                } else {
                    kit::RED
                }),
        );
        if close(&mut inner) {
            return FindEvent::Close;
        }
        return if (enter || jump)
            && let Some(n) = number
        {
            FindEvent::Goto(n)
        } else {
            FindEvent::None
        };
    }
    let mut event = FindEvent::None;
    if inner.input_mut(|i| shortcut::FIND_ALL.consume_once(i)) && !state.truncated() {
        return FindEvent::SelectAll;
    }
    let mut changed = false;
    for (key, flag) in [
        (shortcut::FIND_CASE, &mut state.options.match_case),
        (shortcut::FIND_WORD, &mut state.options.whole_word),
        (shortcut::FIND_REGEX, &mut state.options.regex),
    ] {
        if inner.input_mut(|i| key.consume_once(i)) {
            *flag = !*flag;
            changed = true;
        }
    }
    let disclosure = if state.replace_open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    if icons::button(
        &mut inner,
        disclosure,
        24.0,
        theme::text_secondary(),
        tr!("Replace"),
    )
    .clicked()
    {
        state.replace_open = !state.replace_open;
        ui.ctx().request_repaint();
    }
    let show_summary = rect.width() > 390.0;
    let actions_width = kit::push_button_width(&inner, None, tr!("Replace"))
        + kit::push_button_width(&inner, None, tr!("Replace all"))
        + 8.0;
    let controls = (if show_summary { 265.0_f32 } else { 184.0_f32 }).max(if state.replace_open {
        actions_width + 12.0
    } else {
        0.0
    });
    let field_width = (inner.available_width() - controls).clamp(36.0, 460.0);
    let field = inner.add(
        kit::TextEdit::singleline(&mut state.query)
            .id(editor.with("script-find-field"))
            .hint_text(tr!("Find"))
            .desired_width(field_width)
            .margin(Margin::symmetric(6, 3)),
    );
    if state.needs_focus {
        field.request_focus();
        state.needs_focus = false;
    }
    if field.lost_focus() && inner.input(|i| i.key_pressed(Key::Enter)) {
        field.request_focus();
        event = if inner.input(|i| i.modifiers.shift) {
            FindEvent::Previous
        } else {
            FindEvent::Next
        };
    }
    for (label, flag, tip, key) in [
        (
            "Aa",
            &mut state.options.match_case,
            tr!("Match case"),
            shortcut::FIND_CASE,
        ),
        (
            "ab",
            &mut state.options.whole_word,
            tr!("Match whole word"),
            shortcut::FIND_WORD,
        ),
        (
            ".*",
            &mut state.options.regex,
            tr!("Use regular expression"),
            shortcut::FIND_REGEX,
        ),
    ] {
        changed |= toggle(&mut inner, label, flag, &key.hint(tip));
    }
    if changed || field.changed() {
        event = FindEvent::QueryChanged;
    }
    if icons::button(
        &mut inner,
        Icon::ChevronUp,
        24.0,
        theme::text_primary(),
        &shortcut::FIND_PREVIOUS.hint(tr!("Previous match")),
    )
    .clicked()
    {
        event = FindEvent::Previous;
    }
    if icons::button(
        &mut inner,
        Icon::ChevronDown,
        24.0,
        theme::text_primary(),
        &shortcut::FIND_NEXT.hint(tr!("Next match")),
    )
    .clicked()
    {
        event = FindEvent::Next;
    }
    if let Some(error) = state.problem() {
        // Keep the reason visible even when the counter doesn't fit on the row.
        let width = (rect.width() - 44.0).max(1.0);
        let galley = kit::galley(ui, error, 11.0, kit::REGULAR, kit::ORANGE, width);
        let y = rect.top()
            + if state.replace_open {
                2.0 * BAR_HEIGHT
            } else {
                BAR_HEIGHT
            };
        let origin = egui::pos2(rect.left() + 36.0, y + 1.0);
        ui.allocate_rect(Rect::from_min_size(origin, galley.size()), Sense::hover())
            .on_hover_text(error);
        ui.painter().galley(origin, galley, kit::ORANGE);
    } else if show_summary && !state.query.is_empty() {
        let summary = if count == 0 {
            tr!("No results").to_owned()
        } else {
            tr!(
                "{current} of {count}",
                current = state.current.min(count - 1) + 1,
                count = count
            )
        };
        let room = (inner.available_width() - 30.0).max(1.0);
        let galley = kit::galley(
            &inner,
            &summary,
            11.0,
            kit::REGULAR,
            theme::text_secondary(),
            room,
        );
        let (place, hover) = inner.allocate_exact_size(galley.size(), Sense::hover());
        inner
            .painter()
            .galley(place.min, galley, theme::text_secondary());
        hover.on_hover_text(summary);
    }
    if close(&mut inner) {
        event = FindEvent::Close;
    }
    if state.replace_open && rect.height() >= BAR_HEIGHT * 2.0 {
        let mut second = row(
            ui,
            Rect::from_min_size(
                rect.min + egui::vec2(0.0, BAR_HEIGHT),
                Vec2::new(rect.width(), BAR_HEIGHT),
            ),
        );
        second.add_space(28.0);
        let replace = second.add(
            kit::TextEdit::singleline(&mut state.replacement)
                .id(editor.with("script-replacement-field"))
                .hint_text(tr!("Replace"))
                .desired_width(field_width)
                .margin(Margin::symmetric(6, 3)),
        );
        if replace.changed() {
            state.oversized = false;
        }
        let enter = replace.lost_focus() && second.input(|i| i.key_pressed(Key::Enter));
        if enter {
            replace.request_focus();
        }
        let one = kit::push_button(&mut second, None, tr!("Replace"), count > 0).clicked();
        if (enter || one) && count > 0 {
            event = FindEvent::Replace(false);
        }
        let all = kit::push_button(
            &mut second,
            None,
            tr!("Replace all"),
            count > 0 && !state.truncated(),
        )
        .clicked();
        if all {
            event = FindEvent::Replace(true);
        }
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_is_case_insensitive_and_non_overlapping() {
        assert_eq!(matches("Close close CLOSE", "close"), [0..5, 6..11, 12..17]);
        assert_eq!(matches("aaaa", "aa"), [0..2, 2..4]);
        assert!(matches("abc", "").is_empty());
        assert!(matches("abc", "z").is_empty());
        // Positions are char indexes, not bytes.
        let found = matches("日本語 foo", "foo");
        assert_eq!((found[0].start, found[0].end, found.len()), (4, 7, 1));
    }

    #[test]
    fn stepping_wraps_both_ways() {
        assert_eq!(step(0, 3, true), Some(1));
        assert_eq!(step(2, 3, true), Some(0));
        assert_eq!(step(0, 3, false), Some(2));
        assert_eq!(step(0, 0, true), None);
    }

    #[test]
    fn the_first_match_at_or_after_the_caret_is_current() {
        let found = matches("x x x", "x");
        assert_eq!(nearest(&found, 0), 0);
        assert_eq!(nearest(&found, 1), 1);
        assert_eq!(nearest(&found, 5), 0, "past the last wraps to the first");
    }
}
