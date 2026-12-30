//! Per-profile chart shortcuts. Menus and dispatch both resolve against the same table.
//! All native viewports are drawn on the UI thread. Workers never route keyboard input.
use super::*;
use crate::model::shortcuts::{Overrides, Stroke, valid_shape};
use std::{cell::RefCell, collections::BTreeMap};

#[derive(Default)]
struct Active {
    stored: Overrides,
    keys: BTreeMap<&'static str, Option<Chord>>,
}
thread_local! {
    static ACTIVE: RefCell<Active> = RefCell::default();
}
pub(super) fn override_for(id: &str) -> Option<Option<Chord>> {
    ACTIVE.with_borrow(|s| s.keys.get(id).copied())
}
/// Existing saved chart bindings take precedence over optional desktop aliases.
/// Reserving a previously available chord would invalidate whole profiles.
pub(super) fn owns(key: Key, modifiers: Modifiers) -> bool {
    ACTIVE.with_borrow(|s| {
        s.keys
            .values()
            .flatten()
            .any(|chord| chord.matches(is_mac(), key, modifiers))
    })
}

/// A shifted character can either be a mapped chart action or the start of a symbol.
/// Resolve the current assignment, including clears, before opening a text field.
pub(crate) fn takes_shift_letter(input: &InputState) -> bool {
    if !input
        .events
        .iter()
        .any(|e| matches!(e,Event::Key{pressed:true,modifiers,..} if modifiers.shift))
    {
        return false;
    }
    entries().iter().any(|entry| entry.shortcut.peek(input))
}
pub fn current() -> Overrides {
    ACTIVE.with_borrow(|s| s.stored.clone())
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub shortcut: Shortcut,
    pub title: &'static str,
    pub group: &'static str,
}
impl Entry {
    pub fn id(self) -> &'static str {
        self.shortcut.id
    }
    pub fn default_label(self) -> String {
        self.shortcut
            .chords(is_mac())
            .first()
            .map(|c| c.label(is_mac()))
            .unwrap_or_default()
    }
    pub fn changed(self) -> bool {
        override_for(self.id()).is_some()
    }
    pub fn clear(self) -> Overrides {
        let mut map = current();
        if self.shortcut.chords(is_mac()).is_empty() {
            map.remove(self.id());
        } else {
            map.insert(self.id().into(), None);
        }
        map
    }
    pub fn restore(self) -> Result<Change, Reserved> {
        proposed(self, self.shortcut.chords(is_mac()).first().copied(), true)
    }
    pub fn record(self, key: Key, m: Modifiers) -> Result<Change, Reserved> {
        let chord = Chord {
            key,
            primary: if is_mac() { m.mac_cmd } else { m.ctrl },
            control: is_mac() && m.ctrl,
            alt: m.alt,
            shift: m.shift,
        };
        proposed(self, Some(chord), false)
    }
}

pub fn entries() -> Vec<Entry> {
    let mut rows = Vec::new();
    let mut add = |group, items: &[(Shortcut, &'static str)]| {
        for &(shortcut, title) in items {
            rows.push(Entry {
                shortcut,
                title,
                group,
            });
        }
    };
    add(
        tr!("Snapshots"),
        &[
            (SNAPSHOT_COPY_IMAGE, tr!("Copy selected chart")),
            (COPY_WINDOW, tr!("Copy window")),
            (COPY_GRID, tr!("Copy all charts")),
            (COPY_SIDEBAR, tr!("Copy sidebar only")),
            (SELECT_PORTION, tr!("Select portion")),
            (SNAPSHOT_DOWNLOAD, tr!("Save chart image")),
            (SNAPSHOT_COPY_LINK, tr!("Copy link")),
        ],
    );
    add(
        tr!("Charts"),
        &[
            (SYMBOL_SEARCH, tr!("Search symbol")),
            (OPEN_INDICATORS, tr!("Indicators")),
            (ECONOMIC_CALENDAR, tr!("Economic calendar")),
            (OPEN_SCREENER, tr!("Stock screener")),
            (ADD_ALERT, tr!("Create Alert")),
            (OBJECT_TREE, tr!("Object tree")),
            (OPEN_LAYOUT, tr!("Open layout")),
            (DATA_WINDOW, tr!("Data window")),
            (STATUS_BAR, tr!("Status bar")),
            (CHART_AI, tr!("Ask Doji")),
            (SWITCH_SESSION, tr!("Switch session")),
            (GO_TO_DATE, tr!("Go to date")),
            (TOGGLE_STATUS_TRAY, tr!("Expand or collapse status bar")),
            (SYMBOL_NOTE, tr!("Add symbol note")),
            (FULLSCREEN, tr!("Full screen")),
            (RELOAD_CHARTS, tr!("Reload charts in this tab")),
            (RESET_VIEW, tr!("Reset chart view")),
            (SCROLL_TO_LATEST, tr!("Go to last bar")),
            (SCALE_LOGARITHMIC, tr!("Logarithmic")),
            (SCALE_PERCENT, tr!("Percent")),
            (SCALE_INVERT, tr!("Invert scale")),
        ],
    );
    add(
        tr!("Drawings"),
        &[
            (TOOL_TREND_LINE, tr!("Trend line")),
            (TOOL_HORIZONTAL_LINE, tr!("Horizontal line")),
            (TOOL_HORIZONTAL_RAY, tr!("Horizontal ray")),
            (TOOL_VERTICAL_LINE, tr!("Vertical line")),
            (TOOL_CROSSLINE, tr!("Crossline")),
            (TOOL_FIB_RETRACEMENT, tr!("Fib retracement")),
            (TOOL_RECTANGLE, tr!("Rectangle")),
            (DUPLICATE_DRAWING, tr!("Duplicate")),
            (HIDE_DRAWINGS, tr!("Hide all drawings")),
        ],
    );
    add(
        tr!("Navigation"),
        &[
            (PAN_ONE_LEFT, tr!("Move left one bar")),
            (PAN_ONE_RIGHT, tr!("Move right one bar")),
            (PAN_LEFT, tr!("Scroll left")),
            (PAN_RIGHT, tr!("Scroll right")),
            (FIRST_BAR, tr!("Go to first bar")),
            (ZOOM_IN, tr!("Zoom in")),
            (ZOOM_OUT, tr!("Zoom out")),
            (NEXT_CHART, tr!("Next chart")),
            (PREVIOUS_CHART, tr!("Previous chart")),
            (MAXIMIZE_CHART, tr!("Maximize chart")),
        ],
    );
    add(
        tr!("Replay"),
        &[
            (PLAY_PAUSE, tr!("Play or pause")),
            (STEP_FORWARD, tr!("Step forward")),
        ],
    );
    add(
        tr!("Watchlist"),
        &[
            (ADD_TO_WATCHLIST, tr!("Add to watchlist")),
            (CHOOSE_WATCHLIST, tr!("Add to another watchlist")),
            (CHANGE_WATCHLIST, tr!("Change watchlist")),
        ],
    );
    add(
        tr!("Trading"),
        &[
            (OPEN_DOM, tr!("Order book")),
            (ADD_ORDER, tr!("Order ticket")),
            (BUY_LIMIT, tr!("Review buy limit")),
            (SELL_LIMIT, tr!("Review sell limit")),
            (MARKET_BUY, tr!("Review buy order")),
            (MARKET_SELL, tr!("Review sell order")),
        ],
    );
    rows
}
#[derive(Debug)]
pub struct Change {
    pub bindings: Overrides,
    pub conflict: Option<Entry>,
    pub label: String,
}
#[derive(Debug)]
pub struct Reserved;

fn same(a: Chord, b: Chord) -> bool {
    a.matches(
        is_mac(),
        b.key,
        Modifiers {
            ctrl: b.control || (!is_mac() && b.primary),
            mac_cmd: is_mac() && b.primary,
            alt: b.alt,
            shift: b.shift,
            command: b.primary,
        },
    )
}

fn permitted(chord: Chord, catalog: &[Entry]) -> bool {
    use Key::*;
    if [
        NEW_TAB,
        CLOSE_TAB,
        OPEN_SETTINGS,
        EXIT_DESKTOP,
        RESTART_APP,
        NEXT_TAB,
        PREVIOUS_TAB,
        TOGGLE_DOJI,
        NEW_SCRIPT,
        SAVE,
        COPY,
        PASTE,
        CUT,
        SELECT_ALL,
        UNDO,
        REDO,
    ]
    .iter()
    .flat_map(|s| s.chords(is_mac()))
    .any(|&reserved| same(chord, reserved))
    {
        return false;
    }
    // Reassigning a built-in chart chord is allowed even when it has no modifier.
    if catalog
        .iter()
        .any(|e| e.shortcut.chords(is_mac()).iter().any(|&c| same(c, chord)))
    {
        return true;
    }
    if matches!(
        chord.key,
        Escape
            | Tab
            | Backspace
            | Delete
            | Space
            | Enter
            | ArrowUp
            | ArrowDown
            | ArrowLeft
            | ArrowRight
            | Home
            | End
            | PageUp
            | PageDown
            | Copy
            | Cut
            | Paste
            | F1
    ) || (chord.alt && chord.key == F4)
    {
        return false;
    }
    chord.alt
        || chord.primary
        || chord.control
        || matches!(
            chord.key,
            F2 | F3 | F4 | F5 | F6 | F7 | F8 | F9 | F10 | F11 | F12
        )
}
fn encode(c: Chord) -> Stroke {
    Stroke {
        key: c.key.name().to_owned(),
        primary: c.primary,
        control: c.control,
        alt: c.alt,
        shift: c.shift,
    }
}
fn decode(stroke: &Stroke) -> Option<Chord> {
    let key = Key::from_name(&stroke.key)?;
    if key.name() != stroke.key {
        return None;
    }
    Some(Chord {
        key,
        primary: stroke.primary,
        control: stroke.control,
        alt: stroke.alt,
        shift: stroke.shift,
    })
}
fn proposed(entry: Entry, chord: Option<Chord>, reset: bool) -> Result<Change, Reserved> {
    let catalog = entries();
    if chord.is_some_and(|c| !permitted(c, &catalog)) {
        return Err(Reserved);
    }
    let mut bindings = current();
    let conflict = chord.and_then(|c| {
        catalog.iter().copied().find(|e| {
            e.id() != entry.id()
                && e.shortcut
                    .with_active(is_mac(), |chords| chords.iter().any(|&b| same(b, c)))
        })
    });
    if let Some(other) = conflict {
        bindings = other.clear();
    }
    if reset || entry.shortcut.chords(is_mac()).first().copied() == chord {
        bindings.remove(entry.id());
    } else {
        bindings.insert(entry.id().to_owned(), chord.map(encode));
    }
    let label = chord.map(|c| c.label(is_mac())).unwrap_or_default();
    Ok(Change {
        bindings,
        conflict,
        label,
    })
}

fn validated(stored: Overrides) -> Option<Active> {
    if !valid_shape(&stored) {
        return None;
    }
    let catalog = entries();
    // An action the profile says nothing of may be newer than the profile, with a default that was
    // free then: the choice that was made keeps the chord, and the action starts without one.
    let claimed: Vec<Chord> = catalog
        .iter()
        .filter_map(|row| stored.get(row.id())?.as_ref().and_then(decode))
        .collect();
    let mut keys = BTreeMap::new();
    let mut used = Vec::new();
    for row in &catalog {
        let chosen = match stored.get(row.id()) {
            None => {
                let default = row.shortcut.chords(is_mac()).first().copied();
                if default.is_some_and(|c| claimed.iter().any(|&taken| same(taken, c))) {
                    keys.insert(row.id(), None);
                    None
                } else {
                    default
                }
            }
            Some(value) => {
                let c = match value {
                    Some(stroke) => Some(decode(stroke)?),
                    None => None,
                };
                if c.is_some_and(|c| !permitted(c, &catalog)) {
                    return None;
                }
                keys.insert(row.id(), c);
                c
            }
        };
        if let Some(chord) = chosen {
            if used.iter().any(|&c| same(c, chord)) {
                return None;
            }
            used.push(chord);
        }
    }
    Some(Active { stored, keys })
}
pub fn install(stored: Overrides) -> bool {
    let Some(new) = validated(stored) else {
        return false;
    };
    ACTIVE.with(|inner| {
        inner.replace(new);
    });
    true
}
/// Never let a backup silently replace working preferences with a shortcut
/// this build cannot dispatch. Unknown actions in an existing profile stay
/// untouched, for example when switching temporarily to an earlier build.
pub(crate) fn accept_import(stored: &Overrides) -> bool {
    let catalog = entries();
    stored
        .keys()
        .all(|id| catalog.iter().any(|entry| entry.id() == id))
        && valid(stored)
}
pub fn valid(stored: &Overrides) -> bool {
    validated(stored.clone()).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    fn get(s: Shortcut) -> Entry {
        entries().into_iter().find(|e| e.id() == s.id).unwrap()
    }
    #[test]
    fn moving_a_chart_chord_changes_both_targets_and_survives_relaunch() {
        assert!(install(Overrides::new()));
        let db = Store::open_in_memory().unwrap();
        let change = get(COPY_WINDOW)
            .record(
                Key::S,
                Modifiers::COMMAND
                    | Modifiers::SHIFT
                    | if is_mac() {
                        Modifiers::MAC_CMD
                    } else {
                        Modifiers::CTRL
                    },
            )
            .unwrap();
        assert_eq!(change.conflict.unwrap().id(), SNAPSHOT_COPY_IMAGE.id);
        let label = SNAPSHOT_COPY_IMAGE.label();
        assert!(COPY_WINDOW.label().is_empty(), "preview is inert");
        db.set_setting(crate::model::shortcuts::SETTING, &change.bindings)
            .unwrap();
        assert!(install(
            db.setting(crate::model::shortcuts::SETTING).unwrap()
        ));
        assert_eq!(COPY_WINDOW.label(), label);
        assert_eq!(SNAPSHOT_COPY_IMAGE.hint("Copy"), "Copy");
        let reset = get(SNAPSHOT_COPY_IMAGE).restore().unwrap();
        assert_eq!(reset.conflict.unwrap().id(), COPY_WINDOW.id);
        assert!(install(reset.bindings));
        assert_eq!(SNAPSHOT_COPY_IMAGE.label(), label);
        assert_eq!(current(), Overrides::new());
    }
    #[test]
    fn typing_editing_and_exit_are_protected_and_corrupt_settings_do_not_partially_apply() {
        let row = get(COPY_SIDEBAR);
        for (k, m) in [
            (Key::M, Modifiers::NONE),
            (Key::Num0, Modifiers::NONE),
            (Key::F4, Modifiers::ALT),
            (Key::F1, Modifiers::NONE),
            (
                Key::Q,
                Modifiers {
                    ctrl: !is_mac(),
                    mac_cmd: is_mac(),
                    command: true,
                    ..Default::default()
                },
            ),
        ] {
            assert!(row.record(k, m).is_err());
        }
        let mut map = row.record(Key::F8, Modifiers::NONE).unwrap().bindings;
        assert!(accept_import(&map));
        let mut unknown = map.clone();
        unknown.insert("NO_SUCH_ACTION".into(), None);
        assert!(!accept_import(&unknown));
        map.insert(COPY_WINDOW.id.into(), map[row.id()].clone());
        assert!(!accept_import(&map));
        assert!(!install(map));
        assert!(COPY_SIDEBAR.label().is_empty());
    }
    /// A profile saved before an action existed may use the chord that is its default now.
    #[test]
    fn a_new_actions_default_gives_way_to_a_chord_the_profile_already_uses() {
        assert!(install(Overrides::new()));
        let label = OPEN_SCREENER.label();
        let stroke = |chord| Some(encode(chord));
        let older = Overrides::from([
            (
                COPY_WINDOW.id.into(),
                stroke(Chord::new(Key::F).primary().shift()),
            ),
            (COPY_SIDEBAR.id.into(), stroke(Chord::new(Key::F8))),
        ]);
        assert!(accept_import(&older));
        assert!(install(older.clone()));
        assert_eq!(COPY_WINDOW.label(), label);
        assert_eq!(COPY_SIDEBAR.label(), "F8");
        assert_eq!(OPEN_SCREENER.label(), "");
        assert_eq!(current(), older, "the profile is kept as it was saved");
        // The next edit keeps them too, and the default comes back with the chord.
        let edit = get(COPY_GRID).record(Key::F9, Modifiers::NONE).unwrap();
        assert!(install(edit.bindings));
        assert_eq!(COPY_WINDOW.label(), label);
        assert!(install(get(COPY_WINDOW).restore().unwrap().bindings));
        assert_eq!(OPEN_SCREENER.label(), label);
        assert!(install(Overrides::new()));
    }
}
