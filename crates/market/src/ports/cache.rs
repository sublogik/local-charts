//! The persisted lookups a venue keeps: its symbol catalog, the chain a pool sits on.

use local_charts_market_core::cache::Budget;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::time::Duration;

/// A stored answer, how old it is, and whether it is still inside the TTL the caller asked about.
#[derive(Clone, Debug, PartialEq)]
pub struct Cached<T> {
    pub value: T,
    pub age: Duration,
    pub fresh: bool,
}

/// Answers kept between launches, by namespace and key, as JSON.
pub trait CacheStore: Send + Sync {
    /// The same resident byte allowance as the application, including
    /// both a parsed response and any typed index made from it.
    fn memory(&self) -> Budget;

    /// The stored answer for `key`, however old, and whether it is younger than `ttl`.
    fn get_value(&self, namespace: &str, key: &str, ttl: Duration) -> Option<Cached<Value>>;

    fn put_value(&self, namespace: &str, key: &str, value: Value);

    /// A download may be retired while a cold namespace is being read.
    /// Stores that wait must check again immediately before the edit.
    fn put_if(&self, namespace: &str, key: &str, value: Value, current: &dyn Fn() -> bool) {
        if current() {
            self.put_value(namespace, key, value);
        }
    }
}

impl dyn CacheStore + '_ {
    /// [`CacheStore::get_value`] read as a `T`: an answer of another shape is no answer.
    pub fn get<T: DeserializeOwned>(
        &self,
        namespace: &str,
        key: &str,
        ttl: Duration,
    ) -> Option<Cached<T>> {
        let hit = self.get_value(namespace, key, ttl)?;
        Some(Cached {
            value: serde_json::from_value(hit.value).ok()?,
            age: hit.age,
            fresh: hit.fresh,
        })
    }

    pub fn put<T: Serialize>(&self, namespace: &str, key: &str, value: &T) {
        if let Ok(value) = serde_json::to_value(value) {
            self.put_value(namespace, key, value);
        }
    }
}

/// Heap storage below the value itself, including nested arrays and keys.
/// Node overhead in the allocator and the tree is an estimate.
pub fn json_bytes(value: &Value) -> usize {
    match value {
        Value::String(text) => text.capacity(),
        Value::Array(values) => {
            values.capacity() * size_of::<Value>() + values.iter().map(json_bytes).sum::<usize>()
        }
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| size_of::<(String, Value)>() + key.capacity() + json_bytes(value))
            .sum(),
        _ => 0,
    }
}
