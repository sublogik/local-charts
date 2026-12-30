//! Protect drawings shown through another stock feed. A blanket removal
//! never includes them. Explicit removal and scope changes require a choice
//! about the original and are revalidated while the dialog is up.
use super::{ChartWorkspace, Drawing, DrawingCommand, is_lockable};
use crate::i18n::tr;
use crate::ui::icons::Icon;
use crate::ui::kit::dialog::{self, Dialog, Outcome};
use crate::workspace::chart::drawing_sets::is_shared;
use eframe::egui;

#[derive(Clone, Copy)]
enum Kind {
    Delete,
    LimitToChart,
    ChangeScope,
}

pub(super) struct PendingChange {
    pub(super) chart_id: u64,
    market: String,
    layout: Option<u64>,
    before: Vec<Drawing>,
    commands: Vec<DrawingCommand>,
    kind: Kind,
}

impl ChartWorkspace {
    /// The ids the chart's clear action can remove, the synced count among
    /// those, and whether other feeds' drawings were left alone.
    pub(super) fn clearable_drawings(&self, chart_id: u64) -> (Vec<u64>, usize, bool) {
        let Some(chart) = self.charts.iter().find(|c| c.id == chart_id) else {
            return Default::default();
        };
        let market = chart.drawing_market();
        let mut removed = Vec::new();
        let mut shared = 0;
        let mut peers = false;
        for drawing in chart.drawings.iter().filter(|d| is_lockable(d)) {
            if chart
                .drawings
                .from_another_feed(&market, drawing.stored_id())
            {
                peers = true;
            } else {
                removed.push(drawing.id());
                shared += usize::from(is_shared(drawing));
            }
        }
        (removed, shared, peers)
    }

    pub(in crate::workspace) fn guard_feed_change(
        &mut self,
        chart_id: u64,
        commands: Vec<DrawingCommand>,
    ) -> Option<Vec<DrawingCommand>> {
        let chart = self.charts.iter().find(|c| c.id == chart_id)?;
        let market = chart.drawing_market();
        if chart.drawings.would_mix_feeds(&market, &commands) {
            self.layout.report(
                tr!("Use drawings from the same feed and sync mode for this group.").to_owned(),
            );
            return None;
        }
        let mut guard = None;
        for cmd in &commands {
            let (id, kind) = match cmd {
                DrawingCommand::Remove(id) => (*id, Kind::Delete),
                DrawingCommand::Share {
                    id, reach: None, ..
                } => (*id, Kind::LimitToChart),
                DrawingCommand::Share { id, .. } => (*id, Kind::ChangeScope),
                _ => continue,
            };
            if chart.drawings.from_another_feed(&market, id) {
                guard = Some(kind);
                if matches!(kind, Kind::Delete) {
                    break;
                }
            }
        }
        let Some(kind) = guard else {
            return Some(commands);
        };
        let layout = self.sharing_layout();
        self.tools
            .pending_change
            .get_or_insert_with(|| PendingChange {
                chart_id,
                market,
                layout,
                before: chart.drawings.without_rulers(),
                commands,
                kind,
            });
        None
    }

    pub(super) fn confirm_feed_change(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.tools.pending_change else {
            return;
        };
        let (icon, title, body, accept) = match pending.kind {
            Kind::Delete => (
                Icon::Trash,
                tr!("Remove drawings from other feeds?"),
                tr!(
                    "Your selection includes drawings from another feed. Removing them also deletes the originals on every synced chart."
                ),
                tr!("Remove drawings"),
            ),
            Kind::LimitToChart => (
                Icon::Globe,
                tr!("Keep drawings only on this chart?"),
                tr!(
                    "This removes the originals from their other feed and keeps the drawings only on this chart."
                ),
                tr!("Keep here only"),
            ),
            Kind::ChangeScope => (
                Icon::Globe,
                tr!("Change sync on another feed?"),
                tr!("The new sync mode will also apply to the originals on the other feed."),
                tr!("Change sync"),
            ),
        };
        let mut spec = Dialog::new(icon, crate::ui::kit::RED, title, body, accept);
        spec.cautious = true;
        spec.destructive = true;
        if let Some(outcome) =
            dialog::show(ctx, egui::Id::unique("drawing-feed-confirm"), &spec, |_| {})
        {
            self.finish_feed_change(outcome == Outcome::Accepted);
        }
    }

    pub(super) fn finish_feed_change(&mut self, accept: bool) {
        let Some(pending) = self.tools.pending_change.take().filter(|_| accept) else {
            return;
        };
        self.follow_shared_drawings();
        let PendingChange {
            chart_id,
            market,
            layout,
            before,
            commands,
            ..
        } = pending;
        if self.sharing_layout() != layout
            || !self.charts.iter().any(|chart| {
                chart.id == chart_id
                    && chart.drawing_market() == market
                    && chart.drawings.without_rulers() == before
            })
        {
            self.layout.report(
                tr!("The drawings changed while you were deciding. Select them again.").to_owned(),
            );
            return;
        }
        let mut selected = self.tools.selected_on(chart_id);
        for cmd in &commands {
            match cmd {
                DrawingCommand::Share { id, new_id, .. } => {
                    for selected_id in &mut selected {
                        if selected_id == id {
                            *selected_id = *new_id;
                        }
                    }
                }
                DrawingCommand::Remove(id) => selected.retain(|selected_id| selected_id != id),
                _ => {}
            }
        }
        if self.commit_drawing_commands(chart_id, commands) && !selected.is_empty() {
            self.tools.select(chart_id, selected);
        }
    }
}
