//! The stateful bridge between the tab-window model and the window callbacks.
//!
//! Every OS window shows one `TabWindow`: a tab strip over the active tab. The window callbacks run
//! as deferred viewports with `'static` closures, so this is a cheap-to-clone handle on shared
//! state. Pure edits (select, reorder, move) apply here at once; anything that needs the app's
//! tab contents (new tab, close with an unsaved-script prompt) is queued as a [`TabRequest`] for
//! `LocalChartsApp::process_commands`.

use crate::model::tab::desktop::{Desktop, Strip};
use crate::model::tab::saved_window::{SavedWindow, WindowMode, WindowState};
use crate::model::tab::window_frames::{Frame, FrameMemory, Layout, Sample};
use crate::model::tab::windows::{
    LAST_WINDOW_QUITS, TabId, TabWindow, TabWindows, WindowClose, WindowId,
};
use crate::ui::window::chrome;
use crate::ui::window::tab_bar::{self, TabBarEvent};
use eframe::egui::{self, Pos2, Rect, Vec2, ViewportCommand, ViewportId, vec2};
use local_charts_market_core::lock::lock;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

/// Where and how big a window first opens. Constant for the window's lifetime so repeated
/// `ViewportBuilder`s never re-position or re-size it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub position: Option<Pos2>,
    pub size: Vec2,
    /// Maximized or fullscreen once the window has drawn, with `size` the frame to leave it to.
    pub mode: WindowMode,
}

impl Placement {
    /// The size where the screen is not known.
    pub const DEFAULT_SIZE: Vec2 = vec2(1600.0, 1000.0);
    /// What share of the screen's usable width and height the first window takes.
    const SCREEN_SHARE: Vec2 = vec2(0.8, 0.9);
    /// Never smaller than a chart window can be, nor bigger than this on a huge display.
    const FIRST_MIN: Vec2 = vec2(960.0, 620.0);
    const FIRST_MAX: Vec2 = vec2(2000.0, 1300.0);

    /// The first window: most of `area` (the usable part of the main screen in points, top-left
    /// origin), within the limits above and never bigger than the area, centered in it. Where the
    /// screen is not known it is the fixed default, placed by the OS.
    pub fn for_work_area(area: Option<Rect>) -> Self {
        let Some(area) = area else {
            return Self::default();
        };
        let wanted = (area.size() * Self::SCREEN_SHARE)
            .max(Self::FIRST_MIN)
            .min(Self::FIRST_MAX)
            .min(area.size());
        Self {
            position: Some(area.center() - wanted / 2.0),
            size: wanted,
            mode: WindowMode::Normal,
        }
    }

    /// `builder` opened where and how big this placement says. A window to open maximized is
    /// created maximized, so its first frame is drawn at the size it is shown at; it is still at
    /// its saved place, so the OS puts it on the display it was left on. Fullscreen is not asked
    /// for here: a window made fullscreen from the start opens on the main display, so it is
    /// switched into it after it has drawn (see [`Opening`]). Where the OS ignores the maximized
    /// window, the same switch maximizes it.
    pub fn apply(self, builder: egui::ViewportBuilder) -> egui::ViewportBuilder {
        let mut builder = builder.with_inner_size(self.size);
        if let Some(position) = self.position {
            builder = builder.with_position(position);
        }
        if self.mode == WindowMode::Maximized {
            builder = builder.with_maximized(true);
        }
        builder
    }

    /// The first window as the user last left it, where that can be used on these displays.
    pub fn from_saved(saved: &SavedWindow, screens: &Layout, area: Option<Rect>) -> Option<Self> {
        let area = area.map(|area| [area.min.x, area.min.y, area.width(), area.height()]);
        let restored = saved.restore(screens, area)?;
        Some(Self {
            position: restored.position.map(Pos2::from),
            size: Vec2::from(restored.size),
            mode: restored.mode,
        })
    }
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            position: None,
            size: Self::DEFAULT_SIZE,
            mode: WindowMode::Normal,
        }
    }
}

/// What the app has to do for a window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TabRequest {
    /// The `+`: a new empty tab in this window.
    New(WindowId),
    /// A blank tab in a separate window the size of the source window.
    NewWindow(WindowId),
    Duplicate(WindowId, TabId),
    ReopenChart(WindowId),
    /// Close one tab (a Pine Studio with edits asks first).
    Close(TabId),
    /// Explicitly close this one window, with the platform fallback for the last window.
    CloseWindow(WindowId),
    /// Save every open window and exit without closing any of its tabs individually.
    Exit,
    /// The settings button or its shortcut (Windows and Linux): show Settings over this window.
    OpenSettings(WindowId),
}

/// What a strip shows of a drag, in the host's terms; the app adds the tab titles.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HostDragView {
    /// A tab of this strip following the pointer, and its left edge in the strip.
    pub dragging: Option<(TabId, f32)>,
    /// A tab from another window: which, the gap it would land in, and where to draw it.
    pub incoming: Option<(TabId, usize, f32)>,
}

/// Where a window and its tab strip are on screen, in points. Missing where the platform hides
/// window positions (Wayland): such a window can tear a tab off but not receive a drop.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    outer: Rect,
    inner: Rect,
    /// The strip in the window's own coordinates.
    strip: Rect,
    /// How far the strip's tabs are scrolled: a point `x` in the strip is over content at
    /// `x + scroll`, where the tabs' slots are laid out.
    scroll: f32,
    /// Minimized, maximized or fullscreen: not a frame to move windows back to.
    state: WindowState,
}

impl Geometry {
    fn strip_on_screen(&self) -> Rect {
        self.strip.translate(self.inner.min.to_vec2())
    }

    /// The window's titlebar height.
    fn titlebar(&self) -> f32 {
        (self.inner.min.y - self.outer.min.y).max(0.0)
    }
}

/// A tab being dragged by the pointer. The window that received the press keeps the pointer
/// grab for the whole drag, so it alone drives the session (`drive_drag`).
#[derive(Clone, Copy, Debug)]
struct Drag {
    tab: TabId,
    source: WindowId,
    /// Pointer offset inside the tab where it was grabbed.
    grab: Vec2,
    /// Once the tab left its strip: the window that follows the cursor.
    floating: Option<WindowId>,
    /// The strip the floating tab would join if released now, and the slot in it.
    hover: Option<(WindowId, usize)>,
    cursor: Option<Pos2>,
    /// The pointer in the source window's own coordinates, as last seen.
    pointer: Option<Pos2>,
    /// The floating window is hidden because its tab shows as a ghost in another strip.
    hidden: bool,
}

#[derive(Default)]
struct State {
    geometry: HashMap<WindowId, Geometry>,
    /// How each window is shown, for the next launch. Unlike `geometry` it exists where the
    /// platform hides window positions.
    views: HashMap<WindowId, View>,
    drag: Option<Drag>,
    windows: TabWindows,
    placement: HashMap<WindowId, Placement>,
    /// Windows by most recent focus, newest first.
    focus: Vec<WindowId>,
    closed: Vec<TabId>,
    requests: Vec<TabRequest>,
    /// Where the first window opens, and a window created when none is left.
    first: Placement,
    frames: FrameMemory,
    /// The window the user last worked in, as it will be written for the next launch.
    remembered: Option<SavedWindow>,
    /// When `remembered` last changed, in wall-clock milliseconds.
    remembered_at: u64,
    /// What the store holds.
    persisted: Option<SavedWindow>,
    /// Each mode plus the window's own last ordinary frame, including background windows.
    saved: HashMap<WindowId, SavedWindow>,
    /// Each window may still be opening in a different mode.
    opening: Vec<Opening>,
    /// Restore focus once the tab windows have drawn their first frames.
    opening_focus: Option<WindowId>,
    /// A window a drag had hidden when the drag ended without bringing it back.
    reveal: Option<WindowId>,
    /// Lone page / detached side-panel windows whose narrow size must not overwrite `window.frame`.
    frame_excluded: std::collections::HashSet<WindowId>,
}

/// A window as the next launch needs it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    /// The outer rect's top-left, where the platform says.
    position: Option<Pos2>,
    /// The content's size.
    size: Vec2,
    state: WindowState,
}

/// A window opened maximized or fullscreen, until it is seen in the mode. A maximized one is built
/// maximized; a fullscreen one is built as an ordinary window at its saved place, so the OS puts
/// it on the display it was left on (made fullscreen from the start it opens on the main display,
/// whatever its position), and then switched into the mode. So is a maximized one the window
/// manager showed ordinary. The OS keeps the frame to leave the mode to, so none is sent: a window
/// the user snaps or drags out of it stays where it is put.
#[derive(Clone, Copy, Debug)]
struct Opening {
    window: WindowId,
    mode: WindowMode,
    /// When it was first looked at, in wall-clock milliseconds.
    since: Option<u64>,
    /// The switch into the mode was sent.
    entered: bool,
}

/// How long a window may take to reach the mode it opens in before it is taken as ordinary.
const OPENING_MS: u64 = 5_000;

impl Opening {
    /// Whether a window showing `state` is done opening. A maximized one is not on its way to
    /// fullscreen yet: a window manager may maximize a large new window by itself.
    fn reached(&self, state: WindowState) -> bool {
        match state {
            WindowState::Fullscreen => true,
            WindowState::Maximized => self.mode == WindowMode::Maximized,
            WindowState::Normal | WindowState::Minimized => false,
        }
    }
}

impl State {
    fn place(&mut self, window: WindowId, placement: Placement) {
        self.placement.entry(window).or_insert(placement);
    }

    /// Drops state of windows the model no longer has.
    fn forget_gone_windows(&mut self) {
        let windows = &self.windows;
        self.placement.retain(|id, _| windows.window(*id).is_some());
        self.focus.retain(|id| windows.window(*id).is_some());
        self.geometry.retain(|id, _| windows.window(*id).is_some());
        self.views.retain(|id, _| windows.window(*id).is_some());
        self.saved.retain(|id, _| windows.window(*id).is_some());
        self.opening.retain(|o| windows.window(o.window).is_some());
        self.opening_focus = self
            .opening_focus
            .filter(|id| windows.window(*id).is_some());
        self.frame_excluded
            .retain(|id| windows.window(*id).is_some());
        self.reveal = self.reveal.filter(|id| windows.window(*id).is_some());
        // A drag ends with the window its press is in, and shows again what it had hidden.
        if let Some(drag) = self.drag
            && (windows.window(drag.source).is_none()
                || windows.window_of(drag.tab).is_none()
                || drag.floating.is_some_and(|f| windows.window(f).is_none()))
        {
            self.reveal = drag
                .floating
                .filter(|floating| drag.hidden && windows.window(*floating).is_some())
                .or(self.reveal);
            self.drag = None;
        }
        // If the hovered destination vanished mid-drag, drop it and show the hidden floating tab.
        if let Some(drag) = &mut self.drag
            && let Some((hover, _)) = drag.hover
            && windows.window(hover).is_none()
        {
            drag.hover = None;
            if let Some(floating) = drag
                .floating
                .filter(|floating| drag.hidden && windows.window(*floating).is_some())
            {
                drag.hidden = false;
                self.reveal = Some(floating);
            }
        }
    }

    /// The strip under `cursor` (not `floating`, the window being dragged) and the slot there.
    /// With overlapping windows the most recently focused one wins.
    fn hover_target(&self, floating: WindowId, cursor: Pos2) -> Option<(WindowId, usize)> {
        let candidates: Vec<(WindowId, Rect, usize, f32)> = self
            .windows
            .windows()
            .iter()
            .filter(|window| window.id != floating)
            .filter_map(|window| {
                let geometry = self.geometry.get(&window.id)?;
                Some((
                    window.id,
                    geometry.strip_on_screen(),
                    window.tabs.len(),
                    geometry.scroll,
                ))
            })
            .collect();
        hover_slot(&candidates, &self.focus, cursor)
    }

    /// Every mode change is independent. A minimized or slow window must not
    /// prevent another from entering fullscreen.
    fn entering(&mut self, now: u64) -> Option<(WindowId, WindowMode)> {
        for opening in &mut self.opening {
            let Some(view) = self.views.get(&opening.window) else {
                continue;
            };
            if opening.entered || view.state == WindowState::Minimized {
                continue;
            }
            opening.since = Some(now);
            opening.entered = true;
            return Some((opening.window, opening.mode));
        }
        None
    }

    /// Sample all windows, even ones that have not been focused for a long time.
    /// Minimized windows keep their last usable size and position.
    fn remember(&mut self, screens: &Layout, now: u64) {
        self.opening.retain(|o| {
            o.since
                .is_none_or(|since| now.saturating_sub(since) < OPENING_MS)
        });
        let focused = self.focused();
        for (&window, view) in &self.views {
            if self.opening.iter().any(|o| o.window == window) {
                continue;
            }
            let frame = (
                view.position.map(<[f32; 2]>::from),
                <[f32; 2]>::from(view.size),
            );
            let Some(saved) =
                SavedWindow::observe(self.saved.get(&window), view.state, frame, screens)
            else {
                continue;
            };
            if Some(window) == focused
                && !self.frame_excluded.contains(&window)
                && self.remembered.as_ref() != Some(&saved)
            {
                self.remembered = Some(saved.clone());
                self.remembered_at = now;
            }
            if self.saved.get(&window) != Some(&saved) {
                self.saved.insert(window, saved);
            }
        }
    }

    fn start_window(&mut self, window: WindowId, placement: Placement) {
        self.place(window, placement);
        if placement.mode != WindowMode::Normal {
            self.opening.push(Opening {
                window,
                mode: placement.mode,
                since: None,
                entered: false,
            });
        }
    }
    fn size_of(&self, window: WindowId) -> Vec2 {
        self.placement
            .get(&window)
            .map_or(Placement::DEFAULT_SIZE, |placement| placement.size)
    }

    fn focused(&self) -> Option<WindowId> {
        self.focus
            .iter()
            .copied()
            .find(|id| self.windows.window(*id).is_some())
            .or_else(|| self.windows.windows().first().map(|window| window.id))
    }
}

#[derive(Clone, Default)]
pub struct TabWindowHost {
    state: Arc<Mutex<State>>,
}

impl TabWindowHost {
    /// Legacy profiles only held one frame and a flat list of tabs.
    pub fn restore(tabs: impl IntoIterator<Item = TabId>, first: Placement) -> Self {
        let host = Self::default();
        {
            let mut state = host.lock();
            state.first = first;
            state.windows = TabWindows::from_tabs(tabs);
            if let Some(id) = state.focused() {
                state.start_window(id, first);
            }
        }
        host
    }

    /// Recreate the window groups from known tab documents. Window IDs and
    /// viewports are freshly allocated; only tab IDs are stable across runs.
    pub fn restore_desktop(
        tabs: impl IntoIterator<Item = TabId>,
        mut desktop: Desktop,
        previous: Option<SavedWindow>,
        screens: &Layout,
        area: Option<Rect>,
    ) -> Self {
        let fallback = Placement::for_work_area(area);
        if desktop.windows.is_empty() {
            let first = previous
                .as_ref()
                .and_then(|frame| Placement::from_saved(frame, screens, area))
                .unwrap_or(fallback);
            let host = Self::restore(tabs, first);
            if let Some(saved) = previous {
                host.seed_saved(saved);
            }
            return host;
        }

        desktop.reconcile(tabs);
        let host = Self::default();
        {
            let mut state = host.lock();
            state.first = fallback;
            for strip in desktop.windows {
                let mut window = None;
                for tab in strip.tabs {
                    window = Some(state.windows.add_tab(window, tab));
                }
                let Some(id) = window else { continue };
                state.windows.select(strip.active);
                let placement = strip
                    .frame
                    .as_ref()
                    .and_then(|frame| Placement::from_saved(frame, screens, area))
                    .unwrap_or(fallback);
                state.start_window(id, placement);
                if let Some(frame) = strip.frame {
                    state.saved.insert(id, frame);
                }
                if Some(strip.active) == desktop.focused {
                    state.focus.push(id);
                    state.first = placement;
                }
            }
            if state.windows.windows().len() > 1 {
                state.opening_focus = state.focused();
            }
            state.remembered = previous.clone();
            state.persisted = previous;
        }
        host
    }

    /// Sample tab order, selection and window frames under one lock. Nothing
    /// transient (OS handles, drag state, content, credentials) is serialized here.
    pub fn desktop(&self) -> Desktop {
        let state = self.lock();
        let focused = state
            .opening_focus
            .or_else(|| state.focused())
            .and_then(|id| state.windows.window(id))
            .map(|window| window.active);
        let windows = state
            .windows
            .windows()
            .iter()
            .map(|window| Strip {
                tabs: window.tabs.clone(),
                active: window.active,
                frame: state.saved.get(&window.id).cloned(),
            })
            .collect();
        Desktop { windows, focused }
    }
    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    pub fn snapshot(&self) -> Vec<(TabWindow, Placement)> {
        let state = self.lock();
        state
            .windows
            .windows()
            .iter()
            .map(|window| {
                let placement = state.placement.get(&window.id).copied().unwrap_or_default();
                (window.clone(), placement)
            })
            .collect()
    }

    pub fn window(&self, id: WindowId) -> Option<TabWindow> {
        self.lock().windows.window(id).cloned()
    }

    pub fn ordered_tabs(&self) -> Vec<TabId> {
        self.lock().windows.ordered_tabs()
    }

    pub fn is_empty(&self) -> bool {
        self.lock().windows.is_empty()
    }

    pub fn focused_window(&self) -> Option<WindowId> {
        self.lock().focused()
    }

    /// Records that `window` has keyboard focus.
    pub fn note_focused(&self, window: WindowId) {
        let mut state = self.lock();
        if state.focus.first() != Some(&window) {
            state.focus.retain(|id| *id != window);
            state.focus.insert(0, window);
        }
    }

    /// A new tab joins the window in front, else the first one, else opens a window.
    pub fn add_tab(&self, tab: TabId) -> WindowId {
        let mut state = self.lock();
        let target = state.focused();
        let window = state.windows.add_tab(target, tab);
        let first = state.first;
        // Only the launch's window opens maximized or fullscreen; one made later is ordinary.
        state.place(
            window,
            Placement {
                mode: WindowMode::Normal,
                ..first
            },
        );
        window
    }

    /// Unlike tearing off the selected tab, adding a window does not change
    /// the selection or order in the source window.
    pub fn new_window(&self, source: WindowId, tab: TabId) -> WindowId {
        let mut state = self.lock();
        let size = state.size_of(source);
        let window = state.windows.add_tab(None, tab);
        state.place(
            window,
            Placement {
                position: None,
                size,
                mode: WindowMode::Normal,
            },
        );
        window
    }

    /// Opens `tab` in its own new window at `size` (for detached side-panel tool tabs).
    pub fn new_window_sized(&self, tab: TabId, size: Vec2) -> WindowId {
        let mut state = self.lock();
        let window = state.windows.add_tab(None, tab);
        state.place(
            window,
            Placement {
                position: None,
                size,
                mode: WindowMode::Normal,
            },
        );
        state.frame_excluded.insert(window);
        window
    }

    /// Moves an existing `tab` out of a multi-tab window into its own window at `size`.
    pub fn detach_tab_sized(&self, tab: TabId, size: Vec2) -> Option<WindowId> {
        let mut state = self.lock();
        let window = state.windows.detach(tab)?;
        state.place(
            window,
            Placement {
                position: None,
                size,
                mode: WindowMode::Normal,
            },
        );
        state.frame_excluded.insert(window);
        state.forget_gone_windows();
        Some(window)
    }

    /// Marks windows (such as lone detached side-panel / page windows) whose geometry must not
    /// overwrite the app's remembered main window frame (`window.frame`).
    pub fn set_frame_excluded(&self, windows: impl IntoIterator<Item = WindowId>) {
        self.lock().frame_excluded = windows.into_iter().collect();
    }

    pub fn add_tab_to(&self, window: WindowId, tab: TabId) {
        self.lock().windows.add_tab(Some(window), tab);
    }

    /// Whether `tab` is the one its window shows, and the window is not minimized.
    pub fn is_showing(&self, tab: TabId) -> bool {
        let state = self.lock();
        state.windows.windows().iter().any(|window| {
            window.active == tab
                && state
                    .views
                    .get(&window.id)
                    .is_none_or(|view| view.state != WindowState::Minimized)
        })
    }

    /// Shows `tab` in its window and returns that window.
    pub fn select_tab(&self, tab: TabId) -> Option<WindowId> {
        let mut state = self.lock();
        if state.windows.select(tab) {
            state.windows.window_of(tab)
        } else {
            None
        }
    }

    /// Removes the tab without asking anyone; the app drops its content next frame.
    pub fn close_tab(&self, tab: TabId) {
        let mut state = self.lock();
        if state.windows.close_tab(tab).is_some() {
            state.closed.push(tab);
            state.forget_gone_windows();
        }
    }

    pub fn take_requests(&self) -> Vec<TabRequest> {
        std::mem::take(&mut self.lock().requests)
    }

    pub fn take_closed(&self) -> Vec<TabId> {
        std::mem::take(&mut self.lock().closed)
    }

    pub fn request_close_window(&self, window: WindowId, exit_all: bool) {
        let mut state = self.lock();
        if state.windows.window(window).is_some() {
            let request = if exit_all {
                TabRequest::Exit
            } else {
                TabRequest::CloseWindow(window)
            };
            if !state.requests.contains(&request) {
                state.requests.push(request);
            }
        }
    }

    /// What the OS close button of `window` means on this platform.
    pub fn close_window(&self, window: WindowId) -> WindowClose {
        self.lock().windows.close_window(window, LAST_WINDOW_QUITS)
    }

    /// The tabs of `window`, for closing them one by one.
    pub fn tabs_of(&self, window: WindowId) -> Vec<TabId> {
        self.lock()
            .windows
            .window(window)
            .map(|window| window.tabs.clone())
            .unwrap_or_default()
    }

    /// Applies what a window's strip reported.
    pub fn apply(&self, window: WindowId, events: Vec<TabBarEvent>) {
        let mut state = self.lock();
        for event in events {
            match event {
                TabBarEvent::Select(tab) => {
                    state.windows.select(tab);
                }
                TabBarEvent::Close(tab) => state.requests.push(TabRequest::Close(tab)),
                TabBarEvent::Exit => state.requests.push(TabRequest::Exit),
                TabBarEvent::CloseWindow => state.requests.push(TabRequest::CloseWindow(window)),
                TabBarEvent::CloseOthers(tab) => {
                    let others = Self::tabs_where(&state, window, |other, _| other != tab);
                    state
                        .requests
                        .extend(others.into_iter().map(TabRequest::Close));
                }
                TabBarEvent::CloseToRight(tab) => {
                    let after = state
                        .windows
                        .window(window)
                        .and_then(|window| window.tabs.iter().position(|other| *other == tab));
                    let right = Self::tabs_where(&state, window, |_, index| {
                        after.is_some_and(|after| index > after)
                    });
                    state
                        .requests
                        .extend(right.into_iter().map(TabRequest::Close));
                }
                TabBarEvent::New => state.requests.push(TabRequest::New(window)),
                TabBarEvent::NewWindow => state.requests.push(TabRequest::NewWindow(window)),
                TabBarEvent::Duplicate(tab) => {
                    state.requests.push(TabRequest::Duplicate(window, tab))
                }
                TabBarEvent::ReopenChart => state.requests.push(TabRequest::ReopenChart(window)),
                TabBarEvent::OpenSettings => state.requests.push(TabRequest::OpenSettings(window)),
                TabBarEvent::MoveToNewWindow(tab) => {
                    Self::detach(&mut state, tab, None);
                }
                TabBarEvent::MoveToWindow { tab, window } => {
                    let end = state.windows.window(window).map_or(0, |w| w.tabs.len());
                    state.windows.move_tab(tab, window, end);
                    state.forget_gone_windows();
                }
                TabBarEvent::DragStarted { tab, grab } => {
                    state.drag = Some(Drag {
                        tab,
                        source: window,
                        grab,
                        floating: None,
                        hover: None,
                        cursor: None,
                        pointer: None,
                        hidden: false,
                    });
                }
                // Not about the window host: the window answers these itself (the update host,
                // and the titles, which belong to the tab and the app).
                TabBarEvent::UpdateClicked
                | TabBarEvent::VersionClicked
                | TabBarEvent::SetCustomTitle { .. }
                | TabBarEvent::SetTitleStyle(_)
                | TabBarEvent::SetLink { .. }
                | TabBarEvent::SetLinkToggles { .. } => {}
            }
        }
    }

    /// The tabs of `window` for which `keep(tab, index)` holds, in strip order.
    fn tabs_where(
        state: &State,
        window: WindowId,
        keep: impl Fn(TabId, usize) -> bool,
    ) -> Vec<TabId> {
        state
            .windows
            .window(window)
            .map(|window| {
                window
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(index, tab)| keep(**tab, *index))
                    .map(|(_, tab)| *tab)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn detach(state: &mut State, tab: TabId, position: Option<Pos2>) -> Option<WindowId> {
        let source = state.windows.window_of(tab)?;
        let size = state.size_of(source);
        let window = state.windows.detach(tab)?;
        state.place(
            window,
            Placement {
                position,
                size,
                mode: WindowMode::Normal,
            },
        );
        Some(window)
    }

    /// The Window menu's Move Tab to New Window, for the window in front.
    pub fn detach_active(&self) {
        let mut state = self.lock();
        if let Some(window) = state
            .focused()
            .and_then(|id| state.windows.window(id).cloned())
        {
            Self::detach(&mut state, window.active, None);
        }
    }

    /// The Window menu's Merge All Windows, into the window in front.
    pub fn merge_all(&self) {
        let mut state = self.lock();
        if let Some(target) = state.focused() {
            state.windows.merge_all(target);
            state.forget_gone_windows();
        }
    }

    /// Show Next / Previous Tab in the window in front; returns the tab now showing.
    pub fn cycle(&self, forward: bool) -> Option<TabId> {
        let mut state = self.lock();
        let window = state.focused()?;
        state.windows.cycle(window, forward)
    }

    /// Show Next / Previous Tab in a specific window.
    pub fn cycle_window(&self, window: WindowId, forward: bool) -> Option<TabId> {
        self.lock().windows.cycle(window, forward)
    }

    pub fn viewport_id(window: WindowId) -> ViewportId {
        ViewportId::from_hash_of(("degenview-window", window))
    }

    /// What a window reports every frame for the next launch: where it is (not on Wayland), how
    /// big its content is and how it is shown.
    pub fn publish_view(
        &self,
        window: WindowId,
        position: Option<Pos2>,
        size: Vec2,
        state: WindowState,
    ) {
        let mut host = self.lock();
        // Seen in the mode, a window is done opening and what it shows next is the user's choice.
        // Noted as it is reported: by the app's next tick they may have left the mode again.
        host.opening
            .retain(|o| o.window != window || !o.reached(state));
        host.views.insert(
            window,
            View {
                position,
                size,
                state,
            },
        );
    }

    /// What a window reports every frame: where it is and where its tab strip is.
    pub fn publish_geometry(
        &self,
        window: WindowId,
        outer: Option<Rect>,
        inner: Option<Rect>,
        strip: Rect,
        scroll: f32,
        window_state: WindowState,
    ) {
        let mut state = self.lock();
        match (outer, inner) {
            (Some(outer), Some(inner)) => {
                state.geometry.insert(
                    window,
                    Geometry {
                        outer,
                        inner,
                        strip,
                        scroll,
                        state: window_state,
                    },
                );
            }
            _ => {
                state.geometry.remove(&window);
            }
        }
    }

    /// Puts windows the OS moved or shrank (a sleep that dropped the displays) back where they
    /// were for this arrangement of displays. `layout` is empty where the platform cannot say,
    /// and `now` is wall-clock milliseconds, since sleep stops a monotonic clock.
    pub fn restore_frames(&self, ctx: &egui::Context, layout: Layout, now: u64) {
        let mut state = self.lock();
        if state.drag.is_some() {
            let reveal = state.reveal.take().filter(|id| {
                state.windows.window(*id).is_some()
                    && !state
                        .drag
                        .as_ref()
                        .is_some_and(|d| d.hidden && d.floating == Some(*id))
            });
            drop(state);
            if let Some(window) = reveal {
                let viewport = Self::viewport_id(window);
                ctx.send_viewport_cmd_to(viewport, ViewportCommand::Visible(true));
                ctx.request_repaint_of(viewport);
            }
            return;
        }
        let samples: Vec<Sample> = state
            .windows
            .windows()
            .iter()
            .filter_map(|window| {
                let geometry = state.geometry.get(&window.id)?;
                Some(Sample {
                    id: window.id,
                    frame: Frame {
                        position: geometry.outer.min.into(),
                        size: geometry.inner.size().into(),
                    },
                    transient: geometry.state != WindowState::Normal,
                })
            })
            .collect();
        let moves = state.frames.observe(now, layout.clone(), &samples);
        let reveal = state
            .reveal
            .take()
            .filter(|id| state.windows.window(*id).is_some());
        let mut entering = Vec::new();
        while let Some(entry) = state.entering(now) {
            entering.push(entry);
        }
        let focus = if state.opening_focus.is_some()
            && state
                .windows
                .windows()
                .iter()
                .all(|w| state.views.contains_key(&w.id))
        {
            state.opening_focus.take()
        } else {
            None
        };
        state.remember(&layout, now);
        drop(state);
        if let Some(window) = reveal {
            let viewport = Self::viewport_id(window);
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::Visible(true));
            ctx.request_repaint_of(viewport);
        }
        for (window, mode) in entering {
            let viewport = Self::viewport_id(window);
            ctx.send_viewport_cmd_to(
                viewport,
                match mode {
                    WindowMode::Fullscreen => ViewportCommand::Fullscreen(true),
                    _ => ViewportCommand::Maximized(true),
                },
            );
            ctx.request_repaint_of(viewport);
        }
        if let Some(window) = focus {
            let viewport = Self::viewport_id(window);
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::Focus);
            ctx.request_repaint_of(viewport);
        }
        for (window, frame) in moves {
            let viewport = Self::viewport_id(window);
            ctx.send_viewport_cmd_to(
                viewport,
                ViewportCommand::OuterPosition(Pos2::from(frame.position)),
            );
            ctx.send_viewport_cmd_to(viewport, ViewportCommand::InnerSize(Vec2::from(frame.size)));
            // A window hidden through the sleep draws nothing until asked.
            ctx.request_repaint_of(viewport);
        }
    }

    /// The window frame to write for the next launch, once it has held still for `settle_ms`
    /// (a window being dragged changes every tick). `mark_saved` follows a successful write.
    pub fn unsaved_frame(&self, now: u64, settle_ms: u64) -> Option<SavedWindow> {
        let state = self.lock();
        let remembered = state.remembered.as_ref()?;
        (state.persisted.as_ref() != Some(remembered)
            && now.saturating_sub(state.remembered_at) >= settle_ms)
            .then(|| remembered.clone())
    }

    /// What the store held at launch: the frame to keep while the window opens maximized or
    /// fullscreen, which shows nothing of the one to return to.
    pub fn seed_saved(&self, saved: SavedWindow) {
        let mut state = self.lock();
        if let Some(window) = state.windows.windows().first().map(|window| window.id) {
            state.saved.insert(window, saved.clone());
        }
        state.remembered = Some(saved.clone());
        state.persisted = Some(saved);
    }

    /// Takes what the windows show now. A window draws more often than the app's tick, so
    /// before the app quits this is read again: a resize just before Quit must not be lost.
    pub fn note_views(&self, screens: &Layout, now: u64) {
        self.lock().remember(screens, now);
    }

    /// The store holds `saved`: it is not offered again until the window changes.
    pub fn mark_saved(&self, saved: SavedWindow) {
        self.lock().persisted = Some(saved);
    }

    /// What `window`'s strip shows of a drag: a tab of its own following the pointer, or a tab
    /// from another window hovering over it.
    pub fn drag_view(&self, window: WindowId) -> HostDragView {
        let state = self.lock();
        let (Some(drag), Some(geometry)) = (state.drag, state.geometry.get(&window)) else {
            return HostDragView::default();
        };
        let count = state
            .windows
            .window(window)
            .map_or(0, |window| window.tabs.len());
        let mut view = HostDragView::default();
        if drag.source == window
            && drag.floating.is_none()
            && let Some(pointer) = drag.pointer
        {
            let width = tab_bar::tab_width(count, geometry.strip.width());
            let left = tab_bar::dragged_left(
                pointer.x - geometry.strip.left() + geometry.scroll,
                drag.grab.x,
                count,
                width,
            );
            view.dragging = Some((drag.tab, left));
        }
        if let Some((target, slot)) = drag.hover
            && target == window
            && let Some(cursor) = drag.cursor
        {
            let width = tab_bar::tab_width(count + 1, geometry.strip.width());
            // Where the ghost is drawn is on screen, so the slots are shifted by the scroll.
            let low = (tab_bar::tab_left(0, width) - geometry.scroll).max(0.0);
            let high = (tab_bar::tab_left(count, width) - geometry.scroll)
                .min(geometry.strip.width() - width)
                .max(low);
            let left =
                (cursor.x - geometry.strip_on_screen().left() - drag.grab.x).clamp(low, high);
            view.incoming = Some((drag.tab, slot, left));
        }
        view
    }

    /// Advances the drag; every window calls this each frame. The window that got the press sees
    /// the pointer and reorders inside the strip. With the OS's cursor and button state any
    /// window can carry the drag on, which it must: the floating window is hidden while its tab
    /// shows as a ghost, and a hidden window runs no frames. Past the strip the tab tears off into
    /// a window that follows the cursor, and on release the tab joins the strip under it.
    pub fn drive_drag(&self, ctx: &egui::Context, window: WindowId) {
        let egui_down = ctx.input(|input| input.pointer.primary_down());
        let down = crate::native_bridge::primary_button_down().unwrap_or(egui_down);
        let cursor = crate::native_bridge::global_cursor(ctx.pixels_per_point());
        self.drive_drag_with(ctx, window, down, cursor);
    }

    /// `drive_drag` with the button and the OS cursor given (tests have no real mouse).
    fn drive_drag_with(
        &self,
        ctx: &egui::Context,
        window: WindowId,
        down: bool,
        os_cursor: Option<Pos2>,
    ) {
        let mut commands: Vec<(ViewportId, ViewportCommand)> = Vec::new();
        let mut repaint: Vec<ViewportId> = Vec::new();
        {
            let mut state = self.lock();
            let Some(mut drag) = state.drag else {
                return;
            };
            let is_source = drag.source == window;
            // Only the press's window sees the pointer; the others need the OS cursor.
            if !is_source && os_cursor.is_none() {
                return;
            }
            let pointer = if is_source {
                ctx.input(|input| input.pointer.latest_pos())
            } else {
                None
            };
            let source = drag.source;
            let geometry = state.geometry.get(&source).copied();
            let previous_hover = drag.hover;
            drag.pointer = pointer.or(drag.pointer);

            match geometry {
                None => {
                    if is_source {
                        Self::drive_without_geometry(&mut state, &mut drag, pointer, down);
                    }
                }
                Some(geometry) => {
                    // The OS's cursor when it tells us. Window-relative pointer positions are
                    // only trustworthy while the source window stands still.
                    let source_moves = drag.floating == Some(source);
                    let cursor = os_cursor
                        .or_else(|| {
                            (!source_moves && is_source)
                                .then(|| pointer.map(|p| geometry.inner.min + p.to_vec2()))
                                .flatten()
                        })
                        .or(drag.cursor);
                    drag.cursor = cursor;
                    if !down {
                        let mut moved = false;
                        if let Some((target, index)) = drag.hover {
                            moved = state.windows.move_tab(drag.tab, target, index);
                            state.forget_gone_windows();
                            if moved {
                                commands.push((Self::viewport_id(target), ViewportCommand::Focus));
                            }
                        }
                        if !moved
                            && drag.hidden
                            && let Some(floating) = drag
                                .floating
                                .filter(|floating| state.windows.window(*floating).is_some())
                        {
                            commands.push((
                                Self::viewport_id(floating),
                                ViewportCommand::Visible(true),
                            ));
                        }
                        state.drag = None;
                        repaint.push(ViewportId::ROOT);
                        drag.hover = None;
                    } else if let Some(floating) = drag.floating {
                        if source_moves && os_cursor.is_none() {
                            // No way to follow the cursor ourselves: the OS drags the window.
                            commands.push((Self::viewport_id(source), ViewportCommand::StartDrag));
                            state.drag = None;
                        } else if let Some(cursor) = cursor {
                            drag.hover = state.hover_target(floating, cursor);
                            // Over a strip the dragged tab shows there as a ghost, so its own
                            // window is hidden.
                            let hovering = drag.hover.is_some();
                            if hovering != drag.hidden {
                                drag.hidden = hovering;
                                if hovering && state.reveal == Some(floating) {
                                    state.reveal = None;
                                }
                                commands.push((
                                    Self::viewport_id(floating),
                                    ViewportCommand::Visible(!hovering),
                                ));
                            }
                            if !hovering {
                                commands.push((
                                    Self::viewport_id(floating),
                                    ViewportCommand::OuterPosition(
                                        cursor - float_offset(drag.grab, geometry.titlebar()),
                                    ),
                                ));
                            }
                        }
                        // A hidden window gets no frames of its own; ask for the next one anyway
                        // so it comes back as soon as the tab leaves the strip.
                        repaint.push(Self::viewport_id(floating));
                    } else if is_source && let Some(pointer) = pointer {
                        Self::drive_reorder(
                            &mut state, &mut drag, source, geometry, pointer, cursor,
                        );
                    }
                    if state.drag.is_some() {
                        state.drag = Some(drag);
                    }
                }
            }
            // The strip under the cursor follows it with its ghost tab every frame.
            if let Some(hover) = drag.hover {
                repaint.push(Self::viewport_id(hover.0));
            }
            if let Some(previous) = previous_hover
                && previous_hover != drag.hover
            {
                repaint.push(Self::viewport_id(previous.0));
            }
        }
        for (viewport, command) in commands {
            if command == ViewportCommand::StartDrag {
                chrome::start_window_drag(ctx, viewport);
            } else {
                ctx.send_viewport_cmd_to(viewport, command);
            }
        }
        for viewport in repaint {
            ctx.request_repaint_of(viewport);
        }
        ctx.request_repaint();
    }

    fn drive_reorder(
        state: &mut State,
        drag: &mut Drag,
        window: WindowId,
        geometry: Geometry,
        pointer: Pos2,
        cursor: Option<Pos2>,
    ) {
        let Some(count) = state.windows.window(window).map(|window| window.tabs.len()) else {
            return;
        };
        if !tab_bar::is_outside_tear_off_zone(pointer, geometry.strip) {
            let width = tab_bar::tab_width(count, geometry.strip.width());
            let left = tab_bar::dragged_left(
                pointer.x - geometry.strip.left() + geometry.scroll,
                drag.grab.x,
                count,
                width,
            );
            state
                .windows
                .reorder(drag.tab, tab_bar::dragged_slot(left, count, width));
            return;
        }
        // Left the strip: the tab becomes a window under the cursor (a lone tab already is one).
        let Some(cursor) = cursor else {
            return;
        };
        if count > 1 {
            let position = cursor - float_offset(drag.grab, geometry.titlebar());
            let size = geometry.inner.size();
            if let Some(new) = Self::detach_with(state, drag.tab, Some(position), size) {
                drag.floating = Some(new);
            }
        } else {
            drag.floating = Some(window);
        }
    }

    /// Without screen coordinates a tab can still leave its strip, into a window the OS places.
    fn drive_without_geometry(
        state: &mut State,
        drag: &mut Drag,
        pointer: Option<Pos2>,
        down: bool,
    ) {
        let leaving = pointer.is_some_and(|pointer| {
            pointer.y > tab_bar::HEIGHT * 2.5 || pointer.y < -tab_bar::HEIGHT
        });
        if leaving {
            let _ = Self::detach(state, drag.tab, None);
        }
        if leaving || !down {
            state.drag = None;
        }
    }

    fn detach_with(
        state: &mut State,
        tab: TabId,
        position: Option<Pos2>,
        size: Vec2,
    ) -> Option<WindowId> {
        let window = state.windows.detach(tab)?;
        state.place(
            window,
            Placement {
                position,
                size,
                mode: WindowMode::Normal,
            },
        );
        Some(window)
    }

    /// The tab showing in the window in front.
    pub fn focused_tab(&self) -> Option<TabId> {
        let state = self.lock();
        let window = state.focused()?;
        state.windows.window(window).map(|window| window.active)
    }
}

/// Where the cursor sits relative to a window's top-left while it carries a torn-off tab: over
/// the tab, which is the first one in its strip.
fn float_offset(grab: Vec2, titlebar: f32) -> Vec2 {
    vec2(
        chrome::leading_inset(false) + tab_bar::tab_left(0, 0.0) + grab.x,
        titlebar + 4.0 + grab.y,
    )
}

/// Slack above and below a strip in which a dragged tab still counts as over it.
const DROP_SLACK: f32 = 14.0;

/// The strip (`id`, screen rect, tab count) the cursor is over and the slot there, preferring
/// the window focused most recently.
fn hover_slot(
    strips: &[(WindowId, Rect, usize, f32)],
    focus: &[WindowId],
    cursor: Pos2,
) -> Option<(WindowId, usize)> {
    let rank = |id: WindowId| {
        focus
            .iter()
            .position(|other| *other == id)
            .unwrap_or(usize::MAX)
    };
    strips
        .iter()
        .filter(|(_, strip, _, _)| strip.expand2(vec2(0.0, DROP_SLACK)).contains(cursor))
        .min_by_key(|(id, _, _, _)| rank(*id))
        .map(|(id, strip, count, scroll)| {
            let width = tab_bar::tab_width(*count, strip.width());
            (
                *id,
                tab_bar::insertion_at(cursor.x - strip.left() + scroll, *count, width),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    impl TabWindowHost {
        fn window_of(&self, tab: TabId) -> Option<WindowId> {
            self.lock().windows.window_of(tab)
        }
    }

    #[test]
    fn restore_opens_one_window_with_every_tab() {
        let host = TabWindowHost::restore([4, 2, 7], Placement::default());
        let windows = host.snapshot();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].0.tabs, vec![4, 2, 7]);
        assert_eq!(windows[0].0.active, 4);
    }

    #[test]
    fn a_new_tab_opens_a_window_when_the_last_one_closed() {
        let host = TabWindowHost::restore([1], Placement::default());
        let closed = host.focused_window().unwrap();
        host.close_tab(1);
        // The closed window's id lingers in the focus order; it must not count as focused.
        assert_eq!(host.focused_window(), None);
        host.add_tab(2);
        let reopened = host.focused_window().expect("a window holds the new tab");
        assert_ne!(reopened, closed);
        assert_eq!(host.window_of(2), Some(reopened));
    }

    #[test]
    fn new_tabs_join_the_window_in_front() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        host.apply(
            host.focused_window().unwrap(),
            vec![TabBarEvent::MoveToNewWindow(2)],
        );
        let second = host.window_of(2).unwrap();
        host.note_focused(second);
        host.add_tab(3);
        assert_eq!(host.window_of(3), Some(second));
        assert_eq!(host.ordered_tabs(), vec![1, 2, 3]);
    }

    #[test]
    fn the_os_close_of_the_only_window_follows_the_platform_policy() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        let window = host.focused_window().unwrap();
        let expected = if LAST_WINDOW_QUITS {
            WindowClose::Quit
        } else {
            WindowClose::CloseTabs
        };
        assert_eq!(host.close_window(window), expected);
    }

    #[test]
    fn strip_events_edit_or_queue() {
        let host = TabWindowHost::restore([1, 2, 3], Placement::default());
        let window = host.focused_window().unwrap();
        host.apply(
            window,
            vec![
                TabBarEvent::Select(3),
                TabBarEvent::Close(2),
                TabBarEvent::New,
                TabBarEvent::OpenSettings,
            ],
        );
        assert_eq!(host.window(window).unwrap().active, 3);
        // Closing waits for the app (an unsaved script may object); the tab is still there.
        assert_eq!(host.ordered_tabs(), vec![1, 2, 3]);
        assert_eq!(
            host.take_requests(),
            vec![
                TabRequest::Close(2),
                TabRequest::New(window),
                TabRequest::OpenSettings(window)
            ]
        );
        assert!(host.take_requests().is_empty());
    }

    #[test]
    fn closing_a_tab_reports_it_once_and_forgets_an_emptied_window() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        let home = host.focused_window().unwrap();
        host.apply(home, vec![TabBarEvent::MoveToNewWindow(2)]);
        let other = host.window_of(2).unwrap();
        host.note_focused(other);
        host.close_tab(2);
        assert_eq!(host.take_closed(), vec![2]);
        assert!(host.take_closed().is_empty());
        assert_eq!(host.focused_window(), Some(home));
        assert!(host.window(other).is_none());
    }

    #[test]
    fn move_to_window_appends_and_merge_all_gathers() {
        let host = TabWindowHost::restore([1, 2, 3], Placement::default());
        let home = host.focused_window().unwrap();
        host.apply(home, vec![TabBarEvent::MoveToNewWindow(3)]);
        let other = host.window_of(3).unwrap();
        host.apply(
            home,
            vec![TabBarEvent::MoveToWindow {
                tab: 1,
                window: other,
            }],
        );
        assert_eq!(host.window(other).unwrap().tabs, vec![3, 1]);
        host.note_focused(home);
        host.merge_all();
        assert_eq!(host.snapshot().len(), 1);
        assert_eq!(host.ordered_tabs(), vec![2, 3, 1]);
    }

    #[test]
    fn cycling_and_active_tab_follow_the_window_in_front() {
        let host = TabWindowHost::restore([1, 2, 3], Placement::default());
        assert_eq!(host.focused_tab(), Some(1));
        assert_eq!(host.cycle(true), Some(2));
        assert_eq!(host.focused_tab(), Some(2));
        assert_eq!(host.cycle(false), Some(1));
    }

    fn strip(x: f32, y: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(800.0, tab_bar::HEIGHT))
    }

    #[test]
    fn the_cursor_over_a_strip_picks_its_slot() {
        let strips = [(1, strip(0.0, 100.0), 3, 0.0)];
        assert_eq!(hover_slot(&strips, &[], pos2(5.0, 110.0)), Some((1, 0)));
        assert_eq!(hover_slot(&strips, &[], pos2(795.0, 110.0)), Some((1, 3)));
        // A little above or below still counts; well away does not.
        assert!(hover_slot(&strips, &[], pos2(100.0, 100.0 - DROP_SLACK + 1.0)).is_some());
        assert_eq!(hover_slot(&strips, &[], pos2(100.0, 300.0)), None);
        assert_eq!(hover_slot(&strips, &[], pos2(900.0, 110.0)), None);
    }

    #[test]
    fn overlapping_strips_go_to_the_window_focused_most_recently() {
        let strips = [
            (1, strip(0.0, 100.0), 2, 0.0),
            (2, strip(0.0, 100.0), 2, 0.0),
        ];
        assert_eq!(
            hover_slot(&strips, &[2, 1], pos2(10.0, 110.0)).unwrap().0,
            2
        );
        assert_eq!(
            hover_slot(&strips, &[1, 2], pos2(10.0, 110.0)).unwrap().0,
            1
        );
    }

    #[test]
    fn a_floating_window_sits_so_the_tab_stays_under_the_cursor() {
        let offset = float_offset(vec2(30.0, 8.0), 28.0);
        assert_eq!(
            offset,
            vec2(
                chrome::leading_inset(false) + tab_bar::tab_left(0, 0.0) + 30.0,
                28.0 + 4.0 + 8.0
            )
        );
    }

    /// One egui frame with the primary button down and the pointer at `x` on the strip.
    fn drag_frame(host: &TabWindowHost, window: WindowId, x: f32) {
        let ctx = egui::Context::default();
        let pos = pos2(x, 17.0);
        let input = egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ],
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            host.drive_drag_with(ui.ctx(), window, true, None)
        });
        // Nothing paints it; egui insists the font texture upload is acknowledged.
        output.textures_delta.clear();
    }

    fn started_drag(host: &TabWindowHost, tab: TabId, grab_x: f32) -> WindowId {
        let window = host.focused_window().unwrap();
        let strip = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, tab_bar::HEIGHT));
        let inner = Rect::from_min_size(pos2(100.0, 128.0), vec2(800.0, 600.0));
        let outer = Rect::from_min_size(pos2(100.0, 100.0), vec2(800.0, 628.0));
        host.publish_geometry(
            window,
            Some(outer),
            Some(inner),
            strip,
            0.0,
            WindowState::Normal,
        );
        host.apply(
            window,
            vec![TabBarEvent::DragStarted {
                tab,
                grab: vec2(grab_x, 5.0),
            }],
        );
        window
    }

    #[test]
    fn a_dragged_tab_follows_the_pointer_and_reorders_by_its_centre() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        let window = started_drag(&host, 2, 10.0);
        // Nothing to show until the pointer has been seen.
        assert_eq!(host.drag_view(window), HostDragView::default());

        // 200 − 10 grabbed: the tab's left edge is 190, its centre is over slot 1 where it is.
        drag_frame(&host, window, 200.0);
        assert_eq!(host.drag_view(window).dragging, Some((2, 190.0)));
        assert_eq!(host.ordered_tabs(), vec![1, 2]);

        // Dragged far left: pinned to the first slot, and now over it.
        drag_frame(&host, window, 0.0);
        let left = tab_bar::tab_left(0, tab_bar::tab_width(2, 800.0));
        assert_eq!(host.drag_view(window).dragging, Some((2, left)));
        assert_eq!(host.ordered_tabs(), vec![2, 1]);
        assert_eq!(host.drag_view(window).incoming, None);
    }

    #[test]
    fn a_scrolled_strip_reorders_by_the_slot_under_the_pointer_not_the_screen_position() {
        let host = TabWindowHost::restore(
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            Placement::default(),
        );
        let window = host.focused_window().unwrap();
        // A strip too narrow for twelve tabs, scrolled to its end.
        let strip = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, tab_bar::HEIGHT));
        let inner = Rect::from_min_size(pos2(100.0, 128.0), vec2(400.0, 600.0));
        let outer = Rect::from_min_size(pos2(100.0, 100.0), vec2(400.0, 628.0));
        let scroll = tab_bar::max_scroll(12, 400.0);
        assert!(scroll > 0.0);
        host.publish_geometry(
            window,
            Some(outer),
            Some(inner),
            strip,
            scroll,
            WindowState::Normal,
        );
        host.apply(
            window,
            vec![TabBarEvent::DragStarted {
                tab: 12,
                grab: vec2(10.0, 5.0),
            }],
        );
        // The pointer near the strip's left edge is over a later slot than the first.
        drag_frame(&host, window, 20.0);
        let width = tab_bar::tab_width(12, 400.0);
        let (_, left) = host.drag_view(window).dragging.unwrap();
        assert_eq!(left, tab_bar::dragged_left(20.0 + scroll, 10.0, 12, width));
        let slot = tab_bar::dragged_slot(left, 12, width);
        assert!(slot > 0, "scrolled content is not the first slot: {slot}");
        assert_eq!(host.ordered_tabs()[slot], 12);
    }

    #[test]
    fn the_session_ends_with_its_source_window() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        let window = started_drag(&host, 2, 10.0);
        host.close_tab(2);
        host.close_tab(1);
        assert_eq!(host.drag_view(window), HostDragView::default());
    }

    #[test]
    fn a_detached_window_opens_at_its_source_size() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        let home = host.focused_window().unwrap();
        host.apply(home, vec![TabBarEvent::MoveToNewWindow(2)]);
        let detached = host.window_of(2).unwrap();
        let placement = host
            .snapshot()
            .into_iter()
            .find(|(window, _)| window.id == detached)
            .unwrap()
            .1;
        assert_eq!(placement.size, Placement::DEFAULT_SIZE);
    }

    fn area(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(w, h))
    }

    #[test]
    fn a_laptop_gets_most_of_its_usable_area_centered() {
        let placement = Placement::for_work_area(Some(area(0.0, 38.0, 1512.0, 944.0)));
        assert!((placement.size.x - 1209.6).abs() < 0.01);
        assert!((placement.size.y - 849.6).abs() < 0.01);
        let position = placement.position.unwrap();
        assert!((position.x - 151.2).abs() < 0.01);
        assert!((position.y - (38.0 + 944.0 / 2.0 - 849.6 / 2.0)).abs() < 0.01);
    }

    #[test]
    fn a_huge_display_is_capped() {
        let placement = Placement::for_work_area(Some(area(0.0, 0.0, 5120.0, 1400.0)));
        assert_eq!(placement.size, vec2(2000.0, 1260.0));
    }

    #[test]
    fn a_portrait_display_takes_the_minimum_width_not_more_than_it_has() {
        let placement = Placement::for_work_area(Some(area(0.0, 0.0, 1080.0, 1900.0)));
        assert_eq!(placement.size, vec2(960.0, 1300.0));
        let tiny = Placement::for_work_area(Some(area(0.0, 0.0, 800.0, 500.0)));
        assert_eq!(tiny.size, vec2(800.0, 500.0));
        assert_eq!(tiny.position, Some(pos2(0.0, 0.0)));
    }

    #[test]
    fn a_second_display_centers_in_its_own_area() {
        let placement = Placement::for_work_area(Some(area(1080.0, -400.0, 2560.0, 1400.0)));
        assert_eq!(placement.size, vec2(2000.0, 1260.0));
        assert_eq!(
            placement.position,
            Some(pos2(1080.0 + 280.0, -400.0 + 70.0))
        );
    }

    #[test]
    fn an_unknown_screen_keeps_the_fixed_size() {
        assert_eq!(Placement::for_work_area(None), Placement::default());
    }

    #[test]
    fn the_first_placement_opens_the_restored_window() {
        let first = Placement::for_work_area(Some(area(0.0, 0.0, 1512.0, 944.0)));
        let host = TabWindowHost::restore([1], first);
        let (_, placement) = host.snapshot().remove(0);
        assert_eq!(placement, first);
    }
    fn show(host: &TabWindowHost, window: WindowId, outer_x: f32, state: WindowState) {
        let strip = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, tab_bar::HEIGHT));
        let inner = Rect::from_min_size(pos2(outer_x, 128.0), vec2(800.0, 600.0));
        let outer = Rect::from_min_size(pos2(outer_x, 100.0), vec2(800.0, 628.0));
        host.publish_geometry(window, Some(outer), Some(inner), strip, 0.0, state);
        host.publish_view(window, Some(outer.min), inner.size(), state);
    }

    fn tick(host: &TabWindowHost, now: u64) {
        host.restore_frames(&egui::Context::default(), vec![[0, 0, 1512, 982]], now);
    }

    #[test]
    fn a_window_is_offered_for_saving_once_it_holds_still() {
        let host = TabWindowHost::restore([1], Placement::default());
        let window = host.focused_window().unwrap();
        show(&host, window, 100.0, WindowState::Normal);
        tick(&host, 10_000);
        assert_eq!(host.unsaved_frame(10_500, 1_000), None);
        // Dragged: the clock restarts.
        show(&host, window, 140.0, WindowState::Normal);
        tick(&host, 10_800);
        assert_eq!(host.unsaved_frame(11_500, 1_000), None);
        let saved = host.unsaved_frame(11_900, 1_000).expect("held still");
        assert_eq!(saved.position, Some([140.0, 100.0]));
        assert_eq!(saved.size, [800.0, 600.0]);
        host.mark_saved(saved);
        assert_eq!(host.unsaved_frame(20_000, 0), None);
    }

    #[test]
    fn quitting_does_not_wait_for_the_window_to_settle() {
        let host = TabWindowHost::restore([1], Placement::default());
        let window = host.focused_window().unwrap();
        show(&host, window, 100.0, WindowState::Normal);
        tick(&host, 10_000);
        assert!(host.unsaved_frame(10_000, 0).is_some());
    }

    #[test]
    fn fullscreen_is_saved_as_a_mode_over_the_frame_it_leaves_to() {
        let host = TabWindowHost::restore([1], Placement::default());
        let window = host.focused_window().unwrap();
        show(&host, window, 100.0, WindowState::Normal);
        tick(&host, 10_000);
        show(&host, window, 0.0, WindowState::Fullscreen);
        tick(&host, 10_250);
        let saved = host.unsaved_frame(10_250, 0).expect("changed");
        assert_eq!(saved.mode, WindowMode::Fullscreen);
        assert_eq!(saved.position, Some([100.0, 100.0]));
    }

    #[test]
    fn a_window_that_hides_its_position_is_still_remembered() {
        let host = TabWindowHost::restore([1], Placement::default());
        let window = host.focused_window().unwrap();
        host.publish_view(window, None, vec2(1100.0, 700.0), WindowState::Normal);
        host.restore_frames(&egui::Context::default(), Vec::new(), 10_000);
        let saved = host.unsaved_frame(10_000, 0).expect("noted");
        assert_eq!(saved.position, None);
        assert_eq!(saved.size, [1100.0, 700.0]);
    }

    #[test]
    fn a_window_that_opens_in_a_mode_keeps_the_saved_frame_to_return_to() {
        let saved = SavedWindow {
            position: Some([120.0, 80.0]),
            size: [1300.0, 800.0],
            mode: WindowMode::Maximized,
            screens: vec![[0, 0, 1512, 982]],
        };
        let host = TabWindowHost::restore([1], Placement::default());
        host.seed_saved(saved.clone());
        let window = host.focused_window().unwrap();
        show(&host, window, 0.0, WindowState::Maximized);
        tick(&host, 10_000);
        assert_eq!(host.unsaved_frame(10_000, 0), None, "nothing new to write");
        show(&host, window, 300.0, WindowState::Normal);
        tick(&host, 10_250);
        assert_eq!(
            host.unsaved_frame(10_250, 0).unwrap().position,
            Some([300.0, 100.0])
        );
    }

    #[test]
    fn a_minimized_window_leaves_the_saved_frame_alone() {
        let host = TabWindowHost::restore([1], Placement::default());
        let window = host.focused_window().unwrap();
        show(&host, window, 100.0, WindowState::Normal);
        tick(&host, 10_000);
        let before = host.unsaved_frame(10_000, 0);
        show(&host, window, -32_000.0, WindowState::Minimized);
        tick(&host, 10_250);
        assert_eq!(host.unsaved_frame(10_250, 0), before);
    }

    #[test]
    fn the_first_window_opens_in_the_saved_mode_and_later_ones_do_not() {
        let first = Placement {
            mode: WindowMode::Fullscreen,
            ..Placement::default()
        };
        let host = TabWindowHost::restore([1, 2], first);
        let (home, placement) = host.snapshot().remove(0);
        assert_eq!(placement.mode, WindowMode::Fullscreen);
        host.apply(home.id, vec![TabBarEvent::MoveToNewWindow(2)]);
        let detached = host.window_of(2).unwrap();
        let (_, placement) = host
            .snapshot()
            .into_iter()
            .find(|(window, _)| window.id == detached)
            .unwrap();
        assert_eq!(placement.mode, WindowMode::Normal);
    }

    #[test]
    fn only_a_maximized_placement_builds_a_maximized_window() {
        let at = |mode| Placement {
            position: Some(pos2(120.0, 80.0)),
            size: vec2(1300.0, 800.0),
            mode,
        };
        let build = |mode| at(mode).apply(egui::ViewportBuilder::default());
        let maximized = build(WindowMode::Maximized);
        assert_eq!(maximized.maximized, Some(true));
        assert_eq!(maximized.position, Some(pos2(120.0, 80.0)));
        assert_eq!(maximized.inner_size, Some(vec2(1300.0, 800.0)));
        assert_eq!(build(WindowMode::Normal).maximized, None);
        assert_eq!(build(WindowMode::Fullscreen).maximized, None);
        assert_eq!(build(WindowMode::Fullscreen).fullscreen, None);
    }

    #[test]
    fn the_saved_window_becomes_the_first_placement() {
        let saved = SavedWindow {
            position: Some([120.0, 80.0]),
            size: [1300.0, 800.0],
            mode: WindowMode::Maximized,
            screens: vec![[0, 0, 1512, 982]],
        };
        let placement = Placement::from_saved(
            &saved,
            &vec![[0, 0, 1512, 982]],
            Some(area(0.0, 38.0, 1512.0, 944.0)),
        )
        .expect("usable");
        assert_eq!(placement.position, Some(pos2(120.0, 80.0)));
        assert_eq!(placement.size, vec2(1300.0, 800.0));
        assert_eq!(placement.mode, WindowMode::Maximized);
    }

    fn opening_host(mode: WindowMode) -> (TabWindowHost, WindowId) {
        let first = Placement {
            position: Some(pos2(120.0, 80.0)),
            size: vec2(1300.0, 800.0),
            mode,
        };
        let host = TabWindowHost::restore([1], first);
        let window = host.focused_window().unwrap();
        (host, window)
    }

    #[test]
    fn a_window_is_switched_into_its_mode_once_it_has_drawn_in_its_place() {
        let (host, window) = opening_host(WindowMode::Fullscreen);
        assert_eq!(host.lock().entering(1_000), None, "not drawn yet");
        show(&host, window, 120.0, WindowState::Normal);
        assert_eq!(
            host.lock().entering(1_250),
            Some((window, WindowMode::Fullscreen))
        );
        assert_eq!(host.lock().entering(1_500), None, "only once");
    }

    #[test]
    fn a_window_created_in_its_mode_is_not_switched_back_when_the_user_leaves_it() {
        let (host, window) = opening_host(WindowMode::Maximized);
        // Built maximized, so it is never seen as an ordinary window before the user's choice.
        show(&host, window, 0.0, WindowState::Maximized);
        assert_eq!(host.lock().entering(1_000), None);
        show(&host, window, 0.0, WindowState::Normal);
        assert_eq!(host.lock().entering(9_000), None, "the user left the mode");
    }

    #[test]
    fn a_mode_is_entered_where_window_positions_are_unknown() {
        let (host, window) = opening_host(WindowMode::Fullscreen);
        host.publish_view(window, None, vec2(1300.0, 800.0), WindowState::Normal);
        assert_eq!(
            host.lock().entering(1_000),
            Some((window, WindowMode::Fullscreen))
        );
    }

    #[test]
    fn a_window_a_drag_hid_comes_back_when_the_drag_dies_with_its_source() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        let source = host.focused_window().unwrap();
        host.apply(
            source,
            vec![TabBarEvent::DragStarted {
                tab: 2,
                grab: vec2(10.0, 10.0),
            }],
        );
        // Torn off, then held over the source's strip again: its own window is hidden.
        let floating = {
            let mut state = host.lock();
            let floating = TabWindowHost::detach(&mut state, 2, None).unwrap();
            let drag = state.drag.as_mut().unwrap();
            drag.floating = Some(floating);
            drag.hidden = true;
            floating
        };
        host.close_tab(1);
        assert!(host.lock().drag.is_none());
        assert_eq!(host.lock().reveal, Some(floating));
        tick(&host, 1_000);
        assert_eq!(host.lock().reveal, None, "asked to show");
    }

    #[test]
    fn leaving_the_mode_before_the_first_tick_is_the_users_choice_too() {
        let (host, window) = opening_host(WindowMode::Maximized);
        // Both reported by the window's own frames, with no tick of the app in between.
        show(&host, window, 0.0, WindowState::Maximized);
        show(&host, window, 120.0, WindowState::Normal);
        assert_eq!(host.lock().entering(1_000), None);
    }

    #[test]
    fn a_window_the_wm_maximized_still_goes_fullscreen() {
        let (host, window) = opening_host(WindowMode::Fullscreen);
        host.seed_saved(SavedWindow {
            position: Some([120.0, 80.0]),
            size: [1300.0, 800.0],
            mode: WindowMode::Fullscreen,
            screens: vec![[0, 0, 1512, 982]],
        });
        // A window manager that maximizes a large new window, before the app has looked.
        show(&host, window, 0.0, WindowState::Maximized);
        assert_eq!(
            host.lock().entering(1_000),
            Some((window, WindowMode::Fullscreen))
        );
        tick(&host, 1_250);
        assert_eq!(host.unsaved_frame(1_250, 0), None, "still on its way");
        show(&host, window, 0.0, WindowState::Fullscreen);
        show(&host, window, 0.0, WindowState::Maximized);
        assert_eq!(host.lock().entering(2_000), None, "the user left it");
    }

    #[test]
    fn the_way_into_a_mode_is_not_saved_as_a_choice() {
        let (host, window) = opening_host(WindowMode::Fullscreen);
        host.seed_saved(SavedWindow {
            position: Some([120.0, 80.0]),
            size: [1300.0, 800.0],
            mode: WindowMode::Fullscreen,
            screens: vec![[0, 0, 1512, 982]],
        });
        show(&host, window, 120.0, WindowState::Normal);
        tick(&host, 1_000);
        // Still ordinary for a moment before the OS makes it fullscreen: nothing to write.
        show(&host, window, 120.0, WindowState::Normal);
        tick(&host, 1_250);
        assert_eq!(host.unsaved_frame(9_000, 0), None);
        // The mode never arrived: after a while what the window shows is what the user has.
        show(&host, window, 120.0, WindowState::Normal);
        tick(&host, 7_000);
        assert_eq!(
            host.unsaved_frame(7_000, 0).map(|saved| saved.mode),
            Some(WindowMode::Normal)
        );
    }

    #[test]
    fn a_maximized_window_keeps_its_own_frame_not_another_windows() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        let a = host.focused_window().unwrap();
        host.apply(a, vec![TabBarEvent::MoveToNewWindow(2)]);
        let b = host.window_of(2).unwrap();
        host.note_focused(a);
        show(&host, a, 100.0, WindowState::Normal);
        show(&host, b, 400.0, WindowState::Normal);
        tick(&host, 10_000);
        assert_eq!(
            host.unsaved_frame(10_000, 0).unwrap().position,
            Some([100.0, 100.0])
        );
        // B, last seen ordinary at 400, is maximized and takes the focus before the next tick
        // sees it ordinary again: it must return to its own frame, not A's.
        show(&host, a, 100.0, WindowState::Normal);
        show(&host, b, 0.0, WindowState::Maximized);
        host.note_focused(b);
        tick(&host, 10_250);
        let saved = host.unsaved_frame(10_250, 0).unwrap();
        assert_eq!(saved.mode, WindowMode::Maximized);
        // B was never sampled ordinary while focused, so it has no frame of its own yet: its own
        // (maximized) frame stands in, never A's.
        assert_ne!(saved.position, Some([100.0, 100.0]));
    }

    #[test]
    fn a_change_just_before_quit_is_taken_from_the_windows_not_the_last_tick() {
        let host = TabWindowHost::restore([1], Placement::default());
        let window = host.focused_window().unwrap();
        show(&host, window, 100.0, WindowState::Normal);
        tick(&host, 10_000);
        host.mark_saved(host.unsaved_frame(10_000, 0).unwrap());
        // The window is resized after the tick and Quit comes before the next one.
        host.publish_view(
            window,
            Some(pos2(100.0, 100.0)),
            vec2(1200.0, 750.0),
            WindowState::Normal,
        );
        assert_eq!(
            host.unsaved_frame(10_100, 0),
            None,
            "the tick has not seen it"
        );
        host.note_views(&vec![[0, 0, 1512, 982]], 10_100);
        assert_eq!(
            host.unsaved_frame(10_100, 0).map(|saved| saved.size),
            Some([1200.0, 750.0])
        );
    }

    #[test]
    fn closing_the_hovered_window_mid_drag_reveals_the_floating_window() {
        let host = TabWindowHost::restore([1, 3], Placement::default());
        let home = host.focused_window().unwrap();
        let other = host.new_window(home, 2);
        let floating = {
            let mut state = host.lock();
            let floating = TabWindowHost::detach(&mut state, 3, None).unwrap();
            state.drag = Some(Drag {
                tab: 3,
                source: home,
                floating: Some(floating),
                hover: Some((other, 0)),
                hidden: true,
                cursor: None,
                pointer: None,
                grab: vec2(0.0, 0.0),
            });
            floating
        };
        host.close_tab(2);
        assert!(host.lock().drag.is_some());
        assert!(
            host.lock().reveal == Some(floating),
            "floating window stayed hidden: reveal={:?}",
            host.lock().reveal
        );
        let ctx = egui::Context::default();
        host.drive_drag_with(&ctx, home, false, None);
        assert!(host.lock().drag.is_none());
    }

    #[test]
    fn lane_d2_58_reveal_survives_target_and_source_closing_in_the_same_batch() {
        let host = TabWindowHost::restore([1, 3], Placement::default());
        let source = host.focused_window().unwrap();
        let target = host.new_window(source, 2);
        let floating = {
            let mut state = host.lock();
            let floating = TabWindowHost::detach(&mut state, 3, None).unwrap();
            state.drag = Some(Drag {
                tab: 3,
                source,
                floating: Some(floating),
                hover: Some((target, 0)),
                hidden: true,
                cursor: None,
                pointer: None,
                grab: vec2(0.0, 0.0),
            });
            floating
        };

        // process_commands drains the entire request batch before restore_frames.
        host.close_tab(2);
        host.close_tab(1);
        assert_eq!(host.ordered_tabs(), vec![3]);

        let ctx = egui::Context::default();
        let viewport = TabWindowHost::viewport_id(floating);
        let mut input = egui::RawInput {
            viewport_id: viewport,
            ..Default::default()
        };
        input.viewports.entry(viewport).or_default();
        let mut output = ctx.run_ui(input, |ui| {
            host.restore_frames(ui.ctx(), vec![[0, 0, 1512, 982]], 10_000);
        });
        output.textures_delta.clear();
        assert!(
            output.viewport_output[&viewport]
                .commands
                .contains(&ViewportCommand::Visible(true)),
            "closing the source discarded the last floating window's pending reveal"
        );
    }

    #[test]
    fn closing_floating_window_cancels_active_drag() {
        let host = TabWindowHost::restore([1, 2], Placement::default());
        let source = host.focused_window().unwrap();
        let floating = {
            let mut state = host.lock();
            let floating = TabWindowHost::detach(&mut state, 2, None).unwrap();
            state.drag = Some(Drag {
                tab: 2,
                source,
                floating: Some(floating),
                hover: None,
                hidden: false,
                cursor: None,
                pointer: None,
                grab: vec2(0.0, 0.0),
            });
            floating
        };
        host.close_tab(2);
        assert!(
            host.lock().drag.is_none(),
            "closing the dragged floating window left a live drag targeting {floating:?}"
        );
    }

    #[test]
    fn rehovering_before_restore_frames_clears_pending_reveal() {
        let host = TabWindowHost::restore([1, 3], Placement::default());
        let source = host.focused_window().unwrap();
        let target1 = host.new_window(source, 2);
        let target2 = host.new_window(source, 4);
        let floating = {
            let mut state = host.lock();
            let floating = TabWindowHost::detach(&mut state, 3, None).unwrap();
            state.geometry.insert(
                source,
                Geometry {
                    outer: Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0)),
                    inner: Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 400.0)),
                    strip: Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 32.0)),
                    scroll: 0.0,
                    state: WindowState::Normal,
                },
            );
            state.geometry.insert(
                target2,
                Geometry {
                    outer: Rect::from_min_size(pos2(500.0, 0.0), vec2(400.0, 400.0)),
                    inner: Rect::from_min_size(pos2(500.0, 0.0), vec2(400.0, 400.0)),
                    strip: Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 32.0)),
                    scroll: 0.0,
                    state: WindowState::Normal,
                },
            );
            state.drag = Some(Drag {
                tab: 3,
                source,
                floating: Some(floating),
                hover: Some((target1, 0)),
                hidden: true,
                cursor: None,
                pointer: None,
                grab: vec2(0.0, 0.0),
            });
            floating
        };
        // Closing target1 sets reveal = Some(floating) and hidden = false.
        host.close_tab(2);
        assert_eq!(host.lock().reveal, Some(floating));
        let ctx = egui::Context::default();
        // Cursor immediately hovers target2's strip before restore_frames runs.
        host.drive_drag_with(&ctx, source, true, Some(pos2(600.0, 10.0)));
        assert!(host.lock().drag.as_ref().is_some_and(|d| d.hidden));
        let viewport = TabWindowHost::viewport_id(floating);
        let mut raw = egui::RawInput {
            viewport_id: viewport,
            ..Default::default()
        };
        raw.viewports.entry(viewport).or_default();
        let mut out = ctx.run_ui(raw, |ui| {
            host.restore_frames(ui.ctx(), vec![[0, 0, 1512, 982]], 10_000);
        });
        out.textures_delta.clear();
        assert!(
            !out.viewport_output[&viewport]
                .commands
                .contains(&ViewportCommand::Visible(true)),
            "restore_frames revealed a floating window that is currently drag.hidden"
        );
    }

    #[test]
    fn lane_d_58_the_last_hidden_window_returns_without_another_tab_frame() {
        let host = TabWindowHost::restore([1], Placement::default());
        let source = host.focused_window().unwrap();
        let target = host.new_window(source, 2);
        // A one-tab strip floats as its own window. Its ghost is showing over
        // the second strip, so the source is hidden and gets no more frames.
        host.lock().drag = Some(Drag {
            tab: 1,
            source,
            floating: Some(source),
            hover: Some((target, 0)),
            hidden: true,
            cursor: None,
            pointer: None,
            grab: vec2(0.0, 0.0),
        });
        host.close_tab(2);
        assert_eq!(host.ordered_tabs(), vec![1]);

        // Only the coordinator can run. Capture its command for the source
        // without calling drive_drag_with from a nonexistent visible strip.
        let ctx = egui::Context::default();
        let viewport = TabWindowHost::viewport_id(source);
        let mut input = egui::RawInput {
            viewport_id: viewport,
            ..Default::default()
        };
        input.viewports.entry(viewport).or_default();
        let mut output = ctx.run_ui(input, |ui| {
            host.restore_frames(ui.ctx(), vec![[0, 0, 1512, 982]], 10_000);
        });
        output.textures_delta.clear();
        assert!(
            output.viewport_output[&viewport]
                .commands
                .contains(&ViewportCommand::Visible(true)),
            "the only remaining tab window must be made visible before any drag callback"
        );
    }

    #[test]
    fn closing_a_pending_reveal_window_never_emits_visible_for_it() {
        let host = TabWindowHost::restore([1], Placement::default());
        let floating = host.focused_window().unwrap();
        let target = host.new_window(floating, 2);
        host.lock().drag = Some(Drag {
            tab: 1,
            source: floating,
            floating: Some(floating),
            hover: Some((target, 0)),
            hidden: true,
            cursor: None,
            pointer: None,
            grab: vec2(0.0, 0.0),
        });
        host.close_tab(2);
        assert_eq!(host.lock().reveal, Some(floating));
        host.close_tab(1);
        assert_eq!(host.lock().reveal, None);

        let ctx = egui::Context::default();
        let dead = TabWindowHost::viewport_id(floating);
        let mut input = egui::RawInput::default();
        input.viewports.entry(dead).or_default();
        let mut output = ctx.run_ui(input, |ui| {
            host.restore_frames(ui.ctx(), vec![[0, 0, 1512, 982]], 10_000);
        });
        output.textures_delta.clear();
        assert!(
            output
                .viewport_output
                .get(&dead)
                .is_none_or(|v| !v.commands.contains(&ViewportCommand::Visible(true))),
            "a closed window must never receive Visible(true)"
        );
    }
}
