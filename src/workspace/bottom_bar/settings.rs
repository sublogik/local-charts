//! Only edits take a write lock. Check the exact version the person edited
//! inside the transaction, including changes made by sync and other windows.
use crate::model::bottom_bar::{KEY, Settings, WINDOWS, tray};
use crate::store::{SharedStore, Store, frame_cache::ChangeStamp};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Cache {
    value: Arc<Settings>,
    stamp: Option<ChangeStamp>,
    bad: bool,
}

fn read(db: &Store) -> rusqlite::Result<Settings> {
    let settings = Settings {
        library: db.setting_strict(KEY)?.unwrap_or_default(),
        windows: db.setting_strict(WINDOWS)?.unwrap_or_default(),
        trays: db.setting_strict(tray::KEY)?.unwrap_or_default(),
    };
    if !settings.valid() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(settings)
}

impl Cache {
    pub(super) fn current(&self) -> &Settings {
        &self.value
    }

    pub fn refresh(&mut self, store: &SharedStore) -> Arc<Settings> {
        if let Ok(db) = store.try_lock() {
            let stamp = db.change_stamp();
            if stamp.is_none() || stamp != self.stamp {
                self.stamp = stamp;
                match read(&db) {
                    Ok(next) => {
                        if *self.value != next {
                            self.value = Arc::new(next);
                        }
                        self.bad = false;
                    }
                    Err(_) => self.bad = true,
                }
            }
        }
        self.value.clone()
    }

    pub fn save(&mut self, store: &SharedStore, original: &Settings, next: Settings) -> bool {
        if self.bad || !next.valid() {
            return false;
        }
        let Ok(db) = store.lock() else { return false };
        let written = db.in_transaction(|| -> rusqlite::Result<bool> {
            let current = read(&db)?;
            if current != *original {
                return Ok(false);
            }
            if next.trays != current.trays {
                db.set_setting(tray::KEY, &next.trays)?;
            }
            if next.windows != current.windows {
                db.set_setting(WINDOWS, &next.windows)?;
            }
            if next.library != current.library {
                db.set_setting(KEY, &next.library)?;
            }
            Ok(true)
        });
        self.stamp = None;
        if !matches!(written, Ok(true)) {
            return false;
        }
        self.value = Arc::new(next);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::bottom_bar::{Bar, Preset, Scope};
    use crate::sync::record::policy::setting_is_portable;
    use std::sync::Mutex;

    fn store() -> SharedStore {
        Arc::new(Mutex::new(Store::open_in_memory().unwrap()))
    }

    #[test]
    fn stale_editor_cannot_erase_changes_and_a_downgrade_keeps_the_library() {
        let db = store();
        let (mut a, mut b) = (Cache::default(), Cache::default());
        let before = a.refresh(&db);
        let other = b.refresh(&db);
        let mut next = (*before).clone();
        next.library.shared.move_to(3, 0);
        next.library
            .sets
            .insert("Desk".into(), Bar::preset(Preset::Trading));
        next.set(Scope::Layout(2), Bar::preset(Preset::LongTerm));
        next.set(Scope::Window(2), Bar::preset(Preset::Simple));
        assert!(a.save(&db, &before, next.clone()));
        assert!(!b.save(&db, &other, Settings::default()));
        assert_eq!(*b.refresh(&db), next);
        assert!(setting_is_portable(KEY));
        assert!(!setting_is_portable(WINDOWS));
        assert!(!setting_is_portable(tray::KEY));
        let old = db.lock().unwrap();
        old.set_setting("workspace.quickAccess", &serde_json::json!({"hidden":true}))
            .unwrap();
        drop(old);
        assert_eq!(*Cache::default().refresh(&db), next);
    }

    #[test]
    fn new_or_damaged_settings_survive_an_edit_unchanged() {
        let db = store();
        let unknown = serde_json::json!({"next_version": ["important"]});
        db.lock().unwrap().set_setting(KEY, &unknown).unwrap();
        let mut cache = Cache::default();
        let original = cache.refresh(&db);
        let mut next = (*original).clone();
        next.library.shared.hidden = true;
        assert!(!cache.save(&db, &original, next));
        assert_eq!(
            db.lock().unwrap().setting::<serde_json::Value>(KEY),
            Some(unknown)
        );
    }
}
