//! Local reusable alert settings. The type deliberately cannot hold an instrument,
//! price, script, note, message, API key or webhook destination.

use super::draft::{Direction, PriceAlertDraft};
use super::pine::PineAlertSnapshot;
use super::schedule::NotificationSchedule;
use super::{AlertFrequency, AlertSoundChoice};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct NamedPreset {
    pub name: String,
    pub settings: AlertPreset,
}

impl NamedPreset {
    pub fn same_name(&self, other: &Self) -> bool {
        self.settings.same_kind(&other.settings)
            && self.name.trim().to_lowercase() == other.name.trim().to_lowercase()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct AlertPreset {
    pub schedule: Option<NotificationSchedule>,
    pub fields: Fields,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub enum Fields {
    Price {
        direction: Direction,
        percent: Option<f64>,
        frequency: AlertFrequency,
        sound: Option<AlertSoundChoice>,
    },
    Script {
        desktop: bool,
        sound: bool,
    },
}

impl AlertPreset {
    pub fn price(draft: &PriceAlertDraft) -> Self {
        Self {
            schedule: draft.schedule,
            fields: Fields::Price {
                direction: draft.direction,
                percent: draft
                    .parsed_percent()
                    .filter(|_| draft.direction.is_percent()),
                frequency: draft.frequency,
                sound: draft.sound_enabled.then_some(draft.picked_sound),
            },
        }
    }

    pub fn script(snapshot: &PineAlertSnapshot) -> Self {
        Self {
            schedule: snapshot.schedule,
            fields: Fields::Script {
                desktop: snapshot.desktop,
                sound: snapshot.sound,
            },
        }
    }

    pub fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(&self.fields) == std::mem::discriminant(&other.fields)
    }

    pub fn apply_price(self, draft: &mut PriceAlertDraft) {
        let Fields::Price {
            direction,
            percent,
            frequency,
            sound,
        } = self.fields
        else {
            return;
        };
        draft.schedule = self.schedule;
        draft.direction = direction;
        draft.frequency = frequency;
        draft.sound_enabled = sound.is_some();
        draft.picked_sound = sound.unwrap_or_default();
        draft.bind_level(percent);
    }

    pub fn apply_script(self, snapshot: &mut PineAlertSnapshot) {
        let Fields::Script { desktop, sound } = self.fields else {
            return;
        };
        snapshot.schedule = self.schedule;
        snapshot.desktop = desktop;
        snapshot.sound = sound;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertAsset, AlertCondition};
    use local_charts_market_core::{DataSource, InstrumentId};

    fn draft(symbol: &str) -> PriceAlertDraft {
        let asset = AlertAsset::new(InstrumentId::new(DataSource::Ibkr, symbol), symbol, symbol);
        PriceAlertDraft::new(asset, None)
    }

    #[test]
    fn price_preset_never_copies_a_market_level_private_text_or_delivery_destination() {
        let mut source = draft("AAPL");
        source.note = "private".into();
        source.webhook_message = "confidential".into();
        source.sends_to_webhooks = true;
        source.webhook_ids = vec![7890];
        source.target = "54321".into();
        source.frequency = AlertFrequency::EveryTime;
        source.schedule = Some(NotificationSchedule::default());
        let preset = AlertPreset::price(&source);
        let stored = serde_json::to_string(&preset).unwrap();
        for text in [
            "AAPL",
            "private",
            "confidential",
            "7890",
            "54321",
            "webhook",
        ] {
            assert!(!stored.contains(text));
        }
        let mut dest = draft("MSFT");
        dest.target = "123".into();
        dest.note = "keep me".into();
        preset.apply_price(&mut dest);
        assert_eq!(dest.asset().instrument.symbol, "MSFT");
        assert_eq!(dest.note, "keep me");
        assert_eq!(dest.schedule, source.schedule);
        assert!(!dest.sends_to_webhooks);
        assert!(!dest.can_save(), "an absolute target requires review");
        source.direction = Direction::Rises;
        source.percent = "5".into();
        source.set_current_price(Some(10.));
        dest.set_current_price(Some(90.));
        dest.set_current_price(Some(100.));
        AlertPreset::price(&source).apply_price(&mut dest);
        let result = dest.result(1234).expect("new price");
        assert_eq!(result.condition, AlertCondition::rises_by(5., 100.));
        assert_eq!(result.frequency, AlertFrequency::EveryTime);
        assert_eq!(result.schedule, source.schedule);
    }

    #[test]
    fn script_presets_leave_the_signal_and_private_message_alone() {
        let source = PineAlertSnapshot {
            desktop: false,
            sound: false,
            message: Some("private".into()),
            schedule: Some(NotificationSchedule::default()),
            ..Default::default()
        };
        let preset = AlertPreset::script(&source);
        assert!(!serde_json::to_string(&preset).unwrap().contains("private"));
        let mut dest = PineAlertSnapshot {
            message: Some("unchanged".into()),
            ..Default::default()
        };
        let before = dest.clone();
        preset.apply_script(&mut dest);
        assert_eq!(
            dest,
            PineAlertSnapshot {
                desktop: false,
                sound: false,
                schedule: source.schedule,
                ..before
            }
        );
    }
}
