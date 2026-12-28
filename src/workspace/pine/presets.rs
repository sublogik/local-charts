//! Tab editors hold a snapshot. Compare and save it under the same write lock
//! so another tab or process cannot silently replace the user's changes.
use crate::i18n::tr;
use crate::model::pine::presets::IndicatorPresets;
use crate::store::Store;

const KEY: &str = "pine.indicatorPresets.v1";

pub(crate) fn read(store: &Store) -> Result<IndicatorPresets, String> {
    store
        .setting_strict::<IndicatorPresets>(KEY)
        .map(Option::unwrap_or_default)
        .map_err(|_| tr!("Could not read indicator presets on this device.").to_owned())
}

pub(crate) fn write(
    store: &Store,
    expected: &IndicatorPresets,
    next: &IndicatorPresets,
) -> Result<(), String> {
    let result: rusqlite::Result<bool> = store.in_transaction(|| {
        if store
            .setting_strict::<IndicatorPresets>(KEY)?
            .unwrap_or_default()
            != *expected
        {
            return Ok(false);
        }
        if expected != next {
            store.set_setting(KEY, next)?;
        }
        Ok(true)
    });
    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err(tr!(
            "Indicator presets changed in another tab. Reopen the indicator settings and try again."
        )
        .to_owned()),
        Err(_) => Err(tr!("Could not save indicator presets on this device.").to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::pine::instance::PineInstance;

    #[test]
    fn a_stale_tab_cannot_overwrite_a_newer_preset_or_an_unreadable_book() {
        let store = Store::open_in_memory().unwrap();
        let instance = PineInstance::new(4, None, "Momentum", "plot(close)");
        let before = read(&store).unwrap();
        let mut first = before.clone();
        let mut second = before.clone();
        first
            .create(&instance, "First", &Default::default())
            .unwrap();
        second
            .create(&instance, "Second", &Default::default())
            .unwrap();
        write(&store, &before, &first).unwrap();
        assert!(write(&store, &before, &second).is_err());
        assert_eq!(read(&store).unwrap(), first);
        store.set_setting(KEY, &"newer format").unwrap();
        assert!(read(&store).is_err());
        assert!(write(&store, &before, &second).is_err());
        assert_eq!(
            store.setting::<String>(KEY).as_deref(),
            Some("newer format")
        );
    }
}
