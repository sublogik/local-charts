//! Price-alert persistence: the runtime snapshot, the GUI -> runtime command queue, and the
//! sidebar bell's "seen" timestamp. Ported from `AlertRuntimePersistence.swift` +
//! `UnseenAlertsStore.swift`.

mod quotes;

use crate::model::alert::AlertId;
use crate::model::alert::batch::{SelectedRule, SelectionChange};
use crate::model::alert::feed::LAST_SEEN_KEY;
use crate::model::alert::preset::NamedPreset;
use crate::model::alert::unsaved::Unsaved;
use crate::model::alert::{
    AlertCommandRejection, AlertNotificationSettings, AlertPersistenceSnapshot,
    AlertRuntimeCommand, AlertRuntimeHealth, AlertTriggerEvent, PriceAlert,
};
use crate::store::{Document, Store, undecodable};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use std::collections::BTreeSet;

const KEY_PRESETS: &str = "alerts.deliveryPresets";
const KEY_REVISION: &str = "alert.revision";
const KEY_SETTINGS: &str = "alert.settings";
const KEY_PROCESSED_COMMAND_IDS: &str = "alert.processedCommandIDs";
const KEY_REJECTED_COMMANDS: &str = "alert.rejectedCommands";
const KEY_HEALTH: &str = "alert.health";

/// One save of a running alert runtime: what it changed since the last.
pub(crate) struct AlertChanges<'a> {
    pub snapshot: &'a AlertPersistenceSnapshot,
    pub unsaved: &'a Unsaved,
    pub revision: u64,
    /// Also the alerts whose price only drifted.
    pub with_drift: bool,
    pub with_health: bool,
    /// The commands `snapshot` already holds the effect of.
    pub command_ids: &'a [u64],
}

impl Document for PriceAlert {
    fn document_id(&self) -> String {
        self.id.to_string()
    }
}

impl Store {
    /// The runner has its own connection. A slow chart transaction must not
    /// hold its mutex, and a locked writer should leave time to retry.
    pub(crate) fn alert_connection(&self) -> rusqlite::Result<crate::store::SharedStore> {
        let path = self
            .connection
            .path()
            .filter(|s| !s.is_empty())
            .ok_or(rusqlite::Error::InvalidPath(Default::default()))?;
        let store = Store::open(std::path::Path::new(path))?;
        store
            .connection
            .busy_timeout(std::time::Duration::from_millis(15))?;
        store
            .connection
            .pragma_update(None, "synchronous", "FULL")?;
        Ok(std::sync::Arc::new(std::sync::Mutex::new(store)))
    }

    /// The runtime checks the definition the person saw, even if another
    /// window saves a replacement between confirmation and delivery.
    pub(crate) fn enqueue_alert_delete(
        &self,
        original: Box<PriceAlert>,
        now: i64,
    ) -> rusqlite::Result<()> {
        self.apply_alert_selection(
            SelectionChange::Delete,
            &[SelectedRule::Price(original)],
            now,
        )
    }

    /// Commit the requested set in one transaction. Price rules are owned by the
    /// runtime, which checks each original definition again before applying it.
    /// Script rules are protected by their stored revisions.
    pub(crate) fn apply_alert_selection(
        &self,
        change: SelectionChange,
        targets: &[SelectedRule],
        now: i64,
    ) -> rusqlite::Result<()> {
        use crate::model::alert::{
            AlertPrecondition, AlertRuntimeCommandPayload, AlertState, pine::PineAlertState,
        };
        use rusqlite::Error::QueryReturnedNoRows as Changed;
        self.in_transaction(|| {
            for target in targets {
                match target {
                    SelectedRule::Price(alert) => {
                        if !change.price(alert.state) {
                            return Err(Changed);
                        }
                        let id = alert.id;
                        let payload = match change {
                            SelectionChange::Delete => AlertRuntimeCommandPayload::Delete(id),
                            SelectionChange::Pause | SelectionChange::Resume => {
                                AlertRuntimeCommandPayload::SetState {
                                    id,
                                    state: if change == SelectionChange::Pause {
                                        AlertState::Paused
                                    } else {
                                        AlertState::Active
                                    },
                                    baseline: None,
                                }
                            }
                        };
                        self.enqueue_alert_command(
                            &AlertRuntimeCommand::new(payload, now)
                                .with_precondition(AlertPrecondition::Unchanged(alert.clone())),
                        )?;
                    }
                    SelectedRule::Script {
                        id,
                        revision,
                        state,
                        ..
                    } => {
                        let mut script = self.pine_alert(*id)?.ok_or(Changed)?;
                        let expires = script.snapshot.as_ref().and_then(|s| s.expires_at_ms);
                        if script.state != *state
                            || script.snapshot.as_ref().map(|s| s.revision) != *revision
                            || !change.script(script.state, *revision, expires, now)
                        {
                            return Err(Changed);
                        }
                        let applied = if change == SelectionChange::Delete {
                            self.delete_pine_alert(*id, *revision)?
                        } else {
                            script.state = if change == SelectionChange::Pause {
                                PineAlertState::Paused
                            } else {
                                PineAlertState::Active
                            };
                            self.update_pine_alert(&script, revision.ok_or(Changed)?)?
                        };
                        if !applied {
                            return Err(Changed);
                        }
                    }
                }
            }
            Ok(())
        })
    }

    /// Used only when the editor opens the library or mutates a preset. Reject a
    /// malformed list rather than replacing definitions the current build cannot read.
    pub(crate) fn alert_presets(&self) -> rusqlite::Result<Vec<NamedPreset>> {
        Ok(self.setting_strict(KEY_PRESETS)?.unwrap_or_default())
    }

    pub(crate) fn add_alert_preset(&self, item: &NamedPreset) -> rusqlite::Result<bool> {
        self.in_transaction(|| {
            let mut items = self.alert_presets()?;
            if item.name.trim().is_empty() || items.iter().any(|old| old.same_name(item)) {
                return Ok(false);
            }
            items.push(item.clone());
            items.sort_by_cached_key(|item| item.name.to_lowercase());
            self.set_setting(KEY_PRESETS, &items)?;
            Ok(true)
        })
    }

    /// Remove only the exact version that was confirmed, even if a second editor
    /// replaced a preset with the same name in the meantime.
    pub(crate) fn remove_alert_preset(&self, item: &NamedPreset) -> rusqlite::Result<bool> {
        self.in_transaction(|| {
            let mut items = self.alert_presets()?;
            let Some(at) = items.iter().position(|old| old == item) else {
                return Ok(false);
            };
            items.remove(at);
            self.set_setting(KEY_PRESETS, &items)?;
            Ok(true)
        })
    }

    /// Script delivery needs the global preferences without loading the entire price history.
    pub(crate) fn pine_notification_settings(&self) -> rusqlite::Result<AlertNotificationSettings> {
        Ok(self.setting_strict(KEY_SETTINGS)?.unwrap_or_default())
    }

    /// `None` until a runtime has saved once. An unreadable row or setting must stop the runtime
    /// from replacing the snapshot with incomplete data.
    pub fn load_alert_snapshot(&self) -> rusqlite::Result<Option<AlertPersistenceSnapshot>> {
        self.load_alert_state().map(|(snapshot, _)| snapshot)
    }

    pub(crate) fn load_alert_state(
        &self,
    ) -> rusqlite::Result<(Option<AlertPersistenceSnapshot>, i64)> {
        self.read_alerts(|| {
            let mut snapshot = self.read_alert_snapshot()?;
            let sequence = self.quote_sequence()?;
            if sequence > 0
                && let Some(snapshot) = &mut snapshot
            {
                crate::model::alert::unsaved::restore_positions(
                    &mut snapshot.alerts,
                    self.alert_prices_after(0)?,
                    &mut BTreeSet::new(),
                );
            }
            Ok((snapshot, sequence))
        })
    }

    fn read_alerts<T>(&self, read: impl FnOnce() -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        // Pin a single WAL snapshot. A heartbeat written between the revision
        // and the rows must never make the reader mix two different commits.
        let transaction = self
            .connection
            .is_autocommit()
            .then(|| self.connection.unchecked_transaction())
            .transpose()?;
        let snapshot = read()?;
        if let Some(transaction) = transaction {
            transaction.commit()?;
        }
        Ok(snapshot)
    }

    fn read_alert_snapshot(&self) -> rusqlite::Result<Option<AlertPersistenceSnapshot>> {
        let Some(revision) = self.setting_strict::<u64>(KEY_REVISION)? else {
            return Ok(None);
        };
        Ok(Some(AlertPersistenceSnapshot {
            revision,
            alerts: self.documents_strict("price_alert")?,
            history: self.payloads_strict("SELECT payload FROM alert_event ORDER BY rowid")?,
            settings: self
                .setting_strict::<AlertNotificationSettings>(KEY_SETTINGS)?
                .unwrap_or_default(),
            processed_command_ids: self
                .setting_strict::<Vec<u64>>(KEY_PROCESSED_COMMAND_IDS)?
                .unwrap_or_default(),
            rejected_commands: self
                .setting_strict::<Vec<AlertCommandRejection>>(KEY_REJECTED_COMMANDS)?
                .unwrap_or_default(),
            health: self
                .setting_strict::<AlertRuntimeHealth>(KEY_HEALTH)?
                .unwrap_or_default(),
        }))
    }

    /// The revision of the stored snapshot: cheap to ask before loading it. `None` as
    /// [`Self::load_alert_snapshot`].
    pub(crate) fn alert_revision(&self) -> rusqlite::Result<Option<u64>> {
        self.setting_strict(KEY_REVISION)
    }

    pub(crate) fn alert_health(&self) -> rusqlite::Result<AlertRuntimeHealth> {
        Ok(self.setting_strict(KEY_HEALTH)?.unwrap_or_default())
    }

    /// The lease protects evaluation. A revision check in the same transaction as the
    /// write also protects against loading the snapshot before acquiring the lease.
    pub(crate) fn commit_alerts(
        &self,
        expected: Option<u64>,
        sequence: i64,
        save: impl FnOnce() -> rusqlite::Result<()>,
    ) -> rusqlite::Result<i64> {
        self.in_transaction(|| {
            if self.alert_revision()? != expected || self.quote_sequence()? != sequence {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            save()?;
            self.quote_sequence()
        })
    }

    /// The health alone, which leaves the revision where it is: a heartbeat is no reason for
    /// another process to read every alert again.
    pub(crate) fn save_alert_health(&self, health: &AlertRuntimeHealth) -> rusqlite::Result<()> {
        self.set_setting(KEY_HEALTH, health)
    }

    /// Writes what the runtime changed since its last save, and nothing else, in one transaction
    /// with the acknowledgement of the commands that asked for it. Only for the process that owns
    /// the runtime, whose snapshot was loaded from this store or saved to it: every other row is
    /// as it left it. A row this version cannot read is never written over or removed: the save
    /// fails and its commands stay queued.
    pub(crate) fn save_alert_changes(&self, changes: &AlertChanges) -> rusqlite::Result<()> {
        let AlertChanges {
            snapshot,
            unsaved,
            revision,
            with_drift,
            with_health,
            command_ids,
        } = *changes;
        self.in_transaction(|| {
            let mut rows = &unsaved.alerts | &unsaved.deleted;
            if with_drift {
                rows.extend(&unsaved.drifted);
            }
            if !rows.is_empty() {
                self.write_alert_rows(&snapshot.alerts, &rows, &unsaved.deleted)?;
            }
            self.write_alert_events(&snapshot.history, unsaved)?;
            self.set_setting(KEY_REVISION, &revision)?;
            if unsaved.settings {
                self.set_setting(KEY_SETTINGS, &snapshot.settings)?;
            }
            if unsaved.commands {
                self.set_setting(KEY_PROCESSED_COMMAND_IDS, &snapshot.processed_command_ids)?;
                self.set_setting(KEY_REJECTED_COMMANDS, &snapshot.rejected_commands)?;
            }
            if with_health {
                self.set_setting(KEY_HEALTH, &snapshot.health)?;
            }
            self.acknowledge_alert_commands(command_ids)
        })
    }

    /// Brings the stored rows named in `rows` in line with `alerts`. A new alert goes to the end,
    /// where the runtime put it; so does one that was deleted and saved again under its id.
    fn write_alert_rows(
        &self,
        alerts: &[PriceAlert],
        rows: &BTreeSet<AlertId>,
        deleted: &BTreeSet<AlertId>,
    ) -> rusqlite::Result<()> {
        // With sync on, the upload intent commits with the rows or not at all. The tracking takes
        // the rows before and after a write. Those that changed are enough, unless some go: how
        // much of the table that is decides whether the deletes wait for confirmation.
        let every_row = if deleted.is_empty() {
            None
        } else {
            self.tracked_old_rows("price_alert")?
        };
        let mut old = Vec::new();
        let mut find = self
            .connection
            .prepare_cached("SELECT payload FROM price_alert WHERE id = ?1")?;
        for id in rows {
            let id = id.to_string();
            let payload: Option<String> = find.query_row([&id], |row| row.get(0)).optional()?;
            if let Some(payload) = payload {
                serde_json::from_str::<PriceAlert>(&payload).map_err(undecodable)?;
                old.push((id, payload));
            }
        }
        for id in deleted {
            self.connection
                .prepare_cached("DELETE FROM price_alert WHERE id = ?1")?
                .execute([id.to_string()])?;
        }
        let mut update = self
            .connection
            .prepare_cached("UPDATE price_alert SET payload = ?2 WHERE id = ?1")?;
        let mut new = Vec::new();
        for alert in alerts.iter().filter(|alert| rows.contains(&alert.id)) {
            let (id, payload) = (alert.document_id(), json(alert)?);
            if update.execute([&id, &payload])? == 0 {
                self.connection
                    .prepare_cached(
                        "INSERT INTO price_alert (id, position, payload) VALUES
                            (?1, (SELECT COALESCE(MAX(position) + 1, 0) FROM price_alert), ?2)",
                    )?
                    .execute([&id, &payload])?;
            }
            new.push((id, 0, payload));
        }
        if let Some(every_row) = every_row {
            let changed: BTreeSet<String> = rows.iter().map(ToString::to_string).collect();
            let kept = every_row.iter().filter(|(id, _)| !changed.contains(id));
            new.extend(kept.map(|(id, payload)| (id.clone(), 0, payload.clone())));
            self.track_documents("price_alert", &every_row, &new)
        } else if self.sync_enabled() {
            self.track_documents("price_alert", &old, &new)
        } else {
            Ok(())
        }
    }

    /// Appends the new triggers and rewrites those delivered since they were stored.
    fn write_alert_events(
        &self,
        history: &[AlertTriggerEvent],
        unsaved: &Unsaved,
    ) -> rusqlite::Result<()> {
        if unsaved.history_cleared {
            self.clear_alert_events()?;
        }
        if unsaved.fired.is_empty() && unsaved.redelivered.is_empty() {
            return Ok(());
        }
        for event in history {
            if unsaved.fired.contains(&event.id)
                || (unsaved.redelivered.contains(&event.id) && !self.rewrite_alert_event(event)?)
            {
                self.append_alert_event(event)?;
            }
        }
        Ok(())
    }

    fn clear_alert_events(&self) -> rusqlite::Result<()> {
        self.payloads_strict::<AlertTriggerEvent>(
            "SELECT payload FROM alert_event ORDER BY rowid",
        )?;
        self.connection.execute("DELETE FROM alert_event", [])?;
        Ok(())
    }

    fn append_alert_event(&self, event: &AlertTriggerEvent) -> rusqlite::Result<()> {
        self.connection
            .prepare_cached(
                "INSERT INTO alert_event (alert_id, timestamp, payload) VALUES (?1, ?2, ?3)",
            )?
            .execute(params![
                event.alert_id.to_string(),
                event.timestamp_ms,
                json(event)?,
            ])?;
        Ok(())
    }

    /// Writes `event` over its stored row; false when there is none. The table has no column for
    /// the event's id, so the row is found among those its alert fired at that time.
    fn rewrite_alert_event(&self, event: &AlertTriggerEvent) -> rusqlite::Result<bool> {
        let mut statement = self.connection.prepare_cached(
            "SELECT rowid, payload FROM alert_event WHERE alert_id = ?1 AND timestamp = ?2",
        )?;
        let rows = statement
            .query_map(
                params![event.alert_id.to_string(), event.timestamp_ms],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (rowid, payload) in rows {
            let stored: AlertTriggerEvent = serde_json::from_str(&payload).map_err(undecodable)?;
            if stored.id == event.id {
                self.connection
                    .prepare_cached("UPDATE alert_event SET payload = ?2 WHERE rowid = ?1")?
                    .execute(params![rowid, json(event)?])?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn acknowledge_alert_commands(&self, ids: &[u64]) -> rusqlite::Result<()> {
        for id in ids {
            self.connection.execute(
                "DELETE FROM alert_command WHERE id = ?1",
                params![id.to_string()],
            )?;
        }
        Ok(())
    }

    /// Writes the whole snapshot in one pass, in place of whatever is stored: a runtime's first
    /// save. From then on it saves what changes ([`Self::save_alert_changes`]).
    pub fn save_alert_snapshot_and_acknowledge(
        &self,
        snapshot: &AlertPersistenceSnapshot,
        command_ids: &[u64],
    ) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            self.replace_documents("price_alert", &snapshot.alerts)?;
            self.connection
                .execute("DELETE FROM alert_quote_checkpoint", [])?;
            self.clear_alert_events()?;
            for event in &snapshot.history {
                self.append_alert_event(event)?;
            }
            self.set_setting(KEY_REVISION, &snapshot.revision)?;
            self.set_setting(KEY_SETTINGS, &snapshot.settings)?;
            self.set_setting(KEY_PROCESSED_COMMAND_IDS, &snapshot.processed_command_ids)?;
            self.set_setting(KEY_REJECTED_COMMANDS, &snapshot.rejected_commands)?;
            self.set_setting(KEY_HEALTH, &snapshot.health)?;
            self.acknowledge_alert_commands(command_ids)
        })
    }

    /// Makes every later `enqueue_alert_command` fail, as a full disk or a locked database would.
    #[cfg(test)]
    pub(crate) fn break_alert_queue(&self) {
        self.connection
            .execute("DROP TABLE alert_command", [])
            .expect("drop the alert queue");
    }

    /// Enqueues a change for whoever owns the runtime. Idempotent by command id.
    pub fn enqueue_alert_command(&self, command: &AlertRuntimeCommand) -> rusqlite::Result<()> {
        self.connection.execute(
            "INSERT OR IGNORE INTO alert_command (id, created_at, payload) VALUES (?1, ?2, ?3)",
            params![
                command.id.to_string(),
                command.created_at_ms,
                json(command)?,
            ],
        )?;
        Ok(())
    }

    /// Oldest first. A row that no longer decodes is left queued (it can never be acknowledged)
    /// and simply omitted here.
    #[cfg(test)]
    pub fn pending_alert_commands(&self) -> Vec<AlertRuntimeCommand> {
        self.payloads("SELECT payload FROM alert_command ORDER BY created_at, rowid")
    }

    /// Clock corrections must not move a pause or delete before the save
    /// that created the rule. Row order is the order of acceptance.
    pub(crate) fn alert_inputs(
        &self,
    ) -> rusqlite::Result<(std::collections::HashSet<u64>, Vec<AlertRuntimeCommand>)> {
        Ok((
            self.muted_alerts_strict()?,
            self.payloads_strict("SELECT payload FROM alert_command ORDER BY rowid")?,
        ))
    }

    /// The sidebar bell's last-seen timestamp, epoch ms. See `alert_feed::UnseenAlerts`.
    pub fn last_seen_at(&self) -> Option<i64> {
        self.setting(LAST_SEEN_KEY)
    }

    pub fn set_last_seen_at(&self, ms: i64) -> rusqlite::Result<()> {
        self.set_setting(LAST_SEEN_KEY, &ms)
    }
}

fn json<T: Serialize>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{
        AlertAsset, AlertCondition, AlertEventOrigin, AlertRuntimeCommandPayload,
        AlertTriggerEvent, PriceUnit,
    };
    use local_charts_market_core::{DataSource, InstrumentId};

    fn asset() -> AlertAsset {
        AlertAsset::new(
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTCUSDT",
            "Bitcoin",
        )
    }

    fn alert(id: u64) -> PriceAlert {
        let mut alert = PriceAlert::new(
            asset(),
            AlertCondition::CrossesAbove { target: 50_000.0 },
            1_000,
        );
        alert.id = id;
        alert
    }

    #[test]
    fn mixed_alert_changes_commit_together_and_never_resume_stale_or_spent_rules() {
        use crate::model::alert::{
            AlertState,
            pine::{PineAlertSnapshot, PineAlertState},
        };
        let store = Store::open_in_memory().unwrap();
        let mut script = crate::store::pine::tests::subscription(77);
        script.source = "indicator('Market')\nalert('condition')".to_owned();
        script.snapshot = Some(PineAlertSnapshot {
            revision: 1,
            expires_at_ms: Some(5_000),
            ..Default::default()
        });
        store.insert_pine_alert(&script).unwrap();
        let target = |state, rev| SelectedRule::Script {
            id: 77,
            revision: Some(rev),
            state,
            name: String::new(),
        };
        let price = SelectedRule::Price(Box::new(alert(12)));
        let active = target(PineAlertState::Active, 1);
        store
            .apply_alert_selection(
                SelectionChange::Pause,
                &[price.clone(), active.clone()],
                1_000,
            )
            .unwrap();
        let pending = store.pending_alert_commands();
        assert_eq!(pending.len(), 1);
        assert!(pending[0].precondition.is_some());
        assert!(matches!(
            pending[0].payload,
            AlertRuntimeCommandPayload::SetState {
                id: 12,
                state: AlertState::Paused,
                ..
            }
        ));
        let row = store.pine_alert(77).unwrap().unwrap();
        assert_eq!(row.state, PineAlertState::Paused);
        let paused = target(row.state, row.snapshot.unwrap().revision);
        assert!(
            store
                .apply_alert_selection(SelectionChange::Delete, &[price.clone(), active], 2_000)
                .is_err()
        );
        assert_eq!(
            store.pending_alert_commands().len(),
            1,
            "a stale script revision rolls back the price command"
        );
        assert!(
            store
                .apply_alert_selection(
                    SelectionChange::Resume,
                    std::slice::from_ref(&paused),
                    5_000
                )
                .is_err()
        );
        assert!(!SelectionChange::Resume.price(AlertState::Triggered));
        assert!(!SelectionChange::Resume.script(PineAlertState::Paused, None, None, 2_000));
        assert!(!SelectionChange::Resume.script(PineAlertState::Triggered, Some(1), None, 2_000));
        store
            .apply_alert_selection(SelectionChange::Resume, &[paused], 4_999)
            .unwrap();
        let row = store.pine_alert(77).unwrap().unwrap();
        assert_eq!(row.state, PineAlertState::Active);
        store
            .apply_alert_selection(
                SelectionChange::Delete,
                &[price, target(row.state, row.snapshot.unwrap().revision)],
                6_000,
            )
            .unwrap();
        assert!(store.pine_alert(77).unwrap().is_none());
        assert_eq!(store.pending_alert_commands().len(), 2);
    }

    #[test]
    fn saved_alert_presets_resist_stale_deletions_and_corrupt_settings() {
        use crate::model::alert::preset::{AlertPreset, Fields};
        let store = Store::open_in_memory().unwrap();
        let mut item = NamedPreset {
            name: "Opening".to_owned(),
            settings: AlertPreset {
                schedule: None,
                fields: Fields::Script {
                    desktop: true,
                    sound: true,
                },
            },
        };
        let first = item.clone();
        assert!(store.add_alert_preset(&first).unwrap());
        item.name = "opening".into();
        assert!(!store.add_alert_preset(&item).unwrap());
        assert!(store.remove_alert_preset(&first).unwrap());
        item.settings.schedule = Some(Default::default());
        assert!(store.add_alert_preset(&item).unwrap());
        assert!(!store.remove_alert_preset(&first).unwrap());
        assert_eq!(store.alert_presets().unwrap(), vec![item.clone()]);
        store.set_setting(KEY_PRESETS, &"future format").unwrap();
        assert!(store.add_alert_preset(&first).is_err());
        assert!(store.remove_alert_preset(&item).is_err());
        assert_eq!(
            store.setting::<String>(KEY_PRESETS).as_deref(),
            Some("future format")
        );
    }

    #[test]
    fn runtime_obeys_enqueue_order_across_a_clock_change_and_stops_on_an_unreadable_mute() {
        let store = Store::open_in_memory().unwrap();
        let rule = alert(42);
        let save = AlertRuntimeCommand::new(
            AlertRuntimeCommandPayload::Save {
                alert: Box::new(rule),
                baseline: None,
            },
            20,
        );
        let delete = AlertRuntimeCommand::new(AlertRuntimeCommandPayload::Delete(42), 10);
        store.enqueue_alert_command(&save).unwrap();
        store.enqueue_alert_command(&delete).unwrap();
        store.set_alert_local("bad-id", false, "elsewhere").unwrap();
        assert!(store.alert_inputs().is_err());
        store.remove_alert_local("bad-id").unwrap();
        store.set_alert_local("42", false, "elsewhere").unwrap();
        let (muted, changes) = store.alert_inputs().unwrap();
        assert!(muted.contains(&42));
        assert_eq!(changes, [save, delete]);
        store.break_alert_queue();
        assert!(store.alert_inputs().is_err());
    }

    #[test]
    fn reading_a_snapshot_observes_its_callers_transaction() {
        let store = Store::open_in_memory().unwrap();
        let snapshot = AlertPersistenceSnapshot {
            revision: 9,
            alerts: vec![alert(1)],
            ..Default::default()
        };
        store
            .in_transaction(|| -> rusqlite::Result<()> {
                store.save_alert_snapshot_and_acknowledge(&snapshot, &[])?;
                assert_eq!(store.load_alert_snapshot()?.unwrap(), snapshot);
                Err(rusqlite::Error::InvalidQuery)
            })
            .unwrap_err();
        assert!(store.load_alert_snapshot().unwrap().is_none());
    }

    #[test]
    fn snapshot_is_none_until_saved_then_round_trips() {
        let store = Store::open_in_memory().expect("open");
        assert!(store.load_alert_snapshot().expect("load").is_none());

        let mut snapshot = AlertPersistenceSnapshot::default();
        snapshot.revision = 3;
        snapshot.alerts = vec![alert(7)];
        snapshot.history = vec![AlertTriggerEvent {
            id: 11,
            alert_id: 7,
            asset: snapshot.alerts[0].asset.clone(),
            observed_value: 50_001.0,
            target: 50_000.0,
            unit: PriceUnit::Quote,
            timestamp_ms: 2_000,
            quote_fingerprint: "fp".into(),
            origin: AlertEventOrigin::Live,
            delivery: Default::default(),
            sound: None,
        }];
        snapshot.settings.macos_notifications_enabled = false;
        snapshot.processed_command_ids = vec![1, 2];
        store
            .save_alert_snapshot_and_acknowledge(&snapshot, &[])
            .expect("save");
        // Builds up to 0.6.0-rc.55 wrote a `candle` with each event, always null.
        let older = store
            .connection
            .execute(
                "UPDATE alert_event SET payload = json_set(payload, '$.candle', NULL)",
                [],
            )
            .expect("an event as an older build wrote it");
        assert_eq!(older, 1);

        let loaded = store.load_alert_snapshot().expect("load").expect("loaded");
        assert_eq!(loaded.revision, 3);
        assert_eq!(loaded.alerts.len(), 1);
        assert_eq!(loaded.history.len(), 1);
        assert!(!loaded.settings.macos_notifications_enabled);
        assert_eq!(loaded.processed_command_ids, vec![1, 2]);
    }

    #[test]
    fn commands_are_acknowledged_only_with_a_saved_snapshot() {
        let store = Store::open_in_memory().expect("open");
        let command = AlertRuntimeCommand::new(AlertRuntimeCommandPayload::Delete(9), 1_000);
        store.enqueue_alert_command(&command).expect("enqueue");
        store.enqueue_alert_command(&command).expect("idempotent");
        assert_eq!(store.pending_alert_commands().len(), 1);
        store
            .connection
            .execute_batch(
                "CREATE TRIGGER reject_alert_revision BEFORE INSERT ON setting
             WHEN NEW.key = 'alert.revision' BEGIN SELECT RAISE(ABORT, 'save failed'); END;",
            )
            .expect("trigger");
        let snapshot = AlertPersistenceSnapshot::default();
        assert!(
            store
                .save_alert_snapshot_and_acknowledge(&snapshot, &[command.id])
                .is_err()
        );
        assert_eq!(store.pending_alert_commands().len(), 1);
        assert!(store.load_alert_snapshot().expect("load").is_none());
        store
            .connection
            .execute_batch("DROP TRIGGER reject_alert_revision")
            .expect("drop trigger");
        store
            .save_alert_snapshot_and_acknowledge(&snapshot, &[command.id])
            .expect("save");
        assert!(store.pending_alert_commands().is_empty());
    }

    #[test]
    fn unreadable_event_prevents_snapshot_replacement() {
        let store = Store::open_in_memory().expect("open");
        let snapshot = AlertPersistenceSnapshot::default();
        store
            .save_alert_snapshot_and_acknowledge(&snapshot, &[])
            .expect("seed snapshot");
        store
            .connection
            .execute(
                "INSERT INTO alert_event (alert_id, timestamp, payload) VALUES ('7', 1, 'bad')",
                [],
            )
            .expect("seed bad event");
        assert!(store.load_alert_snapshot().is_err());
        assert!(
            store
                .save_alert_snapshot_and_acknowledge(&snapshot, &[])
                .is_err()
        );
        let count: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM alert_event", [], |row| row.get(0))
            .expect("count");
        assert_eq!(count, 1);
    }

    #[test]
    fn last_seen_round_trips() {
        let store = Store::open_in_memory().expect("open");
        assert_eq!(store.last_seen_at(), None);
        store.set_last_seen_at(5_000).expect("write");
        assert_eq!(store.last_seen_at(), Some(5_000));
    }
}
