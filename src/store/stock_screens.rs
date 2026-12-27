//! Named screens are independent of the last-used settings. Closing a stale
//! window must never overwrite another window's saved screens.
use super::Store;
use crate::model::screener::Screen;
use std::collections::BTreeMap;
use std::sync::Arc;

const KEY: &str = "localCharts.stockScreens";
type Library = Arc<BTreeMap<String, Screen>>;

impl Store {
    pub(crate) fn stock_screens(&self) -> rusqlite::Result<Library> {
        self.setting_strict(KEY).map(Option::unwrap_or_default)
    }

    pub(crate) fn edit_stock_screens(
        &self,
        before: &Library,
        after: &Library,
    ) -> rusqlite::Result<(Library, bool)> {
        self.in_transaction(|| {
            let mut live = self.stock_screens()?;
            let changed = before.keys().filter(|key| !after.contains_key(*key)).chain(
                after
                    .keys()
                    .filter(|key| before.get(*key) != after.get(*key)),
            );
            for name in changed {
                if live.get(name) == after.get(name) {
                    continue;
                }
                if live.get(name) != before.get(name) {
                    return Ok((self.stock_screens()?, false));
                }
                if let Some(screen) = after.get(name) {
                    Arc::make_mut(&mut live).insert(name.clone(), screen.clone());
                } else {
                    Arc::make_mut(&mut live).remove(name);
                }
            }
            self.set_setting(KEY, &live)?;
            Ok((live, true))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::screener::{Column, Preferences, Section};
    #[test]
    fn independent_windows_merge_different_names_and_refuse_stale_replacements() {
        let store = Store::open_in_memory().unwrap();
        let blank = store.stock_screens().unwrap();
        let prefs = Preferences::default();
        let mut setup = Screen::capture(&prefs, Section::Performance);
        setup.columns = vec![Column::Sma(2)];
        let one = Arc::new(BTreeMap::from([("weekly".to_owned(), setup.clone())]));
        let two = Arc::new(BTreeMap::from([("daily".to_owned(), setup.clone())]));
        assert!(store.edit_stock_screens(&blank, &one).unwrap().1);
        let (both, ok) = store.edit_stock_screens(&blank, &two).unwrap();
        assert!(ok && both.len() == 2);
        let mut changed = one.clone();
        Arc::make_mut(&mut changed)
            .get_mut("weekly")
            .unwrap()
            .columns
            .clear();
        assert!(store.edit_stock_screens(&one, &changed).unwrap().1);
        let (latest, ok) = store.edit_stock_screens(&both, &two).unwrap();
        assert!(!ok && latest.len() == 2 && latest["weekly"].columns.is_empty());
        assert_eq!(store.stock_screens().unwrap(), latest);
        store.set_setting(KEY, &false).unwrap();
        assert!(store.edit_stock_screens(&blank, &one).is_err());
        assert_eq!(store.setting::<bool>(KEY), Some(false));
    }
}
