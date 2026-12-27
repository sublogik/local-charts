//! The editor's row indices and cursors are both zero-based. The header stays
//! visible. The end of a region is the first row after the hidden body.
use super::super::{edit_ops::Context, text_hash};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Outline {
    pub starts: Vec<usize>,
    pub ends: Vec<usize>,
    pub hashes: Vec<u64>,
}

impl Outline {
    pub fn parse(source: &str) -> Self {
        let mut rows = Self::default();
        let mut indent = Vec::<(usize, usize)>::new();
        let mut regions = Vec::new();
        let mut last = 0;
        let mut index = 0;
        for (line, s) in source.split('\n').enumerate() {
            rows.starts.push(index);
            index += s.chars().count() + 1;
            rows.ends.push(line + 1);
            rows.hashes.push(text_hash(s));
            let trimmed = s.trim();
            if trimmed.is_empty() {
                continue;
            }
            let level = s
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(|c| if c == '\t' { 4 } else { 1 })
                .sum::<usize>();
            // Waiting until a non-empty line makes trailing blank lines stay visible.
            while let Some(&(header, depth)) = indent.last()
                && depth >= level
            {
                indent.pop();
                rows.ends[header] = rows.ends[header].max(last + 1);
            }
            match trimmed.split_whitespace().next() {
                Some("//#region") => regions.push(line),
                Some("//#endregion") => {
                    if let Some(header) = regions.pop() {
                        rows.ends[header] = line + 1;
                    }
                }
                _ if !trimmed.starts_with("//") => indent.push((line, level)),
                _ => {}
            }
            last = line;
        }
        for (header, _) in indent {
            rows.ends[header] = rows.ends[header].max(last + 1);
        }
        // Include the closing delimiter even if it's aligned with its opener.
        if source.contains(['(', '[']) {
            for (open, close) in Context::new(source, 0..0).pairs() {
                let (header, tail) = (rows.line(open), rows.line(close));
                rows.ends[header] = rows.ends[header].max(tail + 1);
            }
        }
        rows
    }

    pub fn line(&self, at: usize) -> usize {
        self.starts
            .partition_point(|&start| start <= at)
            .saturating_sub(1)
    }

    pub fn block(&self, header: usize) -> Option<Range<usize>> {
        self.ends
            .get(header)
            .copied()
            .filter(|&end| end > header + 1)
            .map(|end| header..end)
    }

    /// A changed line cannot keep the old block folded just because its number
    /// matches. Retain only whole, untouched blocks above or below the edit.
    pub fn remap(&self, next: &Self) -> impl Fn(usize) -> Option<usize> + '_ {
        let (a, b) = (&self.hashes, &next.hashes);
        let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let suffix = a[prefix..]
            .iter()
            .rev()
            .zip(b[prefix..].iter().rev())
            .take_while(|(x, y)| x == y)
            .count();
        let (old, new) = (a.len(), b.len());
        move |header| {
            let end = self.ends[header];
            if end <= prefix {
                Some(header)
            } else if header >= old - suffix {
                Some(new - (old - header))
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_finds_nested_bodies_regions_and_multiline_calls_in_source_coordinates() {
        let source = "//#region test\nf(x) =>\r\n\tif x != \"😀 (\"\r\n\t\tplot(\n\t\t  close, // )\n\t\t  color.red\n\t\t)\n\n\t0\n//#endregion\nplot(open)";
        let o = Outline::parse(source);
        assert_eq!(o.block(0), Some(0..10));
        assert_eq!(o.block(1), Some(1..9));
        assert_eq!(o.block(2), Some(2..7));
        assert_eq!(o.block(3), Some(3..7));
        assert_eq!(o.block(10), None);
        assert_eq!(
            o.line(source[..source.find("close").unwrap()].chars().count()),
            4
        );
    }
}
