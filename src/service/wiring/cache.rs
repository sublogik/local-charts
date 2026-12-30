use crate::service::cache::lookup;
use local_charts_market::ports::cache::{CacheStore, Cached};
use serde_json::Value;
use std::time::Duration;

/// The app's lookup cache, which icons and the coin index share.
pub struct SharedLookups;

impl CacheStore for SharedLookups {
    fn memory(&self) -> local_charts_market_core::cache::Budget {
        crate::service::cache::memory().clone()
    }

    fn get_value(&self, namespace: &str, key: &str, ttl: Duration) -> Option<Cached<Value>> {
        let hit = lookup::shared().get_value(namespace, key, ttl)?;
        Some(Cached {
            value: hit.value,
            age: hit.age,
            fresh: hit.fresh,
        })
    }

    fn put_if(&self, namespace: &str, key: &str, value: Value, current: &dyn Fn() -> bool) {
        lookup::shared().put_if(namespace, key, value, current);
    }

    fn put_value(&self, namespace: &str, key: &str, value: Value) {
        lookup::shared().put_value(namespace, key, value);
    }
}
