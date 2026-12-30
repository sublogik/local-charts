//! The colour of all price alerts (the alerts' menu, and a chart's Settings ▸ Scales ▸
//! Lines), kept as one `setting` for the whole app. A build that does not know the key leaves it
//! as it is.

use super::Store;
use crate::model::chart::alert_look::AlertLook;

pub const KEY: &str = "chart.alertLook";

impl Store {
    /// The saved look; the default when none was saved or the saved value cannot be decoded.
    pub fn alert_look(&self) -> AlertLook {
        self.setting::<AlertLook>(KEY).unwrap_or_default()
    }

    pub fn set_alert_look(&self, look: AlertLook) -> rusqlite::Result<()> {
        self.set_setting(KEY, &look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_is_read_back_and_what_cannot_be_read_is_the_default() {
        let store = Store::open_in_memory().expect("store");
        assert_eq!(store.alert_look(), AlertLook::DEFAULT);
        let chosen = AlertLook {
            color: Some([255, 0, 0, 255]),
        };
        store.set_alert_look(chosen).expect("save");
        assert_eq!(store.alert_look(), chosen);
        // A field added later is no reason to lose the ones known here.
        store
            .set_setting(
                KEY,
                &serde_json::json!({"color": [255, 0, 0, 255], "width": 3}),
            )
            .expect("save");
        assert_eq!(store.alert_look(), chosen);
        store.set_setting(KEY, &"dotted").expect("save");
        assert_eq!(store.alert_look(), AlertLook::DEFAULT);
    }
}
