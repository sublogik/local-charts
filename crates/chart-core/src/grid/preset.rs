//! The grid shapes offered by name, TradingView's choice for each number of charts, and what it
//! takes to bring a grid into one.

use super::column::ChartColumn;
use super::sizes::set_widths;

/// A grid shape: how many cards each column holds, and how wide the columns are.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Preset {
    horizontal: bool,
    rows: &'static [usize],
    /// Each column's share of the width; empty for an even split.
    widths: &'static [u32],
}

/// Where one chart stands out: wide on the left, the rest narrow beside it.
const WIDE_FIRST: &[u32] = &[65, 35];

const fn shape(rows: &'static [usize], widths: &'static [u32]) -> Preset {
    Preset {
        rows,
        widths,
        horizontal: false,
    }
}

const fn columns(rows: &'static [usize]) -> Preset {
    shape(rows, &[])
}

const fn bands(cards: &'static [usize]) -> Preset {
    Preset {
        rows: cards,
        widths: &[],
        horizontal: true,
    }
}

/// Each row of the menu, with the same reading order as the reference layouts.
/// Uneven horizontal bands can have different numbers of cards and independent dividers.
pub const PRESET_GROUPS: [&[Preset]; 13] = [
    &[columns(&[1])],
    &[columns(&[1, 1]), columns(&[2])],
    &[
        columns(&[1; 3]),
        columns(&[3]),
        shape(&[1, 2], WIDE_FIRST),
        columns(&[2, 1]),
        bands(&[2, 1]),
        bands(&[1, 2]),
    ],
    &[
        columns(&[2, 2]),
        columns(&[4]),
        columns(&[1; 4]),
        columns(&[1, 3]),
        columns(&[3, 1]),
        bands(&[1, 3]),
        bands(&[3, 1]),
        columns(&[1, 1, 2]),
        columns(&[2, 1, 1]),
        bands(&[2, 1, 1]),
    ],
    &[
        bands(&[1, 4]),
        columns(&[1; 5]),
        columns(&[5]),
        columns(&[1, 4]),
        columns(&[4, 1]),
        bands(&[2, 3]),
        bands(&[3, 2]),
        bands(&[4, 1]),
        columns(&[1, 1, 3]),
        columns(&[3, 1, 1]),
    ],
    &[
        columns(&[2; 3]),
        columns(&[1; 6]),
        columns(&[6]),
        columns(&[3; 2]),
        bands(&[2, 4]),
        bands(&[4, 2]),
    ],
    &[bands(&[4, 3]), columns(&[1; 7]), columns(&[1, 6])],
    &[
        columns(&[2; 4]),
        columns(&[4; 2]),
        columns(&[1; 8]),
        columns(&[8]),
    ],
    &[
        columns(&[3; 3]),
        bands(&[5, 4]),
        columns(&[1; 9]),
        columns(&[9]),
    ],
    &[columns(&[2; 5]), columns(&[1; 10]), columns(&[10])],
    &[columns(&[2; 6]), columns(&[4; 3]), columns(&[1; 12])],
    &[columns(&[2; 7])],
    &[columns(&[2; 8]), columns(&[4; 4])],
];

/// The default picked by each count label. A square or close to it when possible.
pub const PRESETS: [Preset; 13] = [
    PRESET_GROUPS[0][0],
    PRESET_GROUPS[1][0],
    PRESET_GROUPS[2][2],
    PRESET_GROUPS[3][0],
    PRESET_GROUPS[4][5],
    PRESET_GROUPS[5][0],
    PRESET_GROUPS[6][0],
    PRESET_GROUPS[7][0],
    PRESET_GROUPS[8][0],
    PRESET_GROUPS[9][0],
    PRESET_GROUPS[10][1],
    PRESET_GROUPS[11][0],
    PRESET_GROUPS[12][1],
];

/// What bringing a grid into a preset does to its charts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Plan {
    /// The charts that stay, in the order of the places they take.
    pub keep: Vec<u64>,
    /// The charts there is no place for.
    pub close: Vec<u64>,
    /// How many places no chart is there to take.
    pub missing: usize,
}

/// Every chart of the grid, down each column and then to the next: the order a preset fills in.
pub fn reading_order(columns: &[ChartColumn]) -> Vec<u64> {
    columns
        .iter()
        .flat_map(|column| column.chart_ids.iter().copied())
        .collect()
}

impl Preset {
    pub fn horizontal(self) -> bool {
        self.horizontal
    }

    /// How many cards each column holds, left to right.
    pub fn rows(self) -> &'static [usize] {
        self.rows
    }

    /// Each column's share of the width, one per column.
    pub fn column_shares(self) -> Vec<u32> {
        if self.widths.is_empty() {
            vec![1; self.rows.len()]
        } else {
            self.widths.to_vec()
        }
    }

    pub fn charts(self) -> usize {
        self.rows.iter().sum()
    }

    /// Whether `columns` already is this shape, with the sizes it gives.
    pub fn matches(self, columns: &[ChartColumn]) -> bool {
        columns.len() == self.rows.len()
            && columns
                .iter()
                .zip(self.rows)
                .enumerate()
                .all(|(index, (column, &rows))| {
                    column.horizontal == self.horizontal
                        && column.chart_ids.len() == rows
                        && column.heights.is_empty()
                        && column.width == self.widths.get(index).copied()
                })
    }

    /// Which charts of `columns` stay: `first` takes the first place, which is the wide one where
    /// there is one, and the others follow in reading order.
    pub fn plan(self, columns: &[ChartColumn], first: Option<u64>) -> Plan {
        let mut keep = reading_order(columns);
        if let Some(position) = keep.iter().position(|&chart| Some(chart) == first) {
            let chart = keep.remove(position);
            keep.insert(0, chart);
        }
        let close = keep.split_off(keep.len().min(self.charts()));
        Plan {
            missing: self.charts() - keep.len(),
            keep,
            close,
        }
    }

    /// The columns of this shape holding `charts`, down each column and then to the next. Charts
    /// short of the shape leave its last places out.
    pub fn arrange(self, charts: &[u64], next_id: &mut u64) -> Vec<ChartColumn> {
        let mut rest = charts;
        let mut columns = Vec::new();
        for &rows in self.rows {
            let (here, after) = rest.split_at(rows.min(rest.len()));
            rest = after;
            if here.is_empty() {
                break;
            }
            let mut column = ChartColumn::new(*next_id, here.to_vec());
            column.horizontal = self.horizontal;
            columns.push(column);
            *next_id += 1;
        }
        if !self.widths.is_empty() {
            set_widths(&mut columns, self.widths);
        }
        columns
    }
}
