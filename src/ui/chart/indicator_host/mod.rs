//! The indicator picker as the chart toolbar's **Indicators** button shows it: choosing an entry
//! adds it to compatible selected charts, starting with just the focused one.
mod destinations;
#[cfg(test)]
mod tests;

use crate::model::BuiltIn;
pub(crate) use destinations::Destinations;

use super::indicator_action::Action;
use crate::i18n::tr;
use crate::model::IndicatorConfig;
use crate::model::indicators::catalog::{self, CatalogEntry, Depth, EntryKey};
use crate::model::pine::bundled;
use crate::ui::icons::Icon;
use crate::ui::indicator_picker::{
    Activation, BUILT_IN, Host, IndicatorPicker, LIBRARY, Listing, Look, SidebarGroup, SidebarItem,
    Then, Wording, YOURS, family_sections,
};
use crate::ui::pine::script_catalog;
use eframe::egui;
use local_charts_market_core::DataSource;

/// The chart an indicator would be added to.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub config: IndicatorConfig,
    pub source: DataSource,
    /// The script ids already on the chart (a bundled one is `builtin:<id>`).
    pub on_chart: Vec<String>,
}

impl Target {
    fn has(&self, entry: &CatalogEntry) -> bool {
        match &entry.key {
            EntryKey::Native(kind) => kind.applied(&self.config),
            EntryKey::Bundled(id) => self
                .on_chart
                .iter()
                .any(|script| script.strip_prefix(bundled::SCRIPT_ID_PREFIX) == Some(*id)),
            EntryKey::Script(id) => self.on_chart.contains(id),
        }
    }
}

/// What the add button does for one entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Availability {
    Add,
    /// A script or bundled indicator that is already on the chart: another copy can be added.
    AddAnother,
    /// A native indicator that is on the chart: the button takes it off.
    Remove,
    Blocked(&'static str),
}

/// What the entry can do on `target`.
pub fn availability(entry: &CatalogEntry, target: Option<&Target>) -> Availability {
    let Some(target) = target else {
        return Availability::Blocked(tr!("Open a chart to add indicators to it."));
    };
    if !target.source.takes_indicators() {
        return Availability::Blocked(tr!("This chart takes no indicators."));
    }
    match &entry.key {
        EntryKey::Native(kind) if kind.applied(&target.config) => Availability::Remove,
        EntryKey::Native(kind) if !supported(*kind, target.source.reports_volume()) => {
            Availability::Blocked(tr!("This indicator needs a chart with volume."))
        }
        _ if target.has(entry) => Availability::AddAnother,
        _ => Availability::Add,
    }
}

/// The chart action behind an entry's button, or `None` when it is blocked.
pub fn action_for(entry: &CatalogEntry, availability: Availability) -> Option<Action> {
    match (availability, &entry.key) {
        (Availability::Blocked(_), _) => None,
        (Availability::Remove, EntryKey::Native(kind)) => Some(Action::Remove(*kind)),
        (_, EntryKey::Native(kind)) => Some(Action::Add(*kind)),
        (_, EntryKey::Bundled(id)) => bundled::find(id).map(Action::AddBundled),
        (_, EntryKey::Script(_)) => entry.script.clone().map(Action::AddScript),
    }
}

/// Each selected card is checked independently. An unavailable volume study
/// can still be removed from an old layout.
pub(crate) struct Candidate {
    pub id: u64,
    pub chart: Target,
    pub volume: bool,
}

fn supported(kind: BuiltIn, volume: bool) -> bool {
    volume || kind.supports_line_charts()
}

impl Candidate {
    fn available(&self, entry: &CatalogEntry) -> bool {
        self.chart.source.takes_indicators()
            && match &entry.key {
                EntryKey::Native(kind) => supported(*kind, self.volume) || self.chart.has(entry),
                _ => true,
            }
    }
}

struct Scoped<'a> {
    destinations: &'a mut Destinations,
    charts: &'a [Candidate],
}

struct Plan {
    status: Availability,
    applied: usize,
    available: usize,
}

impl Scoped<'_> {
    fn plan(&self, entry: &CatalogEntry) -> Plan {
        let mut available = 0;
        let mut applied = 0;
        for chart in self.charts.iter().filter(|chart| chart.available(entry)) {
            available += 1;
            applied += usize::from(chart.chart.has(entry));
        }
        let status = if self.charts.is_empty() {
            Availability::Blocked(tr!("Choose a chart to add indicators."))
        } else if available == 0 {
            Availability::Blocked(tr!("This indicator needs a chart with volume."))
        } else if self.destinations.whole_layout {
            if applied > 0 && !matches!(entry.key, EntryKey::Native(_)) {
                Availability::AddAnother
            } else {
                Availability::Add
            }
        } else if applied < available {
            Availability::Add
        } else if matches!(&entry.key, EntryKey::Native(_)) {
            Availability::Remove
        } else {
            Availability::AddAnother
        };
        Plan {
            status,
            applied,
            available,
        }
    }

    fn recipients(&self, entry: &CatalogEntry, status: Availability) -> Vec<u64> {
        self.charts
            .iter()
            .filter(|chart| chart.available(entry))
            .filter(|chart| match status {
                Availability::Add => self.destinations.whole_layout || !chart.chart.has(entry),
                Availability::Remove => chart.chart.has(entry),
                Availability::AddAnother => true,
                Availability::Blocked(_) => false,
            })
            .map(|chart| chart.id)
            .collect()
    }
}

/// What the picker asks the workspace to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// Apply to the focused chart; `keep_open` leaves the picker up for the next one.
    Apply { action: Action, keep_open: bool },
    /// A command on a chosen set, already narrowed to compatible charts that need it.
    ApplyTo { action: Action, charts: Vec<u64> },
    /// "Open Pine Studio" in the sidebar.
    OpenPineStudio,
}

/// Shows the picker while it is open and returns what was asked of it this frame.
pub fn show(
    picker: &mut IndicatorPicker,
    ctx: &egui::Context,
    target: Option<&Target>,
) -> Option<Output> {
    show_for(picker, ctx, target, None)
}

pub(crate) fn show_selected(
    picker: &mut IndicatorPicker,
    ctx: &egui::Context,
    destinations: &mut Destinations,
    charts: &[Candidate],
) -> Option<Output> {
    if destinations.choosing_intervals(ctx) || destinations.choosing(ctx, egui::Id::unique("indicator-destinations"),
        tr!("Choose charts for this picker session. Adding an indicator skips unsupported charts and fills missing copies first.")) {
        return None;
    }
    show_for(
        picker,
        ctx,
        charts.first().map(|chart| &chart.chart),
        Some(Scoped {
            destinations,
            charts,
        }),
    )
}

fn show_for<'a>(
    picker: &mut IndicatorPicker,
    ctx: &egui::Context,
    target: Option<&'a Target>,
    scoped: Option<Scoped<'a>>,
) -> Option<Output> {
    if !picker.is_open() {
        return None;
    }
    let scripts = script_catalog::scripts(ctx);
    // Saved scripts only run on charts that take indicators, so the others list none.
    let scripts: &[_] = match target {
        Some(target) if !target.source.takes_indicators() => &[],
        _ => &scripts[..],
    };
    let entries = catalog::all(scripts);
    let mut host = ChartHost {
        target,
        scoped,
        output: None,
    };
    let listing = Listing {
        entries: &entries,
        revision: 0,
    };
    picker.show(ctx, listing, &mut host);
    host.output
}

struct ChartHost<'a> {
    scoped: Option<Scoped<'a>>,
    target: Option<&'a Target>,
    output: Option<Output>,
}

impl Host for ChartHost<'_> {
    fn wording(&self, total: usize) -> Wording {
        Wording {
            title: tr!("Indicators"),
            search_prompt: tr!(
                "Search {total} indicators, concepts or aliases",
                total = total
            ),
            all_title: tr!("All indicators"),
            return_hint: tr!("Add"),
            shift_return_hint: Some(tr!("Add, keep open")),
            depth: Depth::Names,
        }
    }

    fn sidebar(&self) -> Vec<SidebarGroup> {
        let mut yours = SidebarGroup::of(tr!("Yours"), YOURS);
        yours.items.push(SidebarItem::Action(
            Icon::AngleBrackets,
            tr!("Open Pine Studio"),
        ));
        vec![
            yours,
            SidebarGroup::of(tr!("Built-in"), BUILT_IN),
            SidebarGroup::of(tr!("Library"), LIBRARY),
            SidebarGroup::of(tr!("Families"), family_sections()),
        ]
    }

    fn no_match(&self, query: &str) -> String {
        tr!("No indicators match “{query}”.", query = query)
    }

    fn footer(&mut self, ui: &mut egui::Ui) -> Then {
        if let Some(scoped) = &mut self.scoped {
            scoped.destinations.picker_buttons(ui);
        }
        Then::Stay
    }

    fn look(&self, entry: &CatalogEntry) -> Look {
        if let Some(scoped) = &self.scoped {
            let Plan {
                status,
                applied,
                available,
            } = scoped.plan(entry);
            let badge = if available > 0 && available < scoped.charts.len() {
                Some(tr!("Compatible only"))
            } else if applied == 0 {
                None
            } else if applied < available {
                Some(tr!("On some charts"))
            } else if available == 1 {
                Some(tr!("On chart"))
            } else {
                Some(tr!("On all charts"))
            };
            return Look {
                badge,
                blocked: match status {
                    Availability::Blocked(reason) => Some(reason),
                    _ => None,
                },
                button: match status {
                    Availability::Remove if available > 1 => tr!("Remove from charts"),
                    Availability::Remove => tr!("Remove from chart"),
                    Availability::AddAnother => tr!("Add another copy"),
                    Availability::Add if scoped.destinations.whole_layout && applied > 0 => {
                        tr!("Link across layout")
                    }
                    Availability::Add if scoped.destinations.whole_layout => tr!("Add to layout"),
                    Availability::Add if applied > 0 => tr!("Add missing"),
                    _ if available > 1 => tr!("Add to charts"),
                    _ => tr!("Add to chart"),
                },
            };
        }
        let status = availability(entry, self.target);
        Look {
            badge: self
                .target
                .is_some_and(|target| target.has(entry))
                .then(|| tr!("On chart")),
            blocked: match status {
                Availability::Blocked(reason) => Some(reason),
                _ => None,
            },
            button: match status {
                Availability::Remove => tr!("Remove from chart"),
                Availability::AddAnother => tr!("Add another copy"),
                _ => tr!("Add to chart"),
            },
        }
    }

    fn activate(&mut self, entry: &CatalogEntry, how: Activation) -> Then {
        let status = self.scoped.as_ref().map_or_else(
            || availability(entry, self.target),
            |scope| scope.plan(entry).status,
        );
        // Only the button takes an indicator off.
        if status == Availability::Remove && how != Activation::Button {
            return Then::Stay;
        }
        let Some(action) = action_for(entry, status) else {
            return Then::Stay;
        };
        let keep_open = how == Activation::ShiftReturn;
        self.output = Some(if let Some(scope) = &self.scoped {
            Output::ApplyTo {
                action,
                charts: scope.recipients(entry, status),
            }
        } else {
            Output::Apply { action, keep_open }
        });
        if keep_open { Then::Stay } else { Then::Close }
    }

    fn set_script_favorite(&mut self, ctx: &egui::Context, id: &str, favorite: bool) {
        script_catalog::set_favorite(ctx, id, favorite);
    }

    fn sidebar_action(&mut self) -> Then {
        self.output = Some(Output::OpenPineStudio);
        Then::Close
    }
}
