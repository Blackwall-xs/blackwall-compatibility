//! Streams that were unpacked a short time ago, once more: turning the camera often asks for the same ones again (docs/PC_SYSTEM.md, "Files"). The
//! rules are those of Blackwall Compatibility's `crates/bwcompat-hle/src/modules/dstorage/inflate_cache.rs`, which has them from VODKA v0.7.7 (GPL-3.0-or-later):
//! sixteen parts, each with its own lock; what was asked for a second time is let go one round later than what was not; and all of it goes when the PC
//! has no memory for a read. `BWCOMPAT_INFLATE_CACHE_MB`: how much there is of it (0: none; not said: by the PC's memory).
use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use super::store::Key as Asked;

const PARTS: usize = 16;
const ENTRIES: usize = 4096;
/// Larger ones are not kept, and smaller ones are quicker unpacked than looked for.
const MOST: usize = 4 << 20;
const LEAST: usize = 4096;

/// Which one it is: the place in a file, or the packed bytes themselves by their sum, for others may lie there the next time; and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    File(Asked),
    Memory([u8; 32], u32),
}

impl Key {
    pub(super) fn of_memory(packed: &[u8], bytes: u32) -> Key {
        Key::Memory(*blake3::hash(packed).as_bytes(), bytes)
    }
}

#[derive(Default)]
struct Part {
    bytes: usize,
    order: VecDeque<Key>,
    /// What there is, and whether it was asked for since it was looked at last.
    kept: HashMap<Key, (Arc<Vec<u8>>, bool)>,
}

impl Part {
    fn get(&mut self, key: &Key) -> Option<Arc<Vec<u8>>> {
        let (bytes, again) = self.kept.get_mut(key)?;
        *again = true;
        Some(bytes.clone())
    }

    /// Borrow the allocation of the first cold entry that insertion would evict.
    /// Never scan for one, displace a second-chance entry, or recycle an in-flight hit.
    fn recycle(&mut self, key: &Key, bytes: usize, most: usize) -> Option<Vec<u8>> {
        if (self.bytes + bytes <= most && self.order.len() < ENTRIES) || self.kept.contains_key(key) {
            return None;
        }
        let old = *self.order.front()?;
        let Entry::Occupied(entry) = self.kept.entry(old) else { return None };
        let (v, again) = entry.get();
        if *again || v.capacity() != bytes || Arc::strong_count(v) != 1 {
            return None;
        }
        let (v, _) = entry.remove();
        self.order.pop_front();
        self.bytes -= bytes;
        let mut v = Arc::try_unwrap(v).ok()?;
        v.clear();
        Some(v)
    }

    /// Those that have to go for it, for the caller to free without the lock.
    fn put(&mut self, key: Key, bytes: Arc<Vec<u8>>, most: usize) -> Vec<Arc<Vec<u8>>> {
        // A short inflate still owns its entire allocation. Count that, including on reuse.
        let (mut gone, n) = (Vec::new(), bytes.capacity());
        // Two readers can miss concurrently. Release the losing buffer outside this lock too.
        let Entry::Vacant(place) = self.kept.entry(key) else { return vec![bytes] };
        place.insert((bytes, false));
        while self.bytes + n > most || self.order.len() >= ENTRIES {
            let Some(old) = self.order.pop_front() else { break };
            let Entry::Occupied(mut entry) = self.kept.entry(old) else { continue };
            if std::mem::take(&mut entry.get_mut().1) {
                self.order.push_back(old);
                continue;
            }
            let (old, _) = entry.remove();
            self.bytes -= old.capacity();
            gone.push(old);
        }
        self.order.push_back(key);
        self.bytes += n;
        gone
    }
}

pub(super) struct Warm {
    parts: [Mutex<Part>; PARTS],
    /// Bytes a part may have.
    most: usize,
    hits: AtomicU64,
    reused: AtomicU64,
    reuse: bool,
    pub(super) uninit: bool,
}

fn lock(part: &Mutex<Part>) -> std::sync::MutexGuard<'_, Part> {
    part.lock().unwrap_or_else(|e| e.into_inner())
}

/// MiB by how many GiB of memory the PC has.
fn mib(gib: Option<u64>) -> usize {
    match gib {
        Some(48..) => 768,
        Some(24..) => 256,
        Some(15..) => 192,
        _ => 0,
    }
}

fn gib() -> Option<u64> {
    let mut all = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a place of the right size.
    (unsafe { GlobalMemoryStatusEx(&mut all) } != 0).then_some(all.ullTotalPhys >> 30)
}

/// Cards under this size keep the working set while they are short of memory.
const SMALL_CARD_MIB: u64 = 14 << 10;
/// Hosts with more physical CPU cores than this skip the second in-memory copy.
const MANY_CORES: usize = 6;

/// Whether the second in-memory copy of unpacked zlib blocks is kept. The
/// request already wrote the unpacked bytes into the game's destination; this
/// working set kept a second copy for a later read. Hosts with more than six
/// physical CPU cores skip it, except a card under 14 GB VRAM while the card
/// is short of memory. `old` (`BWCOMPAT_INFLATE_CACHE_OLD=1`) forces the old
/// behavior on every host.
fn keeps_second_copy(old: bool, cores: usize, card_mib: u64, card_short: bool) -> bool {
    if old || cores <= MANY_CORES {
        return true;
    }
    card_mib > 0 && card_mib < SMALL_CARD_MIB && card_short
}

/// The working set in MiB kept now and the MiB the rule saves. `said`
/// (`BWCOMPAT_INFLATE_CACHE_MB`) is kept as asked.
fn selection_mb(said: Option<usize>, gib: Option<u64>, old: bool, cores: usize, card_mib: u64, card_short: bool) -> (usize, usize) {
    let asked = said.unwrap_or_else(|| mib(gib)).min(2048);
    if asked == 0 {
        return (0, 0);
    }
    if said.is_some() || keeps_second_copy(old, cores, card_mib, card_short) {
        (asked, 0)
    } else {
        (0, asked)
    }
}

impl Warm {
    /// As the player says, else by the PC's memory, and only where the host
    /// selection rule keeps the second copy of unpacked bytes.
    pub(super) fn asked() -> Warm {
        let said = std::env::var("BWCOMPAT_INFLATE_CACHE_MB").ok().and_then(|v| v.trim().parse::<usize>().ok());
        let old = super::reads::enabled("BWCOMPAT_INFLATE_CACHE_OLD");
        let (mib, saved_mib) = selection_mb(
            said,
            gib(),
            old,
            crate::engine::placement::physical_cores(),
            crate::render::card_memory() >> 20,
            crate::render::card_memory_short(),
        );
        let warm = Warm::new(mib << 20);
        tracing::info!(uninit = warm.uninit, reuse = warm.reuse, saved_mib, "files: {mib} MiB for streams unpacked a short time ago");
        warm
    }

    pub(super) fn new(bytes: usize) -> Warm {
        Warm {
            parts: Default::default(), most: bytes / PARTS, hits: AtomicU64::new(0), reused: AtomicU64::new(0),
            reuse: super::reads::enabled("BWCOMPAT_PC_INFLATE_REUSE"),
            uninit: super::reads::enabled("BWCOMPAT_PC_INFLATE_UNINIT"),
        }
    }

    /// Whether one so large is kept.
    pub(super) fn takes(&self, bytes: usize) -> bool {
        (LEAST..=MOST.min(self.most)).contains(&bytes)
    }

    fn part(&self, key: &Key) -> &Mutex<Part> {
        let mut hasher = std::hash::DefaultHasher::new();
        std::hash::Hash::hash(key, &mut hasher);
        &self.parts[(std::hash::Hasher::finish(&hasher) >> 60) as usize]
    }

    /// Puts it into `out`, and says how many bytes it has.
    pub(super) fn get(&self, key: &Key, out: &mut [u8]) -> Option<usize> {
        let bytes = lock(self.part(key)).get(key)?;
        out.get_mut(..bytes.len())?.copy_from_slice(&bytes);
        self.hits.fetch_add(1, Relaxed);
        Some(bytes.len())
    }

    /// Whether it is there.
    pub(super) fn has(&self, key: &Key) -> bool {
        lock(self.part(key)).kept.contains_key(key)
    }

    /// With BWCOMPAT_PC_INFLATE_UNINIT on, only reserve capacity. A recycled allocation
    /// is also empty, so zlib_uninit can initialize the same prefix in either case.
    pub(super) fn room(&self, key: &Key, bytes: usize) -> Option<Vec<u8>> {
        // No global free list or extra memory allowance. A damaged stream may evict one
        // cold entry, but no unverified bytes ever go back into the cache.
        let spare = if self.reuse {
            self.part(key).try_lock().ok().and_then(|mut part| part.recycle(key, bytes, self.most))
        } else {
            None
        };
        if spare.is_some() {
            self.reused.fetch_add(1, Relaxed);
        }
        let mut room = spare.unwrap_or_default();
        room.try_reserve_exact(bytes).ok()?;
        if !self.uninit {
            room.resize(bytes, 0);
        }
        Some(room)
    }

    pub(super) fn put(&self, key: Key, bytes: Vec<u8>) {
        if !self.takes(bytes.len()) || bytes.capacity() > self.most {
            return;
        }
        let bytes = Arc::new(bytes);
        let gone = lock(self.part(&key)).put(key, bytes, self.most);
        drop(gone);
    }

    /// The PC is short of memory: all of it goes. (What is being copied just now stays until that is done.)
    pub(super) fn let_go(&self) {
        for part in &self.parts {
            let gone = std::mem::take(&mut *lock(part));
            drop(gone);
        }
    }

    /// How often one was there, and how many bytes there are.
    pub(super) fn line(&self) -> String {
        let bytes: usize = self.parts.iter().map(|part| lock(part).bytes).sum();
        format!("{} streams unpacked before ({} MiB of them), {} buffers reused", self.hits.load(Relaxed), bytes >> 20, self.reused.swap(0, Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(i: u32) -> Key {
        Key::of_memory(&i.to_le_bytes(), 5000)
    }

    #[test]
    fn second_copy_is_skipped_on_many_cores_unless_a_small_card_is_short() {
        assert!(keeps_second_copy(false, 6, 24 << 10, false));
        assert!(!keeps_second_copy(false, 7, 24 << 10, false));
        assert!(!keeps_second_copy(false, 16, 14 << 10, true));
        assert!(!keeps_second_copy(false, 16, 8 << 10, false));
        assert!(!keeps_second_copy(false, 16, 0, true));
        assert!(keeps_second_copy(false, 16, 12 << 10, true));
        assert!(keeps_second_copy(false, 16, SMALL_CARD_MIB - 1, true));
        assert!(keeps_second_copy(true, 16, 24 << 10, false));
        assert_eq!(selection_mb(None, Some(32), false, 8, 24 << 10, false), (0, 256));
        assert_eq!(selection_mb(None, Some(32), false, 8, 12 << 10, true), (256, 0));
        assert_eq!(selection_mb(None, Some(32), false, 6, 24 << 10, false), (256, 0));
        assert_eq!(selection_mb(Some(128), Some(32), false, 8, 24 << 10, false), (128, 0));
        assert_eq!(selection_mb(None, Some(8), false, 8, 24 << 10, false), (0, 0));
        assert_eq!(selection_mb(None, Some(32), true, 8, 24 << 10, false), (256, 0));
    }

    #[test]
    fn as_much_as_the_pc_has_room_for() {
        assert_eq!([None, Some(8), Some(15), Some(23), Some(31), Some(47), Some(63)].map(mib), [0, 0, 192, 192, 256, 256, 768]);
        assert!(!Warm::new(0).takes(LEAST), "switched off");
        let warm = Warm::new(PARTS << 20);
        assert!(warm.takes(1 << 20) && !warm.takes((1 << 20) + 1) && !warm.takes(LEAST - 1));
        assert!(!Warm::new(2 << 30).takes(MOST + 1));
    }

    #[test]
    fn recycling_keeps_readers_immutable_and_obeys_pressure() {
        let mut warm = Warm::new(PARTS * LEAST);
        warm.reuse = true;
        warm.uninit = true;
        let k = key(1);
        let k2 = (2..).map(key).find(|candidate| std::ptr::eq(warm.part(candidate), warm.part(&k))).unwrap();
        let data = vec![7; LEAST];
        let original = data.as_ptr();
        warm.put(k, data);
        // Another reader populated the key after a miss. It must not evict itself.
        let duplicate = warm.room(&k, LEAST).unwrap();
        assert_ne!(duplicate.as_ptr(), original);
        assert!(warm.has(&k));
        let room = warm.room(&k2, LEAST).unwrap();
        assert!(room.is_empty() && room.as_ptr() == original);
        assert!(!warm.has(&k));
        assert_eq!(warm.reused.load(Relaxed), 1);
        warm.put(k, vec![8; LEAST]);
        let reading = lock(warm.part(&k)).get(&k).unwrap();
        let other = warm.room(&k2, LEAST).unwrap();
        assert_ne!(other.as_ptr(), reading.as_ptr());
        assert!(warm.has(&k));
        warm.let_go();
        assert!(!warm.has(&k));
        assert_eq!(reading.as_slice(), &[8; LEAST]);
        warm.uninit = false;
        assert_eq!(warm.room(&k, LEAST).unwrap(), vec![0; LEAST]);
    }

    #[test]
    fn short_streams_pay_for_their_allocation() {
        let mut part = Part::default();
        let mut short = vec![1; 8000];
        short.truncate(4000);
        assert!(part.put(key(1), Arc::new(short), 9000).is_empty());
        assert_eq!(part.bytes, 8000);
        assert_eq!(part.put(key(2), Arc::new(vec![2; 2000]), 9000).len(), 1);
        assert_eq!(part.bytes, 2000);
    }

    #[test]
    fn what_was_put_there_comes_back_until_it_goes() {
        let warm = Warm::new(PARTS << 20);
        let (bytes, mut out) = (vec![7u8; 5000], vec![0u8; 6000]);
        assert_eq!(warm.get(&key(1), &mut out), None);
        warm.put(key(1), bytes.clone());
        assert_eq!(warm.get(&key(1), &mut out), Some(5000));
        assert!(out[..5000] == bytes[..] && out[5000..] == [0; 1000] && warm.has(&key(1)));
        assert_eq!(warm.get(&key(1), &mut out[..100]), None, "no room for it");
        assert_ne!(Key::of_memory(&[1], 5000), Key::of_memory(&[1], 5001), "another size is another one");
        warm.let_go();
        assert!(!warm.has(&key(1)));
    }

    /// What is asked for again and again outlasts what comes by once.
    #[test]
    fn those_asked_for_twice_stay_longer() {
        let mut part = Part::default();
        let of = |n: usize| -> Arc<Vec<u8>> { Arc::new(vec![0u8; n]) };
        for i in 0..4 {
            assert!(part.put(key(i), of(100), 400).is_empty());
        }
        assert_eq!(part.put(key(3), of(100), 400).len(), 1, "it is there already, discard the duplicate outside the lock");
        part.get(&key(0));
        assert_eq!(part.put(key(4), of(100), 400).len(), 1);
        assert!(part.kept.contains_key(&key(0)) && !part.kept.contains_key(&key(1)) && part.bytes == 400);
        // One that takes the room of three.
        assert_eq!(part.put(key(5), of(300), 400).len(), 3);
        assert_eq!((part.bytes, part.order.len(), part.kept.len()), (400, 2, 2));
        // Many small ones: no more than so many.
        let mut part = Part::default();
        (0..ENTRIES as u32 + 10).for_each(|i| drop(part.put(key(i), of(1), 1 << 20)));
        assert_eq!((part.order.len(), part.kept.len(), part.bytes), (ENTRIES, ENTRIES, ENTRIES));
    }
}
