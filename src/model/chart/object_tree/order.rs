//! Presentation order only. No drawing moves, changes parent, or changes its
//! stacking number. Each sibling subtree is an indivisible unit.
use super::Row;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum DrawingOrder {
    #[default]
    Stack,
    Name,
    NameDescending,
    Tool,
    Recent,
    Oldest,
}

impl DrawingOrder {
    pub(crate) fn uses_edits(self) -> bool {
        matches!(self, Self::Recent | Self::Oldest)
    }

    pub(crate) fn arrange(self, list: &mut [&Row], edits: &HashMap<u64, usize>) {
        if self == Self::Stack {
            return;
        }
        let Some(start) = list.iter().position(|r| r.key.item().is_some()) else {
            return;
        };
        let tail = &mut list[start..];
        let n = tail.iter().take_while(|r| r.key.item().is_some()).count();
        self.siblings(&mut tail[..n], edits);
    }

    fn siblings(self, list: &mut [&Row], edits: &HashMap<u64, usize>) {
        if list.len() < 2 {
            return;
        }
        let depth = list[0].depth;
        let mut blocks = Vec::new();
        let mut start = 0;
        for end in 1..=list.len() {
            if end == list.len() || list[end].depth <= depth {
                self.siblings(&mut list[start + 1..end], edits);
                blocks.push(start..end);
                start = end;
            }
        }
        if blocks.len() < 2 {
            return;
        }
        let edited = |row: &Row| {
            row.members
                .iter()
                .filter_map(|id| edits.get(id).copied())
                .max()
        };
        match self {
            Self::Stack => return,
            Self::Name => blocks.sort_by_cached_key(|b| list[b.start].label.to_lowercase()),
            Self::NameDescending => {
                blocks.sort_by_cached_key(|b| std::cmp::Reverse(list[b.start].label.to_lowercase()))
            }
            Self::Tool => blocks.sort_by_cached_key(|b| {
                let row = list[b.start];
                (
                    row.tool.map(|t| t.label().to_lowercase()),
                    row.label.to_lowercase(),
                )
            }),
            Self::Recent => blocks.sort_by_key(|b| std::cmp::Reverse(edited(list[b.start]))),
            Self::Oldest => blocks.sort_by_key(|b| {
                let when = edited(list[b.start]);
                (when.is_none(), when)
            }),
        }
        let original = list.to_vec();
        let mut next = 0;
        for block in blocks {
            let end = next + block.len();
            list[next..end].copy_from_slice(&original[block]);
            next = end;
        }
    }
}
