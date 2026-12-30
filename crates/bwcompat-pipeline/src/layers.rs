// SPDX-License-Identifier: GPL-3.0-or-later

//! Three-layer shader and pipeline cache keys (`LayerA`, `LayerB`, `LayerC`),
//! `CacheMode` (`Normal` / `RetranslateOnly`), and a persistent layer index
//! that maps original bytecode + canonical state back to existing driver blobs.
//!
//! - **Layer A** ([`LayerAKey`]): original guest bytecode container hash,
//!   variant tag, per-program rule digest, and post-FX strip flags. Stable
//!   across translator edits and executable rebuilds.
//! - **Layer B** ([`LayerBKey`]): Layer A plus translator identity (normalized
//!   translator sources, effective settings, wave width, diagnostics mode).
//! - **Layer C** ([`LayerCKey`]): pipeline kind, root signature digest, Layer B
//!   emitted DXIL digest(s), canonicalized graphics state digest, and driver
//!   identity. Two translator updates that emit identical DXIL produce the
//!   exact same Layer C key and reuse the driver blob with zero recompilation.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// How shader and pipeline caches behave across translator updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CacheMode {
    /// Normal warm/cold cache operation.
    #[default]
    Normal,
    /// Re-run Layer A -> Layer B translation while keeping and reusing
    /// existing on-disk Layer C driver blobs whenever possible.
    RetranslateOnly,
}

impl CacheMode {
    /// Parses `BWCOMPAT_CACHE_MODE` and `BWCOMPAT_RETRANSLATE_ONLY`.
    pub fn parse(cache_mode: Option<&str>, retranslate_only: Option<&str>) -> Self {
        if let Some(raw) = retranslate_only {
            let v = raw.trim();
            if v == "1"
                || v.eq_ignore_ascii_case("on")
                || v.eq_ignore_ascii_case("true")
                || v.eq_ignore_ascii_case("yes")
            {
                return Self::RetranslateOnly;
            }
        }
        if let Some(raw) = cache_mode {
            let v = raw.trim().to_ascii_lowercase().replace(['_', '-'], "");
            if v == "retranslateonly" || v == "retranslate" {
                return Self::RetranslateOnly;
            }
        }
        Self::Normal
    }

    /// Reads the process cache mode once from environment variables.
    pub fn current() -> Self {
        static MODE: OnceLock<CacheMode> = OnceLock::new();
        *MODE.get_or_init(|| {
            let mode = Self::parse(
                std::env::var("BWCOMPAT_CACHE_MODE").ok().as_deref(),
                std::env::var("BWCOMPAT_RETRANSLATE_ONLY").ok().as_deref(),
            );
            if mode == Self::RetranslateOnly {
                tracing::info!(
                    "shader/PSO cache mode: RetranslateOnly (reusing on-disk driver blobs where possible)"
                );
            }
            mode
        })
    }

    /// Whether the cache is running in `RetranslateOnly` mode.
    pub fn is_retranslate_only(self) -> bool {
        self == Self::RetranslateOnly
    }
}

/// Layer A key: original bytecode container + variant + rules + strip flags.
/// Independent of the translator source digest and executable hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerAKey([u8; 32]);

impl LayerAKey {
    pub fn compute(variant: &str, container: &[u8], rules: &[u8; 32], postfx_strips: [u8; 4]) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(b"BWLAYER-A1\0");
        h.update(&(variant.len() as u32).to_le_bytes());
        h.update(variant.as_bytes());
        h.update(rules);
        h.update(&postfx_strips);
        h.update(&(container.len() as u64).to_le_bytes());
        h.update(container);
        Self(*h.finalize().as_bytes())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn short(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out.copy_from_slice(&self.0[..16]);
        out
    }

    pub fn to_hex(&self) -> String {
        blake3::Hash::from_bytes(self.0).to_hex().to_string()
    }
}

/// Layer B key: Layer A combined with translator identity and host translation flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerBKey([u8; 32]);

impl LayerBKey {
    pub fn compute(
        layer_a: LayerAKey,
        translator_stamp: &[u8; 32],
        wave32: bool,
        diagnostics: bool,
    ) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(b"BWLAYER-B1\0");
        h.update(layer_a.as_bytes());
        h.update(translator_stamp);
        h.update(&[u8::from(wave32), u8::from(diagnostics)]);
        Self(*h.finalize().as_bytes())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        blake3::Hash::from_bytes(self.0).to_hex().to_string()
    }
}

/// Layer C key: driver pipeline blob identity keyed by kind, root signature,
/// emitted DXIL bytes (not translator version), canonical graphics state, and
/// adapter/driver identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LayerCKey([u8; 32]);

impl LayerCKey {
    pub fn compute(
        kind: &str,
        root_sig: &[u8],
        stage_dxil_hashes: &[[u8; 32]],
        canonical_state: &[u8; 32],
        driver_identity: &[u8; 16],
    ) -> Self {
        let mut h = blake3::Hasher::new();
        h.update(b"BWLAYER-C1\0");
        h.update(&(kind.len() as u32).to_le_bytes());
        h.update(kind.as_bytes());
        h.update(&(root_sig.len() as u64).to_le_bytes());
        h.update(root_sig);
        h.update(&(stage_dxil_hashes.len() as u32).to_le_bytes());
        for dxil_hash in stage_dxil_hashes {
            h.update(dxil_hash);
        }
        h.update(canonical_state);
        h.update(driver_identity);
        Self(*h.finalize().as_bytes())
    }

    /// Computes a canonical digest of a sequence of emitted DXIL byte slices.
    pub fn hash_dxil(dxil: &[u8]) -> [u8; 32] {
        *blake3::hash(dxil).as_bytes()
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn blob_name(&self) -> String {
        blake3::Hash::from_bytes(self.0).to_hex()[..32].to_owned()
    }

    pub fn short(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out.copy_from_slice(&self.0[..16]);
        out
    }
}

/// Complete 3-layer cache identity for one pipeline build.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContentBlobKey {
    pub layer_a: LayerAKey,
    pub layer_b: LayerBKey,
    pub layer_c: LayerCKey,
}

impl ContentBlobKey {
    /// Returns the 32-hex-digit driver blob name for Layer C.
    pub fn driver_blob_hex(&self) -> String {
        self.layer_c.blob_name()
    }

    /// Computes the translator-independent lookup key combining Layer A stage
    /// hashes, pipeline kind, and canonicalized graphics state.
    pub fn stable_signature(
        kind: &str,
        layer_a_stages: &[LayerAKey],
        canonical_state: &[u8; 32],
    ) -> [u8; 16] {
        let mut h = blake3::Hasher::new();
        h.update(b"BWSTABLE-1\0");
        h.update(&(kind.len() as u32).to_le_bytes());
        h.update(kind.as_bytes());
        h.update(&(layer_a_stages.len() as u32).to_le_bytes());
        for a in layer_a_stages {
            h.update(a.as_bytes());
        }
        h.update(canonical_state);
        let digest = h.finalize();
        let mut out = [0u8; 16];
        out.copy_from_slice(&digest.as_bytes()[..16]);
        out
    }
}

const LAYER_MAP_MAGIC: &[u8; 8] = b"BWLMAP01";
const LAYER_MAP_RECORD: usize = 33; // 1B tag + 16B key + 16B blob name
const TAG_PIPELINE: u8 = 1;
const TAG_STABLE: u8 = 2;

/// Persistent mapping from stable keys (title pipeline key or Layer-A +
/// canonical graphics state) to the last known Layer C driver blob name.
/// Enables `RetranslateOnly` mode to locate existing driver blobs even when
/// the translator identity changes.
pub struct LayerIndex {
    path: PathBuf,
    by_pipeline: Mutex<HashMap<[u8; 16], [u8; 16]>>,
    by_stable: Mutex<HashMap<[u8; 16], [u8; 16]>>,
    dirty: AtomicBool,
}

impl LayerIndex {
    /// Opens (or initializes empty) `layer-map-v1.bin` under `dir`.
    pub fn open(dir: &Path) -> Self {
        let path = dir.join("layer-map-v1.bin");
        let mut by_pipeline = HashMap::new();
        let mut by_stable = HashMap::new();
        if let Ok(bytes) = fs::read(&path) {
            if let Some((pipelines, stables)) = decode_layer_map(&bytes) {
                by_pipeline = pipelines;
                by_stable = stables;
            } else {
                tracing::debug!(path = %path.display(), "layer map: invalid or torn, starting fresh");
            }
        }
        Self {
            path,
            by_pipeline: Mutex::new(by_pipeline),
            by_stable: Mutex::new(by_stable),
            dirty: AtomicBool::new(false),
        }
    }

    pub fn record_pipeline(&self, pipeline_key: [u8; 16], blob_name: [u8; 16]) {
        let mut map = self.by_pipeline.lock().unwrap_or_else(|e| e.into_inner());
        if map.insert(pipeline_key, blob_name) != Some(blob_name) {
            self.dirty.store(true, Ordering::Release);
        }
    }

    pub fn record_stable(&self, stable_sig: [u8; 16], blob_name: [u8; 16]) {
        let mut map = self.by_stable.lock().unwrap_or_else(|e| e.into_inner());
        if map.insert(stable_sig, blob_name) != Some(blob_name) {
            self.dirty.store(true, Ordering::Release);
        }
    }

    pub fn lookup_pipeline(&self, pipeline_key: &[u8; 16]) -> Option<[u8; 16]> {
        self.by_pipeline
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(pipeline_key)
            .copied()
    }

    pub fn lookup_stable(&self, stable_sig: &[u8; 16]) -> Option<[u8; 16]> {
        self.by_stable
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(stable_sig)
            .copied()
    }

    pub fn flush(&self) -> io::Result<Option<usize>> {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(None);
        }
        let mut entries: Vec<(u8, [u8; 16], [u8; 16])> = Vec::new();
        {
            let map = self.by_pipeline.lock().unwrap_or_else(|e| e.into_inner());
            entries.extend(map.iter().map(|(&k, &v)| (TAG_PIPELINE, k, v)));
        }
        {
            let map = self.by_stable.lock().unwrap_or_else(|e| e.into_inner());
            entries.extend(map.iter().map(|(&k, &v)| (TAG_STABLE, k, v)));
        }
        entries.sort_unstable();
        let count = entries.len();
        let mut buf = Vec::with_capacity(LAYER_MAP_MAGIC.len() + count * LAYER_MAP_RECORD + blake3::OUT_LEN);
        buf.extend_from_slice(LAYER_MAP_MAGIC);
        for (tag, k, v) in entries {
            buf.push(tag);
            buf.extend_from_slice(&k);
            buf.extend_from_slice(&v);
        }
        let digest = blake3::hash(&buf);
        buf.extend_from_slice(digest.as_bytes());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension(format!("{}.tmp", std::process::id()));
        let result = (|| -> io::Result<()> {
            let mut file = File::create(&tmp)?;
            file.write_all(&buf)?;
            file.sync_data()?;
            drop(file);
            fs::rename(&tmp, &self.path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
            self.dirty.store(true, Ordering::Release);
            result?;
        }
        Ok(Some(count))
    }

    pub fn len(&self) -> (usize, usize) {
        let p = self.by_pipeline.lock().unwrap_or_else(|e| e.into_inner()).len();
        let s = self.by_stable.lock().unwrap_or_else(|e| e.into_inner()).len();
        (p, s)
    }
}

fn decode_layer_map(bytes: &[u8]) -> Option<(HashMap<[u8; 16], [u8; 16]>, HashMap<[u8; 16], [u8; 16]>)> {
    let (body, digest) = bytes.split_last_chunk::<{ blake3::OUT_LEN }>()?;
    let (magic, payload) = body.split_first_chunk::<8>()?;
    if magic != LAYER_MAP_MAGIC || blake3::hash(body).as_bytes() != digest {
        return None;
    }
    let (records, tail) = payload.as_chunks::<LAYER_MAP_RECORD>();
    if !tail.is_empty() {
        return None;
    }
    let mut pipelines = HashMap::new();
    let mut stables = HashMap::new();
    for rec in records {
        let tag = rec[0];
        let k: [u8; 16] = rec[1..17].try_into().ok()?;
        let v: [u8; 16] = rec[17..33].try_into().ok()?;
        match tag {
            TAG_PIPELINE => {
                pipelines.insert(k, v);
            }
            TAG_STABLE => {
                stables.insert(k, v);
            }
            _ => return None,
        }
    }
    Some((pipelines, stables))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_mode_parses_env_switches() {
        assert_eq!(CacheMode::parse(None, None), CacheMode::Normal);
        assert_eq!(CacheMode::parse(Some("normal"), None), CacheMode::Normal);
        assert_eq!(CacheMode::parse(Some("retranslate-only"), None), CacheMode::RetranslateOnly);
        assert_eq!(CacheMode::parse(Some("Retranslate_Only"), None), CacheMode::RetranslateOnly);
        assert_eq!(CacheMode::parse(Some("retranslateonly"), None), CacheMode::RetranslateOnly);
        assert_eq!(CacheMode::parse(None, Some("1")), CacheMode::RetranslateOnly);
        assert_eq!(CacheMode::parse(None, Some("true")), CacheMode::RetranslateOnly);
        assert_eq!(CacheMode::parse(None, Some("0")), CacheMode::Normal);
    }

    #[test]
    fn three_layers_isolate_translator_dxil_and_state() {
        let rules = [3u8; 32];
        let a1 = LayerAKey::compute("shader.dxil", b"guest-bytecode", &rules, [0; 4]);
        let a2 = LayerAKey::compute("shader.dxil", b"guest-bytecode", &rules, [0; 4]);
        let a_strip = LayerAKey::compute("shader.dxil", b"guest-bytecode", &rules, [1, 0, 0, 0]);
        assert_eq!(a1, a2);
        assert_ne!(a1, a_strip);

        let b1 = LayerBKey::compute(a1, &[1u8; 32], true, false);
        let b2 = LayerBKey::compute(a1, &[2u8; 32], true, false);
        assert_ne!(b1, b2, "translator update changes Layer B without changing Layer A");

        let dxil_hash = LayerCKey::hash_dxil(b"identical-dxil");
        let c1 = LayerCKey::compute("graphics", b"root", &[dxil_hash], &[5u8; 32], &[9u8; 16]);
        let c2 = LayerCKey::compute("graphics", b"root", &[dxil_hash], &[5u8; 32], &[9u8; 16]);
        let c_state = LayerCKey::compute("graphics", b"root", &[dxil_hash], &[6u8; 32], &[9u8; 16]);
        let c_dxil = LayerCKey::compute(
            "graphics",
            b"root",
            &[LayerCKey::hash_dxil(b"different-dxil")],
            &[5u8; 32],
            &[9u8; 16],
        );
        assert_eq!(c1, c2, "identical emitted DXIL reuses Layer C across translator updates");
        assert_ne!(c1, c_state);
        assert_ne!(c1, c_dxil);
        assert_eq!(c1.blob_name().len(), 32);

        let s1 = ContentBlobKey::stable_signature("graphics", &[a1], &[5u8; 32]);
        let s2 = ContentBlobKey::stable_signature("graphics", &[a2], &[5u8; 32]);
        assert_eq!(s1, s2);
    }

    #[test]
    fn layer_index_round_trips_and_rejects_corruption() {
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("bwcompat-layermap-{}-{nonce}", std::process::id()));
        let idx = LayerIndex::open(&dir);
        assert_eq!(idx.flush().unwrap(), None);
        idx.record_pipeline([1; 16], [10; 16]);
        idx.record_stable([2; 16], [20; 16]);
        assert_eq!(idx.flush().unwrap(), Some(2));
        assert_eq!(idx.flush().unwrap(), None);

        let reopened = LayerIndex::open(&dir);
        assert_eq!(reopened.lookup_pipeline(&[1; 16]), Some([10; 16]));
        assert_eq!(reopened.lookup_stable(&[2; 16]), Some([20; 16]));
        assert_eq!(reopened.len(), (1, 1));

        let mut raw = fs::read(dir.join("layer-map-v1.bin")).unwrap();
        raw[10] ^= 0xff;
        fs::write(dir.join("layer-map-v1.bin"), raw).unwrap();
        let recovered = LayerIndex::open(&dir);
        assert_eq!(recovered.len(), (0, 0));
        let _ = fs::remove_dir_all(dir);
    }
}
