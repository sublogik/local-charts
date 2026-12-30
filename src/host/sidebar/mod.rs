//! A sidebar choice belongs to this installation. Older builds continue editing
//! the same watchlist documents and never reserialize this independent setting.
use crate::store::Store;
use crate::ui::watchlist::appearance::Preferences;
use std::collections::BTreeMap;

mod previous;
const KEY: &str = "watchlist.sidebar.v2";
const OLD_KEY: &str = "watchlist.sidebar.v1";

pub(crate) fn load(store: &Store) -> rusqlite::Result<Preferences> {
    let value = match store.setting_strict::<Preferences>(KEY)? {
        Some(value) => value,
        None => store
            .setting_strict::<previous::Previous>(OLD_KEY)?
            .map(previous::Previous::upgrade)
            .unwrap_or_default(),
    };
    check(value.valid())?;
    Ok(value)
}

fn check(ok: bool) -> rusqlite::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(rusqlite::Error::InvalidQuery)
    }
}

/// Apply just the keys touched in this window. Two editors of the same key must
/// agree or one gets an error and sees the other window's changes on reload.
fn edits<K: Ord + Clone, V: Eq + Clone>(
    current: &mut BTreeMap<K, V>,
    old: &BTreeMap<K, V>,
    new: &BTreeMap<K, V>,
) -> rusqlite::Result<()> {
    for k in old
        .keys()
        .chain(new.keys().filter(|k| !old.contains_key(k)))
    {
        if old.get(k) == new.get(k) {
            continue;
        }
        check(current.get(k) == old.get(k) || current.get(k) == new.get(k))?;
        if let Some(value) = new.get(k) {
            current.insert(k.clone(), value.clone());
        } else {
            current.remove(k);
        }
    }
    Ok(())
}

fn change<T: Eq + Copy>(current: &mut T, old: T, new: T) -> rusqlite::Result<()> {
    if old != new {
        check(*current == old || *current == new)?;
        *current = new;
    }
    Ok(())
}

pub(crate) fn save(store: &Store, old: &Preferences, new: &Preferences) -> rusqlite::Result<()> {
    if old == new {
        return Ok(());
    }
    check(new.valid())?;
    store.in_transaction(|| {
        let mut current = load(store)?;
        edits(&mut current.lists, &old.lists, &new.lists)?;
        edits(&mut current.named, &old.named, &new.named)?;
        edits(&mut current.order, &old.order, &new.order)?;
        edits(&mut current.widths, &old.widths, &new.widths)?;
        change(&mut current.width, old.width, new.width)?;
        change(&mut current.split, old.split, new.split)?;
        change(&mut current.folded, old.folded, new.folded)?;
        store.set_setting(KEY, &current)
    })
}

pub(crate) fn apply(
    store: &Store,
    before: &Preferences,
    list: crate::model::watchlist::EntryId,
    look: crate::ui::watchlist::appearance::Look,
) -> rusqlite::Result<()> {
    let mut after = before.clone();
    after.apply(list, look);
    save(store, before, &after)
}

/// A settings edit can come from the Settings window or any detached workspace.
/// Wake the other windows only when the shared presentation actually changes.
pub(crate) fn repaint(ctx: &eframe::egui::Context) {
    let windows = ctx.input(|i| i.raw.viewports.keys().copied().collect::<Vec<_>>());
    for window in windows {
        ctx.request_repaint_of(window);
    }
}

#[cfg(test)]
mod tests;
