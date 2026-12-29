//! Destinations are the current tab's actual charts, in grid order, even in solo view.

use super::Chart;
use crate::ui::chart::scope::{Choice, Selection};
use crate::workspace::ChartWorkspace;
use local_charts_market_core::InstrumentId;
use std::hash::{DefaultHasher, Hash, Hasher};

impl ChartWorkspace {
    /// The index identifies a chart visually. The key identifies the actual object
    /// to edit, including two different copies of the same script or market.
    pub(in crate::workspace) fn chart_choice<K>(
        &self,
        index: usize,
        chart: &Chart,
        id: K,
        detail: String,
    ) -> Choice<K> {
        let timeframe = chart.timeframe_in(self.shared_timeframe);
        Choice {
            market: Some((InstrumentId::new(chart.source, &chart.symbol), timeframe)),
            id,
            index,
            symbol: chart.source.display_symbol(&chart.symbol),
            interval: timeframe.label(),
            detail,
        }
    }

    /// 1-based indices match the order used to navigate the layout. Count the
    /// entire grid before filtering to keep the same indices in every chooser.
    pub(in crate::workspace) fn charts_in_grid(&self) -> impl Iterator<Item = (usize, &Chart)> {
        self.columns
            .iter()
            .flat_map(|column| column.chart_ids())
            .enumerate()
            .filter_map(move |(index, id)| {
                self.charts
                    .iter()
                    .find(|chart| chart.id == *id)
                    .map(|chart| (index + 1, chart))
            })
    }

    /// What decides where an indicator's settings can go: every chart, its market, and what
    /// `more` adds of it. While it stays the same the list of places does.
    pub(in crate::workspace) fn places_key(
        &self,
        more: impl Fn(&Chart, &mut DefaultHasher),
    ) -> u64 {
        let mut key = DefaultHasher::new();
        for (index, chart) in self.charts_in_grid() {
            let market = (chart.source, &chart.symbol, chart.takes_indicators());
            let timeframe = chart.timeframe_in(self.shared_timeframe);
            (index, chart.id, market, timeframe).hash(&mut key);
            more(chart, &mut key);
        }
        key.finish()
    }

    pub(in crate::workspace) fn chart_selection(
        &self,
        current: u64,
        eligible: impl Fn(&Chart) -> bool,
    ) -> Selection {
        let choices = self
            .charts_in_grid()
            .filter(|(_, chart)| eligible(chart))
            .map(|(index, chart)| {
                let venue = chart.source.name_beside(&chart.symbol);
                self.chart_choice(index, chart, chart.id, venue.to_owned())
            })
            .collect();
        Selection::new(choices, current)
    }
}
