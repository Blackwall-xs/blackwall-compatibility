//! Xbox Series shaders to host shaders.
//!
//! An Xbox Series shader is a standard DXBC container ([`dxbc`]). Its `DXIL`
//! part ([`dxil`]) may carry Xbox additions around the LLVM bitcode: an
//! `XDAT` table before it indexing blobs after it, among them `xbop`
//! (compiler options) and the zlib-compressed GFX10 code. The bitcode may use
//! console-only intrinsics, so the GFX10 code is translated in general.

pub mod bvh;
pub mod dxbc;
pub mod dxil;
pub mod emit;
pub mod gfx10;
pub mod io;
pub mod ir;
pub mod native;
pub mod resource;
pub mod spill;
pub mod structure;
pub mod tile_alloc;

pub use dxbc::{Container, FourCC, Part};
pub use dxil::{DxilProgram, ShaderKind, XboxExtras};
pub use native::{
    HwStage, NativeProgram, ResourceType, RootParam, RootType, UsedResource, native_programs,
};

// Adapted from hodenbaer's #1505 (bbc4959765855a2c1938f800e5d4c37eae6aa3af).
/// Pipeline workers catch translation panics and reuse the thread. Restore
/// each temporary mode on unwind too, before another shader can inherit it.
fn with_translation_setting<T: Copy + 'static, R>(
    key: &'static std::thread::LocalKey<std::cell::Cell<T>>,
    value: T,
    f: impl FnOnce() -> R,
) -> R {
    struct Restore<'a, T: Copy>(&'a std::cell::Cell<T>, T);
    impl<T: Copy> Drop for Restore<'_, T> {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }

    key.with(|cell| {
        let _restore = Restore(cell, cell.replace(value));
        f()
    })
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ShaderError {
    #[error("not a DXBC container")]
    NotDxbc,
    #[error("malformed shader: {0}")]
    Malformed(&'static str),
    #[error("GFX10 code at {offset:#x}: {reason}")]
    Isa { offset: usize, reason: &'static str },
    /// Valid code the translator cannot handle yet: an opcode name or a construct.
    #[error("GFX10 code at {offset:#x}: {what} is not supported")]
    Unsupported { offset: usize, what: &'static str },
}

/// The translator's own sources, by which translations kept on disk tell
/// whether this translator made them (`bwcompat-gpu` `shader_cache`): a
/// rebuild that changed no file here keeps them (the fork bwcompat-amd,
/// 4436f8f1). Every source file of the crate but the data files of the
/// rules by hash (`emit/by_hash/*.rs` and `emit/sites/table.rs`, the
/// tables read by the code of `emit::by_hash` and `emit::sites`): each
/// translation is kept by what of them applies to its program instead
/// ([`emit::rules_for`]). The rounded point sampler list is also part of
/// the translator identity to invalidate cached sampling decisions.
pub fn sources() -> &'static [&'static str] {
    &[
        include_str!("bvh.rs"),
        include_str!("dxbc.rs"),
        include_str!("dxil.rs"),
        include_str!("emit/abi.rs"),
        include_str!("emit/alike.rs"),
        include_str!("emit/bitcode.rs"),
        include_str!("emit/bitcode/d2.rs"),
        include_str!("emit/bitcode/lds_preload.rs"),
        include_str!("emit/bitcode/load_vec.rs"),
        include_str!("emit/bitcode/loops.rs"),
        include_str!("emit/bitcode/mesh_fold.rs"),
        include_str!("emit/bitcode/opt.rs"),
        include_str!("emit/bitcode/opt/amd_branches.rs"),
        include_str!("emit/bitcode/opt/bitcode_passes.rs"),
        include_str!("emit/bitcode/opt/bounded_loops.rs"),
        include_str!("emit/bitcode/opt/cbv_remat.rs"),
        include_str!("emit/bitcode/opt/finite_legacy_mul.rs"),
        include_str!("emit/bitcode/opt/flm3.rs"),
        include_str!("emit/bitcode/opt/flm_bounds.rs"),
        include_str!("emit/bitcode/opt/gfx_flow.rs"),
        include_str!("emit/bitcode/opt/guarded.rs"),
        include_str!("emit/bitcode/opt/guarded_facts.rs"),
        include_str!("emit/bitcode/opt/half_lanes.rs"),
        include_str!("emit/bitcode/opt/lanes.rs"),
        include_str!("emit/bitcode/opt/mesh_fold_v2.rs"),
        include_str!("emit/bitcode/opt/pressure.rs"),
        include_str!("emit/bitcode/opt/promoted_rows.rs"),
        include_str!("emit/bitcode/opt/trial.rs"),
        include_str!("emit/bitcode/opt/widen.rs"),
        // A single-wave compute group with a divergent loop barrier can need
        // lane pairs even without an entry in the rules by hash.
        include_str!("emit/bitcode/pairs.rs"),
        include_str!("emit/bitcode/pass.rs"),
        include_str!("emit/bitcode/reuse.rs"),
        include_str!("emit/bitcode/structural.rs"),
        include_str!("emit/bitcode/uniform_analysis.rs"),
        include_str!("emit/bitcode/uniformity.rs"),
        include_str!("emit/bitcode/verify.rs"),
        include_str!("emit/by_hash.rs"),
        include_str!("emit/by_hash/rr_raw.rs"),
        include_str!("emit/by_hash/rounded_point_samples.rs"),
        include_str!("emit/const_fold.rs"),
        include_str!("emit/container.rs"),
        include_str!("emit/counted.rs"),
        include_str!("emit/exchanges.rs"),
        include_str!("emit/f16native.rs"),
        include_str!("emit/halves.rs"),
        include_str!("emit/hdr_join.rs"),
        include_str!("emit/host.rs"),
        include_str!("emit/interphigh.rs"),
        include_str!("emit/join.rs"),
        include_str!("emit/join/hdr_blur_join.ll"),
        include_str!("emit/join/hdr_calibration_join.ll"),
        include_str!("emit/join/hdr_footage_ictcp.ll"),
        include_str!("emit/join/hdr_footage_join.ll"),
        include_str!("emit/join/hdr_join.ll"),
        include_str!("emit/join/hdr_lut_join.ll"),
        include_str!("emit/join/hdr_screenshot_join.ll"),
        include_str!("emit/join/hdr_sdr_decode.ll"),
        include_str!("emit/join/hdr_sdr_encode.ll"),
        include_str!("emit/hdr_join/code.rs"),
        include_str!("emit/hdr_join/composite.rs"),
        include_str!("emit/hdr_join/footage.rs"),
        include_str!("emit/hdr_join/passes.rs"),
        include_str!("emit/hdr_join/sdr_effects.rs"),
        include_str!("emit/lower/hdr.rs"),
        include_str!("emit/intersect.rs"),
        include_str!("emit/lower.rs"),
        include_str!("emit/lower/perm.rs"),
        include_str!("emit/lower/reno4_lut.rs"),
        include_str!("emit/lower/rr_raw.rs"),
        include_str!("emit/made.rs"),
        include_str!("emit/meshcounts.rs"),
        include_str!("emit/meshexact.rs"),
        include_str!("emit/mod.rs"),
        include_str!("emit/own_bits.rs"),
        include_str!("emit/postfx.rs"),
        include_str!("emit/rect.rs"),
        include_str!("emit/rayquery.rs"),
        include_str!("emit/sampler.rs"),
        include_str!("emit/shader.rs"),
        include_str!("emit/shader/nonuniform.rs"),
        include_str!("emit/sites.rs"),
        include_str!("emit/sites/derive.rs"),
        include_str!("emit/sites/local.rs"),
        include_str!("emit/store_provenance.rs"),
        include_str!("emit/threading.rs"),
        include_str!("emit/tile_balance.rs"),
        include_str!("emit/validator.rs"),
        include_str!("emit/wave.rs"),
        include_str!("gfx10/fields.rs"),
        include_str!("gfx10/mod.rs"),
        include_str!("gfx10/opcodes.rs"),
        include_str!("gfx10/sp3.rs"),
        include_str!("io.rs"),
        include_str!("ir.rs"),
        include_str!("lib.rs"),
        include_str!("native.rs"),
        include_str!("resource.rs"),
        include_str!("spill.rs"),
        include_str!("structure.rs"),
        include_str!("tile_alloc.rs"),
    ]
}

/// The switches the translation of a shader reads (`BWCOMPAT_...`): part of
/// what a kept translation was made with. The screen effect options
/// (`BWCOMPAT_DEPTH_OF_FIELD`, `BWCOMPAT_VIGNETTE`, `BWCOMPAT_DARK_EDGES` and their `F10`
/// rows) are not among them: the translator reads none of them, `bwcompat-gpu`'s
/// `shader_cache` takes them from the settings and keys only the programs they change
/// ([`emit::with_postfx_strips`]). Both caches include the effective
/// [`emit::shader_opt`] mask directly, so `BWCOMPAT_AMD_FAST_FP` changes their
/// keys only through that mask.
pub const SWITCHES: &[&str] = &[
    "BWCOMPAT_ABI_WIDE_LOADS",
    "BWCOMPAT_ADA_FEEDBACK",
    "BWCOMPAT_BINDLESS_WIDE",
    "BWCOMPAT_BOUNDED_ROOT_BYTES",
    "BWCOMPAT_BUNDLE_TABLE_SRVS",
    "BWCOMPAT_BVH_FENCES",
    "BWCOMPAT_CLASSIFIER_UINT",
    "BWCOMPAT_COMPACT_TABLES",
    "BWCOMPAT_LEGACY_MUL_FAST",
    "BWCOMPAT_PASS_METADATA",
    "BWCOMPAT_SUN_TILE_PACK",
    "BWCOMPAT_COHERENT_VIEWS",
    "BWCOMPAT_DEAD_CHAN_NARROW",
    "BWCOMPAT_DEDUP_QUAD_LANES",
    "BWCOMPAT_EARLY_DEPTH_RECOVER",
    "BWCOMPAT_EXACT_VIEW_ID",
    "BWCOMPAT_EXEC_CLEANUP",
    "BWCOMPAT_EXEC_EDGES",
    "BWCOMPAT_F1_FAST_SCAN",
    "BWCOMPAT_F16_EXPAND",
    "BWCOMPAT_F16_NATIVE",
    "BWCOMPAT_FIXED_LDS_STORES",
    "BWCOMPAT_FORWARD_RAW_LANES",
    "BWCOMPAT_GFX10_IDIOMS",
    "BWCOMPAT_GFX_REG_OPT",
    "BWCOMPAT_HALF_INDEX",
    "BWCOMPAT_HEAP_FIRST_LANE",
    "BWCOMPAT_HEAP_NONUNIFORM",
    "BWCOMPAT_INPUT_CASTS",
    "BWCOMPAT_INTERP_HIGH_HALF",
    "BWCOMPAT_JOINED_TABLES",
    "BWCOMPAT_LIGHTING_GATES",
    "BWCOMPAT_LOAD_VEC_CLAMP",
    "BWCOMPAT_LOAD_VEC_MIXED",
    "BWCOMPAT_LOCAL_INPUTS",
    "BWCOMPAT_LOCAL_LANE_READS",
    "BWCOMPAT_LOOP_LIGHTING_GATES",
    "BWCOMPAT_LOOP_REPORT",
    "BWCOMPAT_LOOP_SHAPE",
    "BWCOMPAT_LOOP_SHAPE_DEMOTE",
    "BWCOMPAT_LOOP_SHAPE_OFF",
    "BWCOMPAT_MATERIAL_READS",
    "BWCOMPAT_MESH_EDGE_FLAGS",
    "BWCOMPAT_MESH_EXACT",
    "BWCOMPAT_MESH_THREAD_BOUNDS",
    "BWCOMPAT_NEXTGEN_CODEGEN",
    "BWCOMPAT_NO_LIVE_QUADS",
    "BWCOMPAT_PACKED_SHIFTS",
    "BWCOMPAT_PAIRED_SHADOWS",
    "BWCOMPAT_PINGPONG_EXCHANGE",
    "BWCOMPAT_PIXEL_WAVE_SKIP",
    "BWCOMPAT_PLAIN_INTS",
    "BWCOMPAT_PROMOTE_BINDINGS",
    "BWCOMPAT_PROMOTE_CBVS",
    "BWCOMPAT_PROMOTE_SAMPLERS",
    "BWCOMPAT_PROMOTE_SRVS",
    "BWCOMPAT_PROMOTE_TABLE_SRVS",
    "BWCOMPAT_PROMOTE_TABLE_UAVS",
    "BWCOMPAT_PS_UNIFORM_SKIP",
    "BWCOMPAT_REMATERIALIZE",
    "BWCOMPAT_ROOT_BUDGET_GUARD",
    "BWCOMPAT_SCHED_LOADS",
    "BWCOMPAT_SHADER_LOOP_LIMIT",
    "BWCOMPAT_SHADER_OPT",
    "BWCOMPAT_SHADOW_CS_RELIEF",
    "BWCOMPAT_STAGE_WEIGHTS",
    "BWCOMPAT_UNIFIED_ABI_PLANNER",
    "BWCOMPAT_UNREAD_QUERY_STATE_DROP",
    "BWCOMPAT_VS_ROOT_PACK",
    "BWCOMPAT_WAVE32_INTRINSICS",
    "BWCOMPAT_WAVE_FAST_SKIP",
    "BWCOMPAT_WAVE_SCALAR_TESTS",
    "BWCOMPAT_WAVE_UNIFORM_OPT",
    "BWCOMPAT_W11C_DXIL_OPT",
    "BWCOMPAT_WIDEN_32_GROUPS",
    // Native 4K FPS Wave 1 compiler passes (ports from upstream v0.6.1, GPL-3.0-or-later)
    "BWCOMPAT_BOUNDED_LOOPS",
    "BWCOMPAT_D2_OPT",
    "BWCOMPAT_FLM3",
    "BWCOMPAT_GFX_FLOW",
    "BWCOMPAT_HALF_LANES",
    "BWCOMPAT_LDS_PRELOAD",
    "BWCOMPAT_LOAD_VEC_ALIGN",
    "BWCOMPAT_MESH_FOLD",
    "BWCOMPAT_REUSE_OPT",
    "BWCOMPAT_T253_BYPASS",
    "BWCOMPAT_TILE_BALANCE_CLAMP",
    "BWCOMPAT_W32_CBV_REMAT",
    // Native 4K FPS Wave 2 (VODKA v0.7.7 shader fixes + LMB safety/tune profiles)
    "BWCOMPAT_JOIN_EDGES",
    "BWCOMPAT_LOOP_EXIT",
    "BWCOMPAT_PROMOTED_CBV_SHIFT",
    "BWCOMPAT_UNIFORM_FIRST_LANE",
    "BWCOMPAT_SOUND_LEGACY_MULS",
    "BWCOMPAT_FINITE_BLOOM",
    "BWCOMPAT_DECAL_FINITE_MATH",
    "BWCOMPAT_LMB_TUNE_PROFILES",
    // Native 4K FPS Wave 3 (LMB v0.6.3 exchanges/perm/guarded_facts/uniformity/by_hash/const_fold)
    "BWCOMPAT_EXCHANGE_GATHER",
    "BWCOMPAT_GUARDED_FACTS",
    "BWCOMPAT_UNIFORM_ANALYSIS",
    "BWCOMPAT_RT_OPAQUE",
    "BWCOMPAT_PERM_SHORT",
    // Native 4K FPS Wave 4 (LMB v0.6.3 native F16, ULDC, bitcode_passes, sink/hoist/cliff, tune_table, sites, uber_spec, canon)
    "BWCOMPAT_NATIVE_F16",
    "BWCOMPAT_E3_NATIVE_F16_EXT",
    "BWCOMPAT_F16_SSA",
    "BWCOMPAT_GFX_ULDC_S3",
    "BWCOMPAT_PROMO_CBV_ULDC",
    "BWCOMPAT_FLAT_TABLE_ULDC",
    "BWCOMPAT_GFX_STATIC_SAMPLER_ROOT",
    "BWCOMPAT_NV_UNIFORM_SIZE_VIEW",
    "BWCOMPAT_SHADER_SINK_LCA",
    "BWCOMPAT_E3_DEMAND_SINK",
    "BWCOMPAT_W32_PRESSURE_HOIST",
    "BWCOMPAT_W32_PRESSURE_V2",
    "BWCOMPAT_W4_CLIFF",
    "BWCOMPAT_E3_FMAD_CONTRACT",
    "BWCOMPAT_E3_MESH_FOLD_DYN",
    "BWCOMPAT_MESH_GUARD_MERGE",
    "BWCOMPAT_LICM_CBUF",
    "BWCOMPAT_BITCODE_PASSES",
    "BWCOMPAT_SHADER_TUNE_JSON",
    "BWCOMPAT_SITES_DERIVE",
    "BWCOMPAT_SITES_LOCAL",
    "BWCOMPAT_UBER_CONSTS_SPEC",
    "BWCOMPAT_CS_CANON_ROOT",
    "BWCOMPAT_CS_SINGLE_ROOT",
    "BWCOMPAT_CS_S23_SINGLE_BANK",
    // Native 4K FPS Wave 5 (LMB v0.6.3 RR RT blend, W4 byte/early/span, E3 load_vec_wide/uniform_viewid)
    "BWCOMPAT_RR_RT_BLEND",
    "BWCOMPAT_W4_BYTE_LOOP",
    "BWCOMPAT_W4_EARLY_COUNTS",
    "BWCOMPAT_W4_TABLE_SPAN",
    "BWCOMPAT_E3_LOAD_VEC_WIDE",
    "BWCOMPAT_E3_UNIFORM_VIEWID",
    // upstream v0.6.3 CS_SortRayTiles: LDS scan behind lane loops, limits at loop exits
    "BWCOMPAT_LDS_SCAN",
    "BWCOMPAT_GUARD_EXITS",
];

/// Keep the paired-code allocator fallback and the three paired shadow routes
/// independently reversible via `BWCOMPAT_PAIRED_SHADOWS=0` (adapted from
/// @frizzynero / nerofrizzy/Whiskey v0.1.1).
pub(crate) fn paired_shadows() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        !std::env::var("BWCOMPAT_PAIRED_SHADOWS")
            .is_ok_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off"))
    })
}

#[cfg(test)]
mod sources_completeness_tests {
    use std::path::{Path, PathBuf};

    fn collect_rs(dir: &Path, root: &Path, out: &mut Vec<String>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                collect_rs(&path, root, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push(rel);
            }
        }
    }

    #[test]
    fn sources_includes_emit_abi_and_every_non_table_translator_file() {
        let src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        collect_rs(&src_root, &src_root, &mut files);
        let listed = super::sources();
        // Explicitly verify the new promoted-ABI planner is hashed into shader cache keys.
        let abi_src = std::fs::read_to_string(src_root.join("emit/abi.rs")).unwrap();
        assert!(
            listed.iter().any(|&s| s == abi_src),
            "bwcompat_shader::sources() must include emit/abi.rs"
        );
        for rel in files {
            // Excluded per sources() contract: per-hash rule tables and test-only files.
            if rel.starts_with("emit/by_hash/")
                || rel == "emit/sites/table.rs"
                || rel.starts_with("emit/sites/table/")
                || rel.ends_with("_tests.rs")
                || rel.ends_with("/tests.rs")
            {
                continue;
            }
            let content = std::fs::read_to_string(src_root.join(&rel)).unwrap();
            assert!(
                listed.iter().any(|&s| s == content),
                "bwcompat_shader::sources() is missing {rel}"
            );
        }
    }
}
