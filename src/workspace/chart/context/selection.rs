//! A bulk pick is deliberate. Carry complete folders during a copy, including
//! with the Object tree closed. Ordinary hand-picked drawings still copy loose.
use super::*;
use crate::workspace::chart::Chart;

pub(super) fn tree_rows(chart: &Chart) -> (String, Vec<chart::object_tree::Row>) {
    let venue = chart.source.name_beside(&chart.symbol);
    let name = chart.display_title();
    let title = format!("{name} · {venue}");
    let inputs = chart::object_tree::Inputs {
        title: &name,
        source: venue,
        indicators: &chart.indicators,
        scripts: chart.chart.pine_instances(),
        overlays: &chart.overlays,
        drawings: &chart.drawings,
        price: chart.chart.appearance().price_format(),
    };
    (title, chart::object_tree::every(&inputs))
}

impl ChartWorkspace {
    /// The chart menu always targets that chart, ignoring the tree search.
    pub(in crate::workspace) fn select_all_drawings(&mut self, chart_id: u64) {
        let Some(chart) = self
            .charts
            .iter()
            .find(|c| c.id == chart_id && c.is_market())
        else {
            return;
        };
        let ids = chart
            .drawings
            .iter()
            .filter(|d| d.tool().is_some() && !d.is_ruler())
            .map(Drawing::id)
            .collect();
        self.pick_drawings_together(chart_id, ids);
    }

    /// Match all leaves under the active filter, even under closed folders.
    /// A partially matching folder's heading contains *all* its ids, so never
    /// select its members by the heading alone.
    pub(super) fn select_listed_drawings(&mut self, chart_id: u64) {
        if self.context.tree_chart != Some(chart_id) || self.context.tree.filter.trim().is_empty() {
            self.select_all_drawings(chart_id);
            return;
        }
        let Some(chart) = self
            .charts
            .iter()
            .find(|c| c.id == chart_id && c.is_market())
        else {
            return;
        };
        let (_, all) = tree_rows(chart);
        let rows = chart::object_tree::matching(&all, &self.context.tree.filter);
        let ids = rows
            .iter()
            .filter_map(|row| match row.key {
                TreeKey::Drawing(id) if row.tool.is_some() => Some(id),
                _ => None,
            })
            .collect();
        self.pick_drawings_together(chart_id, ids);
    }

    fn pick_drawings_together(&mut self, chart_id: u64, ids: Vec<u64>) {
        self.focus_chart(chart_id);
        self.context.hover = self.context.hover.filter(|(id, _)| *id == chart_id);
        // An empty chart or search must also let go of any previous selection
        // in another chart. Otherwise the next Copy can carry the wrong market.
        let has_rows = !ids.is_empty();
        self.select_drawings(chart_id, ids);
        if has_rows {
            self.tools.mark_bulk_selection();
        }
        if self.context.tree_chart == Some(chart_id) {
            self.context.tree.anchor = None;
            self.context.tree.picked.clear();
        }
    }

    pub(in crate::workspace) fn clear_drawing_selection(&mut self, chart_id: u64) {
        if self
            .tools
            .selection()
            .is_some_and(|(id, _)| *id == chart_id)
        {
            self.tools.clear_selection();
        }
        if self.context.tree_chart == Some(chart_id) {
            self.context.tree.anchor = None;
            self.context.tree.picked.clear();
        }
    }
}
