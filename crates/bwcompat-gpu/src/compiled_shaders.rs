//! Shaders compiled by the layer itself ([`crate::host::compile`]), kept on
//! disk between runs.
//!
//! Each entry is keyed by the adapter and its user-mode driver version
//! ([`crate::pipeline::blobs::driver`]), the compile target, the entry point
//! and the source. A driver that changed never reads the earlier entries; a
//! changed source never serves old bytecode. The folder sits beside the
//! translated shaders in the cache (`shaders/compiled`).
//!
//! An entry is a small header of ours (magic, length and content digest)
//! and the bytecode. A short, corrupt or mismatched entry is taken as
//! absent and compiled again. Without a cache folder, or without the host's
//! adapter, nothing is read or written and every shader compiles as before.
//!
//! The module also records when the last real compile finished, so the F9
//! overlay can tell when a shader compile fell inside its measured window.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use bwcompat_pipeline::{Cache, CacheKey};

const TAG: &str = "bwcompat-compiled-shader";
const VERSION: u32 = 1;
const MAGIC: [u8; 4] = *b"BWC1";
const HEADER: usize = 4 + 8 + 32;

static CACHE: OnceLock<Cache> = OnceLock::new();
static LAST_COMPILE: Mutex<Option<Instant>> = Mutex::new(None);

/// Keeps compiled shaders of ours in `dir` from now on (16-shard mmap packfile).
pub fn use_cache(dir: PathBuf) {
    match Cache::open_packed(dir) {
        Ok(cache) => {
            let _ = CACHE.set(cache);
        }
        Err(error) => tracing::warn!(
            %error,
            "compiled shader cache: cannot be opened, every shader of ours compiles afresh"
        ),
    }
}

/// A cache and the key of one compiled shader.
pub(crate) type Slot = (Cache, CacheKey);

/// The cache slot for a shader of `source`, compiled at `target` from
/// `entry`, or `None` when there is no cache or the adapter is not known.
pub(crate) fn slot(source: &str, entry: &[u8], target: &[u8]) -> Option<Slot> {
    let cache = CACHE.get()?.clone();
    // The driver identity comes from the live host device. Before it is
    // published (and in unit tests) nothing is cached.
    crate::host::host()?;
    let driver = crate::pipeline::blobs::driver();
    if driver.vendor == 0 && driver.device == 0 {
        return None;
    }
    Some((cache, key_for(&driver.identity(), source, entry, target)))
}

fn key_for(driver: &[u8; 16], source: &str, entry: &[u8], target: &[u8]) -> CacheKey {
    CacheKey::for_version_parts(TAG, VERSION, &[driver, target, &[0], entry, &[0], source.as_bytes()])
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    *CacheKey::for_version("bwcompat-compiled-shader-blob", 1, bytes).as_bytes()
}

fn encode(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER + bytes.len());
    out.extend_from_slice(&MAGIC);
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(&digest(bytes));
    out.extend_from_slice(bytes);
    out
}

fn decode(frame: &[u8]) -> Option<Vec<u8>> {
    let header = frame.get(..HEADER)?;
    if header[..4] != MAGIC {
        return None;
    }
    let len = u64::from_le_bytes(header[4..12].try_into().ok()?) as usize;
    let data = frame.get(HEADER..)?;
    if data.len() != len || header[12..HEADER] != digest(data) {
        return None;
    }
    Some(data.to_vec())
}

/// The bytecode kept in `slot`, if a whole entry is there.
pub(crate) fn read((cache, key): &Slot) -> Option<Vec<u8>> {
    let frame = cache.read(key)?;
    decode(&frame)
}

/// Keeps `bytes` in `slot`; a failed write leaves the compiled shader usable.
pub(crate) fn write((cache, key): &Slot, bytes: &[u8]) {
    if let Err(error) = cache.store(key, &encode(bytes)) {
        tracing::debug!(%error, "compiled shader cache: entry not written");
    }
}

/// Notes a real compiler run that took `time`.
pub(crate) fn note_compile(_time: Duration) {
    if let Ok(mut last) = LAST_COMPILE.lock() {
        *last = Some(Instant::now());
    }
}

/// When the last real shader compile of ours finished, if any.
pub(crate) fn last_compile() -> Option<Instant> {
    LAST_COMPILE.lock().ok().and_then(|last| *last)
}


#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "bwcompat-compiled-shaders-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn entry_round_trips_and_damaged_entries_are_ignored() {
        let dir = fixture("round-trip");
        let cache = Cache::open(dir.join("compiled")).unwrap();
        let key = key_for(&[1; 16], "float4 main() : SV_Target { return 0; }", b"main", b"ps_5_1");
        let slot = (cache.clone(), key);
        assert!(read(&slot).is_none());
        let bytes = vec![0xde, 0xad, 0xbe, 0xef, 1, 2, 3];
        write(&slot, &bytes);
        assert_eq!(read(&slot), Some(bytes.clone()));
        // A flipped byte in the body, a shortened file and another magic are absent.
        let path = cache.path_for(&key);
        let mut frame = std::fs::read(&path).unwrap();
        *frame.last_mut().unwrap() ^= 0xff;
        std::fs::write(&path, &frame).unwrap();
        assert!(read(&slot).is_none());
        std::fs::write(&path, &encode(&bytes)[..HEADER + 2]).unwrap();
        assert!(read(&slot).is_none());
        let mut wrong = encode(&bytes);
        wrong[0] = b'X';
        std::fs::write(&path, &wrong).unwrap();
        assert!(read(&slot).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn keys_separate_driver_target_entry_and_source() {
        let base = key_for(&[1; 16], "src", b"main", b"cs_5_1");
        let other = [
            key_for(&[2; 16], "src", b"main", b"cs_5_1"),
            key_for(&[1; 16], "src2", b"main", b"cs_5_1"),
            key_for(&[1; 16], "src", b"main2", b"cs_5_1"),
            key_for(&[1; 16], "src", b"main", b"cs_5_0"),
        ];
        for key in other {
            assert_ne!(key, base);
        }
        assert_eq!(base, key_for(&[1; 16], "src", b"main", b"cs_5_1"));
    }
}
