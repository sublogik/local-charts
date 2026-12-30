//! One allowance for disposable copies. Each owner keeps its own keys, freshness
//! rules and in-flight requests. The budget holds the only *idle* reference to
//! each payload. A reader, a display or a pending write keeps a strong reference
//! for as long as it needs the data. Live state never belongs to this cache.

use crate::lock::lock;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// Only after a successful write or a validated disk read.
    SavedHistory,
    Candles,
    Pictures,
    Text,
    Parsed,
}

const CLASSES: usize = Class::Parsed as usize + 1;

#[derive(Clone)]
pub struct Budget(Arc<Mutex<State>>);

/// Dropping the key (replacement, invalidation or closing the owner) also
/// releases its charge. A stale key after eviction can only return a miss.
pub struct Resident<T> {
    budget: Budget,
    class: Class,
    // Accessed only under the budget lock. Reads through a shared key can
    // change its place in the least-recently-used queue.
    stamp: AtomicU64,
    value: Weak<T>,
}

struct Allocation {
    bytes: usize,
    value: Arc<dyn Send + Sync>,
}

#[derive(Default)]
struct Queue {
    // Several saturated estimates must still add and subtract exactly.
    bytes: u128,
    entries: BTreeMap<u64, Allocation>,
}

struct State {
    limit: usize,
    clock: u64,
    queues: [Queue; CLASSES],
}

impl Budget {
    pub fn new(limit: usize) -> Self {
        Self(Arc::new(Mutex::new(State {
            limit,
            clock: 0,
            queues: Default::default(),
        })))
    }

    pub fn bytes(&self) -> usize {
        lock(&self.0).bytes().min(usize::MAX as u128) as usize
    }

    /// Charge retained capacity including nested storage. Pass a clone of
    /// the caller's Arc when it still needs the answer.
    pub fn keep<T: Send + Sync + 'static>(
        &self,
        class: Class,
        bytes: usize,
        value: Arc<T>,
    ) -> Resident<T> {
        let weak = Arc::downgrade(&value);
        let mut state = lock(&self.0);
        // One idle entry bigger than the pool can never fit. Admitting
        // it first would throw away the rest of a perfectly useful cache.
        if bytes > state.limit && Arc::strong_count(&value) == 1 {
            drop(state);
            return Resident {
                budget: self.clone(),
                class,
                stamp: AtomicU64::new(0),
                value: Weak::new(),
            };
        }
        let stamp = state.next();
        let queue = &mut state.queues[class as usize];
        queue.bytes += bytes as u128;
        queue.entries.insert(stamp, Allocation { bytes, value });
        let retired = state.trim();
        drop(state);
        // Releasing a texture or a large tree must never run under the lock.
        drop(retired);
        Resident {
            budget: self.clone(),
            class,
            stamp: AtomicU64::new(stamp),
            value: weak,
        }
    }

    /// Check again when a batch of pins is released. Only the working set
    /// can put us over the limit, never an idle copy.
    pub fn trim(&self) {
        let retired = lock(&self.0).trim();
        drop(retired);
    }
}

impl<T> Resident<T> {
    pub fn get(&self) -> Option<Arc<T>> {
        let mut state = lock(&self.budget.0);
        let index = self.class as usize;
        let old = self.stamp.load(Ordering::Relaxed);
        let entry = state.queues[index].entries.remove(&old)?;
        let stamp = state.next();
        self.stamp.store(stamp, Ordering::Relaxed);
        state.queues[index].entries.insert(stamp, entry);
        self.value.upgrade()
    }

    /// Move a completed write to the disk-backed queue without charging
    /// the same bytes twice. An outstanding reader still pins the value.
    pub fn mark_saved(&mut self) {
        if self.class == Class::SavedHistory {
            return;
        }
        let mut state = lock(&self.budget.0);
        let stamp = *self.stamp.get_mut();
        if let Some(entry) = state.queues[self.class as usize].remove(stamp) {
            self.class = Class::SavedHistory;
            let queue = &mut state.queues[self.class as usize];
            queue.bytes += entry.bytes as u128;
            queue.entries.insert(stamp, entry);
        }
    }

    /// Verify that a worker or texture still belongs to this value.
    /// The caller keeps it pinned throughout the comparison.
    pub fn contains(&self, value: &Arc<T>) -> bool {
        self.value.as_ptr() == Arc::as_ptr(value)
    }

    /// Local limits on key counts must respect the same reader pins.
    pub fn is_pinned(&self) -> bool {
        self.value.strong_count() > 1
    }

    /// For pruning empty keys without promoting all the remaining entries.
    pub fn is_resident(&self) -> bool {
        self.value.strong_count() != 0
    }
}

impl<T> Drop for Resident<T> {
    fn drop(&mut self) {
        let retired =
            lock(&self.budget.0).queues[self.class as usize].remove(*self.stamp.get_mut());
        drop(retired);
    }
}

impl Queue {
    fn remove(&mut self, stamp: u64) -> Option<Allocation> {
        let entry = self.entries.remove(&stamp)?;
        self.bytes -= entry.bytes as u128;
        Some(entry)
    }

    fn idle_bytes(&self) -> u128 {
        self.entries
            .values()
            .filter(|item| Arc::strong_count(&item.value) == 1)
            .map(|item| item.bytes as u128)
            .sum()
    }

    fn oldest_idle(&self) -> Option<u64> {
        self.entries
            .iter()
            .find_map(|(&stamp, item)| (Arc::strong_count(&item.value) == 1).then_some(stamp))
    }
}

impl State {
    fn next(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    fn bytes(&self) -> u128 {
        self.queues.iter().map(|q| q.bytes).sum()
    }

    /// The limit is for idle copies: what a reader or the screen holds stays in memory whether it
    /// is kept here or not, and counting it would leave a large layout no cache at all. Spare room
    /// is shared. Under pressure give back disk-backed history first, then take the oldest idle
    /// entry of the class with the most idle bytes.
    fn trim(&mut self) -> Vec<Allocation> {
        let mut retired = Vec::new();
        if self.bytes() <= self.limit as u128 {
            return retired;
        }
        let mut idle = self.queues.each_ref().map(Queue::idle_bytes);
        while idle.iter().sum::<u128>() > self.limit as u128 {
            let victim = self
                .queues
                .iter()
                .enumerate()
                .filter_map(|(i, q)| Some((i, idle[i], q.oldest_idle()?)))
                .max_by_key(|&(i, bytes, stamp)| {
                    (
                        i == Class::SavedHistory as usize,
                        bytes,
                        std::cmp::Reverse(stamp),
                    )
                });
            let Some((index, _, stamp)) = victim else {
                break;
            };
            let entry = self.queues[index].remove(stamp).expect("entry under lock");
            // A reader may have let go of it since it was counted.
            idle[index] = idle[index].saturating_sub(entry.bytes as u128);
            retired.push(entry);
        }
        retired
    }
}
