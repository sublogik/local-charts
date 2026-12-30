//! The bottom panel borrows the original script tables without running any studies.
//! A saved preference belongs to the script. Which of its tables is open belongs to the UI.
use super::{Chart, ChartWorkspace, ScriptCommand};
use crate::i18n::tr;
use crate::model::pine::instance::PineInstance;
use crate::ui::pine::table_panel::{self, Entry};
use eframe::egui;
use local_charts_pine::outputs::TableOutput;

impl ChartWorkspace {
    fn current_tables<'a>(
        &self,
        chart: &'a Chart,
        instance: &PineInstance,
    ) -> Result<&'a [TableOutput], &'a str> {
        let candles = chart.adjustment.display(
            &chart.candles,
            self.replay.cut_for(chart, self.shared_timeframe),
        );
        let Some(last) = candles.last() else {
            return Err(tr!("Waiting for data"));
        };
        let Some(status) = chart.chart.current_pine_status(
            instance,
            &chart.symbol,
            chart.source,
            chart.timeframe_in(self.shared_timeframe),
            candles,
        ) else {
            return Err(tr!("Loading…"));
        };
        if let Some(error) = status.error {
            return Err(&error.message);
        }
        if chart
            .chart
            .last_script_bar(instance.id)
            .is_none_or(|time| time > last.open_time)
        {
            return Err(tr!("Loading…"));
        }
        Ok(&status.output.tables)
    }

    /// Even with no data a previously moved table must be movable back.
    pub(in crate::workspace) fn table_destination(
        &self,
        chart: &Chart,
        instance: &PineInstance,
    ) -> Option<bool> {
        if instance.tables_below {
            Some(true)
        } else {
            (instance.runs_on(Some(chart.timeframe_in(self.shared_timeframe)))
                && self
                    .current_tables(chart, instance)
                    .is_ok_and(|tables| tables.iter().any(|table| !table.cells.is_empty())))
            .then_some(false)
        }
    }

    pub(in crate::workspace) fn set_tables_below(
        &mut self,
        ctx: &egui::Context,
        chart: u64,
        instance: u64,
        below: bool,
    ) {
        if self.edit_script(chart, &ScriptCommand::tables_below(instance, below)) == Some(true) {
            if below {
                table_panel::select(ctx, self.id, (chart, instance));
            }
            ctx.request_repaint();
        }
    }

    pub(in crate::workspace) fn show_pine_tables(&mut self, ui: &mut egui::Ui) {
        // Candle table and script tables are separate tools. Give an explicitly
        // opened candle table priority until the user closes it.
        if self.context.table_chart.is_some() {
            return;
        }
        let mut entries = Vec::new();
        for (index, chart) in self.charts.iter().enumerate() {
            for instance in chart.chart.pine_instances().iter().filter(|i| {
                i.tables_below && i.runs_on(Some(chart.timeframe_in(self.shared_timeframe)))
            }) {
                let name = format!(
                    "{}  ·  {}  ·  {}  ·  {}",
                    index + 1,
                    chart.display_title(),
                    chart.timeframe_in(self.shared_timeframe).label(),
                    instance.name
                );
                entries.push(Entry {
                    key: (chart.id, instance.id),
                    name,
                    tables: self.current_tables(chart, instance),
                });
            }
        }
        if let Some((chart, instance)) = table_panel::show(ui, self.id, &entries) {
            self.set_tables_below(ui.ctx(), chart, instance, false);
        }
    }
}
