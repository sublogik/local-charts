//! The open chart tabs as a menu lists them, named so that no two rows read the same.

use crate::i18n::{tr, tr_n};
use std::collections::HashMap;

/// What a row is made from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChartTab {
    pub id: u64,
    /// The window it is in, counted from 1 in the order the windows were opened.
    pub window: usize,
    /// It is in the window the list is shown in.
    pub here: bool,
    /// Its place in the tab strip, counted from 1.
    pub position: usize,
    /// The title the person gave it.
    pub custom: Option<String>,
    /// The focused chart: `NVDA · 1D`. None on a blank tab.
    pub chart: Option<String>,
    pub layout: Option<String>,
    pub charts: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    pub id: u64,
    pub name: String,
    /// The layout, how many charts and, where that leaves two rows alike, the tab's place.
    pub detail: String,
    /// The window it is in. Empty with one window open.
    pub group: String,
}

/// The rows, this window's first.
pub fn choices(tabs: &[ChartTab]) -> Vec<Choice> {
    let several = tabs
        .first()
        .is_some_and(|first| tabs.iter().any(|tab| tab.window != first.window));
    let mut ordered: Vec<&ChartTab> = tabs.iter().collect();
    ordered.sort_by_key(|tab| (!tab.here, tab.window, tab.position));
    let mut rows: Vec<Choice> = ordered
        .iter()
        .map(|tab| {
            let mut detail = Vec::new();
            detail.extend(tab.layout.clone());
            if tab.charts > 1 {
                detail.push(tr_n!(tab.charts as u64, "{count} chart", "{count} charts"));
            }
            Choice {
                id: tab.id,
                name: tab
                    .custom
                    .clone()
                    .or_else(|| tab.chart.clone())
                    .unwrap_or_else(|| tr!("Empty tab").to_owned()),
                detail: detail.join(" · "),
                group: match (several, tab.here) {
                    (false, _) => String::new(),
                    (true, true) => tr!("This window").to_owned(),
                    (true, false) => tr!("Window {number}", number = tab.window),
                },
            }
        })
        .collect();
    let mut seen: HashMap<(String, String, String), usize> = HashMap::new();
    let key = |row: &Choice| (row.group.clone(), row.name.clone(), row.detail.clone());
    for row in &rows {
        *seen.entry(key(row)).or_default() += 1;
    }
    for (row, tab) in rows.iter_mut().zip(ordered) {
        if seen[&key(row)] > 1 {
            let place = tr!("Tab {number}", number = tab.position);
            row.detail = if row.detail.is_empty() {
                place
            } else {
                format!("{} · {place}", row.detail)
            };
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: u64, position: usize) -> ChartTab {
        ChartTab {
            id,
            window: 1,
            here: true,
            position,
            chart: Some("NVDA · 1D".into()),
            charts: 1,
            ..Default::default()
        }
    }

    #[test]
    fn tabs_on_one_market_differ_by_layout_and_then_by_place() {
        let mut named = tab(1, 1);
        named.layout = Some("Swing".into());
        named.charts = 4;
        let rows = choices(&[named, tab(2, 2), tab(3, 4)]);
        assert_eq!(rows[0].detail, "Swing · 4 charts");
        assert_eq!(rows[1].detail, "Tab 2");
        assert_eq!(rows[2].detail, "Tab 4");
        assert!(rows.iter().all(|row| row.name == "NVDA · 1D"));
        assert!(rows.iter().all(|row| row.group.is_empty()));
    }

    #[test]
    fn this_window_comes_first_and_alike_rows_in_other_windows_need_no_number() {
        let mut other = tab(1, 1);
        other.here = false;
        let mut here = tab(2, 1);
        here.window = 2;
        let rows = choices(&[other, here]);
        assert_eq!(rows[0].id, 2);
        assert_eq!(rows[0].group, "This window");
        assert_eq!(rows[1].group, "Window 1");
        assert!(rows.iter().all(|row| row.detail.is_empty()));
    }

    #[test]
    fn a_blank_tab_and_a_named_one_say_so_and_no_tab_is_no_row() {
        let blank = ChartTab {
            chart: None,
            charts: 0,
            ..tab(1, 1)
        };
        let mine = ChartTab {
            custom: Some("Earnings".into()),
            ..tab(2, 2)
        };
        let rows = choices(&[blank, mine]);
        assert_eq!(rows[0].name, "Empty tab");
        assert_eq!(rows[1].name, "Earnings");
        assert!(choices(&[]).is_empty());
    }
}
