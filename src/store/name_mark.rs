//! Whether charts show the app's icon and name in their corner (Settings ▸ Appearance ▸ Charts),
//! kept as one `setting` of this computer.

use super::Store;

pub const KEY: &str = "chart.nameMark";

impl Store {
    /// The saved choice; hidden when none was saved or the saved value cannot be decoded.
    pub fn name_mark(&self) -> bool {
        self.setting(KEY).unwrap_or(false)
    }

    pub fn set_name_mark(&self, shown: bool) -> rusqlite::Result<()> {
        self.set_setting(KEY, &shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_is_hidden_until_chosen_and_the_choice_is_read_back() {
        let store = Store::open_in_memory().expect("store");
        assert!(!store.name_mark());
        store.set_name_mark(true).expect("save");
        assert!(store.name_mark());
        store.set_name_mark(false).expect("save");
        assert!(!store.name_mark());
        store.set_setting(KEY, &"sometimes").expect("save");
        assert!(!store.name_mark());
    }
}
