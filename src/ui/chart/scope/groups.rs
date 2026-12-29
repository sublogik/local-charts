//! Quick picks always operate on eligible destinations, not the whole layout.
use super::{Icon, Selection, Ui, egui, icons, kit, theme, tr};
use local_charts_market_core::{DataSource, InstrumentId, Timeframe};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub(super) enum By {
    Market,
    Interval,
    Feed,
}

impl By {
    fn title(self) -> &'static str {
        match self {
            Self::Market => tr!("Symbol"),
            Self::Interval => tr!("Interval"),
            Self::Feed => tr!("Data feed"),
        }
    }
    fn icon(self) -> Icon {
        match self {
            Self::Market => Icon::ChartLine,
            Self::Interval => Icon::Clock,
            Self::Feed => Icon::Exchange,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Group {
    pub(super) by: By,
    pub(super) label: String,
    pub(super) members: Vec<usize>,
    count: String,
}

impl<K: Copy + Eq> Selection<K> {
    pub(super) fn toggle(&mut self, index: usize, shift: bool) {
        if self.locked(index) || self.blocked(index) {
            return;
        }
        if shift && let Some((anchor, on)) = self.anchor {
            for i in anchor.min(index)..=anchor.max(index) {
                self.set(i, on);
            }
        } else {
            let on = !self.checked[index];
            self.checked[index] = on;
            self.anchor = Some((index, on));
        }
    }

    pub(super) fn invert(&mut self) {
        self.anchor = None;
        for i in 0..self.checked.len() {
            self.set(i, !self.checked[i]);
        }
    }

    pub(super) fn select_group(&mut self, group: &Group) {
        self.pick(super::Pick::None);
        for &i in &group.members {
            self.set(i, true);
        }
    }

    // The public ticker can describe several different contracts. Only compare
    // the source-qualified instrument, never its display label.
    pub(super) fn groups(&self) -> Vec<Group> {
        #[derive(Eq, PartialEq, Hash)]
        enum Key<'a> {
            Market(&'a InstrumentId),
            Interval(Timeframe),
            Feed(DataSource),
        }
        let mut result = vec![];
        for by in [By::Market, By::Interval, By::Feed] {
            let mut slots = HashMap::new();
            let mut batches: Vec<Vec<usize>> = Vec::new();
            for (index, choice) in self.choices.iter().enumerate() {
                let Some((market, time)) = &choice.market else {
                    continue;
                };
                if self.blocked(index) {
                    continue;
                }
                let key = match by {
                    By::Market => Key::Market(market),
                    By::Interval => Key::Interval(*time),
                    By::Feed => Key::Feed(market.source),
                };
                let slot = slots.entry(key).or_insert_with(|| {
                    batches.push(Vec::new());
                    batches.len() - 1
                });
                batches[*slot].push(index);
            }
            for members in batches {
                let choice = &self.choices[members[0]];
                let Some((market, _)) = &choice.market else {
                    continue;
                };
                // One row and the complete list already have direct controls.
                let count = members.len()
                    + usize::from(
                        self.keep_current && self.current.is_some_and(|i| !members.contains(&i)),
                    );
                if members.len() < 2 || count == self.choices.len() {
                    continue;
                }
                let feed = market.source.display_name();
                let label = match by {
                    By::Market => format!("{} · {feed}", choice.symbol),
                    By::Interval => choice.interval.clone(),
                    By::Feed => feed.into(),
                };
                result.push(Group {
                    by,
                    label,
                    count: count.to_string(),
                    members,
                });
            }
        }
        // Disambiguate contracts sharing a short label without exposing raw contract IDs.
        let mut names = HashMap::new();
        for group in &result {
            *names.entry((group.by, group.label.as_str())).or_insert(0) += 1;
        }
        let ambiguous: Vec<_> = result
            .iter()
            .enumerate()
            .filter(|(_, g)| names[&(g.by, g.label.as_str())] > 1)
            .map(|(index, _)| index)
            .collect();
        for index in ambiguous {
            let group = &mut result[index];
            let first = self.choices[group.members[0]].index;
            group.label = format!("#{first}   {}", group.label);
        }
        result
    }

    pub(super) fn group_menu(&mut self, ui: &mut Ui, reserve: f32) {
        let invert = tr!("Invert selection");
        let (icon, text, help) = if self.groups.is_empty() {
            (Icon::Switch, invert, invert)
        } else {
            (Icon::Filter, tr!("Groups"), tr!("Select a group"))
        };
        let trigger =
            if kit::push_button_width(ui, Some(icon), text) + reserve <= ui.available_width() {
                let button = kit::push_button(ui, Some(icon), text, true);
                super::accessibility::label(button, help).on_hover_text(help)
            } else {
                icons::button(ui, icon, 24., theme::text_secondary(), help)
            };
        if self.groups.is_empty() {
            if trigger.clicked() {
                self.invert();
                ui.ctx().request_repaint();
            }
            return;
        }
        if !trigger.clicked()
            && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&trigger))
        {
            return;
        }
        let groups = self.groups.clone();
        let mut rows: Vec<(&str, Option<&str>)> = vec![(invert, None)];
        for group in &groups {
            rows.push((group.by.title(), None));
            rows.push((&group.label, Some(&group.count)));
        }
        kit::fitted_menu_rows(ui, &trigger, egui::RectAlign::BOTTOM_END, &rows, |ui| {
            let height = (ui.ctx().content_rect().height() - 40.).max(96.);
            egui::ScrollArea::vertical()
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mut section = None;
                    for group in &groups {
                        if section != Some(group.by) {
                            kit::menu_heading(ui, group.by.title());
                            section = Some(group.by);
                        }
                        if kit::menu_item_with_shortcut(
                            ui,
                            group.by.icon(),
                            &group.label,
                            Some(&group.count),
                            true,
                            false,
                        ) {
                            self.select_group(group);
                            ui.close();
                        }
                    }
                    if !groups.is_empty() {
                        kit::menu_separator(ui);
                    }
                    if kit::menu_item(ui, Icon::Switch, invert, true, false) {
                        self.invert();
                        ui.close();
                    }
                });
        });
    }
}
