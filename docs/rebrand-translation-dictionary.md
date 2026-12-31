# Rebrand translation dictionary (internal)

This file is the working dictionary for importing changes made against the
upstream compatibility runtime and its helper projects into Blackwall
Compatibility. It exists so a port does not have to re-derive the naming
rules from diffs. It is an internal engineering note, not a public credit or
marketing document, and it is never shown in the launcher or game UI.

The rules below describe how upstream identifiers become Blackwall
identifiers. Credit lines for third-party projects are the one deliberate
exception: those project names stay as the authors use them (see
[Credits and licences](#credits-and-licences)).

The derivation workspace and scripts used to check these rules live in
`E:\Workspace\Projects\Blackwall\scratch\ren-derive\` (see
[Checking a port](#checking-a-port)).

## 1. Path rules

### 1.1 General mapping

Apply these to every in-scope path, longest prefix first:

| Upstream path prefix | Local path prefix |
| --- | --- |
| `.larp-root` | `.bwcompat-root` |
| `apps/larp/` | `apps/bwcompat/` |
| `crates/larp-<name>/` | `crates/bwcompat-<name>/` |
| `native/crates/larp-<name>/` | `native/crates/bwcompat-<name>/` |
| `native/crates/tequila-<name>/` | `native/crates/bwcompat-<name>/` |

Inside any remaining path segment, replace tokens as follows:

1. `tequila` -> `bwcompat`
2. `larp` -> `bwcompat`
3. `Tequila` -> `Bwcompat` (only inside an identifier; never in a credited
   project name)
4. `Larp` -> `BwCompat` / `Bwcompat` (file names use lowercase)
5. `LARP` -> `BWCOMPAT`
6. `TEQUILA` -> `BWCOMPAT`

File renames with a non-prefix change in the v0.8.2 -> `e0f592e` baseline:

| Upstream | Local |
| --- | --- |
| `.larp-root` | `.bwcompat-root` |
| overlay `*_ui.rs` from `tequila_ui.rs` | `bwcompat_ui.rs` |
| overlay `*_perf.rs` from `tequila_perf.rs` | `bwcompat_perf.rs` |
| `tequila_logo.rgba.zlib` | `bwcompat_logo.rgba.zlib` |

### 1.2 Crates and apps

Local crate directories are `bwcompat-*` in both `crates/` and
`native/crates/`. Local `Cargo.toml` package and `lib` names use
`bwcompat-*` / `bwcompat_*`; there is no `larp-*` or `tequila-*` package
after import. `apps/larp` is `apps/bwcompat`; its binary is `bwcompat`.

The upstream v1.0.0 tree still names its native directories
`native/crates/tequila-{input,overlay,pc,sound}`; these map to local
`native/crates/bwcompat-{input,overlay,pc,sound}`. New upstream crate
`crates/larp-wide` maps to `crates/bwcompat-wide`.

### 1.3 Paths excluded from the local repository

Do not bring these upstream paths into `blackwall-compatibility`:

- `.github/` (local automation is different)
- `launcher/` (the Tauri launcher; Lilith is the local launcher)
- `docs/` (local docs replace upstream docs)
- `ATTRIBUTION.md`, `CHANGELOG.md`, `discord-rpc.json`, `README.md`
- `scripts/`
- `native/docs/`

Local files `CREDITS.md`, `README.md` and `docs/` are authoritative and must
not be replaced by upstream versions. Upstream v1.0.0 adds `TRANSLATING.md`
and `shaders/reno4/`; `shaders/reno4/` is in scope and must be imported
under its mapped name (the shader payload itself has no rename). Treat
`TRANSLATING.md` as upstream documentation and adapt any useful content into
local docs rather than copying its upstream name.

Binary and asset directories with no rename in the baseline: `shaders/*`
(including new `shaders/reno4`), `linux/`, `third-party/`, `.cargo/`.

### 1.4 Baseline sizes

- Upstream `v0.8.2` tree: 3369 files.
- Local pre-rename import (`1babf36`, excluding the dirs above): 3161 files.
- Local after crate rename (`e0f592e`): 3161 files.
- Upstream `v1.0.0` tree: 3502 files; 3274 in-scope after applying the
  exclusion list above; 1820 in-scope paths contain a `larp` or `tequila`
  token.
- Path token counts in v1.0.0: `larp-gpu` 312, `larp-shader` 211, `larp-hle`
  113, `apps/larp` 56, `larp-loader` 49, `larp-game` 33, `larp-formats` 28,
  `larp-core` 26, `larp-pack` 16, `larp-recomp` 15, `larp-wide` 11, `larp-pe`
  10, `larp-ultrawide` 9, `larp-modman` 8, `larp-opus` 8, `larp-deflate` 6,
  `larp-tracy` 5, `larp-pipeline` 4, `tequila-pc` 814, `tequila-input` 52,
  `tequila-sound` 22, `tequila-overlay` 7, `.larp-root` 1.

## 2. Text rules for `larp` in code, comments and filenames

The baseline rename is a case-sensitive cascade. Apply it to each token, in
this order:

1. `larp` -> `bwcompat` (lowercase; module names, env prefixes, file names)
2. `LARP` -> `BWCOMPAT` (uppercase constants and env variables)
3. `Larp` -> `BwCompat` in prose/Rust type or display names where the
   standalone word is used, `Bwcompat` when attached to a following
   identifier (`LarpCity` is not renamed: see exceptions)

Examples:

| Upstream | Local |
| --- | --- |
| `larp_gpu`, `larp_hle`, `larp_shader`, `larp_loader` | `bwcompat_gpu`, `bwcompat_hle`, `bwcompat_shader`, `bwcompat_loader` |
| `LARP_CACHE_DIR`, `LARP_DATA_DIR`, `LARP_MNK`, `LARP_FSR_PATH` | `BWCOMPAT_CACHE_DIR`, `BWCOMPAT_DATA_DIR`, `BWCOMPAT_MNK`, `BWCOMPAT_FSR_PATH` |
| `LARP_SUN_BLOCK`, `LARP_SHADER_REPLACE` | `BWCOMPAT_SUN_BLOCK`, `BWCOMPAT_SHADER_REPLACE` |
| `larp` in prose | `bwcompat` (runtime name) or "Blackwall Compatibility" where the user reads it |
| `Larp` standalone prose/type | `BwCompat` (Rust) / `Bwcompat` (attached identifier) |

Do not globally replace `Larp` inside credited third-party project names,
and do not rename `LarpCity` in source: upstream's local commit replaced it
with the word `upstream` (see below).

### 2.1 Exceptions found in the baseline token diff

The derivation diff (`tokenmap3.py`) found 2089 distinct changed token
pairs, all sourced from `larp*` tokens except the known list below. Of
those, 6 are not the simple lowercase/uppercase cascade:

| Upstream token | Local token | Occurrences | Meaning |
| --- | --- | --- | --- |
| `LarpCity` | `upstream` | 94 | upstream PR/issue attribution in comments; use the neutral word `upstream`, not a project rename |
| `larpcity` | `upstream` | 11 | same, lowercase in comments/identifiers |
| `larpcity_achievements_txt_auto_imports_quietly` | `upstream_achievements_txt_auto_imports_quietly` | 1 | test function following the rule above |
| `LarpSandwich` | `upstream` | 10 | upstream Native project attribution in comments |
| `larp` | `BW` | 7 | literal DStorage magic, `b"BW dstorage\0\0\0\0\0"` |
| `larp` | `BWCP` | 1 | four-byte id, `b"BWCP"` |

For any *new* upstream comment that says `LarpCity` or `LarpSandwich` and
refers to work already imported, use `upstream` (as above). In GPL credit
lists these names stay unchanged (see [Credits and licences](#credits-and-licences)).

### 2.2 What is not renamed

- `CreateQueryHeap`, `ComputeQueue`, `strictequals` and similar words that
  merely contain the letters `teq` are false positives.
- The text inside `third-party/` licence files, `LICENSE`, and third-party
  project names in `CREDITS.md` and `crates/bwcompat-ultrawide/CREDITS.txt`
  is not rewritten.
- Existing local Blackwall naming, docs and UI strings stay as they are.

## 3. Text rules for `tequila` (runtime identifiers)

The upstream baseline (`v0.8.2`) was imported with `tequila` -> `bwcompat`
at the crate/path level and a second pass over text. Use these rules for
new or updated upstream source.

### 3.1 Order of replacements (source code and config)

1. `TEQUILA-BUILD-ID` -> `BLACKWALL-COMPAT-BUILD-ID`
2. `TEQUILAS` -> `BWCOMPAT_SETTINGS`
3. `_TEQUILA` -> `_BWCOMPAT`
4. `TEQUILA_` -> `BWCOMPAT_`
5. remaining `TEQUILA` -> `BWCOMPAT`
6. `tequila` -> `bwcompat` (lowercase; includes `tequila_pc`, `tequila_ui`,
   `tequila_perf`, `tequila_logo_pixels`, `prepare_corner_tequila`,
   `tequila_no_llvm_profile_to_save`, etc.)
7. attached CamelCase `Tequila*` -> `Bwcompat*`: `TequilaNative` ->
   `BwcompatNative`, `TequilaNativeNgxD3D12` ->
   `BwcompatNativeNgxD3D12`, `TequilaNativeTlsSlot` ->
   `BwcompatNativeTlsSlot`, `TequilaMenuState` -> `BwcompatMenuState`,
   `PendingTequila` -> `PendingBwcompat`, `PENDING_TEQUILA` ->
   `PENDING_BWCOMPAT`, `Tequila_2026` -> `Bwcompat_2026`, `TequilaQuake` ->
   `BwcompatQuake`, `Tequila_` -> `Bwcompat_`
8. standalone Rust item/struct `Tequila` -> `BwCompat` (22 occurrences in
   the baseline, e.g. `BwCompat { size: output, ..BwCompat::default() }`)
9. script/temp path `vodka` -> `bwcompat`, e.g.
   `.bwcompat-compiler.XXXXXXXX`; `VODKA_BUILD_ID` -> `BWCOMPAT_BUILD_ID`
   (and the doc reference to `CARGO_PKG_VERSION`) is the baseline exception
10. `tequila.exe` -> `bwcompat.exe` in user-visible text and docs

Baseline `teqmap.py` counted 191 distinct changed `tequila*` token pairs
between upstream v0.8.2 and `1babf36`; 29 odd pairs are the standalone
`Tequila` -> `BwCompat`, `PendingTequila` -> `PendingBwcompat`, the `vodka`
script/temp lines and the `VODKA_BUILD_ID` doc line above.

### 3.2 `Tequila` in user-visible locale strings

In `native/locales/*.json` the word is displayed to players, so use the full
product name with the original capitalization pattern:

- `Tequila` -> `Blackwall Compatibility`
- `TEQUILA` -> `BLACKWALL COMPATIBILITY`
- inflected/odd forms such as `Tequilau`, `Tequilaa`, `Tequilas`,
  `Tequilaze`, `TeqUILA` become the corresponding `Blackwall Compatibility`
  form; check the sentence, not a blind casing flip.

Locale keys are identifiers and follow the code rules, for example:

| Upstream key | Local key |
| --- | --- |
| `advisor.status.tequila_vram_limit` | `advisor.status.bwcompat_vram_limit` |
| `look.fg_backend.tequila` | `look.fg_backend.bwcompat` |
| `look.profile.tequila` | `look.profile.bwcompat` |
| `look.shot_folder.tequila` | `look.shot_folder.bwcompat` |
| `look.default.layer_name` value `Default (Tequila)` | `Default (Blackwall Compatibility)` |

Environment variables named inside locale help text also follow the code
rules: `TEQUILA_CACHE_DIR`, `TEQUILA_HOME`, `TEQUILA_PAD_BUTTONS`,
`TEQUILA_STREAMLINE_DIR` -> `BWCOMPAT_*`.

The baseline locale pass also cleaned three keys across 12 locales that
mentioned the older `VODKA` name by dropping the "As in VODKA" clause:
`look.start.haptics_boost.about`, `look.start.ds_trigger_boost.about`,
`look.start.ds_touchpad.about`.

### 3.3 v1.0.0 token inventory to watch

In upstream v1.0.0 the in-scope text contains 214 distinct `tequila*` tokens
(3631 occurrences), concentrated in:

- `native/locales/` (1138): display strings and keys.
- `native/crates/tequila-pc/` (1144): the PC runtime binary crate; map to
  `native/crates/bwcompat-pc/`, `tequila_pc` -> `bwcompat_pc`,
  `CARGO_BIN_EXE_tequila` -> `CARGO_BIN_EXE_bwcompat`, `TEQUILA_TEST_*` ->
  `BWCOMPAT_TEST_*`, `BWCOMPAT_NATIVE_LIST`, `BWCOMPAT_BUILD_ID`,
  `BWCOMPAT_NATIVE_DIR`, `BWCOMPAT_FMP_PAIR`, `BWCOMPAT_MOD_OVERLAYS`,
  `BWCOMPAT_STARTER`, `BWCOMPAT_CLASSIC`, `BWCOMPAT_SHARED`,
  `BWCOMPAT_NATIVE_EMBED_DIR`.
- `crates/larp-gpu/` (356), `native/crates/tequila-overlay/` (46),
  `crates/larp-shader/` (61), `shaders/` (218), `apps/larp/` (159),
  `native/` (294), `linux/` (39: `TEQUILA_RUNNER` -> `BWCOMPAT_RUNNER`),
  `native/crates/tequila-input/` (39).
- `native/crates/tequila-input/` source files:
  `haptics.rs`, `menumouse.rs`, `mnk.rs`, `mouselook.rs`, `mapmark.rs`,
  `gameinput_shim.rs`, `sdl.rs`, `engine.rs` (local paths under
  `native/crates/bwcompat-input/src/`).
- UI symbols emitted from `crates/larp-gpu` must agree with the local
  `bwcompat_ui.rs` / `bwcompat_perf.rs` / `bwcompat_logo.rgba.zlib` names
  and with the C++ overlay crate; do not map a UI symbol to `tequila_*`.
- `crates/larp-game` has 4 `TequilaQuake` and 4 lowercase `tequila`
  references plus the test name
  `f10_style_is_live_and_tequilas_glass_unless_asked` (which maps to
  `..._bwcompats_glass_...` or is renamed when adapting the test to local
  F10 style code).
- `crates/larp-core` / `native/crates/larp-core` contain
  `tequila_no_llvm_profile_to_save` -> `bwcompat_no_llvm_profile_to_save`.
- CLI about text: `Blackwall Compatibility - Windows D3D12 compatibility
  runtime`.

The source word counts in v1.0.0 in-scope text (2700 text files) are:
`LARP` 10162, `Larp` 34, `larp` 7250, `LarpCity` 102, `larpcity` 130,
`LarpSandwich` 38, `larpsandwich` 8, `TEQUILA` 648, `Tequila` 1391,
`tequila` 1592. Every one must be accounted for by the rules above or kept
deliberately as a credit line.

## 4. Credits and licences

- `CREDITS.md` and `crates/bwcompat-ultrawide/CREDITS.txt` keep third-party
  project names verbatim, including names containing `larp`/`Larp` (for
  example `larp-more-better`, `LarpSandwich Native`, `LarpCity`,
  `larp-weather-fix`).
- The credits heading line is:
  `Blackwall Compatibility is made with improvements from other projects.`
  followed by the project list only.
- Keep licence texts beside their code (`third-party/`, `crates/`,
  `native/third-party/`) and preserve GPL notices in imported files. The
  engine is GPL-3.0-or-later; see `LICENSE`.
- Never put the upstream compatibility-runtime name or its `larp` fork name
  in public docs, UI, credits, commit messages or other public content.
  Internal source paths/identifiers necessarily contain the local
  `bwcompat` name, not upstream names.

Known deliberate leftovers in the local baseline (`leftovers.py`, 6 lines,
all credit/changelog/notice files):

- `CREDITS.md` lines 7, 16, 19, 20 (`larp-more-better`,
  `LarpSandwich Native`, `LarpCity`, `larp-weather-fix`)
- `crates/bwcompat-ultrawide/CREDITS.txt` line 4 (the upstream compatibility
  runtime's ultrawide credit). When porting, translate the credit text to
  `VODKA's ultrawide support (launcher: Graphics > Ultrawide, or
  BWCOMPAT_ULTRAWIDE=1)` if touching this line, or leave the credit as
  required by its licence.
- `crates/bwcompat-ultrawide/UPSTREAM-CHANGELOG.md` line 14 (files names of
  other projects).

Any new occurrence outside those credit/changelog files is a port bug.

## 5. Checking a port

All derivation and validation scripts use `C:\Python314\python.exe` and the
workspace `E:\Workspace\Projects\Blackwall\scratch\ren-derive\`:

| Tree/file | Contents |
| --- | --- |
| `up082\` | upstream v0.8.2 source (before local rebrand) |
| `old\` | local import at `1babf36` (paths still `larp-*`, `apps/larp`) |
| `new\` | local rename baseline at `e0f592e` (`bwcompat-*` paths) |
| `v100\` | extracted upstream v1.0.0 tree (3502 files) |
| `namestatus.txt` | `git diff -M` rename/status map `up082` -> `old` |
| `derive.py`, `derive2.py`, `tokenmap2.py`, `tokenmap3.py` | derive token substitutions from `old` vs `new` |
| `teqmap.py` | derive `tequila` substitutions from `up082` vs `old` |
| `pathmap.py`, `pathmap2.py` | derive path rename/swap tables from `namestatus.txt` |
| `v100paths.py`, `v100segs.py`, `v100segcheck.py`, `v100teq.py`, `v100tokens.py` | inventory v1.0.0 paths and tequila/larp tokens |
| `leftovers.py` | scan a tree for remaining `larp`/`teq` lines (ignores false positives) |
| `localediff.py` | compare locale files between upstream and local baseline |
| `excheck.py`, `treemap.py`, `rootmap.py`, `nativemap.py`, `crates.py`, `files01.py`, `scan.py`, `scan2.py` | supporting checks |

Derived facts to reuse rather than recompute:

- `leftovers-new.txt`: 6 expected lines (the credit/changelog leftovers in
  section 4).
- `tokenmap3.out.txt`: full `larp` token pair list and the 6 exceptions.
- `teqmap.out.txt`: full `tequila` token pair list and odd pairs.

Typical port procedure:

1. Copy the new upstream tree into a scratch directory, apply the path
   mapping (longest prefix first, plus basename renames) and then the text
   rules to UTF-8 text files only (skip binary files; never rewrite
   `third-party/` licence bodies or `CREDITS*` lines).
2. Drop the excluded directories/files from section 1.3.
3. Compare against `e0f592e` (or the current local `main`) with the excluded
   paths ignored; inspect every remaining `larp`/`tequila` token outside
   credit files with `leftovers.py`.
4. Apply as a three-way merge with base `e0f592e` or port piecewise, keeping
   local Blackwall changes and tests; run the relevant `cargo test -p
   bwcompat-<crate> --lib --offline -- <filter>` suites.
5. Do not push; local commits only until the owner says otherwise.

## 6. Local adaptations that differ from upstream

These are intentional local deviations; when an upstream hunk conflicts,
keep the local behavior and re-apply the upstream feature around it:

- F10 menu style local implementation (`BwcompatMenuState` / local
  `overlay` theme, pointer hover, wheel navigation, one-click toggles), with
  the v1.0.0 `F10Style` setting (`BWCOMPAT_F10_STYLE`, choices
  `tequila`/`game`) adapted to expose the local/classic style rather than
  emitting `tequila` naming.
- `BWCOMPAT_VRAM_GUARD` is default-on via
  `crate::optimization("BWCOMPAT_VRAM_GUARD")`; falsy values are
  `0|off|false|no`; `auto` is accepted where a mode is parsed. New v1.0.0
  VRAM code (`stream6.rs`, adaptive `cardmem.rs`, `coldtargets.rs`) must use
  this helper instead of duplicating env parsing.
- `BWCOMPAT_COLD_TARGETS` defaults to `Short` under 10 GiB when the VRAM
  guard is on.
- Local cache layers, pipeline scheduler/worker builder, prepare-shaders
  controls and launcher (Lilith) paths are not in upstream; keep them.
- Launcher-facing changes from upstream `launcher/` are ported by hand into
  `blackwall-lilith` (C++), not by copying the Tauri app.
