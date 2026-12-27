//! Commands that operate on logical lines. Character offsets include CRLF as
//! two characters, and removing a line never strands just half its terminator.
use super::*;

fn content_end(ctx: &Context, at: usize) -> usize {
    let end = ctx.line_content_end(at);
    if ctx.unit_before(end) == Some('\r') {
        end.saturating_sub(1)
    } else {
        end
    }
}

pub(in crate::pine_studio::editor) fn copy_line(ctx: &Context) -> String {
    let block = line_block(ctx);
    let mut line = text_of(ctx, &block);
    if !line.ends_with('\n') {
        line.push_str(terminator(ctx));
    }
    line
}

fn terminator(ctx: &Context) -> &'static str {
    if ctx.chars.windows(2).any(|pair| pair == ['\r', '\n']) {
        "\r\n"
    } else {
        "\n"
    }
}

pub(in crate::pine_studio::editor) fn delete_line(ctx: &Context) -> Edit {
    let mut range = line_block(ctx);
    if range.end == ctx.chars.len()
        && (range.is_empty() || !ends_with_break(ctx, &range))
        && range.start > 0
    {
        range.start = content_end(ctx, range.start - 1);
    }
    Edit {
        selection: range.start..range.start,
        range,
        replacement: String::new(),
    }
}

pub(in crate::pine_studio::editor) fn delete_end(ctx: &Context) -> Option<Edit> {
    let start = ctx.sel.start;
    let mut end = ctx.sel.end;
    if ctx.sel.is_empty() {
        end = content_end(ctx, start);
        if start >= end {
            end = ctx.full_line(start).end;
        }
    }
    (end > start).then_some(Edit {
        selection: start..start,
        range: start..end,
        replacement: String::new(),
    })
}

pub(in crate::pine_studio::editor) fn insert_above(ctx: &Context) -> Edit {
    let start = ctx.line_start(ctx.sel.start);
    let indent = ctx.leading_ws(start);
    let caret = start + indent.chars().count();
    Edit::insert(&format!("{indent}{}", terminator(ctx)), start, caret)
}

pub(in crate::pine_studio::editor) fn indent_lines(ctx: &Context) -> Option<Edit> {
    let mut edits = LineEdits::default();
    for line in ctx.covered_lines() {
        edits.insert(line.start, UNIT);
    }
    edits.make(ctx)
}

pub(in crate::pine_studio::editor) fn trim(ctx: &Context) -> Option<Edit> {
    let mut edits = LineEdits::default();
    let mut at = 0;
    while at < ctx.chars.len() {
        let end = content_end(ctx, at);
        let mut keep = end;
        while keep > at && matches!(ctx.chars[keep - 1], ' ' | '\t') {
            keep -= 1;
        }
        if keep < end {
            edits.remove(keep, end - keep);
        }
        at = ctx.line_content_end(at) + 1;
    }
    edits.make(ctx)
}

pub(in crate::pine_studio::editor) fn matching_bracket(ctx: &Context) -> Option<usize> {
    let at = ctx.caret();
    let index = ctx
        .delimiter_at(at)
        .or_else(|| ctx.delimiter_at(at.checked_sub(1)?))?;
    let mate = ctx.delimiters[index].2?;
    Some(ctx.delimiters[mate].0)
}

pub(in crate::pine_studio::editor) fn line(ctx: &Context) -> Range<usize> {
    line_block(ctx)
}

pub(in crate::pine_studio::editor) fn expand(ctx: &Context) -> Option<Range<usize>> {
    let selected = ctx.sel.clone();
    let encloses =
        |r: &Range<usize>| r.start <= selected.start && r.end >= selected.end && *r != selected;
    let mut choices = Vec::new();
    let ident = |c: char| c == '_' || c.is_alphanumeric();
    let mut word = selected.clone();
    while word.start > 0 && ctx.unit_before(word.start).is_some_and(ident) {
        word.start -= 1;
    }
    while ctx.unit(word.end).is_some_and(ident) {
        word.end += 1;
    }
    choices.push(word);
    if let Some(literal) = ctx.enclosing_string(ctx.caret()) {
        choices.push(literal.range.clone());
    }
    for &(left, _, mate) in &ctx.delimiters {
        if let Some(i) = mate
            && ctx.delimiters[i].0 > left
        {
            let right = ctx.delimiters[i].0;
            choices.push(left + 1..right);
            choices.push(left..right + 1);
        }
    }
    let block = line_block(ctx);
    choices.push(block.start..content_end(ctx, selected.end));
    choices.push(block);
    choices.push(0..ctx.chars.len());
    choices.into_iter().filter(encloses).min_by_key(|r| r.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_commands_handle_unicode_crlf_and_final_lines() {
        let source = "😀 \t\r\n    x  \r\nlast";
        let ctx = Context::new(source, 9..9);
        assert_eq!(copy_line(&ctx), "    x  \r\n");
        assert_eq!(delete_line(&ctx).apply(source), "😀 \t\r\nlast");
        assert_eq!(
            insert_above(&ctx).apply(source),
            "😀 \t\r\n    \r\n    x  \r\nlast"
        );
        assert_eq!(trim(&ctx).unwrap().apply(source), "😀\r\n    x\r\nlast");
        assert_eq!(
            delete_end(&ctx).unwrap().apply(source),
            "😀 \t\r\n    \r\nlast"
        );
        let last = Context::new(source, 15..15);
        assert_eq!(copy_line(&last), "last\r\n");
        assert_eq!(delete_line(&last).apply(source), "😀 \t\r\n    x  ");
        assert_eq!(
            delete_line(&Context::new("one\n", 4..4)).apply("one\n"),
            "one"
        );
    }

    #[test]
    fn forced_comment_only_changes_lines_that_need_it() {
        let source = "    // x\n    y";
        let ctx = Context::new(source, 0..source.chars().count());
        assert_eq!(
            set_comment(&ctx, Some(true)).unwrap().apply(source),
            "    // x\n    // y"
        );
        assert_eq!(
            set_comment(&ctx, Some(false)).unwrap().apply(source),
            "    x\n    y"
        );
        assert_eq!(
            indent_lines(&Context::new("ā", 0..0)).unwrap().apply("ā"),
            "    ā"
        );
    }

    #[test]
    fn matching_and_expanding_ignore_brackets_in_strings_and_comments() {
        let source = "😀 f(x[1], \"]\") // )";
        let ctx = Context::new(source, 3..3);
        assert_eq!(matching_bracket(&ctx), Some(13));
        assert_eq!(expand(&Context::new(source, 6..6)), Some(6..7));
        assert_eq!(expand(&Context::new(source, 6..7)), Some(5..8));
        assert!(matching_bracket(&Context::new(source, 11..11)).is_none());
    }
}
