// SPDX-License-Identifier: GPL-3.0-or-later

//! 16-shard memory-mapped packfile store (`pack-00.bin` .. `pack-0f.bin`).
//!
//! Replaces tens of thousands of loose NTFS files with 16 append-only,
//! self-describing packfiles keyed by the low nibble of the 32-byte key.
//! On Windows, reads hit read-only `CreateFileMappingW` / `MapViewOfFile`
//! views with zero syscalls; bytes appended since the last remap are served
//! via positional `seek_read` until the next `flush()` or remap threshold.
//!
//! Record format (crash-safe, no separate index file to desync):
//! - File header (48 bytes): `BWPKSH01` (8B) | version=1 (4B) | shard_id (4B) | scope (32B)
//! - Record header (48 bytes): magic (`BWPR` live / `BWPT` tombstone, 4B) |
//!   key (32B) | payload_len (4B) | blake3_prefix (8B)
//! - Payload: `payload_len` bytes (0 for tombstones)
//!
//! A torn trailing record left by a hard kill is truncated logically at open
//! (subsequent appends seek to the last verified boundary).

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::hash::{BuildHasherDefault, Hasher};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::packfile::{MAX_PAYLOAD_LEN, ReadOutcome};

/// Number of packfile shards (`pack-00.bin` .. `pack-0f.bin`).
pub const SHARD_COUNT: usize = 16;

const FILE_MAGIC: &[u8; 8] = b"BWPKSH01";
const FORMAT_VERSION: u32 = 1;
const FILE_HEADER_LEN: u64 = 8 + 4 + 4 + 32; // 48 bytes

const LIVE_MAGIC: u32 = u32::from_le_bytes(*b"BWPR");
const TOMBSTONE_MAGIC: u32 = u32::from_le_bytes(*b"BWPT");
const RECORD_HEADER_LEN: usize = 4 + 32 + 4 + 8; // 48 bytes

/// Remap after this many appended bytes so long cold runs still benefit from mmap.
const REMAP_THRESHOLD_BYTES: u64 = 4 << 20;

#[derive(Default)]
struct KeyHasher(u64);

impl Hasher for KeyHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        if bytes.len() >= 8 {
            self.0 = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        } else {
            for &b in bytes {
                self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
}

type ShardIndex = HashMap<[u8; 32], EntryLoc, BuildHasherDefault<KeyHasher>>;

#[derive(Clone, Copy, Debug)]
struct EntryLoc {
    payload_offset: u64,
    payload_len: u32,
    tag: [u8; 8],
}

/// Summary statistics across all 16 shards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShardedPackStats {
    pub shards_present: usize,
    pub live_entries: usize,
    pub tombstones: usize,
    pub data_bytes: u64,
    pub mapped_bytes: u64,
}

#[cfg(windows)]
struct MappedView {
    ptr: *const u8,
    len: usize,
    mapping: windows_sys::Win32::Foundation::HANDLE,
    _file: File,
}

// SAFETY: the mapping is strictly read-only over an append-only file; its
// pointer remains valid until UnmapViewOfFile runs in Drop.
#[cfg(windows)]
unsafe impl Send for MappedView {}
#[cfg(windows)]
unsafe impl Sync for MappedView {}

#[cfg(windows)]
impl MappedView {
    fn open(path: &Path, len: u64) -> io::Result<Option<Self>> {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{
            CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY,
        };

        if len <= FILE_HEADER_LEN || len > usize::MAX as u64 {
            return Ok(None);
        }
        let file = OpenOptions::new()
            .read(true)
            .share_mode(1 | 2 | 4) // FILE_SHARE_READ | WRITE | DELETE
            .open(path)?;
        let actual_len = file.metadata()?.len();
        let map_len = actual_len.min(len);
        if map_len <= FILE_HEADER_LEN {
            return Ok(None);
        }
        // SAFETY: valid open file handle, read-only mapping of exact size.
        let mapping = unsafe {
            CreateFileMappingW(
                file.as_raw_handle(),
                std::ptr::null(),
                PAGE_READONLY,
                (map_len >> 32) as u32,
                (map_len & 0xffff_ffff) as u32,
                std::ptr::null(),
            )
        };
        if mapping.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: valid mapping handle, read-only view covering map_len bytes.
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, map_len as usize) };
        if view.Value.is_null() {
            let err = io::Error::last_os_error();
            unsafe { CloseHandle(mapping) };
            return Err(err);
        }
        Ok(Some(Self {
            ptr: view.Value.cast::<u8>(),
            len: map_len as usize,
            mapping,
            _file: file,
        }))
    }

    #[inline]
    fn slice(&self, offset: u64, len: usize) -> Option<&[u8]> {
        let start = usize::try_from(offset).ok()?;
        let end = start.checked_add(len)?;
        if end > self.len {
            return None;
        }
        // SAFETY: range verified inside the live read-only mapped view.
        Some(unsafe { std::slice::from_raw_parts(self.ptr.add(start), len) })
    }
}

#[cfg(windows)]
impl Drop for MappedView {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Memory::{MEMORY_MAPPED_VIEW_ADDRESS, UnmapViewOfFile};
        // SAFETY: handles created by MapViewOfFile / CreateFileMappingW in open().
        unsafe {
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.ptr as *mut std::ffi::c_void,
            });
            CloseHandle(self.mapping);
        }
    }
}

#[cfg(not(windows))]
struct MappedView {
    len: usize,
}

#[cfg(not(windows))]
impl MappedView {
    fn open(_path: &Path, _len: u64) -> io::Result<Option<Self>> {
        Ok(None)
    }

    #[inline]
    fn slice(&self, _offset: u64, _len: usize) -> Option<&[u8]> {
        None
    }
}

struct ShardWriter {
    file: File,
    end: u64,
    bytes_since_remap: u64,
    dirty: bool,
}

struct Shard {
    path: PathBuf,
    shard_id: u32,
    scope: [u8; 32],
    index: RwLock<ShardIndex>,
    view: RwLock<Option<Arc<MappedView>>>,
    reader: RwLock<Option<File>>,
    writer: Mutex<Option<ShardWriter>>,
    valid_end: AtomicU64,
    tombstones: AtomicU64,
}

impl Shard {
    fn open(dir: &Path, shard_id: u32, scope: [u8; 32]) -> io::Result<Self> {
        let path = dir.join(format!("pack-{shard_id:02x}.bin"));
        let mut index = ShardIndex::default();
        let mut valid_end = 0u64;
        let mut tombstones = 0u64;
        let mut view = None;
        let mut reader = None;

        if path.exists() {
            let file = open_read_shared(&path)?;
            let file_len = file.metadata()?.len();
            if file_len >= FILE_HEADER_LEN {
                let mut hdr = [0u8; FILE_HEADER_LEN as usize];
                read_exact_at(&file, &mut hdr, 0)?;
                if &hdr[..8] != FILE_MAGIC
                    || u32::from_le_bytes(hdr[8..12].try_into().unwrap()) != FORMAT_VERSION
                    || u32::from_le_bytes(hdr[12..16].try_into().unwrap()) != shard_id
                    || hdr[16..48] != scope
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("packfile shard {} header mismatch", path.display()),
                    ));
                }
                let mut pos = FILE_HEADER_LEN;
                let mut rec_hdr = [0u8; RECORD_HEADER_LEN];
                while pos + RECORD_HEADER_LEN as u64 <= file_len {
                    if read_exact_at(&file, &mut rec_hdr, pos).is_err() {
                        break;
                    }
                    let magic = u32::from_le_bytes(rec_hdr[0..4].try_into().unwrap());
                    if magic != LIVE_MAGIC && magic != TOMBSTONE_MAGIC {
                        break;
                    }
                    let key: [u8; 32] = rec_hdr[4..36].try_into().unwrap();
                    let payload_len = u32::from_le_bytes(rec_hdr[36..40].try_into().unwrap());
                    let tag: [u8; 8] = rec_hdr[40..48].try_into().unwrap();
                    if magic == TOMBSTONE_MAGIC && payload_len != 0 {
                        break;
                    }
                    if payload_len as usize > MAX_PAYLOAD_LEN {
                        break;
                    }
                    let payload_offset = pos + RECORD_HEADER_LEN as u64;
                    let Some(next) = payload_offset.checked_add(u64::from(payload_len)) else {
                        break;
                    };
                    if next > file_len {
                        break;
                    }
                    if magic == TOMBSTONE_MAGIC {
                        if index.remove(&key).is_some() {
                            tombstones += 1;
                        }
                    } else {
                        index.insert(
                            key,
                            EntryLoc {
                                payload_offset,
                                payload_len,
                                tag,
                            },
                        );
                    }
                    pos = next;
                }
                valid_end = pos;
                view = MappedView::open(&path, valid_end).ok().flatten().map(Arc::new);
                reader = Some(file);
            }
        }

        Ok(Self {
            path,
            shard_id,
            scope,
            index: RwLock::new(index),
            view: RwLock::new(view),
            reader: RwLock::new(reader),
            writer: Mutex::new(None),
            valid_end: AtomicU64::new(valid_end),
            tombstones: AtomicU64::new(tombstones),
        })
    }

    fn contains(&self, key: &[u8; 32]) -> bool {
        self.index
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(key)
    }

    fn get_bounded(&self, key: &[u8; 32], max_len: usize) -> ReadOutcome {
        let loc = match self
            .index
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .copied()
        {
            Some(loc) => loc,
            None => return ReadOutcome::Miss,
        };
        let len = loc.payload_len as usize;
        if len > max_len {
            return ReadOutcome::Miss;
        }
        // Fast path: zero-syscall read from mapped view.
        let view = self
            .view
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(view) = view {
            if let Some(bytes) = view.slice(loc.payload_offset, len) {
                return if record_tag(key, len as u32, bytes) == loc.tag {
                    ReadOutcome::Hit(bytes.to_vec())
                } else {
                    ReadOutcome::Corrupt
                };
            }
        }
        // Fallback path for records appended after the last remap.
        let mut buf = Vec::new();
        if buf.try_reserve_exact(len).is_err() {
            return ReadOutcome::Corrupt;
        }
        buf.resize(len, 0);
        let read_ok = {
            let guard = self.reader.read().unwrap_or_else(|e| e.into_inner());
            if let Some(file) = guard.as_ref() {
                read_exact_at(file, &mut buf, loc.payload_offset).is_ok()
            } else {
                false
            }
        };
        if !read_ok {
            let Ok(file) = open_read_shared(&self.path) else {
                return ReadOutcome::Corrupt;
            };
            if read_exact_at(&file, &mut buf, loc.payload_offset).is_err() {
                return ReadOutcome::Corrupt;
            }
            *self.reader.write().unwrap_or_else(|e| e.into_inner()) = Some(file);
        }
        if record_tag(key, len as u32, &buf) == loc.tag {
            ReadOutcome::Hit(buf)
        } else {
            ReadOutcome::Corrupt
        }
    }

    fn ensure_writer<'a>(&self, slot: &'a mut Option<ShardWriter>) -> io::Result<&'a mut ShardWriter> {
        if slot.is_none() {
            if let Some(parent) = self.path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = open_rw_shared(&self.path)?;
            let len = file.metadata()?.len();
            let valid = self.valid_end.load(Ordering::Acquire);
            let end = if len < FILE_HEADER_LEN || valid == 0 {
                let mut hdr = [0u8; FILE_HEADER_LEN as usize];
                hdr[..8].copy_from_slice(FILE_MAGIC);
                hdr[8..12].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
                hdr[12..16].copy_from_slice(&self.shard_id.to_le_bytes());
                hdr[16..48].copy_from_slice(&self.scope);
                file.seek(SeekFrom::Start(0))?;
                file.write_all(&hdr)?;
                // Drop any open mapping before truncating on Windows (error 1224).
                *self.view.write().unwrap_or_else(|e| e.into_inner()) = None;
                let _ = file.set_len(FILE_HEADER_LEN);
                file.sync_data()?;
                self.valid_end.store(FILE_HEADER_LEN, Ordering::Release);
                FILE_HEADER_LEN
            } else {
                // Truncate any torn trailing bytes left by a previous crash.
                // On Windows, clear our own mapped view first so set_len succeeds.
                if len > valid {
                    *self.view.write().unwrap_or_else(|e| e.into_inner()) = None;
                    file.set_len(valid)?;
                }
                valid
            };
            if self.reader.read().unwrap_or_else(|e| e.into_inner()).is_none()
                && let Ok(r) = open_read_shared(&self.path)
            {
                *self.reader.write().unwrap_or_else(|e| e.into_inner()) = Some(r);
            }
            *slot = Some(ShardWriter {
                file,
                end,
                bytes_since_remap: 0,
                dirty: false,
            });
        }
        Ok(slot.as_mut().unwrap())
    }

    fn put(&self, key: [u8; 32], payload: &[u8], replace: bool) -> io::Result<bool> {
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "packfile payload exceeds MAX_PAYLOAD_LEN",
            ));
        }
        if !replace && self.contains(&key) {
            return Ok(false);
        }
        let mut slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if !replace && self.contains(&key) {
            return Ok(false);
        }
        let writer = self.ensure_writer(&mut slot)?;
        let len = payload.len() as u32;
        let tag = record_tag(&key, len, payload);
        let mut hdr = [0u8; RECORD_HEADER_LEN];
        hdr[0..4].copy_from_slice(&LIVE_MAGIC.to_le_bytes());
        hdr[4..36].copy_from_slice(&key);
        hdr[36..40].copy_from_slice(&len.to_le_bytes());
        hdr[40..48].copy_from_slice(&tag);

        let payload_offset = writer.end + RECORD_HEADER_LEN as u64;
        writer.file.seek(SeekFrom::Start(writer.end))?;
        writer.file.write_all(&hdr)?;
        writer.file.write_all(payload)?;
        let new_end = payload_offset + u64::from(len);
        writer.end = new_end;
        writer.bytes_since_remap += RECORD_HEADER_LEN as u64 + u64::from(len);
        writer.dirty = true;
        self.valid_end.store(new_end, Ordering::Release);
        self.index.write().unwrap_or_else(|e| e.into_inner()).insert(
            key,
            EntryLoc {
                payload_offset,
                payload_len: len,
                tag,
            },
        );
        if writer.bytes_since_remap >= REMAP_THRESHOLD_BYTES {
            let _ = writer.file.flush();
            writer.bytes_since_remap = 0;
            self.refresh_view(new_end);
        }
        Ok(true)
    }

    fn delete(&self, key: [u8; 32]) -> io::Result<()> {
        if !self.contains(&key) {
            return Ok(());
        }
        let mut slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        if !self.contains(&key) {
            return Ok(());
        }
        let writer = self.ensure_writer(&mut slot)?;
        let tag = record_tag(&key, 0, &[]);
        let mut hdr = [0u8; RECORD_HEADER_LEN];
        hdr[0..4].copy_from_slice(&TOMBSTONE_MAGIC.to_le_bytes());
        hdr[4..36].copy_from_slice(&key);
        hdr[36..40].copy_from_slice(&0u32.to_le_bytes());
        hdr[40..48].copy_from_slice(&tag);
        writer.file.seek(SeekFrom::Start(writer.end))?;
        writer.file.write_all(&hdr)?;
        let new_end = writer.end + RECORD_HEADER_LEN as u64;
        writer.end = new_end;
        writer.dirty = true;
        self.valid_end.store(new_end, Ordering::Release);
        if self
            .index
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key)
            .is_some()
        {
            self.tombstones.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    fn flush(&self) -> io::Result<()> {
        let mut slot = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        let Some(writer) = slot.as_mut() else {
            return Ok(());
        };
        if !writer.dirty {
            return Ok(());
        }
        writer.file.flush()?;
        writer.file.sync_data()?;
        writer.dirty = false;
        writer.bytes_since_remap = 0;
        let end = writer.end;
        drop(slot);
        self.refresh_view(end);
        Ok(())
    }

    fn refresh_view(&self, len: u64) {
        if let Ok(Some(view)) = MappedView::open(&self.path, len) {
            *self.view.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(view));
        }
    }
}

/// 16-shard memory-mapped packfile store under `<dir>/pack-00.bin` .. `pack-0f.bin`.
pub struct ShardedPackStore {
    dir: PathBuf,
    shards: [Shard; SHARD_COUNT],
}

impl ShardedPackStore {
    /// Opens (creating directory as needed) all 16 shards under `dir`.
    pub fn open(dir: &Path, scope: [u8; 32]) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let mut shards = Vec::with_capacity(SHARD_COUNT);
        for id in 0..SHARD_COUNT {
            shards.push(Shard::open(dir, id as u32, scope)?);
        }
        let shards: [Shard; SHARD_COUNT] = shards
            .try_into()
            .unwrap_or_else(|_| unreachable!("exactly SHARD_COUNT shards"));
        Ok(Self {
            dir: dir.to_path_buf(),
            shards,
        })
    }

    #[inline]
    fn shard_for(&self, key: &[u8; 32]) -> &Shard {
        &self.shards[usize::from(key[0] & 0x0f)]
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    #[inline]
    pub fn contains(&self, key: &[u8; 32]) -> bool {
        self.shard_for(key).contains(key)
    }

    #[inline]
    pub fn get(&self, key: &[u8; 32]) -> ReadOutcome {
        self.shard_for(key).get_bounded(key, MAX_PAYLOAD_LEN)
    }

    #[inline]
    pub fn get_bounded(&self, key: &[u8; 32], max_len: usize) -> ReadOutcome {
        self.shard_for(key).get_bounded(key, max_len)
    }

    pub fn put(&self, key: [u8; 32], payload: &[u8], replace: bool) -> io::Result<bool> {
        self.shard_for(&key).put(key, payload, replace)
    }

    pub fn delete(&self, key: [u8; 32]) -> io::Result<()> {
        self.shard_for(&key).delete(key)
    }

    pub fn flush(&self) -> io::Result<()> {
        let mut first_err = None;
        for shard in &self.shards {
            if let Err(e) = shard.flush()
                && first_err.is_none()
            {
                first_err = Some(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    pub fn stats(&self) -> ShardedPackStats {
        let mut out = ShardedPackStats::default();
        for shard in &self.shards {
            let end = shard.valid_end.load(Ordering::Relaxed);
            if end >= FILE_HEADER_LEN {
                out.shards_present += 1;
                out.data_bytes += end;
            }
            out.live_entries += shard
                .index
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .len();
            out.tombstones += shard.tombstones.load(Ordering::Relaxed) as usize;
            if let Some(v) = shard.view.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
                out.mapped_bytes += v.len as u64;
            }
        }
        out
    }
}

#[inline]
fn record_tag(key: &[u8; 32], len: u32, payload: &[u8]) -> [u8; 8] {
    let mut h = blake3::Hasher::new();
    h.update(key);
    h.update(&len.to_le_bytes());
    h.update(payload);
    let digest = h.finalize();
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest.as_bytes()[..8]);
    out
}

#[cfg(windows)]
fn open_read_shared(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    OpenOptions::new().read(true).share_mode(1 | 2 | 4).open(path)
}

#[cfg(not(windows))]
fn open_read_shared(path: &Path) -> io::Result<File> {
    File::open(path)
}

#[cfg(windows)]
fn open_rw_shared(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(1 | 2 | 4)
        .open(path)
}

#[cfg(not(windows))]
fn open_rw_shared(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

#[cfg(windows)]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_read(buf, offset)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short read from packfile shard",
            ));
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(not(windows))]
fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    while !buf.is_empty() {
        let n = file.read_at(buf, offset)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short read from packfile shard",
            ));
        }
        buf = &mut buf[n..];
        offset += n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "bwcompat-sharded-pack-{label}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn key_in_shard(shard: u8, n: u64) -> [u8; 32] {
        let mut k = [0u8; 32];
        k[0] = shard;
        k[1..9].copy_from_slice(&n.to_le_bytes());
        k
    }

    #[test]
    fn stores_reads_replaces_deletes_and_maps_all_16_shards() {
        let dir = TempDir::new("basic");
        let scope = *blake3::hash(b"test-scope").as_bytes();
        let store = ShardedPackStore::open(&dir.0, scope).unwrap();
        for s in 0..SHARD_COUNT as u8 {
            let key = key_in_shard(s, 1);
            let payload = format!("payload-shard-{s}");
            assert!(store.put(key, payload.as_bytes(), false).unwrap());
            assert!(!store.put(key, b"ignored", false).unwrap());
            assert_eq!(store.get(&key), ReadOutcome::Hit(payload.into_bytes()));
        }
        store.flush().unwrap();
        for s in 0..SHARD_COUNT as u8 {
            assert!(dir.0.join(format!("pack-{s:02x}.bin")).is_file());
        }
        let stats = store.stats();
        assert_eq!(stats.shards_present, SHARD_COUNT);
        assert_eq!(stats.live_entries, SHARD_COUNT);
        #[cfg(windows)]
        assert!(stats.mapped_bytes > 0, "expected mapped read views on Windows");

        // Replace and delete across reopen.
        let k0 = key_in_shard(0, 1);
        let k1 = key_in_shard(1, 1);
        assert!(store.put(k0, b"replaced", true).unwrap());
        store.delete(k1).unwrap();
        assert!(!store.contains(&k1));
        store.flush().unwrap();
        drop(store);

        let reopened = ShardedPackStore::open(&dir.0, scope).unwrap();
        assert_eq!(reopened.get(&k0), ReadOutcome::Hit(b"replaced".to_vec()));
        assert_eq!(reopened.get(&k1), ReadOutcome::Miss);
        assert_eq!(reopened.get_bounded(&k0, 4), ReadOutcome::Miss);
        assert_eq!(reopened.get_bounded(&k0, 8), ReadOutcome::Hit(b"replaced".to_vec()));
        assert_eq!(reopened.stats().live_entries, SHARD_COUNT - 1);
    }

    #[test]
    fn torn_tail_corrupt_payload_and_scope_mismatch_are_safe() {
        let dir = TempDir::new("recovery");
        let scope = *blake3::hash(b"scope-a").as_bytes();
        let store = ShardedPackStore::open(&dir.0, scope).unwrap();
        let k = key_in_shard(3, 42);
        store.put(k, b"good-value", true).unwrap();
        store.flush().unwrap();
        drop(store);

        // Append torn bytes simulating a crash mid-write.
        let shard_path = dir.0.join("pack-03.bin");
        let mut f = OpenOptions::new().append(true).open(&shard_path).unwrap();
        f.write_all(b"BWPRtruncated").unwrap();
        drop(f);

        let reopened = ShardedPackStore::open(&dir.0, scope).unwrap();
        assert_eq!(reopened.get(&k), ReadOutcome::Hit(b"good-value".to_vec()));
        // Appending after recovery truncates the torn tail cleanly.
        let k2 = key_in_shard(3, 43);
        reopened.put(k2, b"after-crash", true).unwrap();
        reopened.flush().unwrap();
        drop(reopened);

        let again = ShardedPackStore::open(&dir.0, scope).unwrap();
        assert_eq!(again.get(&k2), ReadOutcome::Hit(b"after-crash".to_vec()));
        drop(again);

        // Scope mismatch rejected.
        let wrong_scope = *blake3::hash(b"scope-b").as_bytes();
        assert!(ShardedPackStore::open(&dir.0, wrong_scope).is_err());

        // Flip one payload byte -> Corrupt.
        let mut raw = fs::read(&shard_path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xff;
        fs::write(&shard_path, raw).unwrap();
        let corrupt = ShardedPackStore::open(&dir.0, scope).unwrap();
        assert_eq!(corrupt.get(&k2), ReadOutcome::Corrupt);
    }

    #[test]
    fn concurrent_readers_and_writers_agree() {
        let dir = TempDir::new("concurrent");
        let scope = *blake3::hash(b"concurrent").as_bytes();
        let store = Arc::new(ShardedPackStore::open(&dir.0, scope).unwrap());
        let mut handles = Vec::new();
        for t in 0..4u64 {
            let s = Arc::clone(&store);
            handles.push(std::thread::spawn(move || {
                for i in 0..64u64 {
                    let key = key_in_shard((t * 3 + i) as u8 & 0x0f, t * 1000 + i);
                    let val = format!("{t}-{i}-data").into_bytes();
                    s.put(key, &val, true).unwrap();
                    assert_eq!(s.get(&key), ReadOutcome::Hit(val));
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        store.flush().unwrap();
        assert_eq!(store.stats().live_entries, 256);
    }
}
