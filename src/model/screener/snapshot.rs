//! A snapshot is a table of values as published. It has no connection to a
//! broker and does not impute prices, multiply percentages or convert currencies.
use super::amount::parse_number;
use local_charts_market_core::calendar::{civil_from_days, days_from_civil};
use std::collections::BTreeMap;

pub fn missing(s: &str) -> bool {
    matches!(s.trim(), "" | "—" | "-" | "–" | "…" | "−")
        || ["N/A", "NA", "null", "NaN", "#N/A", "N.M.", "None"]
            .iter()
            .any(|v| s.eq_ignore_ascii_case(v))
}
pub fn numeric(raw: &str) -> Option<f64> {
    let value = raw.trim();
    let inner = value
        .strip_prefix('(')
        .and_then(|raw| raw.strip_suffix(')'));
    let mut v = inner.unwrap_or(value).trim();
    let mut sign = None;
    if let Some(rest) = v.strip_prefix(['-', '−']) {
        sign = Some(true);
        v = rest.trim_start();
    } else if let Some(rest) = v.strip_prefix('+') {
        sign = Some(false);
        v = rest.trim_start();
    }
    if let Some(rest) = v.strip_prefix('$') {
        v = rest.trim_start();
        if sign.is_none() {
            if let Some(rest) = v.strip_prefix(['-', '−']) {
                sign = Some(true);
                v = rest.trim_start();
            } else if let Some(rest) = v.strip_prefix('+') {
                sign = Some(false);
                v = rest.trim_start();
            }
        }
    }
    let v = v.strip_suffix(['%', 'x', 'X', '×']).unwrap_or(v);
    if v.starts_with(['-', '−', '+']) {
        return None;
    }
    let n = parse_number(v, true, 1.)?;
    if inner.is_some() {
        (sign.is_none() && n >= 0.).then_some(if n == 0. { 0. } else { -n })
    } else if sign == Some(true) {
        Some(if n == 0. { 0. } else { -n })
    } else {
        Some(n)
    }
}
pub fn iso_day(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b
            .iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
    {
        return None;
    }
    let (y, m, d) = (
        text[..4].parse().ok()?,
        text[5..7].parse().ok()?,
        text[8..].parse().ok()?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(1000..=9999).contains(&y) {
        return None;
    }
    let day = days_from_civil(y, m, d);
    (civil_from_days(day) == (y, m, d)).then_some(day)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Number,
    Day,
    Text,
}
impl Kind {
    fn value(self, text: &str) -> Option<f64> {
        match self {
            Self::Number => numeric(text),
            Self::Day => iso_day(text).map(|day| day as f64),
            Self::Text => None,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Filter {
    pub field: usize,
    pub op: usize,
    pub first: String,
    pub second: String,
}
impl Filter {
    pub fn new(field: usize) -> Self {
        Self {
            field,
            op: 0,
            first: String::new(),
            second: String::new(),
        }
    }
    pub fn valid(&self, kind: Kind) -> bool {
        self.compile(kind).is_some()
    }
    fn compile(&self, kind: Kind) -> Option<Test> {
        let text = self.first.trim();
        if text.is_empty() {
            return None;
        }
        if kind == Kind::Text {
            let choices: Vec<_> = text
                .split('|')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_lowercase)
                .collect();
            return (!choices.is_empty() && self.op < 4).then_some(Test::Text(self.op, choices));
        }
        let lower = kind.value(text)?;
        let upper = if self.op == 4 {
            kind.value(self.second.trim()).filter(|n| *n >= lower)?
        } else {
            lower
        };
        (self.op <= 5).then_some(Test::Range(self.op, lower, upper))
    }
}
enum Test {
    Text(usize, Vec<String>),
    Range(usize, f64, f64),
}
impl Test {
    fn passes(&self, col: &Column, row: usize) -> bool {
        let raw = col.get(row);
        if raw.is_empty() {
            return false;
        }
        match self {
            Self::Text(op, choices) => {
                let v = raw.to_lowercase();
                let found = choices
                    .iter()
                    .any(|s| if op % 2 == 0 { v.contains(s) } else { v == *s });
                found == (*op < 2)
            }
            Self::Range(op, a, b) => col.number(row).is_some_and(|v| match op {
                0 => v >= *a,
                1 => v > *a,
                2 => v <= *a,
                3 => v < *a,
                4 => (*a..=*b).contains(&v),
                _ => v == *a,
            }),
        }
    }
}
#[derive(Debug)]
pub struct Column {
    pub name: String,
    pub kind: Kind,
    values: Vec<Box<str>>,
    numbers: Vec<f64>,
}
impl Column {
    pub fn get(&self, row: usize) -> &str {
        &self.values[row]
    }
    pub fn number(&self, row: usize) -> Option<f64> {
        self.numbers.get(row).copied().filter(|n| n.is_finite())
    }
    fn infer(&mut self) {
        let mut seen = 0;
        let mut numeric_count = 0;
        let mut date_count = 0;
        for raw in self.values.iter().filter(|v| !v.is_empty()) {
            seen += 1;
            if numeric(raw).is_some() {
                numeric_count += 1
            } else if iso_day(raw).is_some() {
                date_count += 1
            }
        }
        // Mixed columns retain their original text. A single non-number must
        // never silently become zero or change a categorical identifier.
        if seen > 0 && numeric_count == seen {
            self.kind = Kind::Number
        } else if seen > 0 && date_count == seen {
            self.kind = Kind::Day
        }
        if self.kind != Kind::Text {
            self.numbers = self
                .values
                .iter()
                .map(|s| self.kind.value(s).unwrap_or(f64::NAN))
                .collect();
        }
    }
}

#[derive(Debug)]
pub struct Table {
    /// Column zero always holds the original symbol, including a venue prefix.
    pub columns: Vec<Column>,
    pub alphabetical: Vec<usize>,
}
impl Table {
    pub fn new(names: Vec<String>) -> Self {
        let mut alphabetical: Vec<_> = (0..names.len()).collect();
        alphabetical.sort_by_cached_key(|&i| names[i].to_lowercase());
        Self {
            alphabetical,
            columns: names
                .into_iter()
                .map(|name| Column {
                    name,
                    kind: Kind::Text,
                    values: Vec::new(),
                    numbers: Vec::new(),
                })
                .collect(),
        }
    }
    pub fn push(&mut self, values: Vec<String>) {
        for (i, (col, v)) in self.columns.iter_mut().zip(values).enumerate() {
            let v = v.trim();
            col.values.push(if i > 0 && missing(v) {
                "".into()
            } else {
                v.into()
            });
        }
    }
    pub fn finish(&mut self) {
        for col in &mut self.columns[1..] {
            col.infer()
        }
    }
    pub fn len(&self) -> usize {
        self.columns[0].values.len()
    }
    pub fn symbol(&self, row: usize) -> &str {
        self.columns[0].get(row)
    }
    pub fn chart_ticker(&self, row: usize) -> Option<String> {
        let name = self
            .symbol(row)
            .rsplit(':')
            .next()?
            .trim()
            .to_ascii_uppercase();
        if name.is_empty()
            || !name.as_bytes()[0].is_ascii_alphabetic()
            || name.len() > 12
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            return None;
        }
        Some(name)
    }
    pub fn matching(
        &self,
        conditions: &BTreeMap<usize, Filter>,
        sort: usize,
        reverse: bool,
        query: &str,
    ) -> Vec<usize> {
        let filters: Vec<_> = conditions
            .iter()
            .filter_map(|(&i, f)| Some((&self.columns[i], f.compile(self.columns[i].kind)?)))
            .collect();
        if filters.len() != conditions.len() {
            return vec![];
        }
        let query = query.trim().to_uppercase();
        let name = self.columns.iter().find(|c| {
            ["name", "description", "company", "company name"]
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&c.name))
        });
        let mut rows: Vec<_> = (0..self.len())
            .filter(|&i| {
                (query.is_empty()
                    || self.symbol(i).to_uppercase().contains(&query)
                    || name.is_some_and(|col| col.get(i).to_uppercase().contains(&query)))
                    && filters.iter().all(|(c, f)| f.passes(c, i))
            })
            .collect();
        let c = &self.columns[sort];
        rows.sort_unstable_by(|&a, &b| {
            let (x, y) = (c.get(a), c.get(b));
            if x.is_empty() != y.is_empty() {
                return x.is_empty().cmp(&y.is_empty());
            }
            let cmp = if c.kind == Kind::Text {
                x.cmp(y)
            } else {
                c.numbers[a].total_cmp(&c.numbers[b])
            };
            (if reverse { cmp.reverse() } else { cmp })
                .then_with(|| self.symbol(a).cmp(self.symbol(b)))
                .then(a.cmp(&b))
        });
        rows
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn any_field_including_forecasts_and_earnings_has_real_filters() {
        let mut tab = Table::new(
            ["Ticker", "Target", "Next results", "Industry"]
                .map(String::from)
                .into(),
        );
        for row in [
            ["ABC", "$15.00", "2025-08-01", "Health"],
            ["NASDAQ:XYZ", "12.5k", "2026-09-12", "Energy"],
            ["UNK", "—", "N/A", "-"],
        ] {
            tab.push(row.map(String::from).into())
        }
        tab.finish();
        assert_eq!(tab.columns[2].kind, Kind::Day);
        assert_eq!(tab.chart_ticker(1).as_deref(), Some("XYZ"));
        let mut filters = BTreeMap::new();
        assert_eq!(tab.matching(&filters, 1, true, ""), [1, 0, 2]);
        assert_eq!(tab.matching(&filters, 1, false, ""), [0, 1, 2]);
        let mut f = Filter::new(1);
        f.first = "1K".into();
        filters.insert(1, f);
        let mut t = Filter::new(3);
        t.op = 1;
        t.first = "health|ENERGY".into();
        filters.insert(3, t);
        let mut date = Filter::new(2);
        date.first = "2026-09-01".into();
        date.second = "2026-09-20".into();
        date.op = 4;
        filters.insert(2, date);
        assert_eq!(tab.matching(&filters, 1, false, "xy"), [1]);
        filters.get_mut(&2).unwrap().second = "2026-09-11".into();
        assert!(tab.matching(&filters, 1, true, "").is_empty());
        assert_eq!(iso_day("2026-02-29"), None);
        assert!(iso_day("2024-02-29").is_some());
        assert_eq!(numeric("−12.9%"), Some(-12.9));
        assert_eq!(numeric("(3.2M)"), Some(-3200000.));
        assert_eq!(numeric("-$15.00"), Some(-15.));
        assert_eq!(numeric("−$1.2B"), Some(-1_200_000_000.));
        assert_eq!(numeric("+$15.00"), Some(15.));
        assert_eq!(numeric("$-15.00"), Some(-15.));
        assert_eq!(numeric("$−15.00"), Some(-15.));
        assert_eq!(numeric("($15.00)"), Some(-15.));
        for bad in ["(-$15.00)", "--$15.00", "-$+15.00", "(-15.00)"] {
            assert_eq!(numeric(bad), None, "{bad}");
        }
        let mut signed = Table::new(["Ticker", "Flow"].map(String::from).into());
        for row in [
            ["AAA", "$10.00"],
            ["BBB", "-$15.00"],
            ["CCC", "−$1.2B"],
            ["DDD", "—"],
        ] {
            signed.push(row.map(String::from).into());
        }
        signed.finish();
        assert_eq!(signed.columns[1].kind, Kind::Number);
        assert_eq!(signed.columns[1].number(1), Some(-15.));
        assert_eq!(signed.columns[1].number(2), Some(-1_200_000_000.));
    }
}
