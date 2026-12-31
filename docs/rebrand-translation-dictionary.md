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
4. `Larp` -> `BwCompat` (identifiers and prose; lowercase `larp` in file names
   is covered by rule 2)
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
and `shaders/reno4/`; `shaders/reno4/` is in scope and keeps its path. Treat
`TRANSLATING.md` as upstream documentation and adapt any useful content into
local docs rather than copying its upstream name.

Text files under `shaders/` (`.hlsl`, `.hlsli`, `.rs`, `.py`, `.md`, `.txt`),
`.cargo/` and `.gitattributes` follow the text rules like any other text
file: the baseline renamed 90 files under `shaders/` (for example
`LARP_SUN_BLOCK` -> `BWCOMPAT_SUN_BLOCK` and `LARP_SHADER_SAVE` ->
`BWCOMPAT_SHADER_SAVE`). Compiled shader containers and other binary files
(`.tsrvs`, `.cbvs`, `.srvs`, `.views`, `.tuavs`, `.interface`, etc.) are
copied unchanged. `third-party/` licence files keep third-party project names
verbatim. `linux/` is locally adapted (section 6); upstream v1.0.0 `linux/`
is identical to v0.8.2, so do not re-import it.

`shaders/reno4/` in v1.0.0 has three files (all new): `control.rs`,
`shared.hlsli`, `NOTICE.txt`. Apply the text rules to `control.rs` and
`shared.hlsli`; in `NOTICE.txt` keep the third-party project name
`mqhaji/larp-more-better` (section 4) and translate the upstream `Tequila
adapter` reference to `Blackwall Compatibility adapter`.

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
3. `Larp` -> `BwCompat` everywhere: prose, Rust type/display names and
   attached identifiers (`LarpCity` and `LarpSandwich` are not renamed: see
   the exceptions in 2.1)

Examples:

| Upstream | Local |
| --- | --- |
| `larp_gpu`, `larp_hle`, `larp_shader`, `larp_loader` | `bwcompat_gpu`, `bwcompat_hle`, `bwcompat_shader`, `bwcompat_loader` |
| `LARP_CACHE_DIR`, `LARP_DATA_DIR`, `LARP_MNK`, `LARP_FSR_PATH` | `BWCOMPAT_CACHE_DIR`, `BWCOMPAT_DATA_DIR`, `BWCOMPAT_MNK`, `BWCOMPAT_FSR_PATH` |
| `LARP_SUN_BLOCK`, `LARP_SHADER_REPLACE` | `BWCOMPAT_SUN_BLOCK`, `BWCOMPAT_SHADER_REPLACE` |
| `larp` in prose | `bwcompat` (runtime name) or "Blackwall Compatibility" where the user reads it |
| `Larp` in prose/type or attached identifier | `BwCompat` (`LarpCompilerFault` -> `BwCompatCompilerFault`, `LarpHdrConfig` -> `BwCompatHdrConfig`) |

Handle `LarpCity`, `larpcity`, `LarpSandwich` and `larpsandwich` before
rule 3: upstream's local commit replaced them with the word `upstream` (see
2.1). In source comments the baseline applied the cascade even to a
third-party project name (`Larp Universal Rain Fix` -> `BwCompat Universal
Rain Fix`) and replaced its URL with `<upstream>` (only in
`apps/bwcompat/src/rain.rs` and `native/crates/bwcompat-pc/src/engine/rain.rs`);
in `CREDITS.md` and licence files, project names stay verbatim (section 4).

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
| `larp` | `BW` | 7 | 16-byte magic padded with NULs: 3 in `crates/larp-pipeline/src/packfile.rs` (`larp packdata`/`larp packidx`/`larp packshd` -> `b"BW packdata\0\0\0\0\0"`, `b"BW packidx\0\0\0\0\0\0"`, `b"BW packshd\0\0\0\0\0\0"`) and 4 in `b"larp dstorage\0\0\0"` -> `b"BW dstorage\0\0\0\0\0"` (`crates/larp-hle/src/modules/dstorage/store.rs` x3, `native/crates/tequila-pc/src/system/store.rs` x1) |
| `larp` | `BWCP` | 1 | four-byte gameinput id in `crates/larp-hle/src/modules/gameinput.rs:2286`: `b"larp"` -> `b"BWCP"`; the same literal in `native/crates/tequila-input/src/gameinput_shim.rs` (lines 109 and 765 in v1.0.0) takes the plain cascade: `b"bwcompat"` |

Other literal strings in v1.0.0:

- `LPKR` and `LPKT` record magic stay unchanged.
- `b"larp translation settings\0"` (`crates/larp-shader/src/emit/mod.rs`) ->
  `b"bwcompat translation settings\0"` (plain cascade; already local).
- `larp-image-` -> `bwcompat-image-` everywhere, including the v1.0.0
  `title_watch` code (`apps/larp/src/mods/title_watch.rs`,
  `native/crates/tequila-pc/src/mods/title_watch.rs`): needle
  `b"larp-ima"` -> `b"bwcompat-ima"`, wide `"larp-image-"` ->
  `"bwcompat-image-"`, test bytes `b"H\xb8larp-imaH3"` ->
  `b"H\xb8bwcompat-imaH3"`. The local loader already builds
  `bwcompat-image-<hash>.dll` (`crates/bwcompat-loader/src/prepare.rs`).
- `LarpHdrConfig` in 8 dxc comment headers under
  `crates/larp-shader/src/emit/join/*.ll` -> `BwCompatHdrConfig`; the
  HLSL/LLVM names `larp_hdr_*`, `larp_bloom`, `larp_scotopic_shift`,
  `larp_lens_flares` in `emit/join.rs` and `emit/lower/hdr.rs` ->
  `bwcompat_hdr_*`, `bwcompat_bloom`, ... (plain cascade).

For any *new* upstream comment that says `LarpCity` or `LarpSandwich` (or
lowercase `larpcity`/`larpsandwich`) and refers to work already imported, use
`upstream` (as above). In GPL credit lists these names stay unchanged (see
[Credits and licences](#credits-and-licences)).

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
9. `vodka` / `VODKA` (the baseline keeps the older name except for three
   exceptions):
   - Keep all other upstream `vodka`/`VODKA` tokens: provenance comments
     (`adapted from aqu1nex (VODKA #533)`, `VODKA v0.8.0`), `VODKA_*` names
     in comments and tests, `VodkaPlayers.asi`, `vodkaplayers.asi`,
     `VODKAPLAYERS_SESSION_1_0`, `VodkaRawMouseInput`, `.vodka-build`,
     stale `vodka.exe` mentions and test names. v1.0.0 has 24 distinct
     `vodka` tokens and all 24 already exist in v0.8.2.
   - Exception A, script/temp path: `.vodka-compiler.XXXXXXXX` ->
     `.bwcompat-compiler.XXXXXXXX` in `linux/setup.sh` and
     `linux/tests/launcher.sh`; the local `linux/` scripts are already
     cleaned (section 6).
   - Exception B, build id: `apps/larp/build.rs` maps to local
     `apps/bwcompat/build.rs:115-123`: read only `BWCOMPAT_BUILD_ID` and
     drop the legacy `VODKA_BUILD_ID` fallback (and its
     `cargo:rerun-if-env-changed=VODKA_BUILD_ID` line). The doc line
     `Embeds TEQUILA_BUILD_ID (fallback VODKA_BUILD_ID, else
     <CARGO_PKG_VERSION>-dev)` becomes `Embeds BWCOMPAT_BUILD_ID (else
     <CARGO_PKG_VERSION>-dev)`.
   - Exception C, runner: local `linux/common.sh` has only `BWCOMPAT_RUNNER`;
     do not restore the upstream `VODKA_RUNNER` fallback.
10. `tequila.exe` -> `bwcompat.exe` in user-visible text and docs
    (`vodka.exe` inside source comments is kept, per rule 9)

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

v1.0.0 tokens that needed a decision (verified against the local baseline):

- New `tequila*` tokens in v1.0.0 (15) all take the plain cascade:
  `tequila_al_create/input/rendered/present/destroy` -> `bwcompat_al_*`,
  `TEQUILA_MENU_PREVIEW_DIR`/`_OUT` -> `BWCOMPAT_MENU_PREVIEW_*`,
  `TEQUILA_RENO4_TEST_PACK`, `TEQUILA_LIGHT_COST`, `TEQUILA_HAIR_TEST_GAME`
  -> `BWCOMPAT_*`, `tequila_handset_geometry_v1`/`tequila_handset_texture_v1`
  -> `bwcompat_handset_*`, `tequila_antilag` -> `bwcompat_antilag`. The new
  test names also cascade:
  `f10_style_is_live_and_tequilas_glass_unless_asked` ->
  `..._bwcompats_glass_...` and
  `from_native_and_from_tequilas_folder_it_is_the_same` ->
  `..._bwcompats_folder_...`.
- `native/crates/larp-game/src/settings.rs:909,2513`: `TEQUILAS` ->
  `BWCOMPAT_SETTINGS`; `tequila::SETTINGS` -> `bwcompat::SETTINGS` (already
  local at `native/crates/bwcompat-game/src/settings.rs:840,2355`).
- Keybind preset generator (`native/crates/tequila-pc/src/panels/f1/keybinds.rs`
  -> `native/crates/bwcompat-pc/src/panels/f1/keybinds.rs`): `FORMAT`
  `"tequila-keybinds"` -> `"bwcompat-keybinds"`, ini field
  `tequila = {darner}` -> `bwcompat = {darner}`, `; tequila: {darner}` ->
  `; bwcompat: {darner}`, `head("tequila")` -> `head("bwcompat")`; header
  text `; Tequila keybind preset (mouse & keyboard)` -> `; Blackwall
  Compatibility keybind preset (mouse & keyboard)` and `your Tequila folder`
  -> `your Blackwall Compatibility folder`.
- `tequila_hide` (`native/crates/tequila-pc/src/trainer/more.rs:232,279`,
  both `joaat` keys) -> `bwcompat_hide`; the local baseline already has
  `joaat("bwcompat_hide")` in both places (not a keep).
- `tequila_pause_exit_power`
  (`native/crates/tequila-pc/src/achievements/pause/trophy.rs:298`, comment
  only) -> `bwcompat_pause_exit_power`. `POWER_BANK = 0xBEAB_B567_0F94_B2FC`
  is FNV-1a 64 of the upstream dictionary name (the mod's own registered
  dictionary); it is a numeric hash, so leave the constant unchanged and
  rename only the comment. If you choose to rename the dictionary instead,
  FNV-1a 64 of `bwcompat_pause_exit_power` is `0x5357_6442_8F5C_0654`.
- `larp` literal strings: see 2.1 (`BW packdata`/`BW packidx`/`BW packshd`,
  `BW dstorage`, `BWCP` vs `bwcompat`, `LPKR`/`LPKT`, `bwcompat-image-`,
  `BwCompatHdrConfig`, `bwcompat translation settings`).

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
| `analyze_v100.py`, `v100_newtoks.py`, `vodkacmp.py` | v1.0.0 token audit, new-vs-v0.8.2 tokens, `vodka` token comparison |
| `oldnew_larp.py`, `larppairs.py`, `shaderdiff.py`, `fnvcheck.py` | `old`->`new` `larp` pair check, shader text-change check, FNV-1a 64 check |
| `leftovers.py` | scan a tree for remaining `larp`/`teq` lines (ignores false positives) |
| `localediff.py` | compare locale files between upstream and local baseline |
| `excheck.py`, `treemap.py`, `rootmap.py`, `nativemap.py`, `crates.py`, `files01.py`, `scan.py`, `scan2.py` | supporting checks |

Derived facts to reuse rather than recompute:

- `leftovers-new.txt`: 6 expected lines (the credit/changelog leftovers in
  section 4).
- `tokenmap3.out.txt`: full `larp` token pair list and the 6 exceptions.
- `teqmap.out.txt`: full `tequila` token pair list and odd pairs.
- `analyze_v100.out.txt`: full v1.0.0 `Larp`/`larp`/`Tequila`/`tequila`
  token inventory.
- `v100_newtoks.out.txt`: tokens new in v1.0.0 vs v0.8.2 (`tequila` 15,
  `larp` 100, `vodka` 0) and notable count changes.
- `vodkacmp.out.txt`: all 31 `vodka`/`VODKA` tokens in v1.0.0 with v0.8.2
  and baseline counts (all present in v0.8.2).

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
- `linux/` is already locally cleaned: `find_exe` accepts only
  `bwcompat.exe`, the runner is `BWCOMPAT_RUNNER` only (no `VODKA_RUNNER`
  fallback), paths use `bwcompat` directories and temp dirs use
  `.bwcompat-compiler.*`. Upstream v1.0.0 `linux/` is unchanged from v0.8.2.
- Gameinput shim ids differ by crate:
  `crates/bwcompat-hle/src/modules/gameinput.rs` uses the 4-byte `b"BWCP"`,
  while `native/crates/bwcompat-input/src/gameinput_shim.rs` uses the 8-byte
  `b"bwcompat"` (production line 109 and test line 750).
- `native/crates/bwcompat-pc/src/achievements/pause/trophy.rs` does not have
  `POWER_BANK` yet (v1.0.0 feature); port it with the comment name
  `bwcompat_pause_exit_power` and keep the numeric constant unchanged.
