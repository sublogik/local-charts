//! A slot, tab and detached window all host the same page. Pass one
//! immutable Snapshot, forward the returned intents and reconcile wants()
//! with the shared planner. This code cannot request data or place orders.
mod cells;
mod columns;
mod controls;
mod data;
mod details;
mod interaction;
mod navigation;
mod rows;
mod sleep;
mod words;

pub use data::*;
pub use navigation::{Invalid, List, Mode, Settings};
pub use sleep::Kept;

use crate::i18n::tr;
use crate::model::futures::Root;
use crate::ui::{kit, theme, trade::notice};
use controls::{Choice, Editor};
use details::Spec;
use eframe::egui::{self, Rect, Ui, vec2};
use interaction::Click;
use navigation::Navigation;
use rows::{Inspection, Intent, Row, Rows};
use sleep::Cache;

pub struct Page {
    nav: Navigation,
    rows: Rows,
    wants: Wants,
    cache: Cache,
    kept: Option<Kept>,
    waking: bool,
    editor: Option<Editor>,
    inspect: Option<Inspection>,
}

impl Default for Page {
    fn default() -> Self {
        Self::new(Settings::default()).expect("built-in futures list")
    }
}

#[cfg_attr(
    not(test),
    expect(dead_code, reason = "The 2.0 panel host is assembled separately")
)]
impl Page {
    pub fn new(settings: Settings) -> Result<Self, Invalid> {
        Ok(Self {
            nav: Navigation::new(settings)?,
            rows: Rows::default(),
            wants: Wants::default(),
            cache: Cache::default(),
            kept: None,
            waking: false,
            editor: None,
            inspect: None,
        })
    }

    pub fn settings(&self) -> &Settings {
        &self.nav.settings
    }
    pub fn wants(&self) -> &Wants {
        &self.wants
    }

    /// Incoming symbol link. None means continuous. Applying it doesn't
    /// broadcast back into the link group.
    pub fn follow(&mut self, root: Root, con_id: Option<i32>) {
        self.nav.follow(root, con_id);
        self.waking = false;
        self.inspect = None;
        self.wants.clear(self.wants.generation);
        self.cache = Cache::default();
        self.kept = None;
    }

    /// Warm pages keep their data but release demand immediately.
    pub fn hide(&mut self) {
        self.wants.clear(self.wants.generation);
    }

    /// Once asleep the host owns this bounded value. It may evict it at
    /// any time. Releasing the page's drawing cache requires no egui context.
    pub fn sleep(&mut self) -> Kept {
        let snapshot = self.kept.take();
        let kept = if let Some(editor) = self.editor.take() {
            // The editor covers the entire table. Its bounded draft
            // replaces all cached quotes and account information.
            let mut kept = Cache::default().keep(&self.nav);
            kept.draft = Some(editor.suspend());
            kept
        } else {
            snapshot.unwrap_or_else(|| self.cache.keep(&self.nav))
        };
        self.wants = Wants::default();
        self.cache = Cache::default();
        self.rows = Rows::default();
        self.waking = false;
        self.inspect = None;
        kept
    }

    pub fn wake(&mut self, mut kept: Kept) {
        let matches =
            kept.matches(&self.nav) && self.nav.selection.is_none_or(|v| kept.selection == Some(v));
        if matches {
            self.nav.scroll = kept.scroll;
            self.nav.selection = kept.selection;
        }
        if let Some(editor) = kept.draft.take() {
            self.editor.get_or_insert_with(|| editor.resume(&self.nav));
        } else if matches {
            self.inspect = kept.inspected().map(Inspection::of);
            self.waking = true;
            self.kept = Some(kept);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, s: &Snapshot<'_>) -> Vec<Action> {
        self.wants.clear(s.generation);
        let mut actions = Vec::new();
        let (area, _) = ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
        if !ui.is_rect_visible(area) || !area.is_positive() {
            return actions;
        }
        let mut panel = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("futures")
                .max_rect(area)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        panel.set_clip_rect(panel.clip_rect().intersect(area));
        panel.painter().rect_filled(area, 0.0, theme::background());
        panel.spacing_mut().item_spacing = egui::Vec2::ZERO;
        self.body(&mut panel, s, &mut actions);
        actions
    }

    fn body(&mut self, ui: &mut Ui, input: &Snapshot<'_>, actions: &mut Vec<Action>) {
        let waking = std::mem::take(&mut self.waking);
        if self
            .kept
            .as_ref()
            .is_some_and(|k| k.at_ms > input.now_ms || !k.matches(&self.nav))
        {
            self.kept = None;
        }
        let mut frame = input.clone();
        if waking {
            frame.state = State::Asleep;
            ui.ctx().request_repaint();
        } else if matches!(input.state, State::Ready | State::ReadOnly(_))
            && self.kept.as_ref().is_some_and(|k| k.waiting(input))
        {
            // The connection can be ready before its contract details arrive.
            frame.state = State::Loading;
        }
        let s = &frame;
        let interactive = matches!(s.state, State::Ready | State::ReadOnly(_));
        if interactive {
            self.kept = None;
        } else if self.kept.is_none() && self.cache.has_rows() {
            let kept = self.cache.keep(&self.nav);
            if kept.at_ms <= s.now_ms {
                self.kept = Some(kept);
            }
        }
        if let Some(k) = &mut self.kept {
            k.account_changed(s.account);
        }
        if let Some(editor) = &mut self.editor
            && interactive
        {
            if let Some(changed) = editor.show(ui, &mut self.nav, s.focused) {
                self.editor = None;
                if changed {
                    self.changed(actions);
                }
                ui.ctx().request_repaint();
            }
            return;
        }
        if self.kept.is_none() {
            self.rows.update(&self.nav, s);
        }
        let choice = ui
            .add_enabled_ui(interactive, |ui| controls::toolbar(ui, &self.nav, s))
            .inner;
        if interactive && let Some(choice) = choice {
            self.choice(choice, s, actions);
            self.rows.update(&self.nav, s);
            ui.ctx().request_repaint();
        }
        let time = self.kept.as_ref().map_or(s.confirmed_ms, |k| k.confirmed);
        status(ui, s, time, self.kept.is_some(), actions);
        if s.state == State::Ready
            && self.inspect.is_none()
            && self.nav.settings.mode != Mode::Overview
            && let Some(front) = s
                .chain(&self.nav.settings.root)
                .and_then(|c| c.front(s.now_ms))
            && let Err(reason) = s.permission(front)
        {
            notice::note(ui, words::reason(reason), false);
        }
        if !ui.available_rect_before_wrap().is_positive() {
            return;
        }
        let mode = self.nav.settings.mode;
        let qualified = (mode == Mode::Overview && matches!(self.nav.settings.list, List::Own(_)))
            || self.kept.as_ref().map_or(self.rows.shared_delivery, |k| {
                k.rows
                    .iter()
                    .flat_map(|r| r.near.iter().chain(&r.far))
                    .any(|a| a.shared_delivery)
            });
        self.cache.prepare(ui, mode, qualified, s);
        self.wants.trends = self.inspect.is_none()
            && self
                .cache
                .columns
                .cells
                .iter()
                .any(|col| col.field == columns::Field::Trend);
        if input.state.connected() && self.nav.settings.mode != Mode::Overview {
            self.wants.details(
                &self.nav.settings.root,
                self.nav.settings.expired && self.nav.settings.mode == Mode::Months,
            );
        }
        self.cache.spec = if let Some(kept) = &self.kept {
            kept.spec.clone()
        } else if self.nav.settings.mode != Mode::Overview {
            Spec::read(s, &self.nav.settings.root, &mut self.wants)
        } else {
            None
        };
        if let Some(inspector) = &self.inspect
            && (interactive || self.kept.as_ref().and_then(Kept::inspected).is_some())
        {
            let inspected = if interactive {
                inspector.read(&self.nav, s)
            } else {
                self.kept.as_ref().and_then(Kept::inspected).cloned()
            };
            let spec = self.cache.spec.as_ref().filter(|spec| {
                inspected
                    .as_ref()
                    .and_then(|r| r.near.as_ref())
                    .is_some_and(|a| a.month == spec.front)
            });
            if spec.is_none() {
                self.wants.margin = None;
            }
            if let Some(row) = &inspected {
                want(row, &self.nav, &mut self.wants, input, self.kept.is_none());
            }
            let closed = ui
                .add_enabled_ui(interactive, |ui| {
                    details::inspector(ui, inspected.as_ref(), s, spec, actions)
                })
                .inner;
            // Never mark an obscured table as freshly observed. Only the
            // displayed contract and its own margin may go into Kept.
            if spec.is_none() {
                self.cache.spec = None;
            }
            self.cache.inspection = inspected;
            self.cache.cells.clear();
            self.cache.pin = None;
            if interactive
                && (closed
                    || (s.focused
                        && ui.input_mut(|i| {
                            i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                        })))
            {
                self.inspect = None;
                ui.ctx().request_repaint();
            }
            return;
        }
        if !interactive {
            ui.set_opacity(match s.state {
                State::Asleep | State::Loading if self.kept.is_some() => 0.72,
                State::Asleep => 0.72,
                State::Lost(_) => 0.65,
                _ => 1.0,
            });
        }
        if let Some(spec) = &self.cache.spec {
            match spec.strip(ui, s) {
                Some(true) if interactive => {
                    self.inspect = Some(Inspection::Month(
                        spec.front.root.clone(),
                        spec.front.con_id,
                    ));
                    ui.ctx().request_repaint();
                }
                None => {
                    self.wants.margin = None;
                    self.cache.spec = None;
                }
                _ => {}
            }
        } else if self.nav.settings.mode != Mode::Overview
            && s.chain(&self.nav.settings.root).is_some()
        {
            notice::note(ui, tr!("IBKR has not identified the front month."), false);
        }
        if interactive {
            interaction::keys(ui, &mut self.nav, &self.rows, s, actions);
        }
        if self
            .cache
            .columns
            .header(ui, self.nav.settings.descending, self.nav.settings.mode)
            && interactive
        {
            self.nav.settings.descending = !self.nav.settings.descending;
            self.nav.scroll = 0.0;
            self.nav.reveal = true;
            actions.push(Action::SettingsChanged);
        }
        self.table(ui, s, input, actions);
    }

    fn table(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot<'_>,
        input: &Snapshot<'_>,
        actions: &mut Vec<Action>,
    ) {
        let live = self.kept.is_none();
        let enabled = live && matches!(s.state, State::Ready | State::ReadOnly(_));
        let pin = if let Some(saved) = &self.kept {
            saved.pin.clone()
        } else {
            self.rows.pinned(&self.nav, s)
        };
        let mut clicked = None;
        let cols = &self.cache.columns;
        let height = cols.height;
        let pin = pin.map(|row| (row, columns::band(ui, height)));
        if let Some((row, rect)) = pin.filter(|(_, r)| ui.is_rect_visible(*r)) {
            want(&row, &self.nav, &mut self.wants, input, live);
            let cell = self.cache.pin.get_or_insert_default();
            cell.update(ui, row, cols, s);
            if let Some(event) = interaction::click(ui, rect, cell, self.nav.selection, s, enabled)
            {
                clicked = cell.row.clone().map(|row| (event, row));
            }
        } else {
            self.cache.pin = None;
        }
        let len = self
            .kept
            .as_ref()
            .map_or_else(|| self.rows.len(&self.nav), |k| k.rows.len());
        if len == 0 {
            self.cache.cells.clear();
            let area = ui.available_rect_before_wrap();
            if s.state == State::Loading || s.state == State::Asleep {
                kit::loading::message(ui, area, tr!("Loading…"));
            } else if !matches!(s.state, State::Lost(_)) {
                let text = if self.nav.settings.mode == Mode::Spreads {
                    tr!("No later months to compare.")
                } else {
                    tr!("No contracts to show.")
                };
                ui.painter().text(
                    area.center(),
                    egui::Align2::CENTER_CENTER,
                    text,
                    egui::FontId::proportional(12.0),
                    theme::text_secondary(),
                );
            }
            return;
        }
        // Kept contains no preceding rows. With a parent scroll area
        // its first row belongs at the visible top, not above the clip.
        if !live {
            let hidden = ui.clip_rect().top() - ui.available_rect_before_wrap().top();
            if hidden > 0.0 {
                ui.add_space(hidden);
            }
        }
        let view_height = ui.available_height();
        if self.nav.reveal
            && live
            && let Some(n) = self.rows.locate(&self.nav, s)
        {
            let top = n as f32 * height;
            self.nav.scroll = self.nav.scroll.min(top).max(top + height - view_height);
            self.nav.reveal = false;
        }
        let offset = if live {
            self.nav
                .scroll
                .clamp(0.0, (len as f32 * height - view_height).max(0.0))
        } else {
            self.kept.as_ref().map_or(0.0, |k| k.offset * height)
        };
        let result = egui::ScrollArea::vertical()
            .id_salt("deliveries")
            .min_scrolled_height(0.0)
            .vertical_scroll_offset(offset)
            .auto_shrink([false, false])
            .content_margin(0)
            .show_viewport(ui, |ui, viewport| {
                ui.set_min_height(len as f32 * height);
                let first = (viewport.top() / height).floor() as usize;
                if live {
                    self.cache.offset = (viewport.top() / height).fract();
                }
                let end = ((viewport.bottom() / height).ceil() as usize).min(len);
                let mut visible = 0;
                for n in first..end {
                    let row = if let Some(saved) = &self.kept {
                        saved.rows.get(n).cloned()
                    } else {
                        self.rows.get(n, &self.nav, s)
                    };
                    let Some(row) = row else { continue };
                    let rect = Rect::from_min_size(
                        ui.max_rect().min + vec2(0.0, n as f32 * height),
                        vec2(cols.width, height),
                    );
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    if live && visible == 0 {
                        self.cache.first = n;
                    }
                    want(&row, &self.nav, &mut self.wants, input, live);
                    if visible == self.cache.cells.len() {
                        self.cache.cells.push(cells::Cells::default());
                    }
                    let cell = &mut self.cache.cells[visible];
                    visible += 1;
                    cell.update(ui, row, cols, s);
                    if let Some(event) =
                        interaction::click(ui, rect, cell, self.nav.selection, s, enabled)
                    {
                        clicked = cell.row.clone().map(|row| (event, row));
                    }
                }
                self.cache.cells.truncate(visible);
            });
        if live {
            self.nav.scroll = result.state.clamped_offset().y;
        }
        if let Some((event, row)) = clicked {
            match event {
                Click::Expand => self.choice(Choice::Root(row.root), s, actions),
                Click::Inspect => {
                    self.nav.selection = row.key();
                    self.inspect = Some(Inspection::of(&row));
                }
                Click::Row(Intent::Select) => interaction::select(&row, &mut self.nav, s, actions),
                Click::Row(intent) => {
                    if let Some(action) = row.action(intent, s) {
                        actions.push(action);
                    }
                }
            }
            ui.ctx().request_repaint();
        }
    }

    fn choice(&mut self, choice: Choice, s: &Snapshot<'_>, actions: &mut Vec<Action>) {
        match choice {
            Choice::Group(list) => self.nav.choose(list),
            Choice::Root(r) => self.nav.expand(r),
            Choice::Mode(m) => self.nav.mode(m),
            Choice::Expired => {
                self.nav.settings.expired = !self.nav.settings.expired;
                if self.nav.settings.mode == Mode::Spreads {
                    self.nav.mode(Mode::Months);
                }
                self.nav.reveal = true;
            }
            Choice::Search => {
                self.editor = Some(Editor::search());
                return;
            }
            Choice::New => {
                self.editor = Some(Editor::group(None, &self.nav.settings.root));
                return;
            }
            Choice::Edit(i) => {
                self.editor = Some(Editor::group(
                    Some((i, &self.nav.settings.groups[i])),
                    &self.nav.settings.root,
                ));
                return;
            }
            Choice::Inspect => {
                if self.inspect.take().is_none() {
                    self.inspect = Some(self.rows.inspect(&self.nav, s));
                }
                return;
            }
        }
        self.changed(actions);
    }

    fn changed(&mut self, actions: &mut Vec<Action>) {
        self.wants.clear(self.wants.generation);
        self.cache = Cache::default();
        self.kept = None;
        self.inspect = None;
        actions.push(Action::SettingsChanged);
    }
}

fn want(row: &Row, nav: &Navigation, wants: &mut Wants, s: &Snapshot<'_>, live: bool) {
    if !s.state.connected() {
        return;
    }
    if live {
        row.want(wants, nav, s);
    } else if let Some(mut fresh) = Inspection::of(row).read(nav, s) {
        // Only let a new book request a quote for a retained delivery if
        // its own contract details still identify that exact delivery.
        fresh.priority = row.priority;
        fresh.want(wants, nav, s);
    } else {
        wants.details(
            &row.root,
            nav.settings.expired && nav.settings.mode == Mode::Months,
        );
    }
}

fn status(
    ui: &mut Ui,
    s: &Snapshot<'_>,
    time: Option<i64>,
    retained: bool,
    actions: &mut Vec<Action>,
) {
    let confirmed = || {
        time.filter(|&t| t > 0 && t <= s.now_ms)
            .map(|ms| words::observation_time(ms, s.now_ms, &s.zone))
            .unwrap_or_else(|| words::DASH.into())
    };
    match s.state {
        State::Asleep | State::Loading if retained || s.state == State::Asleep => {
            ui.horizontal(|ui| {
                kit::status_badge(
                    ui,
                    &tr!("Snapshot · {time}", time = confirmed()),
                    kit::Tone::Neutral,
                );
                ui.add_space(5.0);
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
                kit::loading::LoadingIndicator::new()
                    .size(12.0)
                    .paint_at(ui, r);
            });
        }
        State::Lost(recovery) => {
            let (text, action) = words::lost(recovery, &confirmed());
            ui.push_id(("recovery", recovery, s.generation), |ui| {
                ui.horizontal(|ui| {
                    let w = kit::push_button_width(ui, None, action);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - w - 6.0).max(80.0));
                        notice::note(ui, &text, true);
                    });
                    if kit::push_button(ui, None, action, true).clicked() {
                        actions.push(Action::Recover(recovery));
                    }
                })
            });
        }
        State::ReadOnly(reason) => notice::note(ui, words::reason(reason), false),
        _ => {}
    }
}

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod gallery;
#[cfg(test)]
mod interaction_tests;
#[cfg(test)]
mod navigation_tests;
#[cfg(test)]
mod retention_tests;
#[cfg(test)]
mod tests;
