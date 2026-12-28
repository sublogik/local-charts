//! Where the stock screener is shown. The app has one screener, in one place at a time: docked
//! at the right of a chart tab, in a tab of its own, or in a window of its own. Moving it changes
//! only this, so the running scan and everything on screen go with it.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

pub const KEY: &str = "screener.place.v1";

/// The least and the usual width of the docked screener.
pub const MIN: f32 = 360.0;
pub const DEFAULT: f32 = 520.0;
/// What the charts keep beside it.
pub const CHART_MIN: f32 = 320.0;
/// The least of a chart, price axis included, that shows what it is.
const CHART_SEEN: f32 = 160.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    #[default]
    Docked,
    Tab,
    Window,
}

/// How the docked screener shares the room with the charts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fit {
    /// The charts shrink to make room.
    #[default]
    Beside,
    /// It covers part of the charts, which keep their size.
    Over,
}

/// A field another build wrote in a way this one cannot read costs that field, not the rest.
fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

fn width<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f32, D::Error> {
    let read: Option<f32> = lenient(deserializer)?;
    Ok(read
        .filter(|width| width.is_finite() && *width > 0.0)
        .unwrap_or(DEFAULT))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Placement {
    #[serde(deserialize_with = "lenient")]
    pub open: bool,
    /// Where it is, or was when it was closed.
    #[serde(deserialize_with = "lenient")]
    pub last: Place,
    #[serde(deserialize_with = "lenient")]
    pub fit: Fit,
    #[serde(deserialize_with = "width")]
    pub width: f32,
    /// The chart tab it is docked in.
    #[serde(deserialize_with = "lenient")]
    pub dock_tab: Option<u64>,
    /// The chart tab its rows open in while it has a tab or window of its own. `None` is the
    /// chart tab used last.
    #[serde(deserialize_with = "lenient")]
    pub chart_tab: Option<u64>,
    /// The chart tab used last while it had a tab or window of its own, for the next launch.
    #[serde(deserialize_with = "lenient")]
    pub last_chart: Option<u64>,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            open: false,
            last: Place::default(),
            fit: Fit::default(),
            width: DEFAULT,
            dock_tab: None,
            chart_tab: None,
            last_chart: None,
        }
    }
}

impl Placement {
    pub fn docked_in(&self, tab: u64) -> bool {
        self.open && self.last == Place::Docked && self.dock_tab == Some(tab)
    }

    /// Settles what was saved against the tabs that were restored: `own_tab` says the screener's
    /// own tab is among them. That tab wins over a saved dock, and a place that says there is one
    /// when there is not is closed.
    pub fn reconcile(&mut self, own_tab: bool) {
        if own_tab {
            self.open = true;
            if self.last == Place::Docked {
                self.last = Place::Tab;
            }
        } else if self.last != Place::Docked {
            self.open = false;
        }
    }
}

/// Where a move takes the screener.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Destination {
    /// Docked in this chart tab, or in a new one.
    Dock(Option<u64>),
    Tab,
    Window,
}

/// The chart tab a screener of its own tab or window is told to open its rows in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Target {
    LastUsed,
    Tab(u64),
    New,
}

/// The docked screener as laid out this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Docked {
    pub width: f32,
    /// How it is drawn, which is [`Fit::Over`] whenever the charts would be left too narrow.
    pub fit: Fit,
    /// There is room to put it beside the charts.
    pub beside_fits: bool,
}

/// Whether enough of the charts is in view with a docked screener this wide in the `room`.
pub fn shows_charts(room: f32, width: f32) -> bool {
    room - width >= CHART_SEEN
}

/// The widest docked screener that leaves the charts in view. `None` where the room is too small
/// for both.
pub fn yielding(room: f32) -> Option<f32> {
    let width = (room - CHART_MIN).max(MIN);
    shows_charts(room, width).then_some(width)
}

/// Lays the docked screener out in the `room` the other panels leave. The person's own choices
/// (`saved` width, `fit`) are never changed by a narrow window: they are back once there is room.
/// `expanded` covers all the charts for a while.
pub fn dock(room: f32, saved: f32, fit: Fit, expanded: bool) -> Docked {
    let room = room.max(1.0);
    let beside_fits = room >= MIN + CHART_MIN;
    if expanded {
        return Docked {
            width: room,
            fit: Fit::Over,
            beside_fits,
        };
    }
    let (fit, most) = if fit == Fit::Beside && beside_fits {
        (Fit::Beside, room - CHART_MIN)
    } else {
        (Fit::Over, room)
    };
    Docked {
        width: saved.clamp(MIN.min(most), most),
        fit,
        beside_fits,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_room_covers_the_charts_without_changing_the_choice() {
        let saved = Placement {
            fit: Fit::Beside,
            width: 900.0,
            ..Default::default()
        };
        let lay = |room: f32| dock(room, saved.width, saved.fit, false);
        assert_eq!((lay(1600.0).width, lay(1600.0).fit), (900.0, Fit::Beside));
        // The charts keep their least width.
        assert_eq!((lay(1000.0).width, lay(1000.0).fit), (680.0, Fit::Beside));
        let least = lay(MIN + CHART_MIN);
        assert_eq!((least.width, least.fit), (MIN, Fit::Beside));
        // The narrowest app window with a watchlist open.
        let narrow = lay(588.0);
        assert_eq!((narrow.width, narrow.fit), (588.0, Fit::Over));
        assert!(!narrow.beside_fits);
        // Less room than the screener's own least width.
        assert_eq!(lay(200.0).width, 200.0);
        assert_eq!(lay(-5.0).width, 1.0);
    }

    #[test]
    fn it_yields_down_to_its_least_width_and_no_further() {
        assert_eq!(yielding(1500.0), Some(1180.0));
        assert_eq!(yielding(588.0), Some(MIN));
        assert_eq!(yielding(MIN + CHART_SEEN), Some(MIN));
        assert_eq!(yielding(500.0), None);
        assert!(!shows_charts(1500.0, 1500.0));
        // The usual width in the narrowest window with a watchlist open.
        assert!(!shows_charts(588.0, DEFAULT));
        assert!(shows_charts(MIN + CHART_MIN, MIN));
    }

    #[test]
    fn covering_uses_the_whole_room_at_most_and_expanding_all_of_it() {
        assert_eq!(dock(1200.0, 5000.0, Fit::Over, false).width, 1200.0);
        assert_eq!(dock(1200.0, 10.0, Fit::Over, false).width, MIN);
        let expanded = dock(1200.0, 520.0, Fit::Beside, true);
        assert_eq!((expanded.width, expanded.fit), (1200.0, Fit::Over));
        assert!(expanded.beside_fits);
    }

    #[test]
    fn missing_unknown_and_broken_fields_read_as_defaults_one_by_one() {
        let read = |json: &str| serde_json::from_str::<Placement>(json).unwrap();
        assert_eq!(read("{}"), Placement::default());
        let newer = read(
            r#"{"open":true,"last":"phone","fit":"floating","width":610.5,"dock_tab":4,
                "chart_tab":"nine","theme":"x"}"#,
        );
        assert_eq!(
            newer,
            Placement {
                open: true,
                width: 610.5,
                dock_tab: Some(4),
                ..Default::default()
            }
        );
        for bad in [
            r#"{"width":null}"#,
            r#"{"width":-3}"#,
            r#"{"width":"wide"}"#,
        ] {
            assert_eq!(read(bad).width, DEFAULT);
        }
        let saved = Placement {
            open: true,
            last: Place::Window,
            fit: Fit::Over,
            width: 700.0,
            dock_tab: Some(1),
            chart_tab: Some(2),
            last_chart: Some(3),
        };
        assert_eq!(read(&serde_json::to_string(&saved).unwrap()), saved);
    }

    #[test]
    fn a_launch_trusts_the_restored_tabs_over_the_saved_place() {
        let place = |last, own_tab| {
            let mut placement = Placement {
                open: true,
                last,
                dock_tab: Some(3),
                ..Default::default()
            };
            placement.reconcile(own_tab);
            (placement.open, placement.last)
        };
        assert_eq!(place(Place::Docked, true), (true, Place::Tab));
        assert_eq!(place(Place::Window, true), (true, Place::Window));
        assert_eq!(place(Place::Docked, false), (true, Place::Docked));
        assert_eq!(place(Place::Tab, false), (false, Place::Tab));
        assert_eq!(place(Place::Window, false), (false, Place::Window));
    }
}
