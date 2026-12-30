//! Never give a provider a markup renderer. Extract text, and at most one
//! explicit browser destination. Nothing in this module fetches anything.
use std::sync::Arc;
use url::{Host, Url};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Link(Arc<str>);

impl Link {
    pub fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 2048
            || raw
                .chars()
                .any(|c| c.is_whitespace() || hidden(c) || matches!(c, '\\' | '<' | '>' | '"'))
        {
            return None;
        }
        let url = Url::parse(raw).ok()?;
        // Percent-encoding can lengthen the stored form. A link accepted
        // from a feed must pass the same bound when the archive reopens.
        if url.as_str().len() > 2048
            || !matches!(url.scheme(), "https" | "http")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || !raw.split_once("://").is_some_and(|(scheme, rest)| {
                scheme.eq_ignore_ascii_case(url.scheme()) && !rest.starts_with('/')
            })
        {
            return None;
        }
        let Host::Domain(host) = url.host()? else {
            return None;
        };
        let host = host.trim_end_matches('.');
        if !host.contains('.')
            || host.ends_with(".local")
            || host.ends_with(".localhost")
            || host.contains("..")
        {
            return None;
        }
        // SEDAR+ permits a link to its home page only.
        if host == "sedarplus.ca" || host.ends_with(".sedarplus.ca") {
            return Some(Self::sedar());
        }
        Some(Self(url.as_str().into()))
    }

    pub fn sedar() -> Self {
        Self("https://www.sedarplus.ca/".into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' |
        '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// Validate cached text without decoding it a second time.
pub(crate) fn plain(text: &str, paragraphs: bool) -> bool {
    text.chars()
        .all(|c| !hidden(c) || (paragraphs && c == '\n'))
}

fn entity(value: &str) -> Option<char> {
    Some(match value {
        "lt" => '<',
        "gt" => '>',
        "amp" => '&',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" => '–',
        "mdash" => '—',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        _ => {
            let digits = value.strip_prefix('#')?;
            let code = if let Some(hex) = digits.strip_prefix(['x', 'X']) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                digits.parse().ok()?
            };
            char::from_u32(code)?
        }
    })
}

pub(crate) fn decode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '&'
            && let Some((name, _)) = chars
                .as_str()
                .get(..chars.as_str().floor_char_boundary(16))
                .and_then(|short| short.split_once(';'))
            && let Some(value) = entity(name)
        {
            chars = chars.as_str()[name.len() + 1..].chars();
            out.push(value);
        } else {
            out.push(c);
        }
    }
    out
}

fn anchor(tag: &str) -> Option<Link> {
    let mut rest = tag;
    while !rest.is_empty() {
        let (name, value) = rest.trim_start().split_once('=')?;
        let value = value.trim_start();
        let (value, next) = match value.chars().next()? {
            quote @ ('\'' | '"') => value[1..].split_once(quote)?,
            _ => value.split_once(char::is_whitespace).unwrap_or((value, "")),
        };
        if name.trim().eq_ignore_ascii_case("href") {
            return Link::parse(value);
        }
        rest = next;
    }
    None
}

// A quoted attribute can contain '>'. Its tail must not become visible text.
fn end_of_tag(input: &str) -> Option<(&str, &str)> {
    let mut quoted = None;
    for (at, c) in input.char_indices() {
        match quoted {
            Some(q) if q == c => quoted = None,
            None if matches!(c, '\'' | '"') => quoted = Some(c),
            None if c == '>' => return Some((&input[..at], &input[at + 1..])),
            _ => {}
        }
    }
    None
}

fn extract(raw: &str, limit: usize, paragraphs: bool) -> (String, Option<Link>) {
    // Bound work even for a document consisting entirely of invisible tags.
    let input = decode(&raw[..raw.floor_char_boundary(limit.saturating_mul(4))]);
    let mut chars = input.chars();
    let mut out = String::new();
    // A line break in a wire-format HTML document is usually indentation.
    // Plain-text stories, on the other hand, rely on their line breaks.
    let mut html = false;
    let mut skip = None;
    let mut gap = None;
    let mut link = None;
    while let Some(c) = chars.next() {
        if c == '<'
            && chars
                .as_str()
                .starts_with(|v: char| v.is_ascii_alphabetic() || matches!(v, '/' | '?' | '!'))
        {
            let rest = chars.as_str();
            if let Some(comment) = rest.strip_prefix("!--") {
                let Some((_, after)) = comment.split_once("-->") else {
                    break;
                };
                chars = after.chars();
                continue;
            }
            let Some((tag, after)) = end_of_tag(rest) else {
                break;
            };
            html = true;
            chars = after.chars();
            let tag = tag.trim();
            let (name, attrs) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
            let name = name.trim_end_matches('/').to_ascii_lowercase();
            if let Some(end) = skip {
                if name == end {
                    skip = None;
                }
                continue;
            }
            match name.as_str() {
                "style" => skip = Some("/style"),
                "script" => skip = Some("/script"),
                "head" => skip = Some("/head"),
                "svg" => skip = Some("/svg"),
                "iframe" => skip = Some("/iframe"),
                "br" | "p" | "/p" | "div" | "/div" | "li" | "tr" | "h1" | "h2" => {
                    gap = Some(if paragraphs { '\n' } else { ' ' })
                }
                "a" if paragraphs && link.is_none() => link = anchor(attrs),
                _ => {}
            }
            continue;
        }
        if skip.is_some() {
            continue;
        }
        if c.is_whitespace() {
            if c == '\n' && paragraphs && !html {
                gap = Some('\n');
            } else {
                gap.get_or_insert(' ');
            }
        } else if !hidden(c) {
            if !out.is_empty()
                && let Some(sep) = gap
            {
                out.push(sep);
            }
            gap = None;
            out.push(c);
            if out.len() > limit {
                out.truncate(out.floor_char_boundary(limit.saturating_sub('…'.len_utf8())));
                if limit >= '…'.len_utf8() {
                    out.push('…');
                }
                break;
            }
        }
    }
    (out, link)
}

pub fn clean(raw: &str, limit: usize) -> String {
    extract(raw, limit, false).0
}

pub(super) fn article(raw: &str) -> (String, Option<Link>) {
    let (text, link) = extract(raw, super::MAX_BODY, true);
    if let Some(url) = Link::parse(&text) {
        return (String::new(), Some(url));
    }
    (text, link)
}
