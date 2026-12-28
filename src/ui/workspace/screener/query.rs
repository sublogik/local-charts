//! Search text and abbreviations without touching provider queries. All matches
//! are ranked once per edit at the catalog boundary.
use crate::i18n::tr;
use crate::model::screener::Column;

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
}

pub(super) struct Query {
    raw: String,
    key: String,
}

impl Query {
    pub(super) fn new(input: &str) -> Self {
        let raw = input.trim().to_lowercase();
        Self {
            key: words(&raw).collect(),
            raw,
        }
    }
    pub(super) fn empty(&self) -> bool {
        self.raw.is_empty()
    }

    pub(super) fn score(&self, text: &str) -> Option<u8> {
        if self.empty() {
            return Some(0);
        }
        if text.is_empty() {
            return None;
        }
        let text = text.to_lowercase();
        if text == self.raw {
            return Some(0);
        }
        if text.starts_with(&self.raw) {
            return Some(1);
        }
        if self.key.is_empty() {
            return text.contains(&self.raw).then_some(3);
        }
        let full: String = words(&text).collect();
        if full == self.key {
            return Some(1);
        }
        let starts: String = words(&text).filter_map(|w| w.chars().next()).collect();
        if starts == self.key || words(&text).any(|w| w == self.key) {
            return Some(2);
        }
        if full.contains(&self.key) || words(&self.raw).all(|w| full.contains(w)) {
            return Some(3);
        }
        // Avoid noise when a single character or a two-letter code is typed.
        if self.key.chars().count() < 3 || self.key.chars().any(|c| c.is_numeric()) {
            return None;
        }
        let mut remaining = full.chars();
        self.key
            .chars()
            .all(|ch| remaining.any(|c| c == ch))
            .then_some(4)
    }

    pub(super) fn column(&self, column: Column, title: &str) -> Option<u8> {
        use Column::*;
        let alias = match column {
            Adr => tr!("Average daily range"),
            Atr => tr!("Average true range"),
            Rsi => tr!("Relative strength index"),
            Cap => tr!("Market cap"),
            Average => tr!("Average volume"),
            Relative => tr!("Relative volume"),
            AtTime => tr!("Relative volume at time"),
            PreChange => tr!("Pre-market change"),
            Pre => tr!("Pre-market volume"),
            Post => tr!("Post-market volume"),
            Closest | Sma(_) | Level => tr!("Moving averages"),
            ReturnAt(_) | Gain => tr!("Return"),
            _ => "",
        };
        let direct = self.score(title);
        if self.empty() {
            return direct;
        }
        direct
            .into_iter()
            .chain(self.score(alias))
            .chain(match column {
                Sma(i) => self.score(&format!("SMA {}", super::ma::name(i))),
                Gain | ReturnAt(_) => self.score(&format!("{} {title}", tr!("Return"))),
                _ => None,
            })
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn query_matches_abbreviations_in_order_and_ranks_exact_terms_first() {
        let q = Query::new("RSI");
        assert!(q.score("RSI").unwrap() < q.score("Relative strength index").unwrap());
        assert!(Query::new(" mktcp ").score("Market cap").is_some());
        assert!(Query::new("caps").score("Market cap").is_none());
        assert!(Query::new("pe").score("Price").is_none());
        assert!(
            Query::new("200 SMA")
                .column(Column::Sma(3), "200D SMA")
                .is_some()
        );
        assert!(
            Query::new("200 SMA")
                .column(Column::Sma(0), "20D SMA")
                .is_none()
        );
        assert!(Query::new("Δ").score("Δ %").is_some());
        assert!(Query::new("量").score("成交量").is_some());
    }
}
