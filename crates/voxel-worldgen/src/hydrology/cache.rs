//! Bounded generator-local cache with one in-flight build per coordinate.
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

type Key = (i32, i32);
type Slot<T> = Arc<OnceLock<Arc<T>>>;

struct Entries<T> {
    stats: super::WatershedCacheStats,
    slots: HashMap<Key, Slot<T>>,
    ready: VecDeque<Key>,
}

/// Completed entries are evicted in publication order. In-flight entries never own the table lock.
pub(crate) struct Cache<T, const LIMIT: usize>(Mutex<Entries<T>>);

impl<T, const LIMIT: usize> Default for Cache<T, LIMIT> {
    /// Starts an independent cache for each immutable generator configuration.
    fn default() -> Self {
        Self(Mutex::new(Entries {
            stats: Default::default(),
            slots: HashMap::new(),
            ready: VecDeque::new(),
        }))
    }
}

impl<T, const LIMIT: usize> Cache<T, LIMIT> {
    /// Snapshots resident and peak occupancy without touching eviction order.
    pub(crate) fn stats(&self) -> super::WatershedCacheStats {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .stats
    }

    /// Reads an already published tile without triggering generation of its other columns.
    pub(crate) fn ready(&self, key: Key) -> Option<Arc<T>> {
        let entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        entries.slots.get(&key)?.get().map(Arc::clone)
    }

    /// Shares concurrent misses and allows independent keys to build in parallel.
    pub(crate) fn get(&self, key: Key, build: impl FnOnce() -> T) -> Arc<T> {
        let mut entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(value) = entries.slots.get(&key).and_then(|slot| slot.get())
        {
            return Arc::clone(value);
        }
        let slot = Arc::clone(entries.slots.entry(key).or_default());
        entries.stats.entries = entries.slots.len();
        entries.stats.peak_entries =
            entries.stats.peak_entries.max(entries.stats.entries);
        drop(entries);

        let mut publisher = false;
        let value = slot.get_or_init(|| {
            let value = Arc::new(build());
            publisher = true;
            value
        });
        if publisher {
            let mut entries = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            entries.stats.builds += 1;
            entries.ready.push_back(key);
            if entries.ready.len() > LIMIT
                && let Some(old) = entries.ready.pop_front()
            {
                let retired = entries.slots.remove(&old);
                entries.stats.entries = entries.slots.len();
                drop(entries);
                drop(retired);
            }
        }
        Arc::clone(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Barrier,
        atomic::{AtomicUsize, Ordering},
    };

    /// Racing workers publish one value and an evicted key can be rebuilt independently.
    #[test]
    fn concurrent_build_and_eviction() {
        let cache = Cache::<i32, 1>::default();
        let barrier = Barrier::new(8);
        let count = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    barrier.wait();
                    assert_eq!(
                        *cache.get((0, 0), || {
                            count.fetch_add(1, Ordering::Relaxed);
                            7
                        }),
                        7
                    );
                });
            }
        });
        assert_eq!(count.load(Ordering::Relaxed), 1);
        cache.get((1, 0), || 8);
        assert_eq!(*cache.get((0, 0), || 9), 9);
    }
}
