//! The warm manifest: for each title pipeline made in an earlier run of the
//! same build, the name of its blob on disk (`super::blobs::name`), so that a
//! start after the first passes over a pipeline made only for its blob
//! (`super::make`, `Pending::make`) without translating its shaders or
//! describing its host pipeline (`HostPipeline::new`) to learn that name.
//!
//! Ported from upstream (`gamingwithhomie69/upstream` `pipeline/manifest.rs`,
//! GPL-3.0-or-later) and adapted to VODKA's shader-cache identity and runtime
//! switches. Per-identity storage adapted from wh0am-i
//! (skuza-oss/vodka#1314).
//!
//! A blob's name is a hash of the host description, which follows from the
//! title pipeline's key only for one build of everything between them: the
//! executable (translator, root signatures, the host's description of the
//! state), the translation's settings ([`translation_settings`]), the
//! screen effects left out (`crate::shader_cache::postfx_asked`), the
//! shader replacements, the static samplers' places (`super::samplers`), the
//! host's D3D12 runtime and the environment's switches. The file holds a hash
//! of all of them ([`Parts`]); each identity has its own file and its header
//! must still match. A name with this run's own sampler places is never
//! kept ([`note`]). A pipeline passed over by the manifest still has its blob
//! checked on disk (`super::blobs::on_disk`), so a missing or deleted blob is
//! made as before.
//!
//! Each `warm-manifest-v2-<identity>.bin` beside the blobs holds [`MAGIC`], the
//! identity (32 bytes), then records in strictly increasing key order. Each
//! record pairs a 16-byte title pipeline key with a 16-byte blob name. The
//! final 32 bytes are the BLAKE3 digest of the header and all records. A
//! damaged manifest is discarded in full because even an incorrect name can
//! refer to a usable blob for a different pipeline. When entries change,
//! `super::blobs::save_created` publishes the whole file by atomic rename.
//!
//! `BWCOMPAT_WARM_MANIFEST` (read as `bwcompat_core::switch::word_in` reads a word):
//! unset, empty, `1`, `on`, `true` or `yes` on; `0`, `off`, `false` or `no`
//! off; `verify` makes each pipeline the manifest would pass over anyway and
//! warns of an entry whose name differs. Any other value warns and is on.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};

use bwcompat_shader::emit::Strips;

#[allow(dead_code)]
const FILE_PREFIX: &str = "warm-manifest-v2-";
const FILE_PREFIX_V3: &str = "warm-manifest-v3-";
/// Keep a few configurations across upgrades without accumulating a file per executable forever.
const KEEP_MANIFESTS: usize = 8;
const MAGIC: &[u8; 8] = b"VICMAN02";
const MAGIC_V3: &[u8; 8] = b"VICMAN03";
/// The first of the identity's parts: a change of the format or of what a
/// name follows from changes it.
#[allow(dead_code)]
const VERSION: &[u8] = b"warm-manifest-v2";
const VERSION_V3: &[u8] = b"warm-manifest-v3";
const IDENTITY: usize = 32;
const HEADER: usize = MAGIC.len() + IDENTITY;
const RECORD: usize = 32;

/// Variables of these names change nothing a blob's name follows from:
/// runtime knobs, logging, UI/presentation toggles, stall and crash
/// diagnostics, and this switch itself.
const RUNTIME_ONLY: &[&str] = &[
    // Profile storage is independent of pipeline descriptions. The actual
    // post-processing settings are hashed separately in identity_now.
    "BWCOMPAT_DATA_DIR",
    "BWCOMPAT_UPLOAD_ARENA_SHARED",
    "BWCOMPAT_UPLOAD_ARENA_AHEAD",
    "BWCOMPAT_HEAP_GROW_ONE",
    "BWCOMPAT_PC_HEAPS_QUICK",
    "BWCOMPAT_UPLOAD_HEAP_RETAIN",
    "BWCOMPAT_HOST_RAM_FLOOR_MB",
    "BWCOMPAT_ASYNC_RESIDENT",
    "BWCOMPAT_MIPS_READ_POOL",
    "BWCOMPAT_ADAPTIVE_MIP_LIMITS",
    "BWCOMPAT_TEXTURE_ALLOC_INFO_CACHE",
    "BWCOMPAT_TEXTURE_AT_CACHE",
    "BWCOMPAT_TEXHEAP_FAST_SEARCH",
    "BWCOMPAT_TEXHEAP_AHEAD",
    "BWCOMPAT_CARD_HEAP_MB",
    "BWCOMPAT_TEX_BLOCK_MB",
    "BWCOMPAT_RECORD_PRIORITY",
    "BWCOMPAT_TITLE_PRIORITY_MAX",
    "BWCOMPAT_CORES",
    "BWCOMPAT_JOB_CORES",
    "BWCOMPAT_AUDIO_CORES",
    "BWCOMPAT_AUDIO_LOGICAL_CAP",
    "BWCOMPAT_AUDIO_MMCSS",
    "BWCOMPAT_AUDIO_TIMING",
    "BWCOMPAT_MIXER_CADENCE",
    "BWCOMPAT_THIN_PRIORITY",
    "BWCOMPAT_THIN_CORES",
    "BWCOMPAT_THIN_THREADS",
    "BWCOMPAT_THIN_EARLY_PRIORITY",
    "BWCOMPAT_THIN_LARGEST_FIRST",
    "BWCOMPAT_THIN_STREAM_YIELD",
    "BWCOMPAT_THIN_TRACE_MS",
    "BWCOMPAT_THIN_QUANTUM",
    "BWCOMPAT_THIN_BACKLOG",
    // The indirect clamp is compiled at run time (indirect.rs), not a title pipeline blob.
    "BWCOMPAT_INDIRECT_HEADROOM",
    "BWCOMPAT_CULL_TRACE",
    "BWCOMPAT_PSO_BIND_TRACE_US",
    "BWCOMPAT_PSO_PREBIND",
    "BWCOMPAT_PSO_PREBIND_DRAW",
    "BWCOMPAT_BG_ECORES",
    // When the device is made, not which one (`host::make_device_ahead`).
    "BWCOMPAT_DEVICE_AHEAD",
    "BWCOMPAT_PIPELINE_BANNER",
    // Scheduling and input switches do not change a PSO (hodenbaer #1201).
    "BWCOMPAT_PIPELINE_WORKERS",
    "BWCOMPAT_PIPELINE_RECOVERY",
    // How a submission is split for the queue (`host::sendprep`).
    "BWCOMPAT_SEND_AS_PREPARED",
    "BWCOMPAT_SEND_AS_PREPARED_PARTS",
    "BWCOMPAT_SEND_AS_PREPARED_MIN_WEIGHT",
    "BWCOMPAT_DEFER_CLOSE",
    "VODKA_BATCH_DETILE",
    "BWCOMPAT_SYNC_LOG",
    "BWCOMPAT_NV_COMPILER_PRIO",
    "BWCOMPAT_LAZY_PIPELINES",
    "BWCOMPAT_LAZY_DRAWN_REPLAY",
    "BWCOMPAT_CUT_PSO_PRELOAD",
    "BWCOMPAT_WARM_SIBLINGS",
    // The same keys and descriptions, found instead of made again (`super::repeats`).
    "BWCOMPAT_CREATE_REPEATS",
    "BWCOMPAT_IN_WORLD_PIPELINE_WORKERS",
    "BWCOMPAT_HITCH_MS",
    "BWCOMPAT_RR_PREWARM_SR",
    "BWCOMPAT_RR_FRESH_FRAMES",
    "BWCOMPAT_KEEP_MIN_FREE_MB",
    "BWCOMPAT_BUDGET_ZERO_AT_CLOSE",
    "BWCOMPAT_T4_P78_BUILDS",
    "BWCOMPAT_W4_MEMO_V2",
    "BWCOMPAT_W4_STAGE_ELIDE",
    "BWCOMPAT_W4_PLACED_SRV_CACHE",
    "BWCOMPAT_W4_GUEST_READ_FAST",
    "BWCOMPAT_W4_STATS",
    "BWCOMPAT_OPT_RT_PREBUILD_MEMO",
    "BWCOMPAT_OPT_RT_KEPT_PLACE",
    "BWCOMPAT_OPT_RT_LIVE_LEAN",
    "BWCOMPAT_OPT_RT_NO_POSITIONS",
    "BWCOMPAT_OPT_RT_ONE_READ",
    "BWCOMPAT_OPT_RT_SAID_LOCAL",
    "BWCOMPAT_SMT_POLICY",
    "BWCOMPAT_LARGE_PAGES",
    "BWCOMPAT_BURST_PROMOTE",
    "BWCOMPAT_SUBMIT_PRELUDE_MERGE",
    "BWCOMPAT_NR_GUARDRAILS",
    "BWCOMPAT_NR_FORCE",
    "BWCOMPAT_NEURAL_RENDERING",
    "BWCOMPAT_NR_AHEAD",
    "BWCOMPAT_LOD2_GUARD",
    "BWCOMPAT_RT_BATCH_COPIES",
    "BWCOMPAT_RT_PARALLEL",
    "BWCOMPAT_MIP_HEAP_INDEX",
    "BWCOMPAT_DSTORAGE_PREFETCH",
    "BWCOMPAT_EARLY_SENDS_SIGNAL",
    "BWCOMPAT_SMOOTH_FRAME_PACING",
    "BWCOMPAT_SUBMIT_AHEAD_SEND_AS_PREPARED",
    "BWCOMPAT_SUBMIT_AHEAD_PREWAIT",
    "BWCOMPAT_LATE_MOST",
    // Our own passes, compiled earlier.
    "BWCOMPAT_RT_COMPILE_AHEAD",
    "BWCOMPAT_INFLATE_CACHE_MB",
    "BWCOMPAT_INFLATE_CACHE_OLD",
    "BWCOMPAT_KEEP_GRAPHICS_PIPELINES",
    "BWCOMPAT_DRIVER_CACHE_TRIM",
    "BWCOMPAT_TILES_AFTER_COPIES", "BWCOMPAT_COMPILER_GUARD",
    // Resource placement and which thread records the same command lists.
    "BWCOMPAT_SHADOW_SLABS", "BWCOMPAT_COPY_SLAB", "BWCOMPAT_DEFER_LISTS", "BWCOMPAT_ALLOCATOR_RESETS",
    "BWCOMPAT_KEPT_MIPS_MB",
    "BWCOMPAT_QUAD_PREWARM",
    "BWCOMPAT_QUAD_VARIANT_WAIT",
    "BWCOMPAT_PIPELINE_WAIT_MS",
    "BWCOMPAT_LASTING_WAIT_S",
    "BWCOMPAT_PIPELINE_HOLD_PRIORITY",
    "BWCOMPAT_WORKER_STACK_MB",
    "BWCOMPAT_LOG",
    "BWCOMPAT_LOG_FILE",
    "BWCOMPAT_CARD_TIMES", "BWCOMPAT_CARD_TIMES_KINDS", "BWCOMPAT_CARD_TIMES_SLOW", "BWCOMPAT_CARD_AWAKE",
    // Private recording paths, sample position and pacing have no effect
    // on translated title shaders or the pipeline descriptions they use.
    "BWCOMPAT_CAPTURE",
    "BWCOMPAT_CAPTURE_FULLRES",
    "BWCOMPAT_CAPTURE_WORLD",
    "BWCOMPAT_CAPTURE_WORLD_EVERY",
    "BWCOMPAT_CAPTURE_FRAMES",
    "BWCOMPAT_REPLAY_CAPTURE",
    "BWCOMPAT_REPLAY_AFTER",
    "BWCOMPAT_REPLAY_LIVE",
    "BWCOMPAT_REPLAY_UNPACED",
    "BWCOMPAT_TABLE_REPLAY_CAPTURE",
    "BWCOMPAT_TABLE_REPLAY_AFTER",
    "BWCOMPAT_TRACY_FINE",
    "BWCOMPAT_TRACY_WAIT",
    "BWCOMPAT_WARM_MANIFEST",
    "BWCOMPAT_CACHE_MODE",
    "BWCOMPAT_RETRANSLATE_ONLY",
    // Linked stages from the disk are the bytes the translator gives.
    "BWCOMPAT_LINK_CACHE",
    "BWCOMPAT_STALL_S",
    "BWCOMPAT_STACKS",
    "BWCOMPAT_TITLE_WATCHDOG",
    "BWCOMPAT_NODE_LOCK_PAIR",
    "BWCOMPAT_SUBMIT_AHEAD",
    "BWCOMPAT_RAW_SHADOWS",
    "BWCOMPAT_RR_RAW",
    "BWCOMPAT_RR_RAW_TITLE",
    "BWCOMPAT_RR_RAW_KEEP",
    "BWCOMPAT_RR_RAW_GUIDES",
    "BWCOMPAT_RR_RAW_SPECMV",
    "BWCOMPAT_RR_RAW_WORDS",
    "BWCOMPAT_RR_RAW_GLASS_ALBEDO",
    "BWCOMPAT_SUN_LEAF_SHADOWS",
    "BWCOMPAT_HIDE_PIPELINE_BANNER",
    "BWCOMPAT_GAME_LANGUAGE",
    "BWCOMPAT_WEATHER_FIX",
    "BWCOMPAT_WEATHER_LOCK_LIMIT",
    "BWCOMPAT_RAIN_FIX",
    // Three switches in a table of the title's (`apps/bwcompat`, `gi_ultra`); no shader changes.
    "BWCOMPAT_FULL_REFLECTIONS",
    "BWCOMPAT_VSYNC",
    "BWCOMPAT_NO_TEARING",
    "BWCOMPAT_PERF_OVERLAY",
    "BWCOMPAT_PANEL_SCALE",
    "BWCOMPAT_HUD_PLACEMENT",
    "BWCOMPAT_PERF_MINI",
    "BWCOMPAT_PANEL_CORNER",
    "BWCOMPAT_PANEL_SMALL_DETAIL",
    "BWCOMPAT_HDR_PAPER_WHITE",
    "BWCOMPAT_HDR_MAX_NITS",
    "BWCOMPAT_HDR_REFRESH",
    "BWCOMPAT_OVERLAY_THEME",
    "BWCOMPAT_DLSS_PRESET",
    "BWCOMPAT_XESS_FG",
    "BWCOMPAT_XESS_ALLOW_TEARING",
    // Frame pacing and memory reporting do not change pipeline descriptions.
    "BWCOMPAT_FRAME_RATE",
    "BWCOMPAT_MEM_LOG",
    // Input and prompts. Keep these exact so an unrelated new switch
    // still participates in the identity by default.
    "BWCOMPAT_MOUSE_RAW_RECLAIM",
    "BWCOMPAT_MOUSE_RAW_THREAD",
    "BWCOMPAT_TRUEKEYS",
    "BWCOMPAT_INPUT_SCRIPT",
    "BWCOMPAT_KEYS_ON_EVENT",
    "BWCOMPAT_PROMPTS",
    "BWCOMPAT_MNK_BINDINGS",
    "BWCOMPAT_DS_TRIGGERS",
    "BWCOMPAT_DS_TRIGGER_STRENGTH",
    "BWCOMPAT_DS_TRIGGER_RUMBLE",
    "BWCOMPAT_DS_HAPTICS",
    "BWCOMPAT_DS_BT_WAIT_OPT",
    "BWCOMPAT_DS_LIGHTBAR",
    "BWCOMPAT_DS_TOUCHPAD",
    "BWCOMPAT_DS_SDL",
    // Store entitlements, the DirectStorage cap and queue/thread layout.
    "BWCOMPAT_OWNED",
    "BWCOMPAT_DSTORAGE_CACHE_GB",
    "BWCOMPAT_DSTORAGE_PRIORITY",
    "BWCOMPAT_INFLATE_STATS",
    "BWCOMPAT_ARENA_KEEP",
    "BWCOMPAT_SUBRENDER_WORKERS",
    "BWCOMPAT_ASYNC_COMPUTE",
    "BWCOMPAT_HEAP_DIRECT",
    "BWCOMPAT_CUT_WAKE",
    "BWCOMPAT_OBJECT_DIRECT",
    "BWCOMPAT_OBJECT_BLOCKS",
    "BWCOMPAT_BARRIER_MERGE",
    "BWCOMPAT_TRANSITION_RUNS",
    "BWCOMPAT_COALESCE_LIST_BARRIERS",
    "BWCOMPAT_COALESCE_REPEAT_BARRIERS",
    "BWCOMPAT_STRIPED_SWEEP",
    "BWCOMPAT_VIEW_STRIPES",
    "BWCOMPAT_UPLOAD_TAILS",
    "BWCOMPAT_SHED_DXIL",
    "BWCOMPAT_COMPACT_TEXTURES",
    "BWCOMPAT_COMPACT_TIMING",
    "BWCOMPAT_GPU_DETILE",
    "BWCOMPAT_DLSS_KEEP_SR",
    "BWCOMPAT_UPSCALER_AHEAD",
    "BWCOMPAT_DLSS_BIAS_MASK",
    "BWCOMPAT_MMCSS_RELAY",
    "BWCOMPAT_RELAY_CORES",
    "BWCOMPAT_ALIAS_TILED",
    "BWCOMPAT_ALIAS_SHARE",
    "BWCOMPAT_ALIAS_OWN",
    "BWCOMPAT_ALIAS_WHOLE",
    "BWCOMPAT_ALIAS_MAP_WHOLE",
    "BWCOMPAT_ALIAS_SHARE_MIN",
    // SDK discovery paths do not change the title's pipeline descriptions.
    "BWCOMPAT_DLSS_PATH",
    "BWCOMPAT_FSR_PATH",
    "BWCOMPAT_XESS_PATH",
    "BWCOMPAT_LATEWARP_PATH",
    // CPU scheduling, audio, streaming and promoted-stage cache knobs.
    "BWCOMPAT_TWIN_FAST", "BWCOMPAT_TWIN_OPT", "BWCOMPAT_TWIN_SCOPED", "BWCOMPAT_COPYBACK_OPT", "BWCOMPAT_ASYNC_SCHED_OPT",
    "BWCOMPAT_RT_BATCH_OPT", "BWCOMPAT_MIPS_BURST_MIN", "BWCOMPAT_MIPS_FRAME_BUDGET_MB",
    "BWCOMPAT_DRIVER_CACHE_TRIM_PRESSURE", "BWCOMPAT_PAGER_BG_DECOMMIT", "BWCOMPAT_CARD_HEAP_PREFILL", "BWCOMPAT_ALLOCATOR_LAZY_RESET",
    "BWCOMPAT_DISABLE_ECOQOS",
    "BWCOMPAT_SUBMIT_AHEAD_UNTHROTTLE",
    "BWCOMPAT_DRAW_FAST_BINDINGS",
    "BWCOMPAT_HEAP_FAST_DRAIN",
    "BWCOMPAT_HEAP_DIRECT_STRIPES",
    "BWCOMPAT_HEAP_DIRECT_LINES",
    "BWCOMPAT_HEAP_DIRECT_POST_CUT",
    "BWCOMPAT_THIN_TAKEOVER",
    "BWCOMPAT_ADAPTIVE_SPIN",
    "BWCOMPAT_DSTORAGE_PREFETCH_VIEWS",
    "BWCOMPAT_GPU_DETILE_SCRATCH_AMPLE",
    "BWCOMPAT_QUAD_VARIANT_WAIT_BOUNDED",
    "BWCOMPAT_QUAD_VARIANT_WAIT_MS",
    "BWCOMPAT_IN_WORLD_WORKERS_WIDE",
    "BWCOMPAT_TWIN_STRIPS",
    "BWCOMPAT_TWIN_VERSIONING",
    "BWCOMPAT_VIEW_IDLE_FRAMES",
    "BWCOMPAT_RESET_LET_GO",
    "BWCOMPAT_WATCH_PARALLEL",
    "BWCOMPAT_OBJECT_WATCH",
    "BWCOMPAT_WATCH_PRUNE",
    "BWCOMPAT_SHADOW_DYNAMIC_COPY",
    "BWCOMPAT_HEAPFEED_COALESCE",
    "BWCOMPAT_HEAPFEED_SMALL_MAX",
    "BWCOMPAT_SUBRENDER_FIFO_RESERVE",
    "BWCOMPAT_XMA_PRIORITY",
    "BWCOMPAT_PROMOTED_STAGE_CACHE",
    "BWCOMPAT_TEXEVENT_THREADS",
    "BWCOMPAT_XMA_SIMD",
    "BWCOMPAT_SUBRENDER_LPT",
    "BWCOMPAT_SUBRENDER_FAST_POP",
    "BWCOMPAT_SUBRENDER_A2_FIRST",
    "BWCOMPAT_SUBRENDER_BOOST_PRIORITY",
    "BWCOMPAT_LPT_HOIST_DEP",
    "BWCOMPAT_LPT_DYNAMIC_POP",
    "BWCOMPAT_LIGHTING_SPLIT",
    "BWCOMPAT_LIGHTING_SPLIT_3WAY",
    "BWCOMPAT_LIGHTING_SPLIT_4WAY",
    "BWCOMPAT_LIGHTING_3WAY_SYNC",
    "BWCOMPAT_LIGHTING_BOOST",
    "BWCOMPAT_LIGHTING_PROF",
    "BWCOMPAT_LIGHTING_REFLECTION_SYNC",
    "BWCOMPAT_P11_SPLIT",
    "BWCOMPAT_RT_PHASE_BOOST",
    // Wave 3: swap-chain buffering and the flip queue's rebasing change
    // presentation only, never a pipeline description.
    "BWCOMPAT_SWAP_BUFFERS",
    "BWCOMPAT_FLIP_REBASE",
    "BWCOMPAT_UPLOAD_OVERLAP",
    "BWCOMPAT_BUFFER_COPY_UNGATED",
    "BWCOMPAT_DEFER_POOL_RESET",
    "BWCOMPAT_PLACED_RECLAIM",
    "BWCOMPAT_SMALL_CARD_HEADROOM",
    "BWCOMPAT_REFLEX_FRAME_LIMIT",
    // Wave 4: host memory commit, allocator retirement and idle trimming of
    // `Pool::Bind` spares change memory residency only.
    "BWCOMPAT_XMEM_LAZY_COMMIT",
    "BWCOMPAT_ALLOCATOR_RETIRE",
    "BWCOMPAT_SPARE_IDLE_TRIM",
    "BWCOMPAT_DRIVER_CACHE_TRIM_AFTER_STARTUP",
    "BWCOMPAT_IA_DEDUP",
    "BWCOMPAT_PLACED_UNMAP_EVICT",
    "BWCOMPAT_SHADOW_UNMAP_DROP",
    "BWCOMPAT_OFF_GRID_VIEWS",
    "BWCOMPAT_SLAB_REUSE",
    // Wave 5: buffer sequencing, mip drains, write-combined demand, the
    // descriptor mirror, completion reaping, residency and DirectStorage
    // scheduling change runtime work only, never a pipeline description.
    "BWCOMPAT_BUFFER_SEQ_ISOLATE",
    "BWCOMPAT_MIPS_FAST_EMPTY_DRAIN",
    "BWCOMPAT_WCDEMAND_FAST",
    "BWCOMPAT_WC_KEEP",
    "BWCOMPAT_OPT_RELEASE_HELD",
    "BWCOMPAT_OPT_VIEW_MIRROR",
    "BWCOMPAT_OPT_FAST_HEAP_TABLES",
    "BWCOMPAT_HOST_BOUNDED_REAP",
    "BWCOMPAT_RESIDENCY_PRIORITY",
    "BWCOMPAT_DSTORAGE_FAST_EMPTY_PROBE",
    "BWCOMPAT_DSTORAGE_SKIP_EMPTY_WAKE",
    "BWCOMPAT_DSTORAGE_LOW_IO_PRIO",
    "BWCOMPAT_DSTORAGE_MIP_NORMAL_PRIO",
    // Native 4K FPS Wave 1 runtime GPU queue/barrier/allocator optimizations
    "BWCOMPAT_S3_FAST_CLEAR",
    "BWCOMPAT_ALLOCATOR_POOL_OPT",
    "BWCOMPAT_ALLOCATOR_AFFINE",
    "BWCOMPAT_TWIN_SKIP_CLEAN",
    "BWCOMPAT_DEPTH_COPIES_AHEAD",
    "BWCOMPAT_RT_BARRIER_COALESCE",
    "BWCOMPAT_LIST_START_DEDUP",
    // Native 4K FPS Wave 2 (VODKA v0.7.7 CPU/VRAM/RT/Audio/DStorage/FG ports + feedback fixes)
    "BWCOMPAT_SEND_AS_PREPARED_MAX_INFLIGHT",
    "BWCOMPAT_PLACE_MOVE",
    "BWCOMPAT_COPY_ADMIT_RESERVE_MB",
    "BWCOMPAT_COPY_SLAB_BUDGET",
    "BWCOMPAT_COPY_SLAB_BINS",
    "BWCOMPAT_COPY_SLAB_REUSE",
    "BWCOMPAT_BIND_SPARE_TRIM",
    "BWCOMPAT_IDLE_INDIRECT_CAP_MB",
    "BWCOMPAT_ASYNC_CLOSE",
    "BWCOMPAT_NR_DIRECT_LEGACY",
    "BWCOMPAT_NR_ENCODE_ONE_TAP",
    "BWCOMPAT_ASYNC_PRELUDE_SPLIT",
    "BWCOMPAT_CARD_CLOCK",
    "BWCOMPAT_HEAP_SCATTER",
    "BWCOMPAT_PRELUDE_UPLOADS",
    "BWCOMPAT_HEAP_GAP",
    "BWCOMPAT_DSTORAGE_STORE_ZLIB",
    "BWCOMPAT_DSTORAGE_ZLIB_CAP_MB",
    "BWCOMPAT_INFLATE",
    "BWCOMPAT_DSTORAGE_CACHE_CHECK",
    "BWCOMPAT_STAGED_MEMO",
    "BWCOMPAT_TRANSIENT_TABLE_CACHE",
    "BWCOMPAT_BUNDLE_RECORD_CACHE",
    "BWCOMPAT_DSP_SIMD",
    "BWCOMPAT_COALESCE_MIXED_BARRIERS",
    "BWCOMPAT_HEAP_PASS_DEFER_WAIT",
    "BWCOMPAT_ENTRY_BUSY_DIRECT",
    "BWCOMPAT_RT_COMPACT_PREBUILT",
    "BWCOMPAT_RT_COMPACT_MOST",
    "BWCOMPAT_RT_SLAB_HEAPS",
    "BWCOMPAT_CARD_HEAPS_FIT",
    "BWCOMPAT_DISCARD_ZERO",
    "BWCOMPAT_EXPOSURE_UAV_BARRIER",
    "BWCOMPAT_HAIR_SNAPSHOT",
    // Wave 13C (LMB v0.7.0) + Wave A runtime-only switches (none change a pipeline description).
    "BWCOMPAT_GATHER_BARRIERS",
    // How many groups a dispatch asks, not the program they run.
    "BWCOMPAT_MERGED_GROUPS",
    "BWCOMPAT_BIND_PLAN",
    "BWCOMPAT_DESC_BATCH_32",
    "BWCOMPAT_CONST_RAW_SRV_CACHE",
    // How many groups its records ask, not the program they run.
    "BWCOMPAT_PAIRED_GROUPS",
    "BWCOMPAT_PLACED_WORDS_FAST",
    "BWCOMPAT_DLSS_SANITIZE",
    "BWCOMPAT_DLSS_SANITIZE_FILL",
    "BWCOMPAT_RR_FOLD_CLEAN",
    "BWCOMPAT_SUBMIT_AHEAD_WAIT",
    "BWCOMPAT_VRAM_TRIM",
    "BWCOMPAT_OVERLAY_PAD_CHORD",
    "BWCOMPAT_PAD_MENU_CHORD",
    "BWCOMPAT_ACHIEVEMENTS",
    "BWCOMPAT_RESIDENCY_RECLAIM",
    "BWCOMPAT_FIRST_LOAD_HEADROOM_MB",
    "BWCOMPAT_FIRST_PERSON_WATCH",
    "BWCOMPAT_INDIRECT_ADAPTIVE_SPLIT",
    "BWCOMPAT_SPLIT_FIT",
    "BWCOMPAT_CLAMP_REUSE",
    "BWCOMPAT_SL_REFLEX_MARKERS_OPT",
    "BWCOMPAT_SL_REFLEX_SLEEP",
    "BWCOMPAT_FRAME_CATCH_UP",
    "BWCOMPAT_GEOMETRY_CHUNK_MB",
    "BWCOMPAT_MODS_DISABLE_JOB_HOOKS",
    "BWCOMPAT_PATCH_INSERTQ",
    "BWCOMPAT_TEXTURE_BIAS",
    "BWCOMPAT_HDR_BRIGHTNESS",
    "BWCOMPAT_HELD_RUN_MERGE",
    "BWCOMPAT_DS_SPEAKER",
    "BWCOMPAT_DS_BT_SPEAKER",
    "BWCOMPAT_DS_SPEAKER_GAIN_DB",
    "BWCOMPAT_DS_POLICE_RADIO",
    "BWCOMPAT_DS_PS5_FEEL",
    // Wave B runtime-only switches (none change a pipeline description).
    "BWCOMPAT_THIN_WAIT_HELP",
    "BWCOMPAT_COLD_PSO_EVICT",
    "BWCOMPAT_COLD_PSO_AFTER_S",
    "BWCOMPAT_SHORT_SLEEP_HIRES",
    // Native 4K FPS Wave 4 (LMB v0.6.3 store provenance, deep barriers, uber-spec, offlock/v2/slabs/heapahead/ramtrim/nvapi/untile)
    "BWCOMPAT_PROMOTED_SRV_EXACT",
    "BWCOMPAT_STORE_PROVENANCE",
    "BWCOMPAT_DEEP_BARRIERS",
    "BWCOMPAT_COPY_BATCH_BARRIERS",
    "BWCOMPAT_TWIN_GIVE_LATE",
    "BWCOMPAT_UBER_DUMP",
    "BWCOMPAT_UBER_PRECOMPILED_DIR",
    "BWCOMPAT_HOST_OFFLOCK_PREP",
    "BWCOMPAT_WDDM_BATCH",
    "BWCOMPAT_NATIVE_FENCE_WAIT",
    "BWCOMPAT_NODE_WAIT_S",
    "BWCOMPAT_V2_DESC_FAST",
    "BWCOMPAT_DESC_LEND",
    "BWCOMPAT_DESC_WAIT_MS",
    "BWCOMPAT_DESC_HOLD",
    "BWCOMPAT_V2_BIND_DEDUP",
    "BWCOMPAT_STAGE_FAST",
    "BWCOMPAT_FAST_BIND",
    "BWCOMPAT_TABLE_MEMO",
    "BWCOMPAT_COPY_MEMO",
    "BWCOMPAT_DRAW_BYTE_VIEWS_CACHE",
    "BWCOMPAT_HEAP_AHEAD",
    "BWCOMPAT_HEAP_SLOT_FOLLOW",
    "BWCOMPAT_HEAP_PASS_CLAIM",
    "BWCOMPAT_WIDE_SMALL",
    "BWCOMPAT_BUFFER_AHEAD",
    "BWCOMPAT_COPY_SLABS",
    "BWCOMPAT_ONE_MAKER",
    "BWCOMPAT_CARD_POOL",
    "BWCOMPAT_RT_HEAP_LEND",
    "BWCOMPAT_DIRECT_SLAB",
    "BWCOMPAT_RT_RECORD_SCRATCH",
    "BWCOMPAT_RT_PARALLEL_BLAS",
    "BWCOMPAT_RT_LIVE_CACHE",
    "BWCOMPAT_RT_FAST_READ",
    "BWCOMPAT_OPT_FEED_KEEP_UPLOAD",
    "BWCOMPAT_HEAPFEED_FAST_COPY",
    "BWCOMPAT_RAM_TRIM",
    "BWCOMPAT_GPU_UNTILE_SW4KB",
    "BWCOMPAT_CVV",
    // Native 4K FPS Wave 5 (LMB PresentQueue, HUDLess, RRHit, Pacing, SL tag grace, inline copyback)
    "BWCOMPAT_PRESENT_QUEUE",
    "BWCOMPAT_SL_TAG_DROP_GRACE",
    "BWCOMPAT_DLSS_INT8_DIR",
    // Who makes the generated frames: no pipeline of the title's is made another way.
    "BWCOMPAT_DLSS_INT8_FG_ENGINE",
    "BWCOMPAT_XEMFG",
    "BWCOMPAT_STREAMLINE_DIR",
    "BWCOMPAT_TITLE_TEX_UPGRADES",
    "BWCOMPAT_FG_CAMERA",
    "BWCOMPAT_FG_DEPTH_SEPARATION",
    "BWCOMPAT_STREAM_SPEED_RULE",
    "BWCOMPAT_SUBRENDER_SKIP_YIELD",
    "BWCOMPAT_FRAME_CAP",
    "BWCOMPAT_UNFOCUSED_FPS",
    "BWCOMPAT_ANISO_16",
    "BWCOMPAT_SAMPLER_ONE_TAP",
    "BWCOMPAT_FSR_AUTO_EXPOSURE",
    "BWCOMPAT_FSR_PRE_EXPOSURE",
    "BWCOMPAT_UPSCALER_SANITIZE",
    "BWCOMPAT_COPYBACK_INLINE",
    "BWCOMPAT_COPYBACK_STAGED",
    "BWCOMPAT_FG_SPIN_US",
    // Native 4K FPS Wave 6 (LMB v0.6.3 1%/0.1%-low, CPU locks, streaming, RT, bubbles, packfile)
    "BWCOMPAT_D3D_BG_WORK",
    "BWCOMPAT_IN_PLAY_WORKERS",
    "BWCOMPAT_SHADOW_WAIT",
    "BWCOMPAT_DRAWN_KEEP_RUNS",
    "BWCOMPAT_DRAWN_IMPORT",
    "BWCOMPAT_TTAS_SPINFIX",
    "BWCOMPAT_JOB_FUTEX",
    "BWCOMPAT_PHASE_AWARE_SPIN",
    "BWCOMPAT_SYSDEP_EXACT_WAKE",
    "BWCOMPAT_SYSDEP_LINKED_RECHECK",
    "BWCOMPAT_JOIN_WAKE",
    "BWCOMPAT_JOINWAKE_5DF640",
    "BWCOMPAT_LOCK_SHARD",
    "BWCOMPAT_SUBRENDER_UNLOCK_WAKE",
    "BWCOMPAT_STREAM_POOL_12G",
    "BWCOMPAT_PACKFILE_CACHE",
    "BWCOMPAT_CATALOG_MMAP",
    "BWCOMPAT_FILES_BUFFERED",
    "BWCOMPAT_TEXEVENTS_OURS_ASYNC",
    "BWCOMPAT_COPIED_VIEW_REMAKE",
    "BWCOMPAT_TEX_UPLOAD_BOUND_MB",
    "BWCOMPAT_BINK_POOL",
    "BWCOMPAT_FILM_BLACK",
    "BWCOMPAT_REFUSAL_PARK",
    "BWCOMPAT_RT_TRANSIENT_POOL",
    "BWCOMPAT_RT_LIVE_CHUNKED",
    "BWCOMPAT_RT_FAST_BUILD_TLAS",
    "BWCOMPAT_RT_PREFER_STATIC_TRACE",
    "BWCOMPAT_RT_LEAN_BARRIERS",
    "BWCOMPAT_RT_SPARE_SLABS",
    "BWCOMPAT_BARRIERS_SORTED_RT",
    "BWCOMPAT_UPLOAD_POOL",
    "BWCOMPAT_CONSTANTS_ONCE",
    "BWCOMPAT_PLANE_MAIN_HEAP",
    "BWCOMPAT_ENDED_VIEW_SWEEP",
    "BWCOMPAT_OPT_COPY_BATCH",
    "BWCOMPAT_TWIN_ASKED_GATE",
    "BWCOMPAT_HEAPFEED_SHARD_INFLIGHT",
    "BWCOMPAT_HEAPFEED_FAST",
    "BWCOMPAT_HEAP_MISSED_AGAIN",
    "BWCOMPAT_OWNERLESS_VIEWS",
    "BWCOMPAT_KEPT_AGAIN",
    "BWCOMPAT_NEAR_BASE_TARGET",
    "BWCOMPAT_RANGE_PATCH",
    "BWCOMPAT_PROMO_FAST_USE_AT",
    "BWCOMPAT_SINGLE_READ_STAND",
    "BWCOMPAT_DESCRIPTOR_STRIPES",
    "BWCOMPAT_DESC_SHAPE_FAST",
    "BWCOMPAT_HYDRATE_PSOS",
    // Blackwall Compatibility v0.4.0 runtime stability, pacing, VRAM & visual clamp switches
    "BWCOMPAT_HEAP_RECOVER",
    "BWCOMPAT_RR_FORCE",
    "BWCOMPAT_RR_HIT_ONE",
    "BWCOMPAT_RR_HIT_SHARED",
    "BWCOMPAT_RR_WATER",
    "BWCOMPAT_CHILD_GUARD",
    "BWCOMPAT_MODS_KEEP_JOB_HOOKS",
    "BWCOMPAT_RECSET_GUARD",
    "BWCOMPAT_RT_ULTRA",
    "BWCOMPAT_RT_EXPERIMENTAL",
    "BWCOMPAT_RT_Q3_PROBES",
    "BWCOMPAT_RT_TL_REFIT",
    "BWCOMPAT_RT_TL_REFIT_EVERY",
    "BWCOMPAT_MIPS_PRECREATE",
    "BWCOMPAT_KEPT_FLOOR_MB",
    "BWCOMPAT_SHADOW_RCU",
    "BWCOMPAT_SHADOW_RADIX",
    "BWCOMPAT_COMMIT_GIVE_BACK",
    "BWCOMPAT_DLSS_MASK_COMBINE",
    "BWCOMPAT_FAST_HEAP_PASS",
    "BWCOMPAT_PARALLEL_HEAP_PASS",
    "BWCOMPAT_HEAP_PASS_TRACE_MS",
    "BWCOMPAT_HEAP_PASS_HELP",
    "BWCOMPAT_OBJECT_SLAB",
    "BWCOMPAT_OBJECT_ONCE",
    "BWCOMPAT_TEXTURE_READY",
    "BWCOMPAT_SLAB_AHEAD",
    "BWCOMPAT_CARD_MAPPED_HEAPS",
    "BWCOMPAT_RT_HEAP_BORROW",
    "BWCOMPAT_COMMAND_MEMORY_AHEAD",
    "BWCOMPAT_DEPTH_MEMORY_AHEAD",
    "BWCOMPAT_NR_ROOM_FIRST",
    "BWCOMPAT_TEXTURE_SLAB",
    "BWCOMPAT_COLD_TARGETS",
    "BWCOMPAT_PC_COPIES",
    "BWCOMPAT_HITCH_STACKS",
    "BWCOMPAT_RT_MISS_TRACE",
    "BWCOMPAT_DLSS_COLOUR_CHECK",
    "BWCOMPAT_SLOW_ZONES",
    "BWCOMPAT_SLOW_ZONES_US",
    "BWCOMPAT_KERNEL_ZONES",
    "BWCOMPAT_AB",
    "BWCOMPAT_FRAME_REPORTS",
    "BWCOMPAT_COPY_WAIT_SPIN_US",
    "BWCOMPAT_TICK_HOLD_MARGIN_US",
    "BWCOMPAT_TICK_HOLD_KEEP",
    "BWCOMPAT_TICK_HOLD_BY_FRAME",
    "BWCOMPAT_TICK_HOLD_VSYNC",
    "BWCOMPAT_TICK_HOLD_USEFUL",
    "BWCOMPAT_TITLE_SETTINGS",
    "BWCOMPAT_TEST_DEDICATED_MB",
    "BWCOMPAT_HAIR_TILE_SHADOWS",
    "BWCOMPAT_WATER_DISTURBER_ORDER",
    "BWCOMPAT_TICK_HOLD_STEADY",
    "BWCOMPAT_TICK_HOLD_TURN",
    "BWCOMPAT_REFLEX_SIM_END",
    "BWCOMPAT_TICK_HOLD_TIMES",
    "BWCOMPAT_HEAP_HELD_SNAP",
    "BWCOMPAT_SLOW_SUBMIT_MS",
    "BWCOMPAT_TWIN_BATCH_BARRIERS",
    "BWCOMPAT_TWIN_COALESCE",
    "BWCOMPAT_TWIN_LEDGER",
    "BWCOMPAT_RT_GI_ULTRA",
    "BWCOMPAT_TREES_ABOVE_RETAIL",
    "BWCOMPAT_THIN_LIGHT_ABOVE_RETAIL",
    "BWCOMPAT_SUN_SHADOWS_MEDIUM",
    "BWCOMPAT_SUN_SHADOWS_ABOVE_MEDIUM",
    "BWCOMPAT_SOFT_SHADOWS_LOW",
    "BWCOMPAT_SOFT_SHADOWS_ABOVE_LOW",
    "BWCOMPAT_SSS_ABOVE_OFF",
    "BWCOMPAT_TITLE_MIP_BIAS",
    "BWCOMPAT_LENS_FLARES_ABOVE_RETAIL",
    "BWCOMPAT_VRS_ALLOW",
    "BWCOMPAT_TREE_TESSELLATION_ALLOW",
    "BWCOMPAT_VOLUMETRICS_UNCLAMPED_ALLOW",
    // Wave A H5: opt-in CPU-side title, loader and tupdate patches. None of
    // them changes a pipeline description (`BWCOMPAT_SHADER_REPLACE_SKIP` does,
    // through `shader_replace::identity`, and stays out of this list; so does
    // `BWCOMPAT_STEADY_SHADOW_EDGES`).
    "BWCOMPAT_RECOMP",
    "BWCOMPAT_TLS_ELIDE",
    "BWCOMPAT_TLS_KEEP_INDEX",
    "BWCOMPAT_TLS_LEGACY_47118ED",
    "BWCOMPAT_PSO_CACHE",
    "BWCOMPAT_PSO_CACHE_VERIFY",
    "BWCOMPAT_CAS_TO_LOCK_ADD",
    "BWCOMPAT_RAGE_REFCOUNT_PATCH",
    "BWCOMPAT_RT_COLLECTOR_PREFETCH",
    "BWCOMPAT_FAST_SCAN_4D9D9F0",
    "BWCOMPAT_FAST_SCAN_4DA9EC0",
    "BWCOMPAT_DIV4_PATCH",
    "BWCOMPAT_FAST_TANF",
    "BWCOMPAT_ANIM_LPT_PRIO",
    "BWCOMPAT_STREAM_BIT_TEST_OR",
    "BWCOMPAT_RECORD_POOL",
    // Wave C: switches read only by CPU waits, audio, input, achievements,
    // texture decode, memory copies, frame pacing and the shader emitter's
    // diagnostics. None changes a pipeline description.
    "BWCOMPAT_CS_SPIN_FLOOR",
    "BWCOMPAT_WAIT_SPIN_US",
    "BWCOMPAT_AUDIO_PACER_HIRES",
    "BWCOMPAT_LOAD_POLL_US",
    "BWCOMPAT_LOAD_HAND_OVER",
    "BWCOMPAT_APU_AHEAD",
    "BWCOMPAT_ASYNC_OPUS",
    "BWCOMPAT_NATIVE_OPUS",
    "BWCOMPAT_OPUS_AVX2_SILK",
    "BWCOMPAT_ACHIEVEMENT_TOASTS",
    "BWCOMPAT_ACHIEVEMENT_SIZE",
    "BWCOMPAT_ACHIEVEMENT_PLACE",
    "BWCOMPAT_ACHIEVEMENT_VOLUME",
    "BWCOMPAT_ACHIEVEMENT_PROGRESS",
    "BWCOMPAT_CONTROLLER_LED",
    "BWCOMPAT_XBOX_LED",
    "BWCOMPAT_CACHE_MAX_GB",
    "BWCOMPAT_SAFECOPY_SSE2_CUTOFF",
    "BWCOMPAT_SAFECOPY_VEX128",
    "BWCOMPAT_DLSS_RR_SCALE",
    "BWCOMPAT_DLSS_RR_PRESET",
    "BWCOMPAT_REFLEX_CPU_SLEEP",
    "BWCOMPAT_SL_REFLEX_LIMIT",
    "BWCOMPAT_RECORD_POOL_FALLBACK",
    "BWCOMPAT_VERIFY",
    "BWCOMPAT_PRINT_AFTER",
    "BWCOMPAT_PASS_STATS",
    // Resource placement, streaming and command recording.
    "BWCOMPAT_ALIAS_DIRECT",
    "BWCOMPAT_ALIAS_HDR_PAIRS",
    "BWCOMPAT_ALIAS_LET_GO",
    "BWCOMPAT_ALIAS_OVERLAP_LIMIT",
    "BWCOMPAT_ALIAS_RR_GUIDES",
    "BWCOMPAT_ARRAY_VIEWS",
    "BWCOMPAT_BCPACK_OLD_BC7",
    "BWCOMPAT_BUFFER_AHEAD_FRAME_MB",
    "BWCOMPAT_BUFFER_AHEAD_FRAME_N",
    "BWCOMPAT_BUFFER_AHEAD_IDLE_MB",
    "BWCOMPAT_BUFFER_AHEAD_LEAD_MS",
    "BWCOMPAT_BUFFER_AHEAD_SKIP_MADE",
    "BWCOMPAT_BUNDLE_RUNS",
    "BWCOMPAT_BUNDLE_SUBRANGES",
    "BWCOMPAT_BURY_LAG",
    "BWCOMPAT_CACHE_DIR",
    "BWCOMPAT_CARD_WAIT",
    "BWCOMPAT_CARD_WAIT_BOUND_S",
    "BWCOMPAT_COALESCE_SENDS",
    "BWCOMPAT_COLD_SKIP",
    "BWCOMPAT_COPY_ENHANCED_BARRIER",
    "BWCOMPAT_COPY_SLABS_MB",
    "BWCOMPAT_CULL_FIRST",
    "BWCOMPAT_DIRTY_4K",
    "BWCOMPAT_DROP_UNBUILT_RT",
    "BWCOMPAT_DSTORAGE_WORKERS",
    "BWCOMPAT_EPOCH_SHIFT",
    "BWCOMPAT_FAST_VALUE_WATCH",
    "BWCOMPAT_FILLED_LEVELS",
    "BWCOMPAT_FILL_RUNS",
    "BWCOMPAT_HEAPFEED_FAST_COPY_MIN",
    "BWCOMPAT_HEAPFEED_FAST_COPY_SPIN_US",
    "BWCOMPAT_HEAPFEED_FAST_COPY_THREADS",
    "BWCOMPAT_HEAP_COALESCE",
    "BWCOMPAT_KEPT_MIPS_AUTO_GB",
    "BWCOMPAT_LIGHTING_4WAY_C_AFTER_A1",
    "BWCOMPAT_LIGHT_REFRESH",
    "BWCOMPAT_OBJECT_DEDUP",
    "BWCOMPAT_ONE_QUEUE",
    "BWCOMPAT_OPT_FEED_UNLOCKED",
    "BWCOMPAT_OPT_FENCE_WAIT",
    "BWCOMPAT_PLANE_RANGES",
    "BWCOMPAT_POOL_PACK",
    "BWCOMPAT_PROMOTED_SPLIT_GEN",
    "BWCOMPAT_RESIDENCY_ALIAS_POOL",
    "BWCOMPAT_RTAS_COPY_BARRIER",
    "BWCOMPAT_RT_FAST_TRACE",
    "BWCOMPAT_RT_POSITIONS_MB",
    "BWCOMPAT_RT_WHOLE",
    "BWCOMPAT_SHADOW_PAD_ELIDE",
    "BWCOMPAT_SUBRENDER_A1_FIRST",
    "BWCOMPAT_SWEEP",
    "BWCOMPAT_TEXTURE_POLICY",
    "BWCOMPAT_THIN_TAKEOVER_SLOW",
    "BWCOMPAT_THROTTLE_NV_COMPILER",
    "BWCOMPAT_UHD_PACK",
    "BWCOMPAT_UNCAPPED_VIEWS",
    "BWCOMPAT_VB_SLOT_DIRTY",
    "BWCOMPAT_VIEW_AGE",
    "BWCOMPAT_VIEW_IDLE_VRAM",
    "BWCOMPAT_WAIT_PIPELINES",
    "BWCOMPAT_WIDE_PIN",
    "BWCOMPAT_WINE_NO_SPARSE",
    // Audio, input, presentation and thread scheduling.
    "BWCOMPAT_AUDIO_ASYNC",
    "BWCOMPAT_AUDIO_BUFFER_MS",
    "BWCOMPAT_AUDIO_PRIORITY",
    "BWCOMPAT_BORDERLESS_COMPOSED",
    "BWCOMPAT_BORDERLESS_EXACT",
    "BWCOMPAT_BORDERLESS_STRETCH",
    "BWCOMPAT_DENORMALS",
    "BWCOMPAT_DISPLAY_MODE",
    "BWCOMPAT_DLSS_JITTER",
    "BWCOMPAT_DUALSENSE",
    "BWCOMPAT_FG_HITCH_RESET",
    "BWCOMPAT_FG_HUDLESS",
    "BWCOMPAT_FG_UI_ALPHA",
    "BWCOMPAT_FG_PAIRS_IN_TURN",
    "BWCOMPAT_FG_HUDLESS_KEEP",
    "BWCOMPAT_HAPTICS_GAIN_DB",
    "BWCOMPAT_HIDE_PAD_CURSOR",
    "BWCOMPAT_HUDLESS_RING_GROWS",
    "BWCOMPAT_JOBPOOL_SCALE",
    "BWCOMPAT_JOBPOOL_WAIT",
    "BWCOMPAT_JOIN_WAKE_MS",
    "BWCOMPAT_MAIN_PRIO",
    "BWCOMPAT_MFG_STREAMLINE_MOST",
    "BWCOMPAT_OPUS",
    "BWCOMPAT_OVERLAY_LEGACY",
    "BWCOMPAT_PATCH_CLZERO",
    "BWCOMPAT_PRIORITY_BOOST",
    "BWCOMPAT_REFLEX",
    "BWCOMPAT_REFLEX_WITH_XEFG",
    "BWCOMPAT_RELAUNCHED_FROM",
    "BWCOMPAT_SDL_PATH",
    "BWCOMPAT_SL_BUFFERS",
    "BWCOMPAT_SL_TAGS_LAST",
    "BWCOMPAT_SL_ON_DEMAND",
    "BWCOMPAT_FG_ONLY_GENERATED",
    "BWCOMPAT_SYSDEP_RENDER_PARK",
    "BWCOMPAT_TTAS_SPIN_CAP",
    "BWCOMPAT_TURN_LIMIT",
    "BWCOMPAT_UI_PLANE_4K",
    "BWCOMPAT_HDR_UI_LIGHT",
    "BWCOMPAT_VEH_FREELIST_GUARD",
    "BWCOMPAT_VEH_LOCK",
    "BWCOMPAT_WARP_HUDLESS",
    // LMB v0.8.0 + VODKA v0.9.0-rc.2 runtime-only switches (none change a pipeline description).
    "BWCOMPAT_ALLOW_TAA_OFF",
    "BWCOMPAT_ASYNC_METER",
    "BWCOMPAT_AUDIO_DEVICE_MS",
    "BWCOMPAT_AUDIO_LOCK",
    "BWCOMPAT_AUDIO_MIXER_DEMOTE",
    "BWCOMPAT_AUDIO_PRIO",
    "BWCOMPAT_BATCH_REMAKE",
    "BWCOMPAT_CARRY_STREAM_ISOLATE",
    "BWCOMPAT_DEFERRED_DRAIN",
    "BWCOMPAT_DEPTH_READ_STICKY",
    "BWCOMPAT_DESCRIPTOR_COARSE_STRIPES",
    "BWCOMPAT_DLSS_SR_IDLE_RELEASE",
    "BWCOMPAT_DRAW_BORROW_FED",
    "BWCOMPAT_DRIVER_CACHE_WARM",
    "BWCOMPAT_DSTORAGE_BARRIER_PRIO",
    "BWCOMPAT_DSTORAGE_LAND_PROTECT",
    "BWCOMPAT_DSTORAGE_SHIELD",
    "BWCOMPAT_DSTORAGE_TWO_HIT",
    "BWCOMPAT_GUEST_LARGE_PAGES",
    "BWCOMPAT_HEAP_DIRECT_SHARDED",
    "BWCOMPAT_KEPT_RAM_GATE",
    "BWCOMPAT_LOW_MEMORY",
    "BWCOMPAT_MENU_FG_PAUSE",
    "BWCOMPAT_MENU_PAINT_OFF_PRESENT",
    "BWCOMPAT_FG_AHEAD",
    "BWCOMPAT_PATCH_WAITS",
    "BWCOMPAT_PIECES_READ_IN_PLACE",
    "BWCOMPAT_PIECES_FALL_BACK",
    "BWCOMPAT_PLACED_DROP_EVICT",
    "BWCOMPAT_POOL_CLEARABLE_UAV_RTV",
    "BWCOMPAT_PSO_FIRST_BIND_LOCK",
    "BWCOMPAT_RR_BRIEF_MISS",
    "BWCOMPAT_RR_CUT_GUIDES",
    "BWCOMPAT_RR_HOLD_FRAMES",
    "BWCOMPAT_RR_MENU_PLAIN",
    "BWCOMPAT_RR_PLAIN_AHEAD",
    "BWCOMPAT_RT_FULL_TLAS",
    "BWCOMPAT_SKIP_TITLE_CLWB",
    "BWCOMPAT_STAND_PREFETCH",
    "BWCOMPAT_STREAM_KEEP_COMMIT",
    "BWCOMPAT_STREAM_POOL_16G_CAP",
    "BWCOMPAT_SUBRENDER_DEFER_WAKE",
    "BWCOMPAT_TEXEVENTS_DEFER_BLOCKED",
    "BWCOMPAT_TEXEVENTS_WAIT_LOG",
    "BWCOMPAT_THIN_EARLY_LARGE",
    "BWCOMPAT_THIN_PRIORITY_HOLD",
    "BWCOMPAT_THIN_TAIL_BOOST",
    "BWCOMPAT_TRANSIENT_KEEP_ON_STREAM",
    "BWCOMPAT_UNLOCK_COPY_OFFLOCK",
    "BWCOMPAT_V2_NARROW_RT_BARRIERS",
    "BWCOMPAT_VIEW_CACHE_HOST_KEY",
    "BWCOMPAT_VIEW_FINISH_GUARD",
    "BWCOMPAT_WINDOW_FENCE",
    "BWCOMPAT_VEH_REALLOC_FREE",
    "BWCOMPAT_VEHICLE_REPAIR_GUARD",
    "BWCOMPAT_TEST_REPAIR_MS",
    "BWCOMPAT_XESS_JITTER",
    "BWCOMPAT_XMA_HOLD_MS",
    "BWCOMPAT_XMA_REFILL",
    // Capture, tracing and runtime diagnostics.
    "BWCOMPAT_AFTERMATH",
    "BWCOMPAT_AFTERMATH_PATH",
    "BWCOMPAT_ALIAS_POOL_DUMP",
    "BWCOMPAT_ASK_WHY",
    "BWCOMPAT_CAPTURE_SCENE",
    "BWCOMPAT_CLZERO_STATS",
    "BWCOMPAT_CUT_LOG",
    "BWCOMPAT_D3D12_DRED",
    "BWCOMPAT_DLSS_LOG",
    "BWCOMPAT_DUMP_DRAW_BYTES",
    "BWCOMPAT_DUMP_TARGETS",
    "BWCOMPAT_FENCE_PATHS",
    "BWCOMPAT_FRAME_BENCH",
    "BWCOMPAT_FRAME_TIMES",
    "BWCOMPAT_WIDE_MAP",
    "BWCOMPAT_GANTT_FRAME",
    "BWCOMPAT_GAP_WAIT_ALL",
    "BWCOMPAT_GPU_TIMING",
    "BWCOMPAT_GUARD_HOT",
    "BWCOMPAT_GUARD_RT_DISPATCH",
    "BWCOMPAT_HAPTICS_LOG",
    "BWCOMPAT_HEAP_CHECK",
    "BWCOMPAT_JOBPOOL_LOG",
    "BWCOMPAT_KEPT_CHECK",
    "BWCOMPAT_LIGHTING_PARITY",
    "BWCOMPAT_LIST_TYPE_GUARD",
    "BWCOMPAT_MIP_TRACE",
    "BWCOMPAT_NAME_OBJECTS",
    "BWCOMPAT_NOTE_BUFFERS",
    "BWCOMPAT_PAD_EFFECTS_LOG",
    "BWCOMPAT_PARACHUTE_GUARD",
    "BWCOMPAT_SCRIPT_GUARD",
    "BWCOMPAT_PHASE_LOG",
    "BWCOMPAT_PIX",
    "BWCOMPAT_POOL_FULL_GUARD",
    "BWCOMPAT_RECORD",
    "BWCOMPAT_RECORD_BACKLOG_MB",
    "BWCOMPAT_RECORD_CHUNK_MB",
    "BWCOMPAT_RECORD_CONSTANTS",
    "BWCOMPAT_RECORD_COPIES",
    "BWCOMPAT_RECORD_CROP",
    "BWCOMPAT_RECORD_DEPTH",
    "BWCOMPAT_RECORD_FIRST",
    "BWCOMPAT_RECORD_FLASH",
    "BWCOMPAT_RECORD_POOL_MB",
    "BWCOMPAT_RECORD_RING_MB",
    "BWCOMPAT_RECORD_TOGGLE_GB",
    "BWCOMPAT_RR_PROBE",
    "BWCOMPAT_RR_PROBE_DIR",
    "BWCOMPAT_SHADER_NAMES",
    "BWCOMPAT_SHADER_SAVE",
    "BWCOMPAT_SHOWN_TIMES",
    "BWCOMPAT_STREAMED_FINAL_CHECK",
    "BWCOMPAT_TRACE_FOV",
    "BWCOMPAT_VIEW_SHAPES",
    "BWCOMPAT_VIEW_SHAPES_FRAMES",
    "BWCOMPAT_WATCH_PICKS",
    "BWCOMPAT_WCHEAP_FINAL_CHECK",
    "BWCOMPAT_WRITERS",
];
/// Nor do those with these prefixes.
/// (`BWCOMPAT_RECOMP_*`: the per-subsystem `bwcompat-recomp` overrides of `BWCOMPAT_RECOMP`.)
const RUNTIME_ONLY_PREFIXES: [&str; 4] = ["BWCOMPAT_PRELOAD_", "BWCOMPAT_LOG_", "BWCOMPAT_FRAME_WARP", "BWCOMPAT_RECOMP_"];

/// `BWCOMPAT_WARM_MANIFEST`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Off,
    On,
    Verify,
}

/// The words `BWCOMPAT_WARM_MANIFEST` takes.
const WORDS: [&str; 9] = ["0", "off", "false", "no", "1", "on", "true", "yes", "verify"];

/// `BWCOMPAT_WARM_MANIFEST`'s mode: on unless an off word or `verify`; a value
/// that is none of [`WORDS`] warns and is on.
fn parse_mode(value: Option<&OsStr>) -> Mode {
    let Some(raw) = value else { return Mode::On };
    let lossy = raw.to_string_lossy();
    let said = lossy.trim();
    if said.is_empty() {
        return Mode::On;
    }
    match WORDS.iter().copied().find(|w| w.eq_ignore_ascii_case(said)) {
        Some("0" | "off" | "false" | "no") => Mode::Off,
        Some("verify") => Mode::Verify,
        Some(_) => Mode::On,
        None => {
            tracing::warn!(
                "BWCOMPAT_WARM_MANIFEST: {raw:?} is none of {}; ignored",
                WORDS.join(", ")
            );
            Mode::On
        }
    }
}

/// What `Pending::make` does with a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Warm {
    /// Describes and makes it as without a manifest (`blobs::unless_on_disk`).
    Normal,
    /// Passes it over: its blob is on disk under the name the manifest has.
    Skip,
    /// Describes it as without a manifest and checks the name against it.
    Verify,
}

/// What `Pending::make` does with a pipeline made only for its blob
/// (`warming`), given whether the manifest has a name for it (`listed`) and
/// whether a blob of that name is on disk.
pub(crate) fn warm_decision(mode: Mode, warming: bool, listed: bool, on_disk: bool) -> Warm {
    warm_decision_for_cache_mode(mode, bwcompat_pipeline::CacheMode::current(), warming, listed, on_disk)
}

/// Combines `BWCOMPAT_WARM_MANIFEST` with `CacheMode`. In `RetranslateOnly`
/// mode, the manifest does not blindly skip pipelines so Layer A -> Layer B
/// retranslation runs while matching Layer C driver blobs are reused on disk.
pub(crate) fn warm_decision_for_cache_mode(
    mode: Mode,
    cache_mode: bwcompat_pipeline::CacheMode,
    warming: bool,
    listed: bool,
    on_disk: bool,
) -> Warm {
    if cache_mode.is_retranslate_only() {
        return Warm::Normal;
    }
    if !warming || !listed || !on_disk {
        return Warm::Normal;
    }
    match mode {
        Mode::Off => Warm::Normal,
        Mode::On => Warm::Skip,
        Mode::Verify => Warm::Verify,
    }
}

/// Pipelines passed over by the manifest, and entries `verify` found wrong.
pub(crate) static SKIPPED: AtomicU64 = AtomicU64::new(0);
pub(crate) static MISMATCHED: AtomicU64 = AtomicU64::new(0);

type Entries = HashMap<[u8; 16], [u8; 16]>;

struct Loaded {
    mode: Mode,
    path: PathBuf,
    identity: [u8; IDENTITY],
    state: Mutex<State>,
    trimmed: Once,
}

struct State {
    entries: Entries,
    /// Changed since the file was read or written.
    dirty: bool,
}

static MANIFEST: OnceLock<Loaded> = OnceLock::new();
/// One save at a time, in the order their contents were taken.
static FLUSHING: Mutex<()> = Mutex::new(());

fn state(loaded: &Loaded) -> std::sync::MutexGuard<'_, State> {
    loaded.state.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the manifest of this build, if it is on (`make::listed`, before
/// the listed pipelines are queued; until then every pipeline is made as
/// without one). Hashes the executable, on the calling thread.
pub(crate) fn load() {
    if MANIFEST.get().is_some() {
        return;
    }
    let mode = parse_mode(std::env::var_os("BWCOMPAT_WARM_MANIFEST").as_deref());
    if mode == Mode::Off {
        tracing::info!("pipeline warm manifest: off (BWCOMPAT_WARM_MANIFEST)");
        return;
    }
    let Some(dir) = super::blobs::entries_dir() else {
        tracing::debug!("pipeline warm manifest: off, the pipelines' blobs are not kept on disk");
        return;
    };
    let began = std::time::Instant::now();
    let Some(identity) = identity_now(dir) else { return };
    let (loaded, found) = load_from(dir, identity, mode);
    let count = state(&loaded).entries.len();
    if MANIFEST.set(loaded).is_err() {
        return;
    }
    let ms = began.elapsed().as_millis() as u64;
    if count > 0 {
        tracing::info!(
            entries = count,
            file = found,
            ?mode,
            ms,
            "pipeline warm manifest: loaded, pipelines with a blob on disk are passed over undescribed"
        );
    } else {
        tracing::info!(file = found, ?mode, ms, "pipeline warm manifest: no entries");
    }
}

fn manifest_path(dir: &Path, identity: &[u8; IDENTITY]) -> PathBuf {
    let hex = blake3::Hash::from_bytes(*identity).to_hex();
    dir.join(format!("{FILE_PREFIX_V3}{hex}.bin"))
}

/// Rebuild missing or invalid manifests from the usual pipeline descriptions.
/// Leave both forms of unchecked v1 manifest untouched for downgrades.
fn load_from(dir: &Path, identity: [u8; IDENTITY], mode: Mode) -> (Loaded, &'static str) {
    let path = manifest_path(dir, &identity);
    let read = match std::fs::read(&path) {
        Ok(bytes) => decode(&bytes, &identity).ok_or("invalid manifest"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Err("none"),
        Err(e) => {
            tracing::warn!(error = %e, path = %path.display(), "pipeline warm manifest: not read, written anew");
            Err("unreadable")
        }
    };
    let (entries, found) = match read {
        Ok(entries) => {
            // A fully warm configuration can run for months without a
            // checkpoint. Count a successful load for retention too, once
            // per process. Read-only caches remain usable.
            if path.symlink_metadata().is_ok_and(|m| m.is_file())
                && let Ok(file) = File::options().write(true).open(&path)
            {
                let _ = file.set_modified(std::time::SystemTime::now());
            }
            (entries, "current")
        }
        Err(reason) => (Entries::new(), reason),
    };
    let state = Mutex::new(State { entries, dirty: false });
    (Loaded { mode, path, identity, state, trimmed: Once::new() }, found)
}

/// The mode of a loaded manifest; [`Mode::Off`] without one.
pub(crate) fn mode() -> Mode {
    MANIFEST.get().map_or(Mode::Off, |loaded| loaded.mode)
}

/// The blob's name the manifest has for the title pipeline with `key`.
pub(crate) fn expected(key: &str) -> Option<String> {
    let loaded = MANIFEST.get()?;
    let key = hex16(key)?;
    let name = *state(loaded).entries.get(&key)?;
    Some(to_hex(&name))
}

/// The title pipeline with `key` was made, loaded or passed over under the
/// blob's name `name` (`blobs::take_last_name`). A key or name that is not
/// 32 lower-case hex digits is not kept. A name that holds this run's own
/// static sampler places (`run_own`, `super::samplers::take_run_own`) is not
/// kept either, and drops the key's entry: a later run never reads that blob,
/// and would pass the pipeline over for an older one of another name.
pub(crate) fn note(key: &str, name: Option<String>, run_own: bool) {
    let Some(loaded) = MANIFEST.get() else { return };
    let mut state = state(loaded);
    if described_into(&mut state.entries, key, name.as_deref(), run_own) {
        state.dirty = true;
    }
}

/// [`note`] in `entries`; whether that changed them.
fn described_into(entries: &mut Entries, key: &str, name: Option<&str>, run_own: bool) -> bool {
    if run_own {
        return hex16(key).is_some_and(|key| entries.remove(&key).is_some());
    }
    name.is_some_and(|name| note_into(entries, key, name))
}

/// Puts `key`'s `name` in `entries`; whether that changed them.
/// Also records the pair in `blobs::layer_index()` for `RetranslateOnly` lookup.
fn note_into(entries: &mut Entries, key: &str, name: &str) -> bool {
    let (Some(key), Some(name)) = (hex16(key), hex16(name)) else { return false };
    #[cfg(not(test))]
    if let Some(index) = super::blobs::layer_index() {
        index.record_pipeline(key, name);
    }
    entries.insert(key, name) != Some(name)
}

/// Drops the entry of the title pipeline with `key`.
pub(crate) fn forget(key: &str) {
    let (Some(loaded), Some(key)) = (MANIFEST.get(), hex16(key)) else { return };
    let mut state = state(loaded);
    if state.entries.remove(&key).is_some() {
        state.dirty = true;
    }
}

/// `verify`: whether the name the pipeline with `key` was described under
/// (`actual`) is the one the manifest has; a mismatch is counted and said.
pub(crate) fn verified(key: &str, expected: &str, actual: Option<&str>) -> bool {
    if actual == Some(expected) {
        return true;
    }
    let n = MISMATCHED.fetch_add(1, Ordering::Relaxed);
    if n < 16 {
        tracing::warn!(
            pipeline = key,
            expected,
            actual = actual.unwrap_or("none"),
            "pipeline warm manifest: an entry names another blob than the pipeline's (BWCOMPAT_WARM_MANIFEST=verify), it is replaced"
        );
    }
    false
}

/// An executable change can rebuild the manifest entirely from existing
/// blobs. Neither new blob writes nor new title creations are required.
pub(super) fn waiting() -> bool {
    MANIFEST.get().is_some_and(|loaded| state(loaded).dirty)
}

/// Writes the manifest if it changed (`blobs::save_created`): the number of
/// entries written, `None` without a manifest or a change. A failed write
/// is tried again at the next save.
pub(crate) fn flush() -> Option<io::Result<usize>> {
    flush_loaded(MANIFEST.get()?)
}

fn flush_loaded(loaded: &Loaded) -> Option<io::Result<usize>> {
    let _one = FLUSHING.lock().unwrap_or_else(|e| e.into_inner());
    let (count, mut bytes) = {
        let mut state = state(loaded);
        if !state.dirty {
            return None;
        }
        state.dirty = false;
        let entries = state.entries.iter().map(|(k, v)| (*k, *v));
        (entries.len(), snapshot(&loaded.identity, entries))
    };
    finish_snapshot(&mut bytes);
    match write_whole(&loaded.path, &bytes) {
        Ok(()) => {
            loaded.trimmed.call_once(|| trim_manifests(&loaded.path));
            tracing::debug!(
                entries = count,
                skipped = SKIPPED.load(Ordering::Relaxed),
                mismatched = MISMATCHED.load(Ordering::Relaxed),
                "pipeline warm manifest: written"
            );
            Some(Ok(count))
        }
        Err(e) => {
            state(loaded).dirty = true;
            Some(Err(e))
        }
    }
}

/// Retention only needs to recognize our own files. Reuse also requires the digest.
fn matches_header(header: &[u8; HEADER], identity: &[u8; IDENTITY]) -> bool {
    (header.starts_with(MAGIC_V3) || header.starts_with(MAGIC)) && header[MAGIC_V3.len()..] == identity[..]
}

fn matches_v3_header(header: &[u8; HEADER], identity: &[u8; IDENTITY]) -> bool {
    header.starts_with(MAGIC_V3) && header[MAGIC_V3.len()..] == identity[..]
}

/// Verify the entire snapshot before trusting any mapping. Accepts v3 (`VICMAN03`)
/// and, for backwards-compatible reads, v2 (`VICMAN02`).
fn decode(bytes: &[u8], identity: &[u8; IDENTITY]) -> Option<Entries> {
    let (body, digest) = bytes.split_last_chunk::<{ blake3::OUT_LEN }>()?;
    let (header, payload) = body.split_first_chunk::<HEADER>()?;
    let (records, tail) = payload.as_chunks::<RECORD>();
    if !matches_header(header, identity) || !tail.is_empty() || blake3::hash(body).as_bytes() != digest {
        return None;
    }
    let mut entries = Entries::with_capacity(records.len());
    let mut previous = None;
    for record in records {
        let (key, name) = record.split_first_chunk::<16>()?;
        if previous.is_some_and(|last| last >= key) {
            return None;
        }
        previous = Some(key);
        entries.insert(*key, name.try_into().ok()?);
    }
    Some(entries)
}

/// Copy the records directly into the file buffer while holding the state lock.
/// Allocate the digest space now so we can finish the snapshot in place.
fn snapshot(
    identity: &[u8; IDENTITY],
    entries: impl ExactSizeIterator<Item = ([u8; 16], [u8; 16])>,
) -> Vec<u8> {
    let end = HEADER + entries.len() * RECORD;
    let mut bytes = vec![0; end + blake3::OUT_LEN];
    bytes[..MAGIC_V3.len()].copy_from_slice(MAGIC_V3);
    bytes[MAGIC_V3.len()..HEADER].copy_from_slice(identity);
    let (records, _) = bytes[HEADER..end].as_chunks_mut::<RECORD>();
    for (record, (key, name)) in records.iter_mut().zip(entries) {
        record[..16].copy_from_slice(&key);
        record[16..].copy_from_slice(&name);
    }
    bytes
}

/// Sort and hash after releasing the state lock. Reading each unique key
/// as big-endian preserves the v2 byte order without comparing blob names.
fn finish_snapshot(bytes: &mut [u8]) {
    let (body, digest) = bytes.split_at_mut(bytes.len() - blake3::OUT_LEN);
    let (records, tail) = body[HEADER..].as_chunks_mut::<RECORD>();
    debug_assert!(tail.is_empty());
    records.sort_unstable_by_key(|record| u128::from_be_bytes(*record.first_chunk().unwrap()));
    digest.copy_from_slice(blake3::hash(body).as_bytes());
}

/// Writes `bytes` to a temporary name beside `path`, renamed over it when
/// whole: the file under `path` is always a whole one.
fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_data()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Best effort after the first successful publication. Keep this file and
/// the most recently used others. Never walk blob buckets or touch the
/// older formats, temporary files, links or a file whose header doesn't match.
fn trim_manifests(current: &Path) {
    let Some(dir) = current.parent() else { return };
    let Ok(files) = std::fs::read_dir(dir) else { return };
    let mut others: Vec<_> = files.flatten().filter_map(|file| {
        let name = file.file_name();
        let hex = name.to_str()?.strip_prefix(FILE_PREFIX_V3)?.strip_suffix(".bin")?;
        let identity = *blake3::Hash::from_hex(hex).ok()?.as_bytes();
        let path = file.path();
        if path == current || path != manifest_path(dir, &identity) || !file.file_type().ok()?.is_file() {
            return None;
        }
        Some((file.metadata().ok()?.modified().ok()?, path, identity))
    }).collect();
    if others.len() < KEEP_MANIFESTS {
        return;
    }
    others.sort_unstable();
    let mut kept = 1;
    for (modified, path, identity) in others.into_iter().rev() {
        let mut header = [0; HEADER];
        if File::open(&path).and_then(|mut f| f.read_exact(&mut header)).is_err()
            || !matches_v3_header(&header, &identity)
        {
            continue;
        }
        if kept < KEEP_MANIFESTS {
            kept += 1;
            continue;
        }
        // Another process may have replaced this manifest during the scan.
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.modified().ok() == Some(modified)) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// 32 lower-case hex digits as 16 bytes; `None` for anything else.
pub(super) fn hex16(text: &str) -> Option<[u8; 16]> {
    let digits = text.as_bytes();
    if digits.len() != 32 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut bytes = [0u8; 16];
    for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(bytes)
}

pub(super) fn to_hex(bytes: &[u8; 16]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(32), |mut text, b| {
        let _ = write!(text, "{b:02x}");
        text
    })
}

/// What a blob's name follows from, beyond the title pipeline's key.
#[derive(Clone)]
struct Parts {
    /// The blobs' folder (adapter, driver and PIX mode, or vkd3d-proton's host).
    dir: Vec<u8>,
    /// Normalized digest of the translator's sources (`shader_cache::translator_sources_digest`):
    /// executable-independent so non-translator rebuilds keep the manifest warm.
    translator: [u8; 32],
    /// The translation's settings ([`translation_settings`]); its sources
    /// are in [`Parts::exe`].
    translation: [u8; 32],
    /// The screen effects left out (`crate::shader_cache::postfx_asked`):
    /// given by the settings file, not the environment, they change the
    /// translation of the programs they strip and drop their replacements.
    postfx: Strips,
    diagnostics: bool,
    /// The shader replacements (`crate::shader_replace::identity`).
    replacements: [u8; 32],
    /// What the static samplers' places in a name are this run
    /// (`super::samplers::identity`): the list's, none, or this run's own.
    samplers: &'static [u8],
    /// The loaded D3D12 runtime's modules: path and bytes.
    modules: [Vec<u8>; 2],
    /// The host adapter's vendor and device and its user-mode driver's
    /// version (`super::blobs::driver`): a driver update leaves both D3D12
    /// modules as they were, but the driver refuses every blob made by the
    /// one before (`D3D12_ERROR_DRIVER_VERSION_MISMATCH`). Zeros if unknown.
    driver: [u8; 16],
    /// The `BWCOMPAT_` and `VKD3D_` variables that may change a description.
    env: Vec<(Vec<u8>, Vec<u8>)>,
}

impl Parts {
    fn identity(&self) -> [u8; IDENTITY] {
        let mut hash = blake3::Hasher::new();
        let mut part = |bytes: &[u8]| {
            hash.update(&(bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        };
        part(VERSION_V3);
        part(&self.dir);
        part(&self.translator);
        part(&self.translation);
        let postfx = self.postfx;
        part(&[postfx.vignette, postfx.gradient, postfx.dof, postfx.heat_haze].map(u8::from));
        part(&[u8::from(self.diagnostics)]);
        part(&self.replacements);
        part(self.samplers);
        for module in &self.modules {
            part(module);
        }
        part(&self.driver);
        part(&(self.env.len() as u64).to_le_bytes());
        for (key, value) in &self.env {
            part(key);
            part(value);
        }
        *hash.finalize().as_bytes()
    }
}

/// This run's executable-independent v3 identity.
fn identity_now(dir: &Path) -> Option<[u8; IDENTITY]> {
    // Key the same active shadow variant as the pipeline workers. Without a
    // selected adapter there is no reliable replacement identity to reuse.
    crate::host::host()?;
    let parts = Parts {
        dir: dir.as_os_str().as_encoded_bytes().to_vec(),
        translator: crate::shader_cache::translator_sources_digest(),
        translation: translation_settings(),
        // The settings file is read before the title runs (`bwcompat_hle::settings::load`),
        // so before its first pipeline loads the manifest (`make::listed`).
        postfx: crate::shader_cache::postfx_asked(),
        diagnostics: cfg!(feature = "diagnostics"),
        replacements: crate::shader_replace::identity(),
        // After the host is made: its device primes the samplers.
        samplers: super::samplers::identity(),
        modules: [module("d3d12.dll"), module("D3D12Core.dll")],
        driver: super::blobs::driver().identity(),
        env: blob_env(std::env::vars_os()),
    };
    Some(parts.identity())
}

/// The settings a translation runs with, matching `crate::shader_cache::build`.
fn translation_settings() -> [u8; 32] {
    translation_settings_for(bwcompat_shader::emit::host_float_bits())
}

fn translation_settings_for(float_bits: u32) -> [u8; 32] {
    let mut hash = blake3::Hasher::new();
    hash.update(&bwcompat_shader::emit::loop_limit().to_le_bytes());
    crate::descriptor::host::probe_view_limit();
    hash.update(&bwcompat_shader::emit::view_heap_limit().to_le_bytes());
    hash.update(&bwcompat_shader::emit::view_title_limit().to_le_bytes());
    hash.update(&[u8::from(bwcompat_shader::emit::host_uses_wave32())]);
    hash.update(&bwcompat_shader::emit::host_max_wave().to_le_bytes());
    hash.update(&float_bits.to_le_bytes());
    crate::shader_cache::hash_amd_settings(&mut hash);
    hash.update(&[u8::from(bwcompat_shader::emit::host_nvidia())]);
    hash.update(&[u8::from(bwcompat_shader::emit::host_native_16bit())]);
    hash.update(&bwcompat_shader::emit::shader_opt().to_le_bytes());
    hash.update(&(bwcompat_shader::SWITCHES.len() as u64).to_le_bytes());
    for name in bwcompat_shader::SWITCHES {
        hash.update(&(name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        match std::env::var_os(name) {
            Some(value) => {
                let value = value.as_encoded_bytes();
                hash.update(&[1]);
                hash.update(&(value.len() as u64).to_le_bytes());
                hash.update(value);
            }
            None => {
                hash.update(&[0]);
            }
        }
    }
    *hash.finalize().as_bytes()
}

#[allow(dead_code)]
fn exe_hash() -> io::Result<[u8; 32]> {
    let file = File::open(std::env::current_exe()?)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(file)?;
    Ok(*hash.finalize().as_bytes())
}

/// The loaded module `name`: its path and the bytes of its file, or that it
/// is not loaded.
fn module(name: &str) -> Vec<u8> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleW};
    const ROOM: usize = 32_768;
    let mut out = name.as_bytes().to_vec();
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a terminated name; no reference is taken.
    let handle = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if handle.is_null() {
        out.extend_from_slice(b": not loaded");
        return out;
    }
    let mut path = vec![0u16; ROOM];
    // SAFETY: a module's handle and a buffer of the length given.
    let length = unsafe { GetModuleFileNameW(handle, path.as_mut_ptr(), ROOM as u32) } as usize;
    let Some(path) = path.get(..length).filter(|p| !p.is_empty() && p.len() < ROOM) else {
        out.extend_from_slice(b": no path");
        return out;
    };
    let path = PathBuf::from(OsString::from_wide(path));
    out.extend_from_slice(b": ");
    out.extend_from_slice(path.as_os_str().as_encoded_bytes());
    match module_bytes(&path) {
        Ok(identity) => {
            out.push(1);
            out.extend_from_slice(&identity);
        }
        Err(e) => {
            out.push(0);
            out.extend_from_slice(format!(" unreadable {:?}", e.kind()).as_bytes());
        }
    }
    out
}

/// The bytes of the file at `path`, hashed: a replaced module changes this
/// even when its size and modification time are put back.
fn module_bytes(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(&mut file)?;
    Ok(*hash.finalize().as_bytes())
}

/// Whether the variable `key` may change what a pipeline is described as.
fn affects_blobs(key: &OsStr) -> bool {
    let key = key.to_string_lossy().to_ascii_uppercase();
    (key.starts_with("BWCOMPAT_") || key.starts_with("VKD3D_"))
        // translation_settings_for already hashes the selected pass mask.
        // For example, RX 9070 auto and an explicit "on" emit the same DXIL.
        && key != "BWCOMPAT_AMD_FAST_FP"
        && !RUNTIME_ONLY.contains(&key.as_str())
        && !RUNTIME_ONLY_PREFIXES.iter().any(|prefix| key.starts_with(prefix))
}

/// Those of `vars` that [`affects_blobs`], sorted by name and value.
fn blob_env(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut env: Vec<_> = vars
        .filter(|(key, _)| affects_blobs(key))
        .map(|(key, value)| (key.as_encoded_bytes().to_vec(), value.as_encoded_bytes().to_vec()))
        .collect();
    env.sort();
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(identity: &[u8; IDENTITY], entries: Vec<([u8; 16], [u8; 16])>) -> Vec<u8> {
        let mut bytes = snapshot(identity, entries.into_iter());
        finish_snapshot(&mut bytes);
        bytes
    }

    #[test]
    fn checkpoint_sorts_by_the_full_key_and_preserves_key_name_pairs() {
        let identity = [7; IDENTITY];
        let entries = (0..513u32).rev().map(|n| {
            let key = u128::from(n);
            (key.to_be_bytes(), (!key).to_be_bytes())
        });
        let mut bytes = snapshot(&identity, entries);
        finish_snapshot(&mut bytes);
        let decoded = decode(&bytes, &identity).unwrap();
        assert_eq!(decoded.len(), 513);
        for key in 0..513u128 {
            assert_eq!(decoded[&key.to_be_bytes()], (!key).to_be_bytes());
        }
    }

    fn parts() -> Parts {
        Parts {
            dir: b"F:/cache/pipelines/blobs".to_vec(),
            translator: [1; 32],
            translation: [2; 32],
            postfx: Strips::default(),
            diagnostics: false,
            replacements: [3; 32],
            samplers: b"title places",
            modules: [b"d3d12.dll: C:/w/d3d12.dll".to_vec(), b"D3D12Core.dll: not loaded".to_vec()],
            driver: super::super::blobs::Driver { vendor: 0x10de, device: 0x2684, umd: 0x0020_0010_000f_1234 }.identity(),
            env: vec![(b"BWCOMPAT_X".to_vec(), b"1".to_vec())],
        }
    }

    #[test]
    fn a_host_float_mode_changes_the_translation_identity() {
        assert_ne!(translation_settings_for(0), translation_settings_for(1));
        assert_ne!(translation_settings_for(1), translation_settings_for(0b111));
        assert_eq!(translation_settings_for(0b101), translation_settings_for(0b101));
    }

    #[test]
    fn every_part_changes_the_identity() {
        type Flip = fn(&mut Parts);
        let flips: [(&str, Flip); 20] = [
            ("dir", |p| p.dir.push(b'2')),
            ("translator", |p| p.translator[31] ^= 1),
            ("translation settings", |p| p.translation[0] ^= 1),
            ("depth of field left out", |p| p.postfx.dof = true),
            ("vignette left out", |p| p.postfx.vignette = true),
            ("dark edges left out", |p| p.postfx.gradient = true),
            ("heat haze left out", |p| p.postfx.heat_haze = true),
            ("diagnostics", |p| p.diagnostics = true),
            ("replacements", |p| p.replacements[5] ^= 1),
            ("samplers refused", |p| p.samplers = b"this run's places"),
            ("samplers unordered", |p| p.samplers = b"unordered"),
            ("d3d12", |p| p.modules[0].push(b'!')),
            ("d3d12core", |p| p.modules[1] = b"D3D12Core.dll: C:/w/D3D12Core.dll".to_vec()),
            ("driver updated", |p| p.driver[8] ^= 1),
            ("another device", |p| p.driver[4] ^= 1),
            ("another vendor", |p| p.driver[0] ^= 1),
            ("driver unknown", |p| p.driver = [0; 16]),
            ("env value", |p| p.env[0].1 = b"2".to_vec()),
            ("env added", |p| p.env.push((b"VKD3D_CONFIG".to_vec(), b"fault".to_vec()))),
            ("env split", |p| p.env[0] = (b"BWCOMPAT_X1".to_vec(), Vec::new())),
        ];
        let base = parts().identity();
        assert_eq!(base, parts().identity(), "deterministic");
        let mut seen = std::collections::HashSet::from([base]);
        for (name, flip) in flips {
            let mut p = parts();
            flip(&mut p);
            assert!(seen.insert(p.identity()), "{name} did not change the identity");
        }
    }

    #[test]
    fn the_environment_leaves_out_runtime_knobs() {
        let vars = [
            "BWCOMPAT_UPLOAD_ARENA_SHARED", "BWCOMPAT_UPLOAD_ARENA_AHEAD", "BWCOMPAT_HEAP_GROW_ONE", "BWCOMPAT_UPLOAD_HEAP_RETAIN",
            "BWCOMPAT_ASYNC_RESIDENT", "BWCOMPAT_MIPS_READ_POOL", "BWCOMPAT_TEXTURE_ALLOC_INFO_CACHE", "BWCOMPAT_TEXHEAP_FAST_SEARCH",
            "BWCOMPAT_CARD_HEAP_MB", "BWCOMPAT_TEX_BLOCK_MB", "BWCOMPAT_COMPACT_TIMING", "BWCOMPAT_COMPACT_TEXTURES",
            "BWCOMPAT_PRELOAD_FLUSH_S", "BWCOMPAT_KEEP_GRAPHICS_PIPELINES",
            "BWCOMPAT_QUAD_PREWARM", "BWCOMPAT_QUAD_VARIANT_WAIT",
            "BWCOMPAT_PIPELINE_WAIT_MS", "BWCOMPAT_PIPELINE_HOLD_PRIORITY", "BWCOMPAT_WORKER_STACK_MB", "BWCOMPAT_LOG",
            "BWCOMPAT_LOG_FILE", "BWCOMPAT_CARD_TIMES", "BWCOMPAT_WARM_MANIFEST", "BWCOMPAT_HIDE_PIPELINE_BANNER",
            "BWCOMPAT_GAME_LANGUAGE", "BWCOMPAT_WEATHER_FIX", "BWCOMPAT_WEATHER_LOCK_LIMIT", "BWCOMPAT_RAIN_FIX", "BWCOMPAT_VSYNC", "BWCOMPAT_NO_TEARING", "bwcompat_log", "PATH", "BWCOMPATX",
            "BWCOMPAT_SHADER_REPLACE", "VKD3D_CONFIG", "BWCOMPAT_PRELOADX", "BwCompat_Pipeline_Blobs",
        ];
        let env = blob_env(vars.iter().rev().map(|k| (OsString::from(k), OsString::from("v"))));
        let names: Vec<&[u8]> = env.iter().map(|(k, _)| k.as_slice()).collect();
        assert_eq!(names, [&b"BWCOMPAT_PRELOADX"[..], b"BWCOMPAT_SHADER_REPLACE", b"BwCompat_Pipeline_Blobs", b"VKD3D_CONFIG"]);
    }

    #[test]
    fn view_stripes_only_changes_runtime_locking() {
        let base = parts();
        let with = |key: &str, value: &str| {
            let mut changed = base.clone();
            changed.env.extend(blob_env([(OsString::from(key), OsString::from(value))].into_iter()));
            changed.identity()
        };
        let absent = base.identity();
        assert_eq!(with("BWCOMPAT_VIEW_STRIPES", "0"), absent);
        assert_eq!(with("BWCOMPAT_VIEW_STRIPES", "1"), absent);
        assert_eq!(with("BwCompat_View_Stripes", "1"), absent);
        assert_ne!(with("BWCOMPAT_VIEW_STRIPES_EXTRA", "1"), absent);
    }

    #[test]
    fn runtime_changes_reuse_entries_but_description_inputs_do_not() {
        let base = parts();
        let bytes = encode(&base.identity(), vec![(name(1), name(2))]);
        let with = |key: &str| {
            let mut changed = base.clone();
            changed.env.extend(blob_env([(OsString::from(key), OsString::from("1"))].into_iter()));
            decode(&bytes, &changed.identity())
        };
        for key in [
            "BWCOMPAT_HDR_PAPER_WHITE", "BWCOMPAT_HDR_MAX_NITS", "BWCOMPAT_HDR_REFRESH",
            "BWCOMPAT_NO_TEARING", "BWCOMPAT_PERF_OVERLAY", "BWCOMPAT_PANEL_SCALE", "BWCOMPAT_HUD_PLACEMENT", "BWCOMPAT_PERF_MINI", "BWCOMPAT_PANEL_CORNER", "BWCOMPAT_PANEL_SMALL_DETAIL", "BWCOMPAT_OVERLAY_THEME", "BWCOMPAT_DLSS_PRESET",
            "BWCOMPAT_XESS_FG", "BwCompat_Input_Script", "BWCOMPAT_PROMPTS", "BWCOMPAT_MNK_BINDINGS", "BWCOMPAT_DS_TRIGGERS",
            "BWCOMPAT_DS_TRIGGER_STRENGTH", "BWCOMPAT_DS_TRIGGER_RUMBLE", "BWCOMPAT_DS_HAPTICS", "BWCOMPAT_DS_LIGHTBAR", "BWCOMPAT_DS_BT_WAIT_OPT",
            "BWCOMPAT_DS_TOUCHPAD", "BWCOMPAT_DS_SDL", "BWCOMPAT_OWNED", "BWCOMPAT_DSTORAGE_CACHE_GB", "BWCOMPAT_DSTORAGE_PRIORITY",
            "BWCOMPAT_SUBRENDER_WORKERS", "BWCOMPAT_ADAPTIVE_MIP_LIMITS",
            "BWCOMPAT_ASYNC_COMPUTE", "BWCOMPAT_HOST_RAM_FLOOR_MB", "BWCOMPAT_RECORD_PRIORITY", "BWCOMPAT_TEXTURE_AT_CACHE",
            "BWCOMPAT_TITLE_PRIORITY_MAX", "BWCOMPAT_CORES", "BWCOMPAT_AUDIO_CORES", "BWCOMPAT_AUDIO_LOGICAL_CAP",
            "BWCOMPAT_AUDIO_MMCSS", "BWCOMPAT_AUDIO_TIMING",
            "BWCOMPAT_MIXER_CADENCE", "BWCOMPAT_PIPELINE_RECOVERY", "BWCOMPAT_RAIN_FIX", "BWCOMPAT_FULL_REFLECTIONS",
            "BWCOMPAT_PIPELINE_WORKERS", "BWCOMPAT_IN_WORLD_PIPELINE_WORKERS", "BWCOMPAT_PRELOAD_THREADS", "BWCOMPAT_PRELOAD_CPU",
            "BWCOMPAT_NV_COMPILER_PRIO", "BWCOMPAT_LAZY_PIPELINES", "BWCOMPAT_LAZY_DRAWN_REPLAY",
            "BWCOMPAT_CUT_PSO_PRELOAD", "BWCOMPAT_WARM_SIBLINGS",
            "BWCOMPAT_DEVICE_AHEAD",
            "BWCOMPAT_DATA_DIR", "BWCOMPAT_TILES_AFTER_COPIES", "BWCOMPAT_COMPILER_GUARD", "BWCOMPAT_AMD_FAST_FP",
            "BWCOMPAT_SHADOW_SLABS", "BWCOMPAT_COPY_SLAB", "BWCOMPAT_DEFER_LISTS", "BWCOMPAT_ALLOCATOR_RESETS",
            "BWCOMPAT_DLSS_BIAS_MASK", "BWCOMPAT_ALIAS_SHARE", "BWCOMPAT_ALIAS_OWN", "BWCOMPAT_ALIAS_WHOLE", "BWCOMPAT_ALIAS_SHARE_MIN",
            "BWCOMPAT_THIN_STREAM_YIELD", "BWCOMPAT_THIN_THREADS", "BWCOMPAT_THIN_EARLY_PRIORITY", "BWCOMPAT_THIN_LARGEST_FIRST", "BWCOMPAT_THIN_TRACE_MS",
            "BWCOMPAT_THIN_QUANTUM", "BWCOMPAT_THIN_BACKLOG", "BWCOMPAT_INDIRECT_HEADROOM", "BWCOMPAT_CULL_TRACE",
            "BWCOMPAT_DRIVER_CACHE_TRIM", "BWCOMPAT_KEEP_MIN_FREE_MB", "BWCOMPAT_INFLATE_CACHE_MB", "BWCOMPAT_INFLATE_CACHE_OLD", "BWCOMPAT_INFLATE_STATS", "BWCOMPAT_ARENA_KEEP",
            "BWCOMPAT_CAPTURE", "BWCOMPAT_CAPTURE_FULLRES", "BWCOMPAT_CAPTURE_WORLD", "BWCOMPAT_CAPTURE_WORLD_EVERY",
            "BWCOMPAT_CAPTURE_FRAMES",
            "BWCOMPAT_REPLAY_CAPTURE", "BWCOMPAT_REPLAY_AFTER", "BWCOMPAT_REPLAY_LIVE", "BWCOMPAT_REPLAY_UNPACED",
            "BWCOMPAT_TABLE_REPLAY_CAPTURE", "BWCOMPAT_TABLE_REPLAY_AFTER",
            "BWCOMPAT_RR_FRESH_FRAMES", "BWCOMPAT_PSO_BIND_TRACE_US", "BWCOMPAT_PSO_PREBIND", "BWCOMPAT_PSO_PREBIND_DRAW",
            "BWCOMPAT_RR_FRESH_FRAMES", "BWCOMPAT_PSO_BIND_TRACE_US", "BWCOMPAT_PSO_PREBIND",
            "BWCOMPAT_CREATE_REPEATS",
            "BWCOMPAT_FRAME_RATE", "BWCOMPAT_MEM_LOG", "BWCOMPAT_LOG_FILE",
            "BWCOMPAT_TRANSITION_RUNS", "BWCOMPAT_COALESCE_LIST_BARRIERS",
            "BWCOMPAT_DLSS_PATH", "BWCOMPAT_FSR_PATH", "BWCOMPAT_XESS_PATH",
            "BWCOMPAT_STRIPED_SWEEP", "BWCOMPAT_UPLOAD_TAILS",
            "BWCOMPAT_TWIN_FAST", "BWCOMPAT_TWIN_OPT", "BWCOMPAT_TWIN_SCOPED", "BWCOMPAT_COPYBACK_OPT", "BWCOMPAT_ASYNC_SCHED_OPT",
            "BWCOMPAT_RT_BATCH_OPT", "BWCOMPAT_MIPS_BURST_MIN", "BWCOMPAT_MIPS_FRAME_BUDGET_MB",
            "BWCOMPAT_DRIVER_CACHE_TRIM_PRESSURE", "BWCOMPAT_PAGER_BG_DECOMMIT", "BWCOMPAT_CARD_HEAP_PREFILL", "BWCOMPAT_ALLOCATOR_LAZY_RESET",
            "BWCOMPAT_DISABLE_ECOQOS", "BWCOMPAT_PROMOTED_STAGE_CACHE",
            "BWCOMPAT_SUBMIT_AHEAD_UNTHROTTLE", "BWCOMPAT_DRAW_FAST_BINDINGS",
            "BWCOMPAT_HEAP_FAST_DRAIN", "BWCOMPAT_HEAP_DIRECT_STRIPES",
            "BWCOMPAT_THIN_TAKEOVER", "BWCOMPAT_ADAPTIVE_SPIN",
            "BWCOMPAT_DSTORAGE_PREFETCH_VIEWS", "BWCOMPAT_GPU_DETILE_SCRATCH_AMPLE",
            "BWCOMPAT_QUAD_VARIANT_WAIT_BOUNDED", "BWCOMPAT_QUAD_VARIANT_WAIT_MS",
            "BWCOMPAT_IN_WORLD_WORKERS_WIDE", "BWCOMPAT_TWIN_STRIPS", "BWCOMPAT_TWIN_VERSIONING",
            "BWCOMPAT_VIEW_IDLE_FRAMES", "BWCOMPAT_WATCH_PARALLEL", "BWCOMPAT_WATCH_PRUNE",
            "BWCOMPAT_SHADOW_DYNAMIC_COPY", "BWCOMPAT_HEAPFEED_COALESCE", "BWCOMPAT_HEAPFEED_SMALL_MAX",
            "BWCOMPAT_SUBRENDER_FIFO_RESERVE", "BWCOMPAT_XMA_PRIORITY",
            "BWCOMPAT_TEXEVENT_THREADS", "BWCOMPAT_XMA_SIMD",
            "BWCOMPAT_SUBRENDER_LPT", "BWCOMPAT_SUBRENDER_FAST_POP", "BWCOMPAT_SUBRENDER_A2_FIRST",
            "BWCOMPAT_SUBRENDER_BOOST_PRIORITY",
            "BWCOMPAT_LPT_HOIST_DEP", "BWCOMPAT_LPT_DYNAMIC_POP",
            "BWCOMPAT_LIGHTING_SPLIT", "BWCOMPAT_LIGHTING_SPLIT_3WAY", "BWCOMPAT_LIGHTING_SPLIT_4WAY",
            "BWCOMPAT_LIGHTING_3WAY_SYNC", "BWCOMPAT_LIGHTING_BOOST", "BWCOMPAT_LIGHTING_PROF",
            "BWCOMPAT_P11_SPLIT", "BWCOMPAT_RT_PHASE_BOOST",
            "BWCOMPAT_SEND_AS_PREPARED", "BWCOMPAT_SEND_AS_PREPARED_PARTS", "BWCOMPAT_SEND_AS_PREPARED_MIN_WEIGHT",
            "BWCOMPAT_SWAP_BUFFERS", "BWCOMPAT_FLIP_REBASE",
            "BWCOMPAT_UPLOAD_OVERLAP", "BWCOMPAT_BUFFER_COPY_UNGATED",
            "BWCOMPAT_DEFER_POOL_RESET", "BWCOMPAT_PLACED_RECLAIM",
            "BWCOMPAT_SMALL_CARD_HEADROOM", "BWCOMPAT_REFLEX_FRAME_LIMIT",
            "BWCOMPAT_XMEM_LAZY_COMMIT", "BWCOMPAT_ALLOCATOR_RETIRE", "BWCOMPAT_SPARE_IDLE_TRIM",
            "BWCOMPAT_DRIVER_CACHE_TRIM_AFTER_STARTUP", "BWCOMPAT_IA_DEDUP",
            "BWCOMPAT_PLACED_UNMAP_EVICT", "BWCOMPAT_SHADOW_UNMAP_DROP", "BWCOMPAT_SLAB_REUSE",
            "BWCOMPAT_BUFFER_SEQ_ISOLATE", "BWCOMPAT_MIPS_FAST_EMPTY_DRAIN", "BWCOMPAT_WCDEMAND_FAST", "BWCOMPAT_WC_KEEP",
            "BWCOMPAT_OPT_RELEASE_HELD", "BWCOMPAT_OPT_VIEW_MIRROR", "BWCOMPAT_OPT_FAST_HEAP_TABLES",
            "BWCOMPAT_HOST_BOUNDED_REAP", "BWCOMPAT_RESIDENCY_PRIORITY",
            "BWCOMPAT_DSTORAGE_FAST_EMPTY_PROBE", "BWCOMPAT_DSTORAGE_SKIP_EMPTY_WAKE",
            "BWCOMPAT_DSTORAGE_LOW_IO_PRIO", "BWCOMPAT_DSTORAGE_MIP_NORMAL_PRIO",
            "BWCOMPAT_S3_FAST_CLEAR", "BWCOMPAT_ALLOCATOR_POOL_OPT", "BWCOMPAT_ALLOCATOR_AFFINE",
            "BWCOMPAT_TWIN_SKIP_CLEAN", "BWCOMPAT_RT_BARRIER_COALESCE", "BWCOMPAT_LIST_START_DEDUP",
            "BWCOMPAT_DLSS_SANITIZE", "BWCOMPAT_GATHER_BARRIERS", "BWCOMPAT_BIND_PLAN", "BWCOMPAT_DESC_BATCH_32",
            "BWCOMPAT_CONST_RAW_SRV_CACHE", "BWCOMPAT_PLACED_WORDS_FAST", "BWCOMPAT_SUBMIT_AHEAD_WAIT",
            "BWCOMPAT_VRAM_TRIM", "BWCOMPAT_OVERLAY_PAD_CHORD", "BWCOMPAT_ACHIEVEMENTS",
            "BWCOMPAT_RESIDENCY_RECLAIM", "BWCOMPAT_FIRST_LOAD_HEADROOM_MB",
            "BWCOMPAT_INDIRECT_ADAPTIVE_SPLIT", "BWCOMPAT_SL_REFLEX_MARKERS_OPT", "BWCOMPAT_SL_REFLEX_SLEEP",
            "BWCOMPAT_COALESCE_REPEAT_BARRIERS", "BWCOMPAT_TWIN_LEDGER", "BWCOMPAT_XESS_ALLOW_TEARING",
            "BWCOMPAT_FRAME_CATCH_UP", "BWCOMPAT_GEOMETRY_CHUNK_MB", "BWCOMPAT_MODS_DISABLE_JOB_HOOKS",
            "BWCOMPAT_PATCH_INSERTQ", "BWCOMPAT_TEXTURE_BIAS", "BWCOMPAT_ANISO_16", "BWCOMPAT_SAMPLER_ONE_TAP",
            "BWCOMPAT_HDR_BRIGHTNESS", "BWCOMPAT_MODS_KEEP_JOB_HOOKS", "BWCOMPAT_HELD_RUN_MERGE",
            "BWCOMPAT_RECOMP", "BWCOMPAT_RECOMP_TABLES", "BWCOMPAT_RECOMP_TUPDATE_OPT", "BWCOMPAT_RECOMP_LOOKUP",
            "BWCOMPAT_TLS_ELIDE", "BWCOMPAT_TLS_KEEP_INDEX", "BWCOMPAT_TLS_LEGACY_47118ED",
            "BWCOMPAT_PSO_CACHE", "BWCOMPAT_PSO_CACHE_VERIFY", "BWCOMPAT_CAS_TO_LOCK_ADD", "BWCOMPAT_RAGE_REFCOUNT_PATCH",
            "BWCOMPAT_RT_COLLECTOR_PREFETCH", "BWCOMPAT_FAST_SCAN_4D9D9F0", "BWCOMPAT_FAST_SCAN_4DA9EC0",
            "BWCOMPAT_DIV4_PATCH", "BWCOMPAT_FAST_TANF", "BWCOMPAT_ANIM_LPT_PRIO", "BWCOMPAT_STREAM_BIT_TEST_OR",
            "BWCOMPAT_RECORD_POOL",
            "BWCOMPAT_PARALLEL_HEAP_PASS", "BWCOMPAT_HEAP_PASS_TRACE_MS", "BWCOMPAT_DESC_LEND", "BWCOMPAT_DESC_WAIT_MS",
            "BWCOMPAT_DESC_HOLD",
        ] {
            let entries = with(key).unwrap_or_else(|| panic!("{key} invalidated the manifest"));
            assert_eq!(entries.get(&name(1)), Some(&name(2)));
        }
        for key in [
            "BWCOMPAT_INPUT_SCRIPT_2", "BWCOMPAT_DS_UNKNOWN", "BWCOMPAT_MIP_BIAS", "BWCOMPAT_SHADER_REPLACE", "BWCOMPAT_DLSS_INT8",
            "BWCOMPAT_MODS_DIR", "BWCOMPAT_NO_MODS", "BWCOMPAT_MNK",
            "BWCOMPAT_CAPTURE_UNKNOWN", "BWCOMPAT_CAPTURE_WORLD_UNKNOWN", "BWCOMPAT_CAPTUREX",
            "BWCOMPAT_REPLAY_UNKNOWN", "BWCOMPAT_TABLE_REPLAY_UNKNOWN",
            "BWCOMPAT_FSR_PATH_EXTRA",
            "BWCOMPAT_MIXER_CADENCE_UNKNOWN", "BWCOMPAT_PIPELINE_RECOVERY_UNKNOWN",
            "BWCOMPAT_FRAME_RATE_UNKNOWN", "BWCOMPAT_MEM_LOG_UNKNOWN",
            "BWCOMPAT_SEND_AS_PREPARED_UNKNOWN",
            "BWCOMPAT_SWAP_BUFFERS_UNKNOWN", "BWCOMPAT_FLIP_REBASE_UNKNOWN",
            "BWCOMPAT_XMEM_LAZY_COMMIT_UNKNOWN", "BWCOMPAT_ALLOCATOR_RETIRE_UNKNOWN",
            "BWCOMPAT_MFG_UNLOCKER", "BWCOMPAT_RT", "BWCOMPAT_AMD_GLASS_PREPASS", "VKD3D_CONFIG",
            "BWCOMPAT_SHADER_REPLACE_SKIP", crate::pipeline::PROMOTED_CBV_BOUNDS_ENV, "BWCOMPAT_MESH_TRIM",
            "BWCOMPAT_SHADER_REPLACE_SKIP", "BWCOMPAT_STEADY_SHADOW_EDGES", crate::pipeline::PROMOTED_CBV_BOUNDS_ENV,
        ] {
            assert!(with(key).is_none(), "{key} must stay in the identity");
        }
    }

    #[test]
    fn runtime_knobs_never_name_a_description_input() {
        let inputs = bwcompat_shader::SWITCHES.iter().copied().chain(["BWCOMPAT_SHADER_REPLACE", "BWCOMPAT_PIPELINE_BLOBS"]);
        for input in inputs {
            assert!(affects_blobs(OsStr::new(input)), "{input} is left out of the identity");
            assert!(!RUNTIME_ONLY.contains(&input), "{input} is listed as runtime-only");
        }
        for knob in RUNTIME_ONLY {
            assert!(!affects_blobs(OsStr::new(knob)), "{knob}");
        }
    }

    #[test]
    fn runtime_only_switches_are_listed_once() {
        let mut seen = std::collections::HashSet::new();
        for knob in RUNTIME_ONLY {
            assert!(seen.insert(*knob), "{knob} is listed twice");
        }
        for knob in [
            "BWCOMPAT_BUFFER_SEQ_ISOLATE", "BWCOMPAT_MIPS_FAST_EMPTY_DRAIN", "BWCOMPAT_WCDEMAND_FAST", "BWCOMPAT_WC_KEEP",
            "BWCOMPAT_OPT_RELEASE_HELD", "BWCOMPAT_OPT_VIEW_MIRROR", "BWCOMPAT_OPT_FAST_HEAP_TABLES",
            "BWCOMPAT_HOST_BOUNDED_REAP", "BWCOMPAT_RESIDENCY_PRIORITY",
            "BWCOMPAT_DSTORAGE_FAST_EMPTY_PROBE", "BWCOMPAT_DSTORAGE_SKIP_EMPTY_WAKE",
            "BWCOMPAT_DSTORAGE_LOW_IO_PRIO", "BWCOMPAT_DSTORAGE_MIP_NORMAL_PRIO",
            "BWCOMPAT_S3_FAST_CLEAR", "BWCOMPAT_ALLOCATOR_POOL_OPT", "BWCOMPAT_ALLOCATOR_AFFINE",
            "BWCOMPAT_TWIN_SKIP_CLEAN", "BWCOMPAT_RT_BARRIER_COALESCE", "BWCOMPAT_LIST_START_DEDUP",
            "BWCOMPAT_DLSS_SANITIZE", "BWCOMPAT_GATHER_BARRIERS", "BWCOMPAT_BIND_PLAN", "BWCOMPAT_DESC_BATCH_32",
            "BWCOMPAT_CONST_RAW_SRV_CACHE", "BWCOMPAT_PLACED_WORDS_FAST", "BWCOMPAT_SUBMIT_AHEAD_WAIT",
            "BWCOMPAT_VRAM_TRIM", "BWCOMPAT_OVERLAY_PAD_CHORD", "BWCOMPAT_ACHIEVEMENTS",
            "BWCOMPAT_RESIDENCY_RECLAIM", "BWCOMPAT_FIRST_LOAD_HEADROOM_MB",
            "BWCOMPAT_INDIRECT_ADAPTIVE_SPLIT", "BWCOMPAT_SL_REFLEX_MARKERS_OPT", "BWCOMPAT_SL_REFLEX_SLEEP",
            "BWCOMPAT_COALESCE_REPEAT_BARRIERS", "BWCOMPAT_TWIN_LEDGER", "BWCOMPAT_XESS_ALLOW_TEARING",
            "BWCOMPAT_FRAME_CATCH_UP", "BWCOMPAT_GEOMETRY_CHUNK_MB", "BWCOMPAT_MODS_DISABLE_JOB_HOOKS",
            "BWCOMPAT_PATCH_INSERTQ", "BWCOMPAT_CORES", "BWCOMPAT_TEXTURE_BIAS", "BWCOMPAT_ANISO_16", "BWCOMPAT_SAMPLER_ONE_TAP",
            "BWCOMPAT_HDR_BRIGHTNESS", "BWCOMPAT_MODS_KEEP_JOB_HOOKS", "BWCOMPAT_HELD_RUN_MERGE",
            "BWCOMPAT_RECOMP", "BWCOMPAT_TLS_ELIDE", "BWCOMPAT_TLS_KEEP_INDEX", "BWCOMPAT_TLS_LEGACY_47118ED",
            "BWCOMPAT_PSO_CACHE", "BWCOMPAT_RECORD_POOL", "BWCOMPAT_STREAM_BIT_TEST_OR",
            "BWCOMPAT_COLD_PSO_EVICT", "BWCOMPAT_COLD_PSO_AFTER_S", "BWCOMPAT_THIN_WAIT_HELP",
            "BWCOMPAT_SHORT_SLEEP_HIRES", "BWCOMPAT_DS_SPEAKER", "BWCOMPAT_CS_SPIN_FLOOR", "BWCOMPAT_WAIT_SPIN_US",
            "BWCOMPAT_AUDIO_PACER_HIRES", "BWCOMPAT_JOB_FUTEX", "BWCOMPAT_TTAS_SPINFIX", "BWCOMPAT_JOIN_WAKE",
            "BWCOMPAT_JOINWAKE_5DF640", "BWCOMPAT_PHASE_AWARE_SPIN", "BWCOMPAT_SYSDEP_LINKED_RECHECK",
            "BWCOMPAT_PARALLEL_HEAP_PASS", "BWCOMPAT_HEAP_PASS_TRACE_MS", "BWCOMPAT_DESC_LEND", "BWCOMPAT_DESC_WAIT_MS",
            "BWCOMPAT_DESC_HOLD",
        ] {
            assert!(RUNTIME_ONLY.contains(&knob), "{knob} must be runtime-only");
        }
    }

    fn name(n: u8) -> [u8; 16] {
        [n; 16]
    }

    fn fixture(label: &str) -> io::Result<PathBuf> {
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("bwcompat-manifest-{label}-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir)?;
        Ok(dir)
    }

    #[test]
    fn shared_blob_directory_keeps_both_identities_across_a_b_a() -> io::Result<()> {
        let dir = fixture("shared")?;
        let identity = |mods: &str| {
            let mut p = parts();
            p.env = blob_env([(OsString::from("BWCOMPAT_MODS_DIR"), OsString::from(mods))].into_iter());
            p.identity()
        };
        let a = identity("mods/a");
        let b = identity("mods/b");
        assert_ne!(a, b);
        for (id, blob) in [(a, name(2)), (b, name(3))] {
            let (loaded, _) = load_from(&dir, id, Mode::On);
            assert!(state(&loaded).entries.is_empty());
            assert!(flush_loaded(&loaded).is_none());
            *state(&loaded) = State { entries: Entries::from([(name(1), blob)]), dirty: true };
            assert_eq!(flush_loaded(&loaded).unwrap()?, 1);
        }
        for (id, blob) in [(a, name(2)), (b, name(3))] {
            let (loaded, _) = load_from(&dir, id, Mode::On);
            let listed = state(&loaded).entries.get(&name(1)).copied();
            assert_eq!(listed, Some(blob));
            assert_eq!(warm_decision(loaded.mode, true, listed.is_some(), false), Warm::Normal);
            assert_eq!(warm_decision(loaded.mode, true, listed.is_some(), true), Warm::Skip);
            assert!(flush_loaded(&loaded).is_none());
        }
        assert_eq!(std::fs::read_dir(&dir)?.count(), 2);
        std::fs::remove_dir_all(dir)
    }

    #[test]
    fn v1_is_never_imported_or_overwritten_even_when_publication_retries() -> io::Result<()> {
        let dir = fixture("rollback")?;
        let identity = parts().identity();
        let hex = blake3::Hash::from_bytes(identity).to_hex();
        let v1_paths = [dir.join("warm-manifest-v1.bin"), dir.join(format!("warm-manifest-v1-{hex}.bin"))];
        let mut v1 = b"VICMAN01".to_vec();
        v1.extend_from_slice(&identity);
        v1.extend_from_slice(&name(1));
        v1.extend_from_slice(&name(2));
        for path in &v1_paths {
            std::fs::write(path, &v1)?;
        }

        let (loaded, found) = load_from(&dir, identity, Mode::Verify);
        assert_eq!(found, "none");
        assert_eq!(loaded.path, dir.join(format!("warm-manifest-v3-{hex}.bin")));
        assert!(state(&loaded).entries.is_empty());
        assert!(flush_loaded(&loaded).is_none());
        *state(&loaded) = State { entries: Entries::from([(name(1), name(3))]), dirty: true };
        // Block the final rename after the temporary file was written.
        std::fs::create_dir(&loaded.path)?;
        assert!(flush_loaded(&loaded).unwrap().is_err());
        assert!(state(&loaded).dirty);
        assert_eq!(std::fs::read_dir(&dir)?.count(), 3);
        std::fs::remove_dir(&loaded.path)?;
        assert_eq!(flush_loaded(&loaded).unwrap()?, 1);
        let bytes = encode(&identity, vec![(name(1), name(3))]);
        for _ in 0..2 {
            let (again, found) = load_from(&dir, identity, Mode::On);
            assert_eq!(found, "current");
            assert_eq!(state(&again).entries.get(&name(1)), Some(&name(3)));
            assert!(flush_loaded(&again).is_none());
            assert_eq!(std::fs::read(&loaded.path)?, bytes);
        }
        for path in v1_paths {
            assert_eq!(std::fs::read(path)?, v1);
        }
        std::fs::remove_dir_all(dir)
    }

    #[test]
    fn damaged_manifest_rebuilds_from_new_descriptions_only() -> io::Result<()> {
        let dir = fixture("recovery")?;
        let id = parts().identity();
        let path = manifest_path(&dir, &id);
        std::fs::create_dir(&path)?;
        let (unreadable, _) = load_from(&dir, id, Mode::On);
        assert!(state(&unreadable).entries.is_empty());
        assert!(flush_loaded(&unreadable).is_none());
        std::fs::remove_dir(&path)?;
        let mut damaged = encode(&id, vec![(name(1), name(2)), (name(5), name(6))]);
        let mut truncated = damaged.clone();
        truncated.drain(HEADER + RECORD..HEADER + 2 * RECORD);
        damaged[HEADER + RECORD + 16] ^= 1;
        for bytes in [damaged, truncated, vec![0; HEADER - 1], encode(&[8; IDENTITY], vec![(name(1), name(3))])] {
            std::fs::write(&path, bytes)?;
            let (loaded, found) = load_from(&dir, id, Mode::On);
            assert_eq!(found, "invalid manifest");
            assert!(state(&loaded).entries.is_empty());
            let listed = state(&loaded).entries.contains_key(&name(1));
            assert_eq!(warm_decision(loaded.mode, true, listed, true), Warm::Normal);
            assert!(flush_loaded(&loaded).is_none());
            *state(&loaded) = State { entries: Entries::from([(name(1), name(4))]), dirty: true };
            assert_eq!(flush_loaded(&loaded).unwrap()?, 1);
            let (recovered, _) = load_from(&dir, id, Mode::On);
            assert_eq!(state(&recovered).entries, Entries::from([(name(1), name(4))]));
            assert!(flush_loaded(&recovered).is_none());
        }
        std::fs::remove_dir_all(dir)
    }

    #[test]
    fn publication_bounds_only_recognized_manifests() -> io::Result<()> {
        use std::time::{Duration, UNIX_EPOCH};
        let dir = fixture("retention")?;
        let old = |i: usize| manifest_path(&dir, &[i as u8; IDENTITY]);
        for i in 1..=KEEP_MANIFESTS + 1 {
            std::fs::write(old(i), encode(&[i as u8; IDENTITY], vec![]))?;
            let time = UNIX_EPOCH + Duration::from_secs(1_700_000_000 + i as u64 * 60);
            File::options().write(true).open(old(i))?.set_modified(time)?;
        }
        let hex = blake3::Hash::from_bytes([92; IDENTITY]).to_hex();
        let untouched = [
            dir.join("warm-manifest-v1.bin"),
            dir.join(format!("warm-manifest-v1-{hex}.bin")),
            old(90),
            old(91).with_extension("123.tmp"),
        ];
        for path in &untouched {
            std::fs::write(path, encode(&[92; IDENTITY], vec![]))?;
            File::options().write(true).open(path)?.set_modified(UNIX_EPOCH + Duration::from_secs(1_600_000_000))?;
        }
        std::fs::create_dir(old(93))?;
        // The oldest file is still in use, without any new entries to save.
        let (warm, found) = load_from(&dir, [1; IDENTITY], Mode::On);
        assert_eq!(found, "current");
        assert!(flush_loaded(&warm).is_none());
        let (loaded, _) = load_from(&dir, [99; IDENTITY], Mode::On);
        state(&loaded).dirty = true;
        assert_eq!(flush_loaded(&loaded).unwrap()?, 0);
        assert!(loaded.path.is_file());
        for i in 1..=KEEP_MANIFESTS + 1 {
            assert_eq!(old(i).is_file(), i == 1 || i > 3, "file {i}");
        }
        assert!(old(93).is_dir());
        assert!(untouched.iter().all(|path| path.is_file()));
        std::fs::remove_dir_all(dir)
    }

    #[test]
    fn manifest_only_checkpoint_retries_after_a_write_error() -> io::Result<()> {
        let nonce = std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("bwcompat-checkpoint-{}-{nonce}", std::process::id()));
        let entries = Entries::from([(name(1), name(2))]);
        let (loaded, _) = load_from(&dir, [7; IDENTITY], Mode::On);
        *state(&loaded) = State { entries: entries.clone(), dirty: true };
        // A file in the directory's place forces a real failed write.
        std::fs::write(&dir, b"occupied")?;
        assert!(flush_loaded(&loaded).unwrap().is_err());
        assert!(state(&loaded).dirty);
        std::fs::remove_file(&dir)?;
        assert_eq!(flush_loaded(&loaded).unwrap()?, 1);
        assert_eq!(decode(&std::fs::read(&loaded.path)?, &loaded.identity), Some(entries));
        assert!(!state(&loaded).dirty);
        assert!(flush_loaded(&loaded).is_none());
        std::fs::remove_file(&loaded.path)?;
        std::fs::remove_dir(dir)
    }

    #[test]
    fn v2_round_trips_deterministically_and_replaces_the_whole_file() -> io::Result<()> {
        let identity = [7u8; IDENTITY];
        let entries = vec![(name(1), name(2)), (name(3), name(4)), (name(5), name(6))];
        let bytes = encode(&identity, entries.clone());
        assert_eq!(bytes.len(), HEADER + 3 * RECORD + blake3::OUT_LEN);
        let (body, digest) = bytes.split_at(HEADER + 3 * RECORD);
        assert_eq!(&body[..MAGIC_V3.len()], b"VICMAN03");
        assert_eq!(digest, blake3::hash(body).as_bytes());
        let expected: Entries = entries.iter().copied().collect();
        assert_eq!(decode(&bytes, &identity), Some(expected));
        assert_eq!(bytes, encode(&identity, entries.iter().rev().copied().collect()));
        assert_eq!(decode(&bytes, &[8u8; IDENTITY]), None);
        let empty = encode(&identity, vec![]);
        assert_eq!(decode(&empty, &identity), Some(Entries::new()));

        let dir = fixture("replace")?;
        let path = manifest_path(&dir, &identity);
        write_whole(&path, &bytes)?;
        write_whole(&path, &empty)?;
        assert_eq!(std::fs::read(&path)?, empty);
        assert_eq!(std::fs::read_dir(&dir)?.count(), 1, "no temporary file left");
        std::fs::remove_dir_all(dir)
    }

    #[test]
    fn any_damaged_byte_truncation_or_suffix_rejects_the_whole_snapshot() {
        let id = parts().identity();
        let mut bytes = encode(&id, vec![(name(1), name(2)), (name(3), name(4))]);
        for i in 0..bytes.len() {
            assert!(decode(&bytes[..i], &id).is_none(), "truncated to {i} bytes");
            bytes[i] ^= 1;
            assert!(decode(&bytes, &id).is_none(), "flipped byte {i}");
            bytes[i] ^= 1;
        }
        for n in 1..=RECORD {
            bytes.push(9);
            assert!(decode(&bytes, &id).is_none(), "{n} extra bytes");
        }
    }

    #[test]
    fn even_a_matching_digest_requires_a_v2_header_and_whole_sorted_unique_records() {
        let id = parts().identity();
        let check_invalid = |mut body: Vec<u8>| {
            let digest = blake3::hash(&body);
            body.extend_from_slice(digest.as_bytes());
            assert!(decode(&body, &id).is_none());
        };
        let mut body = encode(&id, vec![(name(1), name(2)), (name(3), name(4))]);
        body.truncate(HEADER + 2 * RECORD);
        let mut v1 = body.clone();
        v1[..MAGIC.len()].copy_from_slice(b"VICMAN01");
        check_invalid(v1);
        // v2 remains readable for backwards compatibility when its digest matches.
        let mut v2 = body.clone();
        v2[..MAGIC.len()].copy_from_slice(b"VICMAN02");
        let v2_digest = blake3::hash(&v2);
        v2.extend_from_slice(v2_digest.as_bytes());
        assert!(decode(&v2, &id).is_some());
        let mut torn = body.clone();
        torn.pop();
        check_invalid(torn);
        body[HEADER..HEADER + 16].copy_from_slice(&name(3));
        check_invalid(body.clone());
        body[HEADER..HEADER + 16].copy_from_slice(&name(5));
        check_invalid(body);
    }

    #[test]
    fn only_32_hex_digit_keys_and_names_are_kept() {
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        assert_eq!(hex16(key).map(|b| to_hex(&b)).as_deref(), Some(key));
        let mut entries = Entries::new();
        assert!(note_into(&mut entries, key, name));
        assert!(!note_into(&mut entries, key, name), "the same entry is no change");
        for bad in [
            "",
            "abc",
            "0123456789abcdef0123456789abcde",
            "0123456789abcdef0123456789abcdef0",
            "0123456789ABCDEF0123456789abcdef",
            "0123456789abcdef0123456789abcdeg",
        ] {
            assert_eq!(hex16(bad), None, "{bad:?}");
            assert!(!note_into(&mut entries, bad, name));
            assert!(!note_into(&mut entries, key, bad));
        }
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn a_name_of_this_runs_own_is_never_kept_and_drops_the_entry() {
        let key = "0123456789abcdef0123456789abcdef";
        let name = "fedcba9876543210fedcba9876543210";
        let later = "00112233445566778899aabbccddeeff";
        let mut entries = Entries::new();
        assert!(!described_into(&mut entries, key, Some(name), true));
        assert!(described_into(&mut entries, key, Some(name), false));
        assert!(!described_into(&mut entries, key, None, false));
        assert!(described_into(&mut entries, key, Some(later), true));
        assert!(entries.is_empty());
    }

    #[test]
    fn the_decision_passes_over_only_a_listed_blob_only_pipeline_on_disk() {
        for mode in [Mode::Off, Mode::On, Mode::Verify] {
            for warming in [false, true] {
                for listed in [false, true] {
                    for on_disk in [false, true] {
                        let expected = match (mode, warming && listed && on_disk) {
                            (Mode::On, true) => Warm::Skip,
                            (Mode::Verify, true) => Warm::Verify,
                            _ => Warm::Normal,
                        };
                        assert_eq!(warm_decision(mode, warming, listed, on_disk), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn retranslate_only_forces_normal_decision_to_retranslate_and_reuse_blobs() {
        assert_eq!(
            warm_decision_for_cache_mode(
                Mode::On,
                bwcompat_pipeline::CacheMode::RetranslateOnly,
                true,
                true,
                true
            ),
            Warm::Normal
        );
        assert_eq!(
            warm_decision_for_cache_mode(
                Mode::On,
                bwcompat_pipeline::CacheMode::Normal,
                true,
                true,
                true
            ),
            Warm::Skip
        );
    }

    #[test]
    fn the_switch_reads_off_verify_and_on() {
        let mode = |value: Option<&str>| parse_mode(value.map(OsStr::new));
        for off in ["0", "off", "OFF", " false ", "no", "No", "0\r"] {
            assert_eq!(mode(Some(off)), Mode::Off, "{off:?}");
        }
        assert_eq!(mode(Some("verify")), Mode::Verify);
        assert_eq!(mode(Some(" Verify")), Mode::Verify);
        for on in [None, Some("1"), Some(""), Some(" "), Some("on"), Some("TRUE"), Some("yes")] {
            assert_eq!(mode(on), Mode::On, "{on:?}");
        }
        for bogus in ["2", "disabled", "verify-all", "\"0\""] {
            assert_eq!(mode(Some(bogus)), Mode::On, "{bogus:?}");
        }
    }
}
