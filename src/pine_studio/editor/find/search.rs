//! One bounded search per query, option set and source. The field counts, the
//! highlight layer, F3 and replacements all use the same ordered character ranges.
use super::super::{edit_ops::Edit, text_hash};
use super::FindState;
use crate::model::pine::logs_view::SearchOptions;
use regex::{Regex, RegexBuilder};
use std::{ops::Range, sync::Arc};

const LIMIT: usize = 10000;
const MAX_REPLACEMENT: usize = 8 * 1024 * 1024;

struct Cache {
    source_hash: u64,
    query: String,
    options: SearchOptions,
    pattern: Option<Regex>,
    spans: Arc<[Range<usize>]>,
    truncated: bool,
}

impl Cache {
    fn scan(source: &str, source_hash: u64, query: &str, options: SearchOptions) -> Self {
        let expr = if options.regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        let pattern = (!query.is_empty())
            .then(|| {
                RegexBuilder::new(&expr)
                    .case_insensitive(!options.match_case)
                    .multi_line(true)
                    .size_limit(4 << 20)
                    .dfa_size_limit(1 << 20)
                    .build()
                    .ok()
            })
            .flatten();
        let mut spans = Vec::new();
        let mut truncated = false;
        if let Some(pattern) = &pattern {
            let (mut byte, mut char_index) = (0, 0);
            for hit in pattern.find_iter(source) {
                if options.whole_word && !whole(source, hit.range()) {
                    continue;
                }
                if spans.len() == LIMIT {
                    truncated = true;
                    break;
                }
                char_index += source[byte..hit.start()].chars().count();
                let start = char_index;
                char_index += hit.as_str().chars().count();
                byte = hit.end();
                spans.push(start..char_index);
            }
        }
        Self {
            source_hash,
            query: query.to_owned(),
            options,
            pattern,
            spans: spans.into(),
            truncated,
        }
    }
}

fn whole(source: &str, bytes: Range<usize>) -> bool {
    let word = |ch: char| ch.is_alphanumeric() || ch == '_';
    !source[..bytes.start].chars().next_back().is_some_and(word)
        && !source[bytes.end..].chars().next().is_some_and(word)
}

/// Refuse the entire edit before allocating its next part. Repeated references to
/// a large matched group can expand far beyond the size of the replacement field.
fn append(out: &mut String, text: &str) -> bool {
    if text.len() > MAX_REPLACEMENT.saturating_sub(out.len()) {
        return false;
    }
    out.push_str(text);
    true
}

/// Expand the regex crate's $1, $name, braced references and $$ escape.
/// Every write borrows a slice of the replacement or original source.
fn expand(out: &mut String, mut template: &str, caps: &regex::Captures<'_>) -> bool {
    while let Some((before, after)) = template.split_once('$') {
        if !append(out, before) {
            return false;
        }
        if let Some(tail) = after.strip_prefix('$') {
            if !append(out, "$") {
                return false;
            }
            template = tail;
            continue;
        }
        let reference = if let Some(braced) = after.strip_prefix('{') {
            braced.split_once('}')
        } else {
            let len = after
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                .count();
            (len != 0).then(|| after.split_at(len))
        };
        let Some((name, tail)) = reference else {
            if !append(out, "$") {
                return false;
            }
            template = after;
            continue;
        };
        let hit = match name.parse::<usize>() {
            Ok(n) => caps.get(n),
            Err(_) => caps.name(name),
        };
        if let Some(hit) = hit
            && !append(out, hit.as_str())
        {
            return false;
        }
        template = tail;
    }
    append(out, template)
}

#[derive(Default)]
pub(super) struct Results(Option<Cache>);

impl FindState {
    pub(in crate::pine_studio::editor) fn spans(&mut self, source: &str) -> Arc<[Range<usize>]> {
        let hash = text_hash(source);
        if let Some(cache) = &self.results.0
            && cache.query == self.query
            && cache.options == self.options
            && cache.source_hash == hash
        {
            return cache.spans.clone();
        }
        let cache = Cache::scan(source, hash, &self.query, self.options);
        let spans = cache.spans.clone();
        self.results.0 = Some(cache);
        self.oversized = false;
        spans
    }

    pub(super) fn invalid(&self) -> bool {
        !self.query.is_empty()
            && self
                .results
                .0
                .as_ref()
                .is_some_and(|cache| cache.pattern.is_none())
    }

    pub(in crate::pine_studio::editor) fn truncated(&self) -> bool {
        self.results.0.as_ref().is_some_and(|cache| cache.truncated)
    }

    /// Replace All is a single edit. Reject a partial or oversized result before
    /// handing any text to the editor, including capture-group expansions.
    pub(in crate::pine_studio::editor) fn replace(
        &mut self,
        source: &str,
        all: bool,
    ) -> Option<Edit> {
        let spans = self.spans(source);
        if spans.is_empty() || (all && self.truncated()) {
            return None;
        }
        let index = self.current.min(spans.len() - 1);
        let start = if all { 0 } else { index };
        let last = if all { spans.len() - 1 } else { index };
        let cache = self.results.0.as_ref()?;
        let pattern = cache.pattern.as_ref()?;
        let mut parts = String::new();
        let mut prev = None;
        let mut offset = 0;
        for caps in pattern.captures_iter(source) {
            let hit = caps.get(0)?;
            if self.options.whole_word && !whole(source, hit.range()) {
                continue;
            }
            let n = offset;
            offset += 1;
            if n < start {
                continue;
            }
            let gap = prev.is_none_or(|from| append(&mut parts, &source[from..hit.start()]));
            let fits = gap
                && if self.options.regex {
                    expand(&mut parts, &self.replacement, &caps)
                } else {
                    append(&mut parts, &self.replacement)
                };
            if !fits {
                self.oversized = true;
                return None;
            }
            prev = Some(hit.end());
            if n == last {
                break;
            }
        }
        if offset <= last {
            return None;
        }
        let range = spans[start].start..spans[last].end;
        let end = if all {
            range.start
        } else {
            range.start + parts.chars().count()
        };
        Some(Edit {
            range,
            replacement: parts,
            selection: end..end,
        })
    }
}

#[cfg(test)]
pub(super) fn matches(text: &str, query: &str) -> Vec<Range<usize>> {
    Cache::scan(text, 0, query, SearchOptions::default())
        .spans
        .to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_change_every_view_and_replace_all_uses_the_original_capture_ranges() {
        let source = "😀 plot(A)\nPLOT(b) my_plot(c)\r\nplot(d)";
        let mut state = FindState {
            query: "plot".to_owned(),
            ..Default::default()
        };
        let results = state.spans(source);
        assert_eq!(results.len(), 4);
        assert_eq!(results[0], 2..6);
        assert!(Arc::ptr_eq(&results, &state.spans(source)));
        state.options.whole_word = true;
        assert_eq!(state.spans(source).len(), 3);
        state.options.match_case = true;
        assert_eq!(state.spans(source).len(), 2);
        state.options.regex = true;
        state.query = r"plot\((\w)\)".to_owned();
        state.replacement = "show($1)".to_owned();
        state.current = 1;
        let one = state.replace(source, false).unwrap();
        assert_eq!(
            one.apply(source),
            "😀 plot(A)\nPLOT(b) my_plot(c)\r\nshow(d)"
        );
        let both = state.replace(source, true).unwrap();
        assert_eq!(
            both.apply(source),
            "😀 show(A)\nPLOT(b) my_plot(c)\r\nshow(d)"
        );
        state.query = "(".into();
        assert!(state.spans(source).is_empty() && state.invalid());
        assert!(state.replace(source, true).is_none());
    }

    #[test]
    fn bounded_replacement_matches_capture_semantics_and_rejects_an_oversized_edit() {
        let regex = Regex::new(r"(?P<word>π)(\d+)([a-z]+)?").unwrap();
        let caps = regex.captures("π42").unwrap();
        for template in [
            "$0",
            "$$",
            "$word",
            "${word}text",
            "$3-$2-$1",
            "$1a",
            "${1}a",
            "$$$word",
            "missing $404 / $absent",
            "é$😀",
            "$",
            "${",
            "${}",
            "${unfinished$2",
            "$01 / $2.00",
        ] {
            let mut reference = String::new();
            caps.expand(template, &mut reference);
            let mut actual = String::new();
            assert!(expand(&mut actual, template, &caps));
            assert_eq!(actual, reference, "{template}");
        }
        let mut state = FindState {
            query: "(x+)".into(),
            replacement: "$1".repeat(257),
            ..Default::default()
        };
        state.options.regex = true;
        let source = "x".repeat(MAX_REPLACEMENT / 256);
        assert!(state.replace(&source, true).is_none() && state.oversized);
        let mut out = String::new();
        let caps = Regex::new(r"(x+)").unwrap().captures(&source).unwrap();
        assert!(!expand(&mut out, &state.replacement, &caps));
        assert_eq!(out.len(), MAX_REPLACEMENT, "no write past the limit");
    }

    #[test]
    fn replacement_is_literal_in_text_mode_and_never_partial_on_large_inputs() {
        let mut state = FindState {
            query: ".".into(),
            replacement: "$1".into(),
            ..Default::default()
        };
        assert_eq!(state.replace("a.b", true).unwrap().apply("a.b"), "a$1b");
        assert!(state.replace(&".".repeat(LIMIT + 1), true).is_none());
        assert!(state.truncated());
    }
}
