//! News draws one immutable worker snapshot. The host supplies a stable id
//! and handles the returned actions. No article content is a widget or URL.
mod controls;
mod list;
mod reaction;
mod reader;
mod tab;

pub(crate) use list::timestamp;
pub use tab::{NewsTab, Wish};

use crate::i18n::{self, tr};
use crate::model::news::*;
use crate::ui::{
    icons::{self, Icon},
    kit, theme,
};
use eframe::egui::{self, Key, Rect, Ui, vec2};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;

// A sleeping slot must not retain a portfolio or watchlist. Hash once on
// sleep and compare on wake, not on every frame of a changing portfolio.
fn selection(snap: &Snapshot) -> u64 {
    let mut hasher = DefaultHasher::new();
    snap.settings.hash(&mut hasher);
    snap.wants().symbols.hash(&mut hasher);
    hasher.finish()
}

pub struct View {
    id: u64,
    search_open: bool,
    input: String,
    last_query: String,
    reveal: Option<usize>,
    selected: Option<StoryId>,
    visible: Range<usize>,
    scroll: f32,
    restore: Option<f32>,
    preview: Option<(u64, Snapshot)>,
    lines: list::Lines,
    article: reader::Text,
}

/// No article, provider directory, positions, watchlist, mesh or text layout
/// survives sleep. Even a maximally sized headline is bounded at ingestion.
pub struct Kept {
    audience: Audience,
    filter: u64,
    seek: Seek,
    reader: Option<StoryId>,
    rows: Vec<Headline>,
    selected: Option<StoryId>,
    search_open: bool,
    scroll: f32,
    top: Option<(StoryId, f32)>,
    as_of: Option<i64>,
}

/// Where in which list a page was when it went to sleep.
pub struct Place {
    audience: Audience,
    filter: u64,
    seek: Seek,
    reader: Option<StoryId>,
}

impl Place {
    fn matches(&self, snapshot: &Snapshot) -> bool {
        self.audience == snapshot.audience && self.filter == selection(snapshot)
    }

    pub fn resume(&self, snapshot: &Snapshot) -> Option<Action> {
        (self.seek != Seek::Latest && self.matches(snapshot)).then_some(Action::Page(self.seek))
    }

    pub(crate) fn reader(&self, snapshot: &Snapshot) -> Option<&StoryId> {
        let key = self.reader.as_ref()?;
        (self.matches(snapshot) && snapshot.wants().archive_sources().any(|s| s == &key.source))
            .then_some(key)
    }
}

impl Kept {
    /// After Desk::show and before its first advance, restore this cursor
    /// through Action::Page only if it still belongs to this reader.
    #[cfg(test)]
    pub fn resume(&self, snapshot: &Snapshot) -> Option<Action> {
        self.place().resume(snapshot)
    }

    /// The same, for a worker: the rest stays with the page.
    pub fn place(&self) -> Place {
        Place {
            audience: self.audience.clone(),
            filter: self.filter,
            seek: self.seek,
            reader: self.reader.clone(),
        }
    }

    pub fn retained_bytes(&self) -> usize {
        let mut size =
            std::mem::size_of::<Self>() + self.rows.capacity() * std::mem::size_of::<Headline>();
        for row in &self.rows {
            size += row.title.len() + row.key.id.len() + row.key.source.label().len() + 96;
            size += row.topics.len() * (std::mem::size_of::<Topic>() + 64);
        }
        let key_bytes = |k: &StoryId| k.id.len() + k.source.label().len() + 48;
        size + self.selected.as_ref().map_or(0, key_bytes)
            + self.reader.as_ref().map_or(0, key_bytes)
            + self.top.as_ref().map_or(0, |(key, _)| key_bytes(key))
    }
}

impl View {
    pub fn new(id: u64) -> Self {
        Self {
            id,
            search_open: false,
            input: String::new(),
            last_query: String::new(),
            reveal: None,
            selected: None,
            visible: 0..0,
            scroll: 0.,
            restore: None,
            preview: None,
            lines: list::Lines::default(),
            article: reader::Text::default(),
        }
    }

    pub fn wants(snapshot: &Snapshot) -> Wants<'_> {
        snapshot.wants()
    }

    pub fn sleep(self, snapshot: &Snapshot) -> Kept {
        let filter = selection(snapshot);
        let display = self
            .preview
            .as_ref()
            .filter(|(query, kept)| *query == filter && kept.audience == snapshot.audience)
            .map_or(snapshot, |(_, kept)| kept);
        let mut rows = Vec::new();
        for index in self.visible.take(48) {
            let Some(row) = display.page.rows.get(index) else {
                break;
            };
            let mut row = row.clone();
            row.link = None;
            if row.topics.len() > 2 {
                row.topics = row.topics[..2].into();
            }
            rows.push(row);
        }
        Kept {
            audience: snapshot.audience.clone(),
            filter,
            seek: display.page.seek,
            reader: snapshot
                .reader
                .as_ref()
                .filter(|r| matches!(r.body, Body::Ready(_)))
                .map(|r| r.row.key.clone()),
            rows,
            selected: self.selected,
            search_open: self.search_open,
            scroll: self.scroll,
            top: self.lines.top,
            as_of: display.as_of.or(Some(display.now)),
        }
    }

    pub fn wake(id: u64, kept: Kept) -> Self {
        Self {
            selected: kept.selected,
            search_open: kept.search_open,
            scroll: kept.scroll,
            lines: list::Lines::with_top(kept.top),
            restore: Some(kept.scroll),
            preview: Some((
                kept.filter,
                Snapshot {
                    audience: kept.audience,
                    state: State::Asleep,
                    as_of: kept.as_of,
                    page: Page {
                        seek: kept.seek,
                        rows: kept.rows.into(),
                        ..Page::default()
                    },
                    ..Snapshot::default()
                },
            )),
            ..Self::new(id)
        }
    }

    pub fn show(&mut self, ui: &mut Ui, snapshot: &Snapshot) -> Vec<Action> {
        self.show_with_prices(ui, snapshot, None)
    }

    fn show_with_prices(
        &mut self,
        ui: &mut Ui,
        snapshot: &Snapshot,
        prices: Option<&Prices>,
    ) -> Vec<Action> {
        let mut actions = Vec::new();
        let window = ui.ctx().viewport_id();
        ui.push_id(("news", window, self.id), |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            ui.set_clip_rect(ui.clip_rect().intersect(ui.available_rect_before_wrap()));
            if let Some((filter, mut kept)) = self.preview.take() {
                if kept.audience != snapshot.audience || filter != selection(snapshot) {
                    *self = Self::new(self.id);
                    self.restore = Some(0.);
                    self.draw(ui, snapshot, prices, &mut actions);
                    return;
                }
                kept.now = snapshot.now;
                kept.context.clone_from(&snapshot.context);
                kept.settings = snapshot.settings.clone();
                self.draw(ui, &kept, None, &mut actions);
                if snapshot.page.rows.is_empty()
                    && (matches!(snapshot.state, State::Loading | State::Asleep)
                        || snapshot.refreshing && snapshot.as_of.is_none())
                {
                    self.preview = Some((filter, kept));
                } else {
                    ui.ctx().request_repaint();
                }
            } else {
                self.draw(ui, snapshot, prices, &mut actions);
            }
        });
        actions
    }

    /// Until the worker confirms this audience and selection, even disabled
    /// rows might belong to a different login. Keep the preview for show().
    fn wait(&self, ui: &mut Ui) {
        let area = ui.available_rect_before_wrap();
        kit::loading::message(ui, area, tr!("Loading…"));
    }

    fn draw(
        &mut self,
        ui: &mut Ui,
        snap: &Snapshot,
        prices: Option<&Prices>,
        actions: &mut Vec<Action>,
    ) {
        let asleep = snap.state == State::Asleep;
        if asleep {
            ui.disable();
        }
        let query = &snap.settings.search;
        if self.last_query != *query {
            self.last_query.clone_from(query);
            if !ui.memory(|m| m.has_focus(ui.scope_id().with("search"))) {
                self.input.clone_from(query);
                self.search_open |= !query.is_empty();
            }
        }
        if !asleep && self.lines.selection_changed(snap) {
            self.selected = None;
            self.reveal = None;
            self.restore = Some(0.);
        }
        let large = ui.available_width() >= 760.;
        let list_visible = large || snap.reader.is_none();
        if !asleep && !kit::focus::any_menu_open(ui.ctx()) {
            self.keys(ui, snap, list_visible, actions);
        }
        if list_visible {
            self.controls(ui, snap, actions);
        }
        controls::status(ui, snap, actions);
        let rect = ui.available_rect_before_wrap();
        if !rect.is_positive() {
            return;
        }
        ui.advance_cursor_after_rect(rect);
        let mut left = rect;
        if let Some(reader) = &snap.reader {
            let mut right = rect;
            if large {
                right.min.x += rect.width() * 0.45;
                left.max.x = right.min.x;
                ui.painter().vline(
                    left.right(),
                    left.y_range(),
                    egui::Stroke::new(1., theme::border()),
                );
            }
            self.article.show(
                &mut pane(ui, right, "reader"),
                reader,
                snap,
                prices,
                actions,
            );
        } else {
            self.article = reader::Text::default();
        }
        if list_visible {
            let mut ui = pane(ui, left, "headlines");
            self.list(&mut ui, snap, prices, actions);
        }
    }

    fn keys(
        &mut self,
        ui: &mut Ui,
        snap: &Snapshot,
        list_visible: bool,
        actions: &mut Vec<Action>,
    ) {
        let id = ui.scope_id().with("keys");
        let search = ui.scope_id().with("search");
        let bounds = ui.available_rect_before_wrap();
        let focus = ui.interact(bounds, id, egui::Sense::focusable_noninteractive());
        let hovered = ui.rect_contains_pointer(bounds);
        if hovered && ui.input(|i| i.pointer.primary_pressed()) {
            focus.request_focus();
        }
        if focus.has_focus() {
            ui.memory_mut(|memory| {
                memory.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        vertical_arrows: true,
                        escape: true,
                        ..Default::default()
                    },
                )
            });
        }
        let typing = ui.memory(|m| m.has_focus(search));
        if !typing && !ui.memory(|m| m.has_focus(id)) && !(hovered && kit::focus::keys_reach(ui)) {
            return;
        }
        let consume = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        if consume(Key::Escape) {
            if snap.reader.is_some() {
                actions.push(Action::Back);
            } else if self.search_open {
                self.search_open = false;
                self.input.clear();
                actions.push(Action::Search(String::new()));
                ui.memory_mut(|m| m.surrender_focus(search));
            }
        }
        if typing || ui.ctx().text_edit_focused() || !list_visible {
            return;
        }
        let rows = &snap.page.rows;
        if rows.is_empty() {
            return;
        }
        let down = consume(Key::ArrowDown);
        let up = consume(Key::ArrowUp);
        if down || up {
            let index = self
                .selected
                .as_ref()
                .and_then(|key| rows.iter().position(|row| &row.key == key))
                .map_or(0, |i| {
                    if down {
                        (i + 1).min(rows.len() - 1)
                    } else {
                        i.saturating_sub(1)
                    }
                });
            self.selected = Some(rows[index].key.clone());
            self.reveal = Some(index);
        } else if consume(Key::Enter)
            && let Some(key) = &self.selected
            && rows.iter().any(|r| &r.key == key)
        {
            actions.push(Action::Open(key.clone()));
        }
    }
}

// A popup is a separate egui area. Disabling the sleeping panel alone
// does not disable a menu that was open at the end of its last live frame.
fn menu_active(trigger: &egui::Response) -> bool {
    if trigger.enabled() {
        return true;
    }
    egui::Popup::close_id(&trigger.ctx, egui::Popup::default_response_id(trigger));
    false
}

fn pane(ui: &mut Ui, rect: Rect, name: &'static str) -> Ui {
    let mut pane = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(name)
            .max_rect(rect)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    pane.set_clip_rect(rect.intersect(ui.clip_rect()));
    pane
}

fn icon(ui: &mut Ui, mark: Icon, title: &str, active: bool) -> egui::Response {
    icons::button(
        ui,
        mark,
        24.,
        if active {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
        title,
    )
}

fn link(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Label::new(
            kit::text(
                text,
                kit::size::CALLOUT,
                kit::REGULAR,
                theme::text_secondary(),
            )
            .underline(),
        )
        .sense(egui::Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests;
