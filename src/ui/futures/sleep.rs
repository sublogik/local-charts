use super::cells::Cells;
use super::columns::Columns;
use super::controls::Editor;
use super::data::{Account, Snapshot, State};
use super::details::Spec;
use super::navigation::{List, Mode, Navigation, Selection};
use super::rows::{Leg, Row};
use crate::i18n;
use crate::model::futures::{Contract, Root};
use crate::ui::theme;
use eframe::egui::{Color32, Ui};
use std::mem::size_of_val;

#[derive(PartialEq)]
struct Style {
    language: u64,
    colors: [Color32; 5],
    density: f32,
    width: f32,
    private: bool,
    state: State,
    mode: Mode,
    qualified: bool,
}

#[derive(Default)]
pub(super) struct Cache {
    pub cells: Vec<Cells>,
    pub pin: Option<Cells>,
    pub inspection: Option<Row>,
    pub first: usize,
    pub offset: f32,
    at_ms: i64,
    pub spec: Option<Spec>,
    pub columns: Columns,
    pub confirmed: Option<i64>,
    pub account: Option<Account>,
    style: Option<Style>,
}

impl Cache {
    pub fn prepare(&mut self, ui: &Ui, mode: Mode, qualified: bool, s: &Snapshot<'_>) {
        let width = (ui.available_width() - 4.0).max(1.0);
        let style = Style {
            language: i18n::revision(),
            colors: [
                theme::text_primary(),
                theme::text_secondary(),
                theme::text_tertiary(),
                theme::up(),
                theme::down(),
            ],
            density: ui.ctx().pixels_per_point(),
            width,
            private: s.private,
            state: s.state,
            mode,
            qualified,
        };
        if self.account != s.account || self.at_ms > s.now_ms {
            self.cells.clear();
            self.pin = None;
            self.spec = None;
        }
        self.at_ms = s.now_ms;
        self.inspection = None;
        if self.style.as_ref() != Some(&style) {
            self.cells.clear();
            self.pin = None;
            self.columns = Columns::new(ui, width, mode, qualified);
            self.style = Some(style);
        }
        self.confirmed = s.confirmed_ms.filter(|&t| t > 0 && t <= s.now_ms);
        self.account = s.account;
    }

    pub fn has_rows(&self) -> bool {
        self.inspection.is_some() || !self.cells.is_empty() || self.pin.is_some()
    }

    pub fn keep(&self, nav: &Navigation) -> Kept {
        let mut kept = Kept {
            draft: None,
            root: nav.settings.root.clone(),
            list: nav.settings.list,
            first: self.first,
            offset: self.offset,
            at_ms: self.at_ms,
            inspection: false,
            mode: nav.settings.mode,
            descending: nav.settings.descending,
            expired: nav.settings.expired,
            scroll: nav.scroll,
            selection: nav.selection,
            confirmed: self.confirmed,
            account: self.account,
            pin: None,
            spec: None,
            rows: Vec::new(),
        };
        let mut room = Kept::LIMIT.saturating_sub(kept.bytes());
        if let Some(spec) = &self.spec {
            let bytes = month_heap(&spec.front) + 64;
            if bytes <= room {
                room -= bytes;
                kept.spec = Some(spec.clone());
            }
        }
        if let Some(row) = &self.inspection {
            if row_heap(row) + size_of::<Row>() <= room {
                kept.rows = vec![row.clone()];
                kept.inspection = true;
            }
            return kept;
        }
        if let Some(row) = self.pin.as_ref().and_then(|cell| cell.row.as_ref()) {
            let bytes = row_heap(row);
            if bytes <= room {
                room -= bytes;
                kept.pin = Some(row.clone());
            }
        }
        let count = self
            .cells
            .iter()
            .filter_map(|c| c.row.as_ref())
            .take_while(|row| {
                let cost = row_heap(row) + size_of::<Row>();
                if cost > room {
                    return false;
                }
                room -= cost;
                true
            })
            .count();
        kept.rows = Vec::with_capacity(count);
        kept.rows.extend(
            self.cells
                .iter()
                .filter_map(|c| c.row.as_ref())
                .take(count)
                .cloned(),
        );
        kept
    }
}

/// Plain visible values only. No app book, complete chain, galleys, meshes,
/// subscription handles or preformatted account data survive sleep.
pub struct Kept {
    pub(super) draft: Option<Editor>,
    pub(super) root: Root,
    list: List,
    first: usize,
    pub(super) offset: f32,
    pub(super) at_ms: i64,
    inspection: bool,
    pub(super) mode: Mode,
    pub(super) expired: bool,
    pub(super) descending: bool,
    pub(super) scroll: f32,
    pub(super) selection: Option<Selection>,
    pub(super) confirmed: Option<i64>,
    pub(super) account: Option<Account>,
    pub(super) pin: Option<Row>,
    pub(super) rows: Vec<Row>,
    pub(super) spec: Option<Spec>,
}

impl Kept {
    pub const LIMIT: usize = 256 * 1024;

    /// Deliberately counts a shared contract once per reference, including
    /// the front month repeated in the strip, pinned row and spreads.
    pub fn bytes(&self) -> usize {
        size_of_val(self)
            + self.draft.as_ref().map_or(0, Editor::heap)
            + root_heap(&self.root)
            + self.rows.capacity() * size_of::<Row>()
            + self
                .rows
                .iter()
                .chain(self.pin.iter())
                .map(row_heap)
                .sum::<usize>()
            + self.spec.as_ref().map_or(0, |v| month_heap(&v.front) + 64)
    }

    pub(super) fn inspected(&self) -> Option<&Row> {
        self.rows.first().filter(|_| self.inspection)
    }

    pub(super) fn matches(&self, nav: &Navigation) -> bool {
        self.root == nav.settings.root
            && self.list == nav.settings.list
            && self.mode == nav.settings.mode
            && self.descending == nav.settings.descending
            && self.expired == nav.settings.expired
            && (self.mode != Mode::Overview
                || self.rows.iter().enumerate().all(|(i, row)| {
                    if self.inspection {
                        nav.roots.contains(&row.root)
                    } else {
                        nav.roots.get((self.first + i) / 2) == Some(&row.root)
                    }
                }))
    }

    pub(super) fn waiting(&self, s: &Snapshot<'_>) -> bool {
        self.rows
            .iter()
            .chain(self.pin.iter())
            .any(|r| r.near.is_some())
            && self
                .rows
                .iter()
                .chain(self.pin.iter())
                .all(|r| s.chain(&r.root).is_none())
    }

    pub(super) fn account_changed(&mut self, account: Option<Account>) {
        if self.account == account {
            return;
        }
        self.account = account;
        for row in self.rows.iter_mut().chain(self.pin.iter_mut()) {
            for leg in row.near.iter_mut().chain(row.far.iter_mut()) {
                leg.position = None;
                leg.access = Err(super::Reason::ConfirmAccount);
            }
        }
        if let Some(spec) = &mut self.spec {
            spec.margin = None;
            spec.pending = false;
        }
    }
}

// Include Arc headers and allocator padding for each retained slice.
// Time zones are handles into jiff's shared zone database.
pub(super) fn root_heap(r: &Root) -> usize {
    r.symbol().len() + r.exchange().len() + r.currency().len() + 96
}
fn month_heap(m: &Contract) -> usize {
    size_of::<Contract>()
        + root_heap(&m.root)
        + m.local_symbol.len()
        + m.listing.as_deref().map_or(0, str::len)
        + size_of_val(m.hours.sessions())
        + 160
}
fn leg_heap(a: &Leg) -> usize {
    month_heap(&a.month)
        + a.history
            .as_ref()
            .map_or(0, |h| size_of_val(h.as_ref()) + size_of_val(h.days()) + 64)
        + a.quote.as_ref().map_or(0, |q| {
            size_of_val(q.as_ref()) + size_of_val(q.value.trend.points()) + 64
        })
}
fn row_heap(row: &Row) -> usize {
    root_heap(&row.root)
        + row
            .near
            .iter()
            .chain(row.far.iter())
            .map(leg_heap)
            .sum::<usize>()
}
