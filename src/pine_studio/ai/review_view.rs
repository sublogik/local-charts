//! Inline review of a proposed script. Each change can be switched independently.
//! The optional list navigates the same changes in wide code panes.

use super::Proposal;
use super::review::{Review, Row, header_row};
use crate::i18n::{tr, tr_c, tr_n};
use crate::pine_studio::editor::diff::{ChangeKind, DiffHunk};
use crate::pine_studio::editor::diff_view;
use crate::pine_studio::editor::syntax;
use crate::ui::icons::{self, Icon};
use crate::ui::{editor_appearance, kit, theme};
use eframe::egui::{
    self, Align, Align2, Color32, FontId, Id, Key, Layout, Rect, Sense, Stroke, Ui, UiBuilder,
    epaint::text::LayoutJob, pos2, vec2,
};

const ROW_HEIGHT: f32 = 24.0;
const NUMBER_WIDTH: f32 = 44.0;
const SIGN_WIDTH: f32 = 18.0;
const RAIL_WIDTH: f32 = 264.0;
const RAIL_ITEM_HEIGHT: f32 = 50.0;
const HEADER_HEIGHT: f32 = 64.0;
const FOOTER_HEIGHT: f32 = 90.0;
const CODE_SIZE: f32 = 13.0;
/// Narrower than this the list of changes is dropped and the diff takes the whole sheet.
const RAIL_MIN_SHEET_WIDTH: f32 = 1020.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewAction {
    Toggle(usize),
    Select(usize),
    Step(bool),
    SetAll(bool),
    /// Open the fold that starts at this old line.
    Expand(usize),
    Apply,
    DiscardAll,
    Close,
}

/// Never arm Apply for a collapsed or clipped view with no readable change.
pub fn has_room(ui: &Ui) -> bool {
    let rect = ui.available_rect_before_wrap().intersect(ui.clip_rect());
    rect.width() >= NUMBER_WIDTH * 2.0 + SIGN_WIDTH + 80.0
        && rect.height() >= HEADER_HEIGHT + FOOTER_HEIGHT + 2.0 + 3.0 * ROW_HEIGHT
}

pub struct File<'a> {
    pub name: &'a str,
    pub dirty: bool,
    pub automatic: bool,
}

pub fn show(
    ui: &mut Ui,
    review: &Review,
    proposal: &Proposal,
    file: File<'_>,
) -> Vec<ReviewAction> {
    let mut actions = Vec::new();
    let size = ui.available_size();
    ui.spacing_mut().item_spacing.y = 0.0;
    // A sheet or a menu on top keeps its keys.
    if ui.is_enabled()
        && ui.memory(|memory| memory.allows_interaction(ui.layer_id()))
        && !kit::focus::any_menu_open(ui.ctx())
    {
        keyboard(ui.ctx(), review, &mut actions);
    }
    let tall = size.y >= 500.0 && size.x >= 500.0;
    if tall {
        file_header(ui, &file);
    }
    header(ui, &file, review, proposal, &mut actions, tall);
    rule(ui);
    let body_height = (ui.available_height() - FOOTER_HEIGHT - 1.0).max(0.0);
    let (_, body) = ui.allocate_space(vec2(size.x, body_height));
    let hunks = proposal.changes.hunks();
    let mut diff_rect = body;
    if size.x >= RAIL_MIN_SHEET_WIDTH {
        let rail_rect = Rect::from_min_size(body.min, vec2(RAIL_WIDTH, body.height()));
        rail(ui, rail_rect, review, hunks, &mut actions);
        ui.painter().vline(
            rail_rect.right(),
            body.y_range(),
            Stroke::new(1.0, kit::hairline()),
        );
        diff_rect.min.x = rail_rect.right() + 1.0;
    }
    if tall {
        columns(ui, &mut diff_rect, file.name);
    }
    diff_pane(ui, diff_rect, review, hunks, &mut actions);
    rule(ui);
    footer(ui, review, hunks.len(), &mut actions);
    actions
}

fn keyboard(ctx: &egui::Context, review: &Review, actions: &mut Vec<ReviewAction>) {
    if kit::focus::take_escape(ctx) {
        actions.push(ReviewAction::Close);
        return;
    }
    ctx.input_mut(|input| {
        if input.key_pressed(Key::ArrowDown) || input.key_pressed(Key::J) {
            actions.push(ReviewAction::Step(true));
        }
        if input.key_pressed(Key::ArrowUp) || input.key_pressed(Key::K) {
            actions.push(ReviewAction::Step(false));
        }
        if input.key_pressed(Key::Space) {
            actions.push(ReviewAction::Toggle(review.current));
        }
        if crate::ui::shortcut::ACCEPT_EDITS.consume_once(input) {
            actions.push(ReviewAction::Apply);
        }
    });
}

fn rule(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.center().y,
        Stroke::new(1.0, kit::hairline()),
    );
}

fn kind_color(kind: ChangeKind) -> Color32 {
    match kind {
        ChangeKind::Added => theme::editor_diff_added(),
        ChangeKind::Deleted => theme::editor_diff_deleted(),
        ChangeKind::Modified => theme::editor_diff_modified(),
    }
}

// MARK: Header and footer

fn file_header(ui: &mut Ui, file: &File<'_>) {
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
    ui.painter().rect_filled(bar, 0.0, theme::chrome());
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(bar.shrink2(vec2(12.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    let secondary = theme::text_secondary();
    for item in [
        if file.automatic {
            tr!("Auto")
        } else {
            tr!("Manual")
        },
        "·",
        tr!("Edit"),
        "/",
        tr!("Doji"),
    ] {
        row.label(kit::text(item, kit::size::CALLOUT, kit::REGULAR, secondary));
    }
    row.with_layout(Layout::left_to_right(Align::Center), |ui| {
        icons::inline(ui, Icon::Code, 15.0, secondary);
        let name = kit::text(
            file.name,
            kit::size::BODY,
            kit::SEMIBOLD,
            theme::text_primary(),
        );
        ui.add(egui::Label::new(name).truncate())
            .on_hover_text(file.name);
        if file.dirty && ui.available_width() > 55.0 {
            ui.add(
                egui::Label::new(kit::text(
                    tr!("Unsaved"),
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    secondary,
                ))
                .truncate(),
            );
        }
    });
}

fn columns(ui: &Ui, rect: &mut Rect, name: &str) {
    let font = FontId::proportional(11.0);
    for (i, label) in [tr!("Original"), tr_c!("review line numbers", "New")]
        .iter()
        .enumerate()
    {
        let x = rect.left() + NUMBER_WIDTH * i as f32;
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(NUMBER_WIDTH, 28.0));
        let title = kit::galley(
            ui,
            label,
            11.0,
            kit::REGULAR,
            theme::text_secondary(),
            cell.width() - 2.0,
        );
        ui.painter().galley(
            cell.center() - title.size() * 0.5,
            title,
            theme::text_secondary(),
        );
    }
    ui.painter().with_clip_rect(*rect).text(
        pos2(
            rect.left() + NUMBER_WIDTH * 2.0 + SIGN_WIDTH,
            rect.top() + 14.0,
        ),
        Align2::LEFT_CENTER,
        name,
        font,
        theme::text_secondary(),
    );
    rect.min.y += 28.0;
}

fn header(
    ui: &mut Ui,
    file: &File<'_>,
    review: &Review,
    proposal: &Proposal,
    actions: &mut Vec<ReviewAction>,
    tall: bool,
) {
    let total = proposal.changes.hunks().len();
    let width = ui.available_width();
    let height = if tall { 78.0 } else { HEADER_HEIGHT };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let mut head = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(16.0, 0.0)))
            .layout(Layout::right_to_left(Align::Center)),
    );
    head.spacing_mut().item_spacing.x = 6.0;
    let secondary = theme::text_secondary();
    if icons::button(&mut head, Icon::Xmark, 28.0, secondary, tr!("Close (Esc)")).clicked() {
        actions.push(ReviewAction::Close);
    }
    if total > 1 {
        for (icon, tip, forward) in [
            (Icon::ChevronDown, tr!("Next change (↓ or J)"), true),
            (Icon::ChevronUp, tr!("Previous change (↑ or K)"), false),
        ] {
            if icons::button(&mut head, icon, 28.0, secondary, tip).clicked() {
                actions.push(ReviewAction::Step(forward));
            }
        }
        if width < RAIL_MIN_SHEET_WIDTH {
            for (label, on) in [
                (tr_c!("select changes", "None"), false),
                (tr_c!("select changes", "All"), true),
            ] {
                let clicked = if width < 530.0 {
                    head.add(
                        egui::Label::new(
                            kit::text(label, kit::size::CALLOUT, kit::REGULAR, secondary)
                                .underline(),
                        )
                        .sense(Sense::click()),
                    )
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                } else {
                    kit::sheet_button(&mut head, label, false, true).clicked()
                };
                if clicked {
                    actions.push(ReviewAction::SetAll(on));
                }
            }
        }
    }
    let mut body = head.new_child(
        UiBuilder::new()
            .max_rect(head.available_rect_before_wrap())
            .layout(Layout::top_down(Align::Min)),
    );
    body.set_clip_rect(body.max_rect().intersect(head.clip_rect()));
    body.spacing_mut().item_spacing.y = 0.0;
    body.add_space(if tall { 7.0 } else { 3.0 });
    let heading = tr_n!(
        total,
        "Doji proposes {count} change",
        "Doji proposes {count} changes"
    );
    body.horizontal(|ui| {
        icons::inline(ui, Icon::Doji, 17.0, theme::text_primary());
        ui.add(
            egui::Label::new(kit::text(
                &heading,
                kit::size::HEADLINE,
                kit::SEMIBOLD,
                theme::text_primary(),
            ))
            .truncate(),
        )
        .on_hover_text(heading);
        if !tall {
            ui.add(
                egui::Label::new(kit::text(
                    file.name,
                    kit::size::BODY,
                    kit::REGULAR,
                    secondary,
                ))
                .truncate(),
            )
            .on_hover_text(file.name);
        }
    });
    if tall {
        body.add_space(2.0);
    }
    body.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.label(kit::text(
            tr!(
                "{selected} of {total} selected",
                selected = review.selected(),
                total = total
            ),
            kit::size::SUBHEADLINE,
            kit::REGULAR,
            secondary,
        ));
        ui.label(kit::text(
            format!("+{}", proposal.changes.lines_added()),
            kit::size::SUBHEADLINE,
            kit::MEDIUM,
            theme::up(),
        ));
        ui.label(kit::text(
            format!("−{}", proposal.changes.lines_removed()),
            kit::size::SUBHEADLINE,
            kit::MEDIUM,
            theme::down(),
        ));
    });
    if let Some(note) = proposal.note.as_ref().or(proposal.explanation.as_ref()) {
        let color = if proposal.note.is_some() {
            kit::ORANGE
        } else {
            secondary
        };
        body.add(
            egui::Label::new(kit::text(note, kit::size::CALLOUT, kit::REGULAR, color)).truncate(),
        )
        .on_hover_text(note);
    }
}

fn footer(ui: &mut Ui, review: &Review, total: usize, actions: &mut Vec<ReviewAction>) {
    let selected = review.selected();
    let label = match review.errors > 0 {
        false => tr!(
            "Apply {selected} of {total}",
            selected = selected,
            total = total
        ),
        true => tr!(
            "Apply {selected} of {total} anyway",
            selected = selected,
            total = total
        ),
    };
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(16, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (icon, color, text) = status(review);
                icons::inline(ui, icon, 15.0, color);
                ui.label(kit::text(text, kit::size::BODY, kit::MEDIUM, color));
            });
            ui.add_space(4.0);
            ui.label(kit::text(
                tr!("↑↓ move · Space toggles · Apply creates one undo step"),
                kit::size::CAPTION + 0.5,
                kit::REGULAR,
                theme::text_secondary(),
            ));
            ui.add_space(7.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if kit::sheet_button(
                    ui,
                    &label,
                    review.errors == 0,
                    review.ready(ui.ctx().cumulative_frame_nr()),
                )
                .on_hover_text(
                    crate::ui::shortcut::ACCEPT_EDITS
                        .hint(tr!("Apply the selection in one undo step")),
                )
                .clicked()
                {
                    actions.push(ReviewAction::Apply);
                }
                let discard = tr!("Discard all");
                let back = tr!("Back to editor");
                if ui.available_width()
                    >= kit::sheet_button_width(ui, discard, false)
                        + kit::sheet_button_width(ui, back, false)
                        + 12.0
                    && kit::sheet_button(ui, back, false, true).clicked()
                {
                    actions.push(ReviewAction::Close);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if kit::sheet_button(ui, discard, false, true).clicked() {
                        actions.push(ReviewAction::DiscardAll);
                    }
                });
            });
        });
}

/// What the current selection compiles to, in words.
fn status(review: &Review) -> (Icon, Color32, String) {
    if review.selected() == 0 {
        (
            Icon::InfoCircle,
            theme::text_secondary(),
            tr!("Nothing selected").to_owned(),
        )
    } else if review.errors > 0 {
        (
            Icon::TriangleFill,
            kit::RED,
            tr_n!(
                review.errors,
                "{count} compile error with this selection",
                "{count} compile errors with this selection"
            ),
        )
    } else if review.warnings > 0 {
        (
            Icon::TriangleFill,
            kit::ORANGE,
            tr_n!(
                review.warnings,
                "Compiles · {count} warning",
                "Compiles · {count} warnings"
            ),
        )
    } else {
        (
            Icon::Check,
            theme::text_primary(),
            tr!("Selection compiles").to_owned(),
        )
    }
}

// MARK: The list of changes

fn rail(
    ui: &mut Ui,
    rect: Rect,
    review: &Review,
    hunks: &[DiffHunk],
    actions: &mut Vec<ReviewAction>,
) {
    let mut column = ui.new_child(UiBuilder::new().max_rect(rect));
    column.set_clip_rect(rect.intersect(ui.clip_rect()));
    column
        .painter()
        .rect_filled(rect, 0.0, theme::with_alpha(theme::text_primary(), 0.025));
    let strip = Rect::from_min_size(rect.min, vec2(rect.width(), 30.0));
    column.painter().text(
        pos2(strip.left() + 14.0, strip.center().y),
        Align2::LEFT_CENTER,
        tr!("Changes").to_uppercase(),
        FontId::proportional(kit::size::CAPTION),
        theme::text_tertiary(),
    );
    // Draws a link whose right edge is at `right`; says whether it was clicked and where it starts.
    let link = |ui: &mut Ui, id: &str, label: &str, right: f32| -> (bool, f32) {
        let galley = kit::galley(
            ui,
            label,
            kit::size::SUBHEADLINE,
            kit::MEDIUM,
            theme::text_primary(),
            f32::INFINITY,
        );
        let at = Rect::from_min_size(
            pos2(
                right - galley.size().x,
                strip.center().y - galley.size().y / 2.0,
            ),
            galley.size(),
        );
        let response = ui.interact(
            at.expand(4.0),
            Id::unique(("ai-review-link", id)),
            Sense::click(),
        );
        ui.painter()
            .hline(at.x_range(), at.bottom(), (1.0, theme::text_secondary()));
        ui.painter()
            .galley_with_override_text_color(at.min, galley, theme::text_secondary());
        let clicked = response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
        (clicked, at.left())
    };
    let (none, none_left) = link(
        &mut column,
        "none",
        tr_c!("select changes", "None"),
        strip.right() - 14.0,
    );
    if none {
        actions.push(ReviewAction::SetAll(false));
    }
    // The second link sits a gap to the left of the first, however long each word is.
    let (all, _) = link(
        &mut column,
        "all",
        tr_c!("select changes", "All"),
        none_left - 14.0,
    );
    if all {
        actions.push(ReviewAction::SetAll(true));
    }
    let list = Rect::from_min_max(pos2(rect.left(), strip.bottom()), rect.max);
    let mut list_ui = column.new_child(UiBuilder::new().max_rect(list));
    list_ui.set_clip_rect(list.intersect(column.clip_rect()));
    list_ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical()
        .id_salt("ai-review-rail")
        .auto_shrink([false, false])
        .show_rows(&mut list_ui, RAIL_ITEM_HEIGHT, hunks.len(), |ui, rows| {
            for index in rows {
                rail_item(ui, index, &hunks[index], review, actions);
            }
        });
}

fn rail_item(
    ui: &mut Ui,
    index: usize,
    hunk: &DiffHunk,
    review: &Review,
    actions: &mut Vec<ReviewAction>,
) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), RAIL_ITEM_HEIGHT), Sense::click());
    let current = index == review.current;
    let accepted = review.accepted[index];
    let painter = ui.painter();
    if current {
        painter.rect_filled(rect, 0.0, theme::with_alpha(theme::text_primary(), 0.13));
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
            0.0,
            theme::text_primary(),
        );
    } else if response.hovered() {
        painter.rect_filled(rect, 0.0, theme::with_alpha(theme::text_primary(), 0.05));
    }
    let check = check_box(painter, pos2(rect.left() + 24.0, rect.center().y), accepted);
    let dim = if accepted { 1.0 } else { 0.5 };
    painter.circle_filled(
        pos2(rect.left() + 46.0, rect.top() + 18.0),
        3.5,
        theme::with_alpha(kind_color(hunk.kind), dim),
    );
    painter.text(
        pos2(rect.left() + 58.0, rect.top() + 18.0),
        Align2::LEFT_CENTER,
        diff_view::title(hunk),
        FontId::proportional(12.5),
        if accepted {
            theme::text_primary()
        } else {
            theme::text_tertiary()
        },
    );
    let preview_source = if hunk.kind == ChangeKind::Deleted {
        &hunk.old_text
    } else {
        &hunk.new_text
    };
    let preview = preview_source
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim();
    let mut job = LayoutJob::default();
    job.append(
        preview,
        0.0,
        egui::TextFormat::simple(FontId::monospace(11.0), theme::text_tertiary()),
    );
    job.wrap.max_width = rect.width() - 72.0;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = painter.layout_job(job);
    painter.galley(
        pos2(
            rect.left() + 58.0,
            rect.top() + 33.0 - galley.size().y / 2.0,
        ),
        galley,
        theme::text_tertiary(),
    );
    painter.hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, kit::hairline()),
    );
    let toggle = ui.interact(
        check.expand(8.0),
        Id::unique(("ai-review-check", index)),
        Sense::click(),
    );
    if toggle.clicked() {
        actions.push(ReviewAction::Toggle(index));
    } else if response.clicked() {
        actions.push(ReviewAction::Select(index));
    }
}

fn check_box(painter: &egui::Painter, at: egui::Pos2, accepted: bool) -> Rect {
    let rect = Rect::from_center_size(at, vec2(15.0, 15.0));
    if accepted {
        painter.rect_filled(rect, 4.0, theme::text_primary());
        icons::paint(painter, rect.shrink(2.0), Icon::Check, theme::background());
    } else {
        painter.rect_stroke(
            rect,
            4.0,
            (1.0, theme::text_secondary()),
            egui::StrokeKind::Inside,
        );
    }
    rect
}

// MARK: The diff

fn diff_pane(
    ui: &mut Ui,
    rect: Rect,
    review: &Review,
    hunks: &[DiffHunk],
    actions: &mut Vec<ReviewAction>,
) {
    let mut pane = ui.new_child(UiBuilder::new().max_rect(rect));
    pane.set_clip_rect(rect.intersect(ui.clip_rect()));
    let font = editor_appearance::editor_font().at(ui.ctx(), CODE_SIZE);
    let char_width = pane.fonts_mut(|fonts| fonts.glyph_width(&font, '0'));
    let rows = &review.rows;
    let code_left = NUMBER_WIDTH * 2.0 + SIGN_WIDTH;
    let content_width = (code_left + review.max_chars as f32 * char_width + 40.0).max(rect.width());
    let mut area = egui::ScrollArea::both()
        .id_salt("ai-review-diff")
        .auto_shrink([false, false]);
    if review.scroll_to_current
        && let Some(row) = header_row(rows, review.current)
    {
        area = area.vertical_scroll_offset((row as f32 * ROW_HEIGHT - ROW_HEIGHT).max(0.0));
    }
    pane.spacing_mut().item_spacing.y = 0.0;
    area.show_rows(&mut pane, ROW_HEIGHT, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.set_min_width(content_width);
        for index in range {
            paint_row(
                ui,
                content_width,
                &rows[index],
                review,
                hunks,
                &font,
                char_width,
                actions,
            );
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    ui: &mut Ui,
    width: f32,
    row: &Row,
    review: &Review,
    hunks: &[DiffHunk],
    font: &FontId,
    char_width: f32,
    actions: &mut Vec<ReviewAction>,
) {
    let clickable = matches!(row, Row::Header { .. } | Row::Collapsed { .. });
    let (rect, response) = ui.allocate_exact_size(
        vec2(width, ROW_HEIGHT),
        if clickable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if !ui.is_rect_visible(rect) {
        return;
    }
    let accepted = row.hunk().is_none_or(|hunk| review.accepted[hunk]);
    let dim = if accepted { 1.0 } else { 0.4 };
    let painter = ui.painter().clone();
    let middle = rect.center().y;
    let code_left = rect.left() + NUMBER_WIDTH * 2.0 + SIGN_WIDTH;
    let number = |at: f32, value: usize| {
        painter.text(
            pos2(rect.left() + at - 8.0, middle),
            Align2::RIGHT_CENTER,
            (value + 1).to_string(),
            font.clone(),
            theme::text_tertiary(),
        );
    };
    let look = editor_appearance::chrome();
    let code = |text: &str, color: Color32, colored: bool| {
        let spans = if colored {
            syntax::classify(text, None)
        } else {
            Vec::new()
        };
        let mut job = syntax::layout_job(text, &spans, font.clone(), None, &look, color);
        job.wrap.max_width = f32::INFINITY;
        let galley = painter.layout_job(job);
        let at = pos2(code_left, middle - galley.size().y / 2.0);
        if accepted {
            painter.galley(at, galley, color);
        } else {
            painter.galley_with_override_text_color(at, galley, theme::text_tertiary());
        }
    };
    let words = |text: &str, ranges: &[std::ops::Range<usize>], color: Color32| {
        for range in ranges {
            let before = text[..range.start].chars().count() as f32;
            let length = text[range.clone()].chars().count() as f32;
            painter.rect_filled(
                Rect::from_min_size(
                    pos2(code_left + before * char_width, rect.top() + 2.0),
                    vec2(length * char_width, ROW_HEIGHT - 4.0),
                ),
                3.0,
                theme::with_alpha(color, 0.42 * dim),
            );
        }
    };
    match row {
        Row::Header { hunk } => {
            let change = &hunks[*hunk];
            let current = *hunk == review.current;
            painter.rect_filled(
                rect,
                0.0,
                theme::with_alpha(theme::text_primary(), if current { 0.1 } else { 0.05 }),
            );
            // Keep the control and the entire title fixed when scrolling long code.
            let view = rect.intersect(ui.clip_rect());
            let color = if accepted {
                theme::text_primary()
            } else {
                theme::text_secondary()
            };
            let check = check_box(&painter, pos2(view.left() + 23.0, middle), accepted);
            let title = tr!(
                "Change {number} of {total}  ·  {title}",
                number = hunk + 1,
                total = hunks.len(),
                title = diff_view::title(change)
            );
            let toggle = ui.interact(
                check.expand(4.0),
                kit::child_button_id(response.id, "include"),
                Sense::click(),
            );
            let toggle = crate::ui::accessibility::label(toggle, &title);
            let include = painter.text(
                pos2(view.right() - 14.0, middle),
                Align2::RIGHT_CENTER,
                if accepted {
                    tr!("Include")
                } else {
                    tr!("Keep original")
                },
                FontId::proportional(12.0),
                theme::text_secondary(),
            );
            painter
                .with_clip_rect(Rect::from_min_max(
                    view.min,
                    pos2(include.left() - 8.0, view.bottom()),
                ))
                .text(
                    pos2(check.right() + 10.0, middle),
                    Align2::LEFT_CENTER,
                    &title,
                    FontId::proportional(12.5),
                    color,
                );
            if toggle
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                || response
                    .on_hover_text(title)
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            {
                actions.push(ReviewAction::Select(*hunk));
                actions.push(ReviewAction::Toggle(*hunk));
            }
        }
        Row::Context { old, new, text } => {
            number(NUMBER_WIDTH, *old);
            number(NUMBER_WIDTH * 2.0, *new);
            code(text, theme::text_primary(), true);
        }
        Row::Removed {
            old,
            text,
            words: changed,
            ..
        } => {
            // Scaled, not replaced: the tint is already translucent.
            painter.rect_filled(
                rect,
                0.0,
                theme::editor_diff_deleted_background().gamma_multiply(dim),
            );
            words(text, changed, theme::editor_diff_deleted());
            number(NUMBER_WIDTH, *old);
            painter.text(
                pos2(rect.left() + NUMBER_WIDTH * 2.0 + 5.0, middle),
                Align2::LEFT_CENTER,
                "−",
                font.clone(),
                theme::with_alpha(kit::RED, dim),
            );
            code(text, theme::text_primary(), true);
        }
        Row::Added {
            new,
            text,
            words: changed,
            ..
        } => {
            painter.rect_filled(
                rect,
                0.0,
                theme::editor_diff_added_background().gamma_multiply(dim),
            );
            words(text, changed, theme::editor_diff_added());
            number(NUMBER_WIDTH * 2.0, *new);
            painter.text(
                pos2(rect.left() + NUMBER_WIDTH * 2.0 + 5.0, middle),
                Align2::LEFT_CENTER,
                "+",
                font.clone(),
                theme::with_alpha(kit::GREEN, dim),
            );
            code(text, theme::text_primary(), true);
        }
        Row::Collapsed { count, key } => {
            let hovered = response.hovered();
            painter.rect_filled(
                rect,
                0.0,
                theme::with_alpha(theme::text_primary(), if hovered { 0.07 } else { 0.03 }),
            );
            let visible = ui.clip_rect();
            painter.text(
                pos2(visible.center().x.max(rect.left() + 200.0), middle),
                Align2::CENTER_CENTER,
                tr_n!(
                    *count,
                    "⋯  {count} unchanged line  ·  click to show",
                    "⋯  {count} unchanged lines  ·  click to show"
                ),
                FontId::proportional(11.5),
                if hovered {
                    theme::text_primary()
                } else {
                    theme::text_secondary()
                },
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                actions.push(ReviewAction::Expand(*key));
            }
        }
    }
    // The change being looked at carries a bar down its left edge.
    if row.hunk() == Some(review.current) {
        painter.rect_filled(
            Rect::from_min_size(rect.min, vec2(3.0, ROW_HEIGHT)),
            0.0,
            theme::text_primary(),
        );
    }
}
