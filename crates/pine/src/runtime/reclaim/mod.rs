//! Frees the arrays, maps, matrices, objects and deleted tables of a run that nothing can reach
//! any more.
//!
//! A state owns them by handle (`RuntimeState::arrays`, `maps`, `matrices`, `instances`) and a
//! script keeps only handles, so a collection is garbage once no handle to it is left in a place the
//! run can still read. This is a mark and sweep over those places, run on a state **between bars**,
//! when no handle is on the interpreter's stack (a `for ... in` iterable, a call's saved locals, a
//! request's results waiting to be packed into an array all live there during a bar):
//!
//! - the variables, `var`, `varip` and the call-site stashes among them;
//! - the bar's `expression[n]` values;
//! - the histories, as far back as the program can read each one (`HistoryReads`);
//! - what `ta.valuewhen` kept;
//! - and everything those reach through other collections and objects.
//!
//! Handle numbers only repeat after a rewind, which takes back everything that could name the old
//! ones, so a history entry that still names a freed collection (one further back than the program
//! reads) can never come to mean another.
//!
//! A checkpointed state (`runtime::rewind`) is never swept: its checkpoint holds values aside that
//! name collections the state as it stands no longer reaches, and the evaluation it belongs to is
//! thrown away, garbage and all. A nested request commits on such a state. An anchor alone does not
//! stop a sweep: what is freed that it still names goes into its record, and comes back with it.
//!
//! A chart state is looked at after each confirmed bar, a request's own state after each candle it
//! commits, and swept when due (`Schedule`): once it has made as much as the last sweep walked, so
//! sweeping costs a constant amount per element made; after a number of bars in any case, since
//! dropping a reference makes nothing; and all of it when a history has been loaded. A debugging
//! session keeps everything, since the debugger can look at any earlier bar.
//!
//! Drawings are not collections: they have limits and `*.delete()` of their own. Of a deleted table
//! only what its handle can still ask is kept (`DeletedTable`), and only while a handle is left.
//! They weigh nothing in the schedule, so they go with the next sweep due by bars.
//!
//! It also says which series are worth a value per bar at all (`kept_series`).

mod history_reads;
mod kept_series;
#[cfg(test)]
mod kept_series_tests;
#[cfg(test)]
mod tests;

use history_reads::HistoryReads;
use kept_series::KeptSeries;
pub(crate) use kept_series::missed;

use std::collections::HashMap;

use super::arrays::Array;
use super::containers::{Map, Matrix, Object};
use super::fast_hash::{FastMap, FastSet};
use super::rewind::{Log, Table};
use super::security_slice::Slices;
use super::session::BAR_SERIES;
use super::state::RuntimeState;
use super::value::{RefKind, RuntimeValue};
use crate::compiler::program::{CompiledProgram, InputValue};

/// The least a state makes between two sweeps for what it made, in elements. At 32 bytes an element
/// this lets about a megabyte of garbage build up.
const SPARE_WEIGHT: usize = 32_768;

/// What a collection costs besides its elements, in elements.
const CONTAINER_WEIGHT: usize = 4;

/// The least bars between two sweeps of a state that makes nothing.
const QUIET_BARS: usize = 128;

/// The most a sweep of a state that makes nothing walks for each bar since the last one. Low enough
/// that a state which does make things is swept for those first.
const ELEMENTS_PER_BAR: usize = 128;

/// When a state is next swept. Part of the state, so a rolled-back tick leaves no trace in it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Schedule {
    /// The handles up to this number have been weighed.
    weighed_to: usize,
    /// What the collections made since the last sweep weigh, in elements.
    made: usize,
    /// What the last sweep walked, in elements: as much may be made before the next.
    walked: usize,
    /// The bar from which the state is swept whatever it made.
    due_bar: i64,
}

pub(crate) struct Reclaimer {
    reads: HistoryReads,
    kept: KeptSeries,
    /// A series that is not kept was read, so what the run computed cannot be used.
    missed: bool,
    /// Tests only: go on after such a read as a release build does, instead of failing the test.
    #[cfg(any(test, feature = "test-support"))]
    tolerant: bool,
    /// The series (history keys) that have held a handle, so a history of plain numbers is never
    /// walked. It only grows: a name a rolled-back bar added costs a walk, nothing else.
    referencing: FastSet<String>,
    /// Off in a debugging session, and once a series was missed: nothing is freed.
    frees: bool,
    /// Off in a debugging or profiling session, and once a series was missed: every one is kept.
    drops_series: bool,
    /// Tests only: look after every bar, however little there is to free, so a place that was not
    /// traced shows up on the first bar that reads it.
    #[cfg(test)]
    eager: bool,
    /// Tests only: the values all sweeps have looked at.
    #[cfg(test)]
    pub(crate) walked: usize,
    /// Tests only: how often a checkpointed state was left alone.
    #[cfg(test)]
    pub(crate) left_checkpointed: usize,
}

impl Reclaimer {
    /// For `program` as the session runs it: after its locals are renamed and its calls bound.
    /// `slices` are the statements its requests run.
    pub(crate) fn new(program: &CompiledProgram, slices: &Slices) -> Self {
        Self {
            reads: HistoryReads::of(program),
            kept: KeptSeries::of(program, slices),
            missed: false,
            #[cfg(any(test, feature = "test-support"))]
            tolerant: false,
            referencing: FastSet::default(),
            frees: true,
            drops_series: true,
            #[cfg(test)]
            eager: false,
            #[cfg(test)]
            walked: 0,
            #[cfg(test)]
            left_checkpointed: 0,
        }
    }

    pub(crate) fn keep_everything(&mut self) {
        self.frees = false;
        self.keep_every_series();
    }

    /// Keeps a value per bar of every series, read back or not. Before the first bar only.
    pub(crate) fn keep_every_series(&mut self) {
        self.drops_series = false;
    }

    /// Takes in the series the source inputs are set to, which the program does not name.
    pub(crate) fn read_sources(&mut self, inputs: &HashMap<String, InputValue>) {
        self.kept.read_sources(inputs);
    }

    /// Whether the variable `name` of the script needs a value per bar.
    pub(crate) fn keeps_variable(&self, name: &str) -> bool {
        !self.drops_series || self.kept.variable(&self.reads, name)
    }

    /// Whether `name`, a series the engine records itself, needs a value per bar.
    pub(crate) fn keeps_market_series(&self, name: &str) -> bool {
        !self.drops_series || self.kept.market_series(&self.reads, name)
    }

    /// Whether a request that replays a skipped bar finds what the script's variable `name` held on
    /// it. Under a name the engine records itself lies the engine's series.
    pub(crate) fn keeps_replayed(&self, name: &str) -> bool {
        if BAR_SERIES.contains(&name) {
            self.keeps_market_series(name)
        } else {
            self.keeps_variable(name)
        }
    }

    /// Whether `name[n]` finds what the bars before left under `name`.
    pub(crate) fn keeps_history_of(&self, name: &str) -> bool {
        !self.drops_series || self.reads.depth(name).is_some()
    }

    /// Whether the bars can be folded into a `ta.*` variable.
    pub(crate) fn folds_bars(&self) -> bool {
        !self.drops_series || self.kept.folds_bars()
    }

    /// Tells that `series`, which is not kept, was read. `KeptSeries` is wrong about the program:
    /// a test fails here, the app runs the script again keeping everything.
    #[cold]
    pub(crate) fn miss(&mut self, series: &str) {
        #[cfg(any(test, feature = "test-support"))]
        assert!(
            self.tolerant,
            "the history of '{series}' was read but is not kept"
        );
        #[cfg(not(any(test, feature = "test-support")))]
        let _ = series;
        self.missed = true;
    }

    pub(crate) fn has_missed(&self) -> bool {
        self.missed
    }

    /// Whether a series was missed. From here on every one is kept, so this is true once at most.
    pub(crate) fn take_missed(&mut self) -> bool {
        let missed = std::mem::take(&mut self.missed);
        if missed {
            // What the program reads is not known then, so nothing is safe to free either.
            self.keep_everything();
        }
        missed
    }

    /// Tests only: the series the program reads back: what a mistake could take for one it does not.
    #[cfg(test)]
    pub(crate) fn read_back(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .reads
            .names()
            .chain(self.kept.names())
            .cloned()
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Tests only: takes `name` for a series nothing reads, as a mistake in `KeptSeries` would.
    #[cfg(test)]
    pub(crate) fn forget(&mut self, name: &str) {
        self.tolerant = true;
        self.reads.forget(name);
        self.kept.forget(name);
    }

    #[cfg(test)]
    pub(crate) fn collect_every_time(&mut self) {
        self.eager = true;
    }

    /// Tells that the history `key` is of the `expression[n]` written at `offset`.
    pub(crate) fn name_expression(&mut self, key: &str, offset: usize) {
        self.reads.name_expression(key, offset);
    }

    /// Tells that `value` was appended to the history `series`.
    pub(crate) fn note(&mut self, series: &str, value: &RuntimeValue) {
        if value.holds_reference() && !self.referencing.contains(series) {
            self.referencing.insert(series.to_owned());
        }
    }

    /// Weighs what `state` and the states of its requests made since they were last looked at, and
    /// sweeps those where that is due. Only for a state no evaluation is running on.
    ///
    /// A request's state is also looked at when it commits a candle, which keeps a long catch-up
    /// within one bar from piling up. That is not enough on its own: a commit inside a checkpoint
    /// of the state that owns the site is skipped, so the owner looks again once it has no
    /// checkpoint.
    pub(crate) fn collect(&mut self, state: &mut RuntimeState) {
        if !self.frees {
            return;
        }
        if !state.marks.trials().is_empty() {
            #[cfg(test)]
            {
                self.left_checkpointed += 1;
            }
            return;
        }
        weigh_new(state);
        if self.is_due(state) {
            self.sweep(state);
        }
        for site in state.securities.values_mut() {
            self.collect(&mut site.state);
        }
    }

    /// Frees all that `state` and the states of its requests can no longer reach: what a loaded
    /// history leaves behind, which may be all the script ever runs.
    pub(crate) fn collect_all(&mut self, state: &mut RuntimeState) {
        if !self.frees || !state.marks.trials().is_empty() {
            return;
        }
        weigh_new(state);
        self.sweep(state);
        for site in state.securities.values_mut() {
            self.collect_all(&mut site.state);
        }
    }

    fn sweep(&mut self, state: &mut RuntimeState) {
        // Every field is named, so a new place a handle can live does not compile until it is
        // either traced here or said to hold none.
        let RuntimeState {
            variables,
            histories,
            local_history_bar: _,
            expression_values,
            ta_states,
            random: _,
            once_finished: _,
            plots: _,
            hlines: _,
            markers: _,
            arrows: _,
            backgrounds: _,
            bar_colors: _,
            fills: _,
            arrays,
            maps,
            matrices,
            instances,
            // A site keeps what its requests returned in heaps of their own (`SiteValue`), and
            // sweeps its state when it commits: nothing in it names a collection of this one.
            securities: _,
            // Drawings hold numbers, text and other drawings, never a collection: a polyline
            // copies its points.
            lines: _,
            labels: _,
            boxes: _,
            linefills: _,
            polylines: _,
            tables: _,
            deleted_tables,
            candles: _,
            alerts: _,
            broker: _,
            next_reference: _,
            // Holds nothing alive: what is freed leaves it below.
            detached_copies,
            sweep,
            bar_index,
            instructions: _,
            // No trial: `collect` and `collect_all` leave a checkpointed state be. What an anchor
            // names, its tables' records keep.
            marks: _,
        } = state;
        let mut heap = Heap {
            arrays,
            maps,
            matrices,
            instances,
        };

        // A state with nothing to free has nothing to walk for.
        let mut marks = Marks::default();
        if heap.len() > 0 || !deleted_tables.is_empty() {
            for value in variables.values().chain(expression_values.values()) {
                marks.add(value);
            }
            self.mark_histories(histories, &mut marks);
            for ta in ta_states.values() {
                if ta.holds_references {
                    marks.add_all(&ta.seconds);
                }
            }
            heap.trace(&mut marks);
            heap.retain(&marks.reached);
            detached_copies.retain(|id| marks.reached.contains(id));
            deleted_tables.retain(|id, _| marks.reached.contains(id));
        }

        #[cfg(test)]
        {
            self.walked += marks.walked;
        }
        sweep.made = 0;
        sweep.walked = marks.walked + marks.reached.len() * CONTAINER_WEIGHT;
        let bars = (sweep.walked / ELEMENTS_PER_BAR).max(QUIET_BARS);
        sweep.due_bar = *bar_index + bars as i64;
    }

    fn is_due(&self, state: &RuntimeState) -> bool {
        #[cfg(test)]
        if self.eager {
            return true;
        }
        state.sweep.made >= state.sweep.walked.max(SPARE_WEIGHT)
            || state.bar_index >= state.sweep.due_bar
    }

    fn mark_histories(&self, histories: &FastMap<String, Log<RuntimeValue>>, marks: &mut Marks) {
        for series in &self.referencing {
            let Some(history) = histories.get(series) else {
                continue;
            };
            let Some(depth) = self.reads.depth(series) else {
                continue;
            };
            // `series[depth]` is `depth` entries back from the end, which may already hold the
            // running bar's.
            let first = history.len().saturating_sub(depth.saturating_add(1));
            marks.add_all(&history[first..]);
        }
    }
}

/// Adds what the collections made since the last look weigh, as they stand now.
fn weigh_new(state: &mut RuntimeState) {
    // Handles are numbered in order, drawings and alerts among them.
    for id in state.sweep.weighed_to + 1..=state.next_reference {
        let elements = state
            .arrays
            .get(&id)
            .map(|array| array.own().len())
            .or_else(|| state.maps.get(&id).map(Map::count))
            .or_else(|| state.matrices.get(&id).map(Matrix::count))
            .or_else(|| state.instances.get(&id).map(|o| o.fields.len()));
        if let Some(elements) = elements {
            state.sweep.made += elements + CONTAINER_WEIGHT;
        }
    }
    state.sweep.weighed_to = state.next_reference;
}

/// The collections of one state.
struct Heap<'a> {
    arrays: &'a mut Table<Array>,
    maps: &'a mut Table<Map>,
    matrices: &'a mut Table<Matrix>,
    instances: &'a mut Table<Object>,
}

impl Heap<'_> {
    fn len(&self) -> usize {
        self.arrays.len() + self.maps.len() + self.matrices.len() + self.instances.len()
    }

    /// Follows the marked handles through the collections they name.
    fn trace(&self, marks: &mut Marks) {
        while let Some((kind, id)) = marks.pending.pop() {
            match kind {
                RefKind::Array => match self.arrays.get(&id) {
                    Some(Array::Own(items)) => marks.add_all(items),
                    // A window keeps its parent, whose elements it shows.
                    Some(Array::Window(window)) => {
                        marks.add(&RuntimeValue::Ref(RefKind::Array, window.parent))
                    }
                    None => {}
                },
                RefKind::Map => {
                    if let Some(map) = self.maps.get(&id) {
                        for value in map.stored_values() {
                            marks.add(value);
                        }
                    }
                }
                RefKind::Matrix => {
                    if let Some(matrix) = self.matrices.get(&id) {
                        marks.add_all(matrix.all_elements());
                    }
                }
                RefKind::Object => {
                    if let Some(object) = self.instances.get(&id) {
                        for value in object.fields.values() {
                            marks.add(value);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn retain(&mut self, reached: &FastSet<usize>) {
        self.arrays.retain(|id, _| reached.contains(id));
        self.maps.retain(|id, _| reached.contains(id));
        self.matrices.retain(|id, _| reached.contains(id));
        self.instances.retain(|id, _| reached.contains(id));
    }
}

/// The handles found reachable, and those still to look into. A table holds none, so looking into
/// one does nothing: it shares the collections' arm because a second one slowed `add`, which a
/// sweep calls for every value it walks.
#[derive(Default)]
struct Marks {
    /// Of collections and tables. Handles are numbered across the kinds, so the number alone names
    /// one.
    reached: FastSet<usize>,
    pending: Vec<(RefKind, usize)>,
    /// The values looked at.
    walked: usize,
}

impl Marks {
    fn add(&mut self, value: &RuntimeValue) {
        self.walked += 1;
        match value {
            RuntimeValue::Ref(
                kind @ (RefKind::Array
                | RefKind::Map
                | RefKind::Matrix
                | RefKind::Object
                | RefKind::Table),
                id,
            ) => {
                // A history can name one collection on every bar: it is queued once.
                if self.reached.insert(*id) {
                    self.pending.push((*kind, *id));
                }
            }
            RuntimeValue::Tuple(items) => self.add_all(items),
            _ => {}
        }
    }

    fn add_all(&mut self, values: &[RuntimeValue]) {
        for value in values {
            self.add(value);
        }
    }
}
