//! One definition, one event destination, independent evaluation per market.
//! A member is a leaf rule. Its id is the parent's, so opening, turning off
//! and webhooks always lead back to the single definition in the editor.

use super::{AlertAsset, AlertCondition, PriceAlert, PriceUnit};
use crate::model::watchlist::{EntryId, Watchlist, WatchlistInstrument};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Member {
    entry: EntryId,
    pub rule: PriceAlert,
}

impl PriceAlert {
    pub(super) fn anchor_member(&mut self, price: f64) {
        if !self.awaiting_reference || !price.is_finite() || price == 0. {
            return;
        }
        self.condition = match self.condition {
            AlertCondition::RisesBy { percent, .. } => AlertCondition::rises_by(percent, price),
            AlertCondition::FallsBy { percent, .. } => AlertCondition::falls_by(percent, price),
            _ => return,
        };
        self.awaiting_reference = false;
    }

    fn new_member(&self, item: &WatchlistInstrument, joined: i64) -> Member {
        let mut rule = self.duplicate(joined);
        rule.id = self.id;
        rule.asset = AlertAsset::new(item.instrument.clone(), &item.label, &item.name);
        rule.unit = PriceUnit::Quote;
        rule.watch.list = None;
        rule.awaiting_reference = matches!(
            rule.condition,
            AlertCondition::RisesBy { .. } | AlertCondition::FallsBy { .. }
        );
        // Webhooks use the parent. No endpoint is stored per market.
        rule.webhook_endpoint_ids.clear();
        rule.webhook_message = None;
        Member {
            entry: item.id,
            rule,
        }
    }

    /// Members decide the sound and note when a trade or a completed bar
    /// fires. Keep their own prices and progress, and webhooks on the parent.
    pub(super) fn sync_member_notifications(&mut self) -> bool {
        let mut changed = false;
        for member in &mut self.members {
            let rule = &mut member.rule;
            if rule.note != self.note || rule.sound_choice != self.sound_choice {
                rule.note.clone_from(&self.note);
                rule.sound_choice = self.sound_choice;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn follow_list(&mut self, list: Option<&Watchlist>, now: i64) -> bool {
        let Some(list) = list else {
            let changed = !self.list_name.is_empty() || !self.members.is_empty();
            self.members.clear();
            self.list_name.clear();
            return changed;
        };
        let entries = || list.instruments().filter(|row| row.card.is_none());
        if self.list_name == list.name
            && self
                .members
                .iter()
                .map(|m| (m.entry, &m.rule.asset.instrument))
                .eq(entries().map(|row| (row.id, &row.instrument)))
        {
            return false;
        }
        let mut previous: HashMap<_, _> = std::mem::take(&mut self.members)
            .into_iter()
            .map(|m| (m.entry, m))
            .collect();
        let joined = self.watch_from().max(list.updated_at_ms.min(now));
        self.members = entries()
            .map(|row| {
                previous
                    .remove(&row.id)
                    .filter(|m| m.rule.asset.instrument == row.instrument)
                    .unwrap_or_else(|| self.new_member(row, joined))
            })
            .collect();
        self.list_name.clone_from(&list.name);
        true
    }

    pub fn markets(&self) -> impl Iterator<Item = &Self> {
        (self.watch.list.is_none())
            .then_some(self)
            .into_iter()
            .chain(self.members.iter().map(|member| &member.rule))
    }
}
