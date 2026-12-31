//! The stock screener as it is drawn, docked beside or over the charts or in a tab of its own.
//! The host submits or stops work and moves it; the view only edits the parameters and reports
//! what was asked for. It keeps no state of the place, so moving it changes nothing on screen.
mod controls;
mod heatmap;
pub(crate) mod ma;
mod query;
pub mod screens;
mod table;
#[cfg(test)]
mod tests;
use crate::i18n::tr;
use crate::model::screener::place::{Destination, Fit, Place, Target};
use crate::model::screener::{Preferences, SOURCES};
use crate::ui::{kit, theme};
pub use controls::place::Spot;
use eframe::egui::{self, Ui, vec2};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::session;
use local_charts_market_core::screener::{Preset, Row};
use std::collections::BTreeSet;

/// A symbol with no reliable verdict is absent from both sets. A provider
/// shortlist can rotate, and required history may be missing on either pass.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ScanMembership {
    pub matched: BTreeSet<String>,
    pub rejected: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ScanDiff {
    pub entered: Vec<String>,
    pub exited: Vec<String>,
    pub no_previous: Vec<String>,
    pub no_current: Vec<String>,
}

impl ScanDiff {
    pub fn compute(previous: &ScanMembership, current: &ScanMembership) -> Self {
        let (entered, no_previous) = current
            .matched
            .difference(&previous.matched)
            .cloned()
            .partition(|ticker| previous.rejected.contains(ticker));
        let (exited, no_current) = previous
            .matched
            .difference(&current.matched)
            .cloned()
            .partition(|ticker| current.rejected.contains(ticker));
        Self {
            entered,
            exited,
            no_previous,
            no_current,
        }
    }
}

#[derive(Default)]
pub struct View {
    snapshot: Option<controls::snapshot::Browser>,
    selection: table::Selection,
    flashes: table::Flashes,
    screens: screens::Library,
    query: String,
    sort: table::Sort,
    /// A heading was clicked in the last frame.
    resorted: bool,
    ranked: table::Ranked,
    section: table::Section,
    filters_hidden: bool,
    /// The same choice for the other of the two layouts, wide and compact, so that a visit to a
    /// narrow dock leaves a wide tab as it was. Compact starts with the filters hidden.
    other_hidden: Option<bool>,
    compact: bool,
    place: Place,
    desk: controls::Desk,
    daily: bool,
    copied: Option<std::time::Instant>,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Action {
    Snapshot,
    Daily,
    Unload,
    Run,
    Stop,
    Close,
    /// Open this row's chart, and go to it.
    Chart(String),
    /// The arrows went to this row beside its chart: show it there, and stay here.
    Browse(String),
    NewTab(String),
    AddChart(String),
    Move(Destination),
    Fit(Fit),
    Connect(Target),
    /// Esc with nothing left to put away: a docked screener gives the keys back to the charts.
    Release,
    Save,
    Flag(Vec<String>),
    SecSettings,
    ExportTemplate,
    ImportTemplate,
}

#[derive(Default)]
pub struct Input<'a> {
    pub flags: Option<&'a crate::model::watchlist::layout::Flags>,
    pub watchlists: &'a [crate::model::watchlist::Watchlist],
    pub preferred_watchlist: Option<crate::model::watchlist::EntryId>,
    pub watchlist: Option<&'a crate::model::screener::WatchlistPreview>,
    pub daily: bool,
    pub busy: bool,
    pub rows: &'a [Row],
    pub checked: usize,
    pub total: usize,
    pub unavailable: usize,
    pub unresolved: &'a [String],
    pub missing_extended: usize,
    pub pending_averages: usize,
    pub problem: Option<&'a str>,
    pub missing_sec_contact: bool,
    pub notice: Option<&'a str>,
    pub scan_diff: Option<&'a ScanDiff>,
    pub stamp: i64,
    pub spot: Spot<'a>,
    /// The keys belong to something else, such as the charts beside it.
    pub quiet: bool,
    /// Esc was pressed for the screener, and nothing over it or in it has used it.
    pub escape: bool,
    /// The chart is beside the results, so the arrows open each row they reach.
    pub follow: bool,
}

fn preset_name(p: Preset) -> &'static str {
    match p {
        Preset::SixMonths => "KK_6M",
        Preset::ThreeMonths => "KK_3M",
        Preset::OneMonth => "KK_1M",
        Preset::Leaders => tr!("52W leaders"),
        Preset::Volume => tr!("High relative volume"),
        Preset::Breakout => tr!("20D breakout"),
        Preset::Pullback => tr!("20D pullback"),
        Preset::Tight => tr!("Tight range"),
        Preset::Gap => tr!("Gap up"),
        Preset::Oversold => tr!("Oversold"),
        Preset::Liquid => tr!("Most liquid"),
    }
}

impl View {
    pub fn snapshot(&mut self, table: crate::model::screener::snapshot::Table) {
        self.desk = controls::Desk::default();
        self.snapshot = Some(controls::snapshot::Browser::new(table));
    }
    pub fn unload(&mut self) {
        self.snapshot = None;
        self.desk = controls::Desk::default();
        if self.sort.prepare_unload() {
            self.screens.request_resync();
        }
    }
    pub fn completed_scan(&mut self, ctx: &egui::Context, key: u64, rows: &[Row]) {
        self.flashes.complete(key, rows, ctx.input(|i| i.time));
    }
    pub fn clear_filter(&mut self) {
        self.flashes.cancel();
        self.selection = Default::default();
        self.ranked = table::Ranked::default();
        self.query.clear();
        self.copied = None;
    }
    /// The rows it last had in view, from the top, as it lets go of what it worked out from all of
    /// them.
    pub fn give_up_rows(&mut self) -> Vec<String> {
        self.ranked = table::Ranked::default();
        self.flashes = table::Flashes::default();
        std::mem::take(&mut self.selection.seen)
    }

    fn shown_section(&self) -> table::Section {
        if self.daily && self.section == table::Section::Hours {
            table::Section::Overview
        } else {
            self.section
        }
    }

    fn shown_sort(&self, prefs: &Preferences) -> table::Sort {
        let mut sort = self.sort;
        sort.prepare(self.shown_section(), prefs, prefs.extended && !self.daily);
        sort
    }
    pub fn open_imported_screen(
        &mut self,
        prefs: &mut Preferences,
        name: &str,
        screen: &crate::model::screener::Screen,
    ) {
        let before = prefs.clone();
        let section = self.section;
        let previous = self.screens.current.clone();
        let before_sort = self.sort;
        self.screens
            .open(name, screen, prefs, &mut self.desk, &mut self.section);
        self.screens.take_resync();
        self.sort = table::Sort::default();
        self.sort.prepare(self.section, prefs, prefs.extended);
        self.screens
            .remember(&before, prefs, section, self.section, previous, before_sort);
    }

    pub fn current_screen_name(&self) -> Option<&str> {
        self.screens.current.as_deref()
    }
    pub fn current_section(&self) -> crate::model::screener::Section {
        self.section
    }

    /// It covers all the charts of its tab for now.
    pub fn expanded(&self) -> bool {
        self.place == Place::Docked && self.snapshot.is_none() && self.screens.maximized()
    }

    /// Gives the charts back the room it covers for now.
    pub fn leave_expanded(&mut self) {
        self.screens.leave_maximized(&mut self.filters_hidden);
    }

    /// Asks for a name to save the screen under. A file on show has no screen to save.
    pub fn name_screen(&mut self) {
        if self.snapshot.is_none() {
            self.screens.name_screen(false);
        }
    }

    /// Whether a dialog of its own is up.
    pub fn prompting(&self) -> bool {
        self.screens.editing()
    }

    /// Draws it over all the room `ui` has left. The screener is in one place at a time, so its
    /// widgets have the same ids wherever that is, and its scroll positions go along.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        prefs: &mut Preferences,
        data: Input<'_>,
    ) -> Option<Action> {
        let scope = if data.spot.in_panel {
            ui.scope_id().with("stock-screener-panel")
        } else {
            egui::Id::unique("stock-screener-body")
        };
        let ui = &mut ui.new_child(
            egui::UiBuilder::new()
                .max_rect(ui.available_rect_before_wrap())
                .scope_id(scope),
        );
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        if self.place != data.spot.place {
            self.place = data.spot.place;
            self.screens.leave_maximized(&mut self.filters_hidden);
        }
        self.screens.docked = self.place == Place::Docked;
        let moved = if self.place == Place::Docked {
            None
        } else {
            controls::place::bar(ui, &data.spot)
        };
        self.body(ui, prefs, data).or(moved)
    }

    fn body(&mut self, ui: &mut Ui, prefs: &mut Preferences, data: Input<'_>) -> Option<Action> {
        if let Some(browser) = self.snapshot.as_mut() {
            return browser.show(ui, prefs.source, &data);
        }
        // The history file supplies actual capitalizations and has no extended hours; track that
        // separately from `prefs` so saved screens, Undo/Redo, and pins never see masked flags.
        self.daily = data.daily;
        self.desk.daily = data.daily;
        self.screen(ui, prefs, data)
    }
    fn screen(&mut self, ui: &mut Ui, prefs: &mut Preferences, data: Input<'_>) -> Option<Action> {
        if !prefs.flash_changes || data.daily {
            self.flashes = Default::default();
        }
        let prior = prefs.clone();
        let before_section = self.section;
        let before_name = self.screens.current.clone();
        let before_sort = self.sort;
        let ctx = ui.ctx().clone();
        let room = ui.available_size();
        let height = room.y;
        let compact = room.x < 850.0;
        if self.compact != compact {
            self.compact = compact;
            let next = self.other_hidden.unwrap_or(compact);
            self.other_hidden = Some(std::mem::replace(&mut self.filters_hidden, next));
            // An edit under way stays in view.
            if compact && self.desk.draft.is_some() {
                self.filters_hidden = false;
            }
        }
        if !data.quiet && kit::focus::chords_reach(ui) {
            self.screens.keys(
                &ctx,
                prefs,
                &mut self.filters_hidden,
                &mut self.desk,
                &mut self.section,
                &mut self.sort,
            );
        }
        // Rows keep most of a dock: it is as tall as the window but has few of them across.
        let criteria = if self.place == Place::Docked && compact {
            height * 0.5
        } else {
            height - 132.0
        };
        let add = data.spot.add_label();
        let rows = table::Reach {
            keys: !data.quiet,
            click_opens: data.spot.click_opens(),
            follow: data.follow,
            add: add.as_deref(),
        };
        let action = (|| {
            let mut action = None;
            let Some(main) = controls::layout(ui, prefs, &mut self.filters_hidden, &mut self.desk)
            else {
                return None;
            };
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(main));
            ui.set_clip_rect(ui.clip_rect().intersect(main));
            let bars = |ui: &mut Ui| {
                action = controls::header(ui, prefs, &data, self);
                controls::pins::show(ui, prefs, self);
                self.desk.ribbon(ui, prefs, &mut self.filters_hidden);
                controls::navigation(ui, self, prefs);
            };
            egui::ScrollArea::vertical()
                .id_salt("criteria")
                .max_height(criteria.max(96.0))
                .auto_shrink([false, true])
                .show(ui, bars);
            let resynced = self.screens.take_resync();
            if resynced {
                self.sort
                    .sync_from(self.shown_section(), prefs, prefs.extended && !data.daily);
            }
            if !data.daily
                && !resynced
                && self.section != before_section
                && (prefs.sort_column, prefs.sort_ascending)
                    == (prior.sort_column, prior.sort_ascending)
            {
                self.sort.write_to(prefs);
            }
            let changed = !prefs.same_request(&prior);
            if self.screens.query != self.query || changed {
                self.selection = Default::default();
                self.screens.query.clone_from(&self.query);
            }
            self.selection.seen.clear();
            let daily_sort = data.daily.then(|| self.shown_sort(prefs));
            let displayed = if changed {
                vec![]
            } else if let Some(sort) = &daily_sort {
                self.ranked.daily(data.rows, &self.query, sort, data.stamp)
            } else {
                table::matching(data.rows, &self.query, &self.sort)
            };
            if !changed && let Some(problem) = data.problem {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(20, 6))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.add(
                                egui::Label::new(kit::text(
                                    problem,
                                    12.5,
                                    kit::MEDIUM,
                                    kit::ORANGE,
                                ))
                                .wrap(),
                            );
                            if data.missing_sec_contact
                                && kit::sheet_button(ui, tr!("Set up SEC EDGAR"), false, true)
                                    .clicked()
                            {
                                action = Some(Action::SecSettings);
                            }
                        });
                    });
            } else if !changed && let Some(notice) = data.notice {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(20, 6))
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(kit::text(
                                notice,
                                12.5,
                                kit::MEDIUM,
                                theme::text_secondary(),
                            ))
                            .wrap(),
                        );
                    });
            }
            let room = ui.available_rect_before_wrap();
            let foot = room.with_min_y((room.bottom() - 40.0).max(room.top()));
            controls::footer(ui, foot, self, prefs, &data, &displayed, changed);
            let body = room.with_max_y(foot.top());
            if body.height() < 20.0 {
                return action;
            }
            let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(body));
            if displayed.is_empty() {
                if controls::watchlist_issue(prefs, &data).is_some() {
                    // The preview already shows the reason and corrective action.
                    return action;
                }
                let all_unavailable =
                    !data.busy && data.checked > 0 && data.unavailable == data.checked;
                let text = if !changed && (data.problem.is_some() || all_unavailable) {
                    tr!("Unavailable")
                } else if changed || (data.stamp == 0 && !data.busy) {
                    tr!("Choose a preset and run a scan.")
                } else if data.busy {
                    tr!("Loading…")
                } else {
                    tr!("No matches")
                };
                ui.centered_and_justified(|ui| {
                    ui.label(kit::text(text, 14.0, kit::MEDIUM, theme::text_secondary()));
                });
            } else if let Some(choice) = if prefs.heatmap.visible {
                heatmap::show(ui, &displayed, self, prefs, data.flags, rows)
            } else {
                table::show(ui, displayed, self, prefs, data.flags, rows, daily_sort)
            } {
                action = Some(choice);
            }
            action
        })();
        self.screens.remember(
            &prior,
            prefs,
            before_section,
            self.section,
            before_name,
            before_sort,
        );
        if self.screens.prompt(&ctx, prefs, self.section) {
            return Some(Action::Save);
        }
        if self.screens.editing() {
            return None;
        }
        if data.escape {
            if self.desk.cancel() {
                return None;
            }
            if compact && !self.filters_hidden {
                self.filters_hidden = true;
                return None;
            }
            if self.screens.maximized() {
                self.screens.maximize(&mut self.filters_hidden);
                return None;
            }
            if self.place == Place::Docked {
                return Some(Action::Release);
            }
        }
        action
    }
}
