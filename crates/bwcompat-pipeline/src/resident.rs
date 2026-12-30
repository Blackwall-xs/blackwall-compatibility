//! Bounded resident caches with pinned cores and fence-aware retirement.
//!
//! [`ResidentCache`] keeps recently used values in an O(1) LRU (a hash map
//! plus an index-based doubly linked list). Keys can be pinned: a pinned
//! entry moves to a small side map that eviction never touches, and comes
//! back to the MRU end when unpinned.
//!
//! [`RetireQueue`] holds values whose GPU work may still be in flight. A
//! caller drains it only after the submission count it was pushed with has
//! finished (for example at Present).

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::Arc;

struct Node<K, V: ?Sized> {
    key: K,
    value: Arc<V>,
    prev: Option<usize>,
    next: Option<usize>,
    weight: usize,
}

/// A bounded O(1) LRU cache with a separate pinned core.
pub struct ResidentCache<K, V: ?Sized> {
    map: HashMap<K, usize>,
    nodes: Vec<Option<Node<K, V>>>,
    free: Vec<usize>,
    pinned: HashMap<K, Arc<V>>,
    head: Option<usize>,
    tail: Option<usize>,
    max_entries: usize,
    max_weight: usize,
    entries: usize,
    weight: usize,
    weigh: fn(&V) -> usize,
}

impl<K: Eq + Hash + Clone, V: ?Sized> ResidentCache<K, V> {
    /// A cache of at most `max_entries` entries (including pinned ones) and,
    /// when `max_weight` is nonzero, at most `max_weight` total weight.
    pub fn new(max_entries: usize, max_weight: usize, weigh: fn(&V) -> usize) -> Self {
        Self {
            map: HashMap::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            pinned: HashMap::new(),
            head: None,
            tail: None,
            max_entries: max_entries.max(1),
            max_weight,
            entries: 0,
            weight: 0,
            weigh,
        }
    }

    pub fn len(&self) -> usize {
        self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries == 0
    }

    pub fn weight(&self) -> usize {
        self.weight
    }

    pub fn pinned_len(&self) -> usize {
        self.pinned.len()
    }

    /// Whether `key` is in the cache, pinned or not, without touching it.
    pub fn contains(&self, key: &K) -> bool {
        self.map.contains_key(key) || self.pinned.contains_key(key)
    }

    /// Whether `key` is in the pinned core.
    pub fn is_pinned(&self, key: &K) -> bool {
        self.pinned.contains_key(key)
    }

    /// The least recently used unpinned entry, without removing or touching it.
    pub fn peek_lru(&self) -> Option<(K, Arc<V>)> {
        let node = self.nodes[self.tail?].as_ref()?;
        Some((node.key.clone(), Arc::clone(&node.value)))
    }

    /// Removes and returns the least recently used unpinned entry.
    pub fn pop_lru(&mut self) -> Option<(K, Arc<V>)> {
        let index = self.tail?;
        let node = self.nodes[index].take().expect("tail node");
        self.unlink(index, node.prev, node.next);
        self.map.remove(&node.key);
        self.free.push(index);
        self.entries -= 1;
        self.weight = self.weight.saturating_sub(node.weight);
        Some((node.key, node.value))
    }

    /// Inserts or replaces a value directly in the pinned core.
    pub fn put_pinned(&mut self, key: K, value: Arc<V>) {
        let value_weight = (self.weigh)(&value);
        if self.pinned.contains_key(&key) {
            let old = self.pinned.insert(key, value).expect("present");
            let old_weight = (self.weigh)(&old);
            self.weight = self.weight.saturating_sub(old_weight).saturating_add(value_weight);
            return;
        }
        if let Some(index) = self.map.remove(&key) {
            let node = self.nodes[index].take().expect("indexed node");
            self.unlink(index, node.prev, node.next);
            self.free.push(index);
            self.entries -= 1;
            self.weight = self.weight.saturating_sub(node.weight);
        }
        self.pinned.insert(key, value);
        self.entries += 1;
        self.weight = self.weight.saturating_add(value_weight);
    }

    /// Looks a key up and moves an unpinned hit to the MRU end.
    pub fn get(&mut self, key: &K) -> Option<Arc<V>> {
        if let Some(value) = self.pinned.get(key) {
            return Some(Arc::clone(value));
        }
        let index = *self.map.get(key)?;
        let value = {
            let node = self.nodes[index].as_ref()?;
            Arc::clone(&node.value)
        };
        self.move_front(index);
        Some(value)
    }

    /// Looks a key up without touching its place in the LRU.
    pub fn peek(&self, key: &K) -> Option<Arc<V>> {
        if let Some(value) = self.pinned.get(key) {
            return Some(Arc::clone(value));
        }
        let index = *self.map.get(key)?;
        self.nodes[index].as_ref().map(|node| Arc::clone(&node.value))
    }

    /// Moves an unpinned hit to the MRU end; false when the key is absent.
    pub fn touch(&mut self, key: &K) -> bool {
        if self.pinned.contains_key(key) {
            return true;
        }
        let Some(&index) = self.map.get(key) else { return false };
        self.move_front(index);
        true
    }

    /// Inserts or replaces a value and returns anything evicted to make room.
    pub fn put(&mut self, key: K, value: Arc<V>) -> Vec<Arc<V>> {
        let value_weight = (self.weigh)(&value);
        if let Some(slot) = self.pinned.get_mut(&key) {
            let old_weight = (self.weigh)(slot);
            *slot = value;
            self.weight = self.weight.saturating_sub(old_weight).saturating_add(value_weight);
            return Vec::new();
        }
        if let Some(&index) = self.map.get(&key) {
            let old_weight = {
                let node = self.nodes[index].as_mut().expect("indexed node");
                let old = node.weight;
                node.value = value;
                node.weight = value_weight;
                old
            };
            self.weight = self.weight.saturating_sub(old_weight).saturating_add(value_weight);
            self.move_front(index);
        } else {
            let index = self.alloc(Node {
                key: key.clone(),
                value,
                prev: None,
                next: self.head,
                weight: value_weight,
            });
            self.map.insert(key, index);
            if let Some(head) = self.head {
                self.nodes[head].as_mut().expect("head").prev = Some(index);
            } else {
                self.tail = Some(index);
            }
            self.head = Some(index);
            self.entries += 1;
            self.weight = self.weight.saturating_add(value_weight);
        }
        self.evict_to_fit()
    }

    /// Removes a key, pinned or not.
    pub fn remove(&mut self, key: &K) -> Option<Arc<V>> {
        if let Some(value) = self.pinned.remove(key) {
            let weight = (self.weigh)(&value);
            self.weight = self.weight.saturating_sub(weight);
            self.entries -= 1;
            return Some(value);
        }
        let index = self.map.remove(key)?;
        let node = self.nodes[index].take().expect("indexed node");
        self.unlink(index, node.prev, node.next);
        self.free.push(index);
        self.entries -= 1;
        self.weight = self.weight.saturating_sub(node.weight);
        Some(node.value)
    }

    /// Pins a key: its entry is protected from eviction until [`Self::unpin`].
    pub fn pin(&mut self, key: &K) -> bool {
        if self.pinned.contains_key(key) {
            return true;
        }
        let Some(index) = self.map.remove(key) else { return false };
        let node = self.nodes[index].take().expect("indexed node");
        self.unlink(index, node.prev, node.next);
        self.free.push(index);
        self.entries -= 1;
        self.weight = self.weight.saturating_sub(node.weight);
        self.pinned.insert(node.key, node.value);
        self.entries += 1;
        self.weight = self.weight.saturating_add(node.weight);
        true
    }

    /// Unpins a key into the MRU end and returns anything evicted for room.
    pub fn unpin(&mut self, key: &K) -> Vec<Arc<V>> {
        let Some(value) = self.pinned.remove(key) else { return Vec::new() };
        let value_weight = (self.weigh)(&value);
        self.weight = self.weight.saturating_sub(value_weight);
        self.entries -= 1;
        self.put(key.clone(), value)
    }

    fn alloc(&mut self, node: Node<K, V>) -> usize {
        if let Some(index) = self.free.pop() {
            self.nodes[index] = Some(node);
            index
        } else {
            self.nodes.push(Some(node));
            self.nodes.len() - 1
        }
    }

    fn unlink(&mut self, index: usize, prev: Option<usize>, next: Option<usize>) {
        match prev {
            Some(p) => self.nodes[p].as_mut().expect("prev").next = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.nodes[n].as_mut().expect("next").prev = prev,
            None => self.tail = prev,
        }
        let _ = index;
    }

    fn move_front(&mut self, index: usize) {
        if self.head == Some(index) {
            return;
        }
        let (prev, next) = {
            let node = self.nodes[index].as_ref().expect("indexed node");
            (node.prev, node.next)
        };
        self.unlink(index, prev, next);
        let node = self.nodes[index].as_mut().expect("indexed node");
        node.prev = None;
        node.next = self.head;
        if let Some(head) = self.head {
            self.nodes[head].as_mut().expect("head").prev = Some(index);
        } else {
            self.tail = Some(index);
        }
        self.head = Some(index);
    }

    fn over_limit(&self) -> bool {
        self.entries > self.max_entries || (self.max_weight != 0 && self.weight > self.max_weight)
    }

    fn evict_to_fit(&mut self) -> Vec<Arc<V>> {
        let mut evicted = Vec::new();
        while self.over_limit() {
            let Some(index) = self.tail else { break };
            let node = self.nodes[index].take().expect("tail node");
            self.unlink(index, node.prev, node.next);
            self.map.remove(&node.key);
            self.free.push(index);
            self.entries -= 1;
            self.weight = self.weight.saturating_sub(node.weight);
            evicted.push(node.value);
        }
        evicted
    }
}

/// A pinned-core resident PSO cache: an O(1) LRU [`ResidentCache`] whose
/// pinned core never leaves until unpinned, for host pipelines that are
/// expensive to make again.
pub struct ResidentPsoCache<K, V> {
    cache: ResidentCache<K, V>,
}

impl<K: Eq + Hash + Clone, V> ResidentPsoCache<K, V> {
    pub fn new(max_entries: usize, max_weight: usize, weigh: fn(&V) -> usize) -> Self {
        Self { cache: ResidentCache::new(max_entries, max_weight, weigh) }
    }

    pub fn len(&self) -> usize {
        self.cache.len()
    }

    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }

    pub fn weight(&self) -> usize {
        self.cache.weight()
    }

    pub fn pinned_len(&self) -> usize {
        self.cache.pinned_len()
    }

    pub fn contains(&self, key: &K) -> bool {
        self.cache.contains(key)
    }

    pub fn is_pinned(&self, key: &K) -> bool {
        self.cache.is_pinned(key)
    }

    /// Touches an entry and returns it (a pinned hit stays in the core).
    pub fn get(&mut self, key: &K) -> Option<Arc<V>> {
        self.cache.get(key)
    }

    /// Looks a key up without touching its place in the LRU.
    pub fn peek(&self, key: &K) -> Option<Arc<V>> {
        self.cache.peek(key)
    }

    /// Moves an unpinned hit to the MRU end; false when the key is absent.
    pub fn touch(&mut self, key: &K) -> bool {
        self.cache.touch(key)
    }

    /// Inserts or replaces an unpinned entry, returning LRU evictions.
    pub fn put(&mut self, key: K, value: Arc<V>) -> Vec<Arc<V>> {
        self.cache.put(key, value)
    }

    /// Inserts or replaces an entry in the pinned core.
    pub fn put_pinned(&mut self, key: K, value: Arc<V>) {
        self.cache.put_pinned(key, value);
    }

    /// Moves an unpinned entry into the pinned core.
    pub fn pin(&mut self, key: &K) -> bool {
        self.cache.pin(key)
    }

    /// Moves a pinned entry back to the MRU end, returning LRU evictions.
    pub fn unpin(&mut self, key: &K) -> Vec<Arc<V>> {
        self.cache.unpin(key)
    }

    /// Removes an entry, pinned or not.
    pub fn remove(&mut self, key: &K) -> Option<Arc<V>> {
        self.cache.remove(key)
    }

    /// Removes and returns the least recently used unpinned entry.
    pub fn pop_lru(&mut self) -> Option<(K, Arc<V>)> {
        self.cache.pop_lru()
    }

    /// Looks at the least recently used unpinned entry without removing it.
    pub fn peek_lru(&self) -> Option<(K, Arc<V>)> {
        self.cache.peek_lru()
    }
}

/// Values waiting for in-flight GPU submissions to finish before release.
pub struct RetireQueue<T> {
    pending: VecDeque<(u64, T)>,
}

impl<T> Default for RetireQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> RetireQueue<T> {
    pub fn new() -> Self {
        Self { pending: VecDeque::new() }
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Queues `value` until every submission up to `submitted_at` finished.
    pub fn push(&mut self, submitted_at: u64, value: T) {
        self.pending.push_back((submitted_at, value));
    }

    /// Removes and returns every value whose submissions are finished.
    pub fn drain(&mut self, finished: u64) -> Vec<T> {
        let mut done = Vec::new();
        while self.pending.front().is_some_and(|(at, _)| *at <= finished) {
            done.extend(self.pending.pop_front().map(|(_, value)| value));
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_touch_orders_eviction_in_constant_steps() {
        let mut cache: ResidentCache<u32, u32> = ResidentCache::new(3, 0, |_| 0);
        assert!(cache.put(1, Arc::new(10)).is_empty());
        assert!(cache.put(2, Arc::new(20)).is_empty());
        assert!(cache.put(3, Arc::new(30)).is_empty());
        assert_eq!(cache.get(&1).as_deref(), Some(&10));
        let evicted = cache.put(4, Arc::new(40));
        assert_eq!(evicted.len(), 1);
        assert_eq!(*evicted[0], 20, "least recently used entry leaves");
        assert!(cache.get(&2).is_none());
        assert_eq!(cache.get(&1).as_deref(), Some(&10));
        assert_eq!(cache.get(&3).as_deref(), Some(&30));
        assert_eq!(cache.get(&4).as_deref(), Some(&40));
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn peek_reads_without_reordering_and_touch_moves_to_the_mru_end() {
        let mut cache: ResidentCache<u32, u32> = ResidentCache::new(3, 0, |_| 0);
        cache.put(1, Arc::new(10));
        cache.put(2, Arc::new(20));
        assert_eq!(cache.peek(&1).as_deref(), Some(&10));
        assert_eq!(cache.peek_lru().map(|(k, _)| k), Some(1), "peek leaves order alone");
        assert!(cache.touch(&1));
        assert_eq!(cache.peek_lru().map(|(k, _)| k), Some(2));
        assert!(!cache.touch(&9));
        assert!(cache.peek(&9).is_none());
    }

    #[test]
    fn pinned_core_is_never_evicted_and_returns_to_mru_when_unpinned() {
        let mut cache: ResidentCache<u32, u32> = ResidentCache::new(2, 0, |_| 0);
        cache.put(1, Arc::new(10));
        cache.put(2, Arc::new(20));
        assert!(cache.pin(&1));
        assert_eq!(cache.pinned_len(), 1);
        let evicted = cache.put(3, Arc::new(30));
        assert_eq!(evicted.len(), 1);
        assert_eq!(*evicted[0], 20);
        assert_eq!(cache.get(&1).as_deref(), Some(&10), "pinned survives");
        assert_eq!(cache.get(&3).as_deref(), Some(&30));
        let evicted = cache.unpin(&1);
        assert!(evicted.is_empty(), "two unpinned entries fit the entry limit");
        assert_eq!(cache.pinned_len(), 0);
        // The unpinned entry returns as MRU: the next insert evicts 3, not 1.
        let evicted = cache.put(4, Arc::new(40));
        assert_eq!(evicted.len(), 1);
        assert_eq!(*evicted[0], 30);
        assert_eq!(cache.get(&1).as_deref(), Some(&10));
    }

    #[test]
    fn weight_limit_bounds_byte_sized_entries() {
        let mut cache: ResidentCache<u32, Vec<u8>> = ResidentCache::new(64, 100, |v| v.len());
        cache.put(1, Arc::new(vec![0; 60]));
        assert!(cache.put(2, Arc::new(vec![0; 30])).is_empty());
        let evicted = cache.put(3, Arc::new(vec![0; 50]));
        assert_eq!(evicted.len(), 1);
        assert_eq!(evicted[0].len(), 60);
        assert!(cache.weight() <= 100);
        assert_eq!(cache.get(&2).map(|v| v.len()), Some(30));
        assert_eq!(cache.get(&3).map(|v| v.len()), Some(50));
    }

    #[test]
    fn pso_cache_pops_lru_without_touching_the_pinned_core() {
        let mut cache: ResidentPsoCache<u32, u32> = ResidentPsoCache::new(3, 0, |_| 0);
        cache.put(1, Arc::new(10));
        cache.put(2, Arc::new(20));
        cache.put_pinned(3, Arc::new(30));
        assert!(cache.is_pinned(&3));
        assert!(cache.contains(&1));
        assert_eq!(cache.pinned_len(), 1);
        assert_eq!(cache.len(), 3);
        // Touching 1 makes 2 the LRU; the pinned 3 is never the LRU.
        assert_eq!(cache.get(&1).as_deref(), Some(&10));
        assert_eq!(cache.peek_lru().map(|(k, v)| (k, *v)), Some((2, 20)));
        assert_eq!(cache.pop_lru().map(|(k, v)| (k, *v)), Some((2, 20)));
        assert_eq!(cache.pop_lru().map(|(k, v)| (k, *v)), Some((1, 10)));
        assert!(cache.pop_lru().is_none(), "the pinned core stays");
        assert_eq!(cache.get(&3).as_deref(), Some(&30));
        assert_eq!(cache.remove(&3).as_deref(), Some(&30));
        assert!(cache.is_empty());
    }

    #[test]
    fn pso_cache_pinning_an_existing_entry_keeps_it_out_of_eviction() {
        let mut cache: ResidentPsoCache<u32, u32> = ResidentPsoCache::new(2, 0, |_| 0);
        cache.put(1, Arc::new(10));
        cache.put(2, Arc::new(20));
        assert!(cache.pin(&1));
        assert!(cache.is_pinned(&1));
        let evicted = cache.put(3, Arc::new(30));
        assert_eq!(evicted.iter().map(|v| **v).collect::<Vec<_>>(), vec![20]);
        assert_eq!(cache.peek_lru().map(|(k, _)| k), Some(3));
        assert!(cache.unpin(&1).is_empty());
        assert!(!cache.is_pinned(&1));
        assert_eq!(cache.peek_lru().map(|(k, _)| k), Some(3), "unpinned entry returns as MRU");
    }

    #[test]
    fn retire_queue_drains_only_finished_submissions() {
        let mut queue = RetireQueue::new();
        queue.push(5, "a");
        queue.push(7, "b");
        queue.push(9, "c");
        assert_eq!(queue.len(), 3);
        assert!(queue.drain(4).is_empty());
        assert_eq!(queue.drain(7), vec!["a", "b"]);
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.drain(9), vec!["c"]);
        assert!(queue.is_empty());
    }
}
