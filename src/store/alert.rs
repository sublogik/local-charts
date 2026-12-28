//! Price-alert persistence: the runtime snapshot, the GUI -> runtime command queue, and the
//! sidebar bell's "seen" timestamp. Ported from `AlertRuntimePersistence.swift` +
//! `UnseenAlertsStore.swift`.

use crate::model::alert::batch::{SelectedRule, SelectionChange};
use crate::model::alert::feed::LAST_SEEN_KEY;
use crate::model::alert::preset::NamedPreset;
use crate::model::alert::{
    AlertCommandRejection, AlertNotificationSettings, AlertPersistenceSnapshot,
    AlertRuntimeCommand, AlertRuntimeHealth, AlertTriggerEvent, PriceAlert,
};
use crate::store::{Document, Store};
use rusqlite::params;
use serde::Serialize;

const KEY_PRESETS: &str = "alerts.deliveryPresets";
const KEY_REVISION: &str = "alert.revision";
const KEY_SETTINGS: &str = "alert.settings";
const KEY_PROCESSED_COMMAND_IDS: &str = "alert.processedCommandIDs";
const KEY_REJECTED_COMMANDS: &str = "alert.rejectedCommands";
const KEY_HEALTH: &str = "alert.health";

impl Document for PriceAlert {
    fn document_id(&self) -> String {
        self.id.to_string()
    }
}

impl Store {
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

    /// Writes the whole snapshot in one pass, bumping the revision so readers never see a
    /// half-saved state (see note in the module docstring about the lock owner).
    pub fn save_alert_snapshot_and_acknowledge(
        &self,
        snapshot: &AlertPersistenceSnapshot,
        command_ids: &[u64],
    ) -> rusqlite::Result<()> {
        self.in_transaction(|| {
            self.replace_documents("price_alert", &snapshot.alerts)?;
            self.payloads_strict::<AlertTriggerEvent>(
                "SELECT payload FROM alert_event ORDER BY rowid",
            )?;
            self.connection.execute("DELETE FROM alert_event", [])?;
            let mut event = self.connection.prepare(
                "INSERT INTO alert_event (alert_id, timestamp, payload) VALUES (?1, ?2, ?3)",
            )?;
            for value in &snapshot.history {
                event.execute(params![
                    value.alert_id.to_string(),
                    value.timestamp_ms,
                    json(value)?,
                ])?;
            }
            self.set_setting(KEY_REVISION, &snapshot.revision)?;
            self.set_setting(KEY_SETTINGS, &snapshot.settings)?;
            self.set_setting(KEY_PROCESSED_COMMAND_IDS, &snapshot.processed_command_ids)?;
            self.set_setting(KEY_REJECTED_COMMANDS, &snapshot.rejected_commands)?;
            self.set_setting(KEY_HEALTH, &snapshot.health)?;
            for id in command_ids {
                self.connection.execute(
                    "DELETE FROM alert_command WHERE id = ?1",
                    params![id.to_string()],
                )?;
            }
            Ok(())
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
    pub fn pending_alert_commands(&self) -> Vec<AlertRuntimeCommand> {
        self.payloads("SELECT payload FROM alert_command ORDER BY created_at, rowid")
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
